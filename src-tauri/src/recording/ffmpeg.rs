use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use tauri::path::BaseDirectory;
use tauri::{AppHandle, Manager};

use super::model::{
    CaptureInput, RuntimeCaptureMode, SegmentConfig, Transport, WindowCaptureAvailability,
    CREATE_NO_WINDOW, FFMPEG_RESOURCE_PATH,
};

pub(crate) fn resolve_ffmpeg_binary_path(app_handle: &AppHandle) -> Result<PathBuf, String> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(resource_path) = app_handle
        .path()
        .resolve(FFMPEG_RESOURCE_PATH, BaseDirectory::Resource)
    {
        candidates.push(resource_path);
    }
    let manifest_candidate = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(FFMPEG_RESOURCE_PATH);
    candidates.push(manifest_candidate.clone());
    if let Ok(current_executable) = std::env::current_exe() {
        if let Some(directory) = current_executable.parent() {
            candidates.push(directory.join("ffmpeg.exe"));
            candidates.push(directory.join("resources").join(FFMPEG_RESOURCE_PATH));
        }
    }
    candidates.into_iter().find(|path| path.is_file()).ok_or_else(|| format!(
        "FFmpeg binary was not found. Place ffmpeg.exe at '{}' or rebuild the app so bundled resources are available.", manifest_candidate.display()))
}

/// The optional writer is not bundled and must never replace the normal file tools.
pub(super) fn clocked_binary_path(app: &AppHandle) -> Result<PathBuf, String> {
    app.path()
        .app_local_data_dir()
        .map(|dir| dir.join("recording-trial/ffmpeg.exe"))
        .map_err(|error| format!("Cannot locate the recording trial: {error}"))
}

/// Keep the verified file open without write or delete sharing until the session ends.
pub(super) fn verify_clocked_binary(path: &Path) -> Result<std::fs::File, String> {
    use sha2::{Digest, Sha256};
    let config: serde_json::Value = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../build/ffmpeg-clocked.json"
    )))
    .map_err(|error| error.to_string())?;
    let (mut file, _) = super::storage::open_recording_source(path)
        .map_err(|_| "The recording trial needs its own FFmpeg build. Run scripts/fetch-ffmpeg.ps1 -Clocked or unset FLOORPOV_RECORDER.")?;
    let mut digest = Sha256::new();
    std::io::copy(&mut file, &mut digest)
        .map_err(|error| format!("Cannot read the trial FFmpeg build: {error}"))?;
    if config["platforms"]["win-x64"]["binarySha256"] != format!("{:x}", digest.finalize()) {
        return Err("The trial FFmpeg checksum does not match. Run scripts/fetch-ffmpeg.ps1 -Clocked again.".into());
    }
    Ok(file)
}

pub(super) const ENCODERS: [&str; 4] = ["h264_nvenc", "h264_qsv", "h264_amf", "libx264"];

/// Only Auto may try another encoder. Put the verified adapter first for Direct.
pub(super) fn encoder_candidates(
    preference: &str,
    direct: Option<&str>,
) -> (Vec<&'static str>, bool) {
    let mut candidates: Vec<_> = ENCODERS
        .into_iter()
        .filter(|name| preference == "auto" || *name == preference)
        .collect();
    if let Some(index) = candidates.iter().position(|name| Some(*name) == direct) {
        let first = candidates.remove(index);
        candidates.insert(0, first);
        (candidates, true)
    } else {
        (candidates, false)
    }
}

pub(crate) fn list_available_video_encoders(binary: &Path) -> Result<Vec<String>, String> {
    let result = Command::new(binary)
        .creation_flags(CREATE_NO_WINDOW)
        .args(["-hide_banner", "-encoders"])
        .stderr(Stdio::null())
        .output()
        .map_err(|error| format!("Could not list video encoders: {error}"))?;
    if !result.status.success() {
        return Err("Could not list video encoders.".into());
    }
    let listing = String::from_utf8_lossy(&result.stdout);
    Ok(ENCODERS
        .into_iter()
        .filter(|encoder| listing.split_whitespace().any(|name| name == *encoder))
        .map(str::to_owned)
        .collect())
}

