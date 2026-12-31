//! Recording sidecars, library naming and file identity.

mod file;
pub mod metadata;

pub use file::{
    open_recording_source, open_regular_recording, recording_file_identity, RecordingFileIdentity,
};
