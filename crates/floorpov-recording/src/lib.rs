//! Recording decisions only. Feed inputs in order, with times relative to one monotonic origin.

use std::time::Duration;

const STOP_GRACE: Duration = Duration::from_secs(5);
const WOW_POLL_INTERVAL: Duration = Duration::from_secs(3);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Raid,
    MythicPlus,
    Pvp,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    Manual,
    Automatic(Mode),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SessionId(u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Deadline {
    pub at: Duration,
    token: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StopRequest {
    pub session: SessionId,
    pub cutoff: Duration,
    token: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaveError {
    PartialVideo,
    MetadataFailed,
    NoVideo,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SaveWarning {
    pub session: SessionId,
    pub error: SaveError,
}

#[derive(Clone, Copy, Debug)]
pub struct Settings {
    pub auto_record: bool,
    pub min_raid_duration: Duration,
}

#[derive(Clone, Copy, Debug)]
pub enum Input {
    SettingsApplied(Settings),
    /// A queued activity cannot follow a different source of matching ends.
    ActivitySourceChanged,
    Quitting(bool),
    ManualStart,
    ManualStop(SessionId),
    ActivityStarted(Mode),
    ActivityEnded(Mode),
    GraceElapsed(Deadline),
    WowChecked {
        poll: Deadline,
        running: bool,
    },
    /// Native acceptance with the media origin, excluding startup probes.
    Started(SessionId, Duration),
    StartRejected(SessionId),
    /// Capture ended with a save attempt, including footage flushed before acceptance.
    /// A startup failure without footage uses StartRejected instead.
    CaptureEnded(SessionId),
    /// A definitive rejection, not an unanswered request or a UI timeout.
    StopRejected(StopRequest),
    /// Native work has ended and the recorder is available, even on a save error.
    Completed(SessionId, Result<(), SaveError>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Start(SessionId, Origin),
    CancelStart(SessionId),
    Stop(StopRequest),
    /// Storage must still verify ownership and the exact published file.
    ConsiderDiscard(SessionId),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum StopReason {
    Manual,
    Automatic,
    CancelledStart,
}

#[derive(Clone, Copy)]
enum Phase {
    Starting,
    Cancelling {
        cutoff: Duration,
    },
    Recording {
        media_start: Duration,
    },
    Saving,
    Stopping {
        request: StopRequest,
        reason: StopReason,
        media_start: Duration,
        short_raid: bool,
    },
}

struct Session {
    id: SessionId,
    origin: Origin,
    phase: Phase,
    pending: Option<Mode>,
    grace: Option<Deadline>,
    wow_poll: Option<Deadline>,
    wow_missing: bool,
}

impl Session {
    fn record(&mut self, media_start: Duration, poll_at: Duration, token: u64) {
        self.phase = Phase::Recording { media_start };
        if matches!(self.origin, Origin::Automatic(_)) {
            self.wow_poll = Some(Deadline { at: poll_at, token });
        }
    }
}

pub struct RecordingPolicy {
    settings: Settings,
    quitting: bool,
    sequence: u64,
    session: Option<Session>,
    warnings: Vec<SaveWarning>,
}

impl RecordingPolicy {
    pub fn new(settings: Settings) -> Self {
        Self {
            settings,
            quitting: false,
            sequence: 0,
            session: None,
            warnings: Vec::new(),
        }
    }

    pub fn grace_deadline(&self) -> Option<Deadline> {
        self.session.as_ref()?.grace
    }

    pub fn wow_poll(&self) -> Option<Deadline> {
        self.session.as_ref()?.wow_poll
    }

    pub fn pending_start(&self) -> Option<Mode> {
        self.session.as_ref()?.pending
    }

    /// Transfer new failures to durable storage without retaining a second history.
    pub fn take_warnings(&mut self) -> Vec<SaveWarning> {
        std::mem::take(&mut self.warnings)
    }

    /// Replaying warnings does not replay the actions from completion.
    pub fn warnings(&self) -> &[SaveWarning] {
        &self.warnings
    }

    pub fn dismiss_missing_videos(&mut self) {
        self.warnings
            .retain(|warning| warning.error != SaveError::NoVideo);
    }

    #[must_use]
    pub fn handle(&mut self, now: Duration, input: Input) -> Vec<Action> {
        // Distinguish callbacks even if two requests share a clock tick.
        self.sequence += 1;
        let token = self.sequence;
        match input {
            Input::SettingsApplied(settings) => self.settings = settings,
            Input::Quitting(quitting) => self.quitting = quitting,
            _ => {}
        }
        let can_auto_start = self.settings.auto_record && !self.quitting;
        let Some(current) = &mut self.session else {
            return match input {
                Input::ManualStart if !self.quitting => vec![self.start(Origin::Manual)],
                Input::ActivityStarted(mode) if can_auto_start => {
                    vec![self.start(Origin::Automatic(mode))]
                }
                _ => vec![],
            };
        };
        if !can_auto_start || matches!(input, Input::ActivitySourceChanged) {
            current.pending = None;
        }
        match (input, current.phase) {
            (Input::ActivityStarted(Mode::Raid), Phase::Recording { .. })
                if self.settings.auto_record && current.origin == Origin::Automatic(Mode::Raid) =>
            {
                current.grace = None;
            }
            (Input::ActivityStarted(mode), Phase::Recording { .. })
                if can_auto_start
                    && mode != Mode::Raid
                    && matches!(current.origin, Origin::Automatic(_)) =>
            {
                current.pending = Some(mode);
                return self.stop(now, StopReason::Automatic);
            }
            (Input::CaptureEnded(id), Phase::Starting | Phase::Recording { .. })
                if current.id == id =>
            {
                current.phase = Phase::Saving;
                current.grace = None;
                current.wow_poll = None;
            }
            (Input::ActivityStarted(mode), Phase::Saving)
                if can_auto_start && mode != Mode::Raid =>
            {
                current.pending = Some(mode);
            }
            (Input::ActivityStarted(mode), Phase::Stopping { reason, .. })
                if can_auto_start && reason != StopReason::CancelledStart && mode != Mode::Raid =>
            {
                current.pending = Some(mode);
            }
            (Input::ActivityEnded(mode), Phase::Starting)
                if current.origin == Origin::Automatic(mode) =>
            {
                return self.stop(now, StopReason::CancelledStart)
            }
            (Input::ActivityEnded(mode), phase) if self.settings.auto_record => {
                if current.pending == Some(mode) {
                    current.pending = None;
                }
                if matches!(phase, Phase::Recording { .. })
                    && current.origin == Origin::Automatic(mode)
                    && current.grace.is_none()
                {
                    current.grace = Some(Deadline {
                        at: now + STOP_GRACE,
                        token,
                    });
                }
            }
            (Input::ManualStop(id), _) if current.id == id => {
                return self.stop(now, StopReason::Manual)
            }
            (Input::Quitting(true), Phase::Starting) => {
                return self.stop(now, StopReason::CancelledStart)
            }
            (Input::Started(id, media_start), Phase::Starting) if current.id == id => {
                current.record(media_start, now, token);
            }
            (Input::Started(id, media_start), Phase::Cancelling { cutoff }) if current.id == id => {
                // The early cancellation may have missed native admission.
                current.phase = Phase::Recording { media_start };
                return self.stop(cutoff, StopReason::CancelledStart);
            }
            (Input::StartRejected(id), Phase::Starting | Phase::Cancelling { .. })
                if current.id == id =>
            {
                self.session = None;
            }
            (
                Input::StopRejected(rejected),
                Phase::Stopping {
                    request,
                    media_start,
                    ..
                },
            ) if rejected == request => {
                current.record(media_start, now + WOW_POLL_INTERVAL, token);
            }
            (Input::GraceElapsed(deadline), Phase::Recording { .. })
                if current.grace == Some(deadline) && now >= deadline.at =>
            {
                return self.stop(now, StopReason::Automatic);
            }
            (Input::WowChecked { poll, running }, Phase::Recording { .. })
                if current.wow_poll == Some(poll) && now >= poll.at =>
            {
                if !running && current.wow_missing {
                    return self.stop(now, StopReason::Automatic);
                }
                current.wow_missing = !running;
                current.wow_poll = Some(Deadline {
                    at: now + WOW_POLL_INTERVAL,
                    token,
                });
            }
            (Input::Completed(id, result), _) if current.id == id => return self.complete(result),
            _ => {}
        }
        vec![]
    }

    fn complete(&mut self, result: Result<(), SaveError>) -> Vec<Action> {
        let Some(session) = self.session.take() else {
            return vec![];
        };
        if let Err(error) = result {
            self.warnings.push(SaveWarning {
                session: session.id,
                error,
            });
        }
        // A rejected Stop retains the pending mode only for a retry on that recording.
        let short_raid = match session.phase {
            Phase::Stopping { short_raid, .. } => short_raid,
            Phase::Saving => false,
            _ => return vec![],
        };
        let mut actions = Vec::new();
        if short_raid && result.is_ok() {
            actions.push(Action::ConsiderDiscard(session.id));
        }
        if let Some(mode) = session.pending {
            actions.push(self.start(Origin::Automatic(mode)));
        }
        actions
    }

    fn start(&mut self, origin: Origin) -> Action {
        let id = SessionId(self.sequence);
        self.session = Some(Session {
            id,
            origin,
            phase: Phase::Starting,
            pending: None,
            grace: None,
            wow_poll: None,
            wow_missing: false,
        });
        Action::Start(id, origin)
    }

    fn stop(&mut self, cutoff: Duration, reason: StopReason) -> Vec<Action> {
        let Some(current) = &mut self.session else {
            return vec![];
        };
        match current.phase {
            Phase::Starting => {
                current.phase = Phase::Cancelling { cutoff };
                vec![Action::CancelStart(current.id)]
            }
            Phase::Recording { media_start } => {
                if reason == StopReason::Manual {
                    current.pending = None;
                }
                current.grace = None;
                current.wow_poll = None;
                let request = StopRequest {
                    session: current.id,
                    cutoff,
                    token: self.sequence,
                };
                let short_raid = reason == StopReason::Automatic
                    && current.origin == Origin::Automatic(Mode::Raid)
                    && cutoff
                        .checked_sub(media_start)
                        .is_some_and(|duration| duration < self.settings.min_raid_duration);
                current.phase = Phase::Stopping {
                    request,
                    reason,
                    media_start,
                    short_raid,
                };
                vec![Action::Stop(request)]
            }
            _ => vec![],
        }
    }
}
