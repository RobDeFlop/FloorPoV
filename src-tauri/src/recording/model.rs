use std::sync::atomic::AtomicU64;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::sync::{mpsc, watch, RwLock};

#[derive(Clone, Debug, serde::Serialize)]
pub struct RecordingStartedPayload {
    pub(crate) output_path: String,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) elapsed_ms: u64,
}

#[derive(Clone, serde::Serialize)]
pub struct CaptureWindowInfo {
    pub(crate) hwnd: String,
    pub(crate) title: String,
    pub(crate) process_name: Option<String>,
    pub(crate) identity: Option<String>,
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
        hwnd: usize,
        identity: String,
        title: String,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum WindowCaptureAvailability {
    Available,
    Minimized,
    Closed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RuntimeCaptureMode {
    Monitor,
    Window,
    Black,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Transport {
    Baseline,
    Direct,
    Direct2x,
}

impl Transport {
    pub(super) fn requested(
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

pub(crate) const FFMPEG_RESOURCE_PATH: &str = "bin/ffmpeg.exe";
pub(crate) const FFMPEG_STOP_TIMEOUT: Duration = Duration::from_secs(30);
pub(crate) const FFMPEG_MODE_SWITCH_TO_BLACK_TIMEOUT: Duration = Duration::from_secs(4);
pub(crate) const FFMPEG_MODE_SWITCH_TO_WINDOW_TIMEOUT: Duration = Duration::from_secs(2);
pub(crate) const SYSTEM_AUDIO_SAMPLE_RATE_HZ: usize = 48_000;
pub(crate) const SYSTEM_AUDIO_CHANNEL_COUNT: usize = 2;
pub(crate) const SYSTEM_AUDIO_BITS_PER_SAMPLE: usize = 16;
pub(crate) const SYSTEM_AUDIO_CHUNK_FRAMES: usize = 960;
pub(crate) const SYSTEM_AUDIO_EVENT_TIMEOUT: Duration = Duration::from_millis(500);
// Bound PCM start jitter to less than one 20 ms chunk during the initial connection.
pub(crate) const AUDIO_TCP_ACCEPT_WAIT: Duration = Duration::from_millis(5);
pub(crate) const SYSTEM_AUDIO_QUEUE_CAPACITY: usize = 256;
#[cfg(target_os = "windows")]
pub(crate) const CREATE_NO_WINDOW: u32 = 0x08000000;
pub(crate) const WINDOW_CAPTURE_STATUS_POLL_INTERVAL: Duration = Duration::from_millis(150);
pub(crate) const WINDOW_CAPTURE_MINIMIZED_WARNING: &str =
    "Recording black video while the window is minimized. Restore it before stopping to avoid a partial save.";
pub(crate) const CLOCKED_MINIMIZED_WARNING: &str =
    "Recording black video while the window is minimized.";
pub(crate) const DEFAULT_CAPTURE_WIDTH: u32 = 1920;
pub(crate) const DEFAULT_CAPTURE_HEIGHT: u32 = 1080;

#[derive(Default)]
pub(crate) struct AudioPipelineStats {
    pub(crate) queued_chunks: AtomicU64,
    pub(crate) written_chunks: AtomicU64,
    pub(crate) dropped_chunks: AtomicU64,
    pub(crate) write_timeouts: AtomicU64,
}

/// The combat watcher and the media writers share the first Stop, not the end of publication.
pub(crate) type RecordingCutoff = Arc<std::sync::OnceLock<Instant>>;

#[derive(Default)]
pub struct RecordingState {
    pub(super) diagnostics: super::session::diagnostics::DiagnosticState,
    pub(super) session_id: Option<String>,
    pub(crate) is_recording: bool,
    pub(crate) is_stopping: bool,
    pub(crate) current_output_path: Option<String>,
    pub(crate) started_at: Option<Instant>,
    pub(crate) segment_started_at: Option<Instant>,
    pub(crate) cutoff: RecordingCutoff,
    pub(crate) stop_tx: Option<mpsc::Sender<()>>,
    pub(crate) completion: Option<RecordingCompletion>,
    pub(crate) starts_blocked_for_quit: bool,
}

impl RecordingState {
    pub(crate) fn stop_requested_at(&self) -> Option<Instant> {
        self.cutoff.get().copied()
    }

    pub(crate) fn take_stop_signal(&mut self) -> Option<mpsc::Sender<()>> {
        if self.is_stopping {
            return None;
        }
        let stop_tx = self.stop_tx.take()?;
        self.cutoff.get_or_init(Instant::now);
        self.is_stopping = true;
        Some(stop_tx)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RecordingSaveError {
    Video(String),
    Partial,
    Metadata(String),
}

impl std::fmt::Display for RecordingSaveError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Video(error) => formatter.write_str(error),
            Self::Partial => formatter.write_str(
                "Only part of the recording was saved. The original segments were kept.",
            ),
            Self::Metadata(error) => write!(
                formatter,
                "Video saved, but combat metadata failed: {error}"
            ),
        }
    }
}

pub(crate) type RecordingCompletion = watch::Receiver<Option<Result<(), RecordingSaveError>>>;
pub type SharedRecordingState = Arc<RwLock<RecordingState>>;

pub(super) struct SegmentConfig<'a> {
    pub ffmpeg_binary_path: &'a std::path::Path,
    pub runtime_capture_mode: RuntimeCaptureMode,
    pub clocked: bool,
    pub(super) wgc_4x: bool,
    pub output_path: &'a std::path::Path,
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
}
