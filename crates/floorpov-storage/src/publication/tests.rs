use super::*;
use crate::{owned_recording_metadata, stamp_recording_ownership, with_library};
use std::fs;
use std::os::windows::fs::OpenOptionsExt;
use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;

const VIDEO: &[u8] = b"\0\0\0\x08ftyp\0\0\0\x08moov\0\0\0\x09mdatx";

fn publish(folder: &Path) -> PublishedRecording {
    let (path, reservation, _) =
        quota::prepare_recording_storage(folder, "screen", "20260908_151832", u64::MAX, 0).unwrap();
    let staged = folder.join("finalized.mp4");
    fs::write(&staged, VIDEO).unwrap();
    let (_, staged_id) = file::open_recording_source(&staged).unwrap();
    assert_ne!(staged_id, reservation);
    let recording = publish_recording(&staged, Path::new(&path), reservation).unwrap();
    assert_eq!(recording.proof.as_ref().unwrap().identity, staged_id);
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
        recording.rename_if_named(|| panic!("expected timestamp from filename"));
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
        // Bypass only the write exclusion to exercise the deleting handle's marker check.
        let reader = File::open(recording.path()).unwrap();
        recording.proof.as_mut().unwrap()._pin = reader;
        fs::write(recording.path(), VIDEO).unwrap();
        assert!(owned_recording_metadata(recording.path())
            .unwrap()
            .is_none());
        assert_eq!(
            file::open_recording_source(recording.path()).unwrap().1,
            recording.proof.as_ref().unwrap().identity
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
            .share_mode(FILE_SHARE_READ)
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
        recording.rename_if_named(|| unreachable!());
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
