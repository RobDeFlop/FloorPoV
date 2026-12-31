//! An isolated synthetic test. Only the admission lock is shared with a recording.
pub(crate) mod export;
mod fixture;
mod media;
#[cfg(test)]
mod tests;
mod workspace;

use std::path::Path;
use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::{AppHandle, Manager, State};
use tokio::sync::{mpsc, watch};

use super::super::{ffmpeg, model::*, window_capture};
use super::{cancelled, probe, probe::Failure, Stop};
use crate::settings::RecordingSettings;
use window_capture::Adapters;
pub(crate) use workspace::recover;
use workspace::{Cleanup, Workspace};

const TIMEOUT: Duration = Duration::from_secs(60);
const WIDTH: u32 = 640;
const HEIGHT: u32 = 360;

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
struct Options {
    video_encoder_preference: &'static str,
    video_quality: &'static str,
    frame_rate: u32,
}

impl Options {
    fn parse(encoder: &str, quality: &str, rate: u32) -> Option<Self> {
        if !matches!(rate, 30 | 60) {
            return None;
        }
        Some(Self {
            video_encoder_preference: ffmpeg::ENCODERS
                .into_iter()
                .chain(["auto"])
                .find(|name| *name == encoder)?,
            video_quality: ["low", "medium", "high", "ultra"]
                .into_iter()
                .find(|name| *name == quality)?,
            frame_rate: rate,
        })
    }

