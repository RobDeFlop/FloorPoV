//! One isolated process per synthetic clocked session, including native-cap controls.
use super::*;

const RESIZE_GENERATION: usize = 2;

#[test]
fn native_clicks_must_be_strictly_less_than_50_ms_from_the_flash() {
    let flash = 61.0 / 60.0;
    for (boundary, inside, marker) in [(46_400, 46_401, 0.970), (51_200, 51_199, 1.060)] {
        let verify = |sample| verify_cues(&[flash], &[f64::from(sample) / 48_000.0], &[marker]);
        assert!(std::panic::catch_unwind(|| verify(boundary)).is_err());
        verify(inside);
    }
}

#[test]
fn native_pcm_rejects_a_gap_or_overlap_even_inside_silence() {
    assert_eq!(pcm_samples("0 1/48000 0 2048\n1 1/48000 1024 512"), 1280);
    for pts in [1023, 1025] {
        let packets = format!("0 1/48000 0 2048\n1 1/48000 {pts} 512");
        assert!(std::panic::catch_unwind(|| pcm_samples(&packets)).is_err());
    }
}

#[test]
fn expected_pulses_include_black_and_exclude_aac_padding() {
    // Partial first pulse, a whole one on black, then Stop during the last one.
    let mut pcm = vec![0i16; 192_512];
    for range in [0..1840, 94_000..97_840, 190_000..192_000] {
        pcm[range].fill(6000);
    }
    assert_eq!(check_pulses(&pcm, 2000, 192_000).len(), 3);
    for damage in [
        94_000..97_840,
        94_000..94_048,
        97_792..97_840,
        95_000..95_048,
    ] {
        let mut clipped = pcm.clone();
        clipped[damage].fill(0);
        assert!(std::panic::catch_unwind(|| check_pulses(&clipped, 2000, 192_000)).is_err());
    }
}

#[test]
#[should_panic(expected = "clipped or late pulse")]
fn extra_samples_cannot_replace_an_interruption_inside_a_pulse() {
    let mut pcm = vec![0i16; 100_000];
    pcm[0..1840].fill(6000);
    pcm[94_000..97_888].fill(6000);
    pcm[95_000..95_048].fill(0);
    check_pulses(&pcm, 2000, pcm.len());
}

#[test]
fn first_white_frame_must_be_a_current_paint_not_a_stale_or_late_image() {
    check_paint(1 << 11 | 295, 1, 309.0, true);
    for stamp in [295, 1 << 11 | 120, 1 << 11 | 310] {
        assert!(std::panic::catch_unwind(|| check_paint(stamp, 1, 309.0, true)).is_err());
    }
}

fn pcm_samples(packets: &str) -> usize {
    let mut next = 0;
    for (index, line) in packets.lines().enumerate() {
        let (packet, bytes) = line.rsplit_once(' ').unwrap();
        let (pts, num, den) = packet_time(packet, index);
        assert_eq!((num, den), (1, 48_000));
        assert_eq!(pts, next, "PCM gap or overlap at packet {index}");
        let bytes = bytes.parse::<i64>().unwrap();
        assert!(bytes > 0 && bytes % 2 == 0);
        next += bytes / 2;
    }
    assert!(next > 0);
    next as usize
}

fn check_pulses(pcm: &[i16], phase: usize, stop: usize) -> Vec<f64> {
    const PERIOD: usize = 96_000;
    const WIDTH: usize = 3840;
    assert!(
        pcm.len() >= stop && pcm.len() - stop < 1024,
        "invalid AAC tail"
    );
    let mut clicks = Vec::new();
    // Only the source interval inside the recording is due. Never let a padded
    // final AAC block make up for a missing pulse before the first Stop.
    for cue in (0..stop + phase).step_by(PERIOD) {
        let start = cue.saturating_sub(phase);
        let end = (cue + WIDTH).saturating_sub(phase).min(stop);
        if start == end {
            continue;
        }
        let left = start.saturating_sub(2400);
        let right = (end + 2400).min(stop);
        let active = |&i: &usize| pcm[i].unsigned_abs() > 3000;
        let first = (left..right)
            .find(active)
            .unwrap_or_else(|| panic!("missing pulse at {start}"));
        let count = (first..right).take_while(active).count();
        println!(
            "pulse_sample={start} expected={} first={first} active={count}",
            end - start
        );
        assert!(
            first.abs_diff(start) < 2400 && count >= end - start,
            "clipped or late pulse at {start}"
        );
        clicks.push(first as f64 / 48_000.0);
    }
    clicks
}

