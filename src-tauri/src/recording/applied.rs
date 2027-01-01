//! Translate the persisted camelCase settings, never a form draft, into one capture request.
use super::SharedRecordingState;
use crate::settings::{get_default_output_folder, RecordingSettings};
use floorpov_recording::Settings;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{sync::Mutex, time::Duration};
use tauri::{AppHandle, Manager};
use tauri_plugin_store::StoreExt;

#[derive(Clone)]
pub(super) struct Capture {
    pub(super) settings: RecordingSettings,
    pub(super) folder: String,
    pub(super) max_bytes: u64,
}

#[derive(Clone)]
pub(super) struct Applied {
    pub(super) revision: u64,
    pub(super) policy: Settings,
    pub(super) wow_folder: String,
    pub(super) capture: Capture,
}

#[derive(Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Saved {
    video_quality: String,
    video_encoder_preference: String,
    frame_rate: u32,
    enable_direct_gpu_capture: bool,
    capture_source: String,
    capture_window_hwnd: Option<String>,
    capture_window_title: Option<String>,
    capture_window_identity: Option<String>,
    enable_system_audio: bool,
    audio_capture_mode: String,
    enable_recording_diagnostics: bool,
    output_folder: String,
    #[serde(rename = "maxStorageGB")]
    max_storage_gb: u64,
    wow_folder: String,
    enable_auto_recording: bool,
    min_auto_raid_recording_seconds: u64,
}

impl Default for Saved {
    fn default() -> Self {
        Self {
            video_quality: "high".into(),
            video_encoder_preference: "auto".into(),
            frame_rate: 30,
            enable_direct_gpu_capture: false,
            capture_source: "monitor".into(),
            capture_window_hwnd: None,
            capture_window_title: None,
            capture_window_identity: None,
            enable_system_audio: false,
            audio_capture_mode: "wow".into(),
            enable_recording_diagnostics: false,
            output_folder: String::new(),
            max_storage_gb: 30,
            wow_folder: String::new(),
            enable_auto_recording: false,
            min_auto_raid_recording_seconds: 25,
        }
    }
}

impl Applied {
    pub(super) fn parse(value: Value) -> Result<Self, String> {
        let saved: Saved = serde_json::from_value(value).map_err(|error| error.to_string())?;
        let bitrate = match saved.video_quality.as_str() {
            "low" => 2_000_000,
            "medium" => 5_000_000,
            "high" => 12_000_000,
            "ultra" => 20_000_000,
            _ => return Err("Choose a video quality in Settings.".into()),
        };
        if !matches!(saved.frame_rate, 30 | 60)
            || !matches!(
                saved.video_encoder_preference.as_str(),
                "auto" | "h264_nvenc" | "h264_qsv" | "h264_amf" | "libx264"
            )
            || !matches!(saved.capture_source.as_str(), "monitor" | "window")
            || !matches!(saved.audio_capture_mode.as_str(), "wow" | "desktop")
            || !(5..=1000).contains(&saved.max_storage_gb)
            || saved.min_auto_raid_recording_seconds > 300
        {
            return Err("Check the recording options in Settings.".into());
        }
        let folder = match saved.output_folder.trim() {
            "" => get_default_output_folder()?,
            path => path.to_owned(),
        };
        Ok(Self {
            revision: 0,
            policy: Settings {
                auto_record: saved.enable_auto_recording,
                min_raid_duration: Duration::from_secs(saved.min_auto_raid_recording_seconds),
            },
            wow_folder: saved.wow_folder.trim().into(),
            capture: Capture {
                folder,
                max_bytes: saved.max_storage_gb * 1024 * 1024 * 1024,
                settings: RecordingSettings {
                    video_quality: saved.video_quality,
                    frame_rate: saved.frame_rate,
                    enable_direct_gpu_capture: saved.enable_direct_gpu_capture,
                    bitrate,
                    video_encoder_preference: saved.video_encoder_preference,
                    capture_source: saved.capture_source,
                    capture_window_hwnd: saved.capture_window_hwnd,
                    capture_window_title: saved.capture_window_title,
                    capture_window_identity: saved.capture_window_identity,
                    unattended: false,
                    enable_system_audio: saved.enable_system_audio,
                    audio_capture_mode: saved.audio_capture_mode,
                    enable_recording_diagnostics: saved.enable_recording_diagnostics,
                },
            },
        })
    }
}

const OPTIONS: &str = "recording-settings";
const UPDATES: &str = "fork-in-app-updates-v1";

#[derive(Clone, Serialize)]
pub(crate) struct Confirmed {
    revision: u64,
    settings: Value,
}

