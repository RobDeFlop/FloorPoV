//! Recording library, sidecars and file identity.

mod file;
pub mod library;
pub mod metadata;

pub use file::{
    open_recording_source, open_regular_recording, recording_file_identity, RecordingFileIdentity,
};
