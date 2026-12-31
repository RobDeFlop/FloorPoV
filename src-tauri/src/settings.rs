use serde::{Deserialize, Serialize};
use std::fs::{self, Metadata};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use tauri::{AppHandle, Manager};

use crate::recording::{metadata as recording_metadata, storage};

fn default_capture_source() -> String {
    "monitor".to_string()
}

fn default_audio_capture_mode() -> String {
    "wow".to_string()
}

fn default_video_encoder_preference() -> String {
    "auto".to_string()
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RecordingSettings {
    pub video_quality: String,
    pub frame_rate: u32,
    #[serde(default)]
    pub enable_direct_gpu_capture: bool,
    pub bitrate: u32,
    #[serde(default = "default_video_encoder_preference")]
    pub video_encoder_preference: String,
    #[serde(default = "default_capture_source")]
    pub capture_source: String,
    #[serde(default)]
    pub capture_window_hwnd: Option<String>,
    #[serde(default)]
    pub capture_window_title: Option<String>,
    #[serde(default)]
    pub capture_window_identity: Option<String>,
    #[serde(default)]
    pub unattended: bool,
    pub enable_system_audio: bool,
    #[serde(default = "default_audio_capture_mode")]
    pub audio_capture_mode: String,
    pub enable_recording_diagnostics: bool,
}

impl RecordingSettings {
    const REFERENCE_WIDTH: u32 = 1920;
    const REFERENCE_HEIGHT: u32 = 1080;
    const REFERENCE_FRAME_RATE: u32 = 30;

    fn bitrate_bounds_bps(quality: &str) -> (u32, u32) {
        match quality {
            "low" => (2_000_000, 8_000_000),
            "medium" => (4_000_000, 14_000_000),
            "high" => (8_000_000, 28_000_000),
            "ultra" => (14_000_000, 50_000_000),
            _ => (6_000_000, 22_000_000),
        }
    }

    pub fn effective_bitrate(&self, width: u32, height: u32) -> u32 {
        Self::scaled_bitrate(
            &self.video_quality,
            self.frame_rate,
            self.bitrate,
            width,
            height,
        )
    }

    pub(crate) fn scaled_bitrate(
        quality: &str,
        rate: u32,
        bitrate: u32,
        width: u32,
        height: u32,
    ) -> u32 {
        let reference_workload = (Self::REFERENCE_WIDTH as f64)
            * (Self::REFERENCE_HEIGHT as f64)
            * (Self::REFERENCE_FRAME_RATE as f64);
        let capture_workload = (width as f64) * (height as f64) * (rate as f64);

        let normalized_scale = if reference_workload > 0.0 {
            (capture_workload / reference_workload).powf(0.85)
        } else {
            1.0
        };

        let target_bitrate = (bitrate as f64 * normalized_scale).round() as u32;
        let (minimum_bitrate, maximum_bitrate) = Self::bitrate_bounds_bps(quality);

        target_bitrate.clamp(minimum_bitrate, maximum_bitrate)
    }

    pub fn estimate_size_bytes_for_capture(&self, width: u32, height: u32) -> u64 {
        let effective_bitrate = self.effective_bitrate(width, height) as u64;
        let size_per_hour = (effective_bitrate * 3600) / 8;
        (size_per_hour as f64 * 1.1) as u64
    }
}

#[derive(Serialize)]
pub struct RecordingInfo {
    pub filename: String,
    pub file_path: String,
    pub size_bytes: u64,
    pub created_at: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub zone_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub encounter_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub encounter_category: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key_level: Option<u32>,
}

#[derive(Serialize, Clone)]
pub struct CleanupResult {
    pub deleted_count: usize,
    pub freed_bytes: u64,
    pub deleted_files: Vec<String>,
}

#[tauri::command]
pub fn get_default_output_folder() -> Result<String, String> {
    let home_dir = std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .map_err(|_| "Unable to determine home directory")?;

    let videos_dir = Path::new(&home_dir).join("Videos").join("FloorPoV");

    Ok(videos_dir.to_string_lossy().to_string())
}

pub(crate) fn output_folder_from_settings_value(value: &serde_json::Value) -> Option<String> {
    value
        .get("recording-settings")
        .and_then(|settings| settings.get("outputFolder"))
        .and_then(|folder| folder.as_str())
        .map(str::trim)
        .filter(|folder| !folder.is_empty())
        .map(ToOwned::to_owned)
}

fn read_saved_settings(app_handle: &AppHandle) -> Option<serde_json::Value> {
    let app_data_dir = app_handle.path().app_data_dir().ok()?;
    let settings_path = app_data_dir.join("settings.json");
    let contents = std::fs::read_to_string(settings_path).ok()?;
    serde_json::from_str(&contents).ok()
}

fn close_to_tray_from_settings(value: &serde_json::Value) -> bool {
    value["recording-settings"]["closeToTray"].as_bool() == Some(true)
}

pub(crate) fn read_saved_close_to_tray(app_handle: &AppHandle) -> bool {
    read_saved_settings(app_handle)
        .as_ref()
        .is_some_and(close_to_tray_from_settings)
}

pub(crate) fn resolve_startup_recordings_folder(app_handle: &AppHandle) -> Result<String, String> {
    if let Some(stored_folder) = read_saved_settings(app_handle)
        .as_ref()
        .and_then(output_folder_from_settings_value)
    {
        return Ok(stored_folder);
    }

    get_default_output_folder()
}

pub(crate) fn register_recordings_folder_scope(
    app_handle: &AppHandle,
    folder_path: &str,
) -> Result<(), String> {
    let folder = folder_path.trim();
    if folder.is_empty() {
        return Err("Output folder path is empty".to_string());
    }

    let path = PathBuf::from(folder);
    std::fs::create_dir_all(&path).map_err(|error| {
        format!(
            "Could not create the recordings folder '{}': {error}",
            path.display()
        )
    })?;

    app_handle
        .asset_protocol_scope()
        .allow_directory(&path, true)
        .map_err(|error| {
            format!(
                "Could not allow the recordings folder '{}' for playback: {error}",
                path.display()
            )
        })?;

    tracing::info!(
        folder = %path.display(),
        "Registered asset scope for recordings folder"
    );
    Ok(())
}

#[tauri::command]
pub fn allow_recordings_folder(app: AppHandle, folder_path: String) -> Result<(), String> {
    register_recordings_folder_scope(&app, &folder_path)
}

#[tauri::command]
pub async fn get_folder_size(path: String) -> Result<u64, String> {
    tauri::async_runtime::spawn_blocking(move || {
        Ok(owned_recordings_size(&read_owned_recordings(Path::new(
            &path,
        ))?))
    })
    .await
    .map_err(|error| format!("Failed to measure recording storage: {error}"))?
}

fn read_owned_recordings(folder: &Path) -> Result<Vec<(PathBuf, Metadata)>, String> {
    let entries = match fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.to_string()),
    };
    let mut recordings = Vec::new();
    for entry in entries {
        let path = entry.map_err(|error| error.to_string())?.path();
        if path.extension().is_none_or(|ext| ext != "mp4") {
            continue;
        }
        match storage::owned_recording_metadata(&path) {
            Ok(Some(metadata)) => recordings.push((path, metadata)),
            Ok(None) => {}
            Err(error) => tracing::warn!(
                path = %path.display(),
                "Could not verify recording storage ownership: {error}"
            ),
        }
    }
    Ok(recordings)
}

