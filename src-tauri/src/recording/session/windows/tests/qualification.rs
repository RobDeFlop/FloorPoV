//! Opt-in Windows checks. Run each test in its own process for isolated job accounting.
mod clocked_window;
mod controlled_stop;

use super::*;
use std::mem::size_of;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectBasicAccountingInformation,
    QueryInformationJobObject, JOBOBJECT_BASIC_ACCOUNTING_INFORMATION,
};
use windows_sys::Win32::System::ProcessStatus::{
    K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX,
};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

// Assign after launching the stimulus. Include even short-lived FFmpeg children, not
// the PowerShell renderer. Take the second sample before decoding the result.
struct RecorderJob(OwnedHandle);

impl RecorderJob {
    fn new() -> Self {
        unsafe {
            let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            assert!(!job.is_null());
            let handle = OwnedHandle::from_raw_handle(job);
            assert_ne!(AssignProcessToJobObject(job, GetCurrentProcess()), 0);
            Self(handle)
        }
    }

    fn accounting(&self) -> JOBOBJECT_BASIC_ACCOUNTING_INFORMATION {
        let mut info = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
        unsafe {
            assert_ne!(
                QueryInformationJobObject(
                    self.0.as_raw_handle(),
                    JobObjectBasicAccountingInformation,
                    (&mut info as *mut JOBOBJECT_BASIC_ACCOUNTING_INFORMATION).cast(),
                    size_of::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>() as u32,
                    std::ptr::null_mut()
                ),
                0
            );
        }
        info
    }

    fn cpu_seconds(&self) -> f64 {
        let info = self.accounting();
        assert_eq!(info.ActiveProcesses, 1, "a recorder child was left running");
        (info.TotalKernelTime + info.TotalUserTime) as f64 / 10_000_000.0
    }
}

fn private_bytes() -> usize {
    let mut memory = PROCESS_MEMORY_COUNTERS_EX::default();
    unsafe {
        assert_ne!(
            K32GetProcessMemoryInfo(
                GetCurrentProcess(),
                (&mut memory as *mut PROCESS_MEMORY_COUNTERS_EX).cast(),
                size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32
            ),
            0
        );
    }
    memory.PrivateUsage
}

fn marker(state: &SharedRecordingState) -> f64 {
    recording::record_manual_marker(&state.blocking_read())
        .unwrap()
        .unwrap()
        .timestamp
}

fn finish_pull(state: &SharedRecordingState) {
    let completion = state.blocking_read().completion.clone().unwrap();
    tauri::async_runtime::block_on(recording::save_before_window_quit(state, completion)).unwrap();
    let idle = state.blocking_read();
    assert!(!idle.is_recording && idle.completion.is_none() && idle.started_at.is_none());
}

fn verify_direct_color(path: &Path) {
    assert_eq!(
        recording::mp4::color_tag(path).unwrap().as_deref(),
        Some(&b"nclx\x00\x01\x00\x0d\x00\x05\x00"[..]),
        "unexpected color or fallback"
    );
}

fn verify_video(binary: &Path, path: &Path, markers: &[f64]) {
    verify_direct_color(path);
    verify_saved_media(binary, path, markers);
}

fn verify_saved_media(binary: &Path, path: &Path, markers: &[f64]) {
    verify_saved_media_at_size(binary, path, markers, 640, 360);
}

fn verify_saved_media_at_size(
    binary: &Path,
    path: &Path,
    markers: &[f64],
    width: u32,
    height: u32,
) {
    let metadata = recording::metadata::read_recording_metadata(path)
        .unwrap()
        .unwrap();
    let saved: Vec<_> = metadata
        .important_events
        .iter()
        .map(|event| event.timestamp_seconds)
        .collect();
    assert_eq!(saved.len(), markers.len());
    for (saved, expected) in saved.iter().zip(markers) {
        assert!((saved - expected).abs() < 0.001);
    }
    let decode = Command::new(binary)
        .args(["-nostdin", "-v", "error", "-xerror", "-i"])
        .arg(path)
        .args([
            "-abort_on",
            "empty_output+empty_output_stream",
            "-f",
            "null",
            "-",
        ])
        .status()
        .unwrap();
    assert!(decode.success());
    let png = path.with_extension("png");
    for timestamp in markers.iter().rev() {
        crate::screenshot::extract_frame_with_ffmpeg(binary, path, *timestamp, &png).unwrap();
        let image = fs::read(&png).unwrap();
        assert_eq!(&image[..8], b"\x89PNG\r\n\x1a\n");
        assert_eq!(image[16..20], width.to_be_bytes());
        assert_eq!(image[20..24], height.to_be_bytes());
        fs::remove_file(&png).unwrap();
    }
}

// tauri-build links the Common Controls v6 manifest to binaries, not lib tests.
// The WebView2 host imports TaskDialogIndirect and cannot start without it.
#[cfg(target_env = "msvc")]
#[link(name = "resource.lib", modifiers = "+verbatim")]
extern "C" {}

