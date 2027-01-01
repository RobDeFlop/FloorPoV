//! All inputs and native admission share the recording gate. No IPC future owns a session.
use super::{
    applied::{Applied, Capture},
    model::RecordingStartedPayload,
    session::{self, Admission, SavedVideo, StartResult},
    warnings::Warnings,
    RecordingSaveError, RecordingState, SharedRecordingState,
};
use crate::combat_log::{metadata::BoundActivity, watch, CombatTriggerEvent};
use floorpov_recording::{
    Action, Deadline, Input, Mode, Origin, RecordingPolicy, SaveError, SessionId, Settings,
};
use floorpov_storage::save_warnings::{AttemptDetails, SaveReason};
use serde::Serialize;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::{mpsc, oneshot};

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Snapshot {
    revision: u64,
    settings_revision: u64,
    session_id: Option<String>,
    phase: &'static str,
    origin: Option<&'static str>,
    mode: Option<&'static str>,
    pending_start: Option<&'static str>,
    grace_remaining_ms: Option<u64>,
    media: Option<RecordingStartedPayload>,
    player_status: Option<String>,
    watcher_status: Option<String>,
    last_error: Option<String>,
}

struct Active {
    id: SessionId,
    origin: Origin,
    details: AttemptDetails,
    media: Option<RecordingStartedPayload>,
    status: Option<String>,
}

struct Start {
    admission: Admission,
    capture: Capture,
    reply: Option<oneshot::Sender<StartResult>>,
}

enum Work {
    Watch {
        generation: u64,
        folder: Option<String>,
    },
    Start(Box<Start>),
    Grace(Deadline),
    Poll(Deadline),
}

pub(super) struct Controller {
    epoch: Instant,
    revision: u64,
    policy: RecordingPolicy,
    applied: Option<Applied>,
    active: Option<Active>,
    watch_folder: Option<String>,
    generation: u64,
    watcher_status: Option<String>,
    watch_failed: bool,
    last_error: Option<String>,
    work: mpsc::UnboundedSender<Work>,
    updates: mpsc::UnboundedSender<Snapshot>,
    warnings: Warnings,
}

fn mode_name(mode: Mode) -> &'static str {
    match mode {
        Mode::Raid => "raid",
        Mode::MythicPlus => "mythicPlus",
        Mode::Pvp => "pvp",
    }
}

fn activity(mode: Mode, encounter: Option<&str>) -> String {
    match mode {
        Mode::Raid => encounter
            .map(str::trim)
            .filter(|name| {
                !name.is_empty()
                    && name.len() <= 256
                    && !name.contains(['/', '\\'])
                    && !name.chars().any(char::is_control)
            })
            .unwrap_or("Raid"),
        Mode::MythicPlus => "Mythic+",
        Mode::Pvp => "PvP",
    }
    .into()
}

fn reason(error: &str) -> Option<SaveReason> {
    // Publication errors wrap std::io::Error. Never copy a path or worker diagnostic into the notice.
    let (_, code) = error.strip_suffix(')')?.rsplit_once("(os error ")?;
    match code {
        "39" | "112" => Some(SaveReason::DiskFull),
        "5" => Some(SaveReason::AccessDenied),
        "1167" => Some(SaveReason::DriveDisconnected),
        "80" | "183" => Some(SaveReason::AlreadyExists),
        _ => None,
    }
}

impl Controller {
    fn new(
        warnings: Warnings,
        work: mpsc::UnboundedSender<Work>,
        updates: mpsc::UnboundedSender<Snapshot>,
    ) -> Self {
        Self {
            epoch: Instant::now(),
            revision: 0,
            policy: RecordingPolicy::new(Settings {
                auto_record: false,
                min_raid_duration: Duration::ZERO,
            }),
            applied: None,
            active: None,
            watch_folder: None,
            generation: 0,
            watcher_status: None,
            watch_failed: false,
            last_error: None,
            work,
            updates,
            warnings,
        }
    }

    fn send(&self, work: Work) {
        if self.work.send(work).is_err() {
            tracing::error!("Recording worker disconnected");
        }
    }

