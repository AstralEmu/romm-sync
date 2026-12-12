//! ROM sync helpers: place server ROMs below a local directory, skipping files already present.
//!
//! The local directory may be the RomM library itself (`<library>/roms`): the default
//! layout `<dir>/<platform fs_slug>/<fs_name>` is the RomM library layout, and a file is
//! only downloaded when it is absent or differs in size (and MD5 when the server reports one).

use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::client::RommClient;
use crate::config::RomsLayoutConfig;
use crate::core::download::resolve_console_roms_dir;
use crate::core::firmware::file_md5_hex;
use crate::core::path_segment::{JoinSegment, PathSegment};
use crate::error::{ApiError, DownloadError};
use crate::types::Rom;

/// What happened to one ROM during a sync.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RomOutcome {
    Downloaded,
    /// Local file already has the server size (and MD5 when known).
    UpToDate,
    /// ROM has several files (server would send a zip); not placed automatically.
    SkippedMultiFile,
}

/// Destination file of a single-file ROM below `base_dir`.
pub fn rom_destination(
    layout: &RomsLayoutConfig,
    base_dir: &Path,
    rom: &Rom,
) -> Result<PathBuf, DownloadError> {
    let dir = resolve_console_roms_dir(layout, base_dir, rom)?;
    let name = PathSegment::sanitize(&rom.fs_name, &format!("rom-{}", rom.id));
    Ok(dir.join_segment(&name))
}

