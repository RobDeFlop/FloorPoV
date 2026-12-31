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
    FileDispositionInfo, FileIdInfo, GetFileInformationByHandleEx, SetFileInformationByHandle,
    DELETE, FILE_ATTRIBUTE_REPARSE_POINT, FILE_DISPOSITION_INFO, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_READ, FILE_ID_INFO, FILE_SHARE_READ,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RecordingFileIdentity(u64, u128);

impl RecordingFileIdentity {
    pub fn bytes(self) -> [u8; 24] {
        let mut bytes = [0; 24];
        bytes[..8].copy_from_slice(&self.0.to_le_bytes());
        bytes[8..].copy_from_slice(&self.1.to_le_bytes());
        bytes
    }
}

#[cfg(windows)]
pub fn recording_file_identity(file: &File) -> io::Result<RecordingFileIdentity> {
    let mut information = FILE_ID_INFO::default();
    // SAFETY: The live handle and correctly sized output buffer are valid for this call.
    let success = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileIdInfo,
            (&raw mut information).cast(),
            std::mem::size_of::<FILE_ID_INFO>() as u32,
        )
    };
    if success == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(RecordingFileIdentity(
        information.VolumeSerialNumber,
        u128::from_le_bytes(information.FileId.Identifier),
    ))
}

#[cfg(unix)]
pub fn recording_file_identity(file: &File) -> io::Result<RecordingFileIdentity> {
    use std::os::unix::fs::MetadataExt;
    let metadata = file.metadata()?;
    Ok(RecordingFileIdentity(metadata.dev(), metadata.ino().into()))
}

pub fn open_recording_source(path: &Path) -> io::Result<(File, RecordingFileIdentity)> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    options.share_mode(FILE_SHARE_READ);
    let Some((file, _)) = open_regular_recording(path, options)? else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Not a regular video file",
        ));
    };
    let identity = recording_file_identity(&file)?;
    Ok((file, identity))
}

// Even a delete-sharing probe can keep an empty file delete-pending on Windows.
// Serialize just the named open and empty-handle drop with the no-replace move.
#[cfg(windows)]
static RESERVATIONS: std::sync::RwLock<()> = std::sync::RwLock::new(());

#[cfg(all(test, windows))]
thread_local! {
    pub(crate) static EMPTY_PROBE: std::cell::Cell<Option<Box<dyn FnOnce()>>> = const { std::cell::Cell::new(None) };
    pub(crate) static PUBLISH_WAITING: std::cell::Cell<Option<Box<dyn FnOnce()>>> = const { std::cell::Cell::new(None) };
}

/// Only nonempty files can escape the reservation gate. Marker reads and content
/// verification run on the returned handle without holding the gate.
pub(crate) fn open_library_recording(
    path: &Path,
    options: OpenOptions,
) -> io::Result<Option<(File, Metadata)>> {
    #[cfg(windows)]
    let _probe = RESERVATIONS
        .read()
        .map_err(|_| io::Error::other("Reservation lock poisoned"))?;
    let Some((file, metadata)) = open_regular_recording(path, options)? else {
        return Ok(None);
    };
    if metadata.len() == 0 {
        #[cfg(all(test, windows))]
        if let Some(hold) = EMPTY_PROBE.take() {
            hold();
        }
        drop(file);
        return Ok(None);
    }
    Ok(Some((file, metadata)))
}

/// Reopening by name could deny deletion of a replacement reservation. Pin the
/// candidate itself, then check that the original name still identifies it.
#[cfg(windows)]
pub(crate) fn pin_recording_source(probe: &File, path: &Path) -> io::Result<File> {
    use std::os::windows::io::FromRawHandle;
    use windows_sys::Win32::{Foundation::INVALID_HANDLE_VALUE, Storage::FileSystem::ReOpenFile};

    // SAFETY: probe stays open for this call. ReOpenFile creates an independent handle.
    let handle =
        unsafe { ReOpenFile(probe.as_raw_handle(), FILE_GENERIC_READ, FILE_SHARE_READ, 0) };
    if handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the successful call returned a new handle owned only by video.
    let video = unsafe { File::from_raw_handle(handle) };
    let mut options = OpenOptions::new();
    options.read(true);
    if let Some((named, _)) = open_library_recording(path, options)? {
        if recording_file_identity(&named)? == recording_file_identity(&video)? {
            return Ok(video);
        }
    }
    Err(io::Error::other("Recording changed during verification"))
}

/// Reject non-files and Windows reparse points. The caller selects access and sharing.
pub fn open_regular_recording(
    path: &Path,
    options: OpenOptions,
) -> io::Result<Option<(File, Metadata)>> {
    #[cfg(windows)]
    let options = {
        let mut options = options;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS);
        options
    };
    #[cfg(not(windows))]
    if !std::fs::symlink_metadata(path)?.is_file() {
        return Ok(None);
    }

    let file = options.open(path)?;
    let metadata = file.metadata()?;
    #[cfg(windows)]
    if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Ok(None);
    }
    Ok(metadata.is_file().then_some((file, metadata)))
}

pub(crate) fn replace_reservation(
    source: &Path,
    destination: &Path,
    expected: RecordingFileIdentity,
) -> io::Result<bool> {
    #[cfg(all(test, windows))]
    if let Some(waiting) = PUBLISH_WAITING.take() {
        assert!(matches!(
            RESERVATIONS.try_write(),
            Err(std::sync::TryLockError::WouldBlock)
        ));
        waiting();
    }
    #[cfg(windows)]
    let _publish = RESERVATIONS
        .write()
        .map_err(|_| io::Error::other("Reservation lock poisoned"))?;
    let released = release_empty_recording(destination, expected)?;
    publish_new(source, destination)?;
    Ok(released)
}

fn publish_new(source: &Path, destination: &Path) -> io::Result<()> {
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

#[cfg(windows)]
pub fn discard_synthetic_file(path: &Path, expected: RecordingFileIdentity) -> io::Result<()> {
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

pub fn discard_empty_recording(path: &Path, expected: RecordingFileIdentity) -> io::Result<bool> {
    #[cfg(windows)]
    let _discard = RESERVATIONS
        .write()
        .map_err(|_| io::Error::other("Reservation lock poisoned"))?;
    release_empty_recording(path, expected)
}

fn release_empty_recording(path: &Path, expected: RecordingFileIdentity) -> io::Result<bool> {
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
                return Ok(true);
            }
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    #[cfg(not(windows))]
    let _ = (path, expected);
    Ok(false)
}

#[cfg(windows)]
pub(crate) fn mark_recording_for_deletion(file: &File) -> io::Result<()> {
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
