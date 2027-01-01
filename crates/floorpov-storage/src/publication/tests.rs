use super::*;
use crate::{owned_recording_metadata, stamp_recording_ownership, with_library};
use std::fs;

const VIDEO: &[u8] = b"\0\0\0\x08ftyp\0\0\0\x08moov\0\0\0\x09mdatx";

fn pinned_identity(recording: &PublishedRecording) -> RecordingFileIdentity {
    file::recording_file_identity(&recording.proof.as_ref().unwrap().pin).unwrap()
}

fn publish(folder: &Path) -> PublishedRecording {
    let (path, reservation, _) =
        quota::prepare_recording_storage(folder, "screen", "20260908_151832", u64::MAX, 0).unwrap();
    let staged = folder.join("finalized.mp4");
    fs::write(&staged, VIDEO).unwrap();
    let (_, staged_id) = file::open_recording_source(&staged).unwrap();
    assert_ne!(staged_id, reservation);
    let recording = publish_recording(&staged, Path::new(&path), reservation).unwrap();
    assert_eq!(pinned_identity(&recording), staged_id);
    recording
}

fn expect_retained(recording: PublishedRecording) {
    let path = recording.path().to_owned();
    let video = fs::read(&path).unwrap();
    let sidecar = path.with_extension("meta.json");
    let backup = path.with_extension("meta.json.bak");
    fs::write(&sidecar, b"notes").unwrap();
    fs::write(&backup, b"backup").unwrap();
    recording.discard_short_pull();
    assert_eq!(fs::read(path).unwrap(), video);
    assert_eq!(fs::read(sidecar).unwrap(), b"notes");
    assert_eq!(fs::read(backup).unwrap(), b"backup");
}

#[test]
fn discards_only_the_renamed_publication_and_its_sidecars() {
    with_library(|folder| {
        let mut recording = publish(folder);
        let existing = folder.join("arena-12-20260908-1518.mp4");
        fs::write(&existing, b"other").unwrap();
        fs::write(
            recording.path().with_extension("meta.json"),
            r#"{
            "schemaVersion":2,"recordingFile":"video.mp4","capturedAtUnix":42,
            "zoneName":"Arena","keyLevel":12,"importantEvents":[],"notes":[]
        }"#,
        )
        .unwrap();
        recording
            .rename_if_named(|| panic!("expected timestamp from filename"))
            .unwrap();
        let final_path = folder.join("arena-12-20260908-1518-2.mp4");
        assert_eq!(recording.path(), final_path);
        assert!(final_path.with_extension("meta.json").exists());
        fs::write(final_path.with_extension("meta.json.bak"), b"backup").unwrap();
        recording.discard_short_pull();
        for extension in ["mp4", "meta.json", "meta.json.bak"] {
            assert!(!final_path.with_extension(extension).exists());
        }
        assert_eq!(fs::read(existing).unwrap(), b"other");
    });
}

#[test]
fn delayed_marker_edit_follows_the_rename_while_the_stamp_writer_is_open() {
    with_library(|folder| {
        let mut recording = publish(folder);
        let original = recording.path().to_owned();
        let mut sidecar = metadata::RecordingMetadata::new(&original);
        sidecar.zone_name = Some("Arena".into());
        sidecar.key_level = Some(12);
        metadata::lock_recording_metadata_update()
            .unwrap()
            .write(&original, &sidecar)
            .unwrap();
        metadata::append_manual_marker(&original, 3.0).unwrap();
        recording.rename_if_named(|| unreachable!()).unwrap();
        assert_eq!(recording.path(), folder.join("arena-12-20260908-1518.mp4"));
        assert!(!original.exists());
        assert!(!metadata::metadata_sidecar_path(&original).exists());
        assert!(file::open_recording_source(recording.path()).is_err());

        metadata::update_manual_marker_name_in_sidecar(&original, 3.0, 0, Some("Late".into()))
            .unwrap();
        let saved = metadata::read_recording_metadata(recording.path())
            .unwrap()
            .unwrap();
        assert_eq!(saved.important_events[0].name.as_deref(), Some("Late"));
        assert!(!metadata::metadata_sidecar_path(&original).exists());
        assert!(fs::write(recording.path(), b"replacement").is_err());
    });
}

