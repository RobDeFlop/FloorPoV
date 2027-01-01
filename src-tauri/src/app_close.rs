//! Coordinates closing the window and quitting from the tray.

pub(crate) mod notices;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use tauri::{AppHandle, Manager};
use tauri_plugin_dialog::{
    DialogExt, MessageDialogBuilder, MessageDialogButtons, MessageDialogKind, MessageDialogResult,
};
use tokio::sync::oneshot;

use crate::recording::{self, RecordingOnQuit, RecordingSaveError, SharedRecordingState};
use crate::tray;

const STOP_AND_QUIT: &str = "Stop recording and quit";

#[derive(Default)]
pub(crate) struct AppExitState {
    allow_exit: AtomicBool,
    close_dispatch: Mutex<CloseDispatch>,
    notices: Mutex<notices::Prompt>,
}

impl AppExitState {
    pub(crate) fn allows_exit(&self) -> bool {
        self.allow_exit.load(Ordering::Relaxed)
    }

    fn request(&self, request: &CloseRequest) -> bool {
        if matches!(request, CloseRequest::MainWindow) && self.notices().cancel_granted() {
            return false;
        }
        self.close_dispatch().request(request)
    }

    fn notices(&self) -> MutexGuard<'_, notices::Prompt> {
        self.notices.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn close_dispatch(&self) -> MutexGuard<'_, CloseDispatch> {
        self.close_dispatch
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

pub(crate) enum CloseRequest {
    MainWindow,
    TrayQuit,
}

#[derive(Default)]
enum CloseDispatch {
    #[default]
    Idle,
    ClosingWindow,
    ClosingWindowThenQuit,
    Quitting,
}

impl CloseDispatch {
    fn request(&mut self, request: &CloseRequest) -> bool {
        match (&*self, request) {
            (Self::Idle, CloseRequest::MainWindow) => {
                *self = Self::ClosingWindow;
                true
            }
            (Self::Idle, CloseRequest::TrayQuit) => {
                self.begin_quit();
                true
            }
            (Self::ClosingWindow, CloseRequest::TrayQuit) => {
                *self = Self::ClosingWindowThenQuit;
                false
            }
            _ => false,
        }
    }

    fn begin_quit(&mut self) {
        // If the window close already quits, consume any queued Tray Quit in this attempt.
        *self = Self::Quitting;
    }

    fn finish_and_take_queued_quit(&mut self) -> bool {
        if matches!(self, Self::ClosingWindowThenQuit) {
            self.begin_quit();
            true
        } else {
            *self = Self::Idle;
            false
        }
    }
}

pub(crate) fn request_close(app: &AppHandle, request: CloseRequest) {
    if !app.state::<AppExitState>().request(&request) {
        return;
    }

    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        match request {
            CloseRequest::MainWindow => close_main_window(app).await,
            CloseRequest::TrayQuit => quit_app(app).await,
        }
    });
}

async fn close_main_window(app: AppHandle) {
    // Read the saved preference, not the settings form or the store's unsaved cache.
    let settings_app = app.clone();
    match tauri::async_runtime::spawn_blocking(move || {
        crate::settings::read_saved_close_to_tray(&settings_app)
    })
    .await
    {
        Ok(true) => schedule_close_action(&app, CloseAction::Hide),
        Ok(false) => {
            app.state::<AppExitState>().close_dispatch().begin_quit();
            quit_app(app).await;
        }
        Err(error) => {
            tracing::error!("Could not check close-to-tray preference: {error}");
            show_close_error(
                app,
                "Could not close FloorPoV. Try closing the window again.",
                "Window not closed",
            );
        }
    }
}

async fn quit_app(app: AppHandle) {
    let state = app.state::<SharedRecordingState>();
    let completion = match recording::prepare_for_window_quit(&state).await {
        RecordingOnQuit::Idle => {
            finish_quit(&app).await;
            return;
        }
        RecordingOnQuit::Capturing(completion) => {
            if !confirm_stop_and_quit(&app).await {
                cancel_quit(&app).await;
                finish_close_request(&app);
                return;
            }
            completion
        }
        RecordingOnQuit::Saving(completion) => completion,
    };

    match recording::save_before_window_quit(&state, completion).await {
        Ok(()) => finish_quit(&app).await,
        Err(error) => {
            tracing::error!("Cannot quit after recording save failed: {error}");
            cancel_quit(&app).await;
            let (message, title) = match error {
                RecordingSaveError::Video(_) => (
                    "Could not save the recording. FloorPoV will stay open.",
                    "Recording not saved",
                ),
                RecordingSaveError::Partial => (
                    "Only part of the recording was saved. The original segments were kept.",
                    "Incomplete recording",
                ),
                RecordingSaveError::Metadata(_) => (
                    "The video was saved, but recent combat markers could not be saved. FloorPoV will stay open.",
                    "Combat markers not saved",
                ),
            };
            show_close_error(app, message, title);
        }
    }
}