fn hotkey(settings: &Value) -> &str {
    settings["markerHotkey"].as_str().unwrap_or("F9")
}

impl Confirmed {
    fn commit(
        &mut self,
        revision: u64,
        settings: Value,
        mut register: impl FnMut(&str) -> Result<(), String>,
        persist: impl FnOnce(&Value) -> Result<(), String>,
        apply: impl FnOnce(Applied),
    ) -> Result<u64, String> {
        if revision != self.revision {
            return Err("Recording settings changed. Try again.".into());
        }
        let mut applied = Applied::parse(settings.clone())?;
        let previous = hotkey(&self.settings);
        let next = hotkey(&settings);
        if next != previous {
            register(next)?;
        }
        if let Err(error) = persist(&settings) {
            if next != previous {
                if let Err(restore) = register(previous) {
                    tracing::error!(%restore, "Failed to restore marker shortcut");
                }
            }
            return Err(error);
        }
        self.revision += 1;
        self.settings = settings;
        applied.revision = self.revision;
        apply(applied);
        Ok(self.revision)
    }
}

fn persist(store: &tauri_plugin_store::Store<tauri::Wry>, settings: &Value) -> Result<(), String> {
    let previous = [(OPTIONS, store.get(OPTIONS)), (UPDATES, store.get(UPDATES))];
    store.set(OPTIONS, settings.clone());
    store.set(UPDATES, true);
    if let Err(error) = store.save() {
        for (key, value) in previous {
            if let Some(value) = value {
                store.set(key, value);
            } else {
                store.delete(key);
            }
        }
        return Err(error.to_string());
    }
    Ok(())
}

fn saved_options(value: Option<Value>) -> Value {
    value
        .filter(|settings| !settings.is_null())
        .unwrap_or_else(|| serde_json::json!({}))
}

fn bootstrap(mut settings: Value, updates_enabled: bool, default_folder: String) -> Value {
    let legacy = default_folder
        .strip_suffix("FloorPoV")
        .map(|prefix| format!("{prefix}Floorpov"));
    if let Some(options) = settings.as_object_mut() {
        let folder = options
            .get("outputFolder")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim();
        if folder.is_empty() || Some(folder) == legacy.as_deref() {
            options.insert("outputFolder".into(), default_folder.into());
        }
        if !updates_enabled {
            options.insert("enableAutoUpdate".into(), true.into());
        }
    }
    settings
}

/// Migrate once before admitting recordings. A reload reads confirmed state, not the
/// shared store's temporary value between set and save (or a failed save's rollback).
pub(super) fn install(app: &AppHandle) -> Result<Value, tauri::Error> {
    let store = app.store("settings.json").map_err(std::io::Error::other)?;
    let saved = saved_options(store.get(OPTIONS));
    let updates = store.get(UPDATES) == Some(Value::Bool(true));
    let mut settings = saved.clone();
    if let Ok(folder) = get_default_output_folder() {
        let migrated = bootstrap(saved.clone(), updates, folder);
        if !updates || migrated != saved {
            match persist(&store, &migrated) {
                Ok(()) => settings = migrated,
                Err(error) => tracing::error!(%error, "Could not save recording defaults"),
            }
        }
    }
    if let Some(options) = settings.as_object_mut() {
        if options
            .get("outputFolder")
            .and_then(Value::as_str)
            .is_none_or(|folder| folder.trim().is_empty())
        {
            if let Ok(folder) = get_default_output_folder() {
                options.insert("outputFolder".into(), folder.into());
            }
        }
    }
    app.manage(Mutex::new(Confirmed {
        revision: 0,
        settings: settings.clone(),
    }));
    Ok(settings)
}

