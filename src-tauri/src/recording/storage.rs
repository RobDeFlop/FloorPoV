//! File ownership checks for storage accounting and automatic deletion.

use std::fs::{File, Metadata, OpenOptions};
use std::io;
use std::path::Path;

use floorpov_storage::open_regular_recording;
pub(super) use floorpov_storage::{
    open_recording_source, recording_file_identity, RecordingFileIdentity,
};

#[cfg(windows)]
use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
#[cfg(windows)]
use windows_sys::Win32::Storage::FileSystem::{
    FileDispositionInfo, SetFileInformationByHandle, DELETE, FILE_DISPOSITION_INFO,
    FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_SHARE_READ,
};

pub(super) fn create_output_reservation(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(windows)]
    options
        .access_mode(FILE_GENERIC_WRITE | DELETE)
        .share_mode(FILE_SHARE_READ);
    options.open(path)
}

pub(super) fn publish_new(source: &Path, destination: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::MoveFileW;
        let wide = |path: &Path| {
            path.as_os_str()
                .encode_wide()
                .chain([0])
                .collect::<Vec<_>>()
        };
        // Unlike fs::rename, MoveFileW never replaces a competing destination.
        if unsafe { MoveFileW(wide(source).as_ptr(), wide(destination).as_ptr()) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
    #[cfg(not(windows))]
    std::fs::hard_link(source, destination)
}

pub(super) fn discard_output_reservation(file: File) -> io::Result<()> {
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

#[cfg(windows)]
pub(super) fn stamp_recording_ownership(path: &Path) -> io::Result<()> {
    let mut options = OpenOptions::new();
    // Deny writes and replacement during stamping. This does not prove which file was
    // published at the path before the handle was opened.
    options.read(true).write(true).share_mode(FILE_SHARE_READ);
    let Some((mut file, metadata)) = open_regular_recording(path, options)? else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Not a regular video file",
        ));
    };
    super::mp4::write_storage_ownership(&mut file, metadata.len())
}

#[cfg(not(windows))]
pub(super) fn stamp_recording_ownership(_path: &Path) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "Guarded recording ownership stamping is not supported on this platform",
    ))
}

pub(crate) fn owned_recording_metadata(path: &Path) -> io::Result<Option<Metadata>> {
    Ok(open_owned_recording(path, OpenOptions::new())?.map(|(_, metadata)| metadata))
}

fn open_owned_recording(
    path: &Path,
    mut options: OpenOptions,
) -> io::Result<Option<(File, Metadata)>> {
    options.read(true);
    let Some((mut file, metadata)) = open_regular_recording(path, options)? else {
        return Ok(None);
    };
    if !super::mp4::has_storage_ownership(&mut file, metadata.len())? {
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

pub(super) fn discard_synthetic_file(
    path: &Path,
    expected: RecordingFileIdentity,
) -> io::Result<()> {
    let mut options = OpenOptions::new();
    options
        .access_mode(FILE_GENERIC_READ | DELETE)
        .share_mode(FILE_SHARE_READ);
    let Some((file, _)) = open_regular_recording(path, options)? else {
        return Err(io::ErrorKind::InvalidInput.into());
    };
    if recording_file_identity(&file)? != expected {
        return Err(io::ErrorKind::InvalidData.into());
    }
    mark_recording_for_deletion(&file)
}

pub(super) fn discard_empty_recording(
    path: &Path,
    expected: RecordingFileIdentity,
) -> io::Result<()> {
    #[cfg(windows)]
    {
        let mut options = OpenOptions::new();
        options
            .access_mode(FILE_GENERIC_READ | DELETE)
            .share_mode(FILE_SHARE_READ);
        match open_regular_recording(path, options) {
            Ok(Some((file, metadata)))
                if metadata.len() == 0 && recording_file_identity(&file)? == expected =>
            {
                mark_recording_for_deletion(&file)?;
            }
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    #[cfg(not(windows))]
    let _ = (path, expected);
    Ok(())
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
    fn stamping_leaves_a_video_unowned_while_another_handle_can_write_it() {
        let folder = RecordingTestFolder::new();
        let path = folder.path().join("recording.mp4");
        write_library_mp4_fixture(&path, 64);
        let original = fs::read(&path).unwrap();
        let writer = OpenOptions::new().write(true).open(&path).unwrap();

        assert!(stamp_recording_ownership(&path).is_err());
        assert_eq!(fs::read(&path).unwrap(), original);
        assert!(owned_recording_metadata(&path).unwrap().is_none());

        drop(writer);
        stamp_recording_ownership(&path).unwrap();
        assert!(owned_recording_metadata(&path).unwrap().is_some());
    }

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