    fn watch(&mut self) {
        let folder = self
            .applied
            .as_ref()
            .filter(|settings| settings.policy.auto_record || self.active.is_some())
            .filter(|settings| settings.policy.auto_record || !settings.wow_folder.is_empty())
            .map(|settings| settings.wow_folder.clone());
        if self.watch_folder != folder || self.watch_failed {
            self.watch_failed = false;
            self.generation += 1;
            self.watch_folder = folder.clone();
            self.watcher_status = None;
            self.send(Work::Watch {
                generation: self.generation,
                folder,
            });
        }
    }

    fn decide(&mut self, now: Instant, input: Input) -> Vec<Action> {
        let grace = self.policy.grace_deadline();
        let poll = self.policy.wow_poll();
        let actions = self.policy.handle(now.duration_since(self.epoch), input);
        if let Some(deadline) = self
            .policy
            .grace_deadline()
            .filter(|next| Some(*next) != grace)
        {
            self.send(Work::Grace(deadline));
        }
        if let Some(deadline) = self.policy.wow_poll().filter(|next| Some(*next) != poll) {
            self.send(Work::Poll(deadline));
        }
        actions
    }

    fn snapshot(&self, gate: &RecordingState) -> Snapshot {
        let active = self.active.as_ref();
        let mut media = active.and_then(|session| session.media.clone());
        if let (Some(media), Some(start)) = (&mut media, gate.started_at) {
            media.elapsed_ms = gate
                .stop_requested_at()
                .unwrap_or_else(Instant::now)
                .saturating_duration_since(start)
                .as_millis() as u64;
        }
        Snapshot {
            revision: self.revision,
            settings_revision: self
                .applied
                .as_ref()
                .map_or(0, |settings| settings.revision),
            session_id: gate.session_id.clone(),
            phase: match (active, gate.is_recording, gate.is_stopping) {
                (None, _, _) => "idle",
                (_, false, false) => "starting",
                (_, false, true) if gate.stop_requested_at().is_some() => "cancelling",
                (_, true, false) => "recording",
                // A failed startup can flush footage without ever announcing media.
                (_, _, true) => "saving",
            },
            origin: active.map(|a| match a.origin {
                Origin::Manual => "manual",
                Origin::Automatic(_) => "auto",
            }),
            mode: active.and_then(|a| match a.origin {
                Origin::Manual => None,
                Origin::Automatic(mode) => Some(mode_name(mode)),
            }),
            pending_start: self.policy.pending_start().map(mode_name),
            grace_remaining_ms: self.policy.grace_deadline().map(|deadline| {
                deadline.at.saturating_sub(self.epoch.elapsed()).as_millis() as u64
            }),
            media,
            player_status: active.and_then(|a| a.status.clone()),
            watcher_status: self.watcher_status.clone(),
            last_error: self.last_error.clone(),
        }
    }
}

impl RecordingState {
    fn changed(&mut self) {
        if let Some(controller) = self.controller.as_mut() {
            controller.revision += 1;
        }
        if let Some(controller) = &self.controller {
            if controller.updates.send(controller.snapshot(self)).is_err() {
                tracing::debug!("Recording snapshot listener disconnected");
            }
        }
    }

    pub(super) fn apply_settings(&mut self, applied: Applied) {
        if let Some(controller) = self.controller.as_mut() {
            let settings = applied.policy;
            if controller
                .applied
                .as_ref()
                .is_some_and(|previous| previous.wow_folder != applied.wow_folder)
            {
                controller.decide(Instant::now(), Input::ActivitySourceChanged);
            }
            controller.applied = Some(applied);
            if controller.active.is_none() {
                controller.watch();
            }
            self.input(Input::SettingsApplied(settings));
        }
    }

    fn admit(
        &mut self,
        id: SessionId,
        origin: Origin,
        manual: Option<(String, Capture, oneshot::Sender<StartResult>)>,
    ) {
        let Some(controller) = self.controller.as_mut() else {
            return;
        };
        let (session_id, capture, reply) = if let Some((id, capture, reply)) = manual {
            (id, capture, Some(reply))
        } else {
            let Some(applied) = controller.applied.as_ref() else {
                return;
            };
            let mut capture = applied.capture.clone();
            capture.settings.unattended = true;
            (format!("auto-{}", controller.revision + 1), capture, None)
        };
        controller.active = Some(Active {
            id,
            origin,
            details: AttemptDetails {
                time_unix_ms: Some(chrono::Utc::now().timestamp_millis()),
                activity: match origin {
                    Origin::Manual => None,
                    Origin::Automatic(mode) => Some(activity(mode, None)),
                },
                reason: None,
            },
            media: None,
            status: None,
        });
        controller.last_error = None;
        controller.watch();
        let admission = Admission::reserve(self, Some(session_id));
        if let Some(controller) = &self.controller {
            controller.send(Work::Start(Box::new(Start {
                admission,
                capture,
                reply,
            })));
        }
    }

