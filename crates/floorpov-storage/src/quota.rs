//! Reserve a recording output before enforcing the quota on stamped videos.
mod marker;

#[cfg(windows)]
use crate::file::mark_recording_for_deletion;
use crate::file::{open_regular_recording, recording_file_identity, RecordingFileIdentity};
use serde::Serialize;
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

#[cfg(windows)]
use std::os::windows::fs::OpenOptionsExt;
#[cfg(windows)]
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_SHARE_READ,
};

#[derive(Serialize, Clone)]
pub struct CleanupResult {
    pub deleted_count: usize,
    pub freed_bytes: u64,
    pub deleted_files: Vec<String>,
}

pub fn prepare_recording_storage(
    folder: &Path,
    prefix: &str,
    timestamp: &str,
    max_bytes: u64,
    required_space: u64,
) -> Result<(String, RecordingFileIdentity, CleanupResult), String> {
    // Secure a writable output before deleting anything. The unmarked reservation is not owned.
    let (output_path, reservation) = reserve_recording_output(folder, prefix, timestamp)?;
    let prepared = recording_file_identity(&reservation)
        .map_err(|error| format!("Failed to identify reserved recording output: {error}"))
        .and_then(|identity| {
            cleanup_recording_storage(folder, max_bytes, required_space)
                .map(|result| (identity, result))
        });
    match prepared {
        Ok((identity, result)) => Ok((output_path, identity, result)),
        Err(error) => {
            if let Err(rollback_error) = discard_output_reservation(reservation) {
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
        match create_output_reservation(&path) {
            Ok(file) => return Ok((path.to_string_lossy().into_owned(), file)),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(format!("Failed to reserve recording output: {error}")),
        }
    }
    Err("Could not find an unused recording filename".to_string())
}

fn create_output_reservation(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(windows)]
    options
        .access_mode(FILE_GENERIC_WRITE | DELETE)
        .share_mode(FILE_SHARE_READ);
    options.open(path)
}

fn discard_output_reservation(file: File) -> io::Result<()> {
    #[cfg(windows)]
    {
        mark_recording_for_deletion(&file)
    }
    #[cfg(not(windows))]
    {
        drop(file);
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Handle-based reservation rollback is not supported on this platform",
        ))
    }
}

pub fn measure_recording_storage(folder: &Path) -> Result<u64, String> {
    Ok(owned_recordings_size(&read_owned_recordings(folder)?))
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
        match owned_recording_metadata(&path) {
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

pub fn cleanup_recording_storage(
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

        let size_bytes = match delete_owned_recording(&path) {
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

#[cfg(windows)]
pub(crate) fn stamp_open_recording(file: &mut File) -> io::Result<()> {
    marker::write_storage_ownership(file, file.metadata()?.len())
}

#[cfg(windows)]
pub fn stamp_recording_ownership(path: &Path) -> io::Result<()> {
    let mut options = OpenOptions::new();
    // Deny writes and replacement during stamping. This does not prove which file was
    // published at the path before the handle was opened.
    options.read(true).write(true).share_mode(FILE_SHARE_READ);
    let Some((mut file, _)) = open_regular_recording(path, options)? else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Not a regular video file",
        ));
    };
    stamp_open_recording(&mut file)
}

#[cfg(not(windows))]
pub fn stamp_recording_ownership(_path: &Path) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "Guarded recording ownership stamping is not supported on this platform",
    ))
}

pub fn owned_recording_metadata(path: &Path) -> io::Result<Option<Metadata>> {
    Ok(open_owned_recording(path, OpenOptions::new())?.map(|(_, metadata)| metadata))
}

pub(crate) fn open_owned_recording(
    path: &Path,
    mut options: OpenOptions,
) -> io::Result<Option<(File, Metadata)>> {
    options.read(true);
    let Some((mut file, metadata)) = crate::file::open_library_recording(path, options)? else {
        return Ok(None);
    };
    if !marker::has_storage_ownership(&mut file, metadata.len())? {
        return Ok(None);
    }
    Ok(Some((file, metadata)))
}

#[cfg(windows)]
pub(crate) fn open_owned_recording_for_deletion(
    path: &Path,
) -> io::Result<Option<(File, Metadata)>> {
    let mut options = OpenOptions::new();
    // Prevent changes or path replacement while verifying and marking this handle for deletion.
    options
        .access_mode(FILE_GENERIC_READ | DELETE)
        .share_mode(FILE_SHARE_READ);
    open_owned_recording(path, options)
}

#[cfg(windows)]
fn delete_owned_recording(path: &Path) -> io::Result<Option<u64>> {
    let metadata_update =
        super::metadata::lock_recording_metadata_update().map_err(io::Error::other)?;
    let Some((file, metadata)) = open_owned_recording_for_deletion(path)? else {
        return Ok(None);
    };
    mark_recording_for_deletion(&file)?;

    // Keep the handle open while deleting the sidecar so another video cannot take this name.
    if let Err(error) = metadata_update.delete(path) {
        tracing::warn!(path = %path.display(), "Failed to delete recording metadata: {error}");
    }
    Ok(Some(metadata.len()))
}

#[cfg(not(windows))]
fn delete_owned_recording(_path: &Path) -> io::Result<Option<u64>> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "Handle-based recording deletion is not supported on this platform",
    ))
}

#[cfg(test)]
mod tests;
