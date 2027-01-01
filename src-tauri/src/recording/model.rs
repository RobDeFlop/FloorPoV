use std::sync::Arc;
use std::time::Instant;

#[cfg(windows)]
pub(crate) use floorpov_capture::ffmpeg::CREATE_NO_WINDOW;
pub(super) use floorpov_capture::ffmpeg::{
    CaptureInput, RuntimeCaptureMode, Transport, WindowCaptureAvailability,
};
use floorpov_capture::MediaError;
use tokio::sync::{mpsc, watch, RwLock};

#[derive(Clone, Debug, serde::Serialize)]
pub struct RecordingStartedPayload {
    pub(crate) output_path: String,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) elapsed_ms: u64,
}

#[derive(Clone, serde::Serialize)]
pub struct AvailableVideoEncoder {
    pub(crate) value: String,
    pub(crate) label: String,
}

pub(crate) const FFMPEG_RESOURCE_PATH: &str = "bin/ffmpeg.exe";
pub(crate) const WINDOW_CAPTURE_MINIMIZED_WARNING: &str =
    "Recording black video while the window is minimized. Restore it before stopping to avoid a partial save.";
pub(crate) const CLOCKED_MINIMIZED_WARNING: &str =
    "Recording black video while the window is minimized.";

/// The combat watcher and the media writers share the first Stop, not the end of publication.
pub(crate) type RecordingCutoff = Arc<std::sync::OnceLock<Instant>>;

#[derive(Default)]
pub struct RecordingState {
    pub(super) controller: Option<super::controller::Controller>,
    pub(super) combat_watch: crate::combat_log::watch::CombatWatch,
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
        self.take_stop_at(Instant::now())
    }

    pub(super) fn take_stop_at(&mut self, cutoff: Instant) -> Option<mpsc::Sender<()>> {
        if self.is_stopping {
            return None;
        }
        let stop_tx = self.stop_tx.take()?;
        self.cutoff.get_or_init(|| cutoff);
        self.is_stopping = true;
        Some(stop_tx)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct VideoError {
    diagnostic: String,
    raw_os_error: Option<i32>,
}

impl VideoError {
    pub(super) fn io(context: impl std::fmt::Display, error: std::io::Error) -> Self {
        Self {
            diagnostic: format!("{context}: {error}"),
            raw_os_error: error.raw_os_error(),
        }
    }

    pub(super) fn with_context(mut self, context: &str) -> Self {
        self.diagnostic = format!("{context}: {}", self.diagnostic);
        self
    }

    pub(super) fn raw_os_error(&self) -> Option<i32> {
        self.raw_os_error
    }
}

impl From<MediaError> for VideoError {
    fn from(error: MediaError) -> Self {
        match error {
            MediaError::Io(error) => Self {
                diagnostic: error.to_string(),
                raw_os_error: error.raw_os_error(),
            },
            MediaError::Diagnostic(message) => message.into(),
        }
    }
}

impl From<String> for VideoError {
    fn from(diagnostic: String) -> Self {
        Self {
            diagnostic,
            raw_os_error: None,
        }
    }
}

impl From<&str> for VideoError {
    fn from(diagnostic: &str) -> Self {
        diagnostic.to_owned().into()
    }
}

impl std::fmt::Display for VideoError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.diagnostic)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RecordingSaveError {
    Video(VideoError),
    Partial,
    Metadata(String),
}

impl std::fmt::Display for RecordingSaveError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Video(error) => error.fmt(formatter),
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
