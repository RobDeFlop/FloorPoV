mod qualification;

use super::*;
use crate::recording::{self, tests::RecordingTestFolder, RecordingOnQuit};
use floorpov_capture::window_capture::{
    CaptureWindowInfo, DEFAULT_CAPTURE_HEIGHT, DEFAULT_CAPTURE_WIDTH,
};
use std::fs;
use std::process::{Child, Command};
use std::thread::sleep;

#[test]
fn minimized_status_replaces_the_visible_warning_until_restore() {
    use RuntimeCaptureMode::{Black, Window};
    let fallback = Some("previous recorder");
    for clocked in [false, true] {
        let minimized = if clocked {
            CLOCKED_MINIMIZED_WARNING
        } else {
            WINDOW_CAPTURE_MINIMIZED_WARNING
        };
        for mode in [Window, Black, Window] {
            let expected = if mode == Black {
                minimized
            } else {
                "previous recorder"
            };
            assert!(
                matches!(media_status(mode, clocked, fallback), Event::Warning(text) if text == expected)
            );
        }
    }
    assert!(matches!(
        media_status(Window, false, None),
        Event::ClearWarning
    ));
}

// Only the synthetic tests accept a candidate. The launcher checks its hash before use.
fn qualification_binary() -> PathBuf {
    std::env::var_os("FLOORPOV_TEST_FFMPEG")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join(FFMPEG_RESOURCE_PATH))
}

struct Target(Child, CaptureWindowInfo);
impl Drop for Target {
    fn drop(&mut self) {
        if let Err(error) = self.0.kill() {
            tracing::debug!(%error, "Target already closed");
        }
        self.0.wait().unwrap();
    }
}

fn target(folder: &Path, motion: bool) -> Target {
    timed_target(folder, motion, 100)
}

fn timed_target(folder: &Path, motion: bool, seconds: u32) -> Target {
    fixture_target(folder, motion, seconds, false)
}

fn fixture_target(folder: &Path, motion: bool, seconds: u32, stamp: bool) -> Target {
    let mut command = Command::new("powershell.exe");
    command
        .args(["-NoProfile", "-STA", "-File", "tests/fixtures/window.ps1"])
        .arg(folder)
        .arg("-Seconds")
        .arg(seconds.to_string());
    if motion {
        command.arg("-Motion");
    }
    if stamp {
        command.arg("-Stamp");
    }
    let mut child = command.spawn().unwrap();
    let deadline = Instant::now() + Duration::from_secs(12);
    loop {
        if let Ok(handle) = fs::read_to_string(folder.join("target")) {
            let title = format!("FloorPoV synthetic {}", child.id());
            if let Some(window) = window_capture::list_capture_windows()
                .unwrap()
                .into_iter()
                .find(|window| window.hwnd == handle && window.title == title)
            {
                let mut pid = 0;
                unsafe {
                    windows_sys::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId(
                        handle.parse::<usize>().unwrap() as _,
                        &mut pid,
                    );
                }
                if pid == child.id() && window.identity.is_some() {
                    return Target(child, window);
                }
            }
        }
        if child.try_wait().unwrap().is_some() || Instant::now() > deadline {
            if let Err(error) = child.kill() {
                tracing::debug!(%error, "Target already exited");
            }
            child.wait().unwrap();
            panic!("Synthetic window did not open");
        }
        sleep(Duration::from_millis(25));
    }
}

fn setup(
    folder: &Path,
    window: &CaptureWindowInfo,
    binary: &Path,
    preference: &str,
    requested: Transport,
    rate: u32,
) -> (Request<Selection>, WindowsRecorder) {
    let request = Request {
        session_id: None,
        source: Source::Window(Some(Selection {
            hwnd: window.hwnd.clone(),
            title: window.title.clone(),
            identity: window.identity.clone(),
        })),
        audio: Audio::Off,
        rate,
        quality: "high".into(),
        folder: folder.join("recordings"),
        max_bytes: u64::MAX,
        unattended: true,
    };
    let settings = RecordingSettings {
        capture_source: "window".into(),
        capture_window_hwnd: Some(window.hwnd.clone()),
        capture_window_title: Some(window.title.clone()),
        capture_window_identity: window.identity.clone(),
        video_encoder_preference: preference.into(),
        video_quality: request.quality.clone(),
        frame_rate: rate,
        enable_direct_gpu_capture: false,
        bitrate: 12000000,
        enable_system_audio: false,
        audio_capture_mode: "wow".into(),
        enable_recording_diagnostics: true,
        unattended: true,
    };
    (
        request,
        WindowsRecorder {
            binary: binary.to_owned(),
            settings,
            requested,
            clocked: std::env::var_os("FLOORPOV_TEST_CLOCKED").is_some(),
            sampling_override: std::env::var("FLOORPOV_WGC_4X").ok(),
            enhanced_binary: None,
            fault: Default::default(),
        },
    )
}