fn owned_recordings_size(recordings: &[(PathBuf, Metadata)]) -> u64 {
    recordings.iter().map(|(_, metadata)| metadata.len()).sum()
}

#[tauri::command]
pub async fn get_recordings_list(folder_path: String) -> Result<Vec<RecordingInfo>, String> {
    tauri::async_runtime::spawn_blocking(move || read_recordings_list(&folder_path))
        .await
        .map_err(|error| format!("Recordings list task failed: {error}"))?
}

#[tauri::command]
pub fn get_recording_metadata(
    file_path: String,
) -> Result<Option<recording_metadata::RecordingMetadata>, String> {
    let recording_path = Path::new(&file_path);
    if recording_path.extension().and_then(|value| value.to_str()) != Some("mp4") {
        return Err("Only .mp4 recordings are supported".to_string());
    }

    let mut metadata = recording_metadata::read_recording_metadata(recording_path)?;
    if let Some(loaded_metadata) = metadata.as_mut() {
        crate::combat_log::metadata::rebase_recording_metadata_from_log_clock(loaded_metadata);
    }

    Ok(metadata)
}

#[tauri::command]
pub fn write_export_file(file_path: String, contents: String) -> Result<(), String> {
    let path = Path::new(&file_path);
    let extension = path
        .extension()
        .and_then(|value| value.to_str())
        .map(|value| value.to_ascii_lowercase());

    if extension.as_deref() != Some("md") && extension.as_deref() != Some("json") {
        return Err("Export file must be .md or .json".to_string());
    }

    if let Some(parent_directory) = path.parent() {
        if !parent_directory.as_os_str().is_empty() {
            std::fs::create_dir_all(parent_directory).map_err(|error| {
                format!(
                    "Failed to create export directory '{}': {error}",
                    parent_directory.display()
                )
            })?;
        }
    }

    std::fs::write(path, contents)
        .map_err(|error| format!("Failed to write export file '{}': {error}", path.display()))?;

    Ok(())
}

