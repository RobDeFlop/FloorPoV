mod qualification;

use super::*;
use crate::recording::{self, tests::RecordingTestFolder, RecordingOnQuit};
use floorpov_capture::window_capture::{
    CaptureWindowInfo, DEFAULT_CAPTURE_HEIGHT, DEFAULT_CAPTURE_WIDTH,
};
use floorpov_capture::{probe, window_capture::single_adapter};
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
            options: CaptureOptions {
                binary: binary.to_owned(),
                encoder_preference: settings.video_encoder_preference.clone(),
                diagnostics: settings.enable_recording_diagnostics,
                capture_audio: audio_pipeline::run_system_audio_capture_to_queue,
                requested,
                clocked: std::env::var_os("FLOORPOV_TEST_CLOCKED").is_some(),
                sampling_override: std::env::var("FLOORPOV_WGC_4X").ok(),
                enhanced_binary: None,
            },
            settings,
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

pub(super) fn enhanced_recorder(pin: &Path) -> WindowsRecorder {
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
    recorder.options.clocked = false;
    recorder.options.sampling_override = None;
    recorder.options.enhanced_binary = Some(Ok(pin.to_owned()));
    recorder
}

#[test]
fn publication_uses_the_locked_clocked_binary_until_the_plan_drops() {
    let folder = RecordingTestFolder::new();
    let path = folder.path().join("fixture");
    fs::write(&path, b"not an executable").unwrap();
    let recorder = enhanced_recorder(&path);
    let plan = clocked::select_pin(&recorder.options, |pin| {
        Ok(recording::storage::open_recording_source(pin).unwrap().0)
    })
    .unwrap();
    assert_eq!(
        WindowsRecorder::publication_tool(&plan),
        Some(path.as_path())
    );
    assert!(fs::OpenOptions::new().write(true).open(&path).is_err());
    drop(plan);
    fs::remove_file(path).unwrap();
}

#[test]
fn missing_locked_or_mismatched_pin_falls_back_only_for_the_saved_option() {
    use std::os::windows::fs::OpenOptionsExt;
    let folder = RecordingTestFolder::new();
    let path = folder.path().join("ffmpeg.exe");
    let check = || {
        let mut recorder = enhanced_recorder(&path);
        let select = |recorder: &WindowsRecorder| {
            clocked::select_pin(&recorder.options, ffmpeg::verify_clocked_binary)
        };
        let writer = select(&recorder).unwrap();
        assert_eq!(
            writer.visible_warning(),
            Some("Enhanced recording is unavailable. Using the previous recorder.")
        );
        assert_eq!(writer.clocked_binary(), None);
        assert_eq!(recorder.options.requested, Transport::Direct);
        recorder.options.clocked = true;
        recorder.options.binary = path.clone();
        recorder.options.enhanced_binary = None;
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