async fn stop(state: &SharedRecordingState) -> Result<(), RecordingSaveError> {
    let RecordingOnQuit::Capturing(completion) = recording::prepare_for_window_quit(state).await
    else {
        panic!("Capture already exited");
    };
    recording::save_before_window_quit(state, completion).await
}

#[test]
fn direct_gpu_capture_preference_applies_only_without_a_wgc_override() {
    assert_eq!(Transport::requested(None, false), Transport::Baseline);
    assert_eq!(Transport::requested(None, true), Transport::Direct);
    for (value, expected) in [
        ("baseline", Transport::Baseline),
        ("direct", Transport::Direct),
        ("direct2x", Transport::Direct2x),
        ("invalid", Transport::Baseline),
        ("", Transport::Baseline),
    ] {
        for enabled in [false, true] {
            assert_eq!(
                Transport::requested(Some(value.as_ref()), enabled),
                expected
            );
        }
    }
}

#[test]
fn explicit_clocked_override_only_selects_windows() {
    for value in [None, Some("direct2x"), Some(""), Some("invalid")] {
        assert!(!clocked_enabled(value, &Source::Window(None)));
    }
    assert!(!clocked_enabled(Some("clocked"), &Source::Display));
    assert!(clocked_enabled(Some("clocked"), &Source::Window(None)));
}

#[test]
fn any_explicit_trial_override_suppresses_the_saved_writer_and_sampling_increment() {
    let window = Source::Window(None);
    assert!(saved_enhancement(true, &window, [None; 3]));
    assert!(!saved_enhancement(false, &window, [None; 3]));
    assert!(!saved_enhancement(true, &Source::Display, [None; 3]));
    for value in [
        "", "invalid", "baseline", "direct", "direct2x", "clocked", "1",
    ] {
        for index in 0..3 {
            let mut overrides = [None; 3];
            overrides[index] = Some(OsStr::new(value));
            assert!(!saved_enhancement(true, &window, overrides));
        }
    }
}

fn enhanced_recorder(pin: &Path) -> WindowsRecorder {
    let window = CaptureWindowInfo {
        hwnd: "1".into(),
        title: "fixture".into(),
        process_name: None,
        identity: Some("owned".into()),
    };
    let (_, mut recorder) = setup(
        Path::new("."),
        &window,
        Path::new("bundled"),
        "auto",
        Transport::Direct,
        60,
    );
    recorder.settings.enable_direct_gpu_capture = true;
    recorder.clocked = false;
    recorder.sampling_override = None;
    recorder.enhanced_binary = Some(Ok(pin.to_owned()));
    recorder
}

#[test]
fn only_effective_direct_nvenc_at_saved_rates_checks_the_local_pin() {
    let recorder = enhanced_recorder(Path::new("trial"));
    // Display, black first, unverified devices and mismatched encoders resolve to baseline.
    for (transport, encoder, rate) in [
        (Transport::Baseline, "h264_nvenc", 30),
        (Transport::Direct, "h264_amf", 60),
        (Transport::Baseline, "libx264", 60),
        (Transport::Baseline, "h264_qsv", 30),
        (Transport::Direct, "h264_nvenc", 120),
        (Transport::Direct2x, "h264_nvenc", 60),
    ] {
        let writer = Writer::select(&recorder, transport, encoder, rate, |_| {
            panic!("unexpected pin check")
        })
        .unwrap();
        assert!(matches!(writer, Writer::Previous));
        assert_eq!(writer.visible_warning(), None);
    }
}

