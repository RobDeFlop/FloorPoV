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