fn verify_webview(path: &Path, markers: &[f64]) {
    use tauri::Manager;
    let mut context = tauri::generate_context!();
    context.config_mut().app.windows.clear();
    let mut app = tauri::Builder::default()
        .any_thread()
        .register_uri_scheme_protocol("fixture", |_, _| {
            tauri::http::Response::builder()
                .header("Content-Type", "text/html")
                .body(b"<!doctype html><body>".to_vec())
                .unwrap()
        })
        .build(context)
        .unwrap();
    app.asset_protocol_scope().allow_file(path).unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let fixture = serde_json::json!({"path": path, "markers": markers});
    // A recovery workspace can already be deeply nested. Keep Chromium's cache separate.
    let profile_root = RecordingTestFolder::new();
    let profile = profile_root.path().join("webview");
    let window = tauri::WebviewWindowBuilder::new(
        &app,
        "playback-test",
        tauri::WebviewUrl::CustomProtocol("fixture://localhost/".parse().unwrap()),
    )
    .visible(false)
    .data_directory(profile.clone())
    .initialization_script(format!(
        "const fixture = {fixture};\n{}",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/playback.js"
        ))
    ))
    .on_document_title_changed(move |_, title| {
        if title.starts_with("qa:") || title.starts_with("qa-step:") {
            tx.send(title).unwrap();
        }
    })
    .build()
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut stage = String::from("page load");
    let result = loop {
        // Bound the Windows message pump even when the media element never fires an event.
        #[allow(deprecated)]
        app.run_iteration(|_, _| {});
        if let Ok(result) = rx.try_recv() {
            if result.starts_with("qa:") {
                break result;
            }
            stage = result;
        }
        if Instant::now() >= deadline {
            break format!("WebView playback timed out during {stage}");
        }
        sleep(Duration::from_millis(10));
    };
    window.destroy().unwrap();
    drop(window);
    #[allow(deprecated)]
    app.run_iteration(|_, _| {});
    app.cleanup_before_exit();
    drop(app);
    // WebView2 can keep the shader cache open after playback and the window have ended.
    let until = Instant::now() + Duration::from_secs(10);
    while let Err(error) = fs::remove_dir_all(&profile) {
        if error.kind() == std::io::ErrorKind::NotFound {
            break;
        }
        assert!(
            Instant::now() < until,
            "WebView profile still in use: {error}"
        );
        sleep(Duration::from_millis(50));
    }
    assert_eq!(result, "qa:passed");
    println!(
        "WebView2: played and sought to {} markers in both directions",
        markers.len()
    );
}

fn samples(binary: &Path, path: &Path, options: &[&str]) -> Vec<u8> {
    let decoded = Command::new(binary)
        .args(["-nostdin", "-v", "error", "-xerror", "-i"])
        .arg(path)
        .args(options)
        .arg("-")
        .output()
        .unwrap();
    assert!(
        decoded.status.success() && !decoded.stdout.is_empty(),
        "{}",
        String::from_utf8_lossy(&decoded.stderr)
    );
    decoded.stdout
}

fn timeline(binary: &Path, path: &Path) -> Vec<u8> {
    samples(
        binary,
        path,
        &[
            "-an",
            "-vf",
            "fps=60:start_time=0,scale=16:1:flags=neighbor",
            "-pix_fmt",
            "gray",
            "-f",
            "rawvideo",
        ],
    )
}

fn black_sections(video: &[u8]) -> Vec<bool> {
    video
        .as_chunks::<16>()
        .0
        .iter()
        .map(|row| row.iter().all(|pixel| *pixel < 5))
        .collect()
}

fn audio_timeline(binary: &Path, path: &Path) -> (f64, Vec<f64>) {
    let audio = samples(
        binary,
        path,
        &[
            "-vn",
            "-af",
            "aresample=8000:async=1:first_pts=0",
            "-ac",
            "1",
            "-f",
            "s16le",
        ],
    );
    let clicks = audio
        .as_chunks::<2>()
        .0
        .iter()
        .map(|sample| i16::from_le_bytes(*sample).unsigned_abs() > 3000);
    let times = clicks.enumerate().map(|(i, on)| (i as f64 / 8000.0, on));
    (audio.len() as f64 / 16000.0, rising_edges(times))
}

fn verify_sync(binary: &Path, path: &Path, video: &[u8], markers: &[f64]) {
    let (audio_end, clicks) = audio_timeline(binary, path);
    let flashes = video.as_chunks::<16>().0.iter().map(|row| row[0] > 210);
    let flashes = rising_edges(flashes.enumerate().map(|(i, on)| (i as f64 / 60.0, on)));
    println!(
        "video_s={:.3} audio_s={:.3} flashes={} clicks={}",
        video.len() as f64 / 960.0,
        audio_end,
        flashes.len(),
        clicks.len()
    );
    verify_cues(&flashes, &clicks, markers);
}

