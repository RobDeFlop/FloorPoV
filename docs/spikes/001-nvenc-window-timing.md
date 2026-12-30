# 001. NVENC window timing with generated audio

**Question.** Can both [default Windows paths](../architecture/04-video.md) keep 30 FPS
without missing the strict 50 ms flash–marker, click–marker and flash–click bounds?

**Setup.** Local 0.2.4 debug build on `13ac99c` with pending GPU work, Windows
10.0.26300.10253, one RTX 3080, driver 621.47, SDR display reporting 143 Hz. Bundled
FFmpeg 8.1 matched `build/ffmpeg.json`. High, NVENC p3, 640×360 synthetic window,
generated 48 kHz stereo PCM. No recorder overrides, gameplay, personal windows or devices.

**Procedure.** From `src-tauri`, run each [qualification test](../../src-tauri/src/recording/session/windows/tests/qualification.rs)
in its own process. Each 12-second recording checks three manual markers, saved metadata,
decode, presentation timestamps before resampling, screenshots and WebView2 seeks. The
15-second transition case checks two visible cues around one minimize and restore, with
a third marker on black. The [GPU test](../../src-tauri/src/recording/session/diagnostics/tests.rs)
uses its own fixture, pipe and clock. It also checks the strict 100 ms restore bound.

```sh
cargo test --locked --lib qualification::nvenc_sync_direct_30 -- --ignored --nocapture
cargo test --locked --lib qualification::nvenc_sync_standard_30 -- --ignored --nocapture
cargo test --locked --lib qualification::nvenc_sync_direct_60 -- --ignored --nocapture
cargo test --locked --lib qualification::nvenc_transition_30 -- --ignored --nocapture
cargo test --locked --lib diagnostics::tests::owned_window_capture -- --ignored --nocapture
cargo test --locked --lib recording::segments::tests:: -- --ignored --test-threads=1
```

**Isolation.** Before the change the first saved video timestamp was 33 ms at 30 FPS.
Direct flashes were about 68, 68 and 101 ms late. Standard flashes were about 54 ms
late. Both GPU test flashes were 66.67 ms late. `delay_moov` alone moved video to zero
but three of eight saved runs still missed the limit. Mapping input timestamps to their
containing interval instead of the nearest tick left one failure in six runs (53 ms).
At startup WGC samples were about 34.72 ms apart. Frame 8 carried an input timestamp of
277.78 ms, not the 266.67 ms implied by its output index. The final change used that
measured input position in the existing pre-encode clock estimate.

**Earlier series.** Absolute maxima in ms. The recording tests detected flashes on a
resampled 60 Hz grid. They printed marker and cue times rounded to 1 ms, but checked
unrounded values on that grid. The GPU test used its own decoder.

| Path | Passed | Flash–marker | Click–marker | Flash–click |
| --- | ---: | ---: | ---: | ---: |
| Direct 30 | 3/3 | 24 | 11 | 32.0 |
| Standard 30 | 3/3 | 41 | 4 | 43.7 |
| Direct 30 with transition | 1/1 | 40 | 28 | 14.1 |
| Direct 60, unchanged | 1/1 | 25 | 20 | 5.0 |
| GPU test Direct 30 | 3/3 | 33.33 | 5 | 28.33 |
| GPU test Direct 60 | 3/3 | 33.33 | 26.375 | 6.96 |

The six uninterrupted 30 FPS files had 371–372 decoded frames, starting at zero with
exact 1/30 s steps. The filter received 357–358 samples and repeated 14 per run. A 30 FPS
cap does not guarantee 30 distinct source frames every second. The 60 FPS file had 737
frames over 12.271 s between first and last PTS. The GPU test restored within 33 ms at
30 FPS and 50 ms at 60 FPS. A separate timestamp inspection confirmed 119 diagnostic
frames at exact 1/30 s steps. Its following 60 FPS run failed **motion** despite passing
cue timing. An unchanged 60 FPS recording also missed sync before the fix (about 54 ms).

Three earlier runs per 30 FPS path with the same timing change also passed, including
three additional transition runs. The largest flash–marker error across those four
joined runs was about 42 ms on the 60 Hz grid. A separate check saw about 47 ms on
that grid. The exact flash PTS for that check is unknown. These results cannot establish
a pass near the limit: the regression case at 101699/15360 s is 51.029 ms after a
6.570 s marker but only 46.667 ms late after resampling.

**Decoded PTS recheck.** Repeat the transition command five times and the Direct and
standard 30 FPS sync commands once each, serially with overrides unset. The NVENC
qualification tests now pair each 16-pixel raw frame with its packet number, time base
and PTS from the same FFmpeg decode (`-fps_mode passthrough -enc_time_base filter
-stats_mux_pre pipe:2`). Only the black-section checks still use the 60 Hz grid in the
transition case. Audio keeps `first_pts=0` at 8 kHz. Neither markers nor signals receive
an offset. Absolute maxima in ms:

| Path | Passed | Flash–marker | Click–marker | Flash–click |
| --- | ---: | ---: | ---: | ---: |
| Direct 30 with transition | 5/5 | 49.552 | 35.396 | 20.987 |
| Direct 30 | 1/1 | 42.368 | 6.476 | 36.000 |
| Standard 30 | 1/1 | 11.472 | 2.806 | 8.667 |

All five joined files started video at 323/15360 s. First-to-last video PTS spanned
15.341–15.411 s and decoded audio lasted 15.276–15.387 s. The closest pass was frame
175 at 89923/15360 s against a 5.804810 s marker. After restore in that file, frame
277 was at 151058/15360 s, not the time implied by a constant step from frame zero.
Uninterrupted Direct and standard video spanned 12.333 and 12.367 s respectively from
first to last PTS, both starting at zero. Each audio decode lasted 12.288 s. These
spans exclude the display duration of the last video frame. Less than 0.5 ms of margin
in one joined run leaves a real risk of failures on repetition.

**Stop and recovery.** Additional one-off checks used the same recorder and synthetic
inputs. Stop immediately after start confirmation found zero bytes on disk; both Direct
and standard flushed 13 frames plus audio and finalized. Closing the owned target after
two seconds retained the segment and reported an incomplete save (70 decoded frames).
All seven pinned segment tests passed.

For abrupt exit, use paced `testsrc2` and a generated sine, NVENC/AAC with the live
500 ms fragment limit. Set `-re -readrate_initial_burst 0.001` on both inputs: the
initial unbounded burst had already produced media by 350 ms. Killing FFmpeg at 350 ms
with pacing left zero bytes and no playable output. At 1.65 s two fragments recovered
30 frames. An exact-cadence assertion failed on the **last** interval of that interrupted
prefix (two ticks instead of one), also reproduced with the original flags. A separate
cut one byte into the second `mdat` recovered 15 frames plus audio, returned partial and
kept the original bytes. These interrupted outputs are not complete saves.

**Conclusion and limits.** The measured change supports native 30 FPS NVENC window capture
with audio on this setup. It does not establish a drift bound, general reliability under
load, long or repeated transitions, live audio sync or results for other hardware.
