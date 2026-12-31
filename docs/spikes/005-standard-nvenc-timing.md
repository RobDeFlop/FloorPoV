# 005. Standard NVENC timing with enhanced recording off

**Question.** Can standard capture skip the [native timing correction](002-nvenc-60-fps.md)
without breaking the saved recording checks? The correction landed in `8aabb7b`,
before the saved preference integration in `64ff8b0`.

**Setup.** Local debug build based on `6a92370` with review fixes. Windows 10.0.26300,
one RTX 3080, driver 32.0.16.2147, SDR, bundled FFmpeg 8.1. The
[qualification fixture](../../src-tauri/src/recording/session/windows/tests/qualification.rs)
records its own window and generated audio for 12 seconds with three visible cues.
The segment logs confirmed Baseline, H.264 NVENC and equal input and output rates.

**Procedure.** Run each command once per case, serially from `src-tauri`. For A,
temporarily return false from `uses_nvenc_window_timing` for standard starts.
This restores default fps rounding, the original fragmented header and index-only
clock estimation. For B, use the [current gate](../../crates/floorpov-capture/src/ffmpeg.rs)
without a transport opt-in. Do not change the thresholds.

```sh
cargo test --locked --lib qualification::nvenc_sync_standard_30 -- --ignored --nocapture
cargo test --locked --lib qualification::nvenc_sync_standard_60 -- --ignored --nocapture
```

**Observed.** Maximum absolute offsets across the three cues, in milliseconds:

| Case | FPS | Flash to click | Flash to marker | Click to marker | Result |
| --- | ---: | ---: | ---: | ---: | --- |
| A | 30 | 40.299 | 82.851 | 42.552 | Failed the 50 ms marker bound |
| A | 60 | 0.995 | 38.875 | 37.614 | Failed first-frame cadence, 246 ticks at 1/15360 s |
| B | 30 | 17.000 | 21.580 | 5.276 | Passed |
| B | 60 | 4.000 | 17.606 | 13.606 | Passed |

**Conclusion and limits.** Keep the timing correction independent of the preference.
The comparison covers two short synthetic standard recordings per case on one machine.
It does not isolate individual FFmpeg flags or establish performance during gameplay.

**Separate diagnostic check.** The [owned-window test](../../src-tauri/src/recording/session/diagnostics/tests.rs)
ran once at both rates using the [hardware procedure](../recording-trial.md).
Both runs confirmed Direct NVENC, decode, color, distinct frames and restore.
Absolute flash-to-click offsets before and after restore were 28.33 ms at 30 FPS
and 11.67 ms at 60 FPS. This does not qualify AMD or device audio.
