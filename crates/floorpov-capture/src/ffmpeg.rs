//! Encoder selection and segment commands for a caller-supplied FFmpeg binary.
use std::path::Path;
use std::process::{Command, Stdio};

#[derive(Clone)]
pub enum CaptureInput {
    Monitor,
    Window {
        hwnd: usize,
        identity: String,
        title: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowCaptureAvailability {
    Available,
    Minimized,
    Closed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RuntimeCaptureMode {
    Monitor,
    Window,
    Black,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transport {
    Baseline,
    Direct,
    Direct2x,
}

impl Transport {
    pub fn requested(
        wgc_override: Option<&std::ffi::OsStr>,
        enable_direct_gpu_capture: bool,
    ) -> Self {
        match wgc_override {
            None if enable_direct_gpu_capture => Self::Direct,
            Some(value) if value == "direct" => Self::Direct,
            Some(value) if value == "direct2x" => Self::Direct2x,
            _ => Self::Baseline,
        }
    }
}

#[cfg(target_os = "windows")]
pub const CREATE_NO_WINDOW: u32 = 0x08000000;

pub struct SegmentConfig<'a> {
    pub ffmpeg_binary_path: &'a Path,
    pub runtime_capture_mode: RuntimeCaptureMode,
    pub clocked: bool,
    pub wgc_4x: bool,
    pub output_path: &'a Path,
    pub video_quality: &'a str,
    pub transport: Transport,
    pub output_frame_rate: u32,
    pub bitrate: u32,
    pub audio_capture_mode: Option<&'a str>,
    pub enable_diagnostics: bool,
    pub video_encoder: &'a str,
    pub capture_width: u32,
    pub capture_height: u32,
}

pub(crate) fn command(binary: &Path) -> Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let mut command = Command::new(binary);
        command.creation_flags(CREATE_NO_WINDOW);
        command
    }
    #[cfg(not(windows))]
    Command::new(binary)
}

pub const ENCODERS: [&str; 4] = ["h264_nvenc", "h264_qsv", "h264_amf", "libx264"];

/// Only Auto may try another encoder. Put the verified adapter first for Direct.
pub fn encoder_candidates(preference: &str, direct: Option<&str>) -> (Vec<&'static str>, bool) {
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

pub fn list_available_video_encoders(binary: &Path) -> Result<Vec<String>, String> {
    let result = command(binary)
        .args(["-hide_banner", "-encoders"])
        .stderr(Stdio::null())
        .output()
        .map_err(|error| format!("Could not list video encoders: {error}"))?;
    if !result.status.success() {
        return Err("Could not list video encoders.".into());
    }
    let listing = String::from_utf8_lossy(&result.stdout);
    Ok(parse_encoders(&listing))
}

fn parse_encoders(listing: &str) -> Vec<String> {
    ENCODERS
        .into_iter()
        .filter(|encoder| listing.split_whitespace().any(|name| name == *encoder))
        .map(str::to_owned)
        .collect()
}

pub fn video_encoder_label(encoder: &str) -> &'static str {
    match encoder {
        "h264_nvenc" => "NVIDIA NVENC",
        "h264_qsv" => "Intel Quick Sync",
        "h264_amf" => "AMD AMF",
        "libx264" => "CPU (libx264)",
        _ => "Unknown encoder",
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct AmfEncoderTune {
    usage: &'static str,
    quality: &'static str,
    gop: u32,
}

fn amf_encoder_tune(video_quality: &str, output_frame_rate: u32) -> AmfEncoderTune {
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
pub const DIRECT_COLOR: &str =
    "setparams=range=limited:colorspace=bt470bg:color_primaries=bt709:color_trc=iec61966-2-1";

impl SegmentConfig<'_> {
    pub fn input_rate(&self) -> u32 {
        let rate = self.output_frame_rate;
        if self.runtime_capture_mode != RuntimeCaptureMode::Window {
            return rate;
        }
        if self.transport == Transport::Direct2x {
            return rate.saturating_mul(2);
        }
        if self.wgc_4x
            && self.clocked
            && self.video_encoder == "h264_nvenc"
            && matches!(rate, 30 | 60)
        {
            return rate * 4;
        }
        rate
    }

    pub fn command(&self, generated: bool) -> Command {
        let mut command = command(self.ffmpeg_binary_path);
        command.args(["-hide_banner", "-n"]);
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

    pub fn append_fixture(&self, command: &mut Command, hwnd: usize) -> String {
        self.append_graph(command, &self.window_graph(hwnd, false), true)
    }

    pub fn uses_nvenc_window_timing(&self, with_audio: bool) -> bool {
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

    pub fn append_mp4(&self, command: &mut Command, path: Option<&Path>, with_audio: bool) {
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
mod tests;
