//! Recording library, sidecars and file identity.

mod file;
pub mod library;
pub mod metadata;
mod publication;
pub mod quota;
pub mod save_warnings;

#[cfg(windows)]
pub use file::discard_synthetic_file;
pub use file::{
    discard_empty_recording, open_recording_source, open_regular_recording,
    recording_file_identity, RecordingFileIdentity,
};
pub use publication::{publish_recording, PublishedRecording};
pub use quota::{owned_recording_metadata, stamp_recording_ownership};

#[cfg(test)]
fn with_library(test: impl FnOnce(&std::path::Path)) {
    let folder = std::env::temp_dir().join(format!(
        "floorpov-library-{}-{}",
        std::process::id(),
        std::thread::current().name().unwrap().replace(':', "-")
    ));
    std::fs::create_dir(&folder).unwrap();
    test(&folder);
    std::fs::remove_dir_all(folder).unwrap();
}
