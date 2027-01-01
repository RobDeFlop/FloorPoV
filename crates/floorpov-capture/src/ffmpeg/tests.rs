use super::amf_encoder_tune;

#[test]
fn nvenc_timing_is_limited_to_native_30_and_60_fps_windows_with_audio() {
    use super::{RuntimeCaptureMode, SegmentConfig, Transport};
    use std::path::Path;

    let mut config = SegmentConfig {
        ffmpeg_binary_path: Path::new("ffmpeg"),
        runtime_capture_mode: RuntimeCaptureMode::Window,
        clocked: false,
        wgc_4x: false,
        output_path: Path::new("out.mp4"),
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
    for rate in [30, 60] {
        config.output_frame_rate = rate;
        for transport in [Transport::Direct, Transport::Baseline] {
            config.transport = transport;
            let mut command = config.command(false);
            let filter = config.append_fixture(&mut command, 42);
            config.append_mp4(&mut command, None, true);
            assert!(filter.starts_with(&format!("fps={rate}:round=down,")));
            assert!(command.get_args().any(|arg| arg
                .to_string_lossy()
                .contains(&format!("max_framerate={rate}:"))));
            assert!(command
                .get_args()
                .any(|arg| arg.to_string_lossy().ends_with("+delay_moov")));
            assert!(!config.uses_nvenc_window_timing(false));
            config.clocked = true;
            assert!(!config.uses_nvenc_window_timing(true));
            config.clocked = false;
        }
        config.transport = Transport::Direct2x;
        assert!(!config.uses_nvenc_window_timing(true));
        config.transport = Transport::Baseline;
        for mode in [RuntimeCaptureMode::Monitor, RuntimeCaptureMode::Black] {
            config.runtime_capture_mode = mode;
            assert!(!config.uses_nvenc_window_timing(true));
        }
        config.runtime_capture_mode = RuntimeCaptureMode::Window;
        for encoder in ["h264_amf", "h264_qsv", "libx264"] {
            config.video_encoder = encoder;
            assert!(!config.uses_nvenc_window_timing(true));
        }
        config.video_encoder = "h264_nvenc";
    }
    config.output_frame_rate = 120;
    assert!(!config.uses_nvenc_window_timing(true));
}

fn clocked_window() -> super::SegmentConfig<'static> {
    use super::{RuntimeCaptureMode, SegmentConfig, Transport};
    use std::path::Path;

    SegmentConfig {
        ffmpeg_binary_path: Path::new("ffmpeg"),
        runtime_capture_mode: RuntimeCaptureMode::Window,
        clocked: true,
        wgc_4x: true,
        output_path: Path::new("out.mp4"),
        video_quality: "high",
        transport: Transport::Direct,
        output_frame_rate: 30,
        bitrate: 8_000_000,
        audio_capture_mode: None,
        enable_diagnostics: false,
        video_encoder: "h264_nvenc",
        capture_width: 640,
        capture_height: 360,
    }
}

#[test]
fn standard_nvenc_timing_does_not_require_enhanced_capture() {
    let mut config = clocked_window();
    config.clocked = false;
    config.wgc_4x = false;
    config.transport = super::Transport::Baseline;
    config.audio_capture_mode = Some("test-pulses");
    for rate in [30, 60] {
        config.output_frame_rate = rate;
        let mut command = config.command(false);
        let graph = config.window_graph(42, true);
        let filter = config.append_graph(&mut command, &graph, true);
        config.append_output(&mut command);
        assert!(filter.starts_with(&format!("fps={rate}:round=down,")));
        assert!(command
            .get_args()
            .any(|arg| arg.to_string_lossy().ends_with("+delay_moov")));
    }
}

#[test]
fn input_setup_preserves_a_closed_observation_before_minimization() {
    use super::{
        CaptureInput,
        WindowCaptureAvailability::{Closed, Minimized},
    };

    let config = clocked_window();
    let input = CaptureInput::Window {
        hwnd: 42,
        title: "fixture".into(),
        identity: "original".into(),
    };
    let mut observations = [Closed, Minimized].into_iter();
    let mut command = config.command(false);
    let mut attempt =
        || config.append_input(&mut command, &input, |_| observations.next().unwrap());
    assert!(matches!(attempt(), Err(Closed)));
    assert!(matches!(attempt(), Err(Minimized)));
    assert!(!command.get_args().any(|arg| arg == "-i"));
}