#[test]
fn slow_pin_verification_preserves_only_the_remaining_startup_budget() {
    use std::cell::Cell;
    for explicit in [false, true] {
        let mut recorder = enhanced_recorder(Path::new("trial"));
        recorder.clocked = explicit;
        let started = Instant::now();
        let mut deadline = started + Duration::from_secs(15);
        let now = Cell::new(started + Duration::from_secs(3));
        let writer = Writer::select(&recorder, Transport::Direct, "h264_nvenc", 60, |_| {
            verify_pin(
                &mut deadline,
                || now.get(),
                || {
                    now.set(now.get() + Duration::from_secs(20));
                    if explicit {
                        Ok(fs::File::open(std::env::current_exe().unwrap()).unwrap())
                    } else {
                        Err("wrong pin".into())
                    }
                },
            )
        })
        .unwrap();
        assert_eq!(writer.clocked_binary().is_some(), explicit);
        assert_eq!(writer.visible_warning().is_some(), !explicit);
        assert_eq!(deadline.duration_since(now.get()), Duration::from_secs(12));
    }
}

#[test]
fn missing_locked_or_mismatched_pin_falls_back_only_for_the_saved_option() {
    use std::os::windows::fs::OpenOptionsExt;
    let folder = RecordingTestFolder::new();
    let path = folder.path().join("ffmpeg.exe");
    let check = || {
        let mut recorder = enhanced_recorder(&path);
        let select = |recorder: &WindowsRecorder| {
            Writer::select(
                recorder,
                Transport::Direct,
                "h264_nvenc",
                60,
                ffmpeg::verify_clocked_binary,
            )
        };
        let writer = select(&recorder).unwrap();
        assert_eq!(
            writer.visible_warning(),
            Some("Enhanced recording is unavailable. Using the previous recorder.")
        );
        assert_eq!(writer.clocked_binary(), None);
        assert_eq!(recorder.requested, Transport::Direct);
        recorder.clocked = true;
        recorder.binary = path.clone();
        recorder.enhanced_binary = None;
        assert!(select(&recorder).is_err());
    };
    check();
    fs::write(&path, b"unverified").unwrap();
    let denied = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&path)
        .unwrap();
    check();
    drop(denied);
    check();
}

#[test]
fn windows_process_failures_are_bounded_and_never_substitute_a_screen() {
    let folder = RecordingTestFolder::new();
    let dir = folder.path();
    let binary = dir.join("recorder.exe");
    assert!(Command::new("rustc")
        .args(["--edition=2021", "tests/fixtures/recorder.rs", "-o"])
        .arg(&binary)
        .status()
        .unwrap()
        .success());
    let target = target(dir, false);
    let trace = dir.join("trace");
    let input = window_capture::selected_window(
        &target.1.hwnd,
        &target.1.title,
        target.1.identity.as_deref(),
    )
    .unwrap();
    let direct = single_adapter()
        .is_some_and(|adapter| adapter.vendor == 0x10de && adapter.direct_eligible(&input));
    tauri::async_runtime::block_on(async {
        for (case, preference, expected_attempts) in [
            ("stale", "auto", 0),
            ("busy", "h264_nvenc", 1),
            ("empty", "h264_nvenc", 1),
            ("width", "h264_nvenc", 1),
            ("generic", "auto", 1),
            ("disk", "auto", 1),
            ("audio", "auto", 1),
            ("livebusy", "auto", 2),
            ("device", "h264_nvenc", if direct { 2 } else { 1 }),
            ("access", "auto", 1),
            ("busy", "auto", 4),
            ("hang", "auto", 1),
            ("retry", "auto", 2),
        ] {
            probe::invalidate();
            fs::write(&trace, "").unwrap();
            fs::write(dir.join("case"), case).unwrap();
            assert!(ffmpeg::list_available_video_encoders(&binary)
                .unwrap()
                .iter()
                .any(|name| name == "h264_nvenc"));
            let state = SharedRecordingState::default();
            let mut selected = target.1.clone();
            if case == "stale" {
                selected.identity = Some("stale".into());
            }
            let trial = if case == "device" {
                Transport::requested(Some("direct2x".as_ref()), false)
            } else {
                Transport::requested(Some("invalid".as_ref()), false)
            };
            let (request, recorder) = setup(dir, &selected, &binary, preference, trial, 60);
            let pending = tauri::async_runtime::spawn(start(
                state.clone(),
                request,
                recorder,
                binary.clone(),
                |_| {},
            ));
            if matches!(case, "hang" | "retry") {
                let until = Instant::now() + Duration::from_secs(4);
                while fs::read_to_string(&trace)
                    .unwrap()
                    .matches("generated")
                    .count()
                    < expected_attempts
                {
                    assert!(Instant::now() < until);
                    sleep(Duration::from_millis(10));
                }
                let RecordingOnQuit::Saving(completion) =
                    recording::prepare_for_window_quit(&state).await
                else {
                    panic!("Start did not hold the gate");
                };
                recording::save_before_window_quit(&state, completion)
                    .await
                    .unwrap();
                assert!(Instant::now() < until);
            }
            let result = pending.await.unwrap();
            if (case == "busy" && preference == "auto") || matches!(case, "device" | "livebusy") {
                let output = result.unwrap();
                assert_eq!((output.width, output.height), (640, 360));
                stop(&state).await.unwrap();
                assert!(Path::new(&output.output_path).is_file());
            } else {
                let reason = result.unwrap_err();
                if case == "width" {
                    assert!(reason.contains("640×360"), "{reason}");
                }
                if case == "disk" {
                    assert!(reason.contains("disk"));
                }
            }
            let calls = fs::read_to_string(&trace).unwrap();
            assert_eq!(
                calls.matches("generated").count(),
                expected_attempts,
                "{case}: {calls}"
            );
            assert!(!calls.contains("unexpected"));
            if matches!(case, "livebusy" | "device") {
                assert_eq!(calls.matches("window").count(), expected_attempts);
            } else {
                assert!(calls.matches("window").count() <= 1);
            }
            assert!(state.read().await.completion.is_none());
        }
    });
    let kept: Vec<_> = fs::read_dir(dir.join("recordings"))
        .unwrap()
        .flatten()
        .filter(|entry| entry.path().is_dir())
        .collect();
    assert_eq!(kept.len(), 6 + usize::from(direct));
    for entry in kept {
        assert_eq!(
            fs::read(entry.path().join("segment_0000.mp4")).unwrap(),
            b"retained attempt"
        );
    }
    // Windows refuses removal if a worker still has the executable mapped.
    fs::remove_file(binary).unwrap();
}

