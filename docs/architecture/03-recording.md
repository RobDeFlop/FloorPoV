# 03. Recording session

A recording has three different milestones: Rust accepts the start, the session saves a
file, and the session stops. Only a successful save produces a finalized path.

## Start

[RecordingContext](../../src/contexts/RecordingContext.tsx) sends `start_recording` with a
fresh `sessionId` and the displayed [settings revision](02-desktop.md#three-different-settings-states).
Under the gate Rust rejects a stale revision rather than capturing a different source.
Legacy callers can still supply all capture options. The
[native controller](../../src-tauri/src/recording/controller.rs) supplies the applied settings
otherwise. Both manual and automatic starts claim the same gate. `Admission::reserve`
installs the stop and completion channels before watcher preparation or GPU test preemption.
A detached native task owns the startup receiver. Losing a command reply or a webview
does not cancel capture. After 15 seconds without a reply, the webview releases its command
guard and checks the native snapshot. It never treats a timeout as an idle transition or
replays Start. Another start cannot enter during preparation, capture or save.

The worker checks the source, encoder and requested audio, then reserves the output and
applies [retention](09-storage.md). Video progress and the requested audio handoff must
succeed before the command returns `output_path`, `width`, `height` and `elapsed_ms`.
The media clock excludes probing. Rust attaches an available [combat log watch](06-combat-log.md)
at the media origin.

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
`recording-warning-cleared`. The status expires on Stop, cancellation or a new session.
See [player notice priority](08-playback.md) and the [player tests](../../src/components/playback/VideoPlayer.test.ts).

The controller publishes `recording-snapshot` with process-local recording and settings revisions, session ID,
phase, origin, mode, media dimensions, path and elapsed time, pending mode, grace remaining,
watcher status, startup error and live warning. The webview starts subscribing before calling
`get_recording_snapshot` but does not wait for registration. It ignores old revisions and
reconciles missed updates once a second even if registration never finishes.
It never infers a save from a timeout. [Session-tagged and legacy events](../../src-tauri/src/recording/session/events.rs)
remain for compatibility. Neither copy drives the controller. The library still refreshes on
`recording-stopped`. [Save notices](09-storage.md#save-warnings) use a separate persistent revision
so a content check cannot delay a session snapshot.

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

[Quit](../../src-tauri/src/app_close.rs) cannot override a video, partial publication or
metadata failure. Only idle or a successful save reaches the separate
[unsaved notices decision](02-desktop.md#unsaved-recording-notices). Staying open releases
the start gate without restarting a stopped recording.

[RecordingState::take_stop_at](../../src-tauri/src/recording/model.rs) sets the shared
cutoff and marks the session stopping under one lock, before delivering the signal. A Stop
during [writer fallback](13-target-architecture.md#stop-during-a-writer-switch) cancels the
replacement even if its probe returns a cached result. `Session::media_started` checks
cancellation before opening audio and again under the lock before accepting media.

If a writer exits before media acceptance, [capture](../../crates/floorpov-capture/src/recorder.rs)
can still return a flushed segment. The snapshot then reports `saving` without media, not
a successful start. The [Sidebar](../../src/components/app/Sidebar.tsx) keeps the action
disabled as **Stopping…** while [playback](08-playback.md) retains its timeline. A canceled
start stays `cancelling` even if it saves footage. Without acceptance or footage, the worker
rejects the start without a save attempt.

When capture ends with a save attempt, the [session thread](../../src-tauri/src/recording/session/mod.rs)
detaches the [combat snapshot](06-combat-log.md) and marks capture ended under the same
gate. An interruption does not create a Stop timestamp. After releasing the gate, the worker
writes metadata under the original path before publishing usable segments. If both succeed,
it attempts a [metadata-based rename](../../crates/floorpov-storage/src/metadata/naming.rs).
If the video moves but the sidecar does not, completion reports a metadata failure and the
warning follows the renamed video. Only a complete result emits `recording-finalized`.
The worker passes the publication to `session_finished` under the gate. The original
completion channel identifies the admission. A [short-pull discard](09-storage.md#short-pull-discard)
requires a matching policy action and a complete save. The worker transfers a partial
publication or a video with missing metadata to the [warning worker](09-storage.md#save-warnings)
instead. Both flags can apply. It retains recovery segments after a partial or failed
publication and removes only an empty reservation with the expected identity.

Stop and Cancel use the `sessionId` of the rendered controls. If a newer snapshot already
identifies another session, the [handler](../../src/contexts/RecordingContext.tsx) returns
without sending a command. Rust stores the start's `sessionId` when
[claiming the gate](../../src-tauri/src/recording/session/mod.rs). Under the same
lock, [request_stop](../../src-tauri/src/recording/mod.rs) ignores a mismatched ID before
reading the path or taking the stop sender. Omitting the ID preserves the legacy command.
See the [delayed Stop test](../../src-tauri/src/recording/session/tests.rs).

The native controller accepts Stop under the same lock as media startup. A matching
request moves `starting` to `cancelling` or `recording` to `saving`. These states keep
controls and diagnostics busy until native completion. A failed or unanswered IPC request
does not prove a stop. The webview can retry against the current session ID. An earlier
reply cannot unlock a later recording. Only an attempted save can produce a missing-video
notice. A failed Start reply alone cannot.

See the [desktop sequence tests](../../src-tauri/src/recording/controller/tests.rs),
[session regressions](../../src/contexts/RecordingContext.test.ts), [report action locks](../../src/components/settings/Settings.test.ts)
and [reservation and marker tests](../../src-tauri/src/recording/tests.rs).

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