fn native_clicks(binary: &Path, path: &Path, phase: usize, stop: usize) -> Vec<f64> {
    // Preserve decoder discontinuities: no async resampling, silence insertion or rebasing.
    let decoded = Command::new(binary)
        .args(["-nostdin", "-v", "error", "-xerror", "-copyts", "-i"])
        .arg(path)
        .args([
            "-vn",
            "-ac",
            "1",
            "-enc_time_base",
            "filter",
            "-stats_mux_pre",
            "pipe:2",
            "-stats_mux_pre_fmt",
            "{n} {tb} {pts} {size}",
            "-f",
            "s16le",
            "-",
        ])
        .output()
        .unwrap();
    let packets = std::str::from_utf8(&decoded.stderr).unwrap();
    assert!(decoded.status.success(), "{packets}");
    let samples = pcm_samples(packets);
    assert_eq!(decoded.stdout.len(), samples * 2);
    let pcm: Vec<_> = decoded
        .stdout
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&pair| i16::from_le_bytes(pair))
        .collect();
    println!("pcm_samples={samples} phase={phase} stop_sample={stop}");
    check_pulses(&pcm, phase, stop)
}

// WGC can draw the pointer over an individual pixel. Require a two-thirds
// consensus across spatially separated samples in this frame, never adjacent frames.
fn cell(frame: &[u8; 1600], rows: [usize; 3], x: usize, width: usize) -> u8 {
    let mut votes = [0; 3];
    for row in rows {
        let start = 80 * row + x;
        for &pixel in &frame[start..start + width] {
            match pixel {
                0..=30 => votes[0] += 1,
                60..=130 => votes[1] += 1,
                225.. => votes[2] += 1,
                _ => {}
            }
        }
    }
    votes
        .iter()
        .position(|&n| n >= width * 2)
        .expect("ambiguous cell") as u8
}

fn read_paint(frame: &[u8; 1600]) -> (usize, usize, bool) {
    // During resize WGC can show the old 640-wide paint inside the new 800-wide
    // window. Its cells are then 32 rather than 40 output pixels wide. At x=460
    // and 500 the small grid is forest green; the full grid still carries ID bits.
    let upper = [1, 4, 7];
    let pitch = match (cell(frame, upper, 56, 4), cell(frame, upper, 60, 4)) {
        (1, 1) => 4,
        (0 | 2, 0 | 2) => 5,
        colors => panic!("ambiguous fixture grid: {colors:?}"),
    };
    let bits = |rows, first: usize, count: usize| {
        (0..count).fold(0, |value, bit| {
            let color = cell(frame, rows, (first + bit) * pitch, pitch);
            assert_ne!(color, 1, "unreadable bit {bit}");
            value | (usize::from(color == 2) << bit)
        })
    };
    let flash = cell(frame, upper, 0, pitch);
    assert_ne!(flash, 0, "unreadable flash");
    (bits(upper, 2, 12), bits([11, 12, 13], 0, 16), flash == 2)
}

#[test]
fn resize_grid_uses_the_green_margin_not_the_expected_generation() {
    for pitch in [4, 5] {
        let mut frame = [0; 1600];
        for row in frame.as_chunks_mut::<80>().0.iter_mut().take(8) {
            row[14 * pitch..16 * pitch].fill(95);
            row[0..2 * pitch].fill(255);
            row[3 * pitch..4 * pitch].fill(255);
        }
        for row in frame.as_chunks_mut::<80>().0.iter_mut().skip(11) {
            row[12 * pitch..13 * pitch].fill(255);
        }
        frame[12 * 80 + 2] = 193;
        assert_eq!(read_paint(&frame), (2, 2 << 11, true));
        for row in frame.as_chunks_mut::<80>().0.iter_mut().take(8) {
            row[56..60].fill(if pitch == 4 { 255 } else { 95 });
        }
        assert!(std::panic::catch_unwind(|| read_paint(&frame)).is_err());
    }
}

#[test]
#[should_panic(expected = "paint not current at presentation")]
fn resize_rejects_a_frozen_paint_even_in_the_current_generation() {
    let mut frames = Vec::new();
    let mut packets = String::new();
    // Two restores at 30 fps. Freeze the second restore's white paint at 133 ms.
    let frozen = Some(2 << 11 | 133);
    for (index, stamp) in [
        Some(0),
        None,
        Some(1 << 11 | 67),
        None,
        frozen,
        frozen,
        frozen,
    ]
    .into_iter()
    .enumerate()
    {
        let mut frame = [0; 1600];
        if let Some(stamp) = stamp {
            for row in frame.as_chunks_mut::<80>().0.iter_mut().take(8) {
                row[..10].fill(255);
            }
            for row in frame.as_chunks_mut::<80>().0.iter_mut().skip(11) {
                for bit in 0..16 {
                    if stamp & (1 << bit) != 0 {
                        row[bit * 5..bit * 5 + 5].fill(255);
                    }
                }
            }
        }
        frames.extend(frame);
        packets.push_str(&format!("{index} 1/30 {index}\n"));
    }
    let cuts = [1, 3, 30].map(|index| Cut {
        minimize: f64::from(index) / 30.0,
        black: f64::from(index) / 30.0,
        restore: f64::from(index) / 30.0,
        origin: f64::from(index + 1) / 30.0,
    });
    inspect_frames(&frames, &packets, 0, &cuts, 30);
}