pub(crate) fn video_encoder_label(encoder: &str) -> &'static str {
    match encoder {
        "h264_nvenc" => "NVIDIA NVENC",
        "h264_qsv" => "Intel Quick Sync",
        "h264_amf" => "AMD AMF",
        "libx264" => "CPU (libx264)",
        _ => "Unknown encoder",
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct AmfEncoderTune {
    pub(crate) usage: &'static str,
    pub(crate) quality: &'static str,
    pub(crate) gop: u32,
}

pub(crate) fn amf_encoder_tune(video_quality: &str, output_frame_rate: u32) -> AmfEncoderTune {
    let (usage, quality) = match video_quality {
        "ultra" => ("transcoding", "quality"),
        "high" => ("transcoding", "balanced"),
        "medium" => ("lowlatency", "balanced"),
        _ => ("lowlatency", "speed"),
    };
    AmfEncoderTune {
        usage,
        quality,
        gop: output_frame_rate.max(1),
    }
}

// Direct requires packed RGB to limited-range 601. The generated probe checks the
// decoded samples and VUI before we let the muxer use that description for WGC.
pub(super) const DIRECT_COLOR: &str =
    "setparams=range=limited:colorspace=bt470bg:color_primaries=bt709:color_trc=iec61966-2-1";

impl SegmentConfig<'_> {
    pub fn command(&self, generated: bool) -> Command {
        let mut command = Command::new(self.ffmpeg_binary_path);
        command
            .creation_flags(CREATE_NO_WINDOW)
            .args(["-hide_banner", "-n"]);
        if self.transport != Transport::Baseline
            && (generated || self.runtime_capture_mode == RuntimeCaptureMode::Black)
        {
            command.args([
                "-init_hw_device",
                "d3d11va=gpu:0",
                "-filter_hw_device",
                "gpu",
            ]);
        }
        command
    }

    pub fn append_input(
        &self,
        command: &mut Command,
        input: &CaptureInput,
        availability: impl FnOnce(&CaptureInput) -> WindowCaptureAvailability,
    ) -> Result<String, WindowCaptureAvailability> {
        let rate = self.input_rate();
        let (width, height) = (self.capture_width, self.capture_height);
        let graph = match (self.runtime_capture_mode, input) {
            (RuntimeCaptureMode::Monitor, CaptureInput::Monitor) => {
                format!("ddagrab=output_idx=0:framerate={rate}:draw_mouse=1,hwdownload,format=bgra")
            }
            (RuntimeCaptureMode::Window, CaptureInput::Window { hwnd, .. }) => {
                match availability(input) {
                    WindowCaptureAvailability::Available => self.window_graph(*hwnd, true),
                    unavailable => return Err(unavailable),
                }
            }
            // Pace the source, not the output filter, so graceful stop can flush immediately.
            (RuntimeCaptureMode::Black, CaptureInput::Window { .. }) => {
                format!("color=c=black:s={width}x{height}:r={rate},realtime")
            }
            _ => return Err(WindowCaptureAvailability::Closed),
        };
        Ok(self.append_graph(command, &graph, self.audio_capture_mode.is_some()))
    }

    fn window_graph(&self, hwnd: usize, cursor: bool) -> String {
        let rate = self.input_rate();
        let (width, height) = (self.capture_width, self.capture_height);
        let download = if self.transport == Transport::Baseline {
            ",hwdownload,format=bgra"
        } else {
            ""
        };
        let cursor = u8::from(cursor);
        format!("gfxcapture=hwnd={hwnd}:max_framerate={rate}:capture_cursor={cursor}:capture_border=0:output_fmt=bgra:width={width}:height={height}:resize_mode=scale_aspect{download}")
    }

    pub(super) fn append_fixture(&self, command: &mut Command, hwnd: usize) -> String {
        self.append_graph(command, &self.window_graph(hwnd, false), true)
    }

    pub(super) fn uses_nvenc_window_timing(&self, with_audio: bool) -> bool {
        // Native NVENC timing corrects A/V sync independently of the GPU preference.
        with_audio
            && self.video_encoder == "h264_nvenc"
            && !self.clocked
            && self.runtime_capture_mode == RuntimeCaptureMode::Window
            && matches!(self.output_frame_rate, 30 | 60)
            && self.transport != Transport::Direct2x
    }

    fn append_graph(&self, command: &mut Command, graph: &str, with_audio: bool) -> String {
        command.args(["-f", "lavfi", "-i", graph]);
        let (width, height) = (self.capture_width, self.capture_height);
        let fps = self.output_frame_rate;
        // WGC supplies samples between CFR ticks. Use the interval containing the
        // sample; nearest rounding can defer a visible change to the next tick.
        // At a 240 Hz cap the clocked source can start black and deliver the
        // first painted sample in the second half of the same 60 Hz interval.
        let rounding = if self.uses_nvenc_window_timing(with_audio)
            || (fps == 60 && self.input_rate() == 240)
        {
            ":round=down"
        } else {
            ""
        };
        match (self.runtime_capture_mode, self.transport) {
            (RuntimeCaptureMode::Monitor, _) => format!("fps={fps},format=yuv420p"),
            (RuntimeCaptureMode::Window, Transport::Baseline) => {
                format!("fps={fps}{rounding},scale={width}:{height}:flags=bicubic,format=yuv420p")
            }
            (RuntimeCaptureMode::Black, Transport::Baseline) => format!("fps={fps},scale={width}:{height}:flags=bicubic,format=yuv420p,setparams=range=limited:colorspace=unknown:color_primaries=bt709:color_trc=iec61966-2-1"),
            (RuntimeCaptureMode::Black, _) => format!("fps={fps},format=bgra,hwupload,{DIRECT_COLOR}"),
            (RuntimeCaptureMode::Window, _) => format!("fps={fps}{rounding},{DIRECT_COLOR}"),
        }
    }

    pub fn append_output(&self, command: &mut Command) {
        self.append_mp4(
            command,
            Some(self.output_path),
            self.audio_capture_mode.is_some(),
        );
    }

    pub(super) fn append_mp4(&self, command: &mut Command, path: Option<&Path>, with_audio: bool) {
        let ultra = self.video_quality == "ultra";
        command.args(["-c:v", self.video_encoder]);
        match self.video_encoder {
            "h264_amf" => {
                let tune = amf_encoder_tune(self.video_quality, self.output_frame_rate);
                command.args([
                    "-usage",
                    tune.usage,
                    "-quality",
                    tune.quality,
                    "-rc",
                    "cbr",
                    "-g",
                    &tune.gop.to_string(),
                    "-bf",
                    "0",
                ]);
            }
            "h264_nvenc" => {
                command.args(["-preset", if ultra { "p5" } else { "p3" }]);
            }
            "libx264" => {
                command.args(["-preset", if ultra { "faster" } else { "superfast" }]);
            }
            _ => {}
        }
        // A B-frame can depend on a reference picture captured after Stop. An MP4
        // edit can hide that picture during playback but cannot remove its pixels.
        if self.clocked && self.video_encoder != "h264_amf" {
            command.args(["-bf", "0"]);
        }
        let bitrate = self.bitrate.to_string();
        command.args([
            "-b:v",
            &bitrate,
            "-maxrate",
            &bitrate,
            "-bufsize",
            &self.bitrate.saturating_mul(2).to_string(),
            "-fps_mode",
            "cfr",
            "-max_muxing_queue_size",
            "2048",
        ]);
        let flags = super::mp4::RECORDING_MOVFLAGS;
        command.arg("-movflags");
        if self.uses_nvenc_window_timing(with_audio) {
            // Wait for the first fragment so the header can represent video
            // reordering and AAC priming without shifting the presentation clock.
            command.arg(format!("{flags}+delay_moov"));
        } else {
            command.arg(flags);
        }
        if let Some(path) = path {
            command.arg(path);
        } else {
            // Diagnostics send the MP4 to an already owned handle.
            command.args(["-f", "mp4", "pipe:1"]);
        }
    }
}

#[cfg(test)]
mod tests {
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
    fn clocked_writer_rejects_missing_or_unpinned_executables() {
        let folder = super::super::tests::RecordingTestFolder::new();
        let path = folder.path().join("ffmpeg.exe");
        assert!(super::verify_clocked_binary(&path).is_err());
        std::fs::write(&path, b"unverified").unwrap();
        assert!(super::verify_clocked_binary(&path)
            .unwrap_err()
            .contains("checksum"));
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
}