#[test]
#[ignore = "requires pinned FFmpeg and an interactive Windows desktop, no hardware encoder"]
fn controlled_window_software_black_first_then_restore() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{ShowWindowAsync, SW_MINIMIZE, SW_RESTORE};
    let _subscriber = tracing_subscriber::fmt().with_ansi(false).try_init();
    let folder = RecordingTestFolder::new();
    let target = target(folder.path(), true);
    let hwnd = target.1.hwnd.parse::<usize>().unwrap();
    let binary = qualification_binary();
    let (request, recorder) = setup(
        folder.path(),
        &target.1,
        &binary,
        "libx264",
        Transport::Direct2x,
        30,
    );
    let state = SharedRecordingState::default();
    let (tx, rx) = std::sync::mpsc::channel();
    unsafe {
        ShowWindowAsync(hwnd as _, SW_MINIMIZE);
    }
    sleep(Duration::from_millis(300));
    let output = tauri::async_runtime::block_on(start(
        state.clone(),
        request,
        recorder,
        binary.clone(),
        move |event| match event {
            Event::Warning(_) => tx.send(true).unwrap(),
            Event::ClearWarning => tx.send(false).unwrap(),
            _ => {}
        },
    ))
    .unwrap();
    assert!(rx.recv_timeout(Duration::from_secs(2)).unwrap());
    unsafe {
        ShowWindowAsync(hwnd as _, SW_RESTORE);
    }
    assert!(!rx.recv_timeout(Duration::from_secs(5)).unwrap());
    sleep(Duration::from_millis(600));
    tauri::async_runtime::block_on(stop(&state)).unwrap();
    let decoded = Command::new(&binary)
        .args(["-v", "error", "-xerror", "-i"])
        .arg(output.output_path)
        .args([
            "-vf",
            "scale=16:1:flags=neighbor",
            "-fps_mode",
            "passthrough",
            "-pix_fmt",
            "gray",
            "-f",
            "rawvideo",
            "-",
        ])
        .output()
        .unwrap();
    assert!(decoded.status.success());
    let mut cuts: Vec<_> = decoded
        .stdout
        .as_chunks::<16>()
        .0
        .iter()
        .map(|row| row.iter().all(|pixel| *pixel < 5))
        .collect();
    cuts.dedup();
    assert_eq!(cuts, [true, false]);
}

