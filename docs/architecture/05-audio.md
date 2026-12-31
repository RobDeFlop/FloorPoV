# 05. Audio pipeline

Audio is optional and independent of the video target. Selecting a game window does not
restrict desktop loopback to that game. The frontend defaults to audio off with `wow` as
the selected mode. There is no separate microphone track in this pipeline.

The [GPU test](04-video.md) is not a recording audio mode. Its [generated PCM](../../src-tauri/src/recording/session/diagnostics/fixture.rs)
uses a local outbound-only named pipe restricted to the test FFmpeg child. It never
opens an audio device. The [decoded cue check](../../src-tauri/src/recording/session/diagnostics/media.rs)
compares both the click and flash to each other and to the generated cue on each side
of restore. It applies no offset. See the [three strict timing bounds](04-video.md).

## Default recorder

[Audio selection](../../crates/floorpov-capture/src/audio_pipeline.rs) chooses WASAPI process
loopback for a WoW PID (`wow.exe` or `wowclassic.exe`) or the default render device for
`desktop`. Unknown modes fail. When audio is enabled, start checks client initialization
before reserving storage. Failure does not silently switch to desktop audio. The worker
creates another client, configures its event handle and starts the stream later. Check
the thread join logs for errors after a successful preflight.

The [segment runner](../../crates/floorpov-capture/src/segment_runner.rs) sets up the
audio threads and local socket for each segment. The desktop passes the
[WASAPI source](../../crates/floorpov-capture/src/audio_pipeline.rs) to the runner.
The runner discards queued preroll when FFmpeg connects and requires a successful PCM
write before reporting first media:

```text
WASAPI capture → bounded queue → TCP writer → FFmpeg on loopback
                 256 chunks                   input 1: stereo PCM
                                              input 0: video
```

The [capture library](../../crates/floorpov-capture/src/audio_pipeline.rs) queues 960 frames per full chunk at
48 kHz, signed 16-bit stereo. Each full chunk represents 20 ms. FFmpeg maps one video
stream and one AAC track at 192 kb/s. Without audio it uses `-an`.

The opt-in [clocked writer](../../src-tauri/src/recording/session/windows/clocked.rs)
keeps a separate AAC stream across window and black segments. The capture worker sends
the audio origin after WASAPI starts the stream. The writer aligns both tracks to
the same stop time. Before media, `finish_attempt` disconnects the pending video origin
and joins the preroll worker before probing a replacement writer. A failed join blocks
that retry. The previous recorder reopens the same source, not a second simultaneous
capture. The five-second audio wait does not extend to replacement probing.

A failed audio or video writer signals its peers through `writer_interrupted`, not the
[session Stop](03-recording.md#stop-and-save). The PCM and black video loops check that
signal. The pipe owner can terminate a stalled encoder even when its input worker cannot
return from a write. Interrupted sessions can leave untrimmed tracks in the workspace.
If the user requested audio, the recorder does not publish silent video in its place.

Only desktop tests compile the [pulse generator](../../src-tauri/src/recording/audio_pipeline.rs).
It supplies synthetic PCM and records the generator origin in `PULSE_CLOCK`.
The [clocked fixture](../../src-tauri/src/recording/session/windows/tests/qualification/clocked_window.rs)
checks decoded 48 kHz sample intervals without filling silence and compares each generated
pulse to its expected in-recording length, including on black. This is separate from the
three marker bounds and does not measure WASAPI. See [trial 003](../spikes/003-clocked-wgc.md).

## Where sync can change

For [NVENC window capture with audio at 30 or 60 FPS](04-video.md), the segment runner
reads FFmpeg’s input presentation time and output frame index before encoding. `source_elapsed`
uses the input time within the output interval, plus the filter’s one-frame lookahead,
to estimate the media origin. Repeated frames with older timestamps, missing values and
invalid times fall back to the frame index. Start still requires encoded progress and
an audio handoff. The GPU test has its own fixture clock. Neither path offsets markers.
The [60 FPS trial](../spikes/002-nvenc-60-fps.md) compares both signals and markers in
the published file, including the effect of joining segments.

For a segment join, [boundaries](../../crates/floorpov-capture/src/packets.rs) takes the
longest interval required by the wall clock and both tracks' decode and presentation
timestamps. It rounds up to whole microseconds. For a clocked cut, `verify_clocked`
checks video order and span, whether audio was requested and, if so, that its end is
less than 50 ms from the cutoff. Packet timing alone cannot establish audible sync.

The queue carries bytes, not a capture timestamp per packet. A full queue drops incoming
chunks. A timed-out or blocked socket write increments a counter and moves on without
retrying that buffer. Other write errors stop the writer. An expected disconnect at
shutdown is different from sustained loss during capture.

FFmpeg runs `aresample=async=1:min_hard_comp=0.100:first_pts=0`, then gain and limiting.
That filter does not establish a measured drift bound. A successful video save also does
not prove uninterrupted audio.

The [audio tests](../../crates/floorpov-capture/src/audio_pipeline/tests.rs) check source selection,
process names, PCM chunking, queue drops and writer errors without opening a device. To investigate
drift, compare an audible and visible cue near the start and end and on both sides of
a window transition. Record the device, duration, queue drops, write timeouts and measured
offsets in a [trial report](../spikes/README.md). Keep this separate from [combat log
time alignment](06-combat-log.md).
