use super::*;

#[test]
#[ignore = "requires an interactive single NVIDIA or AMD SDR desktop and bundled FFmpeg"]
fn owned_window_capture() {
    let (_tx, stop) = mpsc::channel(1);
    let binary = Path::new(env!("CARGO_MANIFEST_DIR")).join(FFMPEG_RESOURCE_PATH);
    for rate in [30, 60] {
        let mut report = Report::new(Options::parse("auto", "high", rate).unwrap());
        let start = Instant::now();
        let folder = crate::recording::tests::RecordingTestFolder::new();
        let workspace = Workspace::create(folder.path()).unwrap();
        report.reason = run(&binary, &workspace, &stop, start + TIMEOUT, &mut report);
        drop(workspace);
        assert_eq!(workspace::remove(folder.path()).unwrap(), Cleanup::Clear);
        report.duration_ms = start.elapsed().as_millis() as u64;
        println!("{}", serde_json::to_string(&report).unwrap());
        assert_eq!(report.reason, Reason::Passed);
        assert_eq!(report.path, CapturePath::Direct);
        let expected = match report.vendor {
            "amd" => "h264_amf",
            "nvidia" => "h264_nvenc",
            vendor => panic!("unexpected Direct adapter: {vendor}"),
        };
        assert_eq!(report.encoder, EncoderEvidence::Confirmed(expected));
    }
}

fn report() -> Report {
    Report::new(Options::parse("h264_amf", "high", 60).unwrap())
}

