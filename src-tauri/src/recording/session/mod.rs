//! One start gate and media timeline for manual and unattended recordings.
pub(crate) mod diagnostics;
mod events;
#[cfg(test)]
pub(super) mod tests;
mod windows;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use floorpov_capture::probe::CANCELLED;
use floorpov_capture::recorder::AudioStart;
use tokio::sync::{mpsc, oneshot, watch};

use super::model::{RecordingSaveError, RecordingStartedPayload, SharedRecordingState, VideoError};
use super::{segments, storage, RecordingState};
use crate::combat_log::watch::{
    attach_recording, detach_combat_watch_recording, persist_final_metadata,
};
use storage::save_warnings::EntryWarnings;

pub(super) use windows::start_windows_recording;

enum Source<S> {
    Display,
    Window(Option<S>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Audio {
    Off,
    Desktop,
    Game,
    #[cfg(test)]
    Pulses,
}

struct Request<S> {
    #[cfg(test)]
    session_id: Option<String>,
    source: Source<S>,
    audio: Audio,
    rate: u32,
    quality: String,
    folder: PathBuf,
    max_bytes: u64,
    unattended: bool,
}

struct Ready<P> {
    platform: P,
    window_only: bool,
    audio: Audio,
    width: u32,
    height: u32,
    estimated_bytes: u64,
    prefix: String,
}

#[derive(Debug)]
enum StartError {
    ActionRequired,
    Unavailable(String),
    Cancelled,
}

impl From<String> for StartError {
    fn from(error: String) -> Self {
        Self::Unavailable(error)
    }
}

type Stop = mpsc::Receiver<()>;
fn cancelled(stop: &Stop) -> bool {
    !stop.is_empty() || stop.is_closed()
}

trait Recorder: Send + 'static {
    type Selection: Send;
    type Plan;
    fn prepare(
        &self,
        request: &Request<Self::Selection>,
        stop: &Stop,
    ) -> Result<Ready<Self::Plan>, StartError>;
    fn record(&self, plan: &mut Self::Plan, session: &mut Session) -> Result<(), VideoError>;
    #[cfg(test)]
    fn before_save(&self, _output: &Path) {}
    fn publication_tool(_plan: &Self::Plan) -> Option<&Path> {
        None
    }
}

#[derive(serde::Serialize)]
#[serde(tag = "kind", content = "message", rename_all = "camelCase")]
enum Event<'a> {
    Cleanup(storage::quota::CleanupResult),
    Warning(&'a str),
    SaveWarning(&'a str),
    ClearWarning,
    Finalized(&'a str),
    Stopped,
}

pub(super) type StartResult = Result<RecordingStartedPayload, String>;

pub(super) struct SavedVideo {
    pub(super) publication: storage::PublishedRecording,
    pub(super) flags: EntryWarnings,
    metadata_error: Option<String>,
}

impl SavedVideo {
    fn result(&self) -> Result<(), RecordingSaveError> {
        if self.flags.incomplete_video {
            return Err(RecordingSaveError::Partial);
        }
        if let Some(error) = &self.metadata_error {
            return Err(RecordingSaveError::Metadata(error.clone()));
        }
        Ok(())
    }
}

pub(super) struct Session {
    state: SharedRecordingState,
    stop: Stop,
    started: Option<oneshot::Sender<StartResult>>,
    emit: Box<dyn Fn(Event) + Send>,
    requested_at: Instant,
    output: RecordingStartedPayload,
    workspace: PathBuf,
    paths: Vec<PathBuf>,
    durations: Vec<Duration>,
    retain_parts: bool,
    audio_start: Option<AudioStart>,
    writer_interrupted: Arc<AtomicBool>,
    visible_warning: Option<&'static str>,
}

impl Session {
    fn stopping(&self) -> bool {
        cancelled(&self.stop) || self.state.blocking_read().is_stopping
    }

    fn capture_cancelled(&self) -> bool {
        self.writer_interrupted.load(Ordering::Acquire) || self.stopping()
    }

    /// The recorder maps its first confirmed video timestamp to the monotonic session clock.
    fn media_started(&mut self, origin: Instant) -> Result<(), String> {
        if self.capture_cancelled() {
            return Err(CANCELLED.into());
        }
        // Never hold the stop gate while the AAC writer opens its pipe.
        let audio = self
            .audio_start
            .take()
            .map_or(Ok(()), |start| start(origin));
        let mut state = self.state.blocking_write();
        if state.is_stopping || cancelled(&self.stop) {
            return Err(CANCELLED.into());
        }
        audio?;
        if self.writer_interrupted.load(Ordering::Acquire) {
            return Err(CANCELLED.into());
        }
        state.segment_started_at = Some(origin);
        if let Some(started) = self.started.take() {
            state.is_recording = true;
            state.started_at = Some(origin);
            state.current_output_path = Some(self.output.output_path.clone());
            self.output.elapsed_ms = origin.elapsed().as_millis() as u64;
            let activity = attach_recording(
                &state.combat_watch,
                Path::new(&self.output.output_path),
                origin,
                state.cutoff.clone(),
            )
            .unwrap_or_else(|error| {
                tracing::warn!(%error, "Could not attach the combat watcher");
                None
            });
            tracing::info!(
                startup_ms = self.requested_at.elapsed().as_millis(),
                "Recording started"
            );
            state.media_started(origin, &self.output, activity);
            if started.send(Ok(self.output.clone())).is_err() {
                tracing::debug!("Recording start caller disconnected");
            }
        } else if let (Some(start), Some((last, previous))) =
            (state.started_at, self.durations.split_last_mut())
        {
            // Include the gap between writers in the previous segment's presentation interval.
            let elapsed = origin.saturating_duration_since(start);
            *last = elapsed.saturating_sub(previous.iter().sum());
        }
        Ok(())
    }

    fn finished_segment(&mut self, path: PathBuf, duration: Duration) {
        self.paths.push(path);
        self.durations.push(duration);
    }

    fn run<R: Recorder>(
        &mut self,
        recorder: R,
        request: Request<R::Selection>,
        file_tool: &Path,
    ) -> Result<SavedVideo, RecordingSaveError> {
        let ready = recorder.prepare(&request, &self.stop).map_err(|error| RecordingSaveError::Video(match error {
            StartError::ActionRequired if request.unattended => "Automatic recording needs access. Choose the source again in Settings before the next encounter.".into(),
            StartError::ActionRequired => "Choose the recording source again in Settings or renew capture access.".into(),
            StartError::Cancelled => CANCELLED.into(),
            StartError::Unavailable(message) => message.into(),
        }))?;
        if ready.window_only != matches!(request.source, Source::Window(_))
            || ready.audio != request.audio
        {
            return Err(RecordingSaveError::Video(
                "The requested recording source or audio is unavailable.".into(),
            ));
        }
        if self.stopping() {
            return Err(RecordingSaveError::Video(CANCELLED.into()));
        }
        std::fs::create_dir_all(&request.folder).map_err(|error| {
            RecordingSaveError::Video(VideoError::io("Cannot create the recording folder", error))
        })?;
        let timestamp = chrono::Local::now().format("%Y%m%d_%H%M%S").to_string();
        let (output_path, identity, cleanup) = super::prepare_recording_storage(
            &request.folder,
            &ready.prefix,
            &timestamp,
            request.max_bytes,
            ready.estimated_bytes,
        )
        .map_err(|error| RecordingSaveError::Video(error.into()))?;
        if cleanup.deleted_count > 0 {
            (self.emit)(Event::Cleanup(cleanup));
        }
        self.output = RecordingStartedPayload {
            output_path,
            width: ready.width,
            height: ready.height,
            elapsed_ms: 0,
        };
        let result = self.capture_and_publish(recorder, ready.platform, file_tool, identity);
        if result.is_err() || self.paths.is_empty() {
            if let Err(error) =
                storage::discard_empty_recording(Path::new(&self.output.output_path), identity)
            {
                tracing::warn!(%error, "Could not discard the empty output reservation");
            }
        }
        result
    }

    fn capture_and_publish<R: Recorder>(
        &mut self,
        recorder: R,
        mut plan: R::Plan,
        file_tool: &Path,
        identity: storage::RecordingFileIdentity,
    ) -> Result<SavedVideo, RecordingSaveError> {
        self.workspace = segments::create_segment_workspace(&self.output.output_path)
            .map_err(RecordingSaveError::Video)?;
        // Keep the plan's verified executable handle alive through recovery and publication.
        let capture = recorder.record(&mut plan, self);
        if self.paths.is_empty() && self.started.is_some() {
            // A failed attempt can contain data even when no segment was confirmed.
            if let Err(error) = std::fs::remove_dir(&self.workspace) {
                tracing::debug!(%error, "Retained recording attempts");
            }
            return Err(RecordingSaveError::Video(
                capture.err().unwrap_or_else(|| CANCELLED.into()),
            ));
        }
        let finalizing = Instant::now();
        let output = Path::new(&self.output.output_path);
        let (cutoff, snapshot) = {
            let mut gate = self.state.blocking_write();
            // An interrupted writer has no Stop cutoff. Freeze its metadata before
            // a live boundary can queue the next session and reset the roster.
            let snapshot = detach_combat_watch_recording(&gate.combat_watch, output);
            gate.is_stopping = true;
            gate.capture_ended();
            (gate.stop_requested_at(), snapshot)
        };
        #[cfg(test)]
        recorder.before_save(output);
        let metadata = snapshot.and_then(|snapshot| persist_final_metadata(output, snapshot));
        if self.paths.is_empty() {
            // Separate raw tracks are recovery material, not a publishable recording.
            let reason = capture
                .err()
                .unwrap_or_else(|| "No usable recording segments were found".into());
            tracing::warn!(%reason, "Recording interrupted before publication; retained workspace");
            return Err(RecordingSaveError::Video(reason));
        }
        let publication = segments::publish_segments(
            R::publication_tool(&plan).unwrap_or(file_tool),
            &self.workspace,
            &self.paths,
            &self.durations,
            output,
            Some(identity),
            self.retain_parts || capture.is_err(),
        );
        tracing::info!(
            finalization_ms = finalizing.elapsed().as_millis(),
            stop_to_publish_ms = cutoff.map(|stop| stop.elapsed().as_millis()),
            published = publication.is_ok(),
            complete =
                matches!(publication, Ok(segments::Publication::Complete(_))) && capture.is_ok(),
            interrupted = capture.is_err(),
            "Recording publication"
        );
        let publication = publication.map_err(RecordingSaveError::Video)?;
        let incomplete_video = capture.is_err() || !publication.is_complete();
        if let Err(reason) = capture {
            tracing::warn!(%reason, "Recording interrupted; retained original segments");
        }
        let mut publication = match publication {
            segments::Publication::Complete(video)
            | segments::Publication::Partial(Some(video)) => video,
            _ => {
                return Err(RecordingSaveError::Video(
                    "Missing library publication".into(),
                ))
            }
        };
        let metadata = if incomplete_video {
            metadata
        } else {
            metadata.and_then(|()| publication.rename_if_named(super::library_timestamp))
        };
        Ok(SavedVideo {
            publication,
            flags: EntryWarnings {
                incomplete_video,
                missing_combat_metadata: metadata.is_err(),
            },
            metadata_error: metadata.err(),
        })
    }
}

pub(super) struct Admission {
    session_id: Option<String>,
    stop: Stop,
    cleanup: Option<watch::Receiver<bool>>,
    completion: watch::Sender<Option<Result<(), RecordingSaveError>>>,
}

impl Admission {
    pub(super) fn reserve(gate: &mut RecordingState, session_id: Option<String>) -> Self {
        let (stop_tx, stop) = mpsc::channel(1);
        let (completion, completion_rx) = watch::channel(None);
        gate.session_id = session_id.clone();
        gate.stop_tx = Some(stop_tx);
        gate.completion = Some(completion_rx);
        Self {
            session_id,
            stop,
            completion,
            cleanup: gate.diagnostics.preempt(),
        }
    }

    pub(super) async fn reject(self, state: &SharedRecordingState, error: String) -> StartResult {
        let mut gate = state.write().await;
        gate.session_finished(
            &self.completion.subscribe(),
            None,
            &Err(RecordingSaveError::Video(error.clone().into())),
            false,
        );
        self.completion.send_replace(Some(Ok(())));
        Err(error)
    }
}

#[cfg(test)]
async fn start<R: Recorder>(
    state: SharedRecordingState,
    request: Request<R::Selection>,
    recorder: R,
    file_tool: PathBuf,
    emit: impl Fn(Event) + Send + 'static,
) -> StartResult {
    let admission = {
        let mut gate = state.write().await;
        super::ensure_recording_can_start(&gate)?;
        Admission::reserve(&mut gate, request.session_id.clone())
    };
    launch(state, admission, request, recorder, file_tool, emit).await
}

async fn launch<R: Recorder>(
    state: SharedRecordingState,
    admission: Admission,
    request: Request<R::Selection>,
    recorder: R,
    file_tool: PathBuf,
    emit: impl Fn(Event) + Send + 'static,
) -> StartResult {
    let Admission {
        stop,
        completion,
        cleanup,
        ..
    } = admission;
    let (started, result) = oneshot::channel();
    // Reserve the recording first, then release the lock while the isolated writer exits.
    if let Some(mut cleanup) = cleanup {
        if cleanup.wait_for(|done| *done).await.is_err() {
            tracing::warn!("GPU test worker disconnected during recording preemption");
        }
    }
    std::thread::spawn(move || {
        let mut session = Session {
            state: state.clone(),
            stop,
            started: Some(started),
            emit: Box::new(emit),
            requested_at: Instant::now(),
            output: RecordingStartedPayload {
                output_path: String::new(),
                width: 0,
                height: 0,
                elapsed_ms: 0,
            },
            workspace: PathBuf::new(),
            paths: Vec::new(),
            durations: Vec::new(),
            retain_parts: false,
            audio_start: None,
            writer_interrupted: Default::default(),
            visible_warning: None,
        };
        let (saved, save) = match session.run(recorder, request, &file_tool) {
            Ok(saved) => {
                let result = saved.result();
                if result.is_ok() {
                    (session.emit)(Event::Finalized(
                        &saved.publication.path().to_string_lossy(),
                    ));
                }
                (Some(saved), result)
            }
            Err(error) => (None, Err(error)),
        };
        let mut gate = state.blocking_write();
        let was_recording = gate.is_recording;
        gate.session_finished(
            &completion.subscribe(),
            saved,
            &save,
            was_recording || !session.paths.is_empty(),
        );
        if let Some(started) = session.started {
            let error = save
                .as_ref()
                .err()
                .map(ToString::to_string)
                .unwrap_or_else(|| CANCELLED.into());
            if started.send(Err(error)).is_err() {
                tracing::debug!("Recording start caller disconnected");
            }
        }
        if was_recording {
            (session.emit)(Event::ClearWarning);
            (session.emit)(Event::Stopped);
        }
        if was_recording || !session.paths.is_empty() {
            if let Err(error) = &save {
                let message = match error {
                    RecordingSaveError::Video(_) => "Could not save the recording. Check the recording folder for recovery files.",
                    RecordingSaveError::Partial => "Only part of the recording was saved. The original segments were kept.",
                    RecordingSaveError::Metadata(_) => "The recording was saved, but some combat markers may be missing.",
                };
                tracing::error!(message, "Recording finalization incomplete");
                (session.emit)(Event::SaveWarning(message));
            }
        }
        completion.send_replace(Some(if !was_recording && session.paths.is_empty() {
            Ok(())
        } else {
            save
        }));
    });
    result
        .await
        .map_err(|_| "The recording worker stopped during startup.".to_owned())?
}
