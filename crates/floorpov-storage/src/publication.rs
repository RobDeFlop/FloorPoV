//! Bind short-pull discard to the video moved out of the segment workspace.
use crate::{file, metadata, quota, RecordingFileIdentity};
use std::io;
use std::path::{Path, PathBuf};

#[cfg(windows)]
use std::fs::{File, OpenOptions};

/// A successful publication can lack evidence. It is still a playable save.
pub struct PublishedRecording {
    path: PathBuf,
    #[cfg(windows)]
    proof: Option<PublicationProof>,
}

#[cfg(windows)]
struct PublicationProof {
    // Keep the file ID live and deny writes through the discard decision.
    _pin: File,
    identity: RecordingFileIdentity,
}

#[cfg(windows)]
impl PublicationProof {
    fn capture(source: &Path) -> io::Result<Self> {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_DELETE, FILE_SHARE_READ};

        let stamped = quota::stamp_and_lock(source)?;
        let identity = file::recording_file_identity(&stamped)?;
        // The stamp handle has write access. Keep its file ID live across the
        // switch to a read handle that denies writers but permits renames.
        let mut options = OpenOptions::new();
        options.read(true);
        let Some((bridge, _)) = file::open_regular_recording(source, options)? else {
            return Err(io::Error::other("Not a regular staged recording"));
        };
        if file::recording_file_identity(&bridge)? != identity {
            return Err(io::Error::other("Staged recording changed during stamping"));
        }
        drop(stamped);

        let mut options = OpenOptions::new();
        options.share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE);
        let Some((pin, _)) = quota::open_owned_recording(source, options)? else {
            return Err(io::Error::other("Missing staged recording ownership"));
        };
        if file::recording_file_identity(&pin)? != identity {
            return Err(io::Error::other(
                "Staged recording changed before publication",
            ));
        }
        Ok(Self {
            _pin: pin,
            identity,
        })
    }

    fn verify(&self, identity: RecordingFileIdentity) -> io::Result<()> {
        if identity != self.identity {
            return Err(io::Error::other("Published recording was replaced"));
        }
        Ok(())
    }
}

pub fn publish_recording(
    source: &Path,
    destination: &Path,
    reservation: RecordingFileIdentity,
) -> Result<PublishedRecording, String> {
    #[cfg(windows)]
    let proof = PublicationProof::capture(source);
    let released = file::discard_empty_recording(destination, reservation)
        .map_err(|error| error.to_string())?;
    file::publish_new(source, destination)
        .map_err(|error| format!("Could not publish recording: {error}"))?;
    #[cfg(not(windows))]
    tracing::warn!(
        released,
        "Recording ownership and exact-file discard are unsupported on this platform"
    );
    #[cfg(windows)]
    let proof = proof
        .and_then(|proof| {
            if !released || destination.extension().is_none_or(|ext| ext != "mp4") {
                return Err(io::Error::other("Missing matching MP4 reservation"));
            }
            // MoveFileW takes a name. Never adopt the identity of a racing replacement.
            let (_published, identity) = file::open_recording_source(destination)?;
            proof.verify(identity)?;
            Ok(proof)
        })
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

    pub fn rename_if_named(&mut self, fallback_timestamp: impl FnOnce() -> String) {
        let (path, metadata_ok) = metadata::rename_for_library(&self.path, fallback_timestamp);
        self.path = path;
        if !metadata_ok {
            tracing::warn!(path = %self.path.display(), "Disabled discard after library naming error");
            #[cfg(windows)]
            self.proof.take();
        }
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
            .ok_or_else(|| io::Error::other("Missing publication evidence"))?;
        let Some((video, _)) = quota::open_owned_recording_for_deletion(&self.path)? else {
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
