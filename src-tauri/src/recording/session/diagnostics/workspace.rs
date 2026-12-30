//! One disposable fragmented MP4, never a user path or a recursive directory delete.
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, Write};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::time::Duration;

use sha2::{Digest, Sha256};
use tauri::{AppHandle, Manager};
use windows_sys::Win32::Storage::FileSystem::*;

use super::{Failure, SharedRecordingState};
use crate::recording::storage;

const MEDIA: &str = "gpu-test-v1.tmp";
const MARKER: &str = "gpu-test-v1.tmp:FloorPoV.GpuTest";

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(super) enum Cleanup {
    Checking,
    Pending,
    #[default]
    Clear,
}

impl Cleanup {
    pub(super) fn pending(self) -> Result<bool, ()> {
        match self {
            Self::Checking => Err(()),
            Self::Pending => Ok(true),
            Self::Clear => Ok(false),
        }
    }
}

// Pin the app cache and file against rename. Neither a junction nor a link in
// place of the reserved file is authority to write or delete its target.
fn pin_cache(cache: &Path) -> io::Result<File> {
    let handle = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(cache)?;
    let metadata = handle.metadata()?;
    if !metadata.is_dir() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(handle)
}

fn signature(cache: &File, media: &File) -> io::Result<[u8; 32]> {
    let mut digest = Sha256::new();
    digest.update(b"FloorPoV.GpuTest.v1");
    for handle in [cache, media] {
        digest.update(storage::recording_file_identity(handle)?.bytes());
        digest.update(handle.metadata()?.creation_time().to_le_bytes());
    }
    Ok(digest.finalize().into())
}

pub(super) struct Workspace {
    pub(super) path: PathBuf,
    media: File,
    _cache: File,
}

impl Workspace {
    pub(super) fn create(cache: &Path) -> io::Result<Self> {
        fs::create_dir_all(cache)?;
        let directory = pin_cache(cache)?;
        let path = cache.join(MEDIA);
        let reservation = Self::reserve(&path)?;
        let expected = signature(&directory, &reservation)?;
        let mut marker = File::create_new(cache.join(MARKER))?;
        marker.write_all(&expected)?;
        marker.sync_all()?;
        drop(marker);

        // Only a durable marker can take over cleanup from the kernel.
        let disposition = FILE_DISPOSITION_INFO_EX {
            Flags: FILE_DISPOSITION_FLAG_ON_CLOSE,
        };
        // SAFETY: the live reservation and disposition remain valid for this synchronous call.
        if unsafe {
            SetFileInformationByHandle(
                reservation.as_raw_handle(),
                FileDispositionInfoEx,
                std::ptr::from_ref(&disposition).cast(),
                std::mem::size_of_val(&disposition) as u32,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        // FFmpeg readers don't share DELETE. Reopen without it and pin the same identity
        // before allowing any writes, even if the path changed between opens.
        drop(reservation);
        let media = OpenOptions::new()
            .write(true)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(&path)?;
        if signature(&directory, &media)? != expected {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(Self {
            path,
            media,
            _cache: directory,
        })
    }

    fn reserve(path: &Path) -> io::Result<File> {
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_DELETE_ON_CLOSE)
            .open(path)
    }

    pub(super) fn output(&self) -> Result<File, Failure> {
        let mut file = self.media.try_clone().map_err(|_| Failure::Storage)?;
        file.set_len(0)
            .and_then(|_| file.rewind())
            .map_err(|_| Failure::Storage)?;
        Ok(file)
    }
}

pub(super) fn remove(cache: &Path) -> io::Result<Cleanup> {
    let directory = match pin_cache(cache) {
        Ok(handle) => handle,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Cleanup::Clear),
        Err(error) => return Err(error),
    };
    let path = cache.join(MEDIA);
    let media = match OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
        .open(&path)
    {
        Ok(handle) => handle,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Cleanup::Clear),
        Err(error) => return Err(error),
    };
    let metadata = media.metadata()?;
    if !metadata.is_file() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut marker = Vec::new();
    File::open(cache.join(MARKER))?
        .take(33)
        .read_to_end(&mut marker)?;
    if marker != signature(&directory, &media)? {
        return Err(io::ErrorKind::InvalidData.into());
    }
    // Re-check the identity on the deleting handle, not merely by filename.
    let expected = storage::recording_file_identity(&media)?;
    drop(media);
    if storage::discard_synthetic_file(&path, expected).is_err() || path.try_exists()? {
        return Ok(Cleanup::Pending);
    }
    Ok(Cleanup::Clear)
}

