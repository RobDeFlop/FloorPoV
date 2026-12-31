# 002. Native 60 FPS NVENC window timing

**Question.** Does the [30 FPS timing policy](001-nvenc-window-timing.md) also keep the
saved file in sync at 60 FPS? Check the header alone and isolate the effect of concat.
A single missed visible cue fails a recording. A later pass does not cancel a failure.

**Setup.** Local 0.2.4 debug build on `13ac99c` with pending GPU and 30 FPS work.
Windows 10.0.26300.10253, one RTX 3080, driver 621.47, SDR display reporting 143 Hz.
The bundled FFmpeg 8.1 matched the executable SHA-256 in `build/ffmpeg.json`.
High, `h264_nvenc` p3, 640×360 owned synthetic WGC window, generated 48 kHz stereo PCM.
No recorder overrides, other windows, game or audio devices as inputs.

## Procedure

Run from `src-tauri` in an interactive session, serially, each command in its own process.
Check `Starting recording segment` for the effective transport, encoder and both rates.
The [qualification tests](../../src-tauri/src/recording/session/windows/tests/qualification.rs)
check complete save, metadata, decode, screenshots and hidden WebView2 playback with seeks
in both directions. The 12-second cases check three visible markers. The 15-second Direct
case checks two visible markers around minimize and restore and a third marker on black.

```sh
cargo test --locked --lib qualification::nvenc_sync_direct_60 -- --ignored --nocapture
cargo test --locked --lib qualification::nvenc_sync_standard_60 -- --ignored --nocapture
cargo test --locked --lib qualification::nvenc_transition_60 -- --ignored --nocapture
cargo test --locked --lib qualification::nvenc_sync_direct_30 -- --ignored --nocapture
cargo test --locked --lib qualification::nvenc_sync_standard_30 -- --ignored --nocapture
cargo test --locked --lib qualification::nvenc_transition_30 -- --ignored --nocapture
cargo test --locked --lib diagnostics::tests::owned_window_capture -- --ignored --nocapture
cargo test --locked --lib recording::segments::tests:: -- --ignored --test-threads=1
```