#[test]
fn failed_attempts_trace_only_the_step_category_and_retry_policy() {
    use tracing_subscriber::fmt::MakeWriter;

    static LOG: std::sync::Mutex<Vec<u8>> = std::sync::Mutex::new(Vec::new());
    let subscriber = tracing_subscriber::fmt()
        .without_time()
        .with_ansi(false)
        .with_target(false)
        .with_level(false)
        .with_writer(|| LOG.make_writer())
        .finish();
    let mut finding = report();
    tracing::subscriber::with_default(subscriber, || {
        let denied = Failure::classify(r"access denied: C:\private\clip.mp4");
        assert_eq!(
            failed_attempt("probe", denied, &finding),
            Some(Reason::Capture)
        );
        for cause in [Failure::Device, Failure::Encoder, Failure::Size] {
            assert_eq!(failed_attempt("probe", cause, &finding), None);
        }
        finding.path = CapturePath::Unknown;
        finding.encoder = EncoderEvidence::Unknown;
        let audio = Failure::classify("error opening audio: private pipe");
        assert_eq!(
            failed_attempt("capture", audio, &finding),
            Some(Reason::Unknown)
        );
        assert_eq!(
            failed_attempt("capture", Failure::Timeout, &finding),
            Some(Reason::Timeout)
        );
    });
    let lines = String::from_utf8(std::mem::take(&mut *LOG.lock().unwrap())).unwrap();
    assert_eq!(lines.lines().count(), 6);
    assert!(lines.contains(r#"step="probe" cause=Access retryable=false"#));
    assert!(lines.contains(r#"step="probe" cause=Device retryable=true"#));
    assert!(lines.contains(r#"step="capture" cause=Audio retryable=false"#));
    assert!(!lines.contains("private"));
}

#[test]
fn lost_worker_result_reports_unknown_instead_of_no_encoder() {
    let worker = tauri::async_runtime::spawn_blocking(|| panic!("lost test worker"));
    let result = tauri::async_runtime::block_on(worker);
    assert!(result.is_err());
    let report = Report::from_worker(result, report().requested).unwrap();
    let mut state = DiagnosticState::default();
    state.begin("run".into()).unwrap();
    assert!(matches!(
        state.finish("id".into(), report),
        Terminal::Report {
            path: CapturePath::Unknown,
            encoder: EncoderEvidence::Unknown,
            frame_rate: None,
            reason: Reason::Unknown,
            ..
        }
    ));
}

#[test]
fn only_confirmed_encoders_show_the_known_test_rate_even_without_a_path() {
    for (path, encoder, rate, expected) in [
        (
            CapturePath::Unknown,
            EncoderEvidence::Confirmed("h264_amf"),
            30,
            Some(30),
        ),
        (
            CapturePath::Unknown,
            EncoderEvidence::Confirmed("h264_nvenc"),
            60,
            Some(60),
        ),
        (
            CapturePath::Unknown,
            EncoderEvidence::Confirmed("libx264"),
            30,
            Some(30),
        ),
        (
            CapturePath::Standard,
            EncoderEvidence::Confirmed("h264_qsv"),
            60,
            Some(60),
        ),
        (CapturePath::Direct, EncoderEvidence::Unknown, 60, None),
        (CapturePath::Standard, EncoderEvidence::None, 30, None),
        (
            CapturePath::Standard,
            EncoderEvidence::Confirmed("libx264"),
            0,
            None,
        ),
    ] {
        let mut state = DiagnosticState::default();
        state.begin("run".into()).unwrap();
        let mut finding = report();
        finding.path = path;
        finding.encoder = encoder;
        finding.requested.frame_rate = rate;
        finding.reason = Reason::Timeout;
        let Terminal::Report {
            frame_rate,
            path: actual_path,
            reason,
            ..
        } = state.finish("id".into(), finding)
        else {
            panic!("missing report");
        };
        assert_eq!(
            (frame_rate, actual_path, reason),
            (expected, path, Reason::Timeout)
        );
    }
}

#[test]
fn early_cancel_and_repeated_late_cancel_are_scoped_to_the_nonce() {
    let mut state = DiagnosticState::default();
    state.cancel("first".into());
    state.cancel("older".into());
    assert!(state.begin("first".into()).unwrap().is_none());
    let (stop, _done) = state.begin("second".into()).unwrap().unwrap();
    assert!(state.begin("third".into()).is_err());
    state.cancel("first".into());
    assert!(!cancelled(&stop));
    for _ in 0..2 {
        state.cancel("second".into());
    }
    assert!(cancelled(&stop));
    assert!(state.begin("third".into()).is_err());
    assert!(matches!(
        state.finish("unused".into(), report()),
        Terminal::Canceled
    ));
    assert!(state.latest.is_none());
}

#[test]
fn immutable_report_survives_late_cancel_but_not_a_new_attempt_or_release() {
    let mut state = DiagnosticState::default();
    state.begin("first".into()).unwrap();
    let result = state.finish("opaque".into(), report());
    state.cancel("first".into());
    state.release("stale");
    assert_eq!(
        serde_json::to_value(result).unwrap(),
        serde_json::json!({
            "status":"report", "reportId":"opaque", "reason":"capture", "path":"none", "encoder":"none", "frameRate":null
        })
    );
    assert!(state.begin_export("stale").is_none());
    let bytes = state.begin_export("opaque").unwrap().0;
    assert!(state.begin_export("opaque").is_none());
    assert!(state.begin("second".into()).is_err());
    state.export_cleanup = None;
    assert_eq!(bytes, state.begin_export("opaque").unwrap().0);
    state.export_cleanup = None;
    state.begin("second".into()).unwrap();
    assert!(state.begin_export("opaque").is_none());
    state.finish("replacement".into(), report());
    state.release("replacement");
    assert!(state.latest.is_none());
}

#[test]
fn unknown_cleanup_refuses_admission_without_claiming_a_deletion_failure() {
    let mut state = DiagnosticState::default();
    state.begin("first".into()).unwrap();
    state.finish("opaque".into(), report());
    state.cleanup = Cleanup::Checking;
    assert!(state.cleanup.pending().is_err());
    assert!(state.begin("second".into()).is_err());
    assert!(state.begin_export("opaque").is_none());
    state.cleanup = Cleanup::Clear;
    assert!(state.begin_export("opaque").is_some());
}

#[test]
fn export_schema_rejects_personal_inputs_and_omits_handles_and_paths() {
    for options in [
        ("amf desktop", "high", 30),
        ("auto", "private", 30),
        ("auto", "low", 120),
    ] {
        assert!(Options::parse(options.0, options.1, options.2).is_none());
    }
    let mut state = DiagnosticState::default();
    state.begin("personal-window-title".into()).unwrap();
    state.finish("private-id".into(), report());
    let bytes = state.begin_export("private-id").unwrap().0;
    let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    let mut keys: Vec<_> = json
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort();
    assert_eq!(
        keys,
        [
            "adapterCount",
            "appVersion",
            "checks",
            "durationMs",
            "encoder",
            "path",
            "reason",
            "requested",
            "schemaVersion",
            "sdrEligible",
            "vendor"
        ]
    );
    assert_eq!(
        json["requested"],
        serde_json::json!({"videoEncoderPreference":"h264_amf", "videoQuality":"high", "frameRate":60})
    );
    assert!(json["checks"]
        .as_object()
        .unwrap()
        .values()
        .all(|value| !value.is_string() && !value.is_object()));
    let text = String::from_utf8(bytes).unwrap();
    for secret in [
        "private-id",
        "personal-window-title",
        "hwnd",
        "ffmpeg",
        "http",
        "\\",
        "luid",
        "driver",
    ] {
        assert!(!text.contains(secret));
    }
}

fn report_root(folder: &crate::recording::tests::RecordingTestFolder) -> std::path::PathBuf {
    // TEMP can be an alias, which export deliberately rejects as a redirected destination.
    folder.path().canonicalize().unwrap()
}

fn approve(path: &Path) -> export::Destination {
    export::Destination::authorize(path, || Ok(true))
        .unwrap()
        .unwrap()
}

#[test]
fn swapped_parent_refuses_report_bytes_and_leaves_both_directories_empty() {
    use std::fs;
    let folder = crate::recording::tests::RecordingTestFolder::new();
    let parent = report_root(&folder).join("approved");
    let moved = folder.path().join("moved");
    fs::create_dir(&parent).unwrap();
    let destination = approve(&parent.join("test.json"));
    fs::rename(&parent, &moved).unwrap();
    fs::create_dir(&parent).unwrap();
    let error = destination
        .write(|_| panic!("wrote into a replacement directory"))
        .unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
    for directory in [parent, moved] {
        assert_eq!(fs::read_dir(directory).unwrap().count(), 0);
    }
}

#[test]
fn parent_stays_pinned_until_publication_and_partial_cleanup() {
    use std::{
        fs,
        io::{self, Write},
    };
    let folder = crate::recording::tests::RecordingTestFolder::new();
    let parent = report_root(&folder).join("approved");
    let moved = folder.path().join("moved");
    fs::create_dir(&parent).unwrap();
    let error = approve(&parent.join("test.json"))
        .write(|file| {
            file.write_all(b"partial")?;
            assert!(fs::rename(&parent, &moved).is_err());
            Err(io::Error::other("interrupted"))
        })
        .unwrap_err();
    assert_eq!(error.to_string(), "interrupted");
    assert_eq!(fs::read_dir(&parent).unwrap().count(), 0);
    fs::rename(&parent, &moved).unwrap();
}

#[test]
fn a_competing_new_report_is_never_replaced_or_left_with_a_partial_neighbor() {
    use std::{fs, io::Write};
    let folder = crate::recording::tests::RecordingTestFolder::new();
    let path = report_root(&folder).join("test.json");
    let destination = export::Destination::authorize(&path, || panic!("new file"))
        .unwrap()
        .unwrap();
    assert!(destination
        .write(|file| {
            file.write_all(b"report")?;
            fs::write(&path, b"competitor")
        })
        .is_err());
    assert_eq!(fs::read(&path).unwrap(), b"competitor");
    assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 1);
}

#[test]
fn confirmation_is_bound_to_the_file_before_the_prompt_and_not_just_its_path() {
    use std::{fs, io::Write};
    let folder = crate::recording::tests::RecordingTestFolder::new();
    let path = report_root(&folder).join("test.json");
    fs::write(&path, b"original").unwrap();
    assert!(export::Destination::authorize(&path, || Ok(false))
        .unwrap()
        .is_none());
    let moved = folder.path().join("moved.json");
    let destination = export::Destination::authorize(&path, || {
        fs::rename(&path, &moved)?;
        fs::write(&path, b"replaced")?;
        Ok(true)
    })
    .unwrap()
    .unwrap();
    assert!(destination.write(|file| file.write_all(b"report")).is_err());
    assert_eq!(fs::read(&moved).unwrap(), b"original");
    assert_eq!(fs::read(&path).unwrap(), b"replaced");
    let destination = approve(&path);
    fs::write(&path, b"new content").unwrap();
    assert!(destination.write(|file| file.write_all(b"report")).is_err());
    assert_eq!(fs::read(&path).unwrap(), b"new content");
    let destination = approve(&path);
    fs::remove_file(&path).unwrap();
    assert!(destination.write(|file| file.write_all(b"report")).is_err());
    assert!(!path.exists());
    assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 1);
}

#[test]
fn replacing_an_approved_file_before_publication_never_authorizes_the_new_file() {
    use std::{fs, io::Write};
    let folder = crate::recording::tests::RecordingTestFolder::new();
    let path = report_root(&folder).join("test.json");
    fs::write(&path, b"original").unwrap();
    let destination = approve(&path);
    let replacement = folder.path().join("replacement.json");
    fs::write(&replacement, b"unrelated").unwrap();
    fs::rename(&replacement, &path).unwrap();
    assert!(destination.write(|file| file.write_all(b"report")).is_err());
    assert_eq!(fs::read(&path).unwrap(), b"unrelated");
    assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 1);
}

#[test]
fn interrupted_new_write_removes_the_partial_file() {
    use std::{
        fs,
        io::{self, Write},
    };
    let folder = crate::recording::tests::RecordingTestFolder::new();
    let path = report_root(&folder).join("test.json");
    let error = approve(&path)
        .write(|file| {
            file.write_all(b"partial")?;
            Err(io::Error::other("interrupted"))
        })
        .unwrap_err();
    assert_eq!(error.to_string(), "interrupted");
    assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 0);
}

#[test]
fn unsupported_transactions_never_fall_back_to_replacing_an_approved_file() {
    use std::{fs, io};
    use windows_sys::Win32::Foundation::ERROR_NOT_SUPPORTED;
    let folder = crate::recording::tests::RecordingTestFolder::new();
    let path = report_root(&folder).join("test.json");
    fs::write(&path, b"original").unwrap();
    let error = approve(&path)
        .write_with_transaction(
            |_| Err(io::Error::from_raw_os_error(ERROR_NOT_SUPPORTED as i32)),
            |_| panic!("unsupported volumes cannot authorize writes"),
        )
        .unwrap_err();
    assert_eq!(error.raw_os_error(), Some(ERROR_NOT_SUPPORTED as i32));
    assert_eq!(fs::read(&path).unwrap(), b"original");
    assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 1);
}

#[test]
fn supported_transactions_roll_back_partial_bytes_and_commit_complete_replacements() {
    use std::{
        fs,
        io::{self, Write},
    };
    use windows_sys::Win32::Foundation::{
        ERROR_INVALID_FUNCTION, ERROR_NOT_SUPPORTED, ERROR_RM_NOT_ACTIVE,
        ERROR_TRANSACTIONAL_OPEN_NOT_ALLOWED, ERROR_VOLUME_NOT_SUPPORTED,
    };
    let folder = crate::recording::tests::RecordingTestFolder::new();
    let path = report_root(&folder).join("test.json");
    fs::write(&path, b"original").unwrap();
    // Probe the actual volume rather than assuming every temp directory supports TxF.
    if let Err(error) = export::open_transaction(&path) {
        assert!(
            matches!(
                error.raw_os_error().map(|code| code as u32),
                Some(
                    ERROR_INVALID_FUNCTION
                        | ERROR_NOT_SUPPORTED
                        | ERROR_RM_NOT_ACTIVE
                        | ERROR_TRANSACTIONAL_OPEN_NOT_ALLOWED
                        | ERROR_VOLUME_NOT_SUPPORTED
                )
            ),
            "unexpected transaction error: {error}"
        );
        assert!(approve(&path).write(|_| panic!("unavailable TxF")).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"original");
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 1);
        eprintln!("Skipping TxF rollback and commit checks on this volume: {error}");
        return;
    }
    let error = approve(&path)
        .write(|file| {
            file.write_all(b"partial")?;
            Err(io::Error::other("interrupted"))
        })
        .unwrap_err();
    assert_eq!(error.to_string(), "interrupted");
    assert_eq!(fs::read(&path).unwrap(), b"original");
    approve(&path)
        .write(|file| file.write_all(b"saved"))
        .unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"saved");
    assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 1);
}