fn verify_decoded_sync(
    binary: &Path,
    path: &Path,
    markers: &[f64],
    uninterrupted_rate: Option<u32>,
) {
    // One raw packet per decoded frame. Keep the filter time base and the same input
    // origin as audio: joins can shift the first frame and change later intervals.
    let decoded = Command::new(binary)
        .args(["-nostdin", "-v", "error", "-xerror", "-i"])
        .arg(path)
        .args([
            "-an",
            "-vf",
            "scale=16:1:flags=neighbor",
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
    let flashes = decoded_flashes(&decoded.stdout, packets);
    let (audio_end, clicks) = audio_timeline(binary, path);
    println!(
        "audio_s={audio_end:.6} flashes={} clicks={}",
        flashes.len(),
        clicks.len()
    );
    verify_cues(&flashes, &clicks, markers);
    if let Some(rate) = uninterrupted_rate {
        verify_saved_cadence(packets, rate);
    }
}

fn packet_time(packet: &str, index: usize) -> (i64, u32, u32) {
    let mut fields = packet.split_whitespace();
    assert_eq!(fields.next().unwrap().parse::<usize>().unwrap(), index);
    let (num, den) = fields.next().unwrap().split_once('/').unwrap();
    let pts = fields.next().unwrap().parse::<i64>().unwrap();
    assert!(fields.next().is_none());
    (pts, num.parse().unwrap(), den.parse().unwrap())
}

fn verify_saved_cadence(packets: &str, rate: u32) {
    assert!(packets.lines().count() > 1);
    for (index, packet) in packets.lines().enumerate() {
        let (pts, num, den) = packet_time(packet, index);
        // Compare exact track ticks to index / rate, including the origin.
        assert_eq!(
            i128::from(pts) * i128::from(num) * i128::from(rate),
            index as i128 * i128::from(den),
            "unexpected cadence at frame {index}: {packet}"
        );
    }
}

fn decoded_flashes(pixels: &[u8], packets: &str) -> Vec<f64> {
    let (frames, remainder) = pixels.as_chunks::<16>();
    assert!(remainder.is_empty() && !frames.is_empty());
    assert_eq!(frames.len(), packets.lines().count());
    let mut previous = f64::NEG_INFINITY;
    let signal = frames
        .iter()
        .zip(packets.lines())
        .enumerate()
        .map(|(index, (frame, packet))| {
            let (pts, num, den) = packet_time(packet, index);
            let time = pts as f64 * f64::from(num) / f64::from(den);
            assert!(
                time.is_finite() && time > previous,
                "invalid packet: {packet}"
            );
            previous = time;
            let on = frame[0] > 210;
            if index == 0 || index + 1 == frames.len() || (on && frames[index - 1][0] <= 210) {
                println!(
                    "frame={index} time_base={num}/{den} pts={pts} time_s={time:.6} flash={on}"
                );
            }
            (time, on)
        });
    rising_edges(signal)
}

#[test]
#[should_panic(expected = "unexpected cadence at frame 2")]
fn uninterrupted_60_fps_rejects_one_tick_of_drift() {
    verify_saved_cadence("0 1/15360 0\n1 1/15360 256\n2 1/15360 513\n", 60);
}

#[test]
#[should_panic(expected = "flash, click or marker outside 50 ms tolerance")]
fn joined_flash_outside_tolerance_is_not_rounded_onto_a_60_hz_tick() {
    // 323 + 198 × 512 ticks gives 6.621029 s, not 6.616667 s. Include an
    // irregular interval so the flash cannot be inferred from the first PTS.
    let mut pixels = [0; 48];
    pixels[32] = 255;
    let flashes = decoded_flashes(
        &pixels,
        "0 1/15360 323\n1 1/15360 101187\n2 1/15360 101699\n",
    );
    assert_eq!(flashes, [101699.0 / 15360.0]);
    verify_cues(&flashes, &[6.590], &[6.570]);
}

#[test]
#[should_panic(expected = "flash, click or marker outside 50 ms tolerance")]
fn cue_boundary_rejects_flash_exactly_50_ms_after_click() {
    let flashes = decoded_flashes(&[255; 16], "0 1/15360 107520\n");
    verify_cues(&flashes, &[55600.0 / 8000.0], &[6.960]);
}

#[test]
#[should_panic(expected = "flash, click or marker outside 50 ms tolerance")]
fn cue_boundary_rejects_flash_exactly_50_ms_after_marker() {
    verify_cues(&[7.0], &[6.975], &[6.950]);
}

#[test]
#[should_panic(expected = "flash, click or marker outside 50 ms tolerance")]
fn cue_boundary_rejects_click_exactly_50_ms_before_marker() {
    verify_cues(&[6.975], &[6.950], &[7.0]);
}

#[test]
#[should_panic(expected = "flash, click or marker outside 50 ms tolerance")]
fn cue_boundary_rejects_flash_just_over_50_ms_after_marker() {
    // One video tick is 65,104 + 1/6 ns, so this exceeds the limit by 1/6 ns.
    verify_cues(&[107521.0 / 15360.0], &[6.975], &[6.950_065_104]);
}

#[test]
fn cue_boundary_accepts_each_pair_just_below_50_ms_in_both_directions() {
    for sign in [-1.0, 1.0] {
        let middle = 7.0 + sign * 0.025;
        let marker = 7.0 + sign * 0.049_999_999;
        verify_cues(&[7.0], &[7.0 + sign * 399.0 / 8000.0], &[middle]);
        verify_cues(&[7.0], &[middle], &[marker]);
        verify_cues(&[middle], &[7.0], &[marker]);
    }
    verify_cues(&[107521.0 / 15360.0], &[7.025], &[7.050_065_104]);
}

fn within_cue_tolerance(signal: f64, click_or_marker: f64) -> bool {
    // Thirds of a nanosecond represent Duration markers and both 8 and 48 kHz
    // sample positions exactly. Form the open bounds in ticks before dividing;
    // the decoded video PTS on the other side must stay unrounded.
    const TICKS_PER_SECOND: f64 = 3_000_000_000.0;
    const LIMIT: f64 = TICKS_PER_SECOND / 20.0;
    let center = (click_or_marker * TICKS_PER_SECOND).round();
    let lower = (center - LIMIT) / TICKS_PER_SECOND;
    let upper = (center + LIMIT) / TICKS_PER_SECOND;
    lower < signal && signal < upper
}

fn verify_cues(flashes: &[f64], clicks: &[f64], markers: &[f64]) {
    let mut passed = true;
    for &marker in markers {
        let nearest = |times: &[f64]| {
            *times
                .iter()
                .min_by(|a, b| (*a - marker).abs().total_cmp(&(*b - marker).abs()))
                .expect("missing signal")
        };
        let flash = nearest(flashes);
        let click = nearest(clicks);
        println!(
            "marker_s={marker:.6} flash_s={flash:.6} click_s={click:.6} offset_ms={:.3} flash_marker_ms={:.3} click_marker_ms={:.3}",
            (flash - click) * 1000.0,
            (flash - marker) * 1000.0,
            (click - marker) * 1000.0
        );
        passed &= within_cue_tolerance(flash, click)
            && within_cue_tolerance(flash, marker)
            && within_cue_tolerance(click, marker);
    }
    assert!(passed, "flash, click or marker outside 50 ms tolerance");
}

fn rising_edges(signal: impl Iterator<Item = (f64, bool)>) -> Vec<f64> {
    let mut edges = Vec::new();
    let mut previous = false;
    for (time, on) in signal {
        if on && !previous && edges.last().is_none_or(|last| time - last > 0.5) {
            edges.push(time);
        }
        previous = on;
    }
    edges
}

fn synchronized_marker(state: &SharedRecordingState) -> f64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    let phase = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
        % 2000;
    sleep(Duration::from_millis(2000 - phase));
    marker(state)
}

fn encounter(seconds: u32, transport: Transport, rate: u32) {
    let _subscriber = tracing_subscriber::fmt().with_ansi(false).try_init();
    let folder = RecordingTestFolder::new();
    let target = timed_target(folder.path(), true, seconds + 60);
    let binary = qualification_binary();
    let state = SharedRecordingState::default();
    let (mut request, recorder) = setup(
        folder.path(),
        &target.1,
        &binary,
        "h264_nvenc",
        transport,
        rate,
    );
    if transport != Transport::Direct2x {
        assert!(!recorder.options.clocked);
    }
    request.audio = Audio::Pulses;
    let job = RecorderJob::new();
    let cpu = job.cpu_seconds();
    let output = tauri::async_runtime::block_on(start(
        state.clone(),
        request,
        recorder,
        binary.clone(),
        |_| {},
    ))
    .unwrap();
    let origin = Instant::now();
    let mut markers = Vec::new();
    for offset in [1, seconds / 2, seconds - 3] {
        sleep(Duration::from_secs(offset.into()).saturating_sub(origin.elapsed()));
        markers.push(synchronized_marker(&state));
    }
    sleep(Duration::from_secs(seconds.into()).saturating_sub(origin.elapsed()));
    finish_pull(&state);
    println!(
        "cpu_seconds_per_minute={:.3}",
        (job.cpu_seconds() - cpu) * 60.0 / seconds as f64
    );
    let path = Path::new(&output.output_path);
    if transport == Transport::Baseline {
        assert_eq!(recording::mp4::color_tag(path).unwrap(), None);
        verify_saved_media(&binary, path, &markers);
    } else {
        verify_video(&binary, path, &markers);
    }
    verify_webview(path, &markers);
    if transport == Transport::Direct2x {
        verify_sync(&binary, path, &timeline(&binary, path), &markers);
    } else {
        verify_decoded_sync(&binary, path, &markers, Some(rate));
    }
}

#[test]
#[ignore = "synthetic PCM, interactive NVIDIA SDR desktop, pinned FFmpeg"]
fn qualification_sync() {
    encounter(12, Transport::Direct2x, 60);
}

#[test]
#[ignore = "synthetic PCM, interactive NVIDIA SDR desktop, pinned FFmpeg"]
fn nvenc_sync_direct_30() {
    encounter(12, Transport::Direct, 30);
}

#[test]
#[ignore = "synthetic PCM, interactive NVIDIA SDR desktop, pinned FFmpeg"]
fn nvenc_sync_standard_30() {
    encounter(12, Transport::Baseline, 30);
}

#[test]
#[ignore = "synthetic PCM, interactive NVIDIA SDR desktop, pinned FFmpeg"]
fn nvenc_sync_direct_60() {
    encounter(12, Transport::Direct, 60);
}

#[test]
#[ignore = "synthetic PCM, interactive NVIDIA SDR desktop, pinned FFmpeg"]
fn nvenc_sync_standard_60() {
    encounter(12, Transport::Baseline, 60);
}

#[test]
#[ignore = "15 minutes, synthetic PCM, interactive NVIDIA SDR desktop, pinned FFmpeg"]
fn qualification_encounter() {
    encounter(900, Transport::Direct2x, 60);
}

#[test]
#[ignore = "two minutes, synthetic PCM, interactive NVIDIA SDR desktop, pinned FFmpeg"]
fn qualification_transitions() {
    transitions(
        Transport::Direct2x,
        60,
        120,
        &[(5, 800), (40, 6500), (93, 1200)],
    );
}

#[test]
#[ignore = "synthetic PCM, interactive NVIDIA SDR desktop, pinned FFmpeg"]
fn nvenc_transition_30() {
    transitions(Transport::Direct, 30, 15, &[(5, 800)]);
}

#[test]
#[ignore = "synthetic PCM, interactive NVIDIA SDR desktop, pinned FFmpeg"]
fn nvenc_transition_60() {
    transitions(Transport::Direct, 60, 15, &[(5, 800)]);
}

fn transitions(transport: Transport, rate: u32, seconds: u64, cuts: &[(u64, u64)]) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SetWindowPos, ShowWindowAsync, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOZORDER, SW_MINIMIZE,
        SW_RESTORE,
    };
    let _subscriber = tracing_subscriber::fmt().with_ansi(false).try_init();
    let folder = RecordingTestFolder::new();
    let target = timed_target(folder.path(), true, 180);
    let hwnd = target.1.hwnd.parse::<usize>().unwrap();
    let binary = qualification_binary();
    let state = SharedRecordingState::default();
    let (mut request, recorder) = setup(
        folder.path(),
        &target.1,
        &binary,
        "h264_nvenc",
        transport,
        rate,
    );
    if transport != Transport::Direct2x {
        assert!(!recorder.options.clocked);
    }
    request.audio = Audio::Pulses;
    let (tx, rx) = std::sync::mpsc::channel();
    let job = RecorderJob::new();
    let cpu = job.cpu_seconds();
    let output = tauri::async_runtime::block_on(start(
        state.clone(),
        request,
        recorder,
        binary.clone(),
        move |event| match event {
            Event::Warning(WINDOW_CAPTURE_MINIMIZED_WARNING | CLOCKED_MINIMIZED_WARNING) => {
                tx.send(true).unwrap()
            }
            Event::ClearWarning => tx.send(false).unwrap(),
            _ => {}
        },
    ))
    .unwrap();
    let origin = Instant::now();
    assert!(!rx.recv_timeout(Duration::from_secs(2)).unwrap());
    let mut markers = Vec::new();
    let mut visible = Vec::new();
    let mut black = Vec::new();
    for &(offset, hold_ms) in cuts {
        sleep(Duration::from_secs(offset).saturating_sub(origin.elapsed()));
        let before = synchronized_marker(&state);
        markers.push(before);
        visible.push(before);
        sleep(Duration::from_millis(400));
        // SAFETY: this test owns the synthetic target process and its window.
        unsafe {
            ShowWindowAsync(hwnd as _, SW_MINIMIZE);
        }
        assert!(rx.recv_timeout(Duration::from_secs(4)).unwrap());
        sleep(Duration::from_millis(hold_ms));
        let middle = marker(&state);
        black.push(middle);
        markers.push(middle);
        sleep(Duration::from_millis(300));
        unsafe {
            ShowWindowAsync(hwnd as _, SW_RESTORE);
        }
        assert!(!rx.recv_timeout(Duration::from_secs(5)).unwrap());
        if offset == 40 {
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
        markers.push(after);
        visible.push(after);
    }
    sleep(Duration::from_secs(seconds).saturating_sub(origin.elapsed()));
    finish_pull(&state);
    println!(
        "cpu_seconds_per_minute={:.3}",
        (job.cpu_seconds() - cpu) * 60.0 / seconds as f64
    );
    let path = Path::new(&output.output_path);
    verify_video(&binary, path, &markers);
    let pixels = timeline(&binary, path);
    let mut sections = black_sections(&pixels);
    for time in black {
        assert!(
            sections[(time * 60.0).round() as usize],
            "black marker at {time}"
        );
    }
    sections.dedup();
    assert_eq!(sections.len(), 2 * cuts.len() + 1);
    assert!(!sections[0]);
    verify_webview(path, &markers);
    if transport == Transport::Direct2x {
        verify_sync(&binary, path, &pixels, &visible);
    } else {
        verify_decoded_sync(&binary, path, &visible, None);
    }
}

