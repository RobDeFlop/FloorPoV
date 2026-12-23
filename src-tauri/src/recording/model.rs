use std::path::PathBuf;
use std::sync::atomic::AtomicU64;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::sync::{mpsc, watch, RwLock};

#[cfg(target_os = "windows")]
use windows_sys::Win32::Graphics::Gdi::HMONITOR;

#[derive(Clone, serde::Serialize)]
pub struct RecordingStartedPayload {
    pub(crate) output_path: String,
    pub(crate) width: u32,
    pub(crate) height: u32,
}

#[derive(Clone, serde::Serialize)]
pub struct CaptureWindowInfo {
    pub(crate) hwnd: String,
    pub(crate) title: String,
    pub(crate) process_name: Option<String>,
}

#[derive(Clone, serde::Serialize)]
pub struct AvailableVideoEncoder {
    pub(crate) value: String,
    pub(crate) label: String,
}

#[derive(Clone)]
pub(crate) enum CaptureInput {
    Monitor,
    Window {
        input_target: String,
        window_hwnd: Option<usize>,
        window_title: Option<String>,
        use_wgc: bool,
    },
}

impl CaptureInput {
    pub(crate) fn target_label(&self) -> String {
        match self {
            CaptureInput::Monitor => "primary_monitor".to_string(),
            CaptureInput::Window { input_target, .. } => input_target.clone(),
        }
    }

    pub(crate) fn uses_wgc_window_capture(&self) -> bool {
        match self {
            CaptureInput::Window { use_wgc, .. } => *use_wgc,
            CaptureInput::Monitor => false,
        }
    }

