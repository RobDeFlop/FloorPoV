# 04. Video capture and encoding

A capture source is the user's selection. A runtime mode is what one FFmpeg process
records. One window recording can cross several modes and produce several segments.

## Resolving a target

[selected_window](../../src-tauri/src/recording/window_capture.rs) checks the handle,
title and saved process identity when supplied. A stale selection needs a new choice in
Settings. FloorPoV never substitutes a title match or a desktop region.

| Runtime input | FFmpeg source | Consequence |
| --- | --- | --- |
| Monitor | `ddagrab` output 0 | Captures the desktop. |
| Window | `gfxcapture` with HWND | Captures only the selected window. |
| Black | Black frames paced by `realtime` | Keeps the video timeline running while minimized. |

The [Windows recorder](../../src-tauri/src/recording/session/windows.rs) switches between
window and black segments. A closed or changed target interrupts capture. Restore the
window before stopping the default recorder: without another frame the old writer can
require forced termination and leave a [partial save](09-storage.md).

## Encoder and timing

[ffmpeg.rs](../../src-tauri/src/recording/ffmpeg.rs) searches resource and local executable
locations, not the shell PATH. The encoder list describes the binary.
The [startup probe](../../src-tauri/src/recording/session/probe.rs) checks an actual encode
and decode and can reuse a recent matching result. Auto can retry another encoder before
media starts. An explicit choice cannot silently change encoder.

[effective_bitrate](../../src-tauri/src/settings.rs) scales the preset by
`(width × height × fps / (1920 × 1080 × 30)) ^ 0.85`, rounds and clamps to the quality
band. High starts at 12 Mbps at the reference workload.

Two independent [trials](../recording-trial.md) default to off. Direct GPU capture skips
the frame download for eligible NVIDIA window recordings with NVENC. Other configurations
use baseline capture. `FLOORPOV_WGC` overrides the saved preference.
`FLOORPOV_RECORDER=clocked` selects a [separate writer](../../src-tauri/src/recording/session/windows/clocked.rs)
for windows. It requires its own pinned FFmpeg and cuts video and audio at the first Stop
timestamp. Neither trial establishes a gameplay performance gain.

The AMF tests in `ffmpeg.rs` check tuning, not capture quality. For a driver change, use the
[bundled binary](../ffmpeg.md) and [record a trial](../spikes/README.md) with minimize,
restore, deliberate occlusion and stop. Check the saved frames, not just the process exit.