    fn bitrate(self) -> u32 {
        let reference = match self.video_quality {
            "low" => 2_000_000,
            "medium" => 5_000_000,
            "ultra" => 20_000_000,
            _ => 12_000_000,
        };
        RecordingSettings::scaled_bitrate(
            self.video_quality,
            self.frame_rate,
            reference,
            WIDTH,
            HEIGHT,
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Reason {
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
pub(crate) enum CapturePath {
    Direct,
    Standard,
    None,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum EncoderEvidence {
    None,
    Unknown,
    #[serde(untagged)]
    Confirmed(&'static str),
}

/// The export allowlist. No IPC strings, window data, paths, timestamps or logs.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Report {
    schema_version: u32,
    app_version: &'static str,
    requested: Options,
    vendor: &'static str,
    adapter_count: &'static str,
    sdr_eligible: Option<bool>,
    path: CapturePath,
    encoder: EncoderEvidence,
    reason: Reason,
    duration_ms: u64,
    checks: media::Checks,
}

impl Report {
    fn new(requested: Options) -> Self {
        Self {
            schema_version: 1,
            app_version: env!("CARGO_PKG_VERSION"),
            requested,
            vendor: "unknown",
            adapter_count: "unknown",
            sdr_eligible: None,
            path: CapturePath::None,
            encoder: EncoderEvidence::None,
            reason: Reason::Capture,
            duration_ms: 0,
            checks: Default::default(),
        }
    }

    fn from_worker(worker: tauri::Result<Result<Self, ()>>, options: Options) -> Result<Self, ()> {
        worker.unwrap_or_else(|_| {
            tracing::warn!(step = "worker_join", "GPU test worker result unavailable");
            Ok(Self {
                path: CapturePath::Unknown,
                encoder: EncoderEvidence::Unknown,
                reason: Reason::Unknown,
                ..Self::new(options)
            })
        })
    }
}

#[derive(Debug, Serialize)]
#[serde(
    tag = "status",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub(crate) enum Terminal {
    Canceled,
    Report {
        report_id: String,
        path: CapturePath,
        encoder: EncoderEvidence,
        frame_rate: Option<u32>,
        reason: Reason,
    },
}

struct Active {
    id: String,
    cancel: Option<mpsc::Sender<()>>,
    cleanup: watch::Receiver<bool>,
}

#[derive(Default)]
pub(crate) struct DiagnosticState {
    active: Option<Active>,
    cleanup: Cleanup,
    pub(in crate::recording) first_deletion: Option<watch::Sender<bool>>,
    early_cancels: std::collections::VecDeque<String>,
    latest: Option<(String, Report)>,
    export_cleanup: Option<watch::Receiver<bool>>,
}

impl DiagnosticState {
    pub(in crate::recording) fn preempt(&mut self) -> Option<watch::Receiver<bool>> {
        let active = self.active.as_mut()?;
        drop(active.cancel.take());
        Some(active.cleanup.clone())
    }

    pub(in crate::recording) fn prepare_for_quit(&mut self) -> Option<watch::Receiver<bool>> {
        // Do not open a quit confirmation over native Save As or interrupt a write.
        self.preempt().or_else(|| self.export_cleanup.clone())
    }

    fn cancel(&mut self, id: String) {
        if self.active.as_ref().is_some_and(|active| active.id == id) {
            self.preempt();
        } else {
            // Cancel and start can be scheduled in reverse order. A late cancel never
            // removes a finalized report or stops an unrelated recording.
            if !self.early_cancels.contains(&id) {
                self.early_cancels.push_front(id);
                self.early_cancels.truncate(16);
            }
        }
    }

    fn begin(&mut self, id: String) -> Result<Option<(Stop, watch::Sender<bool>)>, ()> {
        if self.cleanup != Cleanup::Clear || self.active.is_some() || self.export_cleanup.is_some()
        {
            return Err(());
        }
        self.latest = None;
        if self.early_cancels.contains(&id) {
            return Ok(None);
        }
        let (cancel, stop) = mpsc::channel(1);
        let (done, cleanup) = watch::channel(false);
        self.active = Some(Active {
            id,
            cancel: Some(cancel),
            cleanup,
        });
        Ok(Some((stop, done)))
    }

    fn finish(&mut self, report_id: String, report: Report) -> Terminal {
        if self
            .active
            .take()
            .is_none_or(|active| active.cancel.is_none())
        {
            return Terminal::Canceled;
        }
        let terminal = Terminal::Report {
            report_id: report_id.clone(),
            path: report.path,
            encoder: report.encoder,
            frame_rate: (matches!(report.encoder, EncoderEvidence::Confirmed(_))
                && matches!(report.requested.frame_rate, 30 | 60))
            .then_some(report.requested.frame_rate),
            reason: report.reason,
        };
        self.latest = Some((report_id, report));
        terminal
    }

    fn release(&mut self, report_id: &str) {
        if self.latest.as_ref().is_some_and(|(id, _)| id == report_id) {
            self.latest = None;
        }
    }
}

fn unique_id() -> Result<String, ()> {
    windows::core::GUID::new()
        .map(|id| format!("{id:?}"))
        .map_err(|error| {
            tracing::warn!(
                step = "id",
                code = error.code().0,
                "GPU diagnostic ID unavailable"
            )
        })
}

#[tauri::command]
pub(crate) async fn run_gpu_capture_test(
    app: AppHandle,
    state: State<'_, SharedRecordingState>,
    run_id: String,
    video_encoder_preference: String,
    video_quality: String,
    frame_rate: u32,
) -> Result<Terminal, ()> {
    let started = Instant::now();
    let options = Options::parse(&video_encoder_preference, &video_quality, frame_rate)
        .ok_or_else(|| tracing::warn!(step = "options", "Invalid GPU test options"))?;
    if run_id.is_empty() || run_id.len() > 64 {
        tracing::warn!(step = "nonce", "Invalid GPU test nonce");
        return Err(());
    }
    let report_id = unique_id()?;
    let cache = app
        .path()
        .app_cache_dir()
        .map_err(|_| tracing::warn!(step = "cache", "GPU test cache unavailable"))?;
    let binary = ffmpeg::resolve_ffmpeg_binary_path(&app)
        .map_err(|_| tracing::warn!(step = "binary", "GPU test FFmpeg unavailable"))?;
    let state = state.inner().clone();
    let (stop, done) = {
        let mut gate = state.write().await;
        crate::recording::ensure_recording_can_start(&gate)
            .map_err(|_| tracing::warn!(step = "admission", "Recording or quit blocks GPU test"))?;
        let Some(worker) = gate
            .diagnostics
            .begin(run_id)
            .inspect_err(|_| tracing::warn!(step = "admission", "GPU diagnostics busy"))?
        else {
            return Ok(Terminal::Canceled);
        };
        worker
    };
    // A detached native owner outlives the invoking view. File retry never holds
    // a runtime blocking thread or the recording gate between attempts.
    tauri::async_runtime::spawn(async move {
        let folder = cache.clone();
        let worker = tauri::async_runtime::spawn_blocking(move || {
            let workspace = Workspace::create(&folder).map_err(|error| {
                tracing::warn!(step = "workspace", kind = ?error.kind(), code = error.raw_os_error(), "GPU test workspace unavailable");
            })?;
            let mut report = Report::new(options);
            let deadline = started + TIMEOUT;
            report.reason = match run(&binary, &workspace, &stop, deadline, &mut report) {
                _ if Instant::now() >= deadline => {
                    tracing::warn!(step = "deadline", cause = ?Reason::Timeout, "GPU test timed out");
                    Reason::Timeout
                }
                reason => reason,
            };
            Ok::<_, ()>(report)
        })
        .await;
        let mut report = match Report::from_worker(worker, options) {
            Ok(report) => report,
            Err(()) => {
                // No capture ran. Reject admission rather than inventing a verdict
                // or claiming a deletion failure for a file we may not own.
                let mut gate = state.write().await;
                gate.diagnostics.active = None;
                gate.diagnostics.cleanup = Cleanup::Checking;
                drop(gate);
                done.send_replace(true);
                tauri::async_runtime::spawn(workspace::retry(state, cache));
                return Err(());
            }
        };
        report.duration_ms = started.elapsed().as_millis() as u64;
        Ok(complete(state, cache, report_id, report, done).await)
    })
    .await
    .map_err(|_| tracing::warn!(step = "owner_join", "GPU test owner disconnected"))?
}

async fn complete(
    state: SharedRecordingState,
    cache: std::path::PathBuf,
    report_id: String,
    report: Report,
    done: watch::Sender<bool>,
) -> Terminal {
    let terminal = {
        let mut gate = state.write().await;
        gate.diagnostics.cleanup = Cleanup::Checking;
        gate.diagnostics.first_deletion = Some(watch::channel(false).0);
        gate.diagnostics.finish(report_id, report)
    };
    // Capture resources have closed. Real starts can proceed even when another
    // process denies deletion. The test reply and report access still wait.
    done.send_replace(true);
    workspace::retry(state, cache).await;
    terminal
}

#[tauri::command]
pub(crate) async fn gpu_capture_cleanup_pending(
    state: State<'_, SharedRecordingState>,
) -> Result<bool, ()> {
    state.read().await.diagnostics.cleanup.pending()
}

#[tauri::command]
pub(crate) async fn cancel_gpu_capture_test(
    state: State<'_, SharedRecordingState>,
    run_id: String,
) -> Result<(), ()> {
    if !run_id.is_empty() && run_id.len() <= 64 {
        state.write().await.diagnostics.cancel(run_id);
    }
    Ok(())
}

#[tauri::command]
pub(crate) async fn release_gpu_capture_report(
    state: State<'_, SharedRecordingState>,
    report_id: String,
) -> Result<(), ()> {
    state.write().await.diagnostics.release(&report_id);
    Ok(())
}

fn run(
    binary: &Path,
    workspace: &Workspace,
    stop: &Stop,
    deadline: Instant,
    report: &mut Report,
) -> Reason {
    if cancelled(stop) || Instant::now() >= deadline {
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
    if cancelled(stop) || Instant::now() >= deadline {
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
    capture(binary, workspace, stop, deadline, &target, &adapter, report)
}

// Only probes and confirmed pre-media failures can return a retryable cause.
fn failed_attempt(step: &'static str, cause: Failure, report: &Report) -> Option<Reason> {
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
    binary: &Path,
    workspace: &Workspace,
    stop: &Stop,
    deadline: Instant,
    target: &fixture::Target,
    adapter: &window_capture::Adapter,
    report: &mut Report,
) -> Reason {
    let options = report.requested;
    let direct = adapter.direct_encoder(options.frame_rate, Transport::Direct, false);
    let (encoders, eligible) = ffmpeg::encoder_candidates(options.video_encoder_preference, direct);
    if !eligible || report.sdr_eligible != Some(true) {
        return Reason::Unavailable;
    }
    let auto = options.video_encoder_preference == "auto";
    let attempts = std::iter::once((Transport::Direct, encoders[0])).chain(
        encoders
            .into_iter()
            .map(|encoder| (Transport::Baseline, encoder)),
    );
    for (transport, encoder) in attempts {
        if cancelled(stop) || Instant::now() >= deadline {
            return Reason::Timeout;
        }
        let config = SegmentConfig {
            ffmpeg_binary_path: binary,
            runtime_capture_mode: RuntimeCaptureMode::Window,
            clocked: false,
            wgc_4x: false,
            output_path: &workspace.path,
            video_quality: options.video_quality,
            transport,
            output_frame_rate: options.frame_rate,
            bitrate: options.bitrate(),
            audio_capture_mode: None,
            enable_diagnostics: false,
            video_encoder: encoder,
            capture_width: WIDTH,
            capture_height: HEIGHT,
        };
        let probe_started = Instant::now();
        let probe = workspace.output().and_then(|output| {
            probe::verify_generated(&config, &|| cancelled(stop), deadline, Some(output))
        });
        report.checks.probe_ms += probe_started.elapsed().as_millis() as u64;
        let attempt = probe.and_then(|()| {
            if window_capture::single_adapter().as_ref() != Some(adapter)
                || !adapter.sdr_window(target.hwnd())
            {
                return Err(Failure::Access);
            }
            let started = Instant::now();
            let result =
                fixture::record(&config, workspace.output()?, target, stop, deadline, report);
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
        let reason = media::verify(&config, stop, deadline, report);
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
