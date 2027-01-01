//! Bind short-pull discard and save warnings to the video moved out of the segment workspace.
use crate::{file, metadata, save_warnings::VideoVersion, RecordingFileIdentity};
use std::io;
use std::path::{Path, PathBuf};

#[cfg(windows)]
use crate::quota;
#[cfg(windows)]
use std::fs::{File, OpenOptions};
#[cfg(windows)]
use std::os::windows::fs::OpenOptionsExt;
#[cfg(windows)]
use windows_sys::Win32::{
    Foundation::{ERROR_LOCK_VIOLATION, ERROR_SHARING_VIOLATION},
    Storage::FileSystem::{
        DELETE, FILE_GENERIC_READ, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    },
};

#[cfg(windows)]
fn is_contention(error: &io::Error) -> bool {
    matches!(
        error.raw_os_error().map(|code| code as u32),
        Some(ERROR_SHARING_VIOLATION | ERROR_LOCK_VIOLATION)
    )
}

#[cfg(windows)]
fn retry_contention<T>(
    delays_ms: &mut impl Iterator<Item = u64>,
    mut operation: impl FnMut() -> io::Result<T>,
) -> io::Result<T> {
    loop {
        match operation() {
            Err(error) if is_contention(&error) => {
                let Some(delay) = delays_ms.next() else {
                    return Err(error);
                };
                std::thread::sleep(std::time::Duration::from_millis(delay));
            }
            result => return result,
        }
    }
}

/// A successful publication can lack evidence. It is still a playable save.
pub struct PublishedRecording {
    path: PathBuf,
    #[cfg(windows)]
    proof: Option<PublicationProof>,
}

#[cfg(windows)]
struct PublicationProof {
    // Never close the stamp writer and assume a second handle saw the same bytes.
    pin: File,
    can_discard: bool,
}

#[cfg(windows)]
impl PublicationProof {
    fn open_staged(source: &Path, write: bool) -> io::Result<File> {
        let mut options = OpenOptions::new();
        options
            .read(true)
            .write(write)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE);
        let Some((pin, _)) = file::open_regular_recording(source, options)? else {
            return Err(io::Error::other("Not a regular staged recording"));
        };
        Ok(pin)
    }

    fn capture(source: &Path) -> io::Result<Self> {
        let (pin, stamp) = match Self::open_staged(source, true) {
            Ok(mut pin) => {
                let stamp = quota::stamp_open_recording(&mut pin);
                (pin, stamp)
            }
            // A read-only pin can still exclude writers and identify a warning candidate.
            Err(error) => (Self::open_staged(source, false)?, Err(error)),
        };
        if let Err(error) = &stamp {
            tracing::warn!(%error, "Cannot stamp recording for automatic deletion");
        }
        Ok(Self {
            pin,
            can_discard: stamp.is_ok(),
        })
    }

    fn verify(&self, identity: RecordingFileIdentity) -> io::Result<()> {
        if identity != file::recording_file_identity(&self.pin)? {
            return Err(io::Error::other("Published recording was replaced"));
        }
        Ok(())
    }

    fn verify_path(&self, path: &Path) -> io::Result<File> {
        let mut options = OpenOptions::new();
        options.read(true);
        let opened = if self.can_discard {
            quota::open_owned_recording(path, options)?
        } else {
            file::open_library_recording(path, options)?
        };
        let (video, _) =
            opened.ok_or_else(|| io::Error::other("Unverified published recording"))?;
        self.verify(file::recording_file_identity(&video)?)?;
        Ok(video)
    }

    fn check_destination(mut self, destination: &Path, released: bool) -> io::Result<Self> {
        // MoveFileW takes a name. Only the staged pin can establish the expected ID.
        if let Err(error) = self.verify_path(destination) {
            if !is_contention(&error) {
                return Err(error);
            }
            tracing::warn!(%error, "Disabled discard after contention checking the published recording");
            self.can_discard = false;
        }
        if !released || destination.extension().is_none_or(|ext| ext != "mp4") {
            tracing::warn!("Disabled discard without matching MP4 reservation");
            self.can_discard = false;
        }
        Ok(self)
    }
}

