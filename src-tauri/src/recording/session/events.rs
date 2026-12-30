use super::Event;
use tauri::{AppHandle, Emitter};

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct SessionEvent<'a> {
    session_id: &'a str,
    #[serde(flatten)]
    event: &'a Event<'a>,
}

// Emit the scoped event first so the webview can ignore its unscoped compatibility copy.
pub(super) fn emit_session_event(app: &AppHandle, session_id: &str, event: &Event) {
    if let Err(error) = app.emit("recording-session", SessionEvent { session_id, event }) {
        tracing::error!(%error, "Failed to emit recording-session event");
    }
}

pub(super) fn emit_recording_stopped(app_handle: &AppHandle) {
    if let Err(error) = app_handle.emit("recording-stopped", ()) {
        tracing::error!("Failed to emit recording-stopped event: {error}");
    }
}

pub(super) fn emit_recording_finalized(app_handle: &AppHandle, output_path: &str) {
    if let Err(error) = app_handle.emit("recording-finalized", output_path) {
        tracing::error!("Failed to emit recording-finalized event: {error}");
    }
}

pub(super) fn emit_recording_warning(app_handle: &AppHandle, warning_message: &str) {
    if let Err(error) = app_handle.emit("recording-warning", warning_message.to_string()) {
        tracing::error!("Failed to emit recording-warning event: {error}");
    }
}

pub(super) fn emit_recording_warning_cleared(app_handle: &AppHandle) {
    if let Err(error) = app_handle.emit("recording-warning-cleared", ()) {
        tracing::error!("Failed to emit recording-warning-cleared event: {error}");
    }
}

#[test]
fn session_events_tag_status_and_terminal_errors_independently_of_their_text() {
    for (event, kind) in [
        (Event::Warning("text"), "warning"),
        (Event::ClearWarning, "clearWarning"),
        (Event::Finalized("path"), "finalized"),
        (Event::Stopped, "stopped"),
        (Event::SaveWarning("text"), "saveWarning"),
    ] {
        let payload = serde_json::to_value(SessionEvent {
            session_id: "attempt-a",
            event: &event,
        })
        .unwrap();
        assert_eq!(payload["sessionId"], "attempt-a");
        assert_eq!(payload["kind"], kind);
        if matches!(event, Event::Warning(_) | Event::SaveWarning(_)) {
            assert_eq!(payload["message"], "text");
        }
    }
}