fn check_paint(stamp: usize, generation: usize, phase_ms: f64, flash: bool) -> f64 {
    assert_eq!(stamp >> 11, generation, "stale window generation");
    let paint_ms = stamp & 2047;
    assert!(paint_ms < 2000);
    assert_eq!(paint_ms < 300, flash, "flash does not match paint");
    let age = (phase_ms - paint_ms as f64 + 1000.0).rem_euclid(2000.0) - 1000.0;
    assert!(
        age.abs() < 50.0,
        "paint not current at presentation: {age} ms"
    );
    age
}

struct Cut {
    minimize: f64,
    black: f64,
    restore: f64,
    origin: f64,
}

fn inspect_frames(pixels: &[u8], packets: &str, phase: usize, cuts: &[Cut], rate: u32) -> Vec<f64> {
    let (frames, remainder) = pixels.as_chunks::<1600>();
    assert!(remainder.is_empty());
    assert_eq!(frames.len(), packets.lines().count());
    verify_saved_cadence(packets, rate);
    let mut generation = 0;
    let mut resize_frames = 0;
    let mut black = false;
    let mut previous = 0;
    let mut moving = 0;
    let mut repeats = 0;
    let mut signal = Vec::new();
    for (index, (frame, packet)) in frames.iter().zip(packets.lines()).enumerate() {
        let (pts, num, den) = packet_time(packet, index);
        let time = pts as f64 * f64::from(num) / f64::from(den);
        let blank = frame.iter().all(|&pixel| pixel < 5);
        let (id, stamp, flash) = if blank {
            (0, 0, false)
        } else {
            read_paint(frame)
        };
        if blank && !black {
            let cut = &cuts[generation];
            println!(
                "black_frame={index} time={time:.6} minimize={:.6} marker={:.6}",
                cut.minimize, cut.black
            );
            assert!(time >= cut.minimize && time <= cut.black);
        }
        if black && !blank {
            let cut = &cuts[generation];
            println!(
                "restore_frame={index} time={time:.6} request={:.6} origin={:.6}",
                cut.restore, cut.origin
            );
            assert!(time > cut.restore && time > cut.black);
            assert_eq!(index, (cut.origin * f64::from(rate)).round() as usize);
            generation += 1;
        }
        if !blank {
            assert!((stamp & 2047) < 2000, "invalid phase at frame {index}");
            assert_eq!(stamp >> 11, generation, "stale window at frame {index}");
            assert_eq!(flash, (stamp & 2047) < 300, "wrong flash at frame {index}");
            // Check every paint after the second restore, with or without resize.
            // After the next minimize request WGC may hold the last paint until black.
            let resizing = generation == RESIZE_GENERATION && time < cuts[generation].minimize;
            resize_frames += usize::from(resizing);
            let first = index == 0 || black;
            if first || resizing {
                let age = check_paint(
                    stamp,
                    generation,
                    time * 1000.0 + phase as f64 / 48.0,
                    flash,
                );
                if first {
                    let paint_ms = stamp & 2047;
                    println!("first_generation={generation} paint_ms={paint_ms} age_ms={age:.3} white={flash}");
                }
            }
        }
        if id != 0 && previous != 0 {
            moving += 1;
            repeats += usize::from(previous == id);
        }
        previous = id;
        black = blank;
        signal.push((time, flash));
    }
    assert_eq!(generation, cuts.len());
    if !cuts.is_empty() {
        // The fixture holds the window visible for at least 500 ms after resize.
        assert!(
            resize_frames >= rate as usize / 2,
            "missing resize interval"
        );
    }
    assert!(!black && moving > rate as usize);
    println!(
        "frames={} moving_pairs={moving} repeats={repeats}",
        frames.len()
    );
    rising_edges(signal.into_iter())
}

#[derive(Clone, Copy)]
enum Scenario {
    Run(u32),
    Cuts { resize: bool },
}

fn init_tracing() {
    if let Err(error) = tracing_subscriber::fmt().with_ansi(false).try_init() {
        tracing::debug!(%error, "Using the existing test subscriber");
    }
}

