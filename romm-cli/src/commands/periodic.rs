//! `periodic` — one-shot ROM, BIOS and save sync meant for a systemd user timer or cron.
//!
//! Each step runs independently; a failing step never prevents the others, and the
//! exit status is non-zero when any step failed.

use std::path::PathBuf;

use anyhow::{anyhow, Result};
use clap::Args;
use serde::Serialize;

use crate::cli_presentation::CliPresentation;
use crate::commands::preset::{build_manifest, fetch_all_roms, resolve_preset, resolve_root};
use crate::commands::sync::{
    preflight_save_sync_compatibility, prepare_saves, run_prepared, ConflictPolicy, ManifestSave,
};
use crate::commands::OutputFormat;
use romm_api::client::RommClient;
use romm_api::config::{load_config, resolved_save_dir};
use romm_api::core::firmware::{
    list_firmware, resolve_bios_dir, sync_firmware_file, FirmwareOutcome,
};
use romm_api::core::presets::Preset;
use romm_api::core::rom_sync::{rom_destination, sync_rom_file, RomOutcome};
use romm_api::types::Rom;

#[derive(Args, Debug)]
#[command(
    about = "Sync ROMs, BIOS and saves once (for a systemd timer)",
    after_help = "Examples:\n  \
      romm-cli periodic --preset emudeck --device-id <id>\n  \
      romm-cli periodic --roms-dir /srv/romm/library/roms --no-saves\n\
      A sample systemd user unit and timer are in docs/cli.md."
)]
pub struct PeriodicCommand {
    #[arg(long, global = true)]
    pub json: bool,

    /// Layout preset providing default ROM, BIOS and save locations.
    #[arg(long)]
    pub preset: Option<String>,
    /// Preset root (default: `ROMM_PRESET_ROOT`, then autodetection).
    #[arg(long, requires = "preset")]
    pub root: Option<PathBuf>,
    /// ROM directory, laid out as `<dir>/<platform fs_slug>/<file>` (may be the RomM library).
    #[arg(long)]
    pub roms_dir: Option<PathBuf>,
    /// BIOS directory (default: preset, then `ROMM_BIOS_DIR`, then `{download_dir}/bios`).
    #[arg(long)]
    pub bios_dir: Option<PathBuf>,
    /// Save manifest (see docs/save-sync.md); default: generated from the preset.
    #[arg(long)]
    pub manifest: Option<PathBuf>,
    /// Sync device ID (default: `save_sync.device_id` from the configuration).
    #[arg(long)]
    pub device_id: Option<String>,
    /// Folder for saves downloaded from the server (default: configured save dir).
    #[arg(long)]
    pub save_download_dir: Option<PathBuf>,
    /// Conflict policy; unattended runs default to skip.
    #[arg(long, value_enum, default_value_t = ConflictPolicy::Skip)]
    pub conflict: ConflictPolicy,
    /// Restrict ROM and BIOS sync to one platform ID.
    #[arg(long)]
    pub platform_id: Option<u64>,
    #[arg(long)]
    pub no_roms: bool,
    #[arg(long)]
    pub no_bios: bool,
    #[arg(long)]
    pub no_saves: bool,
}

#[derive(Serialize, Default)]
struct RomCounts {
    downloaded: u64,
    up_to_date: u64,
    skipped_multi_file: u64,
    failed: u64,
}

#[derive(Serialize, Default)]
struct BiosCounts {
    downloaded: u64,
    up_to_date: u64,
    skipped_differs: u64,
    skipped_missing_on_server: u64,
    failed: u64,
}

#[derive(Serialize, Default)]
struct Report {
    #[serde(skip_serializing_if = "Option::is_none")]
    roms: Option<RomCounts>,
    #[serde(skip_serializing_if = "Option::is_none")]
    bios: Option<BiosCounts>,
    #[serde(skip_serializing_if = "Option::is_none")]
    saves: Option<serde_json::Value>,
    errors: Vec<String>,
}

pub async fn handle(
    cmd: PeriodicCommand,
    client: &RommClient,
    presentation: CliPresentation,
) -> Result<()> {
    let cfg = load_config().map_err(|e| anyhow!("{e}"))?;
    let preset: Option<&'static Preset> = cmd.preset.as_deref().map(resolve_preset).transpose()?;
    let root = match preset {
        Some(p) => Some(resolve_root(p, cmd.root.as_deref())?),
        None => None,
    };

    let roms_dir = cmd
        .roms_dir
        .clone()
        .or_else(|| preset.zip(root.as_ref()).map(|(p, r)| p.roms_dir(r)))
        .unwrap_or_else(|| PathBuf::from(&cfg.download_dir));
    let preset_bios = preset.zip(root.as_ref()).map(|(p, r)| p.bios_dir(r));
    let bios_dir = resolve_bios_dir(
        cmd.bios_dir.as_deref().or(preset_bios.as_deref()),
        &cfg.download_dir,
    );

    let mut report = Report::default();
    let mut roms: Option<Vec<Rom>> = None;

    if !cmd.no_roms || (!cmd.no_saves && cmd.manifest.is_none() && preset.is_some()) {
        match fetch_all_roms(client, cmd.platform_id).await {
            Ok(list) => roms = Some(list),
            Err(e) => report.errors.push(format!("list roms: {e:#}")),
        }
    }

    if !cmd.no_roms {
        if let Some(list) = &roms {
            let mut c = RomCounts::default();
            for rom in list {
                let outcome = match rom_destination(&cfg.roms_layout, &roms_dir, rom) {
                    Ok(dest) => sync_rom_file(client, rom, &dest).await,
                    Err(e) => Err(e),
                };
                match outcome {
                    Ok(RomOutcome::Downloaded) => c.downloaded += 1,
                    Ok(RomOutcome::UpToDate) => c.up_to_date += 1,
                    Ok(RomOutcome::SkippedMultiFile) => c.skipped_multi_file += 1,
                    Err(e) => {
                        c.failed += 1;
                        report
                            .errors
                            .push(format!("rom {} ({}): {e}", rom.id, rom.fs_name));
                    }
                }
            }
            report.roms = Some(c);
        }
    }

    if !cmd.no_bios {
        match bios_step(client, &bios_dir, cmd.platform_id).await {
            Ok((c, errs)) => {
                report.bios = Some(c);
                report.errors.extend(errs);
            }
            Err(e) => report.errors.push(format!("bios: {e:#}")),
        }
    }

    if !cmd.no_saves {
        match saves_step(&cmd, client, &cfg, preset, root.as_deref(), roms.as_deref()).await {
            Ok(v) => report.saves = v,
            Err(e) => report.errors.push(format!("saves: {e:#}")),
        }
    }

    emit(presentation.format, &report)?;
    if report.errors.is_empty() {
        Ok(())
    } else {
        Err(anyhow!(
            "periodic sync finished with {} error(s)",
            report.errors.len()
        ))
    }
}