    pub(super) fn manual_start(
        &mut self,
        session_id: Option<String>,
        capture: Option<Capture>,
        settings_revision: Option<u64>,
    ) -> Result<oneshot::Receiver<StartResult>, String> {
        super::ensure_recording_can_start(self)?;
        let controller = self.controller.as_mut().ok_or("Recording is not ready.")?;
        if settings_revision.is_some_and(|revision| {
            controller
                .applied
                .as_ref()
                .is_some_and(|settings| settings.revision != revision)
        }) {
            return Err("Recording settings changed. Try again.".into());
        }
        let capture = capture
            .or_else(|| controller.applied.as_ref().map(|s| s.capture.clone()))
            .ok_or("Check the recording options in Settings.")?;
        let session_id =
            session_id.unwrap_or_else(|| format!("manual-{}", controller.revision + 1));
        let [Action::Start(id, origin)] = controller.decide(Instant::now(), Input::ManualStart)[..]
        else {
            return Err("Recording already in progress".into());
        };
        let (reply, result) = oneshot::channel();
        self.admit(id, origin, Some((session_id, capture, reply)));
        self.changed();
        Ok(result)
    }

    fn input(&mut self, input: Input) {
        self.input_at(Instant::now(), input);
    }

    fn input_at(&mut self, now: Instant, input: Input) {
        let Some(controller) = self.controller.as_mut() else {
            return;
        };
        let epoch = controller.epoch;
        for action in controller.decide(now, input) {
            match action {
                Action::Start(id, origin) => self.admit(id, origin, None),
                Action::Stop(request) => self.stop_at(epoch + request.cutoff),
                Action::CancelStart(_) => self.stop_at(now),
                Action::ConsiderDiscard(_) => tracing::error!("Discard requires native completion"),
            }
        }
        self.changed();
    }

    fn active_session_mut(&mut self) -> Option<&mut Active> {
        self.controller.as_mut()?.active.as_mut()
    }

    fn stop_at(&mut self, at: Instant) {
        if let Some(tx) = self.take_stop_at(at) {
            if let Err(error) = tx.try_send(()) {
                tracing::debug!(%error, "Capture already ended at Stop");
            }
        }
        if let Some(active) = self.active_session_mut() {
            active.status = None;
        }
    }

    pub(super) fn manual_stop(&mut self) {
        if let Some(active) = self.controller.as_ref().and_then(|c| c.active.as_ref()) {
            self.input(Input::ManualStop(active.id));
        } else {
            self.stop_at(Instant::now());
        }
    }

    pub(super) fn quitting(&mut self, quitting: bool) {
        self.starts_blocked_for_quit = quitting;
        self.input(Input::Quitting(quitting));
    }

    pub(super) fn media_started(
        &mut self,
        origin: Instant,
        media: &RecordingStartedPayload,
        bound: Option<BoundActivity>,
    ) {
        let Some(controller) = self.controller.as_mut() else {
            return;
        };
        if let Some(active) = controller.active.as_mut() {
            if active.origin == Origin::Manual && active.details.activity.is_none() {
                active.details.activity =
                    bound.map(|known| activity(known.mode, known.encounter_name.as_deref()));
            }
            active.media = Some(media.clone());
            let input = Input::Started(
                active.id,
                origin.saturating_duration_since(controller.epoch),
            );
            self.input(input);
        }
    }

    pub(super) fn player_status(&mut self, status: Option<String>) {
        let status = status.filter(|_| !self.is_stopping);
        if let Some(active) = self.active_session_mut() {
            active.status = status;
            self.changed();
        }
    }

    pub(super) fn capture_ended(&mut self) {
        if let Some(active) = self.active_session_mut() {
            active.status = None;
            let id = active.id;
            self.input(Input::CaptureEnded(id));
        }
    }