#[tauri::command]
pub async fn save_recording_note(
    file_path: String,
    note_id: Option<String>,
    timestamp_seconds: f64,
    text: String,
) -> Result<recording_metadata::RecordingNoteMetadata, String> {
    tauri::async_runtime::spawn_blocking(move || {
        recording_metadata::upsert_recording_note(
            Path::new(&file_path),
            note_id,
            timestamp_seconds,
            &text,
        )
    })
    .await
    .map_err(|error| format!("Save recording note task failed: {error}"))?
}

#[tauri::command]
pub async fn delete_recording_note(file_path: String, note_id: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        recording_metadata::delete_recording_note(Path::new(&file_path), &note_id)
    })
    .await
    .map_err(|error| format!("Delete recording note task failed: {error}"))?
}

#[tauri::command]
pub async fn delete_recording(file_path: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || delete_recording_files(Path::new(&file_path)))
        .await
        .map_err(|error| format!("Delete recording task failed: {error}"))?
}

fn delete_recording_files(path: &Path) -> Result<(), String> {
    let metadata_update = recording_metadata::lock_recording_metadata_update()?;
    if !path.exists() {
        return Err("Recording file does not exist".to_string());
    }

    if !path.is_file() {
        return Err("Selected path is not a file".to_string());
    }

    if path.extension().and_then(|value| value.to_str()) != Some("mp4") {
        return Err("Only .mp4 recordings can be deleted".to_string());
    }

    std::fs::remove_file(path).map_err(|error| format!("Failed to delete recording: {error}"))?;

    if let Err(error) = metadata_update.delete(path) {
        tracing::warn!(
            recording_path = %path.display(),
            metadata_error = %error,
            "Recording file deleted but metadata cleanup failed"
        );
    }

    Ok(())
}

