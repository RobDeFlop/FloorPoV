//! Durable native save outcomes. The caller classifies failures, not storage.
use crate::recording_file_identity;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
struct VideoMetadata {
    identity: [u8; 24],
    created: SystemTime,
    modified: SystemTime,
    size: u64,
}

impl VideoMetadata {
    fn read(file: &File) -> io::Result<Self> {
        let metadata = file.metadata()?;
        Ok(Self {
            identity: recording_file_identity(file)?.bytes(),
            created: metadata.created()?,
            modified: metadata.modified()?,
            size: metadata.len(),
        })
    }
}

/// Not evidence of ownership and never authority to delete a recording.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct VideoVersion {
    metadata: VideoMetadata,
    sha256: [u8; 32],
}

impl VideoVersion {
    pub(crate) fn digest(mut file: &File) -> io::Result<[u8; 32]> {
        // Marker inspection may have left this handle anywhere in the video.
        let offset = file.stream_position()?;
        file.rewind()?;
        let mut digest = Sha256::new();
        let size = io::copy(&mut file, &mut digest);
        file.seek(SeekFrom::Start(offset))?;
        if size? != file.metadata()?.len() {
            return Err(io::Error::other("Could not read the entire recording"));
        }
        Ok(digest.finalize().into())
    }

    #[cfg(windows)]
    pub(crate) fn verify(file: &File, expected: [u8; 32]) -> io::Result<Self> {
        if Self::digest(file)? != expected {
            return Err(io::Error::other("Published video changed"));
        }
        Ok(Self {
            metadata: VideoMetadata::read(file)?,
            sha256: expected,
        })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EntryWarnings {
    pub incomplete_video: bool,
    pub missing_combat_metadata: bool,
}

/// Only classified reasons may reach the notice. Leave unclassified errors out.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SaveReason {
    DiskFull,
    AccessDenied,
    DriveDisconnected,
    AlreadyExists,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttemptDetails {
    pub time_unix_ms: Option<i64>,
    pub activity: Option<String>,
    pub reason: Option<SaveReason>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct MissingVideo {
    pub id: u64,
    pub details: AttemptDetails,
}

#[derive(Default, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SaveWarnings {
    revision: u64,
    attempts: Vec<MissingVideo>,
    entries: Vec<(VideoVersion, EntryWarnings)>,
}

impl SaveWarnings {
    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn attempts(&self) -> impl ExactSizeIterator<Item = &MissingVideo> {
        self.attempts.iter().rev()
    }

    /// Directory entries include reservations. Do not pin a path for verification until
    /// a fully shared handle identifies a known video, even if the row is stale.
    pub fn warnings_for_row(
        &self,
        row: &crate::library::RecordingInfo,
    ) -> io::Result<EntryWarnings> {
        if row.size_bytes == 0
            || !self
                .entries
                .iter()
                .any(|(key, _)| key.metadata.size == row.size_bytes)
        {
            return Ok(EntryWarnings::default());
        }
        let path = Path::new(&row.file_path);
        let mut options = OpenOptions::new();
        options.read(true);
        let Some((probe, _)) = crate::file::open_library_recording(path, options)? else {
            return Ok(EntryWarnings::default());
        };
        let metadata = VideoMetadata::read(&probe)?;
        if !self.entries.iter().any(|(key, _)| key.metadata == metadata) {
            return Ok(EntryWarnings::default());
        }
        #[cfg(windows)]
        let probe = crate::file::pin_recording_source(&probe, path)?;
        self.warnings_for(&probe)
    }

    /// Use a protected video handle on a blocking worker. Library scans must start
    /// with `warnings_for_row` so that probing a stale name cannot block publication.
    pub fn warnings_for(&self, file: &File) -> io::Result<EntryWarnings> {
        if self.entries.is_empty() {
            return Ok(EntryWarnings::default());
        }
        let metadata = VideoMetadata::read(file)?;
        if !self.entries.iter().any(|(key, _)| key.metadata == metadata) {
            return Ok(EntryWarnings::default());
        }
        let sha256 = VideoVersion::digest(file)?;
        Ok(self
            .entries
            .iter()
            .find(|(key, _)| key.metadata == metadata && key.sha256 == sha256)
            .map(|(_, flags)| *flags)
            .unwrap_or_default())
    }

    fn advance(&mut self) -> io::Result<()> {
        self.revision = self
            .revision
            .checked_add(1)
            .ok_or_else(|| io::Error::other("Save warning revision exhausted"))?;
        Ok(())
    }

    fn load(path: &Path) -> io::Result<Self> {
        let bytes = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(error) => return Err(error),
        };
        let state: Self = serde_json::from_slice(&bytes)?;
        let mut previous = 0;
        for attempt in &state.attempts {
            if attempt.id <= previous || attempt.id > state.revision {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Invalid attempt sequence",
                ));
            }
            previous = attempt.id;
        }
        Ok(state)
    }

    fn persist(&self, path: &Path) -> io::Result<()> {
        let temp = path.with_extension("tmp");
        // The exclusive store lock excludes a live writer. A crash may leave staging behind.
        match fs::remove_file(&temp) {
            Ok(()) => (),
            Err(error) if error.kind() == io::ErrorKind::NotFound => (),
            Err(error) => return Err(error),
        }
        let mut file = File::create_new(&temp)?;
        file.write_all(&serde_json::to_vec(self)?)?;
        file.sync_all()?;
        drop(file);
        fs::rename(temp, path)
    }
}