/// True when `path` is a file with the size (and MD5 when the server knows it) of `rom`.
pub fn local_rom_matches(path: &Path, rom: &Rom) -> std::io::Result<bool> {
    let meta = match std::fs::metadata(path) {
        Ok(m) if m.is_file() => m,
        Ok(_) => return Ok(false),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
    };
    if meta.len() != rom.fs_size_bytes {
        return Ok(false);
    }
    let md5 = rom
        .files
        .first()
        .and_then(|f| f.md5_hash.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    match md5 {
        Some(expected) if rom.files.len() == 1 => {
            Ok(file_md5_hex(path)?.eq_ignore_ascii_case(expected))
        }
        _ => Ok(true),
    }
}

/// Place one ROM at `dest`, downloading through a `.romm-part` file that is only renamed
/// once its size matches the server's.
pub async fn sync_rom_file(
    client: &RommClient,
    rom: &Rom,
    dest: &Path,
) -> Result<RomOutcome, DownloadError> {
    if rom.files.len() > 1 {
        return Ok(RomOutcome::SkippedMultiFile);
    }
    if local_rom_matches(dest, rom)? {
        return Ok(RomOutcome::UpToDate);
    }
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut part_name = dest.as_os_str().to_owned();
    part_name.push(".romm-part");
    let part = PathBuf::from(part_name);
    client
        .download_rom_with_cancel(rom.id, &part, |_, _| false, &mut |_, _| {})
        .await?;
    let got = std::fs::metadata(&part)?.len();
    if got != rom.fs_size_bytes {
        let _ = std::fs::remove_file(&part);
        return Err(DownloadError::Api(ApiError::UnexpectedResponse(format!(
            "rom {} size mismatch: server {} downloaded {got}",
            rom.fs_name, rom.fs_size_bytes
        ))));
    }
    std::fs::rename(&part, dest)?;
    Ok(RomOutcome::Downloaded)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{AuthConfig, Config};
    use wiremock::matchers::{method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn rom(id: u64, name: &str, bytes: &[u8], md5: Option<&str>) -> Rom {
        serde_json::from_value(serde_json::json!({
            "id": id, "platform_id": 4, "platform_slug": "gba", "platform_fs_slug": "gba",
            "platform_custom_name": null, "platform_display_name": null,
            "fs_name": name, "fs_name_no_tags": name, "fs_name_no_ext": name,
            "fs_extension": "gba", "fs_path": "gba/roms", "fs_size_bytes": bytes.len(),
            "name": name, "slug": null, "summary": null, "path_cover_small": null,
            "path_cover_large": null, "url_cover": null,
            "is_unidentified": false, "is_identified": true,
            "files": [{"id": 1, "rom_id": id, "file_name": name, "file_path": "x",
                       "file_size_bytes": bytes.len(), "md5_hash": md5}]
        }))
        .unwrap()
    }

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "romm-romsync-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn client(server: &MockServer) -> RommClient {
        RommClient::new(
            &Config {
                base_url: server.uri(),
                download_dir: ".".into(),
                use_https: false,
                auth: Some(AuthConfig::Bearer { token: "t".into() }),
                extras_defaults: Default::default(),
                save_sync: Default::default(),
                roms_layout: Default::default(),
                theme: "terminal".into(),
                tui_layout: Default::default(),
            },
            false,
        )
        .unwrap()
    }

    #[test]
    fn destination_uses_platform_slug_and_sanitizes_name() {
        let r = rom(1, "../evil.gba", b"abc", None);
        let d = rom_destination(&RomsLayoutConfig::default(), Path::new("/lib"), &r).unwrap();
        assert_eq!(d, PathBuf::from("/lib/gba/.._evil.gba"));
    }

    #[test]
    fn local_match_checks_size_and_md5() {
        let dir = tmp("match");
        let f = dir.join("a.gba");
        std::fs::write(&f, b"abc").unwrap();
        let good = format!("{:x}", md5::compute(b"abc"));
        assert!(local_rom_matches(&f, &rom(1, "a.gba", b"abc", Some(&good))).unwrap());
        assert!(local_rom_matches(&f, &rom(1, "a.gba", b"abc", None)).unwrap());
        assert!(!local_rom_matches(&f, &rom(1, "a.gba", b"abc", Some("deadbeef"))).unwrap());
        assert!(!local_rom_matches(&f, &rom(1, "a.gba", b"abcd", None)).unwrap());
        assert!(!local_rom_matches(&dir.join("none"), &rom(1, "a.gba", b"abc", None)).unwrap());
    }

    #[tokio::test]
    async fn sync_downloads_once_then_is_up_to_date() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/roms/download"))
            .and(query_param("rom_ids", "9"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(b"abc".to_vec()))
            .expect(1)
            .mount(&server)
            .await;
        let c = client(&server);
        let dir = tmp("dl");
        let r = rom(9, "a.gba", b"abc", None);
        let dest = rom_destination(&RomsLayoutConfig::default(), &dir, &r).unwrap();
        assert_eq!(
            sync_rom_file(&c, &r, &dest).await.unwrap(),
            RomOutcome::Downloaded
        );
        assert_eq!(std::fs::read(&dest).unwrap(), b"abc");
        assert_eq!(
            sync_rom_file(&c, &r, &dest).await.unwrap(),
            RomOutcome::UpToDate
        );
        let leftovers: Vec<_> = std::fs::read_dir(dest.parent().unwrap())
            .unwrap()
            .flatten()
            .collect();
        assert_eq!(leftovers.len(), 1);
    }

    #[tokio::test]
    async fn size_mismatch_leaves_no_file() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/roms/download"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(b"ab".to_vec()))
            .mount(&server)
            .await;
        let c = client(&server);
        let dir = tmp("bad");
        let r = rom(9, "a.gba", b"abc", None);
        let dest = rom_destination(&RomsLayoutConfig::default(), &dir, &r).unwrap();
        assert!(sync_rom_file(&c, &r, &dest).await.is_err());
        let left = std::fs::read_dir(dest.parent().unwrap()).unwrap().count();
        assert_eq!(left, 0);
    }

    #[tokio::test]
    async fn multi_file_roms_are_skipped() {
        let server = MockServer::start().await;
        let c = client(&server);
        let mut r = rom(9, "a.gba", b"abc", None);
        r.files.push(r.files[0].clone());
        assert_eq!(
            sync_rom_file(&c, &r, Path::new("/nonexistent/x"))
                .await
                .unwrap(),
            RomOutcome::SkippedMultiFile
        );
    }
}
