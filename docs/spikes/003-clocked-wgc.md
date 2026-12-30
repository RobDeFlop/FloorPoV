# 003. Clocked window capture with a higher WGC cap

**Question.** Does a fresh frame follow black? Does the continuous audio track preserve
pulses across cuts? Can a 4× input cap reduce repeated motion below 10% here without
changing output cadence or missing any of the three strict 50 ms cue bounds?

**Setup.** Local debug build on `13ac99c` with pending GPU, timing and trial changes.
Windows 10.0.26300.10253, one RTX 3080, driver 621.47, 1920×1080 SDR at a reported
143 Hz. Both executable hashes matched the repository pins: clocked `d65878e7c9` for
capture and verification, bundled 8.1 for independent decode and generated load.
High, H.264 NVENC p3, 640×360. Only the [owned moving window](../../src-tauri/tests/fixtures/window.ps1)
and generated stereo PCM. No desktop, personal windows, game or audio devices.

## Procedure

Use a disposable PowerShell session in `src-tauri`. The normal `cargo test --locked`
runs the deterministic checks, not hardware recordings. For one short smoke test with
the installed trial pin, run:

```powershell
$env:FLOORPOV_TEST_CLOCKED = '1'
$env:FLOORPOV_TEST_FFMPEG = "$env:LOCALAPPDATA\FloorPoV\recording-trial\ffmpeg.exe"
$env:FLOORPOV_WGC_4X = '1'
$case = 'direct_60'
cargo test --locked --lib "recording::session::windows::tests::qualification::clocked_window::$case" -- --ignored --exact --nocapture --test-threads=1
```

Run the [cases](../../src-tauri/src/recording/session/windows/tests/qualification/clocked_window.rs)
separately. Unset `FLOORPOV_WGC_4X` for native clocked controls. Check the effective
transport, encoder and both rates in each segment log. The transition cases were
`cuts_direct_30`, `cuts_standard_30`, `resize_direct_60` and `resize_standard_60`.
Each minimizes six times, with visible markers before and after each cut pair and one
marker on black. Resize changes the client to 800×360 after the second restore.

Long runs are separate opt-ins: `long_direct_30`, `long_standard_30`, `long_direct_60`,
`long_standard_60` and `endurance_direct_60`. At 30% of each nominal duration, start
one additional bundled FFmpeg for the middle 40%, setting `$frames` to 7200, 10800 or
21600 for 10, 15 or 30 minutes respectively:

```powershell
.\bin\ffmpeg.exe -nostdin -re -readrate_initial_burst 0.001 -f lavfi -i testsrc2=size=1280x720:rate=30 -an -frames:v $frames -c:v h264_nvenc -preset p3 -b:v 4M -f null -
```

## Observed

All nine final recordings saved completely and passed metadata, screenshot, full decode
and muted WebView2 seeks in both directions. No fallback. Saved PTS equaled index/rate
from frame zero. Errors are maximum absolute flash–marker, click–marker and flash–click
in ms, including both the existing 8 kHz click check and native 48 kHz verification.
Repeats count equal adjacent nonzero motion IDs, excluding planned stills. CPU is job
seconds per recorded minute including startup and publication, excluding the renderer
and load. GPU is mean whole-device utilization and encoder utilization (%) sampled
with `nvidia-smi` every five seconds, not recorder-only cost.

| Path and cap/output | Seconds | Frames | Repeats / moving pairs | Pulses | Visible markers | Errors (ms) | CPU | GPU / encoder |
| --- | ---: | ---: | ---: | ---: | ---: | --- | ---: | --- |
| Direct 120/30 | 600.82 | 18025 | 0 / 14117 | 301 | 13 | 14.357 / 5.023 / 9.354 | 3.59 | 33.48 / 5.88 |
| Standard 120/30 | 602.20 | 18066 | 0 / 14155 | 301 | 13 | 33.167 / 5.333 / 28.208 | 11.41 | 32.47 / 5.05 |
| Direct 240/60 | 901.14 | 54068 | 3236 / 42764 | 451 | 18 | 33.173 / 5.630 / 27.667 | 4.56 | 35.58 / 6.02 |
| Standard 240/60 | 900.72 | 54043 | 3331 / 42788 | 451 | 18 | 33.574 / 5.438 / 28.250 | 14.05 | 31.36 / 7.31 |
| Direct 240/60 | 1801.38 | 108083 | 6715 / 85582 | 901 | 33 | 24.907 / 5.180 / 20.250 | 3.80 | 28.29 / 8.11 |

