# Windows window capture trial (#67)

Both trials are off by default. On the test PC the clocked recorder saved a complete MP4 without restoring the minimized window. The default recorder still required partial recovery in that case. Restore the selected window before stopping the default recorder. Neither trial is qualified for gameplay.

## Test GPU capture without recording personal content

In **Settings > Recording > Video**, choose **Test GPU capture**. The checkbox can stay off.
The test uses the current draft encoder, quality and frame rate without saving them. It
ignores the recording source, audio settings and trial overrides. It opens a generated
window, sends synthetic audio directly to FFmpeg, minimizes and restores the window and
decodes the result. Canceling or starting a recording closes the test. The test has its
own 60-second limit. If FloorPoV can’t remove the test file, it keeps trying, even after
you restart the app. You can still record. Wait for cleanup to finish before testing
again or exporting the report.

Check the path and encoder separately. A standard result with NVENC or AMF is not a
Direct pass. **Export report** opens Save As for an anonymous JSON file. The report
contains test settings, broad GPU information, checks and measurements, not your video,
window title, file paths or system identifiers. Nothing is uploaded. To replace a file,
confirm the overwrite after Save As. If the file changed or the drive does not support
safe replacement, choose a new name. Starting a new test or leaving Settings clears
the previous result. This short test does not measure game performance or live audio sync.

## Run or reset the trial

In **Settings > Recording > Video**, check **Enhanced GPU recording (experimental)** and click **Save changes**. The checkbox is off by default. No settings migration is needed.

At the next manual or automatic start, the saved setting requests Direct for eligible
windows on NVIDIA or AMD. With no trial overrides, a visible window on one verified
NVIDIA GPU with SDR outputs also uses the clocked recorder with NVENC or Auto selecting
NVENC. It samples at up to 120 fps for 30 fps output or 240 fps for 60 fps output.
It keeps the saved audio choice, including off. AMD with AMF keeps the previous recorder
and the selected input rate. The GPU test does not check the clocked recorder or 4×.

The clocked recorder needs a verified copy of `ffmpeg.exe` in
`%LOCALAPPDATA%\FloorPoV\recording-trial`. FloorPoV does not download it. If the file
is missing, unreadable or fails verification, an otherwise eligible start keeps the
previous recorder and Direct request at the saved rate. When visible recording starts,
the player says “Enhanced recording is unavailable. Using the previous recorder.”
The minimized warning takes priority until you restore the window. An unsupported
configuration alone does not trigger this message.

A Direct failure before media can retry standard capture with NVENC and keep 4× on the
same eligible adapter. If Auto switches encoders, the saved option uses the previous
recorder without 4×. FloorPoV never changes an explicit encoder or switches recorders
after media starts.

### Developer overrides

Setting any of `FLOORPOV_RECORDER`, `FLOORPOV_WGC` or `FLOORPOV_WGC_4X`, even to an
empty or invalid value, disables the checkbox’s automatic clocked and 4× selection.
Only `FLOORPOV_WGC` overrides the saved Direct request. Remove all three variables to
restore the full saved behavior.

To test the clocked recorder separately, quit FloorPoV, including its tray process. From the repository root in Windows PowerShell, run:

```powershell
.\scripts\fetch-ffmpeg.ps1 -Clocked  # once per pinned version
$env:FLOORPOV_RECORDER = 'clocked'
$env:FLOORPOV_WGC = 'baseline'       # independently choose 'direct' or 'direct2x'
bun run tauri dev
```

`FLOORPOV_RECORDER=clocked` selects the new writer only for window capture. With overrides present, other values or an unset recorder variable use the default recorder. Display capture and normal file tools keep the bundled FFmpeg 8.1. The trial uses the separate `build/ffmpeg-clocked.json` pin. The download checks the archive and executable hashes. Each clocked start verifies the executable again and holds it open through publication. A missing, unreadable or mismatched file blocks that explicit start instead of silently switching recorders. The optional executable can stay in `%LOCALAPPDATA%\FloorPoV\recording-trial` or be removed while FloorPoV is closed.