fn read_recordings_list(folder_path: &str) -> Result<Vec<RecordingInfo>, String> {
    let path = Path::new(&folder_path);
    if !path.exists() {
        return Ok(Vec::new());
    }

    let mut recordings = Vec::new();

    for entry in std::fs::read_dir(path).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path();

        if path.extension().is_some_and(|ext| ext == "mp4") {
            let metadata = entry.metadata().map_err(|e| e.to_string())?;
            let created_at = metadata
                .created()
                .map_err(|e| e.to_string())?
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(|e| e.to_string())?
                .as_secs();

            let sidecar_metadata = match recording_metadata::read_recording_metadata(&path) {
                Ok(metadata) => metadata,
                Err(error) => {
                    tracing::warn!(
                        recording_path = %path.display(),
                        metadata_error = %error,
                        "Failed to read recording metadata sidecar"
                    );
                    None
                }
            };
            let (zone_name, encounter_name, encounter_category, key_level) =
                if let Some(metadata) = sidecar_metadata {
                    (
                        metadata.zone_name,
                        metadata.encounter_name,
                        metadata.encounter_category,
                        metadata.key_level,
                    )
                } else {
                    (None, None, None, None)
                };

            recordings.push(RecordingInfo {
                filename: path
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| "unknown".to_string()),
                file_path: path.to_string_lossy().to_string(),
                size_bytes: metadata.len(),
                created_at,
                zone_name,
                encounter_name,
                encounter_category,
                key_level,
            });
        }
    }

    recordings.sort_by_key(|r| r.created_at);

    Ok(recordings)
}

#[tauri::command]
pub async fn cleanup_old_recordings(
    folder_path: String,
    max_bytes: u64,
    required_space: u64,
) -> Result<CleanupResult, String> {
    tauri::async_runtime::spawn_blocking(move || {
        cleanup_recording_storage(Path::new(&folder_path), max_bytes, required_space)
    })
    .await
    .map_err(|error| format!("Failed to run recording storage cleanup: {error}"))?
}

