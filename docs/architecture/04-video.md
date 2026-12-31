# 04. Video capture and encoding

A capture source is the user's selection. A runtime mode is what one FFmpeg process
records. One window recording can cross several modes and produce several segments.

## Resolving a target

The [desktop command](../../src-tauri/src/recording/mod.rs) returns the window list from
`floorpov-capture`. The library also measures the source and checks availability.
[selected_window](../../crates/floorpov-capture/src/window_capture.rs) checks the handle,
title and saved process identity when supplied. A stale selection needs a new choice in
Settings. FloorPoV never substitutes a title match or a desktop region. During recording,
`availability` reports a changed identity or title as `Closed`, even for a hidden or
minimized window.

| Runtime input | FFmpeg source | Consequence |
| --- | --- | --- |
| Monitor | `ddagrab` output 0 | Captures the desktop. |
| Window | `gfxcapture` with HWND | Captures only the selected window. |
| Black | Black frames paced by `realtime` | Keeps the video timeline running while minimized. |

The [Windows recorder](../../crates/floorpov-capture/src/recorder.rs) switches between
window and black segments. The [segment runner](../../crates/floorpov-capture/src/segment_runner.rs)
checks cancellation before launch and monitors the target and FFmpeg progress. On a
switch to black, it requests shutdown and joins the segment audio workers. Black can
start while the previous window process drains. The recorder calls `WindowDrain::finish`
to reap that process and join its readers before restoring or publishing.

A closed or changed target interrupts capture. Restore the
window before stopping the default recorder: without another frame the old writer can
require forced termination and leave a [partial save](09-storage.md).

## Encoder and timing

[The desktop](../../src-tauri/src/recording/ffmpeg.rs) searches resource and local executable
locations, not the shell PATH. It passes the selected executable path to
[floorpov-capture](../../crates/floorpov-capture/src/ffmpeg.rs) for encoder listing and
segment commands. The list describes the binary, not hardware availability. The
[packet reader](../../crates/floorpov-capture/src/packets.rs) streams FFmpeg's `framecrc`
report without decoding frames or looking up a separate `ffprobe` binary.

The [capture library](../../crates/floorpov-capture/src/recorder.rs) supplies a scratch
path, cancellation check and startup deadline to the [encoder probe](../../crates/floorpov-capture/src/probe.rs).
Each attempt has at most five seconds for encode and decode together, within that deadline.
Cancellation takes priority over timeout. The recorder can reuse a successful startup probe
for less than 30 seconds. The driver must be known. The binary, adapter, encoder, quality,
dimensions, frame rate, bitrate, Direct mode and Auto choice must match.
A new recording probe clears the hint before running. The GPU test neither reads nor updates it.

[effective_bitrate](../../src-tauri/src/settings.rs) scales the preset by
`(width × height × fps / (1920 × 1080 × 30)) ^ 0.85`, rounds and clamps to the quality
band. High starts at 12 Mbps at the reference workload.

For NVENC windows with audio at 30 or 60 FPS, the default writer and GPU test keep
both the WGC cap and constant output rate at the selected rate.
[SegmentConfig](../../crates/floorpov-capture/src/ffmpeg.rs) assigns each input timestamp to
its containing frame interval (`fps=30:round=down` or `fps=60:round=down`). It delays the
[fragmented MP4 header](09-storage.md) so FFmpeg can account for reordered video and AAC
priming. This applies to Direct and standard capture, including pre-media fallback to
standard with NVENC. It excludes black segments, probes, Direct 2× and the clocked writer.
This [native timing correction](../spikes/005-standard-nvenc-timing.md) predates the
saved preference integration. It does not select Direct, the clocked writer or 4×.
See the [clock estimate](05-audio.md) and the [30 FPS](../spikes/001-nvenc-window-timing.md)
and [60 FPS](../spikes/002-nvenc-60-fps.md) trials.

[Enhanced GPU recording](../recording-trial.md) defaults to off. At 30 or 60 FPS it
requests Direct, which can skip the frame download for a visible, non-minimized
window on one verified NVIDIA/NVENC or AMD/AMF adapter. The driver and window output must
be known and all attached outputs must report SDR. Auto tries the matching encoder first.
An explicit mismatch, unknown or mixed hardware, display capture and a minimized start
stay on standard capture. AMD Direct stays on the default recorder at the selected rate.

