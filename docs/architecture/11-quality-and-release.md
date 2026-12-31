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

[The local gate](../../scripts/gate.ps1) runs the frontend and Rust checks after dependency
installation. Use `bun run check -Full` for both, including the frontend build. The gate
also runs `cargo check --workspace --locked` against the app manifest in Rust modes.
It does not run commitlint or opt-in hardware tests.

In trusted Pi sessions the [quality hook](../../.pi/extensions/quality.ts) reports
violations after successful edits and writes. It does not undo edits. Shell changes
are checked by [the same checker](../../scripts/check-limits.ps1) in every gate mode
and CI. Merge markers, lines over 150 characters and files over 600 lines fail the
check. Existing exceptions cannot grow beyond the per-file line and long-line counts in
[the baseline](../../scripts/limits-baseline.txt). Run `scripts/check-limits.ps1 -Tighten`
after reducing an exception. Never raise allowances to make a check pass.
[Hook tests](../../scripts/pi-quality.test.ts) run with the frontend gate.

Use `-Changed -Since <commit>` for local iteration. UI-only and Rust-only paths
select the corresponding suite. Mixed, unknown or empty changes run the full gate.
`-Frontend -FrontendTest src/utils/auto-record-policy.test.ts` or
`-Backend -Test <name>` narrows one test suite. An empty match fails.
Do not replace final checks with a filter.

The [reviewer tools](../../scripts/review-tools.ts) compare against the starting
commit and run an unfiltered gate in a [temporary copy](../../scripts/review-snapshot.ts)
including non-ignored new files. The copy has an empty Git history, no ignored local
assets and a fresh build directory. The reviewer removes it even on failure.
This is not a security sandbox: only run trusted code. If inputs are missing,
report the failure rather than reusing the worker's results.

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

## Check a release locally

Run `bun run release:check` before tagging. [The check](../../scripts/check-release.ts)
compares the app version in `package.json`, Tauri configuration, `Cargo.toml` and
`Cargo.lock`. It also checks the fork's updater endpoint, a nonempty public key and
NSIS updater settings. Pass the proposed tag to check it against the version.

To check a draft, download its installer, matching `.exe.sig` and `latest.json` into one
directory. For example, substitute the actual tag and directory in:

```powershell
bun run release:check v0.2.4 C:\Temp\release-assets
```

The check requires a nonempty installer and compares the manifest version, both Windows
download URLs and signature text with the local files. It reads local files only. It
does not execute the installer, verify its cryptographic signature, or publish anything.

If a client sees no update, compare installed and published versions, the published
manifest and the configured endpoint. Do not point the fork at upstream releases.
A signing-key change needs a separate trust transition as described in the release rules.
