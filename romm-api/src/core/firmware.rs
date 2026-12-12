//! Firmware (BIOS) list, download, upload, and placement helpers.

use std::fs::File;
use std::io::Read as _;
use std::path::{Path, PathBuf};

use percent_encoding::{utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
use serde::Serialize;

use crate::client::RommClient;
use crate::core::path_segment::{JoinSegment, PathSegment};
use crate::endpoints::firmware::{AddFirmwareResponse, ListFirmware};
use crate::error::{ApiError, DownloadError};
use crate::types::Firmware;

/// Environment variable that overrides the BIOS directory.
pub const BIOS_DIR_ENV: &str = "ROMM_BIOS_DIR";

/// Percent-encode everything but RFC 3986 unreserved characters in a URL path segment.
const URL_SEGMENT: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'.')
    .remove(b'-')
    .remove(b'_')
    .remove(b'~');

/// What happened to one firmware file during a sync.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FirmwareOutcome {
    /// File was fetched and written.
    Downloaded,
    /// Local file already matches the server (size and MD5).
    UpToDate,
    /// Local file exists and differs, but overwriting was not requested.
    SkippedDiffers,
    /// Server reports the file as missing from its filesystem.
    SkippedMissingOnServer,
}

/// Resolve the BIOS directory: explicit path, then `ROMM_BIOS_DIR`, then `{download_dir}/bios`.
pub fn resolve_bios_dir(explicit: Option<&Path>, download_dir: &str) -> PathBuf {
    resolve_bios_dir_from_inputs(
        explicit,
        std::env::var(BIOS_DIR_ENV).ok().as_deref(),
        download_dir,
    )
}

pub(crate) fn resolve_bios_dir_from_inputs(
    explicit: Option<&Path>,
    env_override: Option<&str>,
    download_dir: &str,
) -> PathBuf {
    if let Some(p) = explicit.filter(|p| !p.as_os_str().is_empty()) {
        return p.to_path_buf();
    }
    if let Some(p) = env_override.map(str::trim).filter(|s| !s.is_empty()) {
        return PathBuf::from(p);
    }
    PathBuf::from(download_dir).join("bios")
}

/// Destination of a firmware file below `bios_dir`.
///
/// The server-provided name is sanitized, so it can never escape `bios_dir`.
/// `platform_subdir` places the file in a per-platform subdirectory.
pub fn firmware_destination(
    bios_dir: &Path,
    fw: &Firmware,
    platform_subdir: Option<&str>,
) -> PathBuf {
    let name = PathSegment::sanitize(&fw.file_name, &format!("firmware-{}", fw.id));
    match platform_subdir {
        Some(sub) => {
            let sub = PathSegment::sanitize(sub, "platform");
            bios_dir.join_segment(&sub).join_segment(&name)
        }
        None => bios_dir.join_segment(&name),
    }
}

/// Lowercase hex MD5 of a file, streamed.
pub fn file_md5_hex(path: &Path) -> std::io::Result<String> {
    let mut file = File::open(path)?;
    let mut ctx = md5::Context::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        ctx.consume(&buf[..n]);
    }
    Ok(format!("{:x}", ctx.finalize()))
}

/// True when `path` has the size and (when the server knows it) the MD5 of `fw`.
pub fn local_matches(path: &Path, fw: &Firmware) -> std::io::Result<bool> {
    let meta = match std::fs::metadata(path) {
        Ok(m) if m.is_file() => m,
        Ok(_) => return Ok(false),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
    };
    if meta.len() != fw.file_size_bytes {
        return Ok(false);
    }
    if fw.md5_hash.trim().is_empty() {
        return Ok(true);
    }
    Ok(file_md5_hex(path)?.eq_ignore_ascii_case(fw.md5_hash.trim()))
}

/// List firmware from the server.
pub async fn list_firmware(
    client: &RommClient,
    platform_id: Option<u64>,
) -> Result<Vec<Firmware>, ApiError> {
    client
        .call(&ListFirmware {
            platform_id,
            missing: None,
        })
        .await
}

