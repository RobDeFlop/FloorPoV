use std::sync::Mutex;
use tauri::AppHandle;
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};

use std::sync::LazyLock;

static CURRENT_HOTKEY: LazyLock<Mutex<Option<String>>> = LazyLock::new(|| Mutex::new(None));

#[tauri::command]
pub async fn register_marker_hotkey(app_handle: AppHandle, hotkey: String) -> Result<(), String> {
    if hotkey == "none" {
        return Ok(());
    }

    let mut current = CURRENT_HOTKEY.lock().map_err(|e| e.to_string())?;

    if let Some(old_hotkey) = current.as_ref() {
        if let Err(e) = app_handle.global_shortcut().unregister(old_hotkey.as_str()) {
            tracing::warn!("Failed to unregister old hotkey '{}': {}", old_hotkey, e);
        }
    }

    app_handle
        .global_shortcut()
        .on_shortcut(hotkey.as_str(), |app, _shortcut, event| {
            if event.state == ShortcutState::Pressed {
                let handle = app.clone();
                tauri::async_runtime::spawn(async move {
                    let _ = crate::combat_log::watch::emit_manual_marker(handle).await;
                });
            }
        })
        .map_err(|error| {
            format!(
                "Failed to register hotkey '{hotkey}': {error}. This key might already be in use by another application."
            )
        })?;

    *current = Some(hotkey);

    Ok(())
}

#[tauri::command]
pub async fn unregister_marker_hotkey(app_handle: AppHandle) -> Result<(), String> {
    let mut current = CURRENT_HOTKEY.lock().map_err(|e| e.to_string())?;

    if let Some(hotkey) = current.take() {
        app_handle
            .global_shortcut()
            .unregister(hotkey.as_str())
            .map_err(|e| format!("Failed to unregister hotkey: {}", e))?;
    }

    Ok(())
}
