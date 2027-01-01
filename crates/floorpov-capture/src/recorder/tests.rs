use super::*;
use std::fs;

fn enhanced_recorder(pin: &Path) -> CaptureOptions {
    CaptureOptions {
        binary: "bundled".into(),
        requested: Transport::Direct,
        clocked: false,
        sampling_override: None,
        enhanced_binary: Some(Ok(pin.to_owned())),
        encoder_preference: "auto".into(),
        diagnostics: true,
        capture_audio: crate::audio_pipeline::run_system_audio_capture_to_queue,
    }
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
fn live_clocked_retries_probe_the_same_writer_but_defer_the_replacement() {
    let _guard = crate::probe::HINT_TEST.lock().unwrap();
    let recorder = enhanced_recorder(Path::new("trial"));
    let writer = Writer::Clocked {
        binary: "trial".into(),
        _lock: fs::File::open(std::env::current_exe().unwrap()).unwrap(),
        enhanced: true,
    };
    let mut plan = direct_plan(writer, vec!["h264_nvenc", "h264_qsv"], 60, None);
    // An expired deadline trips the first probe check without touching a capture device.
    let stop = || false;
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
    let _guard = crate::probe::HINT_TEST.lock().unwrap();
    use std::os::windows::fs::OpenOptionsExt;
    let pin = std::env::temp_dir().join(format!("floorpov-pin-{}", std::process::id()));
    fs::File::create_new(&pin).unwrap();
    let recorder = enhanced_recorder(&pin);
    for (preference, failure) in [("auto", Failure::Device), ("h264_nvenc", Failure::Encoder)] {
        for (rate, audio) in [
            (30, None),
            (60, Some("test-pulses")),
            (60, Some("wow")),
            (60, Some("desktop")),
        ] {
            let (encoders, direct) = ffmpeg::encoder_candidates(preference, Some("h264_nvenc"));
            assert!(direct);
            let writer = Writer::select(&recorder, Transport::Direct, encoders[0], rate, |path| {
                assert_eq!(path, pin);
                Ok(fs::OpenOptions::new()
                    .read(true)
                    .share_mode(1)
                    .open(path)
                    .unwrap())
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
                assert_eq!(plan.clocked_binary(), Some(pin.as_path()));
                assert!(fs::OpenOptions::new().write(true).open(&pin).is_err());
            }
            if preference == "auto" {
                plan.retry(Failure::Encoder).unwrap();
                let config = plan.config(&recorder, Path::new("out.mp4"));
                assert_eq!(config.video_encoder, "h264_qsv");
                assert_eq!(config.audio_capture_mode, audio);
                assert_eq!(config.input_rate(), rate);
                assert!(!config.clocked && !config.wgc_4x);
                assert_eq!(config.ffmpeg_binary_path, recorder.binary);
                assert_eq!(plan.clocked_binary(), None);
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
    let _guard = crate::probe::HINT_TEST.lock().unwrap();
    for (encoder, rate) in [("h264_nvenc", 30), ("h264_nvenc", 60), ("h264_amf", 30)] {
        let recorder = enhanced_recorder(Path::new("trial"));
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
    let _guard = crate::probe::HINT_TEST.lock().unwrap();
    for rate in [30, 60] {
        let writer = Writer::Clocked {
            binary: "ffmpeg".into(),
            _lock: fs::File::open(std::env::current_exe().unwrap()).unwrap(),
            enhanced: false,
        };
        let mut plan = direct_plan(writer, vec!["h264_nvenc"], rate, None);
        plan.wgc_4x = true;

        let recorder = enhanced_recorder(Path::new("trial"));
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