/// Download one firmware file to `dest` (atomic) and verify its MD5 when the server provides one.
pub async fn download_firmware_to_path(
    client: &RommClient,
    fw: &Firmware,
    dest: &Path,
) -> Result<(), DownloadError> {
    let url = format!(
        "/api/firmware/{}/content/{}",
        fw.id,
        utf8_percent_encode(&fw.file_name, URL_SEGMENT)
    );
    client
        .download_url_with_cancel(&url, dest, |_, _| false, &mut |_, _| {})
        .await?;
    if fw.md5_hash.trim().is_empty() {
        return Ok(());
    }
    let actual = file_md5_hex(dest)?;
    if actual.eq_ignore_ascii_case(fw.md5_hash.trim()) {
        return Ok(());
    }
    let _ = std::fs::remove_file(dest);
    Err(DownloadError::Api(ApiError::UnexpectedResponse(format!(
        "firmware {} md5 mismatch: server {} downloaded {actual}",
        fw.file_name, fw.md5_hash
    ))))
}

/// Place one firmware file below `bios_dir`, skipping it when already identical.
pub async fn sync_firmware_file(
    client: &RommClient,
    fw: &Firmware,
    bios_dir: &Path,
    platform_subdir: Option<&str>,
    overwrite: bool,
) -> Result<(FirmwareOutcome, PathBuf), DownloadError> {
    let dest = firmware_destination(bios_dir, fw, platform_subdir);
    if fw.missing_from_fs {
        return Ok((FirmwareOutcome::SkippedMissingOnServer, dest));
    }
    if local_matches(&dest, fw)? {
        return Ok((FirmwareOutcome::UpToDate, dest));
    }
    if dest.exists() && !overwrite {
        return Ok((FirmwareOutcome::SkippedDiffers, dest));
    }
    download_firmware_to_path(client, fw, &dest).await?;
    Ok((FirmwareOutcome::Downloaded, dest))
}