    pub(crate) fn disable_wgc_window_capture(&mut self) {
        if let CaptureInput::Window { use_wgc, .. } = self {
            *use_wgc = false;
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum WindowCaptureAvailability {
    Available,
    Minimized,
    Closed,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum RuntimeCaptureMode {
    Monitor,
    Window,
    Black,
}

#[derive(Clone, Copy)]
pub(crate) enum SegmentTransition {
    Stop,
    Switch(RuntimeCaptureMode),
    RestartSameMode,
}

pub(crate) struct SegmentRunResult {
    pub(crate) transition: SegmentTransition,
    pub(crate) ffmpeg_succeeded: bool,
    pub(crate) output_written: bool,
    pub(crate) force_killed: bool,
    pub(crate) wall_clock_duration: Duration,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct WindowCaptureRegion {
    pub(crate) output_idx: u32,
    pub(crate) offset_x: i32,
    pub(crate) offset_y: i32,
    pub(crate) width: u32,
    pub(crate) height: u32,
}

#[cfg(target_os = "windows")]
pub(crate) struct MonitorIndexSearchState {
    pub(crate) target_monitor: HMONITOR,
    pub(crate) current_index: u32,
    pub(crate) found_index: Option<u32>,
}

pub(crate) const FFMPEG_RESOURCE_PATH: &str = "bin/ffmpeg.exe";
pub(crate) const FFMPEG_STOP_TIMEOUT: Duration = Duration::from_secs(30);
pub(crate) const FFMPEG_MODE_SWITCH_TO_BLACK_TIMEOUT: Duration = Duration::from_secs(4);
pub(crate) const FFMPEG_MODE_SWITCH_TO_WINDOW_TIMEOUT: Duration = Duration::from_secs(2);
pub(crate) const SYSTEM_AUDIO_SAMPLE_RATE_HZ: usize = 48_000;
pub(crate) const SYSTEM_AUDIO_CHANNEL_COUNT: usize = 2;
pub(crate) const SYSTEM_AUDIO_BITS_PER_SAMPLE: usize = 16;
pub(crate) const SYSTEM_AUDIO_CHUNK_FRAMES: usize = 960;
pub(crate) const SYSTEM_AUDIO_EVENT_TIMEOUT: Duration = Duration::from_millis(500);
pub(crate) const AUDIO_TCP_ACCEPT_WAIT: Duration = Duration::from_millis(25);
pub(crate) const SYSTEM_AUDIO_QUEUE_CAPACITY: usize = 256;
#[cfg(target_os = "windows")]
pub(crate) const CREATE_NO_WINDOW: u32 = 0x08000000;
pub(crate) const WINDOW_CAPTURE_STATUS_POLL_INTERVAL: Duration = Duration::from_millis(150);
pub(crate) const WINDOW_CAPTURE_MINIMIZED_WARNING: &str = "Selected window is minimized. Recording continues, but the video may be black until the window is restored.";
pub(crate) const WINDOW_CAPTURE_CLOSED_WARNING: &str = "Selected window is unavailable or closed. Recording continues, but the video may be black until the window is available again.";
pub(crate) const WINDOW_CAPTURE_UNAVAILABLE_WARNING: &str = "Selected window is currently unavailable for capture. Recording continues, but the video may be black until the window is available.";
pub(crate) const DEFAULT_CAPTURE_WIDTH: u32 = 1920;
pub(crate) const DEFAULT_CAPTURE_HEIGHT: u32 = 1080;
pub(crate) const MIN_CAPTURE_DIMENSION: u32 = 2;

#[derive(Default)]
pub(crate) struct AudioPipelineStats {
    pub(crate) queued_chunks: AtomicU64,
    pub(crate) dequeued_chunks: AtomicU64,
    pub(crate) dropped_chunks: AtomicU64,
    pub(crate) write_timeouts: AtomicU64,
}

#[derive(Default)]
pub struct RecordingState {
    pub(crate) is_recording: bool,
    pub(crate) is_stopping: bool,
    pub(crate) current_output_path: Option<String>,
    pub(crate) started_at: Option<Instant>,
    pub(crate) stop_tx: Option<mpsc::Sender<()>>,
    pub(crate) completion: Option<RecordingCompletion>,
    pub(crate) starts_blocked_for_quit: bool,
}

impl RecordingState {
    pub(crate) fn take_stop_signal(&mut self) -> Option<mpsc::Sender<()>> {
        if self.is_stopping {
            return None;
        }
        let stop_tx = self.stop_tx.take()?;
        self.is_stopping = true;
        Some(stop_tx)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RecordingSaveError {
    Video(String),
    Metadata(String),
}

impl std::fmt::Display for RecordingSaveError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Video(error) => formatter.write_str(error),
            Self::Metadata(error) => write!(
                formatter,
                "Video saved, but combat metadata failed: {error}"
            ),
        }
    }
}

pub(crate) type RecordingCompletion = watch::Receiver<Option<Result<(), RecordingSaveError>>>;

pub type SharedRecordingState = Arc<RwLock<RecordingState>>;

pub(crate) struct RecordingSessionConfig {
    pub(crate) output_path: String,
    pub(super) output_identity: super::storage::RecordingFileIdentity,
    pub(crate) ffmpeg_binary_path: PathBuf,
    pub(crate) video_quality: String,
    pub(crate) video_encoder_preference: String,
    pub(crate) requested_frame_rate: u32,
    pub(crate) output_frame_rate: u32,
    pub(crate) bitrate: u32,
    pub(crate) capture_input: CaptureInput,
    pub(crate) include_system_audio: bool,
    pub(crate) audio_capture_mode: String,
    pub(crate) enable_diagnostics: bool,
}

pub(crate) struct SegmentConfig<'a> {
    pub(crate) ffmpeg_binary_path: &'a std::path::Path,
    pub(crate) runtime_capture_mode: RuntimeCaptureMode,
    pub(crate) output_path: &'a std::path::Path,
    pub(crate) video_quality: &'a str,
    pub(crate) requested_frame_rate: u32,
    pub(crate) output_frame_rate: u32,
    pub(crate) bitrate: u32,
    pub(crate) include_system_audio: bool,
    pub(crate) audio_capture_mode: &'a str,
    pub(crate) enable_diagnostics: bool,
    pub(crate) video_encoder: &'a str,
    pub(crate) encoder_preset: Option<&'a str>,
    pub(crate) capture_width: u32,
    pub(crate) capture_height: u32,
}