#[test]
fn fourfold_cap_only_changes_the_clocked_nvenc_window_input() {
    use super::{RuntimeCaptureMode, Transport};

    let mut config = clocked_window();
    for rate in [30, 60] {
        config.output_frame_rate = rate;
        for transport in [Transport::Direct, Transport::Baseline] {
            config.transport = transport;
            let mut command = config.command(false);
            let graph = config.window_graph(42, true);
            let filter = config.append_graph(&mut command, &graph, false);
            command.args(["-vf", &filter]);
            config.append_output(&mut command);
            let args: Vec<_> = command
                .get_args()
                .map(|arg| arg.to_str().unwrap())
                .collect();
            assert!(args.windows(2).any(|pair| pair[0] == "-i"
                && pair[1].starts_with(&format!(
                    "gfxcapture=hwnd=42:max_framerate={}:capture_cursor=1:",
                    rate * 4
                ))));
            assert_eq!(
                graph.contains("hwdownload"),
                transport == Transport::Baseline
            );
            let expected = if rate == 60 {
                "fps=60:round=down,"
            } else {
                "fps=30,"
            };
            assert!(filter.starts_with(expected));
            assert!(args.windows(2).any(|pair| pair == ["-fps_mode", "cfr"]));
            assert!(args.windows(2).any(|pair| pair == ["-bf", "0"]));
            config.wgc_4x = false;
            assert_eq!(config.input_rate(), rate);
            assert!(config
                .append_graph(&mut command, &graph, false)
                .starts_with(&format!("fps={rate},")));
            config.wgc_4x = true;
            config.clocked = false;
            assert_eq!(config.input_rate(), rate);
            config.clocked = true;
        }
        for mode in [RuntimeCaptureMode::Monitor, RuntimeCaptureMode::Black] {
            config.runtime_capture_mode = mode;
            assert_eq!(config.input_rate(), rate);
        }
        config.runtime_capture_mode = RuntimeCaptureMode::Window;
        for encoder in ["h264_amf", "h264_qsv", "libx264"] {
            config.video_encoder = encoder;
            assert_eq!(config.input_rate(), rate);
        }
        config.video_encoder = "h264_nvenc";
        config.transport = Transport::Direct2x;
        assert_eq!(config.input_rate(), rate * 2);
    }
    config.transport = Transport::Baseline;
    config.output_frame_rate = 120;
    assert_eq!(config.input_rate(), 120);
}

#[test]
fn high_quality_amf_uses_balanced_transcoding() {
    let tune = amf_encoder_tune("high", 60);
    assert_eq!(tune.usage, "transcoding");
    assert_eq!(tune.quality, "balanced");
    assert_eq!(tune.gop, 60);
}

#[test]
fn ultra_quality_amf_uses_quality_preset_and_one_second_gop() {
    let tune = amf_encoder_tune("ultra", 30);
    assert_eq!(tune.usage, "transcoding");
    assert_eq!(tune.quality, "quality");
    assert_eq!(tune.gop, 30);
}

#[test]
fn amf_gop_never_zero() {
    assert_eq!(amf_encoder_tune("high", 0).gop, 1);
}

#[test]
fn listing_keeps_supported_whole_names_once_in_preference_order() {
    let listing =
        " V..... libx264\r\n V..... h264_amf\n V..... h264_nvenc_old\n V..... h264_qsv\tlibx264";
    assert_eq!(
        super::parse_encoders(listing),
        ["h264_qsv", "h264_amf", "libx264"]
    );
}

#[test]
fn only_auto_reorders_candidates_for_the_direct_adapter() {
    let direct = Some("h264_amf");
    assert_eq!(
        super::encoder_candidates("auto", direct),
        (vec!["h264_amf", "h264_nvenc", "h264_qsv", "libx264"], true)
    );
    assert_eq!(
        super::encoder_candidates("h264_qsv", direct),
        (vec!["h264_qsv"], false)
    );
    assert_eq!(
        super::encoder_candidates("unknown", direct),
        (vec![], false)
    );
}

fn args(command: &std::process::Command) -> Vec<&str> {
    command
        .get_args()
        .map(|arg| arg.to_str().unwrap())
        .collect()
}

#[test]
fn generated_direct_probe_initializes_gpu_and_pipes_amf_without_audio_timing() {
    let mut config = clocked_window();
    config.ffmpeg_binary_path = std::path::Path::new("trial build/ffmpeg.exe");
    config.video_encoder = "h264_amf";
    config.clocked = false;
    config.wgc_4x = false;
    config.bitrate = 8_000_123;
    let mut command = config.command(true);
    config.append_mp4(&mut command, None, false);
    assert_eq!(command.get_program(), config.ffmpeg_binary_path);
    assert_eq!(
        args(&command),
        [
            "-hide_banner",
            "-n",
            "-init_hw_device",
            "d3d11va=gpu:0",
            "-filter_hw_device",
            "gpu",
            "-c:v",
            "h264_amf",
            "-usage",
            "transcoding",
            "-quality",
            "balanced",
            "-rc",
            "cbr",
            "-g",
            "30",
            "-bf",
            "0",
            "-b:v",
            "8000123",
            "-maxrate",
            "8000123",
            "-bufsize",
            "16000246",
            "-fps_mode",
            "cfr",
            "-max_muxing_queue_size",
            "2048",
            "-movflags",
            "+frag_keyframe+empty_moov+default_base_moof",
            "-f",
            "mp4",
            "pipe:1",
        ]
    );
}

#[test]
fn live_window_keeps_cursor_but_fixture_omits_it() {
    let mut config = clocked_window();
    config.clocked = false;
    config.wgc_4x = false;
    config.audio_capture_mode = Some("test-pulses");
    let input = super::CaptureInput::Window {
        hwnd: 42,
        identity: "original".into(),
        title: "fixture".into(),
    };
    let mut live = config.command(false);
    let filter = config
        .append_input(&mut live, &input, |_| {
            super::WindowCaptureAvailability::Available
        })
        .unwrap();
    let mut fixture = config.command(false);
    assert_eq!(config.append_fixture(&mut fixture, 42), filter);
    let graph = "gfxcapture=hwnd=42:max_framerate=30:capture_cursor=1:capture_border=0:output_fmt=bgra:width=640:height=360:resize_mode=scale_aspect";
    assert_eq!(
        args(&live),
        ["-hide_banner", "-n", "-f", "lavfi", "-i", graph]
    );
    assert_eq!(
        args(&fixture).last().unwrap(),
        &graph.replace("cursor=1", "cursor=0")
    );
}