#[test]
#[ignore = "requires the pinned FFmpeg, an interactive SDR desktop and NVIDIA WGC/NVENC"]
fn controlled_window_minimize_and_restore() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{ShowWindowAsync, SW_MINIMIZE, SW_RESTORE};
    let _subscriber = tracing_subscriber::fmt().with_ansi(false).try_init();
    let folder = RecordingTestFolder::new();
    let target = target(folder.path(), true);
    let hwnd = target.1.hwnd.parse::<usize>().unwrap();
    let binary = qualification_binary();
    for mode in [Transport::Baseline, Transport::Direct, Transport::Direct2x] {
        let (request, recorder) = setup(folder.path(), &target.1, &binary, "h264_nvenc", mode, 60);
        let state = SharedRecordingState::default();
        let (tx, rx) = std::sync::mpsc::channel();
        let output = tauri::async_runtime::block_on(start(
            state.clone(),
            request,
            recorder,
            binary.clone(),
            move |event| match event {
                Event::Warning(_) => tx.send(true).unwrap(),
                Event::ClearWarning => tx.send(false).unwrap(),
                _ => {}
            },
        ))
        .unwrap();
        assert!(!rx.recv_timeout(Duration::from_secs(2)).unwrap());
        for (minimized, delay) in [(true, 700), (false, 5200), (true, 700), (false, 700)] {
            sleep(Duration::from_millis(delay));
            recording::record_manual_marker(&state.blocking_read())
                .unwrap()
                .unwrap();
            // SAFETY: this is the synthetic test process's own window.
            unsafe {
                ShowWindowAsync(hwnd as _, if minimized { SW_MINIMIZE } else { SW_RESTORE });
            }
            assert_eq!(rx.recv_timeout(Duration::from_secs(7)).unwrap(), minimized);
        }
        sleep(Duration::from_millis(700));
        assert_eq!(
            tauri::async_runtime::block_on(stop(&state)),
            Ok(()),
            "{mode:?}"
        );
        let decoded = Command::new(&binary)
            .args(["-v", "error", "-xerror", "-i"])
            .arg(&output.output_path)
            .args([
                "-vf",
                "scale=16:1:flags=neighbor",
                "-fps_mode",
                "passthrough",
                "-pix_fmt",
                "gray",
                "-f",
                "rawvideo",
                "-",
            ])
            .output()
            .unwrap();
        assert!(decoded.status.success());
        let mut cuts: Vec<_> = decoded
            .stdout
            .as_chunks::<16>()
            .0
            .iter()
            .map(|row| row.iter().all(|pixel| *pixel < 5))
            .collect();
        cuts.dedup();
        assert_eq!(cuts, [false, true, false, true, false]);
        let metadata = recording::metadata::read_recording_metadata(Path::new(&output.output_path))
            .unwrap()
            .unwrap();
        assert_eq!(metadata.important_events.len(), 4);
    }
}

#[test]
#[ignore = "requires the pinned FFmpeg, an interactive SDR desktop and NVIDIA WGC/NVENC"]
fn controlled_window_motion_and_overlay() {
    let _subscriber = tracing_subscriber::fmt().with_ansi(false).try_init();
    let folder = RecordingTestFolder::new();
    let target = target(folder.path(), true);
    let binary = qualification_binary();
    for rate in [30, 60] {
        for mode in [Transport::Baseline, Transport::Direct, Transport::Direct2x] {
            let (request, recorder) =
                setup(folder.path(), &target.1, &binary, "h264_nvenc", mode, rate);
            let state = SharedRecordingState::default();
            let output = tauri::async_runtime::block_on(start(
                state.clone(),
                request,
                recorder,
                binary.clone(),
                |_| {},
            ))
            .unwrap();
            sleep(Duration::from_millis(2600));
            tauri::async_runtime::block_on(stop(&state)).unwrap();
            let tag = recording::mp4::color_tag(Path::new(&output.output_path)).unwrap();
            if mode != Transport::Baseline {
                assert_eq!(
                    tag.as_deref(),
                    Some(&b"nclx\x00\x01\x00\x0d\x00\x05\x00"[..]),
                    "direct mode fell back or used unexpected color signaling"
                );
            }
            let decoded = Command::new(&binary)
                .args(["-v", "error", "-xerror", "-i"])
                .arg(output.output_path)
                .args([
                    "-vf",
                    "scale=16:1:flags=neighbor",
                    "-fps_mode",
                    "passthrough",
                    "-pix_fmt",
                    "rgb24",
                    "-f",
                    "rawvideo",
                    "-",
                ])
                .output()
                .unwrap();
            assert!(decoded.status.success());
            let mut previous = 0;
            let (mut repeats, mut moving, mut still) = (0, 0, 0);
            for row in decoded.stdout.as_chunks::<48>().0 {
                let mut id = 0;
                for bit in 0..12 {
                    let pixel = &row[6 + bit * 3..][..3];
                    assert!(
                        !(pixel[0] > 170 && pixel[1] < 80 && pixel[2] > 170),
                        "overlay leaked"
                    );
                    if pixel[1] > 128 {
                        id |= 1 << bit;
                    }
                }
                if id == 0 {
                    still += 1;
                } else {
                    moving += 1;
                    repeats += usize::from(previous == id);
                }
                previous = id;
            }
            println!("{mode:?} {rate} fps: {moving} moving, {repeats} repeated, {still} static");
            assert!(still > 0 && moving > rate && repeats < moving as usize);
        }
    }
}