- The four transition files added 48 boundaries, 48 visible and 24 black markers.
  Worst errors were 41.487 / 5.720 / 36.208 ms. All 24 first paints carried the new
  generation at the frame nearest the confirmed segment origin. Seven were white,
  painted 112–267 ms into the two-second cycle. The first paint’s signed presentation
  minus paint time ranged from −39.23 to +23.75 ms. The fixture stamps the UTC phase
  used to draw the flash. This measures paint, not physical display latency.
- Across the nine files, all 2506 expected 80 ms pulses were present in full, including
  48 on black. Native `-copyts` PCM packet PTS plus sample count matched the next PTS
  without filling, gaps or overlaps. Each pulse needs consecutive samples above
  magnitude 3000 inside the recording, not AAC padding. The independent 8.1 decode found 2458
  visible onsets, all within 36.19 ms of the native click. Already-white first frames
  are checked separately, not treated as new onsets. No marker or signal offset.
- A native clocked Direct 60 pilot with six cycles repeated 270/1202 moving pairs
  (22.5%), versus 105/1129 (9.3%) in the final Direct 60 resize case. These short
  runs differ in resize and fixture instrumentation. The long 60 fps runs repeated
  7.6–7.8%. Their filters received about 87–93 samples/s, not 240. The [default
  writer](002-nvenc-60-fps.md) uses a different binary, clock and audio path.
- [Immediate visible Stop](../../src-tauri/src/recording/session/windows/tests/qualification/clocked_window.rs)
  retained the first cutoff (98.296 ms, six frames) on repeated request. Immediate
  minimized Direct Stop saved in 219 ms. The [software fault cases](../../src-tauri/src/recording/session/windows/tests/qualification/controlled_stop.rs)
  rejected missing PCM and stopped 61 ms after disconnect without finalization. Retained
  tracks recovered a partial clip with both markers and WebView2 seeks.

**Offline recheck.** The stricter checks passed on all nine archived 8.1 decodes:
2506 contiguous pulses, 48 boundaries and 143 visible markers. The largest cue error
remained 41.487 ms. Marker times came from logs rounded to microseconds and 8 kHz
clicks from logged onsets, not a new decode. Native clicks used the 48 kHz samples.
In each resize run all 257 frames from the second restore until the next minimize
request had absolute paint age below 50 ms, including three 32-pixel grid frames
across both runs. After that request the last paint could persist until black
(up to 130.08 ms old in the resize runs). Those frames still require a readable
stamp, the right generation and a matching flash, not a fresh paint.

## Pilot failures and limits

- The original fixture flash lasts **300 ms** (3,000,000 FILETIME ticks), not 150 ms.
  The five earlier unmarked white frames followed green, and their last white samples
  were 279–304 ms after a click. This fits an ongoing flash, but those older frames
  lacked a generation stamp. The native pilot reproduced fresh white paints at 129 and
  215 ms. No evidence supports shifting the timeline or dropping a first frame.
- Two resize pilots failed the test decoder. One sampled below the stamp after scaling;
  the other read 40-pixel cells during a single 32-pixel resize frame. Reinspection
  found current generations. The decoder now uses green margins to distinguish grids.
  A separate 600.78 s Direct 30 pilot failed on a cursor covering one sample in each
  of two frames. The final test requires spatial consensus within each cell of the
  same frame and fails on ambiguity. None of these pilots count in the table.
- A 240/60 Direct resize pilot exposed an actual black first window keyframe at index
  626. The first paint appeared at 627. In isolated 16-frame Direct starts after
  restore, nearest rounding produced 4/25 black starts. A pre-filter BGRA trace showed
  black at zero and a painted sample at 13.4 ms, rounded into the next interval. Using
  `fps=60:round=down` gave 0/24 black starts. Only the active 240/60 trial uses this
  change. It cannot guarantee a paint when the source supplies none in that interval.

**Conclusion.** The final sample met the stated bounds on this system. The shortened
matrix omitted additional repetitions, inverse resize/rate combinations, fresh native
and default comparisons, target closure and kill/crash cases. Device fallback was unit
tested, not forced on hardware. No claims about real audio, games, other GPUs or a new
default follow from this trial.
