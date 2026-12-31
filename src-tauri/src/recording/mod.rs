mod audio_pipeline;
mod ffmpeg;
mod model;
mod mp4;
mod packets;
mod segments;
pub(crate) mod session;
pub(crate) mod storage;
mod window_capture;

use std::fs::File;
use std::io::ErrorKind;
use std::path::Path;
#[cfg(test)]
use std::time::Instant;

use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::mpsc;
#[cfg(test)]
use tokio::sync::watch;

pub(crate) use ffmpeg::resolve_ffmpeg_binary_path;
pub(crate) use floorpov_storage::metadata;
use model::RecordingCompletion;
pub use model::RecordingState;
pub(crate) use model::CREATE_NO_WINDOW;
pub(crate) use model::{RecordingCutoff, RecordingSaveError, SharedRecordingState};

use crate::combat_log::CombatEvent;

fn sanitize_for_filename(input: &str) -> String {
    let mut result = String::new();
    let mut last_was_underscore = false;

    for c in input.chars() {
        if c.is_whitespace() || c == '-' {
            if !last_was_underscore && !result.is_empty() {
                result.push('_');
                last_was_underscore = true;
            }
        } else if c.is_alphanumeric() {
            result.push(c.to_ascii_lowercase());
            last_was_underscore = false;
        }
    }

    result.chars().take(30).collect()
}

#[tauri::command]
pub fn list_capture_windows() -> Result<Vec<model::CaptureWindowInfo>, String> {
    window_capture::list_capture_windows_internal()
}

#[tauri::command]
pub fn is_wow_process_running() -> bool {
    audio_pipeline::is_wow_process_running()
}

#[tauri::command]
pub async fn get_available_video_encoders(
    app_handle: AppHandle,
) -> Result<Vec<model::AvailableVideoEncoder>, String> {
    let ffmpeg_binary_path = ffmpeg::resolve_ffmpeg_binary_path(&app_handle)?;
    let mut options = vec![model::AvailableVideoEncoder {
        value: "auto".to_string(),
        label: "Auto (Recommended)".to_string(),
    }];

    let available_encoders = tauri::async_runtime::spawn_blocking(move || {
        ffmpeg::list_available_video_encoders(&ffmpeg_binary_path)
    })
    .await
    .map_err(|error| error.to_string())??;
    options.extend(
        available_encoders
            .into_iter()
            .map(|encoder| model::AvailableVideoEncoder {
                label: ffmpeg::video_encoder_label(&encoder).to_string(),
                value: encoder,
            }),
    );

    Ok(options)
}

#[tauri::command]
pub async fn start_recording(
    app_handle: AppHandle,
    state: tauri::State<'_, model::SharedRecordingState>,
    settings: crate::settings::RecordingSettings,
    output_folder: String,
    max_storage_bytes: u64,
    session_id: Option<String>,
) -> Result<model::RecordingStartedPayload, String> {
    session::start_windows_recording(
        app_handle,
        state.inner().clone(),
        settings,
        output_folder,
        max_storage_bytes,
        session_id,
    )
    .await
}

fn prepare_recording_storage(
    folder: &Path,
    prefix: &str,
    timestamp: &str,
    max_bytes: u64,
    required_space: u64,
) -> Result<
    (
        String,
        storage::RecordingFileIdentity,
        crate::settings::CleanupResult,
    ),
    String,
> {
    // Secure a writable output before deleting anything. The unmarked reservation is not owned.
    let (output_path, reservation) = reserve_recording_output(folder, prefix, timestamp)?;
    let prepared = storage::recording_file_identity(&reservation)
        .map_err(|error| format!("Failed to identify reserved recording output: {error}"))
        .and_then(|identity| {
            crate::settings::cleanup_recording_storage(folder, max_bytes, required_space)
                .map(|result| (identity, result))
        });
    match prepared {
        Ok((identity, result)) => Ok((output_path, identity, result)),
        Err(error) => {
            if let Err(rollback_error) = storage::discard_output_reservation(reservation) {
                tracing::warn!(
                    output_path,
                    "Failed to discard output reservation: {rollback_error}"
                );
            }
            Err(error)
        }
    }
}

fn reserve_recording_output(
    folder: &Path,
    prefix: &str,
    timestamp: &str,
) -> Result<(String, File), String> {
    // FFmpeg and the segment finalizer can replace their output. Do not select an existing file.
    for number in 1..=100 {
        let filename = if number == 1 {
            format!("{prefix}_recording_{timestamp}.mp4")
        } else {
            format!("{prefix}_{number}_recording_{timestamp}.mp4")
        };
        let path = folder.join(filename);
        match storage::create_output_reservation(&path) {
            Ok(file) => return Ok((path.to_string_lossy().into_owned(), file)),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(format!("Failed to reserve recording output: {error}")),
        }
    }
    Err("Could not find an unused recording filename".to_string())
}

pub(crate) fn rename_finalized_recording_if_named(output_path: &str) -> String {
    metadata::rename_finalized_recording_if_named(output_path, || {
        chrono::Local::now().format("%Y%m%d-%H%M").to_string()
    })
}

#[cfg(test)]
pub(crate) fn finish_library_recording(output_path: &str) -> String {
    if let Err(error) = storage::stamp_recording_ownership(Path::new(output_path)) {
        tracing::warn!(
            output_path,
            "Saved recording without storage ownership: {error}"
        );
    }
    rename_finalized_recording_if_named(output_path)
}