fn direct_plan(
    writer: Writer,
    encoders: Vec<&'static str>,
    rate: u32,
    audio: Option<&'static str>,
) -> Plan {
    Plan {
        wgc_4x: writer.enhanced(),
        writer,
        input: CaptureInput::Window {
            hwnd: 1,
            title: "fixture".into(),
            identity: "owned".into(),
        },
        mode: RuntimeCaptureMode::Window,
        adapter: None,
        transport: Transport::Direct,
        encoders,
        width: 640,
        height: 360,
        rate,
        bitrate: 8_000_000,
        quality: "high".into(),
        audio,
        deadline: Instant::now(),
    }
}

#[test]
fn live_clocked_retries_probe_the_same_writer_but_defer_the_replacement() {
    let recorder = enhanced_recorder(Path::new("trial"));
    let writer = Writer::Clocked {
        binary: "trial".into(),
        _lock: fs::File::open(std::env::current_exe().unwrap()).unwrap(),
        enhanced: true,
    };
    let mut plan = direct_plan(writer, vec!["h264_nvenc", "h264_qsv"], 60, None);
    // An expired deadline trips the first probe check without touching a capture device.
    let (_sender, stop) = tokio::sync::mpsc::channel(1);
    let timeout = Failure::Timeout.message(plan.width, plan.height);
    plan.retry(Failure::Encoder).unwrap();
    assert_eq!(
        plan.verify_clocked_candidates(&recorder, &stop),
        Err(timeout.clone())
    );
    plan.retry(Failure::Encoder).unwrap();
    assert_eq!(plan.verify_clocked_candidates(&recorder, &stop), Ok(()));
    assert_eq!(plan.verify(&recorder, &stop), Err(timeout));
}

#[test]
fn enhanced_nvenc_keeps_the_pin_for_standard_but_auto_leaves_it_before_other_encoders() {
    let folder = RecordingTestFolder::new();
    let pin = folder.path().join("fixture");
    fs::write(&pin, b"not an executable").unwrap();
    let recorder = enhanced_recorder(&pin);
    for (preference, failure) in [("auto", Failure::Device), ("h264_nvenc", Failure::Encoder)] {
        for (rate, audio) in [(30, None), (60, Some("test-pulses"))] {
            let (encoders, direct) = ffmpeg::encoder_candidates(preference, Some("h264_nvenc"));
            assert!(direct);
            let writer = Writer::select(&recorder, Transport::Direct, encoders[0], rate, |path| {
                assert_eq!(path, pin);
                Ok(crate::recording::storage::open_recording_source(path)
                    .unwrap()
                    .0)
            })
            .unwrap();
            assert!(writer.enhanced());
            let mut plan = direct_plan(writer, encoders, rate, audio);
            for other in [
                Failure::Audio,
                Failure::Access,
                Failure::Storage,
                Failure::Timeout,
                Failure::Unknown,
            ] {
                assert!(plan.retry(other).is_err());
            }
            for transport in [Transport::Direct, Transport::Baseline] {
                if transport == Transport::Baseline {
                    plan.retry(failure).unwrap();
                }
                let config = plan.config(&recorder, Path::new("out.mp4"));
                assert_eq!(config.transport, transport);
                assert_eq!(config.video_encoder, "h264_nvenc");
                assert_eq!(config.audio_capture_mode, audio);
                assert!(config.clocked);
                assert_eq!(config.input_rate(), rate * 4);
                assert_eq!(config.output_frame_rate, rate);
                assert_eq!(config.ffmpeg_binary_path, pin);
                assert_eq!(
                    WindowsRecorder::publication_tool(&plan),
                    Some(pin.as_path())
                );
                assert!(fs::OpenOptions::new().write(true).open(&pin).is_err());
            }
            if preference == "auto" {
                plan.retry(Failure::Encoder).unwrap();
                let config = plan.config(&recorder, Path::new("out.mp4"));
                assert_eq!(config.video_encoder, "h264_qsv");
                assert_eq!(config.input_rate(), rate);
                assert!(!config.clocked && !config.wgc_4x);
                assert_eq!(config.ffmpeg_binary_path, recorder.binary);
                assert_eq!(WindowsRecorder::publication_tool(&plan), None);
                assert_eq!(plan.writer.visible_warning(), None);
            } else {
                assert!(plan.retry(Failure::Encoder).is_err());
            }
        }
    }
    fs::remove_file(pin).unwrap();
}