/// Upload one firmware file to a platform.
pub async fn upload_firmware(
    client: &RommClient,
    platform_id: u64,
    path: &Path,
) -> Result<AddFirmwareResponse, ApiError> {
    let value = client.upload_firmware_file(platform_id, path).await?;
    serde_json::from_value(value).map_err(|e| {
        ApiError::UnexpectedResponse(format!("failed to decode firmware upload response: {e}"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{AuthConfig, Config};
    use wiremock::matchers::{method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn fw(id: u64, name: &str, bytes: &[u8]) -> Firmware {
        Firmware {
            id,
            platform_id: 7,
            file_name: name.into(),
            file_name_no_tags: name.into(),
            file_name_no_ext: name.into(),
            file_extension: "bin".into(),
            file_path: format!("bios/x/{name}"),
            file_size_bytes: bytes.len() as u64,
            full_path: String::new(),
            is_verified: true,
            crc_hash: String::new(),
            md5_hash: format!("{:x}", md5::compute(bytes)),
            sha1_hash: String::new(),
            missing_from_fs: false,
            created_at: String::new(),
            updated_at: String::new(),
        }
    }

    fn client(server: &MockServer) -> RommClient {
        let cfg = Config {
            base_url: server.uri(),
            download_dir: ".".into(),
            use_https: false,
            auth: Some(AuthConfig::Bearer { token: "t".into() }),
            extras_defaults: crate::config::ExtrasDefaults::default(),
            save_sync: Default::default(),
            roms_layout: Default::default(),
            theme: crate::config::default_theme_id(),
            tui_layout: Default::default(),
        };
        RommClient::new(&cfg, false).expect("client")
    }

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "romm-fw-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn bios_dir_precedence() {
        let p = Path::new("/x");
        assert_eq!(resolve_bios_dir_from_inputs(Some(p), Some("/e"), "/d"), p);
        assert_eq!(
            resolve_bios_dir_from_inputs(None, Some(" /e "), "/d"),
            PathBuf::from("/e")
        );
        assert_eq!(
            resolve_bios_dir_from_inputs(None, Some(" "), "/d"),
            PathBuf::from("/d/bios")
        );
    }

    #[test]
    fn destination_cannot_escape() {
        let f = fw(1, "../../etc/passwd", b"x");
        let d = firmware_destination(Path::new("/b"), &f, Some("../sub"));
        assert!(d.starts_with("/b"), "{d:?}");
        assert!(!d.components().any(|c| c.as_os_str() == ".."), "{d:?}");
    }

    #[tokio::test]
    async fn list_sends_platform_filter() {
        let server = MockServer::start().await;
        let body = serde_json::to_string(&vec![fw(3, "scph5501.bin", b"abc")]).unwrap();
        Mock::given(method("GET"))
            .and(path("/api/firmware"))
            .and(query_param("platform_id", "7"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(body, "application/json"))
            .expect(1)
            .mount(&server)
            .await;
        let rows = list_firmware(&client(&server), Some(7)).await.unwrap();
        assert_eq!(rows[0].file_name, "scph5501.bin");
    }

    #[tokio::test]
    async fn sync_downloads_then_is_up_to_date_then_detects_difference() {
        let server = MockServer::start().await;
        let f = fw(3, "scph 5501.bin", b"bios-bytes");
        Mock::given(method("GET"))
            .and(path("/api/firmware/3/content/scph%205501.bin"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(b"bios-bytes".to_vec()))
            .expect(2)
            .mount(&server)
            .await;
        let dir = tmp("sync");
        let c = client(&server);

        let (o, dest) = sync_firmware_file(&c, &f, &dir, None, false).await.unwrap();
        assert_eq!(o, FirmwareOutcome::Downloaded);
        assert_eq!(std::fs::read(&dest).unwrap(), b"bios-bytes");

        let (o, _) = sync_firmware_file(&c, &f, &dir, None, false).await.unwrap();
        assert_eq!(o, FirmwareOutcome::UpToDate);

        std::fs::write(&dest, b"corrupt").unwrap();
        let (o, _) = sync_firmware_file(&c, &f, &dir, None, false).await.unwrap();
        assert_eq!(o, FirmwareOutcome::SkippedDiffers);
        assert_eq!(std::fs::read(&dest).unwrap(), b"corrupt");

        let (o, _) = sync_firmware_file(&c, &f, &dir, None, true).await.unwrap();
        assert_eq!(o, FirmwareOutcome::Downloaded);
        assert_eq!(std::fs::read(&dest).unwrap(), b"bios-bytes");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn md5_mismatch_removes_file_and_errors() {
        let server = MockServer::start().await;
        let f = fw(4, "bad.bin", b"expected");
        Mock::given(method("GET"))
            .and(path("/api/firmware/4/content/bad.bin"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(b"tampered".to_vec()))
            .mount(&server)
            .await;
        let dir = tmp("md5");
        let err = sync_firmware_file(&client(&server), &f, &dir, None, false)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("md5 mismatch"), "{err}");
        assert!(!dir.join("bad.bin").exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn missing_on_server_is_skipped_without_request() {
        let server = MockServer::start().await;
        let mut f = fw(5, "gone.bin", b"x");
        f.missing_from_fs = true;
        let dir = tmp("miss");
        let (o, _) = sync_firmware_file(&client(&server), &f, &dir, None, false)
            .await
            .unwrap();
        assert_eq!(o, FirmwareOutcome::SkippedMissingOnServer);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn upload_decodes_response() {
        let server = MockServer::start().await;
        let body = serde_json::json!({"uploaded":1,"firmware":[fw(9,"up.bin",b"u")]});
        Mock::given(method("POST"))
            .and(path("/api/firmware"))
            .and(query_param("platform_id", "7"))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .expect(1)
            .mount(&server)
            .await;
        let dir = tmp("up");
        let file = dir.join("up.bin");
        std::fs::write(&file, b"u").unwrap();
        let r = upload_firmware(&client(&server), 7, &file).await.unwrap();
        assert_eq!(r.uploaded, 1);
        let _ = std::fs::remove_dir_all(dir);
    }
}