fn recording_app(state: &SharedRecordingState) -> tauri::App {
    let mut context = tauri::generate_context!();
    context.config_mut().app.windows.clear();
    tauri::Builder::default()
        .any_thread()
        .manage(state.clone())
        .build(context)
        .unwrap()
}

#[test]
#[ignore = "requires the installed trial FFmpeg and an interactive Windows desktop"]
fn clocked_app_commands() {
    use tauri::{Listener, Manager};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        IsIconic, ShowWindowAsync, SW_MINIMIZE, SW_RESTORE,
    };
    let _subscriber = tracing_subscriber::fmt().with_ansi(false).try_init();
    assert_eq!(std::env::var("FLOORPOV_RECORDER").as_deref(), Ok("clocked"));
    let folder = RecordingTestFolder::new();
    let target = target(folder.path(), true);
    let hwnd = target.1.hwnd.parse::<usize>().unwrap();
    let state = SharedRecordingState::default();
    let app = recording_app(&state);
    recording::controller::run(
        app.handle(),
        recording::warnings::Warnings::new(folder.path(), |_| {}),
        recording::applied::Applied::parse(serde_json::json!({"outputFolder": folder.path()})),
    );
    // The app's screenshot command still uses the bundled binary, not the trial writer.
    let binary = ffmpeg::resolve_ffmpeg_binary_path(app.handle()).unwrap();
    assert_ne!(binary, ffmpeg::clocked_binary_path(app.handle()).unwrap());
    let (events, received) = std::sync::mpsc::channel();
    for name in [
        "recording-warning",
        "recording-finalized",
        "recording-stopped",
    ] {
        let events = events.clone();
        app.listen(name, move |event| {
            events.send((name, event.payload().to_owned())).unwrap()
        });
    }
    let job = RecorderJob::new();
    #[derive(Debug, PartialEq)]
    enum Case {
        Manual,
        AlreadyMinimized,
        Quit,
    }
    // Manual Stop leaves the target minimized for the next unattended start. Quit last.
    for case in [Case::Manual, Case::AlreadyMinimized, Case::Quit] {
        let starts_black = case == Case::AlreadyMinimized;
        let (request, recorder) = setup(
            folder.path(),
            &target.1,
            &binary,
            "libx264",
            Transport::Baseline,
            30,
        );
        let mut settings = recorder.settings;
        settings.unattended = case != Case::Manual;
        assert!(!settings.enable_system_audio);
        let output = tauri::async_runtime::block_on(recording::start_recording(
            app.state(),
            Some(settings),
            Some(request.folder.to_string_lossy().into_owned()),
            Some(u64::MAX),
            None,
            None,
        ))
        .unwrap();
        let origin = state.blocking_read().started_at.unwrap();
        if !starts_black {
            sleep(Duration::from_millis(450));
            unsafe {
                ShowWindowAsync(hwnd as _, SW_MINIMIZE);
            }
        }
        let (name, payload) = received.recv_timeout(Duration::from_secs(4)).unwrap();
        assert_eq!(name, "recording-warning");
        assert_eq!(
            serde_json::from_str::<String>(&payload).unwrap(),
            CLOCKED_MINIMIZED_WARNING
        );
        sleep(Duration::from_millis(700));
        tauri::async_runtime::block_on(recording::emit_manual_marker(app.handle().clone()))
            .unwrap();
        sleep(Duration::from_millis(300));
        let stopped = Instant::now();
        tauri::async_runtime::block_on(async {
            if case == Case::Quit {
                stop(&state).await.unwrap();
            } else {
                let completion = state.read().await.completion.clone().unwrap();
                assert_eq!(
                    recording::stop_recording(app.state(), None).await.unwrap(),
                    output.output_path
                );
                recording::save_before_window_quit(&state, completion)
                    .await
                    .unwrap();
            }
        });
        let elapsed = stopped.elapsed();
        println!("app={case:?} stop_to_save_ms={}", elapsed.as_millis());
        assert!(elapsed < Duration::from_secs(2));
        assert_ne!(unsafe { IsIconic(hwnd as _) }, 0);
        job.cpu_seconds();
        let (name, payload) = received.recv_timeout(Duration::from_secs(1)).unwrap();
        assert_eq!(name, "recording-finalized");
        assert_eq!(
            serde_json::from_str::<String>(&payload).unwrap(),
            output.output_path
        );
        assert_eq!(
            received.recv_timeout(Duration::from_secs(1)).unwrap().0,
            "recording-stopped"
        );
        let path = Path::new(&output.output_path);
        let metadata = recording::metadata::read_recording_metadata(path)
            .unwrap()
            .unwrap();
        assert_eq!(metadata.important_events.len(), 1);
        let marker = metadata.important_events[0].timestamp_seconds;
        // A minimized HWND can report an empty client rect, so the recorder uses its
        // fixed fallback canvas until the next session. Never resize the test window.
        let size = (output.width, output.height);
        assert!(
            size == (640, 360)
                || (starts_black && size == (DEFAULT_CAPTURE_WIDTH, DEFAULT_CAPTURE_HEIGHT))
        );
        verify_saved_media_at_size(&binary, path, &[marker], output.width, output.height);
        let frames = black_sections(&timeline(&binary, path));
        assert_eq!(frames[0], starts_black);
        assert!(frames[(marker * 60.0).round() as usize]);
        if starts_black {
            assert!(frames.iter().all(|black| *black));
        }
        assert!(
            (frames.len() as f64 / 60.0 - stopped.duration_since(origin).as_secs_f64()).abs()
                < 0.05
        );
        if starts_black {
            unsafe {
                ShowWindowAsync(hwnd as _, SW_RESTORE);
            }
            sleep(Duration::from_millis(400));
        }
    }
    app.cleanup_before_exit();
}

