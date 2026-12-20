//! Embedded emulator-frontend presets: where ROMs, BIOS and saves live.
//!
//! A [`Preset`] describes a directory layout relative to a detected root
//! (for EmuDeck: `Emulation/{roms,bios,saves}`). Presets are plain data so new
//! layouts (for example Proton prefixes, see docs/cli.md)
//! are added by appending to [`PRESETS`] without touching the scanning logic.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::types::Rom;

/// Environment variable that overrides the preset root directory.
pub const PRESET_ROOT_ENV: &str = "ROMM_PRESET_ROOT";

/// Maximum directory depth scanned below an emulator save directory.
const MAX_SCAN_DEPTH: usize = 4;

/// Save files of one emulator inside a preset.
#[derive(Debug, Clone, Copy)]
pub struct SavePreset {
    /// Emulator label sent to RomM (`emulator` field of a save).
    pub emulator: &'static str,
    /// Directory relative to the preset root.
    pub rel_dir: &'static str,
    /// Lowercase file extensions (without dot) that are save files.
    pub extensions: &'static [&'static str],
    /// RomM platform `fs_slug` values this emulator handles; empty means any.
    pub platforms: &'static [&'static str],
}

/// One named layout.
#[derive(Debug, Clone, Copy)]
pub struct Preset {
    pub name: &'static str,
    pub description: &'static str,
    /// Root directory names looked up below the home and removable-media directories.
    pub root_dir_names: &'static [&'static str],
    pub roms_rel: &'static str,
    pub bios_rel: &'static str,
    pub saves: &'static [SavePreset],
}

/// EmuDeck layout (https://emudeck.github.io/save-management/steamos/save-management/).
///
/// Only emulators whose saves are plain files below `Emulation/saves/<emulator>` are
/// embedded. Directory-based or storage-based saves (Dolphin, PPSSPP, RPCS3, Yuzu,
/// Ryujinx, Cemu, Xenia, Vita3K) are not file-per-game and need a later layout type.
pub const EMUDECK: Preset = Preset {
    name: "emudeck",
    description: "EmuDeck: Emulation/{roms,bios,saves}",
    root_dir_names: &["Emulation"],
    roms_rel: "roms",
    bios_rel: "bios",
    saves: &[
        SavePreset {
            emulator: "retroarch",
            rel_dir: "saves/retroarch/saves",
            extensions: &["srm", "sav", "rtc", "mcd", "mcr"],
            platforms: &[],
        },
        SavePreset {
            emulator: "duckstation",
            rel_dir: "saves/duckstation/saves",
            extensions: &["mcd", "mcr"],
            platforms: &["psx", "ps"],
        },
        SavePreset {
            emulator: "mgba",
            rel_dir: "saves/mgba/saves",
            extensions: &["sav", "srm"],
            platforms: &["gba", "gb", "gbc"],
        },
        SavePreset {
            emulator: "melonds",
            rel_dir: "saves/melonds/saves",
            extensions: &["sav"],
            platforms: &["nds"],
        },
        SavePreset {
            emulator: "pcsx2",
            rel_dir: "saves/pcsx2/saves",
            extensions: &["ps2"],
            platforms: &["ps2"],
        },
        SavePreset {
            emulator: "rmg",
            rel_dir: "saves/RMG/saves",
            extensions: &["sra", "eep", "fla", "mpk"],
            platforms: &["n64"],
        },
    ],
};

/// Every embedded preset.
pub const PRESETS: &[Preset] = &[EMUDECK];

/// Look a preset up by case-insensitive name.
pub fn find_preset(name: &str) -> Option<&'static Preset> {
    PRESETS
        .iter()
        .find(|p| p.name.eq_ignore_ascii_case(name.trim()))
}

/// Names of all embedded presets.
pub fn preset_names() -> Vec<&'static str> {
    PRESETS.iter().map(|p| p.name).collect()
}

impl Preset {
    pub fn roms_dir(&self, root: &Path) -> PathBuf {
        root.join(self.roms_rel)
    }