#[test]
fn denied_report_replacement_keeps_the_original_and_removes_partial_output() {
    use std::{fs, io::Write, os::windows::fs::OpenOptionsExt};
    let folder = crate::recording::tests::RecordingTestFolder::new();
    let destination = report_root(&folder).join("test.json");
    approve(&destination)
        .write(|file| file.write_all(b"original"))
        .unwrap();
    let lock = fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(&destination)
        .unwrap();
    assert!(approve(&destination)
        .write(|file| file.write_all(b"partial"))
        .is_err());
    drop(lock);
    assert_eq!(fs::read(&destination).unwrap(), b"original");
    assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 1);
    for path in [
        destination.with_file_name("bad.mp4"),
        destination.with_file_name("test.json:other.json"),
        std::path::PathBuf::from(r"\\remote\not-local\test.json"),
    ] {
        assert!(export::Destination::authorize(&path, || Ok(true)).is_err());
    }
    fs::hard_link(&destination, folder.path().join("other.json")).unwrap();
    assert!(export::Destination::authorize(&destination, || Ok(true)).is_err());
}

#[test]
fn recording_reserves_the_gate_and_waits_for_cleanup_without_losing_the_start() {
    use super::super::{
        start,
        tests::{request, Script},
    };
    use crate::recording::{self, tests::RecordingTestFolder};
    for unattended in [true, false] {
        let folder = RecordingTestFolder::new();
        let state = SharedRecordingState::default();
        let (stop, done) = state
            .blocking_write()
            .diagnostics
            .begin("gpu".into())
            .unwrap()
            .unwrap();
        let mut req = request(&folder);
        req.unattended = unattended;
        let pending = tauri::async_runtime::spawn(start(
            state.clone(),
            req,
            Script::Capture,
            Default::default(),
            |_| {},
        ));
        let deadline = Instant::now() + Duration::from_secs(3);
        while !cancelled(&stop) {
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
        let mut gate = state.blocking_write();
        assert!(recording::ensure_recording_can_start(&gate).is_err());
        assert!(gate.completion.is_some() && gate.stop_tx.is_some() && !gate.is_recording);
        assert!(matches!(
            gate.diagnostics.finish("discard".into(), report()),
            Terminal::Canceled
        ));
        drop(gate);
        done.send_replace(true);
        tauri::async_runtime::block_on(async {
            pending.await.unwrap().unwrap();
            let recording::RecordingOnQuit::Capturing(completion) =
                recording::prepare_for_window_quit(&state).await
            else {
                panic!("recording never started")
            };
            recording::save_before_window_quit(&state, completion)
                .await
                .unwrap();
        });
    }
}

#[test]
fn quit_blocks_new_runs_until_cleanup_and_expired_tests_do_not_open_a_target() {
    use crate::recording;
    let state = SharedRecordingState::default();
    let (stop, done) = state
        .blocking_write()
        .diagnostics
        .begin("gpu".into())
        .unwrap()
        .unwrap();
    let folder = crate::recording::tests::RecordingTestFolder::new();
    let workspace = Workspace::create(folder.path()).unwrap();
    let mut expired = report();
    assert_eq!(
        run(
            Path::new("missing"),
            &workspace,
            &stop,
            Instant::now(),
            &mut expired
        ),
        Reason::Timeout
    );
    assert_eq!(expired.path, CapturePath::None);
    assert_eq!(expired.encoder, EncoderEvidence::None);
    let closing = state.clone();
    let quit =
        tauri::async_runtime::spawn(
            async move { recording::prepare_for_window_quit(&closing).await },
        );
    let deadline = Instant::now() + Duration::from_secs(3);
    while !cancelled(&stop) {
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
    assert!(state.blocking_read().starts_blocked_for_quit);
    state
        .blocking_write()
        .diagnostics
        .finish("discard".into(), expired);
    done.send_replace(true);
    assert!(matches!(
        tauri::async_runtime::block_on(quit).unwrap(),
        recording::RecordingOnQuit::Idle
    ));
}

#[test]
#[ignore = "requires an interactive desktop and bundled FFmpeg"]
fn owned_standard_window_reports_measured_sync_without_assuming_a_pass() {
    let (_tx, stop) = mpsc::channel(1);
    let binary = Path::new(env!("CARGO_MANIFEST_DIR")).join(FFMPEG_RESOURCE_PATH);
    let folder = crate::recording::tests::RecordingTestFolder::new();
    let target = fixture::Target::open().unwrap();
    let workspace = Workspace::create(folder.path()).unwrap();
    let output = workspace.path.clone();
    let config = SegmentConfig {
        ffmpeg_binary_path: &binary,
        runtime_capture_mode: RuntimeCaptureMode::Window,
        clocked: false,
        wgc_4x: false,
        output_path: &output,
        video_quality: "high",
        transport: Transport::Baseline,
        output_frame_rate: 30,
        bitrate: 8_000_000,
        audio_capture_mode: None,
        enable_diagnostics: false,
        video_encoder: "libx264",
        capture_width: WIDTH,
        capture_height: HEIGHT,
    };
    let deadline = Instant::now() + TIMEOUT;
    let mut report = Report::new(Options::parse("auto", "high", 30).unwrap());
    let start = Instant::now();
    probe::verify_generated(
        &config,
        &|| cancelled(&stop),
        deadline,
        Some(workspace.output().unwrap()),
    )
    .unwrap();
    report.checks.probe_ms = start.elapsed().as_millis() as u64;
    let capture = Instant::now();
    fixture::record(
        &config,
        workspace.output().unwrap(),
        &target,
        &stop,
        deadline,
        &mut report,
    )
    .unwrap();
    report.checks.capture_ms = capture.elapsed().as_millis() as u64;
    let decode = Instant::now();
    report.reason = media::verify(&config, &stop, deadline, &mut report);
    report.checks.decode_ms = Some(decode.elapsed().as_millis() as u64);
    report.duration_ms = start.elapsed().as_millis() as u64;
    println!("{}", serde_json::to_string(&report).unwrap());
    drop(workspace);
    assert_eq!(workspace::remove(folder.path()).unwrap(), Cleanup::Clear);
    assert_eq!(report.path, CapturePath::Standard);
    assert_eq!(report.encoder, EncoderEvidence::Confirmed("libx264"));
    // B-frame reordering can leave a real offset in the fragmented file. The
    // standard path must report that finding, not merely a successful decode.
    let [first, second] = report.checks.sync_offset_ms.expect("missing decoded cues");
    let flashes = report.checks.flash_marker_offset_ms.unwrap();
    let clicks = report.checks.click_marker_offset_ms.unwrap();
    let checks = serde_json::to_value(&report.checks).unwrap();
    let decoded = checks["firstRestoredFrameMs"].as_u64().unwrap();
    let restored = checks["restoredMs"].as_u64().unwrap();
    let timely = decoded.abs_diff(restored) < 100;
    assert_eq!(checks["restoreToleranceMs"], 100);
    assert_eq!(checks["restoredOutput"], timely);
    let expected = if !timely {
        Reason::Restore
    } else if first.abs() >= 50.0 || flashes[0].abs() >= 50.0 || clicks[0].abs() >= 50.0 {
        Reason::Sync
    } else if second.abs() >= 50.0 {
        Reason::SyncAfterRestore
    } else if flashes[1].abs() >= 50.0 || clicks[1].abs() >= 50.0 {
        Reason::Sync
    } else {
        Reason::Passed
    };
    assert_eq!(report.reason, expected);
}

#[test]
#[ignore = "requires an interactive desktop and bundled FFmpeg"]
fn owned_window_cleanup_after_cancel_and_deadline() {
    use windows_sys::Win32::UI::WindowsAndMessaging::IsWindow;
    let binary = Path::new(env!("CARGO_MANIFEST_DIR")).join(FFMPEG_RESOURCE_PATH);
    for cancel in [true, false] {
        let folder = crate::recording::tests::RecordingTestFolder::new();
        let workspace = Workspace::create(folder.path()).unwrap();
        let mut report = report();
        let target = fixture::Target::open().unwrap();
        let hwnd = target.hwnd();
        let output = workspace.path.clone();
        let config = SegmentConfig {
            ffmpeg_binary_path: &binary,
            runtime_capture_mode: RuntimeCaptureMode::Window,
            clocked: false,
            wgc_4x: false,
            output_path: &output,
            video_quality: "high",
            transport: Transport::Baseline,
            output_frame_rate: 30,
            bitrate: 8_000_000,
            audio_capture_mode: None,
            enable_diagnostics: false,
            video_encoder: "libx264",
            capture_width: WIDTH,
            capture_height: HEIGHT,
        };
        let (tx, stop) = mpsc::channel(1);
        let start = Instant::now();
        let timer = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(1));
            if cancel {
                tx.blocking_send(()).unwrap();
            }
            tx
        });
        let deadline = start
            + if cancel {
                TIMEOUT
            } else {
                Duration::from_secs(1)
            };
        let result = fixture::record(
            &config,
            workspace.output().unwrap(),
            &target,
            &stop,
            deadline,
            &mut report,
        );
        let _sender = timer.join().unwrap();
        assert_eq!(
            result,
            Err(if cancel {
                Failure::Cancelled
            } else {
                Failure::Timeout
            })
        );
        // The owned writer launched. Stopping before progress cannot prove that
        // the encoder never ran, even if the child left no usable media.
        assert_ne!(report.encoder, EncoderEvidence::None);
        if report.checks.encoded_frames.unwrap_or(0) == 0 {
            assert_eq!(report.encoder, EncoderEvidence::Unknown);
            assert_eq!(report.path, CapturePath::Unknown);
        }
        drop(target);
        assert_eq!(unsafe { IsWindow(hwnd as _) }, 0);
        drop(workspace);
        assert_eq!(workspace::remove(folder.path()).unwrap(), Cleanup::Clear);
        assert!(!output.exists());
        assert!(start.elapsed() < Duration::from_secs(5));
    }
}