    pub(super) fn session_finished(
        &mut self,
        completion: &super::model::RecordingCompletion,
        mut saved: Option<SavedVideo>,
        result: &Result<(), RecordingSaveError>,
        attempted: bool,
    ) {
        // The channel is native admission identity, independent of optional caller IDs and paths.
        if !self
            .completion
            .as_ref()
            .is_some_and(|current| current.same_channel(completion))
        {
            tracing::warn!("Ignored a stale recording completion");
            return;
        }
        let cancelled = self.stop_requested_at().is_some();
        *self = Self {
            controller: self.controller.take(),
            combat_watch: self.combat_watch.clone(),
            starts_blocked_for_quit: self.starts_blocked_for_quit,
            diagnostics: std::mem::take(&mut self.diagnostics),
            ..Default::default()
        };
        let Some(controller) = self.controller.as_mut() else {
            return;
        };
        let Some(mut active) = controller.active.take() else {
            return;
        };
        let input = if attempted {
            let outcome = result
                .as_ref()
                .map_err(|error| match error {
                    RecordingSaveError::Video(message) => {
                        active.details.reason = reason(message);
                        SaveError::NoVideo
                    }
                    RecordingSaveError::Partial => SaveError::PartialVideo,
                    RecordingSaveError::Metadata(_) => SaveError::MetadataFailed,
                })
                .copied();
            Input::Completed(active.id, outcome)
        } else {
            if !cancelled {
                controller.last_error = result.as_ref().err().map(ToString::to_string);
            }
            Input::StartRejected(active.id)
        };
        let actions = controller.decide(Instant::now(), input);
        for warning in controller.policy.take_warnings() {
            if warning.session != active.id {
                continue;
            }
            if let Some(video) = saved.take() {
                controller.warnings.entry(video.publication, video.flags);
            } else if warning.error == SaveError::NoVideo {
                controller.warnings.missing(active.details.clone());
            }
        }
        let mut next = None;
        for action in actions {
            match action {
                Action::ConsiderDiscard(id) if active.id == id && result.is_ok() => {
                    if let Some(video) = saved
                        .take()
                        .filter(|video| video.flags == Default::default())
                    {
                        video.publication.discard_short_pull();
                    }
                }
                Action::Start(id, origin) => next = Some((id, origin)),
                _ => tracing::warn!(?action, "Unexpected completion action"),
            }
        }
        if let Some((id, origin)) = next {
            self.admit(id, origin, None);
        } else {
            controller.watch();
        }
        self.changed();
    }

    pub(crate) fn combat_trigger(&mut self, generation: u64, event: &CombatTriggerEvent) {
        let Some(controller) = self
            .controller
            .as_ref()
            .filter(|c| c.generation == generation)
        else {
            return;
        };
        let mode = match event.mode.as_str() {
            "raid" => Mode::Raid,
            "mythicPlus" => Mode::MythicPlus,
            "pvp" => Mode::Pvp,
            _ => return,
        };
        match event.trigger_type.as_str() {
            "start" => {
                // A repull can still continue the current raid. Never start or queue
                // another session from a retired watch that cannot supply its end.
                let repull = mode == Mode::Raid
                    && controller
                        .active
                        .as_ref()
                        .is_some_and(|session| session.origin == Origin::Automatic(Mode::Raid))
                    && controller.policy.grace_deadline().is_some();
                let selected = controller
                    .applied
                    .as_ref()
                    .map(|settings| &settings.wow_folder);
                if controller.watch_failed {
                    return;
                }
                let eligible_source = repull || controller.watch_folder.as_ref() == selected;
                if eligible_source {
                    self.input(Input::ActivityStarted(mode));
                }
                // A retained watch still describes the manual recording. Once Stop wins
                // the gate, even a new eligible start belongs only to the next attempt.
                if self.is_stopping {
                    return;
                }
                if let Some(active) = self.active_session_mut() {
                    if active.origin == Origin::Manual
                        || (eligible_source && active.origin == Origin::Automatic(mode))
                    {
                        active.details.activity =
                            Some(activity(mode, event.encounter_name.as_deref()));
                    }
                }
            }
            "end" => self.input(Input::ActivityEnded(mode)),
            _ => {}
        }
    }

    pub(crate) fn watcher_failed(&mut self, generation: u64) {
        self.watcher_unavailable(generation, "Combat log watcher stopped.".into());
    }

