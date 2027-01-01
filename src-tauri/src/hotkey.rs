use std::sync::Mutex;

use tauri::AppHandle;
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutState};

static CURRENT_HOTKEY: Mutex<Option<Shortcut>> = Mutex::new(None);

#[tauri::command]
pub async fn set_marker_hotkey(app_handle: AppHandle, hotkey: String) -> Result<(), String> {
    apply_marker_hotkey(&app_handle, &hotkey)
}

pub(crate) fn apply_marker_hotkey(app_handle: &AppHandle, hotkey: &str) -> Result<(), String> {
    let next = if hotkey == "none" {
        None
    } else {
        Some(
            hotkey
                .parse::<Shortcut>()
                .map_err(|error| error.to_string())?,
        )
    };
    let mut current = CURRENT_HOTKEY.lock().map_err(|error| error.to_string())?;
    let shortcuts = app_handle.global_shortcut();
    replace_marker_hotkey(
        &mut current,
        next,
        |shortcut| {
            shortcuts
                .on_shortcut(shortcut, |app, shortcut, event| {
                    if event.state != ShortcutState::Pressed {
                        return;
                    }
                    let handle = app.clone();
                    let shortcut = *shortcut;
                    tauri::async_runtime::spawn(async move {
                        if let Err(error) = emit_marker_for_shortcut(handle, shortcut).await {
                            tracing::warn!("Failed to add marker from shortcut: {error}");
                        }
                    });
                })
                .map_err(|error| {
                    format!(
                        "Failed to register hotkey '{shortcut}': {error}. This key might already be in use by another application."
                    )
                })
        },
        |shortcut| {
            shortcuts
                .unregister(shortcut)
                .map_err(|error| format!("Failed to unregister hotkey '{shortcut}': {error}"))
        },
    )
}

async fn emit_marker_for_shortcut(app_handle: AppHandle, shortcut: Shortcut) -> Result<(), String> {
    // Registration and unregistration run on the main thread. Check the binding off it.
    let active = *CURRENT_HOTKEY.lock().map_err(|error| error.to_string())?;
    if active == Some(shortcut) {
        crate::recording::emit_manual_marker(app_handle).await?;
    }
    Ok(())
}

fn replace_marker_hotkey(
    current: &mut Option<Shortcut>,
    next: Option<Shortcut>,
    register: impl FnOnce(Shortcut) -> Result<(), String>,
    mut unregister: impl FnMut(Shortcut) -> Result<(), String>,
) -> Result<(), String> {
    if *current == next {
        return Ok(());
    }

    if let Some(shortcut) = next {
        register(shortcut)?;
    }
    if let Some(previous) = *current {
        if let Err(error) = unregister(previous) {
            if let Some(shortcut) = next {
                if let Err(rollback_error) = unregister(shortcut) {
                    tracing::error!("Failed to remove replacement marker hotkey: {rollback_error}");
                }
            }
            return Err(error);
        }
    }

    *current = next;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, collections::HashSet};

    #[test]
    fn rejected_replacement_leaves_the_previous_binding_registered() {
        let old = "F9".parse().unwrap();
        let unavailable = "F10".parse().unwrap();
        let mut current = Some(old);
        let result = replace_marker_hotkey(
            &mut current,
            Some(unavailable),
            |_| Err("Key in use".into()),
            |_| panic!("A rejected replacement must not unregister the old shortcut"),
        );
        assert_eq!(result, Err("Key in use".into()));
        assert_eq!(current, Some(old));
    }

    #[test]
    fn replaces_without_removing_the_old_binding_first_and_can_disable() {
        let old = "F9".parse().unwrap();
        let new = "F10".parse().unwrap();
        let mut current = Some(old);
        let registered = RefCell::new(HashSet::from([old]));
        let register = |shortcut| {
            let mut registered = registered.borrow_mut();
            assert!(registered.contains(&old));
            assert!(registered.insert(shortcut));
            Ok(())
        };
        let unregister = |shortcut| {
            assert!(registered.borrow_mut().remove(&shortcut));
            Ok(())
        };

        replace_marker_hotkey(&mut current, Some(new), register, unregister).unwrap();
        assert_eq!(current, Some(new));
        assert_eq!(*registered.borrow(), HashSet::from([new]));
        replace_marker_hotkey(&mut current, None, register, unregister).unwrap();
        assert_eq!(current, None);
        assert!(registered.borrow().is_empty());
    }
}
