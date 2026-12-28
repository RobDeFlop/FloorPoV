use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use tauri::path::BaseDirectory;
use tauri::{AppHandle, Manager};

use super::model::{
    CaptureInput, RuntimeCaptureMode, SegmentConfig, Transport, WindowCaptureAvailability,
    CREATE_NO_WINDOW, FFMPEG_RESOURCE_PATH,
};
use super::window_capture::availability;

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

// NVENC converts packed RGB to limited-range 601. The generated probe checks the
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
    ) -> Result<String, String> {
        let rate = self.input_rate();
        let (width, height) = (self.capture_width, self.capture_height);
        let graph = match (self.runtime_capture_mode, input) {
            (RuntimeCaptureMode::Monitor, CaptureInput::Monitor) => {
                format!("ddagrab=output_idx=0:framerate={rate}:draw_mouse=1,hwdownload,format=bgra")
            }
            (RuntimeCaptureMode::Window, CaptureInput::Window { hwnd, .. })
                if availability(input) == WindowCaptureAvailability::Available =>
            {
                let download = if self.transport == Transport::Baseline {
                    ",hwdownload,format=bgra"
                } else {
                    ""
                };
                format!("gfxcapture=hwnd={hwnd}:max_framerate={rate}:capture_cursor=1:capture_border=0:output_fmt=bgra:width={width}:height={height}:resize_mode=scale_aspect{download}")
            }
            // Pace the source, not the output filter, so graceful stop can flush immediately.
            (RuntimeCaptureMode::Black, CaptureInput::Window { .. }) => {
                format!("color=c=black:s={width}x{height}:r={rate},realtime")
            }
            _ => {
                return Err(
                    "The selected window is unavailable. Choose it again in Settings.".into(),
                )
            }
        };
        command.args(["-f", "lavfi", "-i", &graph]);
        let fps = self.output_frame_rate;
        let filter = match (self.runtime_capture_mode, self.transport) {
            (RuntimeCaptureMode::Monitor, _) => format!("fps={fps},format=yuv420p"),
            (RuntimeCaptureMode::Window, Transport::Baseline) => {
                format!("fps={fps},scale={width}:{height}:flags=bicubic,format=yuv420p")
            }
            (RuntimeCaptureMode::Black, Transport::Baseline) => format!("fps={fps},scale={width}:{height}:flags=bicubic,format=yuv420p,setparams=range=limited:colorspace=unknown:color_primaries=bt709:color_trc=iec61966-2-1"),
            (RuntimeCaptureMode::Black, _) => format!("fps={fps},format=bgra,hwupload,{DIRECT_COLOR}"),
            (RuntimeCaptureMode::Window, _) => format!("fps={fps},{DIRECT_COLOR}"),
        };
        Ok(filter)
    }

    pub fn append_output(&self, command: &mut Command) {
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
        command
            .args([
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
                "-movflags",
                super::mp4::RECORDING_MOVFLAGS,
            ])
            .arg(self.output_path);
    }
}

#[cfg(test)]
mod tests {
    use super::amf_encoder_tune;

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