enum Loss {
    Missing(AttemptDetails),
    Saved(VideoVersion, EntryWarnings),
}

/// Keep one instance on a blocking worker. Submit each native result once.
/// Failed additions stay queued; retry with `snapshot`, not another submission.
pub struct SaveWarningStore {
    directory: PathBuf,
    pending: Vec<Loss>,
}

impl SaveWarningStore {
    /// Use a private, persistent app directory independent of the recording folder.
    pub fn new(directory: &Path) -> Self {
        Self {
            directory: directory.to_owned(),
            pending: Vec::new(),
        }
    }

    pub fn record_missing(&mut self, details: AttemptDetails) -> io::Result<SaveWarnings> {
        self.pending.push(Loss::Missing(details));
        self.snapshot()
    }

    pub fn record_entry(
        &mut self,
        version: VideoVersion,
        flags: EntryWarnings,
    ) -> io::Result<SaveWarnings> {
        if flags != EntryWarnings::default() {
            self.pending.push(Loss::Saved(version, flags));
        }
        self.snapshot()
    }

    /// A failed read or dismissal alone leaves nothing to lose on exit.
    pub fn has_pending_writes(&self) -> bool {
        !self.pending.is_empty()
    }

    pub fn snapshot(&mut self) -> io::Result<SaveWarnings> {
        self.dismiss(&[])
    }

    /// Dismissal is never queued. On error retain the displayed list until reconciled.
    pub fn dismiss(&mut self, ids: &[u64]) -> io::Result<SaveWarnings> {
        fs::create_dir_all(&self.directory)?;
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.directory.join("save-warnings.lock"))?;
        lock.lock()?;
        let path = self.directory.join("save-warnings-v1.json");
        let mut state = SaveWarnings::load(&path)?;
        let revision = state.revision;
        let ids: HashSet<_> = ids.iter().copied().collect();
        let count = state.attempts.len();
        state.attempts.retain(|attempt| !ids.contains(&attempt.id));
        if count != state.attempts.len() {
            state.advance()?;
        }
        for loss in &self.pending {
            state.advance()?;
            match loss {
                Loss::Missing(details) => state.attempts.push(MissingVideo {
                    id: state.revision,
                    details: details.clone(),
                }),
                Loss::Saved(version, flags) => {
                    if let Some((_, existing)) =
                        state.entries.iter_mut().find(|(key, _)| key == version)
                    {
                        existing.incomplete_video |= flags.incomplete_video;
                        existing.missing_combat_metadata |= flags.missing_combat_metadata;
                    } else {
                        state.entries.push((version.clone(), *flags));
                    }
                }
            }
        }
        if state.revision != revision {
            state.persist(&path)?;
            self.pending.clear();
        }
        Ok(state)
    }
}

#[cfg(test)]
mod tests;
