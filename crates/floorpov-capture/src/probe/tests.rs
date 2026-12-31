use super::*;
use crate::ffmpeg::RuntimeCaptureMode;
use std::fs::File;

#[test]
fn specific_errors_take_priority_over_encoder_failures() {
    for (text, expected) in [
        ("Disk full: permission denied", Failure::Storage),
        ("0x80070005: error initializing audio", Failure::Access),
        ("[enc:aac] Error: invalid frame size", Failure::Audio),
        ("Width 4096 exceeds limit: device lost", Failure::Size),
        ("Device removed: unknown encoder", Failure::Device),
        ("OpenEncodeSessionEx failed", Failure::Encoder),
        ("unexpected exit", Failure::Unknown),
    ] {
        assert_eq!(Failure::classify(text), expected, "{text}");
    }
}

#[test]
fn cancellation_precedes_timeout_and_both_precede_spawn() {
    let mut command = Command::new("");
    let expired = Instant::now();
    assert_eq!(
        run(&mut command, &|| true, expired),
        Err(Failure::Cancelled)
    );
    assert_eq!(run(&mut command, &|| false, expired), Err(Failure::Timeout));
}

#[test]
fn drain_keeps_only_the_first_256_kib() {
    let bytes = vec![42; 300_000];
    assert_eq!(
        drain(Some(std::io::Cursor::new(bytes))).join().unwrap(),
        vec![42; 262144]
    );
}

#[test]
fn only_a_recent_matching_recording_hint_can_skip_the_probe() {
    let _guard = crate::probe::HINT_TEST.lock().unwrap();
    let directory = std::env::temp_dir().join(format!("floorpov-probe-{}", std::process::id()));
    std::fs::create_dir(&directory).unwrap();
    let binary = directory.join("synthetic.exe");
    let output = directory.join("fixture.mp4");
    let file = File::create_new(&binary).unwrap();
    let mut config = SegmentConfig {
        ffmpeg_binary_path: &binary,
        runtime_capture_mode: RuntimeCaptureMode::Window,
        clocked: false,
        wgc_4x: false,
        output_path: &output,
        video_quality: "high",
        transport: Transport::Direct,
        output_frame_rate: 30,
        bitrate: 8_000_000,
        audio_capture_mode: None,
        enable_diagnostics: false,
        video_encoder: "h264_nvenc",
        capture_width: 640,
        capture_height: 360,
    };
    let device = Adapter::synthetic(Some(1));
    let adapter = Some(&device);
    let seed = |at| {
        *LAST_SUCCESS.lock().unwrap() = Some((at, hint(&config, adapter, true).unwrap()));
    };
    seed(Instant::now() - Duration::from_secs(30));
    assert!(!recent(&config, adapter, true));
    seed(Instant::now());
    assert!(recent(&config, adapter, true));
    assert!(!recent(&config, adapter, false));
    assert!(!recent(&config, Some(&Adapter::synthetic(Some(2))), true));
    assert!(hint(&config, Some(&Adapter::synthetic(None)), true).is_none());
    config.transport = Transport::Baseline;
    assert!(!recent(&config, adapter, true));
    config.transport = Transport::Direct;
    config.output_frame_rate = 60;
    assert!(!recent(&config, adapter, true));
    config.output_frame_rate = 30;

    let fixture = File::create_new(&output).unwrap();
    assert_eq!(
        verify_generated(&config, &|| true, Instant::now(), Some(fixture)),
        Err(Failure::Cancelled)
    );
    assert!(recent(&config, adapter, true));
    file.set_len(1).unwrap();
    assert!(!recent(&config, adapter, true));
    assert_eq!(
        verify(&config, adapter, true, &|| false, Instant::now()),
        Err(Failure::Timeout)
    );
    assert!(LAST_SUCCESS.lock().unwrap().is_none());
    drop(file);
    std::fs::remove_file(output).unwrap();
    std::fs::remove_file(binary).unwrap();
    std::fs::remove_dir(directory).unwrap();
}
