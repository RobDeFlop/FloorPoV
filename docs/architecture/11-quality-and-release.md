# 11. Quality and release

[CI](../../.github/workflows/ci.yml) runs the app checks on Windows for pull requests and
pushes to main. Use the repository's [Bun](../../.bun-version) and
[Rust](../../rust-toolchain.toml) versions. [Contributing](../../CONTRIBUTING.md) covers
commit conventions and merging.

| Check | Local equivalent |
| --- | --- |
| Frontend, repository root | `bun scripts/check-workspace.ts`, `bun install --frozen-lockfile`, `bunx tsc --noEmit`, `bun test`, `bun run build` |
| Rust, repository root | `cargo fmt --all --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo test --workspace --locked` |
| [Commitlint](../../.github/workflows/commitlint.yml) | `bun run commitlint -- --from origin/main --to HEAD --verbose` for the branch; check the PR title too |

[The local gate](../../scripts/gate.ps1) runs the frontend and Rust checks after dependency
installation. Use `bun run check -Full` for both, including the frontend build. The gate
also runs Cargo check in Rust modes. It does not run commitlint or opt-in hardware tests.

For quick feedback use `bun run check -Changed` (optionally with `-Since <commit>`).
Changes confined to `src/` and `tests/` select frontend checks. Changes confined
to `src-tauri/` and `crates/` select Rust checks. Other combinations run the full gate.
For Rust changes the gate checks the packages that own the changed paths. If a
path has no known owner, it checks the workspace. Select a package explicitly with
`bun run check -Backend -Package FloorPoV`. This does not test downstream consumers.

Use `-Backend -Test <name>` (optionally with `-Package`) or
`-Frontend -FrontendTest <file>` for focused tests. Source budgets and available
workspace dependency checks still run. A filter that runs no tests fails.
Run `bun run check -Full` before review to include consumers and the build.

[Source budgets](../../scripts/source-budget.ts) apply to the CLI and CI. New files
have a 600-line budget. Lines exceeding 150 characters count separately, excluding
Rust documentation table rows. Existing [allowances](../../scripts/source-budget.json)
record excess lines and wide lines per path. Use `bun scripts/source-budget.ts --tighten`
after reducing existing exceptions. Do not increase allowances to pass a check.
CI compares the allowances with the base commit once the baseline exists. It rejects
new entries and increases to either count. Use `--file <path>` for one source file.
Missing or uncovered paths fail. For editor integrations, `--edited <path>` skips
uncovered paths. [Tests](../../scripts/source-budget.test.ts) cover the limits,
baseline changes, single-file checks and merge markers.

The optional [editor hook](../../.pi/extensions/quality.ts) calls the same checker
after edits. The [review tool](../../.pi/tools/review-tools.ts) runs the gate on
a [copy](../../.pi/tools/review-snapshot.ts) of the working files. The copy protects
the checkout from build output, not from untrusted code. The CLI and CI run without
the editor. [Hook tests](../../scripts/quality-hook.test.ts) and
[copy tests](../../scripts/review-snapshot.test.ts) run under Bun.

Every gate mode, CI and release packaging run the [workspace check](../../scripts/check-workspace.ts).
It reads locked Cargo metadata with all features and no platform filter. Even `-Frontend`
requires Cargo and may download dependencies, but it does not compile Rust. The
[fixture tests](../../scripts/check-workspace.test.ts) run under `bun test`. See the
[dependency rules](13-target-architecture.md#dependency-rules) for permitted edges.

The [desktop package](../../src-tauri/Cargo.toml) builds in the root workspace's `target/`.
Both Rust caches use that default. Tauri puts NSIS bundles under `target/release/bundle/nsis/`
or `target/debug/bundle/nsis/` for debug builds. [Recording qualification](../../scripts/qualify-recording.ps1)
asks Cargo for the app's library test executable only.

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
compares the app version in `package.json`, Tauri configuration, `src-tauri/Cargo.toml` and
the root `Cargo.lock`. It also checks the fork's updater endpoint, a nonempty public key and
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