async fn bios_step(
    client: &RommClient,
    bios_dir: &std::path::Path,
    platform_id: Option<u64>,
) -> Result<(BiosCounts, Vec<String>)> {
    let rows = list_firmware(client, platform_id).await?;
    let mut c = BiosCounts::default();
    let mut errs = Vec::new();
    for fw in &rows {
        match sync_firmware_file(client, fw, bios_dir, None, false).await {
            Ok((FirmwareOutcome::Downloaded, _)) => c.downloaded += 1,
            Ok((FirmwareOutcome::UpToDate, _)) => c.up_to_date += 1,
            Ok((FirmwareOutcome::SkippedDiffers, _)) => c.skipped_differs += 1,
            Ok((FirmwareOutcome::SkippedMissingOnServer, _)) => c.skipped_missing_on_server += 1,
            Err(e) => {
                c.failed += 1;
                errs.push(format!("firmware {}: {e}", fw.file_name));
            }
        }
    }
    Ok((c, errs))
}

async fn saves_step(
    cmd: &PeriodicCommand,
    client: &RommClient,
    cfg: &romm_api::config::Config,
    preset: Option<&Preset>,
    root: Option<&std::path::Path>,
    roms: Option<&[Rom]>,
) -> Result<Option<serde_json::Value>> {
    let rows: Vec<ManifestSave> = match (&cmd.manifest, preset.zip(root)) {
        (Some(path), _) => {
            let raw = std::fs::read_to_string(path)
                .map_err(|e| anyhow!("read manifest {}: {e}", path.display()))?;
            let v: serde_json::Value = serde_json::from_str(&raw)?;
            serde_json::from_value(v.get("saves").cloned().unwrap_or_default())?
        }
        (None, Some((p, r))) => {
            let roms = roms.ok_or_else(|| anyhow!("ROM list unavailable, cannot match saves"))?;
            build_manifest(p, r, roms).rows
        }
        (None, None) => return Ok(None),
    };
    if rows.is_empty() {
        return Ok(Some(serde_json::json!({"saves": 0})));
    }
    let device_id = cmd
        .device_id
        .clone()
        .or_else(|| cfg.save_sync.device_id.clone())
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| anyhow!("no device id: pass --device-id or set save_sync.device_id"))?;
    preflight_save_sync_compatibility(client, OutputFormat::Text).await?;
    let base = match &cmd.manifest {
        Some(m) => m.parent().map(|p| p.to_path_buf()).unwrap_or_default(),
        None => PathBuf::new(),
    };
    let prepared = prepare_saves(rows, &base)?;
    let download_dir = cmd
        .save_download_dir
        .clone()
        .unwrap_or_else(|| resolved_save_dir(cfg));
    let summary = run_prepared(client, &device_id, &prepared, download_dir, cmd.conflict).await?;
    if summary.counts.failed > 0 || summary.hard_conflict {
        return Err(anyhow!(
            "{} save operation(s) failed (session {})",
            summary.counts.failed,
            summary.session_id
        ));
    }
    Ok(Some(serde_json::json!({
        "session_id": summary.session_id,
        "counts": summary.counts,
    })))
}

fn emit(format: OutputFormat, report: &Report) -> Result<()> {
    match format {
        OutputFormat::Json => println!("{}", serde_json::to_string_pretty(report)?),
        OutputFormat::Text => {
            if let Some(r) = &report.roms {
                println!(
                    "roms: downloaded={} up_to_date={} skipped_multi_file={} failed={}",
                    r.downloaded, r.up_to_date, r.skipped_multi_file, r.failed
                );
            }
            if let Some(b) = &report.bios {
                println!(
                    "bios: downloaded={} up_to_date={} skipped_differs={} skipped_missing_on_server={} failed={}",
                    b.downloaded, b.up_to_date, b.skipped_differs, b.skipped_missing_on_server, b.failed
                );
            }
            if let Some(s) = &report.saves {
                println!("saves: {s}");
            }
            for e in &report.errors {
                eprintln!("error: {e}");
            }
        }
    }
    Ok(())
}
