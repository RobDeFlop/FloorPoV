# 03. Recording session

A recording has three different milestones: Rust accepts the start, the session saves a
file, and the session stops. Only a successful save produces a finalized path.

## Start

[RecordingContext](../../src/contexts/RecordingContext.tsx) builds a command snapshot from
the current settings. It sends a bitrate in bits per second and converts the storage limit
to bytes. [start_recording](../../src-tauri/src/recording/mod.rs) checks whether a session
or quit is underway, resolves the capture input, computes the bitrate and space estimate,
finds FFmpeg and preflights enabled audio.

A blocking worker checks the start gate again under the recording write lock. It reserves
the output and applies [retention](09-storage.md) before publishing the path, start instant,
stop sender and completion receiver. A second start cannot pass that check while the first
session is active or stopping.

The command returns `output_path`, `width` and `height` after launching the session thread,
not after FFmpeg produces a frame. The frontend tries to attach the [combat log
watch](06-combat-log.md) to that path. A missing or invalid WoW folder skips attachment
without stopping capture. If setup throws after start, the frontend requests a stop.
A successful command alone cannot prove the output is playable.

## Stop and save

| Signal | Producer and meaning |
| --- | --- |
| `stop_recording` reply | Takes the stop sender at most once and returns the original path. With no active recording the command returns an error. |
| `recording-finalized` | Successful video and metadata finalization. Payload is the path after any rename. |
| `recording-stopped` | State has been cleared. This also happens on failure. |
| Completion watch | Native result used by [quit](02-desktop.md) to distinguish a save from a video or metadata error. |

The [session thread](../../src-tauri/src/recording/session/mod.rs) marks the session
stopping and flushes combat metadata under the original path before publishing the video.
It remuxes monitor output or joins window segments. On combined success it attempts a
metadata-based rename and emits the final path. On failure it logs the error and tries to
remove only an empty reservation with the expected identity. See the
[event payloads](../../src-tauri/src/recording/session/events.rs).

[Partial recovery](09-storage.md) counts as a successful video save. With successful
metadata finalization it can emit `recording-finalized` and allow quit even if some
segments are missing from the published video.

The frontend starts waiting for both events before invoking stop. It races finalization
against stop, then waits for stop. The 15-second event timeout is a UI bound, not a
cancellation of native work. If the UI times out, check the session logs and final path
before retrying. Rust may still reject a new start.

For regression coverage see the quit, reservation and manual marker tests in
`recording/mod.rs` and the publish failure cases in
[segments.rs](../../src-tauri/src/recording/segments.rs).
