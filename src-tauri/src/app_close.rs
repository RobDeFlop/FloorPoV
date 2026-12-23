//! Coordinates closing the window and quitting from the tray.

use std::sync::atomic::{AtomicBool, Ordering};

use tauri::{AppHandle, Manager};
use tauri_plugin_dialog::{
    DialogExt, MessageDialogBuilder, MessageDialogButtons, MessageDialogKind, MessageDialogResult,
};
use tokio::sync::oneshot;

use crate::recording::{self, RecordingOnQuit, SharedRecordingState};
use crate::tray;

const STOP_AND_QUIT: &str = "Stop recording and quit";

#[derive(Default)]
pub(crate) struct AppExitState {
    allow_exit: AtomicBool,
    close_pending: AtomicBool,
}

impl AppExitState {
    pub(crate) fn allows_exit(&self) -> bool {
        self.allow_exit.load(Ordering::Relaxed)
    }
}

pub(crate) enum CloseRequest {
    MainWindow,
    TrayQuit,
}

impl CloseRequest {
    fn should_hide_to_tray(self, read_saved_close_to_tray: impl FnOnce() -> bool) -> bool {
        matches!(self, Self::MainWindow) && read_saved_close_to_tray()
    }
}

pub(crate) fn request_close(app: &AppHandle, request: CloseRequest) {
    if app
        .state::<AppExitState>()
        .close_pending
        .swap(true, Ordering::Relaxed)
    {
        return;
    }

    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        close_app(app, request).await;
    });
}

async fn close_app(app: AppHandle, request: CloseRequest) {
    // Read the saved preference, not the settings form or the store's unsaved cache.
    let settings_app = app.clone();
    match tauri::async_runtime::spawn_blocking(move || {
        request.should_hide_to_tray(|| crate::settings::read_saved_close_to_tray(&settings_app))
    })
    .await
    {
        Ok(true) => {
            schedule_close_action(&app, CloseAction::Hide);
            return;
        }
        Ok(false) => {}
        Err(error) => {
            tracing::error!("Could not check close-to-tray preference: {error}");
            show_close_error(
                app,
                "Could not close FloorPoV. Try closing the window again.",
                "Window not closed",
            );
            return;
        }
    }

    let state = app.state::<SharedRecordingState>();
    let completion = match recording::prepare_for_window_quit(&state).await {
        RecordingOnQuit::Idle => {
            schedule_close_action(&app, CloseAction::Quit);
            return;
        }
        RecordingOnQuit::Capturing(completion) => {
            if !confirm_stop_and_quit(&app).await {
                cancel_quit(&app).await;
                release_close_request(&app);
                return;
            }
            completion
        }
        RecordingOnQuit::Saving(completion) => completion,
    };

    match recording::save_before_window_quit(&state, completion).await {
        Ok(()) => schedule_close_action(&app, CloseAction::Quit),
        Err(error) => {
            tracing::error!("Cannot quit after recording save failed: {error}");
            cancel_quit(&app).await;
            show_close_error(
                app,
                "Could not save the recording. FloorPoV will stay open.",
                "Recording not saved",
            );
        }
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
        .show(move |_| release_close_request(&app));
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
            Ok(()) => release_close_request(&handle),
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
            release_close_request(&app);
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

fn release_close_request(app: &AppHandle) {
    app.state::<AppExitState>()
        .close_pending
        .store(false, Ordering::Relaxed);
}

#[cfg(test)]
mod tests {
    use super::CloseRequest;

    #[test]
    fn main_window_close_follows_the_saved_close_to_tray_preference() {
        assert!(CloseRequest::MainWindow.should_hide_to_tray(|| true));
        assert!(!CloseRequest::MainWindow.should_hide_to_tray(|| false));
    }

    #[test]
    fn tray_quit_does_not_read_the_close_to_tray_preference() {
        assert!(!CloseRequest::TrayQuit.should_hide_to_tray(|| {
            panic!("Quit must bypass the Close to tray setting");
        }));
    }
}