    pub fn bios_dir(&self, root: &Path) -> PathBuf {
        root.join(self.bios_rel)
    }

    /// Candidate roots in priority order: `home/<name>` then `<media>/*/<name>` and
    /// `<media>/*/*/<name>` (removable media such as an SD card).
    pub fn candidate_roots(&self, home: Option<&Path>, media_base: Option<&Path>) -> Vec<PathBuf> {
        let mut out = Vec::new();
        for name in self.root_dir_names {
            if let Some(h) = home {
                out.push(h.join(name));
            }
            if let Some(m) = media_base {
                for lvl1 in sorted_subdirs(m) {
                    out.push(lvl1.join(name));
                    for lvl2 in sorted_subdirs(&lvl1) {
                        out.push(lvl2.join(name));
                    }
                }
            }
        }
        out
    }

    /// Resolve the root: explicit path, then `ROMM_PRESET_ROOT`, then the first existing candidate.
    pub fn detect_root(
        &self,
        explicit: Option<&Path>,
        env_override: Option<&str>,
        home: Option<&Path>,
        media_base: Option<&Path>,
    ) -> Option<PathBuf> {
        if let Some(p) = explicit.filter(|p| !p.as_os_str().is_empty()) {
            return Some(p.to_path_buf());
        }
        if let Some(p) = env_override.map(str::trim).filter(|s| !s.is_empty()) {
            return Some(PathBuf::from(p));
        }
        self.candidate_roots(home, media_base)
            .into_iter()
            .find(|p| p.is_dir())
    }

    /// [`Self::detect_root`] trying each home in order, then removable media.
    pub fn detect_root_in(
        &self,
        explicit: Option<&Path>,
        env_override: Option<&str>,
        homes: &[PathBuf],
        media_base: Option<&Path>,
    ) -> Option<PathBuf> {
        homes
            .iter()
            .find_map(|h| self.detect_root(explicit, env_override, Some(h), None))
            .or_else(|| self.detect_root(explicit, env_override, None, media_base))
    }

    /// [`Self::detect_root_in`] using the process environment.
    pub fn detect_root_from_env(&self, explicit: Option<&Path>) -> Option<PathBuf> {
        self.detect_root_in(
            explicit,
            std::env::var(PRESET_ROOT_ENV).ok().as_deref(),
            &home_dirs(),
            media_base().as_deref(),
        )
    }
}

/// Home directory; on Android also the shared storage, where emulators keep files.
fn home_dirs() -> Vec<PathBuf> {
    let home = dirs::home_dir();
    #[cfg(target_os = "android")]
    let shared = std::env::var_os("EXTERNAL_STORAGE").map(PathBuf::from);
    #[cfg(not(target_os = "android"))]
    let shared = None;
    home.into_iter().chain(shared).collect()
}

/// Parent of the removable media mounts (SD card).
fn media_base() -> Option<PathBuf> {
    #[cfg(target_os = "android")]
    {
        Some(PathBuf::from("/storage"))
    }
    #[cfg(not(target_os = "android"))]
    {
        std::env::var_os("USER")
            .or_else(|| std::env::var_os("LOGNAME"))
            .map(|u| PathBuf::from("/run/media").join(u))
    }
}

fn sorted_subdirs(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    v.sort();
    v
}

/// A local save file found by [`scan_saves`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FoundSave {
    pub emulator: &'static str,
    pub path: PathBuf,
    pub file_name: String,
    pub platforms: &'static [&'static str],
}

/// Find save files of every emulator of `preset` below `root`.
///
/// Missing emulator directories are skipped. Symlinks are followed (EmuDeck links
/// emulator folders to their real location); depth is capped.
pub fn scan_saves(preset: &Preset, root: &Path) -> Vec<FoundSave> {
    let mut out = Vec::new();
    for sp in preset.saves {
        collect(&root.join(sp.rel_dir), sp, 0, &mut out);
    }
    out.sort_by(|a, b| a.path.cmp(&b.path));
    out
}

