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

The [desktop adapter](../../src-tauri/src/recording/session/windows.rs) passes the selected
source and audio scope to [capture](../../crates/floorpov-capture/src/recorder.rs). Capture
selects and verifies the [window writer](04-video.md) before the session reserves storage.
For an eligible saved request with an unavailable pin, the session keeps a visible-window
warning. The [segment runner](../../crates/floorpov-capture/src/segment_runner.rs)
reports the media origin to [Session::media_started](../../src-tauri/src/recording/session/mod.rs).
The session rejects late media under the stop lock. After confirmation and any restore
reply, the [desktop](../../src-tauri/src/recording/session/windows.rs) emits one effective
`recording-warning`: a minimized message on
black, then the fallback again on restore. Without a fallback, visible media emits
`recording-warning-cleared`. The status expires on a failed start, successful cancellation,
Stop or the next start. While cancellation is pending, the webview keeps accepting
status for that session. If Stop fails, the live recording retains its latest warning,
including when combat watch setup failed. See the [regression tests](../../src/contexts/RecordingContext.test.ts)
and [player notice priority](08-playback.md).

The webview supplies a fresh `sessionId` with each `start_recording`. For callers that
supply it, Rust emits [recording-session](../../src-tauri/src/recording/session/events.rs)
first, with `sessionId`, `kind` and a `message` for payload-bearing events. The original
events and their payloads remain available. Once the webview receives scoped events, it
ignores the unscoped status, save and finalization copies. A legacy stop can prompt a
native completion check but cannot end the scoped session. After a Stop timeout or
recovery by native idle, the same restriction applies even if no scoped event arrived:
a late untagged stop, finalization, player status or status clear could belong to the
previous pull. Only a scoped finalization can then authorize deletion. Until scoped
events arrive, legacy save warnings still reach the separate idle notice. Storage
cleanup still uses `storage-cleanup`.

[RecordingContext](../../src/contexts/RecordingContext.tsx) accepts `warning`, `clearWarning`,
`finalized` and `stopped` only for the current attempt. A stale finalization cannot authorize
short-pull deletion. `saveWarning` can arrive after `stopped`, even across an automatic
restart. It stays separate from live status and appears when idle, below `lastError` in
priority. A new independent start clears it. See the [restart and cancellation tests](../../src/contexts/RecordingContext.test.ts).