#[test]
fn keeps_replacements_even_with_identical_media_and_stamp() {
    for owned in [false, true] {
        with_library(|folder| {
            let recording = publish(folder);
            let moved = folder.join("moved.mp4");
            fs::rename(recording.path(), &moved).unwrap();
            fs::write(recording.path(), VIDEO).unwrap();
            if owned {
                stamp_recording_ownership(recording.path()).unwrap();
                assert_eq!(
                    fs::read(recording.path()).unwrap(),
                    fs::read(&moved).unwrap()
                );
            }
            expect_retained(recording);
            assert!(moved.is_file());
        });
    }
}

#[test]
fn excludes_equal_length_overwrites_before_the_stamp_is_written() {
    with_library(|folder| {
        let source = folder.join("stage.mp4");
        fs::write(&source, VIDEO).unwrap();
        let mut pin = PublicationProof::open_staged(&source, true).unwrap();
        let mut other = VIDEO.to_vec();
        *other.last_mut().unwrap() = b'y';
        let error = fs::write(&source, other).unwrap_err();
        assert_eq!(
            error.raw_os_error(),
            Some(windows_sys::Win32::Foundation::ERROR_SHARING_VIOLATION as i32)
        );
        quota::stamp_open_recording(&mut pin).unwrap();
        assert!(fs::read(&source).unwrap().starts_with(VIDEO));
        assert!(owned_recording_metadata(&source).unwrap().is_some());
    });
}

#[test]
fn a_locked_destination_keeps_the_staged_pin_for_warning_retries_only() {
    with_library(|folder| {
        let (path, reservation, _) =
            quota::prepare_recording_storage(folder, "screen", "now", u64::MAX, 0).unwrap();
        let path = PathBuf::from(path);
        let staged = folder.join("finalized.mp4");
        fs::write(&staged, VIDEO).unwrap();
        let proof = PublicationProof::capture(&staged).unwrap();
        let released = file::replace_reservation(&staged, &path, reservation).unwrap();
        let lock = File::open(&path).unwrap();
        lock.lock().unwrap();
        let proof = proof.check_destination(&path, released).unwrap();
        assert!(!proof.can_discard);
        let recording = PublishedRecording {
            path: path.clone(),
            proof: Some(proof),
        };
        let release = std::iter::once_with(|| {
            assert!(fs::write(&path, b"replacement").is_err());
            drop(lock);
            0
        });
        let version = recording.verify_warning(|| {}, release).unwrap();
        let video = File::open(path).unwrap();
        let expected = VideoVersion::digest(&video).unwrap();
        assert_eq!(version, VideoVersion::verify(&video, expected).unwrap());
    });
}

#[test]
fn retries_a_busy_handoff_without_adopting_replacements() {
    for change in ["unchanged", "replace", "overwrite"] {
        with_library(|folder| {
            let recording = publish(folder);
            let path = recording.path().to_owned();
            let mut media = fs::read(&path).unwrap();
            let writer = std::cell::Cell::new(None);
            let after_release = || {
                writer.set(Some(OpenOptions::new().write(true).open(&path).unwrap()));
            };
            let retry = std::iter::once_with(|| {
                drop(writer.take().unwrap());
                if change == "replace" {
                    fs::rename(&path, folder.join("original.mp4")).unwrap();
                    fs::write(&path, &media).unwrap();
                } else if change == "overwrite" {
                    media[VIDEO.len() - 1] = b'y';
                    fs::write(&path, &media).unwrap();
                }
                0
            });
            let result = recording.verify_warning(after_release, retry);
            assert!(writer.take().is_none());
            assert_eq!(result.is_ok(), change == "unchanged");
            assert_eq!(fs::read(path).unwrap(), media);
        });
    }
}

#[test]
fn rejects_a_different_stamped_video_written_during_the_warning_handoff() {
    with_library(|folder| {
        let recording = publish(folder);
        let identity = pinned_identity(&recording);
        let path = recording.path().to_owned();
        let mut replacement = fs::read(&path).unwrap();
        replacement[VIDEO.len() - 1] = b'y';
        let overwrite = || {
            let modified = path.metadata().unwrap().modified().unwrap();
            fs::write(&path, &replacement).unwrap();
            OpenOptions::new()
                .write(true)
                .open(&path)
                .unwrap()
                .set_modified(modified)
                .unwrap();
            assert_eq!(path.metadata().unwrap().modified().unwrap(), modified);
        };
        let retries = std::iter::once_with(|| panic!("A digest mismatch must not retry"));
        let result = recording.verify_warning(overwrite, retries);
        assert_eq!(result.unwrap_err().to_string(), "Published video changed");
        assert_eq!(file::open_recording_source(&path).unwrap().1, identity);
        assert!(owned_recording_metadata(&path).unwrap().is_some());
        assert_eq!(fs::read(path).unwrap(), replacement);
    });
}