For the optional higher sampling cap, also set `$env:FLOORPOV_WGC_4X = '1'` before
launching. Use `direct` or `baseline` with the clocked writer and NVENC. Start with a
visible window on one verified NVIDIA GPU with SDR outputs. The cap rises to 120 for
30 fps or 240 for 60 fps. The file stays at the selected rate. This does not guarantee
more distinct frames. `direct2x` excludes this option. Check `input_rate` and
`output_rate` for each window segment. See [the synthetic results and short test](spikes/003-clocked-wgc.md).

To reset both trials, clear **Enhanced GPU recording (experimental)** and click **Save changes**. If you set environment overrides, quit FloorPoV completely, then run this in the same PowerShell session before relaunching:

```powershell
Remove-Item Env:FLOORPOV_RECORDER, Env:FLOORPOV_WGC, Env:FLOORPOV_WGC_4X -ErrorAction SilentlyContinue
```

To test a capture mode with the default writer, set only `FLOORPOV_WGC`. The table shows transport and input caps without clocked 4×.

| `FLOORPOV_WGC` | Eligible window input | Saved rate |
| --- | --- | --- |
| Unset | Direct if saved on, baseline if saved off, cap 30/60 | 30/60 |
| `baseline`, empty or invalid | WGC, CPU download and conversion, cap 30/60 | 30/60 |
| `direct` | WGC D3D11 to H.264 NVENC or AMF with the default writer, cap 30/60 | 30/60 |
| `direct2x` | NVIDIA/NVENC trial only, cap 60/120 | 30/60 |

Select a visible window and Auto or the matching encoder. The default writer requires one verified NVIDIA GPU with NVENC or AMD GPU with AMF and SDR outputs for Direct. Auto tries the matching encoder first. Direct 2× and clocked Direct remain NVIDIA-only. Enable recording diagnostics for filter counters on baseline. A minimized start stays on baseline for the entire recording. Display recording, other encoders and unknown or mixed configurations use baseline. A stale selection needs a new choice in Settings. FloorPoV never restores by title alone or changes a window request into desktop capture.

Check `Window capture eligibility`, `Starting recording segment` and `Retrying before media start` in the logs. Compare **effective** modes, not requested ones. A successful CPU fallback is not a GPU-direct result. Encoder options describe the bundled build. Start checks an actual encode and decode, with a 30-second hint for matching device, binary and video settings. The live encoder must report video progress and the selected audio handoff must start. The 15-second startup deadline is not a recording limit.

A failed join, forced stop or interruption can leave original files in a `.<recording>_segments_*` folder beside the recording. Keep that folder if the app reports a partial save. A partial result is not a `recording-finalized` success and does not qualify for automatic short-pull deletion.

AMD eligibility and fallback have controlled tests only. Real AMD validation is pending.
On a single AMD GPU with SDR outputs and bundled FFmpeg, run this from `src-tauri` on
an interactive Windows desktop:

```sh
cargo test --locked --lib diagnostics::tests::owned_window_capture -- --ignored --nocapture
```

Record both reports. Require `vendor: amd`, Direct and `h264_amf` at 30 and 60 FPS.
Check playback, color, distinct frames, restore and both sync offsets at each rate.
A standard fallback or an NVIDIA pass does not qualify AMD.

## Qualification report

Local working tree based on `2e9458d`. Windows, RTX 3080, driver 621.47, 1920×1080 display reporting 143 Hz. `src-tauri/bin/ffmpeg.exe` matched the FFmpeg 8.1 SHA-256 in `build/ffmpeg.json`. No personal window or live audio was used. These are synthetic checks, not gameplay benchmarks.

### Clocked recorder in the application

`src-tauri/src/recording/session/windows/clocked.rs` runs behind the window opt-in. The first Stop sets a monotonic cutoff for video, audio and the combat watcher. The watcher can follow a new encounter while the previous file is saving. One continuous audio worker uses the selected source. It waits for PCM, trims preroll to the video origin and drains only up to the requested sample. A confirmed minimize switches to paced black frames. Black ends at Stop or at the next confirmed window segment. An interrupted writer, a missing audio tail or a failed join cannot produce a successful save event.

The clocked encoder disables B-frames to avoid storing later reference pictures in the published file. The muxer trims only video packets, then checks the frame count, presentation order and track ends before publication. The regression fixture rejects a reordered stream and checks all decoded frames and AAC payloads at six cuts on an ordered stream. The app does not use the older MP4 edit experiment. A failed recording can leave untrimmed source files in its recovery folder. Treat them as private. This trial uses extra temporary disk space for separate tracks and a staged MP4. It does not automatically reconstruct interrupted tracks.

