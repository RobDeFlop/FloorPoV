//! Rust grants one main-window prompt at a time. Only proof of presentation or
//! a fresh probe response extends its lifetime, never a polling read or a reply.
use super::AppExitState;
use crate::tray;
use serde::{Deserialize, Serialize};
use std::time::Duration;
use tauri::{AppHandle, Emitter, EventTarget, Manager, WebviewWindow};
use tokio::sync::oneshot;
use tokio::time::{timeout_at, Instant};

const PROBE_INTERVAL: Duration = Duration::from_secs(1);
const GRACE: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Serialize)]
#[serde(tag = "kind", rename_all_fields = "camelCase")]
enum NoticeEvent {
    Request { attempt_id: u32 },
    Probe { attempt_id: u32, probe: u32 },
    Withdraw { attempt_id: u32 },
}

#[derive(Debug, Deserialize, PartialEq, Eq)]
pub(crate) enum Choice {
    StayOpen,
    QuitAnyway,
}

#[derive(Deserialize)]
#[serde(tag = "kind")]
pub(crate) enum Response {
    Check,
    Presented,
    Withdrawn,
    Alive { probe: u32 },
    Reply { choice: Choice },
}

#[derive(Debug, PartialEq, Eq)]
enum Outcome {
    Answer(Choice),
    Unavailable,
}

#[derive(Default)]
pub(super) struct Prompt {
    last_id: u32,
    active: Option<Attempt>,
    recovery: Recovery,
}

#[derive(Default)]
struct Recovery {
    pending_withdrawal: Option<u32>,
    hidden: bool,
    dialog_open: bool,
    retry_scheduled: bool,
}

#[derive(Debug, PartialEq, Eq)]
enum RecoveryStep {
    Withdraw(u32),
    Restore,
}

impl Recovery {
    fn next_step(&self) -> Option<RecoveryStep> {
        if self.dialog_open {
            return None;
        }
        if let Some(id) = self.pending_withdrawal {
            return Some(RecoveryStep::Withdraw(id));
        }
        self.hidden.then_some(RecoveryStep::Restore)
    }

    fn schedule_retry(&mut self) -> bool {
        if self.retry_scheduled || self.next_step().is_none() {
            return false;
        }
        self.retry_scheduled = true;
        true
    }
}

#[derive(PartialEq, Eq)]
enum Presentation {
    Requested,
    Granted,
    Presented,
}

struct Attempt {
    deadline: Instant,
    presentation: Presentation,
    probe: u32,
    answered_probe: u32,
    result: oneshot::Sender<Outcome>,
}

impl Prompt {
    fn begin(&mut self, now: Instant) -> Option<(u32, oneshot::Receiver<Outcome>)> {
        if self.active.is_some() {
            return None;
        }
        self.last_id = self.last_id.checked_add(1)?;
        let (result, receive) = oneshot::channel();
        self.active = Some(Attempt {
            deadline: now + GRACE,
            presentation: Presentation::Requested,
            probe: 0,
            answered_probe: 0,
            result,
        });
        Some((self.last_id, receive))
    }

    fn finish(&mut self, outcome: Outcome) -> bool {
        let Some(attempt) = self.active.take() else {
            return false;
        };
        if outcome == Outcome::Unavailable && attempt.presentation != Presentation::Requested {
            self.recovery.pending_withdrawal = Some(self.last_id);
        }
        if attempt.result.send(outcome).is_err() {
            tracing::debug!("Quit no longer waiting for a notice decision");
        }
        true
    }

    pub(super) fn cancel_granted(&mut self) -> bool {
        // The modal can already be visible while Presented is still in transit.
        if self
            .active
            .as_ref()
            .is_none_or(|attempt| attempt.presentation == Presentation::Requested)
        {
            return false;
        }
        // Unlike a renderer reply, a native close does not remove the DOM.
        self.recovery.pending_withdrawal = Some(self.last_id);
        self.finish(Outcome::Answer(Choice::StayOpen))
    }

    fn current(&mut self, now: Instant) -> Option<&mut Attempt> {
        // A resumed renderer can race the timer. Check expiry under the same lock as consent.
        if now >= self.active.as_ref()?.deadline {
            self.finish(Outcome::Unavailable);
            return None;
        }
        self.active.as_mut()
    }

    fn next_probe(&mut self, now: Instant) -> Option<(NoticeEvent, Instant)> {
        let attempt_id = self.last_id;
        let attempt = self.current(now)?;
        attempt.probe += 1;
        let event = NoticeEvent::Probe {
            attempt_id,
            probe: attempt.probe,
        };
        Some((event, attempt.deadline))
    }

    fn respond(&mut self, label: &str, id: u32, response: Response, now: Instant) -> bool {
        if label != "main" {
            return false;
        }
        if matches!(response, Response::Withdrawn) {
            if self.recovery.pending_withdrawal != Some(id) {
                return false;
            }
            self.recovery.pending_withdrawal = None;
            return true;
        }
        if self.last_id != id {
            return false;
        }
        let Some(attempt) = self.current(now) else {
            return false;
        };
        match response {
            Response::Check if attempt.presentation == Presentation::Requested => {
                attempt.presentation = Presentation::Granted;
            }
            Response::Presented if attempt.presentation != Presentation::Presented => {
                attempt.presentation = Presentation::Presented;
                attempt.deadline = now + GRACE;
            }
            Response::Alive { probe }
                if attempt.presentation == Presentation::Presented
                    && probe > attempt.answered_probe
                    && probe <= attempt.probe =>
            {
                attempt.answered_probe = probe;
                attempt.deadline = now + GRACE;
            }
            Response::Reply { choice } => {
                return (attempt.presentation == Presentation::Presented
                    || choice == Choice::StayOpen)
                    && self.finish(Outcome::Answer(choice));
            }
            _ => (),
        }
        true
    }
}