fn capture(transport: Transport, rate: u32, scenario: Scenario) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SetWindowPos, ShowWindowAsync, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOZORDER, SW_MINIMIZE,
        SW_RESTORE,
    };
    init_tracing();
    let seconds = match scenario {
        Scenario::Run(seconds) => seconds,
        Scenario::Cuts { .. } => 90,
    };
    let folder = RecordingTestFolder::new();
    let target = fixture_target(folder.path(), true, seconds + 60, true);
    let hwnd = target.1.hwnd.parse::<usize>().unwrap();
    let input = window_capture::selected_window(
        &target.1.hwnd,
        &target.1.title,
        target.1.identity.as_deref(),
    )
    .unwrap();
    assert!(single_adapter()
        .is_some_and(|adapter| adapter.vendor == 0x10de && adapter.direct_eligible(&input)));
    let binary = qualification_binary();
    let (mut request, recorder) = setup(
        folder.path(),
        &target.1,
        &binary,
        "h264_nvenc",
        transport,
        rate,
    );
    assert!(recorder.options.clocked);
    request.audio = Audio::Pulses;
    let state = SharedRecordingState::default();
    let (tx, rx) = std::sync::mpsc::channel();
    let job = RecorderJob::new();
    let cpu = job.cpu_seconds();
    let output = tauri::async_runtime::block_on(start(
        state.clone(),
        request,
        recorder,
        binary.clone(),
        move |event| match event {
            Event::Warning(CLOCKED_MINIMIZED_WARNING) => tx.send(true).unwrap(),
            Event::ClearWarning => tx.send(false).unwrap(),
            _ => {}
        },
    ))
    .unwrap();
    println!("synthetic_start elapsed_ms={}", output.elapsed_ms);
    let confirmed = Instant::now();
    assert!(!rx.recv_timeout(Duration::from_secs(2)).unwrap());
    let (origin, cutoff) = {
        let gate = state.blocking_read();
        (gate.started_at.unwrap(), gate.cutoff.clone())
    };
    let mut markers = Vec::new();
    let mut visible = Vec::new();
    let mut cuts = Vec::new();
    match scenario {
        Scenario::Run(seconds) => {
            let offsets = (1..seconds - 3)
                .step_by(60)
                .chain([seconds / 2, seconds - 3, seconds]);
            let mut offsets: Vec<_> = offsets.collect();
            offsets.sort_unstable();
            offsets.dedup();
            for offset in offsets {
                sleep(Duration::from_secs(offset.into()).saturating_sub(confirmed.elapsed()));
                markers.push(synchronized_marker(&state));
            }
            visible.clone_from(&markers);
        }
        Scenario::Cuts { resize } => {
            for (cycle, hold) in [800, 1860, 1950, 1200, 2050, 6500].into_iter().enumerate() {
                let before = synchronized_marker(&state);
                visible.push(before);
                markers.push(before);
                sleep(Duration::from_millis(400));
                let minimize = origin.elapsed().as_secs_f64();
                // The test owns this window and keeps the process alive through Stop.
                unsafe {
                    assert_ne!(ShowWindowAsync(hwnd as _, SW_MINIMIZE), 0);
                }
                assert!(rx.recv_timeout(Duration::from_secs(4)).unwrap());
                let black = synchronized_marker(&state);
                markers.push(black);
                sleep(Duration::from_millis(hold));
                let restore = origin.elapsed().as_secs_f64();
                unsafe {
                    assert_ne!(ShowWindowAsync(hwnd as _, SW_RESTORE), 0);
                }
                assert!(!rx.recv_timeout(Duration::from_secs(5)).unwrap());
                let segment = state.blocking_read().segment_started_at.unwrap();
                cuts.push(Cut {
                    minimize,
                    black,
                    restore,
                    origin: segment.duration_since(origin).as_secs_f64(),
                });
                if resize && cycle + 1 == RESIZE_GENERATION {
                    unsafe {
                        assert_ne!(
                            SetWindowPos(
                                hwnd as _,
                                std::ptr::null_mut(),
                                0,
                                0,
                                800,
                                360,
                                SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOZORDER
                            ),
                            0
                        );
                    }
                }
                sleep(Duration::from_millis(500));
                let after = synchronized_marker(&state);
                visible.push(after);
                markers.push(after);
            }
        }
    }
    sleep(Duration::from_millis(500));
    finish_pull(&state);
    let stop = *cutoff.get().unwrap();
    let duration = stop.duration_since(origin).as_secs_f64();
    println!(
        "duration_s={duration:.9} stop_to_save_ms={} cpu_seconds_per_minute={:.3}",
        stop.elapsed().as_millis(),
        (job.cpu_seconds() - cpu) * 60.0 / duration
    );
    drop(target);
    let path = Path::new(&output.output_path);
    if transport == Transport::Baseline {
        assert_eq!(recording::mp4::color_tag(path).unwrap(), None);
        verify_saved_media(&binary, path, &markers);
    } else {
        verify_video(&binary, path, &markers);
    }
    verify_webview(path, &markers);
    let &(generator, initial) = audio_pipeline::PULSE_CLOCK.get().unwrap();
    let sample =
        |at: Instant| (at.duration_since(generator).as_secs_f64() * 48_000.0).round() as usize;
    let phase = (initial + sample(origin)) % 96_000;
    let clicks = native_clicks(&binary, path, phase, sample(stop) - sample(origin));
    let decoded = Command::new(&binary)
        .args(["-nostdin", "-v", "error", "-xerror", "-copyts", "-i"])
        .arg(path)
        .args([
            "-an",
            "-vf",
            // The resized 800x360 input occupies the top 80% of the canvas.
            // The chosen rows lie inside both bands at both sizes.
            "scale=80:20:flags=neighbor",
            "-pix_fmt",
            "gray",
            "-fps_mode",
            "passthrough",
            "-enc_time_base",
            "filter",
            "-stats_mux_pre",
            "pipe:2",
            "-stats_mux_pre_fmt",
            "{n} {tb} {pts}",
            "-f",
            "rawvideo",
            "-",
        ])
        .output()
        .unwrap();
    let packets = std::str::from_utf8(&decoded.stderr).unwrap();
    assert!(decoded.status.success(), "{packets}");
    assert_eq!(
        packets.lines().count(),
        (duration * f64::from(rate)).round() as usize
    );
    let flashes = inspect_frames(&decoded.stdout, packets, phase, &cuts, rate);
    verify_cues(&flashes, &audio_timeline(&binary, path).1, &visible);
    verify_cues(&flashes, &clicks, &visible);
}