#[test]
fn allows_shared_playback_then_releases_the_pin_on_drop() {
    use std::io::Read;
    with_library(|folder| {
        let recording = publish(folder);
        let path = recording.path().to_owned();
        let mut media = Vec::new();
        File::open(&path).unwrap().read_to_end(&mut media).unwrap();
        assert!(media.starts_with(VIDEO));
        drop(recording);
        assert!(file::open_recording_source(&path).is_ok());
        fs::write(&path, b"other").unwrap();
        fs::remove_file(path).unwrap();
    });
}

#[test]
fn blocks_in_place_overwrite_with_another_stamped_video() {
    with_library(|folder| {
        let recording = publish(folder);
        let original = fs::read(recording.path()).unwrap();
        let other = folder.join("other.mp4");
        let mut media = VIDEO.to_vec();
        *media.last_mut().unwrap() = b'y';
        fs::write(&other, media).unwrap();
        stamp_recording_ownership(&other).unwrap();
        assert!(owned_recording_metadata(&other).unwrap().is_some());
        let replacement = fs::read(other).unwrap();
        assert_ne!(replacement, original);

        let error = fs::write(recording.path(), replacement).unwrap_err();
        assert_eq!(
            error.raw_os_error(),
            Some(windows_sys::Win32::Foundation::ERROR_SHARING_VIOLATION as i32)
        );
        assert_eq!(fs::read(recording.path()).unwrap(), original);
    });
}

#[test]
fn keeps_the_same_file_after_loss_of_ownership() {
    with_library(|folder| {
        let mut recording = publish(folder);
        let identity = pinned_identity(&recording);
        // Bypass only the write exclusion to exercise the deleting handle's marker check.
        let reader = File::open(recording.path()).unwrap();
        recording.proof.as_mut().unwrap().pin = reader;
        fs::write(recording.path(), VIDEO).unwrap();
        assert!(owned_recording_metadata(recording.path())
            .unwrap()
            .is_none());
        assert_eq!(
            file::open_recording_source(recording.path()).unwrap().1,
            identity
        );
        expect_retained(recording);
    });
}

#[test]
fn keeps_video_when_delete_access_is_unavailable() {
    with_library(|folder| {
        let recording = publish(folder);
        let _reader = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .open(recording.path())
            .unwrap();
        expect_retained(recording);
    });
}

#[test]
fn a_later_stamp_cannot_authorize_a_publication_without_proof() {
    with_library(|folder| {
        let (path, reservation, _) =
            quota::prepare_recording_storage(folder, "screen", "now", u64::MAX, 0).unwrap();
        let staged = folder.join("finalized.mp4");
        fs::write(&staged, VIDEO).unwrap();
        let writer = OpenOptions::new().write(true).open(&staged).unwrap();
        let recording = publish_recording(&staged, Path::new(&path), reservation).unwrap();
        drop(writer);
        assert!(recording.proof.is_none());
        assert_eq!(fs::read(&path).unwrap(), VIDEO);
        stamp_recording_ownership(recording.path()).unwrap();
        expect_retained(recording);
    });
}

#[test]
fn metadata_failure_revokes_discard_without_losing_the_published_path() {
    with_library(|folder| {
        let mut recording = publish(folder);
        let original = recording.path().to_owned();
        fs::write(original.with_extension("meta.json"), b"invalid").unwrap();
        recording.rename_if_named(|| unreachable!()).unwrap();
        assert_eq!(recording.path(), original);
        expect_retained(recording);
    });
}

#[test]
fn a_missing_reservation_does_not_prevent_saving_or_permit_discard() {
    with_library(|folder| {
        let (path, reservation, _) =
            quota::prepare_recording_storage(folder, "screen", "now", u64::MAX, 0).unwrap();
        fs::remove_file(&path).unwrap();
        let staged = folder.join("finalized.mp4");
        fs::write(&staged, VIDEO).unwrap();
        let recording = publish_recording(&staged, Path::new(&path), reservation).unwrap();
        assert!(owned_recording_metadata(recording.path())
            .unwrap()
            .is_some());
        expect_retained(recording);
    });
}