    pub(crate) fn watcher_unavailable(&mut self, generation: u64, message: String) {
        if let Some(controller) = self
            .controller
            .as_mut()
            .filter(|c| c.generation == generation)
        {
            controller.watch_failed = true;
            controller.watcher_status = Some(message);
            self.input(Input::ActivitySourceChanged);
        }
    }

    pub(crate) fn watcher_status(&mut self, generation: u64, status: Option<String>) {
        if let Some(controller) = self
            .controller
            .as_mut()
            .filter(|c| c.generation == generation)
        {
            controller.watcher_status = status;
            self.changed();
        }
    }
}

#[tauri::command]
pub(crate) async fn get_recording_snapshot(
    state: tauri::State<'_, SharedRecordingState>,
) -> Result<Snapshot, String> {
    let gate = state.read().await;
    gate.controller
        .as_ref()
        .map(|c| c.snapshot(&gate))
        .ok_or_else(|| "Recording is not ready.".into())
}

pub(crate) fn install(app: &AppHandle) -> Result<(), tauri::Error> {
    let warnings = super::warnings::install(app)?;
    let saved = super::applied::install(app)?;
    run(app, warnings, Applied::parse(saved));
    Ok(())
}

pub(super) fn run(app: &AppHandle, warnings: Warnings, applied: Result<Applied, String>) {
    let state = app.state::<SharedRecordingState>().inner().clone();
    let (work, mut jobs) = mpsc::unbounded_channel();
    let (updates, mut snapshots) = mpsc::unbounded_channel();
    let controller = Controller::new(warnings, work, updates);
    let epoch = controller.epoch;
    let combat_watch = {
        let mut gate = state.blocking_write();
        gate.controller = Some(controller);
        match applied {
            Ok(settings) => gate.apply_settings(settings),
            Err(error) => {
                tracing::error!(%error, "Automatic recording disabled: invalid saved settings")
            }
        }
        gate.combat_watch.clone()
    };
    let emitter = app.clone();
    tauri::async_runtime::spawn(async move {
        while let Some(snapshot) = snapshots.recv().await {
            if let Err(error) = emitter.emit("recording-snapshot", snapshot) {
                tracing::warn!(%error, "Could not deliver recording state");
            }
        }
    });
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let mut watch_error = None;
        while let Some(job) = jobs.recv().await {
            let state = state.clone();
            let app = app.clone();
            match job {
                Work::Watch { generation, folder } => {
                    watch_error = watch::configure(&combat_watch, app, generation, folder)
                        .await
                        .err();
                    if let Some(error) = &watch_error {
                        tracing::warn!(%error, "Combat watch unavailable");
                        state.write().await.watcher_failed(generation);
                    }
                }
                Work::Start(job) => {
                    let Start {
                        admission,
                        capture,
                        reply,
                    } = *job;
                    let error = watch_error.clone();
                    tauri::async_runtime::spawn(async move {
                        let result = if let Some(error) = error {
                            admission.reject(&state, error).await
                        } else {
                            session::start_windows_recording(
                                app,
                                state,
                                capture.settings,
                                capture.folder,
                                capture.max_bytes,
                                admission,
                            )
                            .await
                        };
                        if let Some(reply) = reply {
                            if reply.send(result).is_err() {
                                tracing::debug!("Manual start caller disconnected");
                            }
                        }
                    });
                }
                Work::Grace(deadline) | Work::Poll(deadline) => {
                    tauri::async_runtime::spawn(async move {
                        tokio::time::sleep_until((epoch + deadline.at).into()).await;
                        let input = if matches!(job, Work::Poll(_)) {
                            if state
                                .read()
                                .await
                                .controller
                                .as_ref()
                                .and_then(|c| c.policy.wow_poll())
                                != Some(deadline)
                            {
                                return;
                            }
                            let running =
                                tauri::async_runtime::spawn_blocking(super::is_wow_process_running)
                                    .await
                                    .unwrap_or_else(|error| {
                                        tracing::warn!(%error, "Could not check the WoW process");
                                        true
                                    });
                            Input::WowChecked {
                                poll: deadline,
                                running,
                            }
                        } else {
                            Input::GraceElapsed(deadline)
                        };
                        state.write().await.input(input);
                    });
                }
            }
        }
    });
}

#[cfg(test)]
mod tests;
