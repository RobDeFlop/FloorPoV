use super::*;
use crate::with_library;

#[cfg(windows)]
fn write_library_mp4_fixture(path: &Path, media_bytes: u32) {
    use std::io::Write;
    let mut file = File::create(path).unwrap();
    file.write_all(b"\x00\x00\x00\x10ftypisom\x00\x00\x00\x00\x00\x00\x00\x08moov")
        .unwrap();
    file.write_all(&(media_bytes + 8).to_be_bytes()).unwrap();
    file.write_all(b"mdat").unwrap();
    file.set_len(32 + u64::from(media_bytes)).unwrap();
}

#[test]
fn reserve_recording_output_leaves_existing_mp4_untouched() {
    with_library(|folder| {
        let existing_path = folder.join("screen_recording_20260908_151832.mp4");
        fs::write(&existing_path, b"unrelated").unwrap();

        let (reserved, reservation) = reserve_recording_output(folder, "screen", "20260908_151832")
            .expect("an unused output filename");
        #[cfg(windows)]
        assert!(fs::rename(&reserved, folder.join("moved.mp4")).is_err());
        drop(reservation);
        assert_eq!(
            Path::new(&reserved),
            folder.join("screen_2_recording_20260908_151832.mp4")
        );
        assert_eq!(fs::metadata(reserved).unwrap().len(), 0);
        assert_eq!(fs::read(existing_path).unwrap(), b"unrelated");
    });
}

#[cfg(windows)]
#[test]
fn prepare_recording_storage_discards_only_its_reservation_when_quota_refuses_start() {
    with_library(|folder| {
        let owned = folder.join("owned.mp4");
        write_library_mp4_fixture(&owned, 64);
        stamp_recording_ownership(&owned).unwrap();
        let limit = fs::metadata(&owned).unwrap().len();
        let below_limit = cleanup_recording_storage(folder, limit + 1, u64::MAX).unwrap();
        assert_eq!(below_limit.deleted_count, 0);
        let unrelated = folder.join("screen_recording_20260908_151832.mp4");
        fs::write(&unrelated, b"unrelated").unwrap();

        let result = prepare_recording_storage(folder, "screen", "20260908_151832", limit, 1);
        assert_eq!(
            result.err().as_deref(),
            Some("Cannot delete the only recording. Increase storage limit.")
        );
        assert!(owned.is_file());
        assert_eq!(fs::read(unrelated).unwrap(), b"unrelated");
        assert!(!folder
            .join("screen_2_recording_20260908_151832.mp4")
            .exists());
    });
}

#[cfg(windows)]
#[test]
fn stamping_leaves_a_video_unowned_while_another_handle_can_write_it() {
    with_library(|folder| {
        let path = folder.join("recording.mp4");
        write_library_mp4_fixture(&path, 64);
        let original = fs::read(&path).unwrap();
        let writer = OpenOptions::new().write(true).open(&path).unwrap();

        assert!(stamp_recording_ownership(&path).is_err());
        assert_eq!(fs::read(&path).unwrap(), original);
        assert!(owned_recording_metadata(&path).unwrap().is_none());

        drop(writer);
        stamp_recording_ownership(&path).unwrap();
        stamp_recording_ownership(&path).unwrap();
        assert_eq!(
            fs::read(&path).unwrap(),
            [original.as_slice(), MARKER].concat()
        );
        assert!(owned_recording_metadata(&path).unwrap().is_some());
    });
}

