//! File ownership checks for storage accounting and automatic deletion.

use std::fs::{File, Metadata, OpenOptions};
use std::io;
use std::path::Path;

#[cfg(windows)]
use std::os::windows::{
    fs::{MetadataExt, OpenOptionsExt},
    io::AsRawHandle,
};
#[cfg(windows)]
use windows_sys::Win32::Storage::FileSystem::{
    FileDispositionInfo, SetFileInformationByHandle, DELETE, FILE_ATTRIBUTE_REPARSE_POINT,
    FILE_DISPOSITION_INFO, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_GENERIC_READ, FILE_SHARE_READ,
};

pub(crate) fn owned_recording_metadata(path: &Path) -> io::Result<Option<Metadata>> {
    Ok(open_owned_recording(path, OpenOptions::new())?.map(|(_, metadata)| metadata))
}

fn open_owned_recording(
    path: &Path,
    mut options: OpenOptions,
) -> io::Result<Option<(File, Metadata)>> {
    #[cfg(windows)]
    options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS);
    #[cfg(not(windows))]
    if !std::fs::symlink_metadata(path)?.is_file() {
        return Ok(None);
    }

    let mut file = options.read(true).open(path)?;
    let metadata = file.metadata()?;
    #[cfg(windows)]
    if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Ok(None);
    }
    if !metadata.is_file() || !super::mp4::has_storage_ownership(&mut file)? {
        return Ok(None);
    }
    Ok(Some((file, metadata)))
}

#[cfg(windows)]
fn open_owned_recording_for_deletion(path: &Path) -> io::Result<Option<(File, Metadata)>> {
    let mut options = OpenOptions::new();
    // Prevent changes or path replacement while verifying and marking this handle for deletion.
    options
        .access_mode(FILE_GENERIC_READ | DELETE)
        .share_mode(FILE_SHARE_READ);
    open_owned_recording(path, options)
}

#[cfg(windows)]
fn mark_recording_for_deletion(file: &File) -> io::Result<()> {
    let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
    // SAFETY: The file handle and correctly sized disposition stay valid for this call.
    let changed = unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileDispositionInfo,
            (&raw const disposition).cast(),
            std::mem::size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    };
    if changed == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(windows)]
pub(crate) fn delete_owned_recording(path: &Path) -> io::Result<Option<u64>> {
    let Some((file, metadata)) = open_owned_recording_for_deletion(path)? else {
        return Ok(None);
    };
    mark_recording_for_deletion(&file)?;

    // Keep the handle open while deleting the sidecar so another video cannot take this name.
    if let Err(error) = super::metadata::delete_recording_metadata(path) {
        tracing::warn!(path = %path.display(), "Failed to delete recording metadata: {error}");
    }
    Ok(Some(metadata.len()))
}

#[cfg(not(windows))]
pub(crate) fn delete_owned_recording(_path: &Path) -> io::Result<Option<u64>> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "Handle-based recording deletion is not supported on this platform",
    ))
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use crate::recording::{
        finish_library_recording,
        tests::{write_library_mp4_fixture, RecordingTestFolder},
    };
    use std::fs;

    #[test]
    fn automatic_deletion_cannot_remove_an_unrelated_path_replacement() {
        let folder = RecordingTestFolder::new();
        let owned = folder.path().join("owned.mp4");
        write_library_mp4_fixture(&owned, 64);
        finish_library_recording(owned.to_str().unwrap());
        let unrelated = folder.path().join("unrelated.mp4");
        write_library_mp4_fixture(&unrelated, 256);
        let unrelated_contents = fs::read(&unrelated).unwrap();

        let (file, _) = open_owned_recording_for_deletion(&owned).unwrap().unwrap();
        assert!(fs::rename(&owned, folder.path().join("moved.mp4")).is_err());
        assert!(fs::rename(&unrelated, &owned).is_err());
        mark_recording_for_deletion(&file).unwrap();
        drop(file);
        assert!(!owned.exists());

        // A replacement since the folder scan must also survive.
        fs::rename(&unrelated, &owned).unwrap();
        assert_eq!(delete_owned_recording(&owned).unwrap(), None);
        assert_eq!(fs::read(&owned).unwrap(), unrelated_contents);
    }
}
