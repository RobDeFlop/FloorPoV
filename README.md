# FloorPoV

> Windows desktop recording and combat-log analysis for World of Warcraft.

[![Latest release](https://img.shields.io/github/v/release/RobDeFlop/FloorPoV?include_prereleases&label=release)](https://github.com/RobDeFlop/FloorPoV/releases)
[![Release workflow](https://github.com/RobDeFlop/FloorPoV/actions/workflows/release.yml/badge.svg)](https://github.com/RobDeFlop/FloorPoV/actions/workflows/release.yml)
[![License](https://img.shields.io/badge/license-GPLv3-green.svg)](LICENSE)
[![Platform](https://img.shields.io/badge/platform-Windows-lightgrey.svg)](https://github.com/RobDeFlop/FloorPoV/releases)

FloorPoV records World of Warcraft gameplay and places important combat events on the video timeline. Use it to review Mythic+ runs, raid progression, and PvP matches.

This project is currently in beta and supports Windows 10 and Windows 11.

![Video analysis of The Coiled Altar with raid footage, timeline markers, and a timestamped event list](docs/screenshots/video-analysis.webp)

![Log analysis of the same encounter with event counts and timestamps for deaths and Bloodlust](docs/screenshots/log-analysis.webp)

## Features

- Automatic event markers for player deaths, kills, interrupts, dispels, and boss encounters.
- Manual timeline markers with configurable global hotkeys.
- Automatic recording when Mythic+, raid, or PvP combat begins.
- FFmpeg-based H.264/MP4 recording with hardware encoder support when available.
- Optional desktop and game audio capture through WASAPI loopback.
- Recording library organized by Mythic+, raid, and PvP game modes.
- WarcraftLogs one-shot combat-log uploads and live logging.
- Sidecar `.meta.json` files that preserve event metadata for later playback.

## Download and install

Download the latest Windows installer from the [GitHub Releases page](https://github.com/RobDeFlop/FloorPoV/releases), then run the installer.

FloorPoV bundles the Node.js parser runtime and FFmpeg. End users do not need to install Node.js or FFmpeg separately.

After installation:

1. Open FloorPoV and select your World of Warcraft folder in **Settings**.
2. Make sure WoW is producing a `Logs\WoWCombatLog*.txt` file before using combat detection, automatic recording, or live WarcraftLogs upload.
3. Configure your recording, audio, and manual-marker hotkey settings.

Beta releases may contain unfinished features or regressions. Please report reproducible problems through the [issue tracker](https://github.com/RobDeFlop/FloorPoV/issues).

## How it works

FloorPoV records your screen or selected window while monitoring the WoW combat log. Matching events are emitted as markers and saved with the recording:

- Kills and deaths: jump directly to important combat moments.
- Boss encounters: review raid progression and encounter timing.
- Interrupts and dispels: analyze key moments in Mythic+ and PvP.
- Manual markers: flag any moment with a global hotkey.
- WarcraftLogs: upload an existing combat log or start a live upload.

## Development

### Technology

| Layer | Technology |
| --- | --- |
| Desktop framework | Tauri 2 with a Rust backend |
| Frontend | React 19, TypeScript, Tailwind CSS, and Vite |
| Screen capture | FFmpeg Desktop Duplication (`ddagrab`) |
| Audio capture | WASAPI system loopback |

### Prerequisites

For local development, use Windows 10 or Windows 11 with:

- [Bun](https://bun.sh/)
- [Rust](https://rustup.rs/)
- PowerShell

The preparation scripts download the pinned Windows Node.js and FFmpeg binaries into `src-tauri/bin/`. They are required before running or building the Tauri application, but do not need to be installed globally.

### Run locally

From PowerShell:

```powershell
git clone https://github.com/RobDeFlop/FloorPoV.git
Set-Location FloorPoV

bun install
bun run prepare:node-runtime
bun run prepare:ffmpeg
bun run tauri dev
```

### Development commands

```powershell
# Local frontend and Rust checks, including the frontend build
bun run check -Full

# Frontend development
bun run dev
bun run build
bunx tsc --noEmit

# Full Tauri application
bun run tauri dev
bun run tauri build

# Rust workspace checks
bun scripts/check-workspace.ts
cargo check --workspace --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo fmt --all --check
cargo test --workspace --locked
```

### Architecture, runtime and release documentation

- [Architecture and decisions](docs/architecture/README.md)
- [Bundled Node.js runtime](docs/node-runtime-bundling.md)
- [Bundled FFmpeg binary](docs/ffmpeg.md)
- [Quality and release](docs/architecture/11-quality-and-release.md)
- [Coding guidelines](docs/coding-guidelines.md)

Run `bun run release:check` to check the local version and updater settings. The GitHub release workflow creates a draft. Check the Windows NSIS installer, signature and `latest.json` before publishing.

## Contributing

Bug reports, feature requests, and pull requests are welcome. Please check the [open issues](https://github.com/RobDeFlop/FloorPoV/issues) before starting work and follow the repository's [contribution guide](CONTRIBUTING.md) and [coding guidelines](docs/coding-guidelines.md).

## Credits

[@MarcosLorejan](https://github.com/MarcosLorejan) developed improvements to recording, playback and analyzing features in [his FloorPoV fork](https://github.com/MarcosLorejan/FloorPoV/tree/b14735ffced226151bc3c08aad14048e990593a6). [PR #15](https://github.com/RobDeFlop/FloorPoV/pull/15/commits) lists his original commits. [PR #17](https://github.com/RobDeFlop/FloorPoV/pull/17) integrated that work into FloorPoV for version 0.2.0.

## License

FloorPoV is licensed under the [GNU General Public License v3.0](LICENSE).
