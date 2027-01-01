//! Windows capture targets, FFmpeg commands and media checks. These do not establish file ownership.

#[cfg(windows)]
pub mod audio_pipeline;
#[cfg(windows)]
pub mod diagnostics;
pub mod ffmpeg;
pub mod mp4;
pub mod packets;
#[cfg(windows)]
pub mod probe;
#[cfg(windows)]
pub mod recorder;
#[cfg(windows)]
pub mod segment_runner;
#[cfg(windows)]
pub mod window_capture;

/// A media worker can fail a check without receiving an OS error.
#[derive(Debug)]
pub enum MediaError {
    Io(std::io::Error),
    Diagnostic(String),
}

impl From<std::io::Error> for MediaError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<String> for MediaError {
    fn from(message: String) -> Self {
        Self::Diagnostic(message)
    }
}

impl From<&str> for MediaError {
    fn from(message: &str) -> Self {
        Self::Diagnostic(message.to_owned())
    }
}

impl std::fmt::Display for MediaError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(error) => error.fmt(formatter),
            Self::Diagnostic(message) => formatter.write_str(message),
        }
    }
}
