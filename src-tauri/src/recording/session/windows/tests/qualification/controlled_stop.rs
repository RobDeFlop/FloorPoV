//! Exercise the application recorder with generated PCM and a synthetic window only.
use super::*;
use clocked::{finish_tracks, pcm_blocks, write_pcm, Fault, Injection};
use std::sync::mpsc;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    IsIconic, ShowWindowAsync, SW_MINIMIZE, SW_RESTORE,
};

#[test]
fn cutoff_inside_a_queued_block_keeps_the_preceding_samples() {
    let (tx, blocks) = mpsc::channel();
    let state = SharedRecordingState::default();
    let start = Instant::now();
    for value in 1..=3 {
        tx.send(vec![value; 3840]).unwrap();
    }
    drop(tx);
    state
        .blocking_read()
        .cutoff
        .set(start + Duration::from_millis(45))
        .unwrap();
    let mut pcm = Vec::new();
    write_pcm(&mut pcm, blocks, &media_clock(&state), start, None).unwrap();
    assert_eq!(pcm, [vec![1; 3840], vec![2; 3840], vec![3; 960]].concat());
}

#[test]
fn missing_tail_is_not_padded_or_reported_as_complete() {
    let (tx, blocks) = mpsc::channel();
    let state = SharedRecordingState::default();
    let start = Instant::now();
    tx.send(vec![1; 3840]).unwrap();
    drop(tx);
    state
        .blocking_read()
        .cutoff
        .set(start + Duration::from_millis(45))
        .unwrap();
    let mut pcm = Vec::new();
    assert!(write_pcm(&mut pcm, blocks, &media_clock(&state), start, None).is_err());
    assert_eq!(pcm.len(), 3840);
}

#[test]
fn a_stalled_source_cannot_wait_forever_for_the_last_block() {
    let (tx, rx) = mpsc::channel();
    let state = SharedRecordingState::default();
    let start = Instant::now();
    state
        .blocking_read()
        .cutoff
        .set(start + Duration::from_millis(45))
        .unwrap();
    let mut pcm = Vec::new();
    let blocks = pcm_blocks(vec![1; 3840], rx);
    assert!(write_pcm(&mut pcm, blocks, &media_clock(&state), start, None).is_err());
    assert_eq!(pcm.len(), 3840);
    assert!(start.elapsed() < Duration::from_secs(2));
    drop(tx);
}