The integrated `-Clocked -Scenario last-black` run passed all four cases with the window still minimized. On this run capture released in 37–72 ms. The decoded video end was within 15 ms of Stop. Audio matched Stop to the logged millisecond in all three cases with audio. These are short, synthetic clips, not guarantees for long recordings.

| Encoder and input | Stop to MP4 | Video end vs. Stop | Audio end vs. Stop |
| --- | ---: | ---: | ---: |
| NVENC baseline, 60 fps | 323 ms | +4 ms | 0 ms |
| libx264 baseline, 30 fps | 256 ms | −15 ms | 0 ms |
| NVENC direct, 60 fps | 293 ms | −4 ms | 0 ms |
| NVENC direct 2×, 60 fps | 246 ms | −1 ms | Off |

A second four-case run saved in 229–301 ms. The four delayed-Stop cases with WebView playback passed in 245–292 ms. The same writer passed all 12 immediate, 175 ms and repeated-minimize checks. Capture released in 23–309 ms and publication took 222–535 ms from Stop. The quick checks covered visible Stop, motion behind an overlay, repeated restores, a minimized start, manual markers, playback, target closure and explicit reselection. The short Direct 2× sync check measured 16.1 ms between each of three flashes and clicks.

- The Tauri command check saved after manual Stop in 196 ms, after an unattended start and Stop entirely while minimized in 240 ms, and through shutdown in 215 ms. The target stayed minimized until each save completed. The test checked actual app events, marker metadata, decode and screenshots with the bundled 8.1. The already-minimized window had no usable client rectangle, so the recorder used its 1920×1080 fallback canvas. This does not capture the display. These three cases ran without audio.
- The 15-minute minimized run used baseline NVENC at 60 fps with continuous generated audio and the integrated fragmented writers. The target stayed minimized. Stop was at 901.181 seconds. The MP4 contained 54,071 frames and 451 clicks. Video ended at 901.183 seconds and audio at 901.182 seconds. Capture released in 74 ms and publication took 1,743 ms from Stop. WebView2 sought to all four markers in both directions. Most frames were black, so this run does not measure finalization time for a large gameplay file.
- The two-minute Direct 2× resize and restore check retained seven sections. All six visible flash-to-click offsets were within 28.8 ms. Video and audio lasted 120.117 and 120.122 seconds. WebView2 sought to all nine markers in both directions.
- Under competing 1080p60 encodes, one repeated-minimize clip missed the short-clip publication deadline. Capture released in 69 ms and the MP4 was complete with correct track ends, but publication took 3,049 ms. The reason is unknown. The repeat passed all eight cases, releasing capture in 31–171 ms and publishing in 211–511 ms. The largest visible flash-to-click offset was 32.8 ms. Logs now separate join, mux and packet verification time from final publication.
- The five interruption checks passed. Missing audio prevented startup. Disconnecting PCM or terminating the AAC or black writer stopped the session in 51–60 ms. Interrupted sessions did not report successful publication. The harness recovered video, audio and two markers from the retained files in each of the four interrupted cases, including process termination. In a previous run a recovered file decoded and supplied screenshots but the WebView2 check timed out. The timeout did not recur in the full repeat. The harness now reports which playback step stalled.

### Default recorder: motion and privacy

The table shows one run per cell, 640×360 client, high quality (p3), NVENC, audio off. The test target draws binary frame IDs from a monotonic timer, alternating motion with 400 ms static intervals. A separate magenta window covers part of it. Each test waited 2.6 seconds after startup confirmation before requesting stop. Moving-frame counts exclude static IDs. Distinct counts exclude consecutive repeats. The varying start phase, capture delay and stop latency make raw totals unsuitable for comparing speed. No magenta appeared in the sampled decoded bands. The direct cases also checked the MP4 color tag to reject fallback.

