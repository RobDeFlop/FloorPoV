# 03. Recording session

A recording has three different milestones: Rust accepts the start, the session saves a
file, and the session stops. Only a successful save produces a finalized path.

## Start

[RecordingContext](../../src/contexts/RecordingContext.tsx) builds a command snapshot from
the current settings. It sends a bitrate in bits per second and converts the storage limit
to bytes. [start_recording](../../src-tauri/src/recording/mod.rs) delegates to the
[Windows recorder](../../src-tauri/src/recording/session/windows.rs). The session claims
the start gate and installs stop and completion channels before probing. Another start
cannot enter during preparation, capture or publication. Stop can cancel a pending start.

The worker checks the source, encoder and requested audio, then reserves the output and
applies [retention](09-storage.md). Video progress and the requested audio handoff must
succeed before the command returns `output_path`, `width`, `height` and `elapsed_ms`.
The media clock excludes probing. Rust attaches an available [combat log watch](06-combat-log.md)
at the media origin. The frontend can also bind the watch after startup.

The worker selects and verifies the [window writer](04-video.md) before reserving storage.
For an eligible saved request with an unavailable pin, the session keeps a visible-window
warning. The [segment runner](../../src-tauri/src/recording/session/segment_runner.rs)
emits one effective `recording-warning` after confirmed media: a minimized message on
black, then the fallback again on restore. Without a fallback, visible media emits
`recording-warning-cleared`. The status expires on cancellation, failure, stop or the
next start. See the [player notice priority](08-playback.md).

The webview supplies a fresh `sessionId` with each `start_recording`. For callers that
supply it, Rust emits [recording-session](../../src-tauri/src/recording/session/events.rs)
first, with `sessionId`, `kind` and a `message` for payload-bearing events. The original
events and their payloads remain available. Once the webview receives scoped events, it
ignores the unscoped status, save, finalization and stop copies. Storage cleanup still uses
`storage-cleanup`.

[RecordingContext](../../src/contexts/RecordingContext.tsx) accepts `warning`, `clearWarning`,
`finalized` and `stopped` only for the current attempt. A stale finalization cannot authorize
short-pull deletion. `saveWarning` can arrive after `stopped`, even across an automatic
restart. It stays separate from live status and appears when idle, below `lastError` in
priority. A new independent start clears it. See the [restart and cancellation tests](../../src/components/settings/Settings.test.ts).

## Recording priority over a GPU test

The [test owner](../../src-tauri/src/recording/session/diagnostics/mod.rs) checks the same
start gate. It rejects a second test and any test during preparation, recording, stop,
publication or quit. Manual and automatic starts reserve the recording slot first. They
signal the test's **separate** cancellation channel, release the lock and wait for the
worker to close its writer and target. They do not wait for file deletion. The 15-second
recording startup limit excludes the worker wait. Quit cancels the test and waits for
the worker and one deletion attempt. If a native report picker or file write is pending,
quit waits for it instead of opening another modal. Tests never call Stop, attach the
combat watcher, reserve library storage, run retention or emit recording events.

`run_gpu_capture_test` owns the worker through its terminal reply. A client nonce matches
`cancel_gpu_capture_test` even if cancellation arrives first. A completed report wins over
a late cancellation. Canceled work has no report. The 60-second test deadline covers
probing, [capture and playback](04-video.md) together. The worker reaps its child, closes
the target and hands off [temporary file cleanup](09-storage.md). Failed deletion delays
the terminal reply, including cancellation. The native gate rejects another test and
report export while checking or retrying. `gpu_capture_cleanup_pending` reads only the
deletion status. An unknown status rejects the query. Settings retries reads and keeps a
known failure visible. A clear status alone never establishes a run outcome. See the
[priority, quit and cancellation tests](../../src-tauri/src/recording/session/diagnostics/tests.rs).

## Stop and save

| Signal | Producer and meaning |
| --- | --- |
| `stop_recording` reply | The first request sets the cutoff. Repeated calls are safe. Returns the original path or an empty string if none is active. |
| `recording-finalized` | Successful video and metadata finalization. Payload is the path after any rename. |
| `recording-stopped` | An active recording ended, even if saving failed. A rejected start need not emit this event. |
| Completion watch | Native result used by [quit](02-desktop.md) to distinguish a save from a video or metadata error. |

The [session thread](../../src-tauri/src/recording/session/mod.rs) marks the session
stopping and flushes combat metadata under the original path before publishing the video.
It publishes the usable segments. On combined success it attempts a
metadata-based rename and emits the final path. On failure it logs the error and tries to
remove only an empty reservation with the expected identity. See the
[event payloads](../../src-tauri/src/recording/session/events.rs).

[Partial recovery](09-storage.md) returns a save error even if the MP4 plays. Rust
retains the original segments and warns the user. It does not emit `recording-finalized`,
so automatic short-pull deletion cannot treat a partial save as complete.

The frontend starts waiting for both events before invoking stop. It races finalization
against stop, then waits for stop. The 15-second event timeout is a UI bound, not a
cancellation of native work. If the UI times out, check the session logs and final path
before retrying. Rust may still reject a new start. After a missed stop the frontend polls
`recording_session_pending` until the native completion slot is empty or a late stop
arrives. This releases the diagnostics busy state, not a save confirmation. See the
[missed-stop regression](../../src/components/settings/Settings.test.ts).

For regression coverage see the quit, reservation and manual marker tests in
`recording/mod.rs` and the publish failure cases in
[segments.rs](../../src-tauri/src/recording/segments.rs).

### Diagnosing a visible clocked Stop

The [segment runner](../../src-tauri/src/recording/session/segment_runner.rs) logs
`Clocked window stop offsets` in milliseconds from the first Stop cutoff. `stop_request_ms`
marks the worker's shutdown request, `q_written_ms` a successful pipe write and flush,
and `q_seen_ms` the stderr reader observing a line containing only FFmpeg's
`[q] command received. Exiting.` acknowledgement. `last_progress_ms` can be negative.
`progress_end=true` means the reader saw `progress=end`, not that the process exited.
Missing fields mean no observation. `wait_done_ms` includes any forced
termination and reap attempt. `readers_done_ms` includes both reader joins. The separate
`stop_ms` on the deadline warning and segment result starts at the worker request, not
the cutoff. `stop_to_publish_ms` uses the cutoff again. Publication alone does not
establish a complete save.

Run the [saved preference test](../../src-tauri/src/recording/session/windows/tests/qualification/clocked_window.rs)
alone from `src-tauri` on an interactive NVIDIA SDR desktop with both [FFmpeg pins](../ffmpeg.md)
and no [trial overrides](04-video.md). It calls the Tauri commands with Auto, High and
audio off. It stops the visible moving fixture about 1.15 seconds after start acceptance.
It requires Direct NVENC at 240/60, a complete save, scoped and legacy events, decoded
frames matching the cutoff, and no leftover recorder child or recovery workspace.
If completion times out after eight seconds, the test fails with the active recorder child
count. Windows terminates remaining job members when the isolated test process exits.

```powershell
cargo test --locked --lib recording::session::windows::tests::qualification::clocked_window::saved_enhanced_visible_stop_60 -- --ignored --exact --nocapture --test-threads=1
```