fn collect(dir: &Path, sp: &SavePreset, depth: usize, out: &mut Vec<FoundSave>) {
    if depth > MAX_SCAN_DEPTH {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in rd.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect(&path, sp, depth + 1, out);
            continue;
        }
        let ext_ok = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| sp.extensions.iter().any(|x| x.eq_ignore_ascii_case(e)))
            .unwrap_or(false);
        let Some(file_name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if ext_ok && path.is_file() {
            out.push(FoundSave {
                emulator: sp.emulator,
                file_name: file_name.to_string(),
                path: path.clone(),
                platforms: sp.platforms,
            });
        }
    }
}

/// Lowercase alphanumerics of `s` with `(...)` and `[...]` tags removed.
pub fn normalize_game_name(s: &str) -> String {
    let mut depth = 0usize;
    let mut out = String::new();
    for c in s.chars() {
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' => depth = depth.saturating_sub(1),
            c if depth == 0 && c.is_alphanumeric() => out.extend(c.to_lowercase()),
            _ => {}
        }
    }
    out
}

fn file_stem(name: &str) -> &str {
    Path::new(name)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(name)
}

/// Why a save was not matched to a ROM.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Unmatched {
    NoRom,
    Ambiguous,
    DuplicateKey,
}

/// Result of matching local saves to server ROMs.
#[derive(Debug, Clone, Serialize)]
pub struct MatchedSave {
    pub rom_id: u64,
    pub save: FoundSave,
}