| Effective mode | Output fps | Delivered | Filter drops / duplicates | Decoded moving / distinct / repeated | Static | Start / stop / finalize (ms) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Baseline | 30 | 89 | 0 / 4 | 81 / 77 / 4 | 12 | 836 / 227 / 41 |
| Direct | 30 | 86 | 0 / 4 | 77 / 73 / 4 | 13 | 879 / 100 / 41 |
| Direct 2× | 30 | 142 | 53 / 0 | 65 / 65 / 0 | 24 | 566 / 75 / 41 |
| Baseline | 60 | 137 | 0 / 34 | 140 / 112 / 28 | 31 | 704 / 101 / 40 |
| Direct | 60 | 137 | 0 / 34 | 148 / 118 / 30 | 23 | 775 / 76 / 41 |
| Direct 2× | 60 | 185 | 31 / 18 | 130 / 106 / 24 | 42 | 463 / 100 / 40 |

The 60 fps same-cap run repeated 30 of 148 moving frames. Doubling the cap repeated 24 of 130. At 30 fps it went from 4 of 77 to 0 of 65. A second run at 60 fps gave 27/138 repeated moving frames on baseline, 29/149 on direct and 25/135 on direct 2×. At 30 fps the repeat counts were 4/78, 4/81 and 0/63. Filter drops during oversampling include intentional selection. Filter duplicates alone do not measure lost motion. Do not infer a preferred cap or a CPU improvement from these samples. The second direct run can reuse the first direct probe.

### Default recorder: continuity, color and recovery

- **Repeated minimize and restore:** FFmpeg acknowledged `q` but waited for another WGC frame with both NVENC and libx264. Waiting for exit before starting black caused a forced stop after four seconds. The recorder now stops the old audio workers, requests shutdown and starts black without waiting for the old video writer. It allows four seconds for black to start. One closing writer can retain an encoder slot while minimized. The recorder reaps it before restarting window capture or publishing. Baseline, direct and direct 2× each produced a complete five-section recording with four markers after 5.2-second and 0.7-second minimized holds. The regression test rejects partial saves.
- **Stop while minimized: failed.** Without a restore, WGC never supplied the last frame on this PC. Direct 2× required termination. The recording decoded as window then black, both markers and screenshots were readable, no child remained and the original parts were retained. This is a partial save. Do not count it as a pass or close #2 based on these checks.
- **Close and reopen:** closing the target preserved the interrupted clip and warned about the partial save. A screenshot at the instant of destruction was not available. The recovery test checks a marker one second before closure. It rejects the stale selection and verifies a fresh recording after explicitly selecting the replacement.
- **Software baseline:** requesting direct 2× with libx264 at 30 fps while minimized produced paced black, then the selected window after restore. The full join decoded. This tested the software path on the NVIDIA host, not an AMD or Intel adapter.
- **Color:** an uncorrected direct sample signaled full-range RGB in the container, while the H.264 decoder reported limited-range BT.470BG. A known RGB (34,139,34) patch gave Y′CbCr (98,97,89) and decoded near (32,138,32) on both paths. The direct probe checks this conversion, decoded 4:2:0 and signaling. Black uses the matching encoder input. Joins compare AVC configuration, stream parameters and container color tags. No BT.709 matrix was forced. This is not a full visual or WebView color evaluation.
- **AAC boundary regression:** three two-second 1080p60 H.264 segments, red/black/red, synthetic 48 kHz stereo AAC. Exact two-second concat directives failed with non-monotonic DTS on both paths. Measured boundaries were 2.033334 s for libx264 and 2.021334 s for uploaded BGRA/NVENC. Each validated join retained 360 video and 285 audio packets, decoded every video frame and passed the color checks across both cuts. These numbers are fixture results, not constants. Silence cannot establish A/V offset.
- **Fault tests:** generated encoder rejection, successful exit with no decoded frames, excessive width and misleading WGC text, post-probe failure, disk/access/audio faults, cancellation, retry, quit, stale selection and output retention use a controlled executable. A separate pinned generated 5120×1440 D3D11 test on this GPU reported a 4096 width limit and −40 without WGC. That limit is not universal. The pinned recovery fixtures cover a fragment missing its media and a complete fragment followed by a torn tail.

### Default recorder: automated qualification evidence

