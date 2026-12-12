//! `firmware` — list, download (BIOS placement), and upload firmware files.

use std::collections::HashMap;
use std::path::PathBuf;

use anyhow::{anyhow, Result};
use clap::{Args, Subcommand};
use serde::Serialize;

use crate::cli_presentation::CliPresentation;
use crate::commands::preset::{resolve_preset, resolve_root};
use crate::commands::OutputFormat;
use romm_api::client::RommClient;
use romm_api::config::load_config;
use romm_api::core::firmware::{
    list_firmware, resolve_bios_dir, sync_firmware_file, upload_firmware, FirmwareOutcome,
};
use romm_api::endpoints::platforms::ListPlatforms;

#[derive(Args, Debug)]
#[command(
    about = "List, download, and upload firmware (BIOS) files",
    after_help = "Examples:\n  \
      romm-cli firmware list --platform-id 12\n  \
      romm-cli firmware download --dir ~/Emulation/bios\n  \
      romm-cli firmware upload --platform-id 12 ./scph5501.bin"
)]
pub struct FirmwareCommand {
    #[arg(long, global = true)]
    pub json: bool,

    #[command(subcommand)]
    pub action: FirmwareAction,
}

#[derive(Subcommand, Debug)]
pub enum FirmwareAction {
    /// List firmware (`GET /api/firmware`).
    List {
        /// Only this platform.
        #[arg(long)]
        platform_id: Option<u64>,
    },
    /// Download firmware into the emulator BIOS directory.
    ///
    /// Files already present with the same size and MD5 are left untouched.
    Download {
        /// Only this platform.
        #[arg(long)]
        platform_id: Option<u64>,
        /// Only this firmware ID.
        #[arg(long)]
        id: Option<u64>,
        /// BIOS directory (default: `ROMM_BIOS_DIR`, else `{download_dir}/bios`).
        #[arg(long)]
        dir: Option<PathBuf>,
        /// Use the BIOS directory of a preset (see `romm-cli preset list`) when --dir is absent.
        #[arg(long)]
        preset: Option<String>,
        /// Preset root (default: `ROMM_PRESET_ROOT`, then autodetection).
        #[arg(long, requires = "preset")]
        root: Option<PathBuf>,
        /// Place each file in a `<platform fs_slug>` subdirectory.
        #[arg(long)]
        platform_dirs: bool,
        /// Replace local files that differ from the server copy.
        #[arg(long)]
        overwrite: bool,
    },
    /// Upload firmware files to a platform (`POST /api/firmware`).
    Upload {
        #[arg(long)]
        platform_id: u64,
        #[arg(required = true)]
        files: Vec<PathBuf>,
    },
}

#[derive(Serialize)]
struct DownloadRow {
    id: u64,
    file_name: String,
    path: String,
    outcome: FirmwareOutcome,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

pub async fn handle(
    cmd: FirmwareCommand,
    client: &RommClient,
    presentation: CliPresentation,
) -> Result<()> {
    let format = presentation.format;
    match cmd.action {
        FirmwareAction::List { platform_id } => {
            let rows = list_firmware(client, platform_id).await?;
            match format {
                OutputFormat::Json => println!("{}", serde_json::to_string_pretty(&rows)?),
                OutputFormat::Text if rows.is_empty() => println!("No firmware."),
                OutputFormat::Text => {
                    for f in &rows {
                        println!(
                            "{}  platform={}  {}  {} bytes  md5={}{}",
                            f.id,
                            f.platform_id,
                            f.file_name,
                            f.file_size_bytes,
                            f.md5_hash,
                            if f.missing_from_fs { "  MISSING" } else { "" }
                        );
                    }
                }
            }
        }
        FirmwareAction::Download {
            platform_id,
            id,
            dir,
            preset,
            root,
            platform_dirs,
            overwrite,
        } => {
            let cfg = load_config().map_err(|e| anyhow!("{e}"))?;
            let preset_dir = match (&dir, preset.as_deref()) {
                (None, Some(name)) => {
                    let p = resolve_preset(name)?;
                    Some(p.bios_dir(&resolve_root(p, root.as_deref())?))
                }
                _ => None,
            };
            let bios_dir =
                resolve_bios_dir(dir.as_deref().or(preset_dir.as_deref()), &cfg.download_dir);
            let mut rows = list_firmware(client, platform_id).await?;
            if let Some(id) = id {
                rows.retain(|f| f.id == id);
                if rows.is_empty() {
                    return Err(anyhow!("no firmware with id {id}"));
                }
            }
            let slugs: HashMap<u64, String> = if platform_dirs {
                client
                    .call(&ListPlatforms)
                    .await?
                    .into_iter()
                    .map(|p| (p.id, p.fs_slug))
                    .collect()
            } else {
                HashMap::new()
            };
            let mut out = Vec::new();
            let mut failed = 0usize;
            for fw in &rows {
                let sub = if platform_dirs {
                    Some(
                        slugs
                            .get(&fw.platform_id)
                            .map(String::as_str)
                            .unwrap_or("unknown"),
                    )
                } else {
                    None
                };
                match sync_firmware_file(client, fw, &bios_dir, sub, overwrite).await {
                    Ok((outcome, path)) => out.push(DownloadRow {
                        id: fw.id,
                        file_name: fw.file_name.clone(),
                        path: path.display().to_string(),
                        outcome,
                        error: None,
                    }),
                    Err(e) => {
                        failed += 1;
                        out.push(DownloadRow {
                            id: fw.id,
                            file_name: fw.file_name.clone(),
                            path: String::new(),
                            outcome: FirmwareOutcome::SkippedMissingOnServer,
                            error: Some(e.to_string()),
                        });
                    }
                }
            }
            match format {
                OutputFormat::Json => println!("{}", serde_json::to_string_pretty(&out)?),
                OutputFormat::Text => {
                    for r in &out {
                        match &r.error {
                            Some(e) => println!("{}  FAILED  {e}", r.file_name),
                            None => println!("{}  {:?}  {}", r.file_name, r.outcome, r.path),
                        }
                    }
                }
            }
            if failed > 0 {
                return Err(anyhow!("{failed} firmware file(s) failed"));
            }
        }
        FirmwareAction::Upload { platform_id, files } => {
            let mut uploaded = 0u64;
            for f in &files {
                if !f.is_file() {
                    return Err(anyhow!("not a file: {}", f.display()));
                }
                uploaded += upload_firmware(client, platform_id, f).await?.uploaded;
            }
            match format {
                OutputFormat::Json => println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "platform_id": platform_id,
                        "uploaded": uploaded,
                    }))?
                ),
                OutputFormat::Text => println!("Uploaded {uploaded} firmware file(s)"),
            }
        }
    }
    Ok(())
}
