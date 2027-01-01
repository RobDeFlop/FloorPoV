//! Keep the handle, destination and native dialog entirely outside the report schema.
use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Component, Path, PathBuf, Prefix};
use std::ptr::{null, null_mut};

use serde::Serialize;
use tauri::{State, WebviewWindow};
use tokio::sync::watch;
use windows_sys::core::w;
use windows_sys::Wdk::Foundation::OBJECT_ATTRIBUTES;
use windows_sys::Wdk::Storage::FileSystem::{
    FileRenameInformation, NtCreateFile, NtSetInformationFile, FILE_CREATE,
    FILE_NON_DIRECTORY_FILE, FILE_OPEN_REPARSE_POINT, FILE_RENAME_INFORMATION,
    FILE_SYNCHRONOUS_IO_NONALERT,
};
use windows_sys::Win32::Foundation::{
    RtlNtStatusToDosError, INVALID_HANDLE_VALUE, OBJ_CASE_INSENSITIVE, UNICODE_STRING,
};
use windows_sys::Win32::Storage::FileSystem::*;
use windows_sys::Win32::System::IO::IO_STATUS_BLOCK;
use windows_sys::Win32::UI::Controls::Dialogs::*;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    MessageBoxW, IDNO, IDYES, MB_DEFBUTTON2, MB_ICONWARNING, MB_YESNO,
};

use super::{unique_id, DiagnosticState, SharedRecordingState};
use crate::recording::storage;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Export {
    Saved,
    Canceled,
    Failed,
}

impl DiagnosticState {
    pub(super) fn begin_export(
        &mut self,
        report_id: &str,
    ) -> Option<(Vec<u8>, watch::Sender<bool>)> {
        if self.cleanup != super::Cleanup::Clear || self.export_cleanup.is_some() {
            return None;
        }
        let (_, report) = self.latest.as_ref().filter(|(id, _)| id == report_id)?;
        let bytes = serde_json::to_vec_pretty(report)
            .inspect_err(|error| tracing::warn!(step = "serialize", kind = ?error.classify(), "GPU report serialization failed"))
            .ok()?;
        let (done, cleanup) = watch::channel(false);
        self.export_cleanup = Some(cleanup);
        Some((bytes, done))
    }
}

#[tauri::command]
pub(crate) async fn export_gpu_capture_report(
    window: WebviewWindow,
    state: State<'_, SharedRecordingState>,
    report_id: String,
) -> Result<Export, ()> {
    let Ok(owner) = window.hwnd() else {
        tracing::warn!(step = "owner", "GPU report dialog owner unavailable");
        return Ok(Export::Failed);
    };
    let owner = owner.0 as usize;
    Ok(run_export(
        state.inner().clone(),
        &report_id,
        move |bytes| match choose_destination(owner) {
            Ok(None) => Export::Canceled,
            Ok(Some(destination)) => match destination.write(|file| file.write_all(&bytes)) {
                Ok(()) => Export::Saved,
                Err(error) => {
                    log_io_failure("write", &error);
                    Export::Failed
                }
            },
            Err(()) => Export::Failed,
        },
    )
    .await)
}

pub(super) async fn run_export(
    state: SharedRecordingState,
    report_id: &str,
    worker: impl FnOnce(Vec<u8>) -> Export + Send + 'static,
) -> Export {
    let (bytes, done) = {
        let mut gate = state.write().await;
        if crate::recording::ensure_recording_can_start(&gate).is_err() {
            tracing::warn!(
                step = "admission",
                "Recording or quit blocks GPU report export"
            );
            return Export::Failed;
        }
        let Some(export) = gate.diagnostics.begin_export(report_id) else {
            tracing::warn!(
                step = "admission",
                "GPU report unavailable or diagnostics busy"
            );
            return Export::Failed;
        };
        export
    };
    // Only this detached owner releases admission. Losing the caller cannot
    // interrupt an authorized write, and a panicking worker still gets joined.
    tauri::async_runtime::spawn(async move {
        let result = tauri::async_runtime::spawn_blocking(move || worker(bytes)).await;
        let mut gate = state.write().await;
        gate.diagnostics.export_cleanup = None;
        done.send_replace(true);
        result.unwrap_or_else(|_| {
            tracing::warn!(step = "worker_join", "GPU report worker disconnected");
            Export::Failed
        })
    })
    .await
    .unwrap_or_else(|_| {
        tracing::warn!(step = "owner_join", "GPU report owner disconnected");
        Export::Failed
    })
}