The Windows harness records the 640×360 synthetic window at 60 fps with direct 2× and high quality. It measures recorder CPU with a Windows job object that includes short-lived FFmpeg children and excludes the stimulus. It checks for remaining children after stop. GPU figures sum matching process counters by engine type and average available samples. A missing counter is not zero. Some runs overlapped other synthetic tests or builds. These numbers cannot establish a performance improvement.

- **15-minute encounter:** the generated PCM run decoded 451 flashes and 451 clicks. The measured offsets at the start, middle and end were all 21.3 ms. Manual markers were within 33 ms of each flash. The video and audio spans were 900.517 and 900.480 seconds. The writer reported 54,030 frames, no audio queue drops or write timeouts and a complete save. Startup took 1,156 ms, stop 101 ms and publication 402 ms. CPU was 4.40 seconds/minute. GPU sampling began during the run, not at launch. Across 485 samples, mean copy, 3D and encode counters were 0.000%, 5.100% and 3.276%. The run checked full decode and screenshots before the WebView check and shorter PCM connection poll were added. It did not use live WASAPI audio.
- **Ten pulls:** ten 30-second recordings with audio off in one process. All decoded, saved screenshots and reset the marker clock. No recorder child remained at the stop checks. Median CPU was 3.98 seconds/minute. Recorder private bytes rose from 4,075,520 to 4,370,432 with intervening declines. This short run does not rule out a leak.
- **Synthetic sync:** the window flashes and a test-only 48 kHz stereo producer sends a pulse on the same UTC boundary. The producer replaces WASAPI only. Audio still traverses the queue, TCP, filters and AAC encoder. Initial tests found clicks 203–233 ms late. Opening video first and discarding PCM queued before the FFmpeg connection removed the persistent startup offset. One short test still measured 52.6 ms between flash and click, outside the 50 ms limit. We reduced the connection poll from 25 ms to 5 ms and switched the test flash to the precise Windows clock. The next short run measured 12.0 ms at each of three markers. No fixed correction was applied.
- **Two-minute transitions:** three minimize/restore cycles including a 6.5-second hold and a resize to 800×360. One complete MP4 retained seven sections and nine manual markers. All six visible checks around the cuts measured 18.3–41.7 ms absolute A/V offset. CPU was 6.29 seconds/minute. Across 59 GPU samples the mean engine counters were copy 0.000%, 3D 1.311%, encode 2.706%. The copy counter rounded to zero. This does not prove zero GPU copies. A second run after the timing changes passed the six checks at 12.6–31.5 ms. WebView2 played the joined file and sought to all nine markers forward and backward. The decoded video and audio spans were 120.367 and 120.240 seconds. Check the tail separately: matching pulses do not guarantee identical stream lengths.

### Why switching FFmpeg alone did not fix Stop

The default recorder uses 8.1. On this PC, 8.1 and the standard Gyan 9.1 essentials build both failed the same NVENC direct 2× test with audio off. The window writer did not exit after `q` without another WGC frame. Killing it left a partial save. A decodable recovery file does not pass.

