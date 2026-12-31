use crate::metadata::{lock_recording_metadata_update, read_recording_metadata};
use serde::Serialize;
use std::path::Path;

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

/// Explicit deletion does not require an ownership stamp. Do not use for quota cleanup.
pub fn delete_recording_files(path: &Path) -> Result<(), String> {
    let metadata_update = lock_recording_metadata_update()?;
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

pub fn read_recordings_list(path: &Path) -> Result<Vec<RecordingInfo>, String> {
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

            let sidecar_metadata = match read_recording_metadata(&path) {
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

#[cfg(test)]
mod tests;
