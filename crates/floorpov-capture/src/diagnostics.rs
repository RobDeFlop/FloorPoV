//! GPU diagnostics use only an owned window and generated PCM, never a recording source.
mod fixture;
mod media;
#[cfg(test)]
mod tests;

use std::fs::File;
use std::path::Path;
use std::time::Instant;

use serde::Serialize;

use crate::ffmpeg::{self, RuntimeCaptureMode, SegmentConfig, Transport};
use crate::probe::{self, Failure};
use crate::window_capture::{self, Adapters};
pub use media::Checks;

#[cfg(feature = "qualification")]
pub mod qualification {
    pub use super::fixture::{record, Target};
    pub use super::media::verify;
}

pub const WIDTH: u32 = 640;
pub const HEIGHT: u32 = 360;

pub struct Request<'a> {
    pub binary: &'a Path,
    pub path: &'a Path,
    /// A rewound, truncated handle to the same reserved file for each writer.
    pub output: &'a dyn Fn() -> Result<File, Failure>,
    pub video_encoder_preference: &'a str,
    pub video_quality: &'a str,
    pub frame_rate: u32,
    pub bitrate: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Reason {
    Passed,
    Unavailable,
    Encoder,
    Unknown,
    Timeout,
    Capture,
    Playback,
    Color,
    Motion,
    Restore,
    Sync,
    SyncAfterRestore,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum CapturePath {
    Direct,
    Standard,
    None,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum EncoderEvidence {
    None,
    Unknown,
    #[serde(untagged)]
    Confirmed(&'static str),
}

impl EncoderEvidence {
    pub fn confirmed_rate(self, rate: u32) -> Option<u32> {
        (matches!(self, Self::Confirmed(_)) && matches!(rate, 30 | 60)).then_some(rate)
    }
}

pub struct DiagnosticResult {
    pub vendor: &'static str,
    pub adapter_count: &'static str,
    pub sdr_eligible: Option<bool>,
    pub path: CapturePath,
    pub encoder: EncoderEvidence,
    pub reason: Reason,
    pub checks: Checks,
}

impl Default for DiagnosticResult {
    fn default() -> Self {
        Self {
            vendor: "unknown",
            adapter_count: "unknown",
            sdr_eligible: None,
            path: CapturePath::None,
            encoder: EncoderEvidence::None,
            reason: Reason::Capture,
            checks: Default::default(),
        }
    }
}

pub fn run(request: &Request, cancelled: &dyn Fn() -> bool, deadline: Instant) -> DiagnosticResult {
    let mut report = DiagnosticResult::default();
    report.reason = match execute(request, cancelled, deadline, &mut report) {
        _ if Instant::now() >= deadline => {
            tracing::warn!(step = "deadline", cause = ?Reason::Timeout, "GPU test timed out");
            Reason::Timeout
        }
        reason => reason,
    };
    report
}

fn execute(
    request: &Request,
    cancelled: &dyn Fn() -> bool,
    deadline: Instant,
    report: &mut DiagnosticResult,
) -> Reason {
    if cancelled() || Instant::now() >= deadline {
        return Reason::Timeout;
    }
    let adapter = match window_capture::adapters() {
        Some(Adapters::Single(device)) => device,
        Some(Adapters::Multiple) => {
            report.adapter_count = "multiple";
            return Reason::Unavailable;
        }
        None => return Reason::Unavailable,
    };
    report.adapter_count = "single";
    report.vendor = adapter.class();
    if cancelled() || Instant::now() >= deadline {
        return Reason::Timeout;
    }
    let target = match fixture::Target::open() {
        Ok(target) => target,
        Err(cause) => {
            tracing::warn!(step = "target_open", ?cause, "GPU test target unavailable");
            return Reason::Capture;
        }
    };
    report.sdr_eligible = Some(adapter.sdr_window(target.hwnd()));
    capture(request, cancelled, deadline, &target, &adapter, report)
}

// Only probes and confirmed pre-media failures can return a retryable cause.
fn failed_attempt(step: &'static str, cause: Failure, report: &DiagnosticResult) -> Option<Reason> {
    let reason = match cause {
        Failure::Timeout => Some(Reason::Timeout),
        Failure::Device | Failure::Encoder | Failure::Size => None,
        _ if report.path == CapturePath::Unknown || report.encoder == EncoderEvidence::Unknown => {
            Some(Reason::Unknown)
        }
        _ => Some(Reason::Capture),
    };
    tracing::warn!(
        step,
        ?cause,
        retryable = reason.is_none(),
        "GPU test attempt failed"
    );
    reason
}

fn capture(
    request: &Request,
    cancelled: &dyn Fn() -> bool,
    deadline: Instant,
    target: &fixture::Target,
    adapter: &window_capture::Adapter,
    report: &mut DiagnosticResult,
) -> Reason {
    let direct = adapter.direct_encoder(request.frame_rate, Transport::Direct, false);
    let (encoders, eligible) = ffmpeg::encoder_candidates(request.video_encoder_preference, direct);
    if !eligible || report.sdr_eligible != Some(true) {
        return Reason::Unavailable;
    }
    let auto = request.video_encoder_preference == "auto";
    let attempts = std::iter::once((Transport::Direct, encoders[0])).chain(
        encoders
            .into_iter()
            .map(|encoder| (Transport::Baseline, encoder)),
    );
    for (transport, encoder) in attempts {
        if cancelled() || Instant::now() >= deadline {
            return Reason::Timeout;
        }
        let config = SegmentConfig {
            ffmpeg_binary_path: request.binary,
            runtime_capture_mode: RuntimeCaptureMode::Window,
            clocked: false,
            wgc_4x: false,
            output_path: request.path,
            video_quality: request.video_quality,
            transport,
            output_frame_rate: request.frame_rate,
            bitrate: request.bitrate,
            audio_capture_mode: None,
            enable_diagnostics: false,
            video_encoder: encoder,
            capture_width: WIDTH,
            capture_height: HEIGHT,
        };
        let probe_started = Instant::now();
        let probe = (request.output)()
            .and_then(|output| probe::verify_generated(&config, cancelled, deadline, Some(output)));
        report.checks.probe_ms += probe_started.elapsed().as_millis() as u64;
        let attempt = probe.and_then(|()| {
            if window_capture::single_adapter().as_ref() != Some(adapter)
                || !adapter.sdr_window(target.hwnd())
            {
                return Err(Failure::Access);
            }
            let started = Instant::now();
            let result = fixture::record(
                &config,
                (request.output)()?,
                target,
                cancelled,
                deadline,
                report,
            );
            report.checks.capture_ms += started.elapsed().as_millis() as u64;
            result
        });
        if let Err(cause) = attempt {
            let step = if probe.is_err() { "probe" } else { "capture" };
            if let Some(reason) = failed_attempt(step, cause, report) {
                return reason;
            }
            continue;
        }
        let started = Instant::now();
        let reason = media::verify(&config, cancelled, deadline, report);
        report.checks.decode_ms = Some(started.elapsed().as_millis() as u64);
        if reason != Reason::Passed {
            tracing::warn!(step = "validation", cause = ?reason, "GPU test validation failed");
        }
        return reason;
    }
    if report.path == CapturePath::Unknown {
        Reason::Unknown
    } else if auto {
        Reason::Capture
    } else {
        Reason::Encoder
    }
}