fn log_io_failure(step: &'static str, error: &io::Error) {
    tracing::warn!(step, kind = ?error.kind(), code = error.raw_os_error(), "GPU report export failed");
}

fn choose_destination(owner: usize) -> Result<Option<Destination>, ()> {
    let mut buffer = vec![0u16; 32768];
    for (slot, unit) in buffer
        .iter_mut()
        .zip("floorpov-gpu-test.json".encode_utf16())
    {
        *slot = unit;
    }
    let mut picker = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner as _,
        lpstrFile: buffer.as_mut_ptr(),
        nMaxFile: buffer.len() as u32,
        lpstrFilter: w!("JSON (*.json)\0*.json\0"),
        lpstrDefExt: w!("json"),
        Flags: OFN_EXPLORER
            | OFN_NOCHANGEDIR
            | OFN_PATHMUSTEXIST
            | OFN_NOTESTFILECREATE
            | OFN_DONTADDTORECENT
            | OFN_HIDEREADONLY,
        ..Default::default()
    };
    // SAFETY: the owner is the invoking native window. The dialog borrows the
    // writable UTF-16 buffer synchronously and reports dismissal separately.
    if unsafe { GetSaveFileNameW(&mut picker) } == 0 {
        let code = unsafe { CommDlgExtendedError() };
        if code == 0 {
            return Ok(None);
        }
        tracing::warn!(step = "picker", code, "GPU report dialog failed");
        return Err(());
    }
    let end = buffer
        .iter()
        .position(|unit| *unit == 0)
        .ok_or_else(|| tracing::warn!(step = "picker", "Invalid GPU report dialog response"))?;
    let path = PathBuf::from(OsString::from_wide(&buffer[..end]));
    // OFN_OVERWRITEPROMPT doesn't tell the caller which file, if any, was
    // confirmed. Ask explicitly after identifying the selected file instead.
    Destination::authorize(&path, || {
        let prompt: Vec<_> = "Replace the existing file?\n\n"
            .encode_utf16()
            .chain(buffer[..end].iter().copied())
            .chain([0])
            .collect();
        // SAFETY: this synchronous, owner-modal prompt borrows terminated strings.
        match unsafe {
            MessageBoxW(
                owner as _,
                prompt.as_ptr(),
                w!("Export report"),
                MB_YESNO | MB_DEFBUTTON2 | MB_ICONWARNING,
            )
        } {
            IDYES => Ok(true),
            IDNO => Ok(false),
            _ => Err(io::Error::last_os_error()),
        }
    })
    .map_err(|error| log_io_failure("authorize", &error))
}

fn local_drive(path: &Path) -> bool {
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return false;
    };
    let (Prefix::Disk(letter) | Prefix::VerbatimDisk(letter)) = prefix.kind() else {
        return false;
    };
    let root = [letter as u16, b':' as u16, b'\\' as u16, 0];
    // SAFETY: a terminated drive root. Accept removable, fixed and RAM disks only.
    matches!(unsafe { GetDriveTypeW(root.as_ptr()) }, 2 | 3 | 6)
}

#[derive(PartialEq, Eq)]
struct FileVersion {
    identity: storage::RecordingFileIdentity,
    created: u64,
    modified: u64,
    changed: i64,
    length: u64,
}