#[cfg(windows)]
#[test]
fn automatic_deletion_cannot_remove_an_unrelated_path_replacement() {
    with_library(|folder| {
        let owned = folder.join("owned.mp4");
        write_library_mp4_fixture(&owned, 64);
        stamp_recording_ownership(&owned).unwrap();
        let unrelated = folder.join("unrelated.mp4");
        write_library_mp4_fixture(&unrelated, 256);
        let unrelated_contents = fs::read(&unrelated).unwrap();

        let (file, _) = open_owned_recording_for_deletion(&owned).unwrap().unwrap();
        assert!(fs::rename(&owned, folder.join("moved.mp4")).is_err());
        assert!(fs::rename(&unrelated, &owned).is_err());
        mark_recording_for_deletion(&file).unwrap();
        drop(file);
        assert!(!owned.exists());

        // A replacement since the folder scan must also survive.
        fs::rename(&unrelated, &owned).unwrap();
        assert_eq!(delete_owned_recording(&owned).unwrap(), None);
        assert_eq!(fs::read(&owned).unwrap(), unrelated_contents);
    });
}

const MARKER: &[u8; 24] =
    b"\x00\x00\x00\x18uuid\xec\x96\x0c\x0a\xad\x98\x44\xc3\xbc\xbc\xf8\x56\x28\x71\x1c\x17";

#[test]
fn requires_a_separate_marker_after_complete_library_boxes() {
    with_library(|folder| {
        let path = folder.join("extended.mp4");
        let header = b"\0\0\0\x08ftyp\0\0\0\x08moov\0\0\0\x01mdat";
        // Only a 17-byte extended box ends exactly before the marker.
        for size in [0_u64, 15, 17, 18, 41] {
            let video = [header.as_slice(), &size.to_be_bytes(), b"x", MARKER].concat();
            fs::write(&path, video).unwrap();
            assert_eq!(
                owned_recording_metadata(&path).unwrap().is_some(),
                size == 17
            );
        }
        fs::write(
            &path,
            [
                header.as_slice(),
                &17_u64.to_be_bytes(),
                b"x",
                &MARKER[..23],
            ]
            .concat(),
        )
        .unwrap();
        assert_eq!(measure_recording_storage(folder).unwrap(), 0);
    });
}

#[cfg(windows)]
#[test]
fn skips_locked_files_preserves_newest_and_reports_only_successful_deletions() {
    with_library(|folder| {
        let locked = folder.join("a.mp4");
        let old = folder.join("b.mp4");
        let newest = folder.join("c.mp4");
        for path in [&locked, &old, &newest] {
            write_library_mp4_fixture(path, 64);
            stamp_recording_ownership(path).unwrap();
            fs::write(path.with_extension("meta.json"), b"{}").unwrap();
            fs::write(path.with_extension("meta.json.bak"), b"{}").unwrap();
        }
        let _reader = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(&locked)
            .unwrap();
        let size = old.metadata().unwrap().len();
        assert_eq!(measure_recording_storage(folder).unwrap(), size * 3);
        let (output, identity, result) =
            prepare_recording_storage(folder, "screen", "20260908_151832", 1, 2).unwrap();
        assert_eq!(
            identity,
            recording_file_identity(&File::open(output).unwrap()).unwrap()
        );
        assert_eq!(
            serde_json::to_value(result).unwrap(),
            serde_json::json!({
                "deleted_count": 1, "deleted_files": ["b.mp4"], "freed_bytes": size
            })
        );
        for extension in ["mp4", "meta.json", "meta.json.bak"] {
            assert!(locked.with_extension(extension).is_file());
            assert!(!old.with_extension(extension).exists());
            assert!(newest.with_extension(extension).is_file());
        }
        assert_eq!(measure_recording_storage(folder).unwrap(), size * 2);
    });
}

#[cfg(windows)]
#[test]
fn empty_cleanup_requires_the_original_identity_and_zero_length() {
    with_library(|folder| {
        let (output, identity, _) =
            prepare_recording_storage(folder, "screen", "20260908_151832", 1, 0).unwrap();
        let path = Path::new(&output);
        let moved = folder.join("moved.mp4");
        fs::rename(path, &moved).unwrap();
        fs::write(path, []).unwrap();
        crate::discard_empty_recording(path, identity).unwrap();
        assert!(path.exists());
        fs::write(&moved, b"media").unwrap();
        crate::discard_empty_recording(&moved, identity).unwrap();
        assert_eq!(fs::read(moved).unwrap(), b"media");
    });
}
