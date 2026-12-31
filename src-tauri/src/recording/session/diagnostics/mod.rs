//! An isolated synthetic test. Only the admission lock is shared with a recording.
pub(crate) mod export;
#[cfg(test)]
mod tests;
mod workspace;

use std::path::Path;
use std::time::{Duration, Instant};

use floorpov_capture::diagnostics::{
    self, CapturePath, Checks, DiagnosticResult, EncoderEvidence, Reason, HEIGHT, WIDTH,
};
use floorpov_capture::probe::Failure;
use serde::Serialize;
use tauri::{AppHandle, Manager, State};
use tokio::sync::{mpsc, watch};

use super::super::{ffmpeg, model::*};
use super::{cancelled, Stop};
use crate::settings::RecordingSettings;
pub(crate) use workspace::recover;
use workspace::{Cleanup, Workspace};

const TIMEOUT: Duration = Duration::from_secs(60);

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
    checks: Checks,
}

impl Report {
    fn new(requested: Options, result: DiagnosticResult) -> Self {
        Self {
            schema_version: 1,
            app_version: env!("CARGO_PKG_VERSION"),
            requested,
            vendor: result.vendor,
            adapter_count: result.adapter_count,
            sdr_eligible: result.sdr_eligible,
            path: result.path,
            encoder: result.encoder,
            reason: result.reason,
            duration_ms: 0,
            checks: result.checks,
        }
    }

    fn from_worker(worker: tauri::Result<Result<Self, ()>>, options: Options) -> Result<Self, ()> {
        worker.unwrap_or_else(|_| {
            tracing::warn!(step = "worker_join", "GPU test worker result unavailable");
            Ok(Self {
                path: CapturePath::Unknown,
                encoder: EncoderEvidence::Unknown,
                reason: Reason::Unknown,
                ..Self::new(options, DiagnosticResult::default())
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
            frame_rate: report.encoder.confirmed_rate(report.requested.frame_rate),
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
            Ok::<_, ()>(run(&binary, &workspace, &stop, started + TIMEOUT, options))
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
    options: Options,
) -> Report {
    let request = diagnostics::Request {
        binary,
        path: &workspace.path,
        output: &|| workspace.output(),
        video_encoder_preference: options.video_encoder_preference,
        video_quality: options.video_quality,
        frame_rate: options.frame_rate,
        bitrate: options.bitrate(),
    };
    Report::new(
        options,
        diagnostics::run(&request, &|| cancelled(stop), deadline),
    )
}
