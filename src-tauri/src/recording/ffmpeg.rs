use std::path::{Path, PathBuf};

pub(super) use floorpov_capture::ffmpeg::{
    encoder_candidates, list_available_video_encoders, video_encoder_label, DIRECT_COLOR, ENCODERS,
};
use tauri::path::BaseDirectory;
use tauri::{AppHandle, Manager};

use super::model::FFMPEG_RESOURCE_PATH;

pub(crate) fn resolve_ffmpeg_binary_path(app_handle: &AppHandle) -> Result<PathBuf, String> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(resource_path) = app_handle
        .path()
        .resolve(FFMPEG_RESOURCE_PATH, BaseDirectory::Resource)
    {
        candidates.push(resource_path);
    }
    let manifest_candidate = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(FFMPEG_RESOURCE_PATH);
    candidates.push(manifest_candidate.clone());
    if let Ok(current_executable) = std::env::current_exe() {
        if let Some(directory) = current_executable.parent() {
            candidates.push(directory.join("ffmpeg.exe"));
            candidates.push(directory.join("resources").join(FFMPEG_RESOURCE_PATH));
        }
    }
    candidates.into_iter().find(|path| path.is_file()).ok_or_else(|| format!(
        "FFmpeg binary was not found. Place ffmpeg.exe at '{}' or rebuild the app so bundled resources are available.", manifest_candidate.display()))
}

/// The optional writer is not bundled and must never replace the normal file tools.
pub(super) fn clocked_binary_path(app: &AppHandle) -> Result<PathBuf, String> {
    app.path()
        .app_local_data_dir()
        .map(|dir| dir.join("recording-trial/ffmpeg.exe"))
        .map_err(|error| format!("Cannot locate the recording trial: {error}"))
}

/// Keep the verified file open without write or delete sharing until the session ends.
pub(super) fn verify_clocked_binary(path: &Path) -> Result<std::fs::File, String> {
    use sha2::{Digest, Sha256};
    let config: serde_json::Value = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../build/ffmpeg-clocked.json"
    )))
    .map_err(|error| error.to_string())?;
    let (mut file, _) = super::storage::open_recording_source(path)
        .map_err(|_| "The recording trial needs its own FFmpeg build. Run scripts/fetch-ffmpeg.ps1 -Clocked or unset FLOORPOV_RECORDER.")?;
    let mut digest = Sha256::new();
    std::io::copy(&mut file, &mut digest)
        .map_err(|error| format!("Cannot read the trial FFmpeg build: {error}"))?;
    if config["platforms"]["win-x64"]["binarySha256"] != format!("{:x}", digest.finalize()) {
        return Err("The trial FFmpeg checksum does not match. Run scripts/fetch-ffmpeg.ps1 -Clocked again.".into());
    }
    Ok(file)
}

#[cfg(test)]
mod tests {
    #[test]
    fn clocked_writer_rejects_missing_or_unpinned_executables() {
        let folder = super::super::tests::RecordingTestFolder::new();
        let path = folder.path().join("ffmpeg.exe");
        assert!(super::verify_clocked_binary(&path).is_err());
        std::fs::write(&path, b"unverified").unwrap();
        assert!(super::verify_clocked_binary(&path)
            .unwrap_err()
            .contains("checksum"));
    }
}