#[test]
#[ignore = "generated libx264 and AAC media, FFmpeg candidate, no desktop required"]
fn clocked_reordered_frames() {
    let folder = RecordingTestFolder::new();
    let binary = qualification_binary();
    let video = folder.path().join("ordered.mp4");
    let reordered = folder.path().join("reordered.mp4");
    for (path, b_frames) in [(&reordered, "3"), (&video, "0")] {
        assert!(Command::new(&binary)
            .args([
                "-nostdin",
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=s=160x90:r=30",
                "-frames:v",
                "90",
                "-c:v",
                "libx264",
                "-bf",
                b_frames,
                "-x264-params",
                "b-adapt=0"
            ])
            .arg(path)
            .status()
            .unwrap()
            .success());
    }
    // The full reordered stream has exactly 90 packets, but a prefix could contain
    // later reference pictures. Reject it even if the total duration looks right.
    assert!(recording::packets::verify_clocked(&binary, &reordered, 90, 30, None).is_err());
    recording::packets::verify_clocked(&binary, &video, 90, 30, None).unwrap();
    let decoded = |path: &Path| {
        let raw = samples(
            &binary,
            path,
            &[
                "-map",
                "0:v:0",
                "-fps_mode",
                "passthrough",
                "-f",
                "framecrc",
            ],
        );
        String::from_utf8(raw)
            .unwrap()
            .lines()
            .filter(|line| line.starts_with("0,"))
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    let original = decoded(&video);
    assert_eq!(original.len(), 90);
    let audio_hash = |path: &Path| {
        samples(
            &binary,
            path,
            &["-map", "0:a:0", "-c:a", "copy", "-f", "hash"],
        )
    };
    for frames in 60..=65 {
        let audio = folder.path().join(format!("{frames}.m4a"));
        let duration = frames as f64 / 30.0 + 0.009;
        assert!(Command::new(&binary)
            .args([
                "-nostdin",
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "anullsrc=r=48000:cl=stereo",
                "-t",
                &duration.to_string(),
                "-c:a",
                "aac"
            ])
            .arg(&audio)
            .status()
            .unwrap()
            .success());
        let cut = finish_tracks(&binary, video.clone(), Some(audio.clone()), 90, frames).unwrap();
        recording::packets::verify_clocked(
            &binary,
            &cut,
            frames,
            30,
            Some(Duration::from_secs_f64(duration)),
        )
        .unwrap();
        assert_eq!(decoded(&cut), original[..frames as usize]);
        assert_eq!(
            audio_hash(&audio),
            audio_hash(&cut),
            "cut lost AAC data at frame {frames}"
        );
        fs::remove_file(cut).unwrap();
    }
}

fn interrupted(failure: Fault) {
    let folder = RecordingTestFolder::new();
    inject_fault(folder.path(), failure);
}

fn inject_fault(root: &Path, failure: Fault) {
    let _subscriber = tracing_subscriber::fmt().with_ansi(false).try_init();
    let job = RecorderJob::new();
    let target = target(root, true);
    let hwnd = target.1.hwnd.parse::<usize>().unwrap();
    let binary = qualification_binary();
    let (mut request, mut recorder) =
        setup(root, &target.1, &binary, "libx264", Transport::Baseline, 30);
    recorder.options.clocked = true;
    request.audio = Audio::Pulses;
    let recordings = request.folder.clone();
    let state = SharedRecordingState::default();
    let fault: Injection = recorder.fault.clone();
    if failure == Fault::NoPcm {
        fault.set(failure).unwrap();
    }
    let (events, received) = mpsc::channel();
    let result = tauri::async_runtime::block_on(start(
        state.clone(),
        request,
        recorder,
        binary.clone(),
        move |event| match event {
            Event::Finalized(_) => events.send("published").unwrap(),
            Event::Warning(CLOCKED_MINIMIZED_WARNING) => events.send("minimized").unwrap(),
            Event::Warning(_) | Event::SaveWarning(_) => events.send("warning").unwrap(),
            Event::Stopped => events.send("stopped").unwrap(),
            _ => {}
        },
    ));
    if failure == Fault::NoPcm {
        if result.is_ok() {
            tauri::async_runtime::block_on(stop(&state)).unwrap_err();
        }
        assert!(result.unwrap_err().contains("No PCM arrived"));
        assert!(fs::read_dir(recordings).unwrap().next().is_none());
        assert!(received.try_iter().next().is_none());
        drop(target);
        job.cpu_seconds();
        return;
    }
    let output = result.unwrap();
    let completion = state.blocking_read().completion.clone().unwrap();
    let before = synchronized_marker(&state);
    sleep(Duration::from_millis(500));
    unsafe {
        ShowWindowAsync(hwnd as _, SW_MINIMIZE);
    }
    sleep(Duration::from_secs(3));
    let during = synchronized_marker(&state);
    sleep(Duration::from_millis(1500));
    assert_ne!(unsafe { IsIconic(hwnd as _) }, 0);
    if failure == Fault::ProcessCrash {
        // This unnamed job contains only the sacrificial test worker and its descendants.
        use windows_sys::Win32::System::JobObjects::TerminateJobObject;
        fs::write(
            root.join("checkpoints"),
            serde_json::to_vec(&[before, during]).unwrap(),
        )
        .unwrap();
        unsafe {
            TerminateJobObject(job.0.as_raw_handle(), 86);
        }
        panic!("expected the isolated recorder job to terminate");
    }
    let injected = Instant::now();
    fault.set(failure).unwrap();
    while completion.borrow().is_none() && injected.elapsed() < Duration::from_secs(2) {
        sleep(Duration::from_millis(10));
    }
    let elapsed = injected.elapsed();
    let result = completion.borrow().clone();
    if result.is_none() {
        tauri::async_runtime::block_on(recording::save_before_window_quit(&state, completion))
            .unwrap_err();
    }
    println!(
        "fault={failure:?} shutdown_ms={} result={result:?}",
        elapsed.as_millis()
    );
    assert!(
        elapsed < Duration::from_secs(2),
        "late shutdown after {failure:?}"
    );
    assert_ne!(unsafe { IsIconic(hwnd as _) }, 0);
    drop(target);
    job.cpu_seconds();
    assert!(
        matches!(result, Some(Err(RecordingSaveError::Video(_)))),
        "did not stop after {failure:?}"
    );
    assert_eq!(
        received.try_iter().collect::<Vec<_>>(),
        ["minimized", "stopped", "warning"]
    );
    assert!(!Path::new(&output.output_path).exists());
    verify_recovery(Path::new(&output.output_path), before, during);
}

fn verify_recovery(output: &Path, before: f64, during: f64) {
    use recording::metadata::metadata_sidecar_path;
    let binary = qualification_binary();
    let workspace = fs::read_dir(output.parent().unwrap())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path.is_dir())
        .unwrap();
    let parts = [0, 1].map(|index| segments::build_segment_output_path(&workspace, index));
    let audio = workspace.join("continuous.m4a");
    let video = workspace.join("salvage.mp4");
    let recovered = workspace.join("partial.mp4");
    // Prove that the retained originals can be recovered, without publishing them.
    let intact = segments::publish_segments(&binary, &workspace, &parts, &[], &video, None, true)
        .unwrap()
        .is_complete();
    println!("retained_video_parts_intact={intact}");
    assert!(Command::new(&binary)
        .args(["-nostdin", "-v", "error", "-xerror", "-i"])
        .arg(video)
        .arg("-i")
        .arg(&audio)
        .args([
            "-map",
            "0:v",
            "-map",
            "1:a",
            "-c",
            "copy",
            "-movflags",
            "+faststart"
        ])
        .arg(&recovered)
        .status()
        .unwrap()
        .success());
    assert!(parts.iter().all(|part| part.exists()) && audio.exists());
    fs::copy(
        metadata_sidecar_path(output),
        metadata_sidecar_path(&recovered),
    )
    .unwrap();
    verify_saved_media(&binary, &recovered, &[before, during]);
    let video = timeline(&binary, &recovered);
    let sections = black_sections(&video);
    assert!(!sections[(before * 60.0).round() as usize]);
    assert_eq!(
        sections.get((during * 60.0).round() as usize),
        Some(&true),
        "missing minimized footage in recovery"
    );
    verify_sync(&binary, &recovered, &video, &[before]);
    let (_, clicks) = audio_timeline(&binary, &recovered);
    assert!(clicks.iter().any(|click| (click - during).abs() < 0.05));
    verify_webview(&recovered, &[before, during]);
}