#[tauri::command]
pub(crate) fn quit_notice_response(
    window: WebviewWindow,
    state: tauri::State<'_, AppExitState>,
    attempt_id: u32,
    response: Response,
) -> bool {
    let withdrawn = matches!(response, Response::Withdrawn);
    let accepted = state
        .notices()
        .respond(window.label(), attempt_id, response, Instant::now());
    if withdrawn && accepted {
        recover(window.app_handle());
    }
    accepted
}

fn send(app: &AppHandle, event: NoticeEvent) -> bool {
    if app.get_webview_window("main").is_none() {
        return false;
    }
    match app.emit_to(
        EventTarget::webview_window("main"),
        "quit-unsaved-notices",
        event,
    ) {
        Ok(()) => true,
        Err(error) => {
            tracing::warn!(%error, "Could not reach the main window for quit confirmation");
            false
        }
    }
}

pub(super) async fn confirm_loss(app: &AppHandle) -> bool {
    tray::show_main_window(app);
    match ask_webview(&app.state(), |event| send(app, event)).await {
        Outcome::Answer(choice) => choice == Choice::QuitAnyway,
        Outcome::Unavailable => native_confirmation(app).await,
    }
}

async fn ask_webview(state: &AppExitState, send: impl Fn(NoticeEvent) -> bool) -> Outcome {
    let now = Instant::now();
    let (attempt_id, mut result) = {
        let mut prompt = state.notices();
        // A later tray quit can arrive before a suspended renderer has recovered.
        if prompt.recovery.hidden || prompt.recovery.pending_withdrawal.is_some() {
            return Outcome::Unavailable;
        }
        let Some(attempt) = prompt.begin(now) else {
            return Outcome::Answer(Choice::StayOpen);
        };
        attempt
    };
    let mut next = Some((NoticeEvent::Request { attempt_id }, now + GRACE));
    let outcome = loop {
        let Some((event, deadline)) = next else {
            break result.await;
        };
        if !send(event) {
            state.notices().finish(Outcome::Unavailable);
            break result.await;
        }
        let wake = deadline.min(Instant::now() + PROBE_INTERVAL);
        if let Ok(answer) = timeout_at(wake, &mut result).await {
            break answer;
        }
        next = state.notices().next_probe(Instant::now());
    };
    // The sender was removed under the lock before either presentation can proceed.
    send(NoticeEvent::Withdraw { attempt_id });
    outcome.unwrap_or(Outcome::Answer(Choice::StayOpen))
}

#[cfg(not(windows))]
async fn native_confirmation(_: &AppHandle) -> bool {
    false
}

#[cfg(windows)]
mod surface;

#[cfg(windows)]
pub(super) fn recover(app: &AppHandle) {
    let state = app.state::<AppExitState>();
    if state.notices().recovery.next_step().is_some() {
        surface::schedule_recovery(app);
    }
}

#[cfg(not(windows))]
pub(super) fn recover(_: &AppHandle) {}

#[cfg(windows)]
async fn native_confirmation(app: &AppHandle) -> bool {
    let handle = app.clone();
    let (answer, result) = oneshot::channel();
    if let Err(error) = app.run_on_main_thread(move || {
        let accepted = surface::confirm(&handle);
        if answer.send(accepted).is_err() {
            tracing::debug!("Quit no longer waiting for Windows confirmation");
        }
    }) {
        tracing::error!(%error, "Could not open Windows quit confirmation");
        return false;
    }
    matches!(result.await, Ok(true))
}

#[cfg(windows)]
const STAY_OPEN: i32 = 100;
#[cfg(windows)]
const QUIT_ANYWAY: i32 = 101;

#[cfg(windows)]
fn windows_dialog(owner: windows_sys::Win32::Foundation::HWND) -> bool {
    use windows_sys::core::w;
    use windows_sys::Win32::UI::Controls::{
        TaskDialogIndirect, TASKDIALOGCONFIG, TASKDIALOGCONFIG_0, TASKDIALOG_BUTTON,
        TDF_ALLOW_DIALOG_CANCELLATION, TD_WARNING_ICON,
    };
    let buttons = [
        TASKDIALOG_BUTTON {
            nButtonID: STAY_OPEN,
            pszButtonText: w!("Stay open"),
        },
        TASKDIALOG_BUTTON {
            nButtonID: QUIT_ANYWAY,
            pszButtonText: w!("Quit anyway"),
        },
    ];
    let config = TASKDIALOGCONFIG {
        cbSize: size_of::<TASKDIALOGCONFIG>() as u32,
        hwndParent: owner,
        dwFlags: TDF_ALLOW_DIALOG_CANCELLATION,
        pszWindowTitle: w!("Save notices not saved"),
        Anonymous1: TASKDIALOGCONFIG_0 { pszMainIcon: TD_WARNING_ICON },
        pszContent: w!("FloorPoV could not save all recording notices. If you quit now, unsaved notices will be lost."),
        cButtons: buttons.len() as u32,
        pButtons: buttons.as_ptr(),
        nDefaultButton: STAY_OPEN,
        ..Default::default()
    };
    let mut clicked = 0;
    // The UI thread owns the parent. Strings are static and buttons live through the modal call.
    let status = unsafe {
        TaskDialogIndirect(
            &config,
            &mut clicked,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    if status != 0 {
        tracing::error!(status, "Windows quit confirmation failed");
    }
    confirmed(status, clicked)
}

#[cfg(windows)]
fn confirmed(status: i32, clicked: i32) -> bool {
    status == 0 && clicked == QUIT_ANYWAY
}

#[cfg(test)]
mod tests;