#[test]
fn direct_failure_keeps_the_explicit_encoder_and_rate_for_standard_capture() {
    let window = CaptureWindowInfo {
        hwnd: "1".into(),
        title: "fixture".into(),
        process_name: None,
        identity: Some("owned".into()),
    };
    for (encoder, rate) in [("h264_nvenc", 30), ("h264_nvenc", 60), ("h264_amf", 30)] {
        let (_, recorder) = setup(
            Path::new("."),
            &window,
            Path::new("ffmpeg"),
            encoder,
            Transport::Direct,
            rate,
        );
        for (failure, audio) in [
            (Failure::Device, None),
            (Failure::Encoder, None),
            (Failure::Device, Some("test-pulses")),
            (Failure::Encoder, Some("test-pulses")),
        ] {
            let mut plan = direct_plan(Writer::Previous, vec![encoder], rate, audio);
            assert!(plan.retry(Failure::Access).is_err());
            assert_eq!(plan.transport, Transport::Direct);
            plan.retry(failure).unwrap();
            assert_eq!(plan.transport, Transport::Baseline);
            assert_eq!(plan.encoders, [encoder]);
            let config = plan.config(&recorder, Path::new("out.mp4"));
            assert_eq!(config.input_rate(), rate);
            assert_eq!(config.output_frame_rate, rate);
            assert_eq!(config.audio_capture_mode, audio);
            assert_eq!(
                config.uses_nvenc_window_timing(config.audio_capture_mode.is_some()),
                encoder == "h264_nvenc" && audio.is_some()
            );
            assert!(plan.retry(failure).is_err());
        }
    }
}

#[test]
fn fourfold_sampling_requires_the_clocked_nvidia_window_opt_in() {
    for value in [None, Some(""), Some("0"), Some("true"), Some("1")] {
        for clocked in [false, true] {
            for transport in [Transport::Direct, Transport::Baseline, Transport::Direct2x] {
                for eligible in [false, true] {
                    assert_eq!(
                        wgc_4x_enabled(value, clocked, transport, eligible),
                        value == Some("1")
                            && clocked
                            && transport != Transport::Direct2x
                            && eligible
                    );
                }
            }
        }
    }
}

#[test]
fn clocked_device_fallback_keeps_the_cap_and_does_not_retry_other_failures() {
    for rate in [30, 60] {
        let writer = Writer::Clocked {
            binary: "ffmpeg".into(),
            _lock: fs::File::open(std::env::current_exe().unwrap()).unwrap(),
            enhanced: false,
        };
        let mut plan = direct_plan(writer, vec!["h264_nvenc"], rate, None);
        plan.wgc_4x = true;
        let window = CaptureWindowInfo {
            hwnd: "1".into(),
            title: "fixture".into(),
            process_name: None,
            identity: Some("owned".into()),
        };
        let (_, recorder) = setup(
            Path::new("."),
            &window,
            Path::new("ffmpeg"),
            "h264_nvenc",
            Transport::Direct,
            rate,
        );
        assert!(plan.retry(Failure::Encoder).is_err());
        assert!(plan.retry(Failure::Access).is_err());
        for transport in [Transport::Direct, Transport::Baseline] {
            if transport == Transport::Baseline {
                plan.retry(Failure::Device).unwrap();
            }
            let config = plan.config(&recorder, Path::new("out.mp4"));
            assert_eq!(config.transport, transport);
            assert_eq!(config.video_encoder, "h264_nvenc");
            assert_eq!(config.input_rate(), rate * 4);
            assert_eq!(config.output_frame_rate, rate);
        }
        assert!(plan.retry(Failure::Device).is_err());
    }
}