The separate Gyan essentials snapshot `2026-12-28-git-d65878e7c9` includes [FFmpeg's `dup_frames` change](https://github.com/FFmpeg/FFmpeg/commit/9627f9767827). It can repeat the last frame when WGC stops delivering frames. FloorPoV still switches to black on minimize. This change alone does not distinguish a real frame from a repeated one. Newer FFmpeg builds also reject `-thread_queue_size` on the PCM input. Removing that input option left the output queue and audio filters unchanged. The pinned 8.1 synthetic sync check then measured 8.3 ms A/V offset at each of three markers.

The snapshot let the writer exit cleanly without restoring the target. Baseline NVENC, direct NVENC, direct 2× NVENC and baseline libx264 produced playable joins. The motion and overlay checks, close and reopen, seven media fixtures and two-minute transition test passed. WebView2 sought to all nine transition markers. The six visible checks measured 0.3–28.2 ms absolute A/V offset. A separate short run missed the marker-to-flash limit by about 2 ms and one minimized click landed 63 ms after its marker. Repeats passed those checks.

With the default recorder, 8.1 returned a partial save in all four `last-black` cases. The snapshot produced four complete files, but all four missed the end-time check. These are elapsed times on short clips, not performance benchmarks. Positive offsets mean the decoded track ended after the requested Stop. Video was sampled at 60 fps for analysis.

| Snapshot case | Stop to saved MP4 | Video end vs. Stop | Audio end vs. Stop |
| --- | ---: | ---: | ---: |
| NVENC baseline, 60 fps | 258 ms | +71 ms | −28 ms |
| libx264 baseline, 30 fps | 302 ms | +185 ms | −304 ms |
| NVENC direct, 60 fps | 312 ms | +91 ms | +16 ms |
| NVENC direct 2×, 60 fps | 318 ms | +113 ms | Off |

An earlier libx264 run ended audio 347 ms before Stop despite no reported audio drops or timeouts. FFmpeg [polls `q` at most once per 100 ms](https://github.com/FFmpeg/FFmpeg/blob/d65878e7c9/fftools/ffmpeg.c). Sending it cannot set an exact end timestamp. In an isolated test, ending the PCM stream and using `-shortest` instead of sending `q` for black video delayed startup past the four-second limit. Reducing the buffer allowed startup but extended video 633 ms past Stop. Neither experiment is enabled.

### Earlier isolated Stop prototype

The initial prototype used the same snapshot, window writer and synthetic target. These results predate integration. It counts flushed video packets at minimize and supplies a six-byte black frame for each remaining output frame. The Stop timestamp sets the final frame count. One separate AAC writer takes generated PCM across the transition, trims preroll to the confirmed video origin and drains only up to the requested sample. Closing both pipes lets the encoders flush. The test joins the video and copies the audio track into the MP4 without re-encoding the window.

One early run failed on direct NVENC. A deterministic test exposed a case where Stop arrived before the final PCM block reached the writer. The writer now accounts for queued blocks, holds one block for a concurrent Stop and rejects missing samples rather than padding a short recording.

Two consecutive runs with the revised prototype saved eight complete clips. Each included about 5.5 seconds of minimization. The target was still minimized after saving. Each MP4 fully decoded, supplied screenshots and played in WebView2 with seeks to both markers in both directions. No recorder child remained at the stop check. The audio cases checked every two-second pulse between the markers, including the last pulse about 120 ms before Stop. Absolute flash-to-click offsets at the visible marker ranged from 0.7 to 20.5 ms.

| Test-only case | Stop to saved MP4 (ms) | Video end vs. Stop (ms) | Audio end vs. Stop (ms) |
| --- | ---: | ---: | ---: |
| NVENC baseline, 60 fps | 285 / 297 | +3 / 0 | 0 / 0 |
| libx264 baseline, 30 fps | 233 / 269 | +8 / −4 | 0 / 0 |
| NVENC direct, 60 fps | 299 / 284 | 0 / −7 | +1 / 0 |
| NVENC direct 2×, 60 fps | 245 / 244 | −4 / −7 | Off |

Times use the logged track lengths and Stop timestamp rounded to milliseconds. These were the initial delayed-Stop tests.

### Immediate Stop, restoration and longer holds

The expanded prototype records the first Stop timestamp when the recording state takes the stop signal. A second request cannot move that timestamp. The immediate and 175 ms tests request a manual stop and wait for the pending save through the quit path. The other cases initiate Stop through the quit path. The prototype takes the window frame count after the encoder flushes. If Stop arrives before the black writer opens, it fills a shortfall only when the selected window is still minimized. After a restore, black ends at the next confirmed window segment's origin.

An immediate cut can land between H.264 frames stored out of display order. Dropping every packet past the cutoff changed some decoded frames. A packet count alone could present later frames, and `-frames:v` also dropped the final AAC packet in a generated fixture. The prototype used the candidate's video-only `trim` bitstream filter in packet-index mode. It kept required reference pictures and limited presentation with a single MP4 edit. For six cuts at frames 60 through 65, every decoded frame checksum matched the uncut prefix and the AAC payload hashes matched the original tracks. An edit hides reference samples from playback, but does not erase them. This is not a privacy boundary for visible-window recording after Stop.

The isolated runs passed all 16 short cases across the four configurations above. Each repeated case retained six alternating window and black sections and six markers. All targets stayed minimized through publication. All clips decoded and played in WebView2 with forward and backward marker seeks. No recovery folder or recorder child remained. The table shows elapsed times and maximum absolute end errors from the rounded logs. The audio column excludes runs with audio off.

| Stop after minimization | Capture release (ms) | Stop to saved MP4 (ms) | Video error (ms) | Audio error (ms) |
| --- | ---: | ---: | ---: | ---: |
| Immediately | 79–143 | 161–303 | 12 | 0 |
| 175 ms | 29–294 | 256–533 | 7 | 1 |
| After three minimizes and two restores | 35–78 | 399–459 | 8 | 1 |
| After about 5.5 seconds | 33–65 | 269–335 | 15 | 0 |

A separate 15-minute baseline NVENC run saved 54,127 frames and 452 generated clicks. Stop was at 902.125 s. Video ended at 902.117 s and audio at 902.125 s. Publication took 1,728 ms from Stop. WebView2 sought to all four markers in both directions. This run started before the immediate-cut changes and did not need a video trim. It overlapped other synthetic tests.

During overlapping tests, one libx264 capture release took 2,249 ms and one direct NVENC flash lagged its click by 348 ms. Both missed the limits. The cause of those two outliers is still unknown.

### Competing encodes and interrupted recordings

`prototype-load` runs a separate FFmpeg process encoding a generated 1080p60 pattern with NVENC and four libx264 threads at the same time. It reported 6,141 frames in 102.3 seconds. All four immediate and four repeated-minimize cases passed. Capture released in 39–167 ms. Publication took 272–479 ms from Stop. The maximum absolute errors were 7 ms for video end, 1 ms for audio end and 33.4 ms between a visible flash and its click. This workload did not reproduce the earlier outliers. It does not simulate a busy game.

The initial failure tests found that the prototype could start without PCM and keep recording black after losing audio. Killing the black writer lost the entire minimized section. A separate interrupted AAC encode left only a 44-byte header. The prototype now waits for the first generated PCM block before opening video. It rejects a missing tail, including an open queue that supplies no PCM for 500 ms. Both writers flush half-second fragments. The AAC writer uses `hybrid_fragmented+delay_moov` to retain the priming edit on clean shutdown. The fragment interval does not bound how much unflushed media a crash can lose.

After the writer changes, all 16 short cases passed again. The largest end errors were 16 ms for video and 1 ms for audio. An accelerated audio-only comparison used 902.125 seconds of generated PCM with 452 pulses after preroll. With and without fragmentation, the AAC payload hashes and the decoded 8 kHz mono PCM hashes matched. This comparison did not exercise real-time capture.

`prototype-faults` passed five cases on the software baseline. Missing PCM rejected startup without leaving a recording. Disconnecting PCM or terminating only the AAC or black writer stopped the session in 30–71 ms. Each produced a warning, kept recovery files and emitted no successful save. The fifth test terminated a separate Windows job containing just the synthetic recorder, target and encoders. It left an empty MP4 reservation, both manual markers and the recovery workspace.

In all four interrupted recordings, the test harness assembled a partial MP4 from the retained video and audio inside the workspace. It decoded the tracks, checked the visible and minimized markers, extracted screenshots and sought to both markers in both directions in WebView2. In the full process crash the recovered video and audio lasted 6.900 and 7.147 seconds. Recovery can lose the tail. The app does not automatically rebuild these files. The earlier prototype run predates the new audio writer settings. The integrated run above used the new settings.

### Not qualified

Long high-motion recordings, the actual hotkey and encounter triggers, the busy WoW workload, p99 game frame time, live desktop and WoW-only audio isolation and sync, live combat events, the effect of disabling B-frames on quality and the packaged playback UI still need checking. The WebView test uses a hidden Tauri WebView2 host and the asset protocol, not the full React player. Hybrid, HDR and other hardware remain unqualified. The scripted picker tests are not macOS or Linux support.

Before enabling any configuration, run baseline/direct/direct2x for two minutes each at 1080p60 and 1440p60. Rotate the first mode across three rounds per resolution. Hold driver, scene, bitrate, preset and audio fixed. Record effective mode and fallback separately. Require at least 20% lower median recorder CPU time, at most 5% worse p99 game frame time, no increase in missing motion and absolute A/V offset below 50 ms at start, end and every cut. Check synchronized flashes, clicks and markers at start/middle/end over 15 minutes. Exercise ten pulls without restarting, and a separate two-minute transition run with first/last black, resize and close/reopen. Verify privacy, each audio scope, marker reset, complete decode, WebView seeks in both directions, screenshots, worker cleanup and memory. A partial save fails qualification.

## Repeat the checks

Use the pinned executable from `docs/ffmpeg.md` for the ignored media tests. The last command opens synthetic windows and needs an interactive SDR desktop with NVENC. Run it separately from other workloads.

```powershell
cd src-tauri
cargo test --locked
# On a single supported SDR GPU, check both test rates using only the generated window and audio.
cargo test --locked --lib recording::session::diagnostics::tests::owned_window_capture -- --ignored --nocapture
cargo test --locked --lib recording::segments -- --ignored --nocapture
cargo test --locked --lib controlled_window -- --ignored --nocapture --test-threads=1
```

For the Windows harness, run these from the repository root in Windows PowerShell. Use an interactive SDR desktop with NVENC. Keep the synthetic windows open. The script checks the pinned FFmpeg hash and launches each ignored test in a separate process. It never requests live audio. A failed assertion exits nonzero. A skipped hardware test is not a pass.

```powershell
.\scripts\qualify-recording.ps1 -Scenario quick       # motion, privacy, minimize/restore, sync, playback, close/reopen
.\scripts\qualify-recording.ps1 -Scenario transitions # two minutes with synthetic audio and resize
.\scripts\qualify-recording.ps1 -Scenario encounter   # 15 minutes with flashes, clicks and markers
.\scripts\qualify-recording.ps1 -Scenario pulls       # ten 30-second recordings in one process
.\scripts\qualify-recording.ps1 -Scenario last-black  # strict gate, currently fails on this PC
```

`-Scenario all` runs the scenarios in that order and stops at the first failure. Run `last-black` separately to collect results for all four configurations, even if the first fails. It uses generated audio on baseline NVENC and libx264 and direct NVENC. Direct 2× also tests a shorter hold without audio. It checks that the target stays minimized at the end, that the save is complete and that the decoded tracks end within 50 ms of Stop. For these short clips it checks that stop and publication together take less than two seconds. This does not measure capture release separately from publication on long recordings.

To compare a candidate without changing the app, extract `ffmpeg.exe` outside the repository. Pass its path and expected **binary** SHA-256 to the script. Only the synthetic Windows tests use that executable. For example, for the [Gyan snapshot](https://github.com/GyanD/codexffmpeg/releases/tag/2026-12-28-git-d65878e7c9) above:

```powershell
.\scripts\qualify-recording.ps1 -Scenario last-black `
  -CandidatePath 'C:\path\to\candidate\ffmpeg.exe' `
  -CandidateSha256 '158efdaaee921099b369728b5e9c403f3cf491ed191c463c5f12ffbff9a303c7'
```

For the integrated recorder, install the separate pin as shown above. Run these checks one at a time without other recordings or builds:

```powershell
.\scripts\qualify-recording.ps1 -Scenario clocked-app
.\scripts\qualify-recording.ps1 -Clocked -Scenario last-black
.\scripts\qualify-recording.ps1 -Clocked -Scenario quick
.\scripts\qualify-recording.ps1 -Clocked -Scenario transitions
```

`clocked-app` calls the Tauri recording commands and the shutdown path against a synthetic window with audio disabled. It uses the installed trial executable. `-Clocked` selects the integrated writer for any regular scenario, including `all`. Without it those scenarios use the default recorder. The following scenarios keep their original names for scripted runs, always select the clocked writer and are excluded from `all`. They use the installed pin unless given a separate copy with the same SHA-256:

- `prototype`: delayed Stop while minimized, four configurations.
- `prototype-edges`: reordered H.264 and AAC fixture, then immediate Stop, Stop 175 ms after minimization and three minimizes with two restores in each configuration.
- `prototype-long`: 15-minute baseline NVENC recording with generated pulses, minimized until Stop.
- `prototype-load`: immediate and repeated cases with a competing pair of synthetic encodes. The script starts and stops the load itself.
- `prototype-faults`: missing or interrupted PCM, AAC or black writer termination and a separate test process crash. Expected failure cases log errors. Check the script exit status and test results.

The test video, generated audio and WebView profile are temporary. Keep the numeric console output for comparison. Check the effective transport in the log for every segment.