#[test]
#[ignore = "last-black compatibility gate, interactive NVIDIA SDR desktop, pinned FFmpeg"]
fn qualification_stop_minimized() {
    stop_minimized("h264_nvenc", Transport::Direct2x, 60, Audio::Off);
}

#[test]
#[ignore = "last-black compatibility gate, interactive SDR desktop, pinned FFmpeg"]
fn qualification_stop_minimized_software() {
    stop_minimized("libx264", Transport::Baseline, 30, Audio::Pulses);
}

#[test]
#[ignore = "last-black compatibility gate, interactive NVIDIA SDR desktop, pinned FFmpeg"]
fn qualification_stop_minimized_baseline() {
    stop_minimized("h264_nvenc", Transport::Baseline, 60, Audio::Pulses);
}

#[test]
#[ignore = "last-black compatibility gate, interactive NVIDIA SDR desktop, pinned FFmpeg"]
fn qualification_stop_minimized_direct() {
    stop_minimized("h264_nvenc", Transport::Direct, 60, Audio::Pulses);
}

fn stop_minimized(encoder: &str, transport: Transport, rate: u32, audio: Audio) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{IsIconic, ShowWindowAsync, SW_MINIMIZE};
    let _subscriber = tracing_subscriber::fmt().with_ansi(false).try_init();
    let folder = RecordingTestFolder::new();
    let target = target(folder.path(), true);
    let hwnd = target.1.hwnd.parse::<usize>().unwrap();
    let binary = qualification_binary();
    let state = SharedRecordingState::default();
    let (mut request, recorder) =
        setup(folder.path(), &target.1, &binary, encoder, transport, rate);
    request.audio = audio;
    let (tx, rx) = std::sync::mpsc::channel();
    let job = RecorderJob::new();
    let output = tauri::async_runtime::block_on(start(
        state.clone(),
        request,
        recorder,
        binary.clone(),
        move |event| {
            if matches!(
                event,
                Event::Warning(WINDOW_CAPTURE_MINIMIZED_WARNING | CLOCKED_MINIMIZED_WARNING)
            ) {
                tx.send(()).unwrap();
            }
        },
    ))
    .unwrap();
    sleep(Duration::from_secs(2));
    let before = marker(&state);
    unsafe {
        ShowWindowAsync(hwnd as _, SW_MINIMIZE);
    }
    if let Err(error) = rx.recv_timeout(Duration::from_secs(4)) {
        let completion = state.blocking_read().completion.clone();
        if let Some(completion) = completion {
            let result = tauri::async_runtime::block_on(recording::save_before_window_quit(
                &state, completion,
            ));
            panic!("Black video did not start: {error}. Stop result: {result:?}");
        }
        panic!("Recording ended before black video started: {error}");
    }
    let after = if audio == Audio::Pulses {
        sleep(Duration::from_secs(5));
        synchronized_marker(&state)
    } else {
        sleep(Duration::from_secs(1));
        marker(&state)
    };
    sleep(Duration::from_millis(500));
    let origin = state.blocking_read().started_at.unwrap();
    let stopped = Instant::now();
    let result = tauri::async_runtime::block_on(stop(&state));
    let latency = stopped.elapsed();
    job.cpu_seconds();
    assert_ne!(unsafe { IsIconic(hwnd as _) }, 0, "target was restored");
    let mut parts = fs::read_dir(folder.path().join("recordings"))
        .unwrap()
        .map(|entry| entry.unwrap().path());
    if matches!(result, Err(RecordingSaveError::Partial)) {
        assert!(parts.any(|path| path.join("segment_0001.mp4").is_file()));
    } else if result.is_ok() {
        assert!(
            !parts.any(|path| path.is_dir()),
            "unexpected recovery folder"
        );
    }
    let path = Path::new(&output.output_path);
    if transport == Transport::Baseline {
        verify_saved_media(&binary, path, &[before, after]);
    } else {
        verify_video(&binary, path, &[before, after]);
    }
    let mut sections = black_sections(&timeline(&binary, path));
    let end = stopped.duration_since(origin).as_secs_f64();
    let video_end = sections.len() as f64 / 60.0;
    println!(
        "{encoder} {transport:?} stop_to_save_ms={} stop_s={end:.3} video_end_s={video_end:.3}",
        latency.as_millis()
    );
    assert!(!sections[(before * 60.0).round() as usize]);
    assert!(sections[(after * 60.0).round() as usize]);
    sections.dedup();
    assert_eq!(sections, [false, true]);
    assert_eq!(result, Ok(()), "recovery is not a full save");
    assert!(
        latency < Duration::from_secs(2),
        "slow stop for a short clip: {latency:?}"
    );
    if audio == Audio::Pulses {
        let (audio_end, clicks) = audio_timeline(&binary, path);
        println!(
            "audio_end_s={audio_end:.3} black_marker_s={after:.3} final_click_s={:.3}",
            clicks.last().expect("no audio pulses")
        );
        assert!(
            clicks.iter().any(|click| (click - after).abs() < 0.05),
            "missing or late audio while minimized"
        );
        assert!((audio_end - end).abs() < 0.05, "audio did not end at Stop");
    }
    assert!((video_end - end).abs() < 0.05, "video did not end at Stop");
}