/// Match saves to ROMs by normalized name (save file stem vs ROM file name without extension, then display name).
///
/// A save matches only when exactly one candidate ROM remains after the emulator's
/// platform filter. At most one save per `(rom_id, file_name)` is kept.
pub fn match_saves(
    saves: Vec<FoundSave>,
    roms: &[Rom],
) -> (Vec<MatchedSave>, Vec<(FoundSave, Unmatched)>) {
    let mut by_name: HashMap<String, Vec<&Rom>> = HashMap::new();
    for rom in roms {
        for key in [
            normalize_game_name(&rom.fs_name_no_ext),
            normalize_game_name(&rom.name),
        ] {
            if key.is_empty() {
                continue;
            }
            let bucket = by_name.entry(key).or_default();
            if !bucket.iter().any(|r| r.id == rom.id) {
                bucket.push(rom);
            }
        }
    }
    let mut matched = Vec::new();
    let mut unmatched = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for save in saves {
        let key = normalize_game_name(file_stem(&save.file_name));
        let candidates: Vec<&Rom> = by_name
            .get(&key)
            .map(|v| {
                v.iter()
                    .copied()
                    .filter(|r| {
                        save.platforms.is_empty()
                            || r.platform_fs_slug
                                .as_deref()
                                .map(|s| save.platforms.iter().any(|p| p.eq_ignore_ascii_case(s)))
                                .unwrap_or(false)
                    })
                    .collect()
            })
            .unwrap_or_default();
        match candidates.as_slice() {
            [] => unmatched.push((save, Unmatched::NoRom)),
            [rom] => {
                if seen.insert((rom.id, save.file_name.clone())) {
                    matched.push(MatchedSave {
                        rom_id: rom.id,
                        save,
                    });
                } else {
                    unmatched.push((save, Unmatched::DuplicateKey));
                }
            }
            _ => unmatched.push((save, Unmatched::Ambiguous)),
        }
    }
    (matched, unmatched)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "romm-presets-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn rom(id: u64, slug: &str, fs_no_ext: &str, name: &str) -> Rom {
        let mut r: Rom = serde_json::from_value(serde_json::json!({
            "id": id, "platform_id": 1, "platform_slug": slug, "platform_fs_slug": slug,
            "platform_custom_name": null, "platform_display_name": null,
            "fs_name": format!("{fs_no_ext}.zip"), "fs_name_no_tags": fs_no_ext,
            "fs_name_no_ext": fs_no_ext, "fs_extension": "zip", "fs_path": "x",
            "fs_size_bytes": 1, "name": name, "slug": null, "summary": null,
            "path_cover_small": null, "path_cover_large": null, "url_cover": null,
            "is_unidentified": false, "is_identified": true
        }))
        .unwrap();
        r.id = id;
        r
    }

    #[test]
    fn find_is_case_insensitive() {
        assert!(find_preset(" EmuDeck ").is_some());
        assert!(find_preset("nope").is_none());
        assert_eq!(preset_names(), vec!["emudeck"]);
    }

    #[test]
    fn normalize_strips_tags_and_punctuation() {
        assert_eq!(
            normalize_game_name("Zelda - Link's Awakening (USA) [!]"),
            "zeldalinksawakening"
        );
    }

    #[test]
    fn detect_root_priority_and_media_scan() {
        let home = tmp("home");
        let media = tmp("media");
        fs::create_dir_all(media.join("card").join("Emulation")).unwrap();
        // No home Emulation: media wins.
        assert_eq!(
            EMUDECK.detect_root(None, None, Some(&home), Some(&media)),
            Some(media.join("card").join("Emulation"))
        );
        // Home Emulation exists: it wins over media.
        fs::create_dir_all(home.join("Emulation")).unwrap();
        assert_eq!(
            EMUDECK.detect_root(None, None, Some(&home), Some(&media)),
            Some(home.join("Emulation"))
        );
        // Env then explicit override.
        assert_eq!(
            EMUDECK.detect_root(None, Some("/x"), Some(&home), None),
            Some(PathBuf::from("/x"))
        );
        assert_eq!(
            EMUDECK.detect_root(Some(Path::new("/y")), Some("/x"), None, None),
            Some(PathBuf::from("/y"))
        );
        assert_eq!(EMUDECK.detect_root(None, None, None, None), None);
    }

    #[test]
    fn later_home_is_searched_before_media() {
        let first = tmp("first");
        let shared = tmp("shared");
        let media = tmp("card");
        fs::create_dir_all(shared.join("Emulation")).unwrap();
        fs::create_dir_all(media.join("sd").join("Emulation")).unwrap();
        let homes = [first, shared.clone()];
        assert_eq!(
            EMUDECK.detect_root_in(None, None, &homes, Some(&media)),
            Some(shared.join("Emulation"))
        );
        assert_eq!(
            EMUDECK.detect_root_in(None, None, &[], Some(&media)),
            Some(media.join("sd").join("Emulation"))
        );
    }

    #[test]
    fn scan_and_match_saves() {
        let root = tmp("scan");
        let ra = root.join("saves/retroarch/saves/core");
        fs::create_dir_all(&ra).unwrap();
        fs::write(ra.join("Sonic (USA).srm"), b"a").unwrap();
        fs::write(ra.join("notes.txt"), b"a").unwrap();
        fs::write(ra.join("Unknown Game.srm"), b"a").unwrap();
        let mg = root.join("saves/mgba/saves");
        fs::create_dir_all(&mg).unwrap();
        fs::write(mg.join("Metroid.sav"), b"a").unwrap();
        fs::write(mg.join("Sonic.sav"), b"a").unwrap();
        let found = scan_saves(&EMUDECK, &root);
        assert_eq!(found.len(), 4);
        let roms = vec![
            rom(1, "genesis", "Sonic", "Sonic"),
            rom(2, "gba", "Metroid", "Metroid Fusion"),
            rom(3, "gba", "Sonic", "Sonic Advance"),
        ];
        let (matched, unmatched) = match_saves(found, &roms);
        let mut ids: Vec<(u64, String)> = matched
            .iter()
            .map(|m| (m.rom_id, m.save.emulator.to_string()))
            .collect();
        ids.sort();
        // retroarch Sonic matches two roms (ambiguous); mgba Sonic is restricted to gba.
        assert_eq!(ids, vec![(2, "mgba".to_string()), (3, "mgba".to_string())]);
        assert_eq!(unmatched.len(), 2);
        assert!(unmatched
            .iter()
            .any(|(s, u)| s.file_name == "Sonic (USA).srm" && *u == Unmatched::Ambiguous));
        assert!(unmatched
            .iter()
            .any(|(s, u)| s.file_name == "Unknown Game.srm" && *u == Unmatched::NoRom));
    }
}
