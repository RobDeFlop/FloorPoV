Bundled binaries used by FloorPoV are placed in this directory during build.

The WarcraftLogs upload flow also uses:

- `parser-harness.cjs` (Node runtime bridge used by the Rust uploader)
- `node/win-x64/node.exe` (bundled private Node runtime used by the parser bridge)

Expected path:

- `src-tauri/bin/ffmpeg.exe`
- `src-tauri/bin/parser-harness.cjs`
- `src-tauri/bin/node/win-x64/node.exe`

Notes:

- This binary is bundled into the app via `tauri.conf.json` resources.
- The current FFmpeg backend is used for Primary Monitor recording when system audio is disabled.
- `parser-harness.cjs` is bundled via the same resources path and executed by bundled Node runtime.
- `node.exe` is fetched during build and intentionally not committed to git.
- `ffmpeg.exe` is fetched during build and intentionally not committed to git.

Prepare commands (repo root):

- `bun run prepare:node-runtime`
- `bun run prepare:ffmpeg`

The parser uses Node's stable `--permission` mode. It requires Node 24.2.0 or later
for [implicit read access to the harness entrypoint](https://nodejs.org/dist/v24.15.0/docs/api/cli.html#--allow-fs-read).
Rust sends the parser assets and combat log lines over stdin. The Node process
gets no additional file read, file write, or child-process permissions.

This limits normal Node API access. The [Node permission model](https://nodejs.org/dist/v24.15.0/docs/api/permissions.html)
is not an operating-system sandbox and does not protect against malicious code.
Use trusted parser assets.

After preparing the bundled runtime on Windows, run the parser bridge fixtures from the repo root:

```bash
cargo test --manifest-path src-tauri/Cargo.toml --locked --lib parser_bridge -- --ignored
```