#[test]
#[ignore = "interactive NVIDIA SDR desktop, pinned FFmpeg"]
fn qualification_close_and_reopen() {
    let folder = RecordingTestFolder::new();
    let original = target(folder.path(), true);
    let old = original.1.clone();
    let binary = qualification_binary();
    let state = SharedRecordingState::default();
    let (tx, rx) = std::sync::mpsc::channel();
    let (request, recorder) = setup(
        folder.path(),
        &old,
        &binary,
        "h264_nvenc",
        Transport::Direct2x,
        60,
    );
    let output = tauri::async_runtime::block_on(start(
        state.clone(),
        request,
        recorder,
        binary.clone(),
        move |event| {
            if let Event::SaveWarning(message) = event {
                tx.send(message.to_owned()).unwrap();
            }
            if let Event::Finalized(_) = event {
                panic!("lost window was reported complete");
            }
        },
    ))
    .unwrap();
    sleep(Duration::from_secs(1));
    let before = marker(&state);
    // The final in-flight frame can be lost when the target is destroyed.
    sleep(Duration::from_secs(1));
    drop(original);
    assert!(rx
        .recv_timeout(Duration::from_secs(6))
        .unwrap()
        .contains("part"));
    assert!(state.blocking_read().completion.is_none());
    verify_video(&binary, Path::new(&output.output_path), &[before]);
    let replacement = target(folder.path(), true);
    let (stale, recorder) = setup(
        folder.path(),
        &old,
        &binary,
        "h264_nvenc",
        Transport::Direct2x,
        60,
    );
    assert!(tauri::async_runtime::block_on(start(
        state.clone(),
        stale,
        recorder,
        binary.clone(),
        |_| {}
    ))
    .is_err());
    let (request, recorder) = setup(
        folder.path(),
        &replacement.1,
        &binary,
        "h264_nvenc",
        Transport::Direct2x,
        60,
    );
    let retry = tauri::async_runtime::block_on(start(
        state.clone(),
        request,
        recorder,
        binary.clone(),
        |_| {},
    ))
    .unwrap();
    let first = marker(&state);
    sleep(Duration::from_millis(800));
    finish_pull(&state);
    assert_ne!(retry.output_path, output.output_path);
    verify_video(&binary, Path::new(&retry.output_path), &[first]);
}

