# romm-cli

[![Crates.io](https://img.shields.io/crates/v/romm-cli.svg)](https://crates.io/crates/romm-cli)
[![Docs.rs](https://docs.rs/romm-cli/badge.svg)](https://docs.rs/romm-cli)

Command-line interface for scripting and automation against a [RomM](https://github.com/romm-retro/romm) server. Depends on [`romm-api`](api.md) for HTTP, config, and domain logic.

**Crate path:** `romm-cli/` in the workspace. The `romm-cli` binary is the primary user-facing tool.

---

## Install

### Cargo

```bash
cargo install romm-cli
```

For the interactive terminal UI, install the separate [`romm-tui`](tui.md) crate.

### Android (Termux)

`cargo build --release --target aarch64-linux-android -p romm-cli` with the Android NDK linker (releases ship it as `android-aarch64`), then copy the binary into Termux.

- TLS roots come from `SSL_CERT_FILE` when set, else `$PREFIX/etc/tls/cert.pem`, else the Android system store. For a private CA, point `SSL_CERT_FILE` at a bundle containing it.
- There is no OS keyring: secrets are written in clear text to `config.json` inside the Termux app sandbox.
- Run `termux-setup-storage` once so shared storage is readable. Presets look in the Termux home, then `$EXTERNAL_STORAGE`, then `/storage`; override with `ROMM_PRESET_ROOT`.
- `update` is not supported: replace the binary by hand.

### Binary releases

Prebuilt archives for Windows, Linux, and macOS are on the [Releases page](https://github.com/patricksmill/romm-cli/releases).

| Tag | Archives contain |
|-----|------------------|
| `romm-cli-v*` | `romm-cli` only |
| `romm-tui-v*` | `romm-tui` only |

Release process and versioning: [releases.md](releases.md). Changelog: [romm-cli/CHANGELOG.md](../romm-cli/CHANGELOG.md).

---

## Features

- **Scripting and automation** — resource–action subcommands with short aliases (`p`, `r`, `dl`, …)
- **JSON output** — stable `--json` on stdout for platforms, ROMs, scans, sync, and more ([json-output.md](json-output.md))
- **Authentication** — `romm-cli auth` for login/logout without re-running `init`
- **Upload and scan** — chunked ROM upload with optional post-upload library scan ([scan-after-upload.md](scan-after-upload.md))
- **Save sync** — device registration, plan, and run from a local manifest ([save-sync.md](save-sync.md))
- **Downloads** — `download extras` for covers, manuals, and sibling content
- **Metadata editing** — search, match, edit, and unmatch game metadata ([metadata-editing.md](metadata-editing.md))
- **Cache utilities** — inspect and clear on-disk ROM/metadata caches
- **Self-update** — interactive update check against GitHub `romm-cli-v*` releases
- **Shell completions** — bash, zsh, fish, PowerShell, Elvish (see below)

---

## Configuration

Run the setup wizard:

```bash
romm-cli init
```

Full details (environment variables, precedence, custom paths, keyring): **[romm-api configuration](api.md#configuration)**.

**Auth troubleshooting:** [troubleshooting-auth.md](troubleshooting-auth.md).

---

## Usage

Run `romm-cli --help` or `romm-cli <command> --help` for the full flag list. Many subcommands have short aliases (e.g. `setup` for `init`, `p` for `platforms`, `r` for `roms`, `dl` for `download`).

### Common commands

```bash
# List platforms
romm-cli platforms

# Search ROMs and print JSON (`roms` lists by default)
romm-cli roms --search-term "zelda" --json

# Upload a ROM, then optionally rescan the library on the server
romm-cli roms upload --platform <slug-or-name> path/to/rom.bin --scan
romm-cli roms upload --platform <slug-or-name> ./folder --scan --wait

# Download covers, manuals, and sibling updates/DLC for one game
romm-cli download extras <rom-id>

# Metadata: search, match, edit, unmatch (RomM 4.8+)
romm-cli roms metadata search <rom-id> --query "zelda"
romm-cli roms metadata match <rom-id> --igdb-id 1234
romm-cli roms metadata edit <rom-id> --summary "My note"

# Trigger a full library scan; optional --wait
romm-cli scan
romm-cli scan --wait --wait-timeout-secs 3600

# Save sync (RomM 4.9.0-alpha.2+)
romm-cli sync device register --name "My Handheld" --sync-mode api
romm-cli sync plan --device-id <device-id> --manifest ./sync-manifest.json
romm-cli sync run --device-id <device-id> --manifest ./sync-manifest.json

# Self-update
romm-cli update

# Cache utilities
romm-cli cache path
romm-cli cache info
romm-cli cache clear

# Rotate credentials without re-entering ROM path/base URL
romm-cli auth status
romm-cli auth login --token-file ~/.romm-token
romm-cli auth login --pairing-code ABCD1234
romm-cli auth logout
```

On interactive startup, `romm-cli` checks for newer releases and can prompt to update. Disable with `ROMM_CHECK_UPDATES=false` (see [api.md](api.md#environment-variables)).

### Post-upload library scan

After chunked uploads, RomM needs a **library scan** before new games appear in search and the TUI. See [scan-after-upload.md](scan-after-upload.md).

### Save sync

Save sync uses RomM sync endpoints from the `4.9.0-alpha.2` pre-release onward. See [save-sync.md](save-sync.md) for manifest schema and conflict handling.

### Metadata editing

Match and edit game metadata from the CLI or TUI. Requires RomM 4.8+. See [metadata-editing.md](metadata-editing.md).

### Configuration (`config`)

Inspect and persist local settings (approach D: file + env + source attribution):

```bash
romm-cli config path
romm-cli config show --sources --json
romm-cli config set theme dracula
romm-cli config env-map save_sync.device_id
romm-cli config reset --yes
```

`config set` writes **`config.json` only**; environment variables still override at runtime. Use `config show --file` for on-disk JSON without env merge.

### Saves (`saves`)

Per-game save management (matches TUI game-detail Saves tab):

```bash
romm-cli saves list --rom-id 42 --json
romm-cli saves get 9
romm-cli saves download 9 --output ./game.sav [--overwrite]
romm-cli saves upload --rom-id 42 ./save.srm --emulator retroarch
```

### Firmware / BIOS (`firmware`, alias `bios`)

Verified against RomM 5.5.2 (`GET /api/firmware`, `GET /api/firmware/{id}/content/{file_name}`, `POST /api/firmware?platform_id=`).

```bash
romm-cli firmware list [--platform-id 12] [--json]
romm-cli firmware download [--platform-id 12] [--id 3] [--dir ~/Emulation/bios] [--platform-dirs] [--overwrite]
romm-cli firmware upload --platform-id 12 ./scph5501.bin
```

- BIOS directory, first match wins: `--dir`, env `ROMM_BIOS_DIR`, `{download_dir}/bios`. Files are written flat (`<dir>/<file_name>`); `--platform-dirs` uses `<dir>/<platform fs_slug>/<file_name>`. Server file names are sanitized and cannot escape the directory.
- A local file with the server's size and MD5 is left untouched; a differing file is kept unless `--overwrite`; firmware reported `missing_from_fs` is skipped.
- The MD5 is verified after download; on mismatch the file is removed and the command fails.

### Presets (`preset`)

A preset names a ROM, BIOS and save layout so you do not spell out every path. Embedded: `emudeck` (`Emulation/{roms,bios,saves}`, layout taken from the EmuDeck save-management docs).

```bash
romm-cli preset list
romm-cli preset show emudeck                  # resolved roms/bios/save dirs
romm-cli preset manifest emudeck --out saves.json
romm-cli firmware download --preset emudeck   # BIOS into Emulation/bios
```

The preset root is `--root`, else `ROMM_PRESET_ROOT`, else the first existing of `~/Emulation` and `/run/media/$USER/*/Emulation` (SD card).

`preset manifest` scans the emulator save folders (RetroArch, DuckStation, mGBA, melonDS, PCSX2, RMG: plain save files only), matches each file to a RomM ROM by normalized name (save file stem against the ROM file name, tags such as `(USA)` ignored, restricted to the emulator's platforms), and writes a `sync` manifest. Files with no or several candidate ROMs are listed on stderr and left out. Matching is by name only: a save file does not share a hash with its ROM, so hash matching is not implemented.

Not covered yet: directory-based or storage-based saves (Dolphin, PPSSPP, RPCS3, Yuzu, Ryujinx, Cemu, Xenia, Vita3K).

#### Extending presets (Proton prefixes: design only, not implemented)

Presets are plain data in `romm-api/src/core/presets.rs` (`PRESETS`). A Proton/Wine layout needs two additions, deliberately not built yet:

- a per-game root: saves live under `<steam library>/steamapps/compatdata/<appid>/pfx/drive_c/users/steamuser/...`, so the root becomes a set of prefixes discovered from the Steam library folders, and each save rule gets a path template relative to the prefix;
- a game identity step: the Steam app ID (or folder name) has to be mapped to a RomM ROM through a user-maintained mapping file, since there is no file-name match to rely on.

### Periodic sync (`periodic`)

One-shot command for a timer: syncs ROMs, BIOS and saves, each step independently; the exit status is non-zero if any step failed.

```bash
romm-cli periodic --preset emudeck --device-id <device-id>
romm-cli periodic --roms-dir /srv/romm/library/roms --no-saves
```

- ROMs go to `<roms-dir>/<platform fs_slug>/<file>` (override per platform with `ROMM_ROMS_PLATFORM_DIR_<id>`). That is the RomM library layout, so `--roms-dir` may point at the RomM `library/roms` folder: a file is downloaded only when it is absent or its size (and MD5, when the server reports one) differs; downloads use a `.romm-part` file renamed after a size check. Multi-file ROMs are skipped and counted.
- BIOS: same rules as `firmware download` (existing differing files are kept).
- Saves: manifest from `--manifest` or generated from `--preset`; `--conflict` defaults to `skip` (unattended). Saves the server has newer are written to the save download dir (`--save-download-dir`, else the configured save dir), not over the emulator file.

Sample systemd user units (`~/.config/systemd/user/`):

```ini
# romm-sync.service
[Unit]
Description=RomM sync (ROMs, BIOS, saves)
Wants=network-online.target
After=network-online.target

[Service]
Type=oneshot
ExecStart=%h/.cargo/bin/romm-cli periodic --preset emudeck

# romm-sync.timer
[Unit]
Description=Run the RomM sync every 30 minutes

[Timer]
OnBootSec=5min
OnUnitActiveSec=30min
Persistent=true

[Install]
WantedBy=timers.target
```

Enable with `systemctl --user enable --now romm-sync.timer`. Adjust `ExecStart` to where `romm-cli` is installed; credentials come from the normal configuration.

### Collections (`collections`)

List and manage library collections:

```bash
romm-cli collections list --type all --json
romm-cli collections get 3 --type manual
romm-cli collections delete 2 --type smart --yes
```

---

## JSON output

Commands that support `--json` emit stable, machine-readable JSON on stdout. Progress and status go to stderr. See [json-output.md](json-output.md) for field reference and versioning policy.

---

## Exit codes

| Code | Meaning | Typical cause |
|------|---------|---------------|
| 0 | Success | Command completed (including user-cancelled downloads) |
| 1 | General failure | Unexpected error, app-level validation |
| 2 | Usage error | Invalid flags or arguments (clap) |
| 3 | Config / auth | Missing `API_BASE_URL`, bad credentials |
| 4 | API / network | Server errors, connection failures, download failures |

Example:

```bash
romm-cli platforms
case $? in
  0) echo ok ;;
  3) echo "fix config or auth" ;;
  4) echo "API or network issue" ;;
  *) echo "other failure" ;;
esac
```

Errors are printed to stderr with actionable hints (for example, suggesting `romm-cli init` or `romm-cli auth`).

---

## Shell completions

Tab completion is available for bash, zsh, fish, PowerShell, and Elvish. Generate scripts at install time with `romm-cli completions <shell>`:

```bash
romm-cli completions bash
romm-cli completions zsh
romm-cli completions fish
romm-cli completions powershell
romm-cli completions elvish
```

**Bash** — user install:

```bash
mkdir -p ~/.local/share/bash-completion/completions
romm-cli completions bash > ~/.local/share/bash-completion/completions/romm-cli
```

**Zsh** — clap generates `_romm-cli` (underscore prefix required):

```bash
mkdir -p ~/.zfunc
romm-cli completions zsh > ~/.zfunc/_romm-cli
# Add to ~/.zshrc before compinit:
# fpath=(~/.zfunc $fpath); autoload -Uz compinit; compinit
```

**Fish**:

```bash
romm-cli completions fish > ~/.config/fish/completions/romm-cli.fish
```

**PowerShell**:

```powershell
romm-cli completions powershell > $PROFILE.CurrentUserCurrentHost
```

Start a new shell session after installing completions.

---

## Library use

The `romm-cli` crate re-exports `romm_api` modules for backward compatibility with existing crates.io consumers:

```rust
use romm_cli::client::RommClient;
use romm_cli::config::load_config;
```

New embedders should depend on [`romm-api`](api.md) directly.

---

## Related documentation

- [Changelog](../romm-cli/CHANGELOG.md)
- [romm-api](api.md) — configuration, HTTP client, errors
- [romm-tui](tui.md) — terminal UI
- [Save sync](save-sync.md)
- [Post-upload library scan](scan-after-upload.md)
- [JSON output](json-output.md)