#[test]
#[ignore = "synthetic missing audio, FFmpeg candidate"]
fn clocked_missing_audio() {
    interrupted(Fault::NoPcm);
}

#[test]
#[ignore = "synthetic audio disconnect, FFmpeg candidate"]
fn clocked_disconnect() {
    interrupted(Fault::Disconnect);
}

#[test]
#[ignore = "terminate test AAC child, FFmpeg candidate"]
fn clocked_aac_crash() {
    interrupted(Fault::KillAac);
}

#[test]
#[ignore = "terminate test black writer, FFmpeg candidate"]
fn clocked_video_crash() {
    interrupted(Fault::KillBlack);
}

#[test]
#[ignore = "abrupt exit of a separate synthetic recording process and its FFmpeg children"]
fn clocked_process_crash() {
    const WORKER: &str = "FLOORPOV_TEST_CRASH_WORKER";
    if let Some(root) = std::env::var_os(WORKER) {
        let root = PathBuf::from(root);
        fs::create_dir(&root).unwrap();
        inject_fault(&root, Fault::ProcessCrash);
        panic!("worker returned normally");
    }
    let folder = RecordingTestFolder::new();
    let root = folder.path().join("worker");
    let job = RecorderJob::new();
    let status = Command::new(std::env::current_exe().unwrap())
        .args([
            "::controlled_stop::clocked_process_crash",
            "--ignored",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(WORKER, &root)
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(86));
    let [before, during]: [f64; 2] =
        serde_json::from_slice(&fs::read(root.join("checkpoints")).unwrap()).unwrap();
    let files: Vec<_> = fs::read_dir(root.join("recordings"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "mp4"))
        .collect();
    assert_eq!(files.len(), 1, "expected only the original reservation");
    assert_eq!(
        fs::metadata(&files[0]).unwrap().len(),
        0,
        "crash published media"
    );
    job.cpu_seconds();
    verify_recovery(&files[0], before, during);
}

#[derive(Clone, Copy, PartialEq)]
enum Scenario {
    Delayed,
    Immediate,
    Switching,
    Repeated,
    Long,
}

fn exercise(encoder: &str, transport: Transport, rate: u32, audio: Audio, scenario: Scenario) {
    let _subscriber = tracing_subscriber::fmt().with_ansi(false).try_init();
    let folder = RecordingTestFolder::new();
    let target = timed_target(
        folder.path(),
        true,
        if scenario == Scenario::Long { 960 } else { 100 },
    );
    let hwnd = target.1.hwnd.parse::<usize>().unwrap();
    let binary = qualification_binary();
    let state = SharedRecordingState::default();
    let (mut request, mut recorder) =
        setup(folder.path(), &target.1, &binary, encoder, transport, rate);
    recorder.options.clocked = true;
    request.audio = audio;
    let job = RecorderJob::new();
    let output = tauri::async_runtime::block_on(start(
        state.clone(),
        request,
        recorder,
        binary.clone(),
        |_| {},
    ))
    .unwrap();
    let origin = state.blocking_read().started_at.unwrap();
    let mut markers = vec![synchronized_marker(&state)];
    let mut visible = markers.clone();
    let mut black = Vec::new();
    let cycles = if scenario == Scenario::Repeated { 3 } else { 1 };
    for cycle in 0..cycles {
        sleep(Duration::from_millis(500));
        // Only the fixture controls its synthetic target. Never restore on the final cycle.
        unsafe {
            ShowWindowAsync(hwnd as _, SW_MINIMIZE);
        }
        let deadline = Instant::now() + Duration::from_secs(2);
        while unsafe { IsIconic(hwnd as _) } == 0 {
            assert!(
                Instant::now() < deadline,
                "synthetic target did not minimize"
            );
            sleep(Duration::from_millis(1));
        }
        if scenario == Scenario::Immediate {
            break;
        }
        if scenario == Scenario::Switching {
            sleep(Duration::from_millis(175));
            break;
        }
        if scenario == Scenario::Long {
            for offset in [30, 450, 900] {
                sleep(Duration::from_secs(offset).saturating_sub(origin.elapsed()));
                black.push(synchronized_marker(&state));
            }
            markers.extend_from_slice(&black);
        } else {
            sleep(Duration::from_millis(if cycle == 0 { 5000 } else { 800 }));
            let middle = synchronized_marker(&state);
            black.push(middle);
            markers.push(middle);
        }
        sleep(Duration::from_millis(120));
        if cycle + 1 < cycles {
            unsafe {
                ShowWindowAsync(hwnd as _, SW_RESTORE);
            }
            sleep(Duration::from_secs(1));
            let after = synchronized_marker(&state);
            markers.push(after);
            visible.push(after);
        }
    }
    let stopped = Instant::now();
    let result = tauri::async_runtime::block_on(async {
        if matches!(scenario, Scenario::Immediate | Scenario::Switching) {
            let completion = state.read().await.completion.clone().unwrap();
            assert_eq!(
                recording::request_stop(&state, None).await,
                output.output_path
            );
            // Quit while the manually stopped recording is still saving.
            recording::save_before_window_quit(&state, completion).await
        } else {
            stop(&state).await
        }
    });
    let latency = stopped.elapsed();
    job.cpu_seconds();
    assert_eq!(result, Ok(()));
    assert_ne!(unsafe { IsIconic(hwnd as _) }, 0);
    let path = Path::new(&output.output_path);
    assert!(
        !fs::read_dir(path.parent().unwrap())
            .unwrap()
            .any(|entry| entry.unwrap().path().is_dir()),
        "unexpected recovery directory"
    );
    if transport == Transport::Baseline {
        verify_saved_media(&binary, path, &markers);
    } else {
        verify_video(&binary, path, &markers);
    }
    let video = timeline(&binary, path);
    let mut sections = black_sections(&video);
    let end = stopped.duration_since(origin).as_secs_f64();
    let video_end = sections.len() as f64 / 60.0;
    println!(
        "{encoder} {transport:?} stop_to_save_ms={} stop_s={end:.3} video_end_s={video_end:.3}",
        latency.as_millis()
    );
    for &time in &visible {
        assert!(
            !sections[(time * 60.0).round() as usize],
            "missing window at {time}"
        );
    }
    for &time in &black {
        assert!(
            sections[(time * 60.0).round() as usize],
            "missing black at {time}"
        );
    }
    sections.dedup();
    if matches!(scenario, Scenario::Immediate | Scenario::Switching) {
        assert!(sections == [false] || sections == [false, true]);
    } else {
        assert_eq!(sections, [false, true].repeat(cycles));
    }
    if audio == Audio::Pulses {
        let (audio_end, clicks) = audio_timeline(&binary, path);
        let before = markers[0];
        let after = *markers.last().unwrap();
        println!(
            "audio_end_s={audio_end:.3} last_marker_s={after:.3} final_click_s={:.3}",
            clicks.last().unwrap()
        );
        verify_sync(&binary, path, &video, &visible);
        verify_decoded_sync(&binary, path, &visible, None);
        for pulse in 0..=((after - before) / 2.0).round() as usize {
            let expected = before + 2.0 * pulse as f64;
            assert!(
                clicks.iter().any(|click| (click - expected).abs() < 0.05),
                "missing click at {expected:.3}"
            );
        }
        assert!((clicks.last().unwrap() - after).abs() < 0.05);
        assert!((audio_end - end).abs() < 0.05);
    }
    assert!((video_end - end).abs() < 0.05);
    // This bound includes both capture release and publication. A missed deadline must
    // fail qualification, not interrupt publication or turn a complete file into a partial.
    assert!(
        latency < Duration::from_secs(2),
        "Stop to save: {latency:?}"
    );
    verify_webview(path, &markers);
}

// Separate test processes isolate WebView2 and the Windows job counters.
macro_rules! clock_cases {
    ($($name:ident: $scenario:ident, $encoder:literal, $transport:ident, $rate:literal, $audio:ident;)+) => {$(
        #[test]
        #[ignore = "clocked recorder, interactive SDR desktop and pinned candidate"]
        fn $name() {
            exercise($encoder, Transport::$transport, $rate, Audio::$audio, Scenario::$scenario);
        }
    )+};
}

clock_cases! {
    clocked_baseline: Delayed, "h264_nvenc", Baseline, 60, Pulses;
    clocked_software: Delayed, "libx264", Baseline, 30, Pulses;
    clocked_direct: Delayed, "h264_nvenc", Direct, 60, Pulses;
    clocked_direct2x: Delayed, "h264_nvenc", Direct2x, 60, Off;
    clocked_immediate: Immediate, "h264_nvenc", Baseline, 60, Pulses;
    clocked_immediate_cpu: Immediate, "libx264", Baseline, 30, Pulses;
    clocked_immediate_direct: Immediate, "h264_nvenc", Direct, 60, Pulses;
    clocked_immediate_2x: Immediate, "h264_nvenc", Direct2x, 60, Off;
    clocked_repeated: Repeated, "h264_nvenc", Baseline, 60, Pulses;
    clocked_repeated_cpu: Repeated, "libx264", Baseline, 30, Pulses;
    clocked_repeated_direct: Repeated, "h264_nvenc", Direct, 60, Pulses;
    clocked_repeated_2x: Repeated, "h264_nvenc", Direct2x, 60, Pulses;
    clocked_switching: Switching, "h264_nvenc", Baseline, 60, Pulses;
    clocked_switching_cpu: Switching, "libx264", Baseline, 30, Pulses;
    clocked_switching_direct: Switching, "h264_nvenc", Direct, 60, Pulses;
    clocked_switching_2x: Switching, "h264_nvenc", Direct2x, 60, Pulses;
}

#[test]
#[ignore = "15 minutes, clocked recorder, interactive NVIDIA SDR desktop and pinned candidate"]
fn clocked_long() {
    exercise(
        "h264_nvenc",
        Transport::Baseline,
        60,
        Audio::Pulses,
        Scenario::Long,
    );
}