Each flash uses the decoded frame's own `pts × tb` from `-fps_mode passthrough
-enc_time_base filter -stats_mux_pre pipe:2`. Audio uses `first_pts=0` at 8 kHz.
No offsets. The 60 Hz video grid in the transition test checks black sections only.
At **every visible marker**, absolute flash–marker, click–marker and flash–click must
**each be below 50 ms**. Uninterrupted files must also have `pts × tb = index / rate`
from frame zero, without rounding. Joined intervals can vary. Do not infer flash times
from the first PTS or average rate.

For the controls, vary only 60 FPS windows with audio in the default writer. Keep both
WGC and output at 60. The comparisons used temporary test builds, not runtime switches.

- **A:** original 30-only [timing gate](../../crates/floorpov-capture/src/ffmpeg.rs), so
  nearest rounding, original fragmented header and `source={n}` at 60.
- **B:** A plus `+delay_moov` only in `append_mp4` for those windows.
- **D:** extend the gate to 60. This also selects `fps=60:round=down` and
  `source={n}:{ti}` for the [startup estimate](../architecture/05-audio.md).
- **E:** second output for each of three D joins, using the same segments and intervals.
  Add only `-copyts` without `-start_at_zero` to the [concat command](../../src-tauri/src/recording/segments.rs).
  Verify packet counts and decode both outputs against the same markers. Only D went
  through library publication and WebView2. E is not in the recorder.

## Observed

The first two A Direct runs reproduced the fault. Flash–marker errors were
+58.983/+59.257/+59.275 and +65.475/+32.784/+66.395 ms. The first A standard run
also failed (+41.245/+58.101/+57.836 ms). All three had zero audio drops and timeouts.
The table counts **cue passes** and gives worst absolute errors in ms across measured
cues, including failures. Each recording used the intended transport and rates. All
recording runs reported zero PCM drops and write timeouts.

| Case | Cue passes | Flash–marker | Click–marker | Flash–click |
| --- | ---: | ---: | ---: | ---: |
| A Direct 60 | 1/3 | 66.395 | 46.067 | 25.328 |
| A standard 60 | 1/2 | 58.101 | 47.106 | 19.995 |
| A join 60 | 2/2 | 41.494 | 36.166 | 30.328 |
| B Direct 60 | 2/2 | 44.242 | 3.633 | 41.333 |
| B standard 60 | 2/2 | 20.316 | 15.643 | 21.000 |
| B join 60 | 2/2 | 45.448 | 29.797 | 21.987 |
| D Direct 60 | 3/3 | 39.000 | 6.739 | 34.000 |
| D standard 60 | 3/3 | 31.110 | 8.756 | 29.000 |
| D join 60, including three paired runs | 6/6 | 43.874 | 34.039 | 20.052 |
| E join 60, paired only | 3/3 | 19.998 | 12.664 | 14.333 |
| D Direct 30 | 1/1 | 17.644 | 7.644 | 10.000 |
| D standard 30 | 1/1 | 12.473 | 8.450 | 20.333 |
| D join 30 | 1/1 | 29.787 | 28.569 | 21.922 |

A uninterrupted video started at 246/15360 s, not zero. The initial runs used the old
rounded cadence check. Two more A Direct runs failed the new exact check at frame zero:
the first stopped before cue analysis (excluded from cue counts), the second passed all
three cues but failed cadence. Neither is a full pass. The final test logs cues first.
All uninterrupted B and D files passed exact cadence. D at 60 had 736–741 frames and
12.203–12.267 s of decoded audio. WGC delivered 589–593 samples and the filter repeated
147–148 per file. Constant output rate does not mean distinct frames or identical ends.

### Paired joins

Inspect each input and both outputs with the pinned executable:
`ffmpeg -nostdin -v error -xerror -copyts -i FILE -map 0:v:0 -map 0:a:0 -c copy -f framecrc -`.
These are packet timestamps, not the first audible sample. All three pairs gave the
same origins, in ticks. Video time base was 1/15360, audio 1/48000.

| File | Video first DTS / min PTS | Audio first DTS / min PTS |
| --- | ---: | ---: |
| Both window segments | −256 / 0 | −1024 / −1024 |
| Black segment | 0 / 256 | 0 / 0 |
| D joined | 67 / 323 | 0 / 0 |
| E joined | −256 / 0 | −1024 / −1024 |

Each pair retained the same packet counts (video/audio: 882/691, 882/687, 884/688).
The D end timestamps also exceeded E by 323 video and 1024 audio ticks. Against the
same markers before and after the cuts, E moved flashes earlier by 21.029 ms and clicks
by 21.375 ms on the audio analysis grid. Worst paired D errors were 41.026/34.039/13.987 ms
in table order. E reduced marker errors but did not remove relative A/V skew. This is
not evidence for changing concat globally or subtracting a fixed marker offset.

### Stop, recovery and diagnostics

- In separate one-off checks, use the same 60 FPS `encounter` setup but request Stop
  immediately after start confirmation. Both live segments were still empty. Direct
  finalized 20 frames and standard 19, both with 256 ms of decoded audio.
- Copy the live Direct segment two seconds after start. In a disposable workspace cut
  the copy one payload byte into its second `mdat`. `publish_segments` returned partial,
  retained the 28,315 original truncated bytes and recovered 30 frames and 491 ms of
  audio. Frame 29 was at 0.500 s, not 29/60 s. This was not a complete save. All seven
  pinned segment tests passed. This cut does not measure losses in an actual crash.
- Run the [separate GPU fixture](../architecture/04-video.md#on-demand-gpu-test) once
  each on A and B and six times on D. Each process checked 30 then 60 FPS. All eight
  30 FPS checks passed. At 60 FPS, A and B passed and D passed **5/6**. One D report
  failed `motion` despite 83/81 distinct frames and a restore error of 48 ms. Both cues
  measured +16.667/+5.000/+11.667 ms in table order. The [motion check](../../src-tauri/src/recording/session/diagnostics/media.rs)
  also rejects zero or decreasing IDs and a lost restore bit. The report cannot distinguish
  those causes. Four follow-ups logging invalid rows did not reproduce it. This fixture
  uses a separate clock and 60 Hz analysis grid. It does not publish a recording.

**Conclusion and limits.** The header change alone moved uninterrupted video to zero and
passed these short controls. D also passed, including six joins. This sample cannot rank
B and D or isolate the effect of rounding from startup estimation. The [fallback test](../../src-tauri/src/recording/session/windows/tests.rs)
checks the retained NVENC rate and timing after a simulated pre-media failure, not a
hardware fault. Diagnostic motion remains unresolved. Sustained load, repeated cuts in
one recording, device audio, gameplay and other hardware remain [open](../architecture/12-decisions.md#needs-evidence).
