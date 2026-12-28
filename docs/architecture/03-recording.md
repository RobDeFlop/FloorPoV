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
before retrying. Rust may still reject a new start.

For regression coverage see the quit, reservation and manual marker tests in
`recording/mod.rs` and the publish failure cases in
[segments.rs](../../src-tauri/src/recording/segments.rs).