#[test]
fn a_panicking_export_worker_releases_the_same_report_for_retry() {
    use export::{run_export, Export};
    let state = SharedRecordingState::default();
    let expected = serde_json::to_vec_pretty(&report()).unwrap();
    let mut gate = state.blocking_write();
    gate.diagnostics.begin("test".into()).unwrap();
    gate.diagnostics.finish("opaque".into(), report());
    drop(gate);
    tauri::async_runtime::block_on(async {
        let result = run_export(state.clone(), "opaque", |_| panic!("worker failed")).await;
        assert!(matches!(result, Export::Failed));
        for (outcome, wire) in [
            (Export::Failed, "failed"),
            (Export::Canceled, "canceled"),
            (Export::Saved, "saved"),
        ] {
            let bytes = expected.clone();
            let result = run_export(state.clone(), "opaque", move |report| {
                assert_eq!(report, bytes);
                outcome
            })
            .await;
            assert_eq!(serde_json::to_value(result).unwrap(), wire);
            assert!(state.read().await.diagnostics.export_cleanup.is_none());
        }
        state
            .write()
            .await
            .diagnostics
            .begin("next".into())
            .unwrap();
    });
}

#[test]
fn quit_waits_for_a_panicking_export_even_if_the_caller_disappears() {
    use crate::recording::{self, RecordingOnQuit};
    let state = SharedRecordingState::default();
    let mut gate = state.blocking_write();
    gate.diagnostics.begin("test".into()).unwrap();
    gate.diagnostics.finish("opaque".into(), report());
    drop(gate);
    let (started, running) = std::sync::mpsc::channel();
    let (release, blocked) = std::sync::mpsc::channel();
    let limit = Duration::from_secs(3);
    let caller =
        tauri::async_runtime::spawn(export::run_export(state.clone(), "opaque", move |_| {
            started.send(()).unwrap();
            blocked.recv_timeout(limit).unwrap();
            panic!("worker failed during quit");
        }));
    running.recv_timeout(limit).unwrap();
    caller.abort();
    assert!(tauri::async_runtime::block_on(caller).is_err());
    let mut gate = state.blocking_write();
    assert!(gate.diagnostics.begin_export("opaque").is_none());
    assert!(gate.diagnostics.begin("next".into()).is_err());
    let cleanup = gate.diagnostics.export_cleanup.clone().unwrap();
    gate.diagnostics.release("opaque");
    drop(gate);
    tauri::async_runtime::block_on(async {
        let mut quit = std::pin::pin!(recording::prepare_for_window_quit(&state));
        assert!(tokio::time::timeout(Duration::from_millis(20), &mut quit)
            .await
            .is_err());
        assert!(state.read().await.starts_blocked_for_quit);
        assert!(!*cleanup.borrow());
        release.send(()).unwrap();
        assert!(matches!(
            tokio::time::timeout(limit, quit).await.unwrap(),
            RecordingOnQuit::Idle
        ));
        assert!(*cleanup.borrow());
        assert!(state.read().await.diagnostics.export_cleanup.is_none());
    });
}