#[tauri::command]
pub(crate) async fn get_recording_settings(app: AppHandle) -> Result<Confirmed, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let preferences = app.state::<Mutex<Confirmed>>();
        let confirmed = preferences.lock().map_err(|error| error.to_string())?;
        if let Err(error) = crate::hotkey::apply_marker_hotkey(&app, hotkey(&confirmed.settings)) {
            tracing::warn!(%error, "Failed to register saved marker shortcut");
        }
        Ok(confirmed.clone())
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
pub(crate) async fn commit_recording_settings(
    app: AppHandle,
    settings: Value,
    revision: u64,
) -> Result<u64, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let preferences = app.state::<Mutex<Confirmed>>();
        let mut confirmed = preferences.lock().map_err(|error| error.to_string())?;
        let store = app
            .store("settings.json")
            .map_err(|error| error.to_string())?;
        let state = app.state::<SharedRecordingState>();
        confirmed.commit(
            revision,
            settings,
            |key| crate::hotkey::apply_marker_hotkey(&app, key),
            |settings| persist(&store, settings),
            |applied| state.blocking_write().apply_settings(applied),
        )
    })
    .await
    .map_err(|error| error.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::mpsc;

    #[test]
    fn null_saved_options_recover_the_same_defaults_as_a_missing_entry() {
        let saved = saved_options(Some(Value::Null));
        assert_eq!(saved, saved_options(None));
        assert_eq!(hotkey(&saved), "F9");
        let folder = "C:/Videos/FloorPoV";
        let migrated = bootstrap(saved, false, folder.into());
        assert_eq!(migrated["enableAutoUpdate"], true);
        let applied = Applied::parse(migrated).unwrap();
        assert_eq!(applied.capture.folder, folder);
        assert_eq!(applied.capture.settings.capture_source, "monitor");
        assert!(!applied.policy.auto_record);
    }

    #[test]
    fn explicit_choices_survive_after_the_one_time_update_migration() {
        let folder = "C:/Videos/FloorPoV";
        let previous = json!({"outputFolder":"C:/Videos/Floorpov", "enableAutoUpdate":false, "captureSource":"window"});
        let migrated = bootstrap(previous, false, folder.into());
        assert_eq!(migrated["outputFolder"], folder);
        assert_eq!(migrated["captureSource"], "window");
        assert_eq!(migrated["enableAutoUpdate"], true);
        let explicit = json!({"outputFolder":"D:/videos", "enableAutoUpdate":false});
        assert_eq!(bootstrap(explicit.clone(), true, folder.into()), explicit);
    }

    #[test]
    fn a_rejected_shortcut_does_not_save_or_apply() {
        let mut confirmed = Confirmed {
            revision: 1,
            settings: json!({"markerHotkey":"F9"}),
        };
        let result = confirmed.commit(
            1,
            json!({"outputFolder":"video", "markerHotkey":"F10"}),
            |_| Err("Key in use".into()),
            |_| panic!("saved"),
            |_| panic!("applied"),
        );
        assert_eq!(result, Err("Key in use".into()));
        assert_eq!(confirmed.revision, 1);
        assert_eq!(hotkey(&confirmed.settings), "F9");
    }

    #[test]
    fn reload_waits_for_confirmed_settings_including_shortcut_rollback() {
        for success in [true, false] {
            let before =
                json!({"outputFolder":"video", "captureSource":"monitor", "markerHotkey":"F9"});
            let after =
                json!({"outputFolder":"video", "captureSource":"window", "markerHotkey":"none"});
            let preferences = Mutex::new(Confirmed {
                revision: 2,
                settings: before.clone(),
            });
            let (entered, saving) = mpsc::channel();
            let (release, wait) = mpsc::channel();
            let mut keys = Vec::new();
            let mut applied = None;
            let loaded = std::thread::scope(|scope| {
                let prefs = &preferences;
                let keys = &mut keys;
                let applied = &mut applied;
                let draft = after.clone();
                let save = scope.spawn(move || {
                    prefs.lock().unwrap().commit(
                        2,
                        draft,
                        |key| {
                            keys.push(key.to_owned());
                            Ok(())
                        },
                        |_| {
                            entered.send(()).unwrap();
                            wait.recv_timeout(Duration::from_secs(3)).unwrap();
                            if success {
                                Ok(())
                            } else {
                                Err("Disk full".into())
                            }
                        },
                        |request| *applied = Some(request),
                    )
                });
                saving.recv_timeout(Duration::from_secs(3)).unwrap();
                assert!(preferences.try_lock().is_err());
                let reload = scope.spawn(|| preferences.lock().unwrap().clone());
                release.send(()).unwrap();
                assert_eq!(save.join().unwrap().is_ok(), success);
                reload.join().unwrap()
            });
            if success {
                assert_eq!(keys, ["none"]);
                assert_eq!(loaded.settings, after);
                let applied = applied.unwrap();
                assert_eq!(applied.capture.settings.capture_source, "window");
                assert_eq!(loaded.revision, applied.revision);
                assert_eq!(loaded.revision, 3);
                assert!(preferences
                    .lock()
                    .unwrap()
                    .commit(
                        2,
                        before,
                        |_| panic!("stale shortcut"),
                        |_| panic!("stale save"),
                        |_| panic!("stale apply")
                    )
                    .is_err());
            } else {
                assert_eq!(keys, ["none", "F9"]);
                assert_eq!(loaded.settings, before);
                assert_eq!(loaded.revision, 2);
                assert!(applied.is_none());
            }
        }
    }
}