pub fn publish_recording(
    source: &Path,
    destination: &Path,
    reservation: RecordingFileIdentity,
) -> io::Result<PublishedRecording> {
    #[cfg(windows)]
    let proof = PublicationProof::capture(source);
    let released = file::replace_reservation(source, destination, reservation)?;
    #[cfg(not(windows))]
    tracing::warn!(
        released,
        "Recording ownership and exact-file discard are unsupported on this platform"
    );
    #[cfg(windows)]
    let proof = proof
        .and_then(|proof| proof.check_destination(destination, released))
        .map_err(|error| {
            tracing::warn!(%error, "Saved recording without verified publication evidence");
        })
        .ok();
    Ok(PublishedRecording {
        path: destination.to_owned(),
        #[cfg(windows)]
        proof,
    })
}

impl PublishedRecording {
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// A naming failure alone revokes discard. Report loss only if the video moved
    /// without its sidecar, keeping the publication bound to the new video path.
    pub fn rename_if_named(
        &mut self,
        fallback_timestamp: impl FnOnce() -> String,
    ) -> Result<(), String> {
        let (path, naming) = metadata::rename_for_library(&self.path, fallback_timestamp);
        self.path = path;
        if !matches!(naming, metadata::Naming::Complete) {
            tracing::warn!(path = %self.path.display(), "Disabled discard after library naming error");
            #[cfg(windows)]
            if let Some(proof) = &mut self.proof {
                proof.can_discard = false;
            }
        }
        if matches!(naming, metadata::Naming::SidecarLost) {
            return Err("Could not move combat metadata with the recording.".into());
        }
        Ok(())
    }

    /// Only for a confirmed loss. Move the publication to a blocking worker first;
    /// the next recording must not wait for these content checks.
    pub fn into_warning_version(self) -> io::Result<VideoVersion> {
        #[cfg(windows)]
        return self.verify_warning(|| {}, [25, 50, 100, 200, 400, 800].into_iter());
        #[cfg(not(windows))]
        Err(io::ErrorKind::Unsupported.into())
    }

    #[cfg(windows)]
    fn verify_warning(
        self,
        after_release: impl FnOnce(),
        mut delays_ms: impl Iterator<Item = u64>,
    ) -> io::Result<VideoVersion> {
        let proof = self
            .proof
            .ok_or_else(|| io::Error::other("Missing publication evidence"))?;
        // Share one retry budget across the handoff. Never restart from a path or
        // compute a new expected digest after releasing the staged pin.
        let expected = retry_contention(&mut delays_ms, || VideoVersion::digest(&proof.pin))?;
        // Keep the ID live while Windows finalizes the writer's modification time.
        // The bridge shares writes, so identity alone cannot verify this handoff.
        let bridge = retry_contention(&mut delays_ms, || proof.verify_path(&self.path))?;
        drop(proof);
        after_release();
        let video = retry_contention(&mut delays_ms, || {
            file::pin_recording_source(&bridge, &self.path)
        })?;
        retry_contention(&mut delays_ms, || VideoVersion::verify(&video, expected))
    }

    /// Consume only after policy requests discard for this complete recording.
    pub fn discard_short_pull(mut self) {
        if let Err(error) = self.try_discard() {
            tracing::warn!(path = %self.path.display(), %error, "Kept short recording");
        }
    }

    #[cfg(windows)]
    fn try_discard(&mut self) -> io::Result<()> {
        let update = metadata::lock_recording_metadata_update().map_err(io::Error::other)?;
        let proof = self
            .proof
            .take()
            .filter(|proof| proof.can_discard)
            .ok_or_else(|| io::Error::other("Missing discard authorization"))?;
        // Share the existing stamp writer. Its pin excludes all other writers;
        // the deleting handle also excludes replacement during sidecar cleanup.
        let mut options = OpenOptions::new();
        options
            .access_mode(FILE_GENERIC_READ | DELETE)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE);
        let Some((video, _)) = quota::open_owned_recording(&self.path, options)? else {
            return Err(io::Error::other("Not a regular FloorPoV recording"));
        };
        proof.verify(file::recording_file_identity(&video)?)?;
        file::mark_recording_for_deletion(&video)?;
        if let Err(error) = update.delete(&self.path) {
            tracing::warn!(path = %self.path.display(), %error, "Failed to delete recording metadata");
        }
        Ok(())
    }

    #[cfg(not(windows))]
    fn try_discard(&mut self) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

#[cfg(all(test, windows))]
mod tests;
