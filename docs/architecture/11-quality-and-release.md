# 11. Quality and release

[CI](../../.github/workflows/ci.yml) runs the app checks on Windows for pull requests and
pushes to main. Use the repository's [Bun](../../.bun-version) and
[Rust](../../rust-toolchain.toml) versions. [Contributing](../../CONTRIBUTING.md) covers
commit conventions and merging.

| Check | Local equivalent |
| --- | --- |
| Frontend, repository root | `bun install --frozen-lockfile`, `bunx tsc --noEmit`, `bun test`, `bun run build` |
| Rust, from `src-tauri/` | `cargo fmt --check`, `cargo clippy --all-targets --locked -- -D warnings`, `cargo test --locked` |
| [Commitlint](../../.github/workflows/commitlint.yml) | `bun run commitlint -- --from origin/main --to HEAD --verbose` for the branch; check the PR title too |

A browser preview cannot establish that Windows capture or native commands work. For a
change to recording, exercise start, target loss and recovery, stop and playback of the
saved file. Verify audio and log alignment separately. For window changes run the
[Windows checks](../windows-window-lifecycle.md). Record the environment, actual results
and any untested cases in a [trial report](../spikes/README.md).

## From a merge to an installed update

1. Follow [the release rules](../../AGENTS.md#shipping-app-updates) for app changes.
   Keep the package, Tauri and Cargo versions together. Documentation alone needs no
   version bump, installer or release.
2. The [Release workflow](../../.github/workflows/release.yml) accepts a `v*` tag push
   or a manual dispatch with `tag_name`. It prepares [Node](../node-runtime-bundling.md)
   and [FFmpeg](../ffmpeg.md) and builds the Windows NSIS bundle with updater artifacts.
3. The workflow creates a **draft**. Verify the installer, signature and `latest.json`
   before publishing. A green build by itself does not make an update available.
4. [Tauri configuration](../../src-tauri/tauri.conf.json) supplies the updater public
   key and the fork's latest-release endpoint. [Layout](../../src/components/app/Layout.tsx)
   gates automatic checks on Tauri, loaded settings, the update preference and session
   guards. [app-updater.ts](../../src/services/app-updater.ts) checks, downloads and
   installs an available update, then requests relaunch.

If a client sees no update, compare installed and published versions, the published
manifest and the configured endpoint. Do not point the fork at upstream releases.
A signing-key change needs a separate trust transition as described in the release rules.