#[test]
fn quit_keeps_a_failed_save_that_finishes_while_export_is_pending() {
    use crate::recording::{self, RecordingOnQuit, RecordingSaveError};
    let state = SharedRecordingState::default();
    let mut gate = state.blocking_write();
    gate.diagnostics.begin("test".into()).unwrap();
    gate.diagnostics.finish("opaque".into(), report());
    let (_, exported) = gate.diagnostics.begin_export("opaque").unwrap();
    gate.diagnostics.release("opaque");
    let (completed, completion) = watch::channel(None);
    gate.is_recording = true;
    gate.completion = Some(completion);
    drop(gate);
    let closing = state.clone();
    let quit =
        tauri::async_runtime::spawn(
            async move { recording::prepare_for_window_quit(&closing).await },
        );
    let deadline = Instant::now() + Duration::from_secs(3);
    while !state.blocking_read().starts_blocked_for_quit {
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
    let mut gate = state.blocking_write();
    gate.is_recording = false;
    gate.completion = None;
    completed.send_replace(Some(Err(RecordingSaveError::Partial)));
    gate.diagnostics.export_cleanup = None;
    exported.send_replace(true);
    drop(gate);
    tauri::async_runtime::block_on(async {
        let RecordingOnQuit::Saving(completion) = quit.await.unwrap() else {
            panic!("quit lost the recording result")
        };
        assert_eq!(
            recording::save_before_window_quit(&state, completion).await,
            Err(RecordingSaveError::Partial)
        );
    });
}

#[test]
fn denied_deletion_defers_the_original_terminal_but_not_real_starts() {
    use super::super::{
        start,
        tests::{request, Script},
    };
    use crate::recording::{self, ensure_recording_can_start, tests::RecordingTestFolder};
    use std::{fs, os::windows::fs::OpenOptionsExt};
    use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};
    for cancel in [true, false] {
        let folder = RecordingTestFolder::new();
        let state = SharedRecordingState::default();
        let mut gate = state.blocking_write();
        let (_stop, done) = gate.diagnostics.begin("run".into()).unwrap().unwrap();
        let workspace = Workspace::create(folder.path()).unwrap();
        let path = workspace.path.clone();
        let lock = fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .open(&path)
            .unwrap();
        let release = if cancel {
            gate.diagnostics.preempt()
        } else {
            None
        };
        drop(gate);
        drop(workspace);
        let result = tauri::async_runtime::spawn(complete(
            state.clone(),
            folder.path().to_owned(),
            "id".into(),
            report(),
            done,
        ));
        let deadline = Instant::now() + Duration::from_secs(3);
        while state.blocking_read().diagnostics.cleanup.pending() != Ok(true) {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(10));
        }
        std::thread::sleep(Duration::from_millis(350));
        let mut gate = state.blocking_write();
        assert!(path.exists());
        assert!(release.is_none_or(|rx| *rx.borrow()));
        assert!(ensure_recording_can_start(&gate).is_ok());
        assert!(gate.diagnostics.preempt().is_none());
        assert!(gate.diagnostics.begin("another".into()).is_err());
        assert!(gate.diagnostics.begin_export("id").is_none());
        drop(gate);
        let library = RecordingTestFolder::new();
        tauri::async_runtime::block_on(async {
            let mut req = request(&library);
            req.unattended = cancel;
            tokio::time::timeout(
                Duration::from_secs(3),
                start(
                    state.clone(),
                    req,
                    Script::Capture,
                    Default::default(),
                    |_| {},
                ),
            )
            .await
            .unwrap()
            .unwrap();
            let recording::RecordingOnQuit::Capturing(completion) =
                recording::prepare_for_window_quit(&state).await
            else {
                panic!("cleanup blocked a recording")
            };
            recording::save_before_window_quit(&state, completion)
                .await
                .unwrap();
            recording::cancel_window_quit(&state).await;
            assert_eq!(state.read().await.diagnostics.cleanup.pending(), Ok(true));
        });
        drop(lock);
        let terminal = tauri::async_runtime::block_on(async {
            tokio::time::timeout(Duration::from_secs(4), result)
                .await
                .unwrap()
                .unwrap()
        });
        assert_eq!(matches!(terminal, Terminal::Canceled), cancel);
        assert!(!path.exists());
        let mut gate = state.blocking_write();
        assert_eq!(gate.diagnostics.cleanup.pending(), Ok(false));
        assert_eq!(gate.diagnostics.begin_export("id").is_some(), !cancel);
    }
}
