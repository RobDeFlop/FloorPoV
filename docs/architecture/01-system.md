# 01. System map

FloorPoV runs a React webview inside a Windows Tauri process. Rust owns recording policy, the
live watcher and capture through publication. React sends manual intent and displays native
snapshots. Leaving a page does not itself stop a recording or a live upload.

| Boundary | Caller → owner | What crosses it |
| --- | --- | --- |
| Capture | Live watcher or manual intent → [native controller](../../src-tauri/src/recording/controller.rs) → session → FFmpeg | Applied capture settings and limits in; revisioned session state and native save results out |
| GPU test | `GpuCaptureDiagnostics` → `recording::session::diagnostics` | Run nonce and three draft video options in; terminal findings and a local report handle back. No media crosses IPC. |
| Combat log | WoW log files → `combat_log` → controller and webview | Native activity boundaries, display events and independently saved metadata |
| Library | `useRecordingsList` → `settings` | Folder scan and recording summaries |
| Save notices | [SaveNoticeProvider](../../src/contexts/SaveNoticeContext.tsx) → [warning worker](09-storage.md#save-warnings) | Revisions and failed attempts out; listed IDs for dismissal in |
| Playback | `RecordingContext.loadPlaybackMetadata` → `settings` | Metadata by path; the webview reads video via the asset protocol |
| Warcraft Logs | `WclUploadContext` → `wcl_upload` | Scan and report commands, state and progress; a bundled Node process runs the parser |

## Startup and lifetime

[main.rs](../../src-tauri/src/main.rs) enters [lib.rs](../../src-tauri/src/lib.rs).
The single-instance plugin handles another launch by showing the main window. Tauri manages
recording state, playback placement, Warcraft Logs authentication and exit coordination.
Setup starts [GPU test cleanup recovery](09-storage.md) before opening the test gate.
It installs one [recording controller](07-auto-recording.md) and a private [save warning worker](09-storage.md#save-warnings)
before showing the window. Neither depends on a mounted webview.
It installs the tray, shows the initially hidden window and registers playback access
to the configured output folder. Folder errors warn without aborting startup.

In the webview, [main.tsx](../../src/main.tsx) applies the persisted theme before mounting.
[Layout.tsx](../../src/components/app/Layout.tsx) nests Video, Settings, Marker, Recording,
WclUpload and SaveNotice providers outside the switch between pages. Look here for operations that
outlive a view. For example, recording can consume settings and marker state without the
settings form or video player being mounted.

## Following a change across the boundary

1. Find the command in the `generate_handler!` list in `lib.rs`. Match Rust arguments and
   serialized fields to the actual `invoke` call and types in `src/types/`. Calls also live
   in contexts and components, not just `src/services/tauri.ts`.
2. Trace the reply separately from later events. A command can start work without knowing
   its result. [Recording](03-recording.md) has distinct acceptance, save and stop signals.
3. Identify who survives navigation or exit. [Window close](02-desktop.md) can hide the
   app; quitting waits for a recording save. Do not infer the same guarantees for
   [live reports](10-warcraft-logs.md).