pub(crate) fn recover(app: &AppHandle) {
    let state = app.state::<SharedRecordingState>().inner().clone();
    state.blocking_write().diagnostics.cleanup = Cleanup::Checking;
    let Ok(cache) = app.path().app_cache_dir() else {
        tracing::warn!("GPU test cache unavailable");
        return;
    };
    tauri::async_runtime::spawn(retry(state, cache));
}

pub(super) async fn retry(state: SharedRecordingState, cache: PathBuf) {
    // A worker that obtained an exclusive reservation must account for it even
    // if later access to the marker itself is denied. Startup has no such proof.
    let owned = state.read().await.diagnostics.first_deletion.is_some();
    let mut delay = Duration::from_millis(250);
    loop {
        let folder = cache.clone();
        let outcome = tauri::async_runtime::spawn_blocking(move || remove(&folder)).await;
        {
            let mut gate = state.write().await;
            if let Some(first) = gate.diagnostics.first_deletion.take() {
                first.send_replace(true);
            }
            let cleanup = &mut gate.diagnostics.cleanup;
            match outcome {
                Ok(Ok(Cleanup::Clear)) => {
                    *cleanup = Cleanup::Clear;
                    return;
                }
                result if owned || matches!(result, Ok(Ok(Cleanup::Pending))) => {
                    if *cleanup != Cleanup::Pending {
                        tracing::warn!("GPU test file still present; retrying deletion");
                    }
                    *cleanup = Cleanup::Pending;
                }
                _ => {} // Unknown ownership cannot authorize work or clear a known failure.
            }
        }
        tokio::time::sleep(delay).await;
        delay = (delay * 2).min(Duration::from_secs(5));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recording::tests::RecordingTestFolder;

    #[test]
    fn interrupted_reservation_never_leaves_an_unstamped_file() {
        let folder = RecordingTestFolder::new();
        let cache = folder.path();
        let target = cache.join(MEDIA);
        for partial in [false, true] {
            let reservation = Workspace::reserve(&target).unwrap();
            if partial {
                fs::write(cache.join(MARKER), b"partial").unwrap();
            }
            drop(reservation);
            assert!(!target.try_exists().unwrap());
            assert_eq!(remove(cache).unwrap(), Cleanup::Clear);
        }
        drop(Workspace::create(cache).unwrap());
        assert_eq!(remove(cache).unwrap(), Cleanup::Clear);
    }

    #[test]
    fn restart_retries_only_the_stamped_file_without_a_path_or_report_manifest() {
        let folder = RecordingTestFolder::new();
        let cache = folder.path();
        let target = cache.join(MEDIA);
        let workspace = Workspace::create(cache).unwrap();
        workspace.output().unwrap().write_all(b"synthetic").unwrap();
        drop(workspace);
        assert_eq!(fs::read_dir(cache).unwrap().count(), 1);
        assert_eq!(fs::read(cache.join(MARKER)).unwrap().len(), 32);
        let other = cache.join("user.mp4");
        fs::write(&other, b"unrelated").unwrap();
        let lock = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(&target)
            .unwrap();
        let state = SharedRecordingState::default();
        state.blocking_write().diagnostics.cleanup = Cleanup::Checking;
        let recovery = tauri::async_runtime::spawn(retry(state.clone(), cache.to_owned()));
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while state.blocking_read().diagnostics.cleanup != Cleanup::Pending {
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(10));
        }
        drop(lock);
        tauri::async_runtime::block_on(async {
            tokio::time::timeout(Duration::from_secs(4), recovery)
                .await
                .unwrap()
                .unwrap()
        });
        assert_eq!(state.blocking_read().diagnostics.cleanup, Cleanup::Clear);
        assert!(!target.exists());
        assert_eq!(fs::read(other).unwrap(), b"unrelated");
    }

    #[test]
    fn unrelated_replacement_survives_even_with_a_copied_stamp() {
        let folder = RecordingTestFolder::new();
        let cache = folder.path();
        let target = cache.join(MEDIA);
        drop(Workspace::create(cache).unwrap());
        let marker = fs::read(cache.join(MARKER)).unwrap();
        fs::rename(&target, cache.join("moved")).unwrap();
        fs::write(&target, b"not synthetic").unwrap();
        assert!(remove(cache).is_err());
        fs::write(cache.join(MARKER), marker).unwrap();
        assert!(remove(cache).is_err());
        assert!(Workspace::create(cache).is_err());
        assert_eq!(fs::read(target).unwrap(), b"not synthetic");
    }
}
