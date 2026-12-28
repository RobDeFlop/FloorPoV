# 04. Video capture and encoding

A capture source is the user's selection. A runtime mode is what one FFmpeg process
records. One window recording can cross several modes and produce several segments.

## Resolving a target

[resolve_capture_input](../../src-tauri/src/recording/window_capture.rs) prefers a listed
window handle. A stale handle can fall back to the first exact title match. A retained
title allows later resolution even when the window is absent. A title is not a unique
identity. While idle, [RecordingContext](../../src/contexts/RecordingContext.tsx) can
save a replacement handle after a title match.

| Runtime input | FFmpeg source | Consequence |
| --- | --- | --- |
| Monitor | `ddagrab` output 0 | Captures the desktop, not just WoW. |
| Window | `gfxcapture` with HWND | Requests Windows Graphics Capture for that window. |
| Window after fallback | `ddagrab` with monitor index and screen region | Overlapping windows may appear. |
| Black | Black frames paced by the input's `realtime` filter | Preserves a video stream while the target is unavailable. |

The [session](../../src-tauri/src/recording/session/mod.rs) checks availability and region
resolution even before the first window segment. An unavailable target can start black
with a warning. The [segment runner](../../src-tauri/src/recording/session/segment_runner.rs)
can switch between window and black. Specific exit codes or stderr hints disable
`gfxcapture` for subsequent segments and trigger the overlap warning. A region fallback
and black frames have different privacy implications.

## Encoder and timing

[ffmpeg.rs](../../src-tauri/src/recording/ffmpeg.rs) searches resource and local executable
locations, not the shell PATH. A listed preference wins; otherwise the order is NVENC,
Quick Sync, AMF, then libx264. An empty encoder listing falls back to libx264. The list
describes what FFmpeg advertises, not what the installed driver can start.

[effective_bitrate](../../src-tauri/src/settings.rs) scales the preset by
`(width × height × fps / (1920 × 1080 × 30)) ^ 0.85`, rounds and clamps to the quality
band. High starts at 12 Mbps at the reference workload. The output uses constant frame
rate and yuv420p. The filter uses the session dimensions for `gfxcapture` and black
segments, but the currently resolved region dimensions for fallback capture. Check
segment sizes when debugging a resize followed by a failed join.

The runner requests a graceful stop through FFmpeg stdin. The [timeout selection](../../src-tauri/src/recording/session/common.rs)
allows 30 seconds for ordinary stop, four to switch to black and two to switch to a window
before forcing termination. Three consecutive counted segment failures end the loop;
expected mode switches do not count as failures. See [recovery](09-storage.md) for what survives.

The AMF tests in `ffmpeg.rs` check tuning, not capture quality. For a driver change, use the
[bundled binary](../ffmpeg.md) and [record a trial](../spikes/README.md) with minimize,
restore, deliberate occlusion and stop. Check the saved frames, not just the process exit.