With no trial overrides, [Writer::select](../../crates/floorpov-capture/src/recorder.rs)
also selects the clocked writer and 4× input for eligible NVIDIA windows using NVENC,
including Auto. The [desktop](../../src-tauri/src/recording/ffmpeg.rs) verifies the [local pin](../ffmpeg.md).
Both saved and explicit starts exclude only the pin check from the 15-second preparation
budget. A failed check
also leaves the remaining time intact. The worker checks cancellation before probing.
If the pin is unavailable for a saved request, the worker
keeps the previous writer, bundled FFmpeg and original Direct request at the selected
rate and reports the [fallback](03-recording.md). Ineligibility alone is not a pin failure.
The selected audio mode, including off, does not affect eligibility.

The probe encodes 12 generated frames and decodes them without opening the capture source.
Direct also checks a known color conversion, decoded 4:2:0 and color
signaling. A pre-media device or encoder failure can retry standard capture with the same
encoder. Only Auto can then change encoders. If Auto leaves NVENC before media, the
saved option returns to the bundled recorder without 4×. A device recheck can also end
clocked eligibility before media. In either case `verify_clocked_candidates` defers the
replacement probe until the [audio worker](05-audio.md) has exited. A same-writer retry
keeps preroll. [Stop cancels fallback](03-recording.md#stop-and-save) during the audio
join, probe or handoff. Without Stop, a verified replacement continues in the original
session. Once media starts the recorder cannot
switch writer, transport or encoder to hide a failure. See [eligibility](../../crates/floorpov-capture/src/window_capture.rs)
and [fallback tests](../../crates/floorpov-capture/src/recorder/tests.rs).

Setting **any** of `FLOORPOV_WGC`, `FLOORPOV_RECORDER` or `FLOORPOV_WGC_4X`, even
to an empty or invalid value, suppresses the saved clocked and 4× request. Only
`FLOORPOV_WGC` overrides the saved transport. `FLOORPOV_RECORDER=clocked` explicitly
selects the [clocked writer](../../crates/floorpov-capture/src/recorder/clocked.rs)
for windows. A bad pin blocks that explicit start. The clocked writer cuts video and
audio at the first Stop timestamp. Neither trial establishes a gameplay performance gain.

`FLOORPOV_WGC_4X=1` additionally requests a higher [input cap](../../crates/floorpov-capture/src/ffmpeg.rs)
for clocked NVENC windows on one verified NVIDIA SDR adapter. A visible, eligible start
is required even on standard capture. A Direct device retry before media can keep the cap
on the same eligible adapter. [Device rechecks](../../crates/floorpov-capture/src/recorder.rs)
share one eligibility result between transport and sampling when needed. A change of
device or loss of eligibility cannot grant 4×.
A Direct 2× request excludes it, even on fallback. Only live window segments use 120/30
or 240/60 input/output. At 240/60 only, [the filter](../../crates/floorpov-capture/src/ffmpeg.rs)
selects the last sample in the output interval to avoid carrying an initial blank ahead
of a painted sample in that interval. This does not change the default writer’s timing,
probes, GPU test, black frames or output rate. See [trial 003](../spikes/003-clocked-wgc.md).

### Clocked window restarts

On restore, the [paced black writer](../../crates/floorpov-capture/src/recorder/clocked.rs)
waits up to six seconds for that window attempt. A live restart ends black at its
confirmed media origin. If the window minimizes again before confirmation, the
[segment runner](../../crates/floorpov-capture/src/segment_runner.rs) joins the
readers. A clean flush with encoded frames ends black at the sampled pre-encode origin
and keeps the short segment. It does not clear and reissue the minimized warning.
A clean empty attempt with the same window still minimized keeps the black writer
running, including a minimize before input setup. A later restore can try again.
[Input setup](../../crates/floorpov-capture/src/ffmpeg.rs) returns the original window
status. A later minimize cannot override failed identity validation. FFmpeg's
informational and verbose lines do not count as failures when they print paths.
If Stop arrives before launch or the new writer shuts down cleanly on Stop without
media, black ends at the first Stop cutoff even if the same window is visible again.
A missing cutoff, ambiguous media, a changed target or a failed writer interrupts
capture instead of filling the gap with black. Even after an apparently clean switch,
`WindowDrain::finish` can report a failed flush. `finish_window_drain` then signals
[peer interruption](05-audio.md) before joining black so a stalled pipe has a deadline.

See the [restart and Stop tests](../../src-tauri/src/recording/session/windows/clocked_tests.rs).
For the [short hardware check](../../src-tauri/src/recording/session/windows/tests/qualification/clocked_window.rs),
set `FLOORPOV_TEST_FFMPEG` to the [clocked pin](../ffmpeg.md). Run this test alone from
`src-tauri` on an interactive NVIDIA SDR desktop. It targets the first status poll
on restore and fails if the restore already confirmed. It checks the short segment's
encoded slices against the saved MP4, decodes the video and checks child cleanup.

```powershell
cargo test --locked --lib recording::session::windows::tests::qualification::clocked_window::reminimize_during_direct_restart_60 -- --ignored --exact --nocapture --test-threads=1
```

## On-demand GPU test

The [desktop adapter](../../src-tauri/src/recording/session/diagnostics/mod.rs) validates the
three draft options, scales the fixture bitrate and resolves the bundled FFmpeg path.
[Capture](../../crates/floorpov-capture/src/diagnostics.rs) checks adapter eligibility,
tries Direct before standard capture and returns the evidence and playback measurements.
The [fixture](../../crates/floorpov-capture/src/diagnostics/fixture.rs) draws known
RGB patches, a flash, a restore bit and changing binary IDs in a nonactivating tool window.
It checks the owning process, thread, style, visibility and minimized state. The recorder's
window graph addresses that HWND only, without cursor capture. Generated stereo PCM goes
directly to FFmpeg on a private outbound pipe. There is no WASAPI, desktop or personal
window input. The test ignores both trials and runs the generated probe without the
recording startup cache. It uses one continuous WGC writer across a real minimize and
restore, not the recording session's black segment or publication machinery.

The test checks the actual FFmpeg input format, HWND, encoder mapping and output progress
separately. Missing evidence cannot pass. A confirmed failure before encoding reports
`none`. An interrupted writer retains each confirmed value and reports `unknown` for
missing evidence. The [terminal result](../../src-tauri/src/recording/session/diagnostics/mod.rs)
and [Settings](../../src/components/settings/GpuCaptureDiagnostics.tsx) show the 30 or
60 FPS target only for a confirmed encoder, even if the path is unknown. The rate does
not establish a path or a pass. See the [interrupted writer test](../../crates/floorpov-capture/src/diagnostics/fixture.rs).
A [lost worker result](../../src-tauri/src/recording/session/diagnostics/tests.rs)
leaves both unknown. A classified device, encoder or size failure can retry only before
media, not merely because path or encoder evidence is missing. The [decoder](../../crates/floorpov-capture/src/diagnostics/media.rs)
checks the MP4, video and audio spans, color patches, Direct color tag, distinct increasing
IDs on both sides of restore and the first decoded frame carrying the restore bit. The
report includes its time, the 100 ms transition tolerance and both cue measurements.
The absolute difference from the fixture's restore time must be strictly below 100 ms.
A retained pre-restore frame followed by late recovery fails even if both cues match.
At each cue the absolute flash–click, flash–marker and click–marker offsets must each
be strictly below 50 ms. Both signals must precede minimize for the first cue and follow
both restore and the decoded restore bit for the second. Only a confirmed post-restore
flash–click mismatch gets the specific sync message.

[Local failure traces](../../crates/floorpov-capture/src/diagnostics.rs) identify
target setup, probe, capture, video or audio decode, validation and deadline failures.
They record bounded causes such as access loss or audio failure and whether an attempt
can retry. They do not include raw errors, FFmpeg output, device or window identifiers,
paths or report handles. See the [trace and retry test](../../crates/floorpov-capture/src/diagnostics/tests.rs).

The [local report](09-storage.md) describes only this run. A standard fallback never
counts as Direct. These checks do not qualify AMD hardware, gameplay, sustained sync,
Windows audio devices or performance. For a driver change, use the [bundled binary](../ffmpeg.md)
and [record a trial](../spikes/README.md) on the actual device.