impl FileVersion {
    fn read(file: &File) -> io::Result<Self> {
        let metadata = file.metadata()?;
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: the live file handle and output buffer last through this call.
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
            return Err(io::Error::last_os_error());
        }
        // ChangeTime also detects an edit that preserves size and last-write time.
        let mut basic = FILE_BASIC_INFO::default();
        // SAFETY: FileBasicInfo selects the exact type and size of the buffer.
        if unsafe {
            GetFileInformationByHandleEx(
                file.as_raw_handle(),
                FileBasicInfo,
                (&raw mut basic).cast(),
                size_of::<FILE_BASIC_INFO>() as u32,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        // A transacted write must not modify a second name via a hard link.
        if !metadata.is_file()
            || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
            || info.nNumberOfLinks != 1
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        Ok(Self {
            identity: storage::recording_file_identity(file)?,
            created: metadata.creation_time(),
            modified: metadata.last_write_time(),
            changed: basic.ChangeTime,
            length: metadata.len(),
        })
    }
}

// Keep the approved directory alive even if its name is reused. Check locality
// on the opened handle, not a second resolution of the picker path.
fn open_parent(path: &Path, share: FILE_SHARE_MODE) -> io::Result<File> {
    let directory = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES | FILE_TRAVERSE)
        .share_mode(share)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let metadata = directory.metadata()?;
    if !metadata.is_dir() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut buffer = vec![0u16; 32768];
    // SAFETY: the live directory and writable UTF-16 buffer span this call.
    let length = unsafe {
        GetFinalPathNameByHandleW(
            directory.as_raw_handle(),
            buffer.as_mut_ptr(),
            buffer.len() as u32,
            VOLUME_NAME_DOS,
        )
    } as usize;
    if length == 0 || length >= buffer.len() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let resolved = PathBuf::from(OsString::from_wide(&buffer[..length]));
    // The final DOS path has a verbatim prefix, even for an ordinary drive path.
    // Reject junctions in ancestors as well as a reparse point at the leaf.
    let selected = path.as_os_str().as_encoded_bytes();
    let selected = selected.strip_prefix(br"\\?\").unwrap_or(selected);
    if !local_drive(&resolved)
        || !resolved
            .as_os_str()
            .as_encoded_bytes()
            .strip_prefix(br"\\?\")
            .is_some_and(|actual| actual.eq_ignore_ascii_case(selected))
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(directory)
}

pub(super) struct Destination {
    path: PathBuf,
    directory: File,
    approved: Option<FileVersion>,
}

impl Destination {
    pub(super) fn authorize(
        path: &Path,
        confirm: impl FnOnce() -> io::Result<bool>,
    ) -> io::Result<Option<Self>> {
        let name = path.file_name().ok_or(io::ErrorKind::InvalidInput)?;
        if !local_drive(path)
            || !path.is_absolute()
            || name.encode_wide().any(|c| c == b':' as u16)
            || !path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
        let directory = open_parent(
            parent,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
        )?;
        let approved = match OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
        {
            Ok(file) => {
                let version = FileVersion::read(&file)?;
                if !confirm()? {
                    return Ok(None);
                }
                Some(version)
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        Ok(Some(Self {
            path: path.to_owned(),
            directory,
            approved,
        }))
    }

    fn pin_parent(&self) -> io::Result<File> {
        let parent = self.path.parent().ok_or(io::ErrorKind::InvalidInput)?;
        let current = open_parent(parent, FILE_SHARE_READ | FILE_SHARE_WRITE)?;
        if storage::recording_file_identity(&current)?
            != storage::recording_file_identity(&self.directory)?
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(current)
    }

    pub(super) fn write(self, write: impl FnOnce(&mut File) -> io::Result<()>) -> io::Result<()> {
        self.write_with_transaction(open_transaction, write)
    }

    pub(super) fn write_with_transaction(
        self,
        open: impl FnOnce(&Path) -> io::Result<(File, OwnedHandle)>,
        write: impl FnOnce(&mut File) -> io::Result<()>,
    ) -> io::Result<()> {
        let _pin = self.pin_parent()?;
        if let Some(version) = self.approved {
            let (mut file, transaction) = open(&self.path)?;
            if FileVersion::read(&file)? != version {
                return Err(io::ErrorKind::InvalidData.into());
            }
            file.set_len(0)?;
            write(&mut file)?;
            file.sync_all()?;
            drop(file);
            // SAFETY: all transacted file handles are closed before committing.
            if unsafe { CommitTransaction(transaction.as_raw_handle()) } == 0 {
                return Err(io::Error::last_os_error());
            }
            return Ok(());
        }
        let mut file = create_neighbor(&self.directory)?;
        let result = write(&mut file)
            .and_then(|_| file.sync_all())
            .and_then(|_| self.pin_parent())
            .and_then(|_| publish_new(&file, &self.directory, &self.path));
        if result.is_err() {
            if let Err(cleanup) = discard_partial_report(file) {
                log_io_failure("partial_cleanup", &cleanup);
            }
        }
        result
    }
}

fn discard_partial_report(file: File) -> io::Result<()> {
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

fn check_status(status: i32) -> io::Result<()> {
    if status != 0 {
        // SAFETY: the native call returned an NTSTATUS, not a Win32 last error.
        return Err(io::Error::from_raw_os_error(
            unsafe { RtlNtStatusToDosError(status) } as i32,
        ));
    }
    Ok(())
}

// Both operations resolve a single name relative to the same directory handle.
// A path swap between identity checks cannot redirect either operation.
fn create_neighbor(directory: &File) -> io::Result<File> {
    let mut name: Vec<_> = format!(
        ".floorpov-{}.tmp",
        unique_id().map_err(|_| io::ErrorKind::Other)?
    )
    .encode_utf16()
    .collect();
    let bytes = (name.len() * size_of::<u16>()) as u16;
    let filename = UNICODE_STRING {
        Length: bytes,
        MaximumLength: bytes,
        Buffer: name.as_mut_ptr(),
    };
    let attributes = OBJECT_ATTRIBUTES {
        Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
        RootDirectory: directory.as_raw_handle(),
        ObjectName: &filename,
        Attributes: OBJ_CASE_INSENSITIVE,
        ..Default::default()
    };
    let mut handle = null_mut();
    // SAFETY: the counted name and parent outlive this synchronous create-new
    // call. Deny writes and deletion until publication or handle-based rollback.
    check_status(unsafe {
        NtCreateFile(
            &mut handle,
            FILE_GENERIC_WRITE | DELETE,
            &attributes,
            &mut IO_STATUS_BLOCK::default(),
            null(),
            FILE_ATTRIBUTE_NORMAL,
            FILE_SHARE_READ,
            FILE_CREATE,
            FILE_NON_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT | FILE_SYNCHRONOUS_IO_NONALERT,
            null(),
            0,
        )
    })?;
    // SAFETY: successful synchronous creation transfers a new handle to us.
    Ok(unsafe { File::from_raw_handle(handle) })
}

fn publish_new(file: &File, directory: &File, path: &Path) -> io::Result<()> {
    let name = path
        .file_name()
        .ok_or(io::ErrorKind::InvalidInput)?
        .encode_wide()
        .collect::<Vec<_>>();
    let bytes = name.len() * size_of::<u16>();
    let size = size_of::<FILE_RENAME_INFORMATION>() + bytes;
    let mut buffer = vec![0usize; size.div_ceil(size_of::<usize>())];
    let info = buffer.as_mut_ptr().cast::<FILE_RENAME_INFORMATION>();
    // SAFETY: the zeroed, pointer-aligned buffer fits the header and UTF-16
    // payload. ReplaceIfExists stays false, including when a competitor wins.
    check_status(unsafe {
        (*info).RootDirectory = directory.as_raw_handle();
        (*info).FileNameLength = bytes as u32;
        (&raw mut (*info).FileName)
            .cast::<u16>()
            .copy_from_nonoverlapping(name.as_ptr(), name.len());
        NtSetInformationFile(
            file.as_raw_handle(),
            &mut IO_STATUS_BLOCK::default(),
            info.cast(),
            size as u32,
            FileRenameInformation,
        )
    })
}

// A check followed by a replacing rename still races. TxF binds validation and
// mutation to the same file. Unsupported volumes must fail without a fallback.
pub(super) fn open_transaction(path: &Path) -> io::Result<(File, OwnedHandle)> {
    // SAFETY: no optional arguments; closing the last uncommitted transaction
    // handle rolls it back, including on an early return after truncation.
    let transaction = unsafe { CreateTransaction(null_mut(), null_mut(), 0, 0, 0, 0, null()) };
    if transaction == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    let transaction = unsafe { OwnedHandle::from_raw_handle(transaction) };
    let path = path
        .as_os_str()
        .encode_wide()
        .chain([0])
        .collect::<Vec<_>>();
    // SAFETY: the path is terminated and the transaction outlives the file.
    let handle = unsafe {
        CreateFileTransactedW(
            path.as_ptr(),
            FILE_GENERIC_READ | FILE_GENERIC_WRITE,
            FILE_SHARE_READ,
            null(),
            OPEN_EXISTING,
            FILE_FLAG_OPEN_REPARSE_POINT,
            null_mut(),
            transaction.as_raw_handle(),
            null(),
            null(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    let file = unsafe { File::from_raw_handle(handle) };
    Ok((file, transaction))
}