#[test]
#[ignore = "ten 30-second pulls, interactive NVIDIA SDR desktop, pinned FFmpeg"]
fn qualification_pulls() {
    let _subscriber = tracing_subscriber::fmt().with_ansi(false).try_init();
    let folder = RecordingTestFolder::new();
    let target = timed_target(folder.path(), true, 480);
    let binary = qualification_binary();
    let state = SharedRecordingState::default();
    let job = RecorderJob::new();
    let mut memory = Vec::new();
    for pull in 1..=10 {
        let (request, recorder) = setup(
            folder.path(),
            &target.1,
            &binary,
            "h264_nvenc",
            Transport::Direct2x,
            60,
        );
        let cpu = job.cpu_seconds();
        let start_time = Instant::now();
        let output = tauri::async_runtime::block_on(start(
            state.clone(),
            request,
            recorder,
            binary.clone(),
            |_| {},
        ))
        .unwrap();
        let first = marker(&state);
        assert!(first < 2.0, "marker clock did not reset");
        sleep(Duration::from_secs(29));
        let last = marker(&state);
        sleep(Duration::from_secs(1));
        finish_pull(&state);
        let seconds = start_time.elapsed().as_secs_f64();
        let cpu_per_minute = (job.cpu_seconds() - cpu) * 60.0 / seconds;
        let bytes = private_bytes();
        println!("pull={pull} cpu_seconds_per_minute={cpu_per_minute:.3} private_bytes={bytes} markers={first:.3},{last:.3}");
        memory.push(bytes);
        verify_video(&binary, Path::new(&output.output_path), &[first, last]);
    }
    assert!(
        !memory.windows(2).all(|pair| pair[1] > pair[0]),
        "private bytes rose after every pull: {memory:?}"
    );
}