async fn finish_quit(app: &AppHandle) {
    let warnings = app.state::<recording::warnings::Warnings>();
    let may_exit = match warnings.flush_for_quit().await {
        Ok(false) => true,
        Ok(true) => notices::confirm_loss(app).await,
        Err(error) => {
            tracing::error!(%error, "Could not check for pending save warnings before quit");
            false
        }
    };
    if may_exit {
        schedule_close_action(app, CloseAction::Quit);
    } else {
        cancel_quit(app).await;
        tray::show_main_window(app);
        finish_close_request(app);
        notices::recover(app);
    }
}

fn close_dialog(app: &AppHandle, message: &str) -> MessageDialogBuilder<tauri::Wry> {
    // Tray Quit can prompt while the dialog's parent is hidden or minimized.
    tray::show_main_window(app);
    let dialog = app.dialog().message(message);
    match app.get_webview_window("main") {
        Some(window) => dialog.parent(&window),
        None => dialog,
    }
}

fn show_close_error(app: AppHandle, message: &str, title: &str) {
    close_dialog(&app, message)
        .title(title)
        .kind(MessageDialogKind::Error)
        .show(move |_| finish_close_request(&app));
}

async fn confirm_stop_and_quit(app: &AppHandle) -> bool {
    let (answer_tx, answer_rx) = oneshot::channel();
    close_dialog(
        app,
        "A recording is in progress. Stop and save it before quitting?",
    )
    .title("Recording in progress")
    .kind(MessageDialogKind::Warning)
    .buttons(MessageDialogButtons::OkCancelCustom(
        STOP_AND_QUIT.to_string(),
        "Keep recording".to_string(),
    ))
    .show_with_result(move |answer| {
        if answer_tx.send(answer).is_err() {
            tracing::debug!("App close no longer awaiting confirmation");
        }
    });

    matches!(answer_rx.await, Ok(MessageDialogResult::Custom(button)) if button == STOP_AND_QUIT)
}

enum CloseAction {
    Hide,
    Quit,
}

fn schedule_close_action(app: &AppHandle, action: CloseAction) {
    let handle = app.clone();
    if let Err(error) = app.run_on_main_thread(move || match action {
        CloseAction::Hide => match tray::hide_main_window(&handle) {
            Ok(()) => finish_close_request(&handle),
            Err(error) => {
                tracing::warn!("Could not close to tray: {error}");
                show_close_error(
                    handle,
                    "Could not close FloorPoV. Try closing the window again.",
                    "Window not closed",
                );
            }
        },
        CloseAction::Quit => {
            restore_playback_before_quit(&handle);
            handle
                .state::<AppExitState>()
                .allow_exit
                .store(true, Ordering::Relaxed);
            handle.exit(0);
        }
    }) {
        tracing::error!("Could not schedule app close: {error}");
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            cancel_quit(&app).await;
            finish_close_request(&app);
            notices::recover(&app);
        });
    }
}

fn restore_playback_before_quit(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        // Let the window-state plugin save the windowed placement on exit.
        if let Err(error) = crate::playback_window::exit_playback_fullscreen(window, app.state()) {
            tracing::warn!("Could not restore playback window before quitting: {error}");
        }
    }
}

async fn cancel_quit(app: &AppHandle) {
    recording::cancel_window_quit(&app.state::<SharedRecordingState>()).await;
}

fn finish_close_request(app: &AppHandle) {
    if app
        .state::<AppExitState>()
        .close_dispatch()
        .finish_and_take_queued_quit()
    {
        tauri::async_runtime::spawn(quit_app(app.clone()));
    }
}

#[cfg(test)]
mod tests {
    use super::{CloseDispatch, CloseRequest};

    #[test]
    fn tray_quit_queued_during_hide_runs_once_after_the_hide() {
        let mut dispatch = CloseDispatch::default();
        assert!(dispatch.request(&CloseRequest::MainWindow));
        assert!(!dispatch.request(&CloseRequest::MainWindow));
        assert!(!dispatch.request(&CloseRequest::TrayQuit));
        assert!(!dispatch.request(&CloseRequest::TrayQuit));

        assert!(dispatch.finish_and_take_queued_quit());
        assert!(!dispatch.request(&CloseRequest::MainWindow));
        assert!(!dispatch.request(&CloseRequest::TrayQuit));
        assert!(!dispatch.finish_and_take_queued_quit());
    }

    #[test]
    fn window_hide_without_a_tray_quit_does_not_start_quitting() {
        let mut dispatch = CloseDispatch::default();
        assert!(dispatch.request(&CloseRequest::MainWindow));
        assert!(!dispatch.finish_and_take_queued_quit());
        assert!(dispatch.request(&CloseRequest::MainWindow));
    }

    #[test]
    fn keep_recording_does_not_replay_tray_quit_when_window_close_already_quits() {
        let mut dispatch = CloseDispatch::default();
        assert!(dispatch.request(&CloseRequest::MainWindow));
        assert!(!dispatch.request(&CloseRequest::TrayQuit));

        dispatch.begin_quit();
        assert!(!dispatch.request(&CloseRequest::TrayQuit));
        assert!(!dispatch.finish_and_take_queued_quit());
        assert!(dispatch.request(&CloseRequest::TrayQuit));
    }
}