The [standalone Rust policy](../../crates/floorpov-recording/src/lib.rs) differs from this
webview behavior. `Completed` means the native result is known and the recorder is free.
The policy keeps partial-video, metadata and missing-video warnings by session in memory
across starts. Reading warnings or dismissing missing-video failures cannot start or stop
a recording. The [sequence tests](../../crates/floorpov-recording/tests/decisions.rs) do not
exercise desktop integration, display or [persistence](13-target-architecture.md#after-a-save-error).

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
probing, [capture and playback](04-video.md#on-demand-gpu-test) together. The desktop passes
that deadline and a cancellation check to [capture](../../crates/floorpov-capture/src/diagnostics.rs).
Capture reaps its child and closes the target before the desktop signals worker completion
and starts [temporary file cleanup](09-storage.md#gpu-test-reports). Failed deletion delays
the terminal reply, including cancellation. The native gate rejects another test and
report export while checking or retrying. `gpu_capture_cleanup_pending` reads only the
deletion status. An unknown status rejects the query. Settings retries reads and keeps a
known failure visible. A clear status alone never establishes a run outcome. See the
[priority, quit and cancellation tests](../../src-tauri/src/recording/session/diagnostics/tests.rs).

## Stop and save

| Signal | Producer and meaning |
| --- | --- |
| `stop_recording` reply | The first matching request sets the cutoff. Repeats are safe. Returns the original path, or an empty string for a mismatch or no path yet. |
| `recording-finalized` | Successful video and metadata finalization. Payload is the path after any rename. |
| `recording-stopped` | An active recording ended, even if saving failed. A rejected start need not emit this event. |
| Completion watch | Native result used by [quit](02-desktop.md) to distinguish a save from a video or metadata error. |

[RecordingState::take_stop_signal](../../src-tauri/src/recording/model.rs) sets the shared
cutoff and marks the session stopping under one lock, before delivering the signal. A Stop
during [writer fallback](13-target-architecture.md#stop-during-a-writer-switch) cancels the
replacement even if its probe returns a cached result. `Session::media_started` checks
cancellation before opening audio and again under the lock before accepting media.

When capture returns, the [session thread](../../src-tauri/src/recording/session/mod.rs)
marks the session stopping even on failure. It flushes combat metadata under the original
path before publishing usable segments. On combined success it attempts a
[metadata-based rename](../../crates/floorpov-storage/src/metadata/naming.rs). Only then does
`Session::run` return the final path with any [publication evidence](09-storage.md#short-pull-discard).
The thread emits only the path and drops the evidence. No native controller requests discard yet.
On failure it logs the error and tries to remove only an empty reservation with the expected identity. See the
[event payloads](../../src-tauri/src/recording/session/events.rs).

[Partial recovery](09-storage.md) returns a save error even if the MP4 plays. Rust
retains the original segments and warns the user. It does not emit `recording-finalized`,
so automatic short-pull deletion cannot treat a partial save as complete.

The webview sends the start's `sessionId` on every `stop_recording` call. Rust stores
it when [claiming the gate](../../src-tauri/src/recording/session/mod.rs). Under the same
lock, [request_stop](../../src-tauri/src/recording/mod.rs) ignores a mismatched ID before
reading the path or taking the stop sender. Omitting the ID preserves the legacy command.
See the [delayed Stop test](../../src-tauri/src/recording/session/tests.rs).

The frontend starts waiting for both events before invoking stop. It races finalization
against stop, then waits for stop. The command reply and event waits each have a
15-second UI bound, not a cancellation of native work. An unconfirmed request leaves
a live recording stoppable. After an acknowledged request with missing events, Rust
may still reject a new start.

After native acceptance, [RecordingContext](../../src/contexts/RecordingContext.tsx)
checks [recording_session_pending](../../src-tauri/src/recording/mod.rs) every second
even without a Stop request. A lost terminal event can otherwise leave capture active
in the UI. The check defers to the explicit Stop wait. After a timeout, an accepted
canceled start or a stop for failed combat watch setup, the UI keeps diagnostics busy
while it checks for completion. Cancellation before sending `start_recording` needs no
native Stop. Once sent, the webview signals immediately. If that canceled start is
accepted and still current, it signals again without waiting for the earlier reply.
Even a nonempty legacy path can describe the previous session. Failure of the second
signal leaves the recording stoppable. A rejected start alone needs no stop event.

Only a matching stop or a confirmed empty native completion slot ends that wait.
Pending, failed and indeterminate reads retry. Replacement invalidates the old timer
and replies. Idle never confirms a save or authorizes deletion. The same completion
boundary protects the [combat watch](06-combat-log.md) during metadata finalization. See the
[session regressions](../../src/contexts/RecordingContext.test.ts) and
[report action locks](../../src/components/settings/Settings.test.ts).

`stopAction` distinguishes startup cancellation from a manual Stop of a live recording.
Cancellation during a pending start or watch binding, and Stop after a watch setup failure,
block restart until native completion. The webview pauses window checks during normal
capture but resumes them on startup cancellation, even before Stop replies. A rejected
start clears the block. A failed Stop after acceptance restores live controls.
The [Sidebar](../../src/components/app/Sidebar.tsx)
does not use the wider `isFinalizing` diagnostics lock: a normal acknowledged Stop with
missing events still permits a manual or [queued](07-auto-recording.md) start attempt.

For regression coverage see the quit, reservation and manual marker tests in
[recording/tests.rs](../../src-tauri/src/recording/tests.rs) and the publish failure cases in
[segments.rs](../../src-tauri/src/recording/segments.rs).

### Diagnosing a visible clocked Stop

The [segment runner](../../crates/floorpov-capture/src/segment_runner.rs) logs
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