#[tauri::command]
pub async fn recording_session_pending(
    state: tauri::State<'_, SharedRecordingState>,
) -> Result<bool, ()> {
    Ok(state.read().await.completion.is_some())
}

#[tauri::command]
pub async fn stop_recording(
    state: tauri::State<'_, model::SharedRecordingState>,
    session_id: Option<String>,
) -> Result<String, String> {
    Ok(request_stop(state.inner(), session_id.as_deref()).await)
}

async fn request_stop(state: &SharedRecordingState, session_id: Option<&str>) -> String {
    let (output_path, stop_tx) = {
        let mut recording_state = state.write().await;
        // A delayed cancellation must not take the next session's cutoff or sender.
        if session_id.is_some() && recording_state.session_id.as_deref() != session_id {
            return String::new();
        }

        // A pending start is cancellable before it has an output reservation.
        let output_path = recording_state
            .current_output_path
            .clone()
            .unwrap_or_default();

        (output_path, recording_state.take_stop_signal())
    };

    if let Some(stop_tx) = stop_tx {
        signal_stop(stop_tx).await;
    }

    output_path
}

#[tauri::command]
pub async fn emit_manual_marker(app_handle: AppHandle) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app_handle.state::<SharedRecordingState>();
        // Serialize marker saves and emissions with each other and with finalization.
        let recording = state.blocking_write();
        if let Some(event) = record_manual_marker(&recording)? {
            app_handle
                .emit("combat-event", event)
                .map_err(|error| format!("Failed to emit manual marker: {error}"))?;
        }
        Ok(())
    })
    .await
    .map_err(|error| format!("Manual marker task failed: {error}"))?
}

fn record_manual_marker(recording: &RecordingState) -> Result<Option<CombatEvent>, String> {
    if !recording.is_recording || recording.is_stopping {
        return Ok(None);
    }

    let (Some(output_path), Some(started_at)) =
        (&recording.current_output_path, recording.started_at)
    else {
        return Err("Active recording is missing its output path or start time".to_string());
    };
    let timestamp = started_at.elapsed().as_secs_f64();
    metadata::append_manual_marker(Path::new(output_path), timestamp)?;
    Ok(Some(CombatEvent {
        timestamp,
        event_type: metadata::MANUAL_MARKER_EVENT_TYPE.to_string(),
        source: None,
        target: None,
        extra_spell_name: None,
        amount: None,
        ability_name: None,
        name: None,
    }))
}

async fn signal_stop(stop_tx: mpsc::Sender<()>) {
    if let Err(error) = stop_tx.send(()).await {
        tracing::warn!("Failed to send stop signal to recording task: {error}");
    }
}

fn ensure_recording_can_start(state: &RecordingState) -> Result<(), String> {
    if state.starts_blocked_for_quit {
        return Err("Cannot start recording while closing FloorPoV".to_string());
    }
    if state.completion.is_some() || state.is_recording || state.is_stopping {
        return Err("Recording already in progress".to_string());
    }
    Ok(())
}

pub(crate) enum RecordingOnQuit {
    Idle,
    Capturing(RecordingCompletion),
    Saving(RecordingCompletion),
}

pub(crate) async fn prepare_for_window_quit(state: &SharedRecordingState) -> RecordingOnQuit {
    let mut gate = state.write().await;
    gate.starts_blocked_for_quit = true;
    // An export can outlive a whole recording. Retain the result even if the
    // session clears its slot while the native picker still owns the window.
    let completion = gate.completion.clone();
    if gate.is_stopping || !gate.is_recording {
        drop(gate.take_stop_signal());
    }
    if let Some(mut cleanup) = gate.diagnostics.prepare_for_quit() {
        drop(gate);
        if cleanup.wait_for(|done| *done).await.is_err() {
            tracing::warn!("GPU test worker disconnected during shutdown");
        }
        gate = state.write().await;
    }
    // Give the native owner one deletion attempt before shutdown. A sharing
    // violation is recoverable on restart and must not keep the app open.
    if let Some(first) = &gate.diagnostics.first_deletion {
        let mut attempted = first.subscribe();
        drop(gate);
        if attempted.wait_for(|done| *done).await.is_err() {
            tracing::warn!("GPU test cleanup disconnected during shutdown");
        }
        gate = state.write().await;
    }
    match completion {
        None => RecordingOnQuit::Idle,
        Some(completion) if gate.is_recording && !gate.is_stopping => {
            RecordingOnQuit::Capturing(completion)
        }
        Some(completion) => RecordingOnQuit::Saving(completion),
    }
}

pub(crate) async fn cancel_window_quit(state: &SharedRecordingState) {
    state.write().await.starts_blocked_for_quit = false;
}

pub(crate) async fn save_before_window_quit(
    state: &SharedRecordingState,
    mut completion: RecordingCompletion,
) -> Result<(), RecordingSaveError> {
    let stop_tx = state.write().await.take_stop_signal();
    if let Some(stop_tx) = stop_tx {
        signal_stop(stop_tx).await;
    }

    let result = completion
        .wait_for(Option::is_some)
        .await
        .map_err(|_| RecordingSaveError::Video("Recording ended without a save result".into()))?;
    result
        .as_ref()
        .ok_or_else(|| RecordingSaveError::Video("Missing recording save result".into()))?
        .clone()
}

#[cfg(test)]
pub(crate) mod tests;