pub(crate) fn cleanup_recording_storage(
    folder: &Path,
    max_bytes: u64,
    required_space: u64,
) -> Result<CleanupResult, String> {
    let mut recordings = read_owned_recordings(folder)?;
    let current_size = owned_recordings_size(&recordings);
    let target_size = max_bytes.saturating_sub(required_space);

    if current_size <= target_size {
        return Ok(CleanupResult {
            deleted_count: 0,
            freed_bytes: 0,
            deleted_files: Vec::new(),
        });
    }

    // The estimate guides deletion but must not block a start that is below the limit.
    if recordings.len() == 1 && current_size >= max_bytes {
        return Err("Cannot delete the only recording. Increase storage limit.".to_string());
    }

    recordings.sort_by(|(left_path, left), (right_path, right)| {
        left.created()
            .or_else(|_| left.modified())
            .ok()
            .cmp(&right.created().or_else(|_| right.modified()).ok())
            .then_with(|| left_path.cmp(right_path))
    });
    let deletable_count = recordings.len().saturating_sub(1);
    let mut freed_bytes: u64 = 0;
    let mut deleted_files = Vec::new();
    for (path, _) in recordings.into_iter().take(deletable_count) {
        if current_size.saturating_sub(freed_bytes) <= target_size {
            break;
        }

        let size_bytes = match storage::delete_owned_recording(&path) {
            Ok(Some(size_bytes)) => size_bytes,
            Ok(None) => continue,
            Err(error) => {
                tracing::warn!(path = %path.display(), "Failed to delete old recording: {error}");
                continue;
            }
        };
        freed_bytes += size_bytes;
        if let Some(filename) = path.file_name() {
            deleted_files.push(filename.to_string_lossy().into_owned());
        }
    }

    Ok(CleanupResult {
        deleted_count: deleted_files.len(),
        freed_bytes,
        deleted_files,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recording::{
        finish_library_recording,
        tests::{write_library_mp4_fixture, RecordingTestFolder},
    };
    use std::io::{Seek, SeekFrom, Write};

    fn measure_folder_size(folder: &RecordingTestFolder) -> u64 {
        tauri::async_runtime::block_on(get_folder_size(folder.path_arg())).unwrap()
    }

    #[test]
    fn storage_ignores_unrelated_and_legacy_videos_even_with_sidecars() {
        let folder = RecordingTestFolder::new();
        let unrelated = folder.path().join("holiday.mp4");
        let legacy = folder.path().join("screen_recording_20260908_151832.mp4");
        let renamed_legacy = folder.path().join("voidscar-arena-14-20260908-1518.mp4");
        for path in [&unrelated, &legacy, &renamed_legacy] {
            write_library_mp4_fixture(path, 64);
            recording_metadata::upsert_recording_note(path, None, 1.0, "Watch this").unwrap();
        }

        let cleanup = cleanup_recording_storage(folder.path(), 1, 1).unwrap();
        assert_eq!(cleanup.deleted_count, 0);
        assert_eq!(measure_folder_size(&folder), 0);
        assert!(unrelated.is_file() && legacy.is_file() && renamed_legacy.is_file());
        assert_eq!(read_recordings_list(&folder.path_arg()).unwrap().len(), 3);
    }

    #[test]
    fn startup_cleanup_allows_one_100_mb_recording_below_a_5_gb_limit() {
        const MIB: u64 = 1024 * 1024;
        let folder = RecordingTestFolder::new();
        let path = folder.path().join("screen_recording_20260908_151832.mp4");
        write_library_mp4_fixture(&path, 100 * MIB as u32);
        finish_library_recording(path.to_str().unwrap());
        let size = fs::metadata(&path).unwrap().len();
        assert_eq!(measure_folder_size(&folder), size);

        let cleanup = cleanup_recording_storage(folder.path(), 5 * 1024 * MIB, 6 * 1024 * MIB)
            .expect("an estimated hour over budget must not block a recording start");
        assert_eq!(cleanup.deleted_count, 0);
        assert!(path.is_file());

        assert!(cleanup_recording_storage(folder.path(), size, 1).is_err());
        assert!(path.is_file());
    }

    #[cfg(windows)]
    #[test]
    fn cleanup_deletes_renamed_mythic_plus_recording_but_keeps_newest_and_unrelated_videos() {
        let folder = RecordingTestFolder::new();
        let original = folder.path().join("screen_recording_20260908_151832.mp4");
        write_library_mp4_fixture(&original, 64);
        let mut metadata = recording_metadata::RecordingMetadata::new(&original);
        metadata.zone_name = Some("Voidscar Arena".to_string());
        metadata.key_level = Some(14);
        recording_metadata::lock_recording_metadata_update()
            .unwrap()
            .write(&original, &metadata)
            .unwrap();
        let renamed = folder.path().join("voidscar-arena-14-20260908-1518.mp4");
        assert_eq!(
            finish_library_recording(original.to_str().unwrap()),
            renamed.to_str().unwrap()
        );
        assert!(!original.exists());
        let renamed_size = fs::metadata(&renamed).unwrap().len();
        let renamed_sidecar = renamed.with_extension("meta.json");
        assert!(renamed_sidecar.is_file());

        let newest = folder.path().join("window_recording_20260908_153500.mp4");
        write_library_mp4_fixture(&newest, 128);
        finish_library_recording(newest.to_str().unwrap());
        let newest_size = fs::metadata(&newest).unwrap().len();
        let unrelated = folder.path().join("holiday.mp4");
        write_library_mp4_fixture(&unrelated, 256);
        recording_metadata::upsert_recording_note(&unrelated, None, 1.0, "Watch this").unwrap();
        assert_eq!(measure_folder_size(&folder), renamed_size + newest_size);

        let cleanup = cleanup_recording_storage(folder.path(), newest_size, 0).unwrap();
        assert_eq!(cleanup.deleted_count, 1);
        assert_eq!(
            cleanup.deleted_files,
            ["voidscar-arena-14-20260908-1518.mp4"]
        );
        assert_eq!(cleanup.freed_bytes, renamed_size);
        assert!(!renamed.exists());
        assert!(!renamed_sidecar.exists());
        assert!(newest.is_file());
        assert!(unrelated.is_file() && unrelated.with_extension("meta.json").is_file());
        assert_eq!(measure_folder_size(&folder), newest_size);
    }

    #[test]
    fn storage_ignores_truncated_ownership_and_marker_bytes_inside_media() {
        let folder = RecordingTestFolder::new();
        let truncated = folder.path().join("truncated.mp4");
        let embedded = folder.path().join("embedded.mp4");
        for path in [&truncated, &embedded] {
            write_library_mp4_fixture(path, 64);
            finish_library_recording(path.to_str().unwrap());
        }
        assert!(measure_folder_size(&folder) > 0);

        let file = fs::OpenOptions::new().write(true).open(&truncated).unwrap();
        file.set_len(file.metadata().unwrap().len() - 1).unwrap();
        drop(file);

        // Extend the mdat box to include the marker bytes in its payload.
        let mut file = fs::OpenOptions::new().write(true).open(&embedded).unwrap();
        let mdat_size = (file.metadata().unwrap().len() - 24) as u32;
        file.seek(SeekFrom::Start(24)).unwrap();
        file.write_all(&mdat_size.to_be_bytes()).unwrap();
        drop(file);

        assert_eq!(measure_folder_size(&folder), 0);
    }

    #[test]
    fn failed_ownership_stamp_leaves_the_finished_video_intact_and_unowned() {
        let folder = RecordingTestFolder::new();
        let path = folder.path().join("ends-with-open-mdat.mp4");
        write_library_mp4_fixture(&path, 64);
        // A zero-size mdat extends to EOF. It is valid video, but unsafe to append a box to.
        let mut file = fs::OpenOptions::new().write(true).open(&path).unwrap();
        file.seek(SeekFrom::Start(24)).unwrap();
        file.write_all(&[0; 4]).unwrap();
        drop(file);
        let contents = fs::read(&path).unwrap();

        assert_eq!(
            finish_library_recording(path.to_str().unwrap()),
            path.to_str().unwrap()
        );
        assert_eq!(fs::read(path).unwrap(), contents);
        assert_eq!(measure_folder_size(&folder), 0);
    }

    #[test]
    fn direct_gpu_capture_is_off_for_legacy_recording_commands() {
        let mut command = serde_json::json!({
            "video_quality": "high",
            "frame_rate": 30,
            "bitrate": 12_000_000,
            "enable_system_audio": false,
            "enable_recording_diagnostics": false,
        });
        let legacy: RecordingSettings = serde_json::from_value(command.clone()).unwrap();
        assert!(!legacy.enable_direct_gpu_capture);

        command["enable_direct_gpu_capture"] = true.into();
        let enabled: RecordingSettings = serde_json::from_value(command).unwrap();
        assert!(enabled.enable_direct_gpu_capture);
    }

    #[test]
    fn close_to_tray_requires_a_saved_true_preference() {
        use serde_json::json;

        assert!(!close_to_tray_from_settings(&json!({})));
        for value in [
            json!({}),
            json!({ "closeToTray": false }),
            json!({ "closeToTray": "true" }),
        ] {
            assert!(!close_to_tray_from_settings(
                &json!({ "recording-settings": value })
            ));
        }
        assert!(close_to_tray_from_settings(
            &json!({ "recording-settings": { "closeToTray": true } })
        ));
    }

    #[test]
    fn reads_custom_output_folder_from_stored_settings() {
        let value = serde_json::json!({
            "recording-settings": {
                "outputFolder": "D:\\videos"
            }
        });

        assert_eq!(
            output_folder_from_settings_value(&value).as_deref(),
            Some("D:\\videos")
        );
    }

    #[test]
    fn ignores_blank_output_folder_in_stored_settings() {
        let value = serde_json::json!({
            "recording-settings": {
                "outputFolder": "   "
            }
        });

        assert_eq!(output_folder_from_settings_value(&value), None);
    }

    #[test]
    fn ignores_settings_without_output_folder() {
        let value = serde_json::json!({
            "recording-settings": {
                "startMinimized": true
            }
        });

        assert_eq!(output_folder_from_settings_value(&value), None);
    }
}
