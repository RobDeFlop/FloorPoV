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
    FileIdInfo, GetFileInformationByHandleEx, FILE_ATTRIBUTE_REPARSE_POINT,
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_INFO, FILE_SHARE_READ,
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