macro_rules! cases {
    ($($name:ident: $transport:ident, $rate:literal, $scenario:expr;)+) => {$(
        #[test]
        #[ignore = "one process per run; clocked pin, synthetic PCM and interactive NVIDIA SDR"]
        fn $name() {
            capture(Transport::$transport, $rate, $scenario);
        }
    )+};
}

cases! {
    direct_30: Direct, 30, Scenario::Run(12);
    standard_30: Baseline, 30, Scenario::Run(12);
    direct_60: Direct, 60, Scenario::Run(12);
    standard_60: Baseline, 60, Scenario::Run(12);
    cuts_direct_30: Direct, 30, Scenario::Cuts { resize: false };
    cuts_standard_30: Baseline, 30, Scenario::Cuts { resize: false };
    cuts_direct_60: Direct, 60, Scenario::Cuts { resize: false };
    cuts_standard_60: Baseline, 60, Scenario::Cuts { resize: false };
    resize_direct_30: Direct, 30, Scenario::Cuts { resize: true };
    resize_standard_30: Baseline, 30, Scenario::Cuts { resize: true };
    resize_direct_60: Direct, 60, Scenario::Cuts { resize: true };
    resize_standard_60: Baseline, 60, Scenario::Cuts { resize: true };
    long_direct_30: Direct, 30, Scenario::Run(600);
    long_standard_30: Baseline, 30, Scenario::Run(600);
    long_direct_60: Direct, 60, Scenario::Run(900);
    long_standard_60: Baseline, 60, Scenario::Run(900);
    endurance_direct_60: Direct, 60, Scenario::Run(1800);
}

#[test]
#[ignore = "clocked pin, synthetic PCM and interactive NVIDIA SDR"]
fn immediate_visible_stop() {
    init_tracing();
    let folder = RecordingTestFolder::new();
    let target = fixture_target(folder.path(), true, 60, true);
    let binary = qualification_binary();
    let (mut request, recorder) = setup(
        folder.path(),
        &target.1,
        &binary,
        "h264_nvenc",
        Transport::Direct,
        60,
    );
    assert!(recorder.options.clocked);
    request.audio = Audio::Pulses;
    let state = SharedRecordingState::default();
    let job = RecorderJob::new();
    let output = tauri::async_runtime::block_on(start(
        state.clone(),
        request,
        recorder,
        binary.clone(),
        |_| {},
    ))
    .unwrap();
    let (origin, cutoff, completion) = {
        let gate = state.blocking_read();
        (
            gate.started_at.unwrap(),
            gate.cutoff.clone(),
            gate.completion.clone().unwrap(),
        )
    };
    tauri::async_runtime::block_on(async {
        assert_eq!(
            recording::request_stop(&state, None).await,
            output.output_path
        );
        let first = *cutoff.get().unwrap();
        recording::request_stop(&state, None).await;
        recording::save_before_window_quit(&state, completion)
            .await
            .unwrap();
        assert_eq!(cutoff.get(), Some(&first));
    });
    job.cpu_seconds();
    let duration = cutoff.get().unwrap().duration_since(origin);
    let frames = (duration.as_secs_f64() * 60.0).round() as u64;
    let path = Path::new(&output.output_path);
    recording::packets::verify_clocked(&binary, path, frames, 60, Some(duration)).unwrap();
    let decoded = samples(
        &binary,
        path,
        &[
            "-fps_mode",
            "passthrough",
            "-vf",
            "scale=16:1:flags=neighbor",
            "-pix_fmt",
            "gray",
            "-f",
            "rawvideo",
        ],
    );
    assert_eq!(decoded.len() as u64, frames * 16);
    assert!(!black_sections(&decoded).contains(&true));
    let (end, _) = audio_timeline(&binary, path);
    assert!((end - duration.as_secs_f64()).abs() < 0.05);
    verify_webview(path, &[duration.as_secs_f64() / 2.0]);
    println!(
        "early_stop_s={:.6} frames={frames} audio_end={end}",
        duration.as_secs_f64()
    );
}

