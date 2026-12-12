//! `preset` — embedded emulator-layout presets and save manifest generation.

use std::path::PathBuf;

use anyhow::{anyhow, Result};
use clap::{Args, Subcommand};
use serde::Serialize;

use crate::cli_presentation::CliPresentation;
use crate::commands::sync::ManifestSave;
use crate::commands::OutputFormat;
use romm_api::client::RommClient;
use romm_api::core::presets::{
    find_preset, match_saves, preset_names, scan_saves, Preset, Unmatched, PRESETS,
};
use romm_api::core::roms::fetch_roms_paginated;
use romm_api::endpoints::roms::GetRoms;
use romm_api::types::Rom;

#[derive(Args, Debug)]
#[command(
    about = "Emulator layout presets (ROM, BIOS and save directories)",
    after_help = "Examples:\n  \
      romm-cli preset list\n  \
      romm-cli preset show emudeck\n  \
      romm-cli preset manifest emudeck --out saves.json"
)]
pub struct PresetCommand {
    #[arg(long, global = true)]
    pub json: bool,

    #[command(subcommand)]
    pub action: PresetAction,
}

#[derive(Subcommand, Debug)]
pub enum PresetAction {
    /// List embedded presets.
    List,
    /// Show the directories a preset resolves to on this machine.
    Show {
        name: String,
        /// Preset root (default: `ROMM_PRESET_ROOT`, then autodetection).
        #[arg(long)]
        root: Option<PathBuf>,
    },
    /// Scan emulator save directories and generate a `sync` manifest matched to RomM ROMs by name.
    Manifest {
        name: String,
        #[arg(long)]
        root: Option<PathBuf>,
        /// Write the manifest here instead of stdout.
        #[arg(long)]
        out: Option<PathBuf>,
        /// Only match ROMs of this platform ID.
        #[arg(long)]
        platform_id: Option<u64>,
    },
}

#[derive(Serialize)]
struct UnmatchedRow {
    path: String,
    emulator: String,
    reason: Unmatched,
}

/// Saves matched to ROMs plus the ones that could not be.
pub(crate) struct ManifestBuild {
    pub(crate) rows: Vec<ManifestSave>,
    unmatched: Vec<UnmatchedRow>,
}

pub(crate) fn resolve_preset(name: &str) -> Result<&'static Preset> {
    find_preset(name).ok_or_else(|| {
        anyhow!(
            "unknown preset '{name}' (available: {})",
            preset_names().join(", ")
        )
    })
}

pub(crate) fn resolve_root(preset: &Preset, explicit: Option<&std::path::Path>) -> Result<PathBuf> {
    preset.detect_root_from_env(explicit).ok_or_else(|| {
        anyhow!(
            "preset '{}' root not found; pass --root or set ROMM_PRESET_ROOT",
            preset.name
        )
    })
}

/// Fetch every ROM (optionally of one platform) from the server.
pub(crate) async fn fetch_all_roms(
    client: &RommClient,
    platform_id: Option<u64>,
) -> Result<Vec<Rom>> {
    let req = GetRoms {
        platform_id,
        limit: Some(9999),
        offset: Some(0),
        ..Default::default()
    };
    Ok(fetch_roms_paginated(client, &req).await?.items)
}

pub(crate) fn build_manifest(
    preset: &Preset,
    root: &std::path::Path,
    roms: &[Rom],
) -> ManifestBuild {
    let (matched, unmatched) = match_saves(scan_saves(preset, root), roms);
    ManifestBuild {
        rows: matched
            .into_iter()
            .map(|m| ManifestSave {
                rom_id: m.rom_id,
                file_name: Some(m.save.file_name),
                emulator: Some(m.save.emulator.to_string()),
                path: m.save.path,
                slot: None,
            })
            .collect(),
        unmatched: unmatched
            .into_iter()
            .map(|(s, reason)| UnmatchedRow {
                path: s.path.display().to_string(),
                emulator: s.emulator.to_string(),
                reason,
            })
            .collect(),
    }
}

pub async fn handle(
    cmd: PresetCommand,
    client: &RommClient,
    presentation: CliPresentation,
) -> Result<()> {
    let json = matches!(presentation.format, OutputFormat::Json);
    match cmd.action {
        PresetAction::List => {
            if json {
                let rows: Vec<_> = PRESETS
                    .iter()
                    .map(|p| serde_json::json!({"name": p.name, "description": p.description}))
                    .collect();
                println!("{}", serde_json::to_string_pretty(&rows)?);
            } else {
                for p in PRESETS {
                    println!("{}  {}", p.name, p.description);
                }
            }
        }
        PresetAction::Show { name, root } => {
            let preset = resolve_preset(&name)?;
            let root = resolve_root(preset, root.as_deref())?;
            let saves: Vec<_> = preset
                .saves
                .iter()
                .map(|s| {
                    serde_json::json!({
                        "emulator": s.emulator,
                        "dir": root.join(s.rel_dir).display().to_string(),
                        "extensions": s.extensions,
                    })
                })
                .collect();
            let out = serde_json::json!({
                "name": preset.name,
                "root": root.display().to_string(),
                "roms_dir": preset.roms_dir(&root).display().to_string(),
                "bios_dir": preset.bios_dir(&root).display().to_string(),
                "saves": saves,
            });
            println!("{}", serde_json::to_string_pretty(&out)?);
        }
        PresetAction::Manifest {
            name,
            root,
            out,
            platform_id,
        } => {
            let preset = resolve_preset(&name)?;
            let root = resolve_root(preset, root.as_deref())?;
            let roms = fetch_all_roms(client, platform_id).await?;
            let built = build_manifest(preset, &root, &roms);
            let manifest = serde_json::to_string_pretty(&serde_json::json!({"saves": built.rows}))?;
            match &out {
                Some(path) => std::fs::write(path, manifest.as_bytes())
                    .map_err(|e| anyhow!("write {}: {e}", path.display()))?,
                None => println!("{manifest}"),
            }
            if !built.unmatched.is_empty() {
                eprintln!(
                    "{} save file(s) not matched: {}",
                    built.unmatched.len(),
                    serde_json::to_string(&built.unmatched)?
                );
            }
        }
    }
    Ok(())
}