fn isolated_stop_job() -> &'static RecorderJob {
    use windows_sys::Win32::System::JobObjects::{
        JobObjectExtendedLimitInformation, SetInformationJobObject,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };

    // The test host is a member too. Keep the non-inheritable handle open through
    // unwinding so only OS process teardown can close it and reap any stragglers.
    static JOB: std::sync::OnceLock<RecorderJob> = std::sync::OnceLock::new();
    let job = JOB.get_or_init(RecorderJob::new);
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    assert_ne!(
        unsafe {
            SetInformationJobObject(
                job.0.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                std::ptr::from_ref(&limits).cast(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        },
        0,
        "could not enable recorder child cleanup: {}",
        std::io::Error::last_os_error()
    );
    job
}

fn visible_stop_log_target(target: &str) -> bool {
    target.contains("recording::session")
        || matches!(
            target,
            "floorpov_capture::segment_runner"
                | "floorpov_capture::recorder"
                | "floorpov_capture::recorder::clocked"
        )
}

#[test]
fn visible_stop_log_includes_session_and_segment_runner_events_only() {
    assert!(visible_stop_log_target(
        "floorpov_lib::recording::session::windows"
    ));
    assert!(visible_stop_log_target("floorpov_capture::segment_runner"));
    assert!(visible_stop_log_target("floorpov_capture::recorder"));
    assert!(visible_stop_log_target(
        "floorpov_capture::recorder::clocked"
    ));
    assert!(!visible_stop_log_target("floorpov_capture::probe"));
    assert!(!visible_stop_log_target(
        "floorpov_lib::recording::segments"
    ));
}

#[test]
#[ignore = "one process, no trial overrides, installed clocked pin and interactive NVIDIA SDR"]
fn saved_enhanced_visible_stop_60() {
    use serde_json::json;
    use tauri::{Listener, Manager};
    use tracing_subscriber::fmt::writer::{MakeWriter, MakeWriterExt};

    let mut filters = std::env::args().skip(1).filter(|arg| !arg.starts_with('-'));
    assert!(
        std::env::args().any(|arg| arg == "--exact")
            && filters
                .next()
                .is_some_and(|name| name.ends_with("::saved_enhanced_visible_stop_60"))
            && filters.next().is_none(),
        "run only saved_enhanced_visible_stop_60 with --exact"
    );
    for name in ["FLOORPOV_RECORDER", "FLOORPOV_WGC", "FLOORPOV_WGC_4X"] {
        assert!(std::env::var_os(name).is_none(), "unset {name}");
    }
    // Observe the actual live segment, not the initial plan or a successful probe.
    static LOG: std::sync::Mutex<Vec<u8>> = std::sync::Mutex::new(Vec::new());
    tracing_subscriber::fmt()
        .with_ansi(false)
        .with_writer(
            std::io::stdout
                .and(|| LOG.make_writer())
                .with_filter(|meta| visible_stop_log_target(meta.target())),
        )
        .init();
    let folder = RecordingTestFolder::new();
    let target = fixture_target(folder.path(), true, 30, true);
    let state = SharedRecordingState::default();
    let app = recording_app(&state);
    recording::controller::run(
        app.handle(),
        recording::warnings::Warnings::new(folder.path(), |_| {}),
        recording::applied::Applied::parse(serde_json::json!({"outputFolder": folder.path()})),
    );
    let binary = ffmpeg::resolve_ffmpeg_binary_path(app.handle()).unwrap();
    let (request, recorder) = setup(
        folder.path(),
        &target.1,
        &binary,
        "auto",
        Transport::Direct,
        60,
    );
    let mut settings = recorder.settings;
    settings.unattended = false;
    settings.enable_direct_gpu_capture = true;
    assert!(!settings.enable_system_audio);
    let (events, received) = std::sync::mpsc::channel();
    for name in [
        "recording-session",
        "recording-warning",
        "recording-warning-cleared",
        "recording-finalized",
        "recording-stopped",
    ] {
        let events = events.clone();
        app.listen(name, move |event| {
            events
                .send((
                    name,
                    serde_json::from_str::<serde_json::Value>(event.payload()).unwrap(),
                ))
                .unwrap();
        });
    }
    let job = isolated_stop_job();
    let id = "visible-60";
    let output = tauri::async_runtime::block_on(recording::start_recording(
        app.state(),
        Some(settings),
        Some(request.folder.to_string_lossy().into_owned()),
        Some(u64::MAX),
        Some(id.into()),
        None,
    ))
    .unwrap();
    let accepted = Instant::now();
    let (origin, cutoff, mut completion) = {
        let gate = state.blocking_read();
        (
            gate.started_at.unwrap(),
            gate.cutoff.clone(),
            gate.completion.clone().unwrap(),
        )
    };
    sleep(Duration::from_millis(1150).saturating_sub(accepted.elapsed()));
    let (reply, saved) = tauri::async_runtime::block_on(async {
        let reply = recording::stop_recording(app.state(), Some(id.into()))
            .await
            .unwrap();
        let saved =
            tokio::time::timeout(Duration::from_secs(8), completion.wait_for(Option::is_some))
                .await
                .unwrap_or_else(|_| {
                    panic!(
                        "recording did not finish in 8s; active recorder children: {}",
                        job.accounting().ActiveProcesses - 1
                    )
                })
                .unwrap()
                .clone()
                .unwrap();
        (reply, saved)
    });
    let stop = *cutoff.get().unwrap();
    let elapsed = stop.elapsed();
    let duration = stop.duration_since(origin).as_secs_f64();
    let frames = (duration * 60.0).round() as u64;
    println!(
        "accepted_to_stop_ms={} stop_to_save_ms={} cutoff_s={duration:.6} frames={frames} saved={saved:?}",
        stop.duration_since(accepted).as_millis(),
        elapsed.as_millis()
    );
    job.cpu_seconds();
    drop(target);
    app.cleanup_before_exit();
    assert_eq!(reply, output.output_path);
    saved.unwrap();
    assert!(elapsed < Duration::from_secs(2));
    assert_eq!((output.width, output.height), (640, 360));
    let log = String::from_utf8(LOG.lock().unwrap().clone()).unwrap();
    let mut segments = log
        .lines()
        .filter(|line| line.contains("Starting recording segment"));
    let segment = segments.next().unwrap();
    assert!(segments.next().is_none());
    for field in [
        "mode=Window",
        "effective=Direct",
        "encoder=\"h264_nvenc\"",
        "input_rate=240",
        "output_rate=60",
    ] {
        assert!(
            segment.split_whitespace().any(|token| token == field),
            "missing {field}"
        );
    }
    assert!(log.contains("Clocked capture released"));
    assert!(!log.contains("Recorder missed its stop deadline"));
    let clear = json!({"sessionId": id, "kind": "clearWarning"});
    assert_eq!(
        received.try_iter().collect::<Vec<_>>(),
        [
            ("recording-session", clear.clone()),
            ("recording-warning-cleared", json!(null)),
            (
                "recording-session",
                json!({"sessionId": id, "kind": "finalized", "message": output.output_path})
            ),
            ("recording-finalized", json!(output.output_path)),
            ("recording-session", clear),
            ("recording-warning-cleared", json!(null)),
            (
                "recording-session",
                json!({"sessionId": id, "kind": "stopped"})
            ),
            ("recording-stopped", json!(null)),
        ]
    );
    let path = Path::new(&output.output_path);
    for entry in fs::read_dir(request.folder).unwrap() {
        let file = entry.unwrap().path();
        assert!(
            file == path || file == path.with_extension("meta.json"),
            "unexpected recording artifact"
        );
    }
    verify_direct_color(path);
    recording::packets::verify_clocked(&binary, path, frames, 60, None).unwrap();
    let decoded = samples(
        &binary,
        path,
        &[
            "-fps_mode",
            "passthrough",
            "-vf",
            "scale=80:20:flags=neighbor",
            "-pix_fmt",
            "gray",
            "-f",
            "rawvideo",
        ],
    );
    assert_eq!(decoded.len() as u64, frames * 1600);
    let mut paints = decoded.as_chunks::<1600>().0.iter().map(read_paint);
    let first = paints.next().unwrap();
    let mut moving = false;
    for (id, stamp, flash) in paints {
        assert!(stamp < 2000 && flash == (stamp < 300));
        moving |= id != first.0 && stamp != first.1;
    }
    assert!(moving);
}

#[test]
#[ignore = "one process, clocked pin and interactive NVIDIA SDR"]
fn reminimize_during_direct_restart_60() {
    use tracing_subscriber::fmt::writer::{MakeWriter, MakeWriterExt};
    use windows_sys::Win32::UI::WindowsAndMessaging::{ShowWindowAsync, SW_MINIMIZE, SW_RESTORE};

    assert!(std::env::args().any(|arg| arg == "--exact"));
    static LOG: std::sync::Mutex<Vec<u8>> = std::sync::Mutex::new(Vec::new());
    tracing_subscriber::fmt()
        .with_ansi(false)
        .with_writer(std::io::stdout.and(|| LOG.make_writer()))
        .init();
    let folder = RecordingTestFolder::new();
    let target = fixture_target(folder.path(), true, 30, true);
    let hwnd = target.1.hwnd.parse::<usize>().unwrap();
    let show = |mode| {
        // Only the synthetic process's verified HWND is ever controlled.
        unsafe { assert_ne!(ShowWindowAsync(hwnd as _, mode), 0) };
    };
    let binary = qualification_binary();
    let (request, mut recorder) = setup(
        folder.path(),
        &target.1,
        &binary,
        "h264_nvenc",
        Transport::Direct,
        60,
    );
    recorder.options.clocked = true;
    recorder.options.sampling_override = Some("1".into());
    let job = isolated_stop_job();
    let state = SharedRecordingState::default();
    let (tx, rx) = std::sync::mpsc::channel();
    let output = tauri::async_runtime::block_on(start(
        state.clone(),
        request,
        recorder,
        binary.clone(),
        move |event| match event {
            Event::Warning(CLOCKED_MINIMIZED_WARNING) => tx.send(true).unwrap(),
            Event::ClearWarning => tx.send(false).unwrap(),
            _ => {}
        },
    ))
    .unwrap();
    let path = Path::new(&output.output_path);
    // WGC can itself deliver only black during a short restore. Compare encoded
    // slices instead of inferring that the segment survived from a color change.
    let slices = |video: &Path| {
        let hashes = samples(
            &binary,
            video,
            &[
                "-c:v",
                "copy",
                "-bsf:v",
                "h264_mp4toannexb,filter_units=pass_types=1-5",
                "-f",
                "framehash",
            ],
        );
        String::from_utf8(hashes)
            .unwrap()
            .lines()
            .filter(|line| !line.starts_with('#'))
            .map(|line| line.rsplit_once(',').unwrap().1.trim().to_owned())
            .collect::<Vec<_>>()
    };
    let (origin, cutoff) = {
        let gate = state.blocking_read();
        (gate.started_at.unwrap(), gate.cutoff.clone())
    };
    let timeout = Duration::from_secs(3);
    let log = || String::from_utf8(LOG.lock().unwrap().clone()).unwrap();
    let segment = "Starting recording segment mode=Window effective=Direct encoder=\"h264_nvenc\" input_rate=240 output_rate=60";
    assert_eq!((output.width, output.height), (640, 360));
    assert!(!rx.recv_timeout(timeout).unwrap());
    sleep(Duration::from_millis(750));
    show(SW_MINIMIZE);
    assert!(rx.recv_timeout(timeout).unwrap());
    sleep(Duration::from_millis(450));
    show(SW_RESTORE);
    let restored = Instant::now();
    while log().matches(segment).count() < 2 {
        assert!(restored.elapsed() < timeout);
        sleep(Duration::from_millis(2));
    }
    // Aim for the first status poll, before the first encoded progress report.
    sleep(Duration::from_millis(105));
    show(SW_MINIMIZE);
    sleep(Duration::from_millis(900));
    let unconfirmed = state.blocking_read().segment_started_at == Some(origin);
    show(SW_RESTORE);
    assert!(!rx.recv_timeout(timeout).unwrap());
    let workspace = fs::read_dir(path.parent().unwrap())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|entry| entry.is_dir())
        .unwrap();
    let [first, black, bounce] =
        [0, 1, 2].map(|index| slices(&segments::build_segment_output_path(&workspace, index)));
    sleep(Duration::from_millis(650));
    tauri::async_runtime::block_on(async {
        tokio::time::timeout(Duration::from_secs(8), stop(&state))
            .await
            .unwrap()
            .unwrap();
    });
    job.cpu_seconds();
    drop(target);
    assert!(!workspace.exists());
    let frames = (cutoff.get().unwrap().duration_since(origin).as_secs_f64() * 60.0).round() as u64;
    verify_direct_color(path);
    recording::packets::verify_clocked(&binary, path, frames, 60, None).unwrap();
    let decoded = samples(
        &binary,
        path,
        &[
            "-fps_mode",
            "passthrough",
            "-vf",
            "scale=16:1:flags=neighbor",
            "-pix_fmt",
            "gray",
            "-f",
            "rawvideo",
        ],
    );
    assert_eq!(decoded.len() as u64, frames * 16);
    let visible_end = first.len();
    let bounce_at = visible_end + black.len();
    let next_black = bounce_at + bounce.len();
    println!("frames={frames} first_black={visible_end} bounce={bounce_at}..{next_black} restart_unconfirmed={unconfirmed}");
    assert!(!bounce.is_empty());
    let published = slices(path);
    assert_eq!(published.len(), frames as usize);
    assert_eq!(&published[bounce_at..next_black], bounce);
    let sections = black_sections(&decoded);
    assert!(!sections[0] && !sections[sections.len() - 1]);
    assert!(sections[visible_end..bounce_at].iter().all(|blank| *blank));
    assert!(sections[next_black]);
    assert!(
        unconfirmed,
        "restore confirmed before the bounce; race not exercised"
    );
    assert_eq!(log().matches(segment).count(), 3);
    job.cpu_seconds();
}
