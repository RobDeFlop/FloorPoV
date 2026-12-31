use super::*;
use crate::with_library;
#[cfg(windows)]
use crate::{open_recording_source, publish_recording, quota, PublishedRecording};

const PARTIAL: EntryWarnings = EntryWarnings {
    incomplete_video: true,
    missing_combat_metadata: false,
};
const METADATA: EntryWarnings = EntryWarnings {
    incomplete_video: false,
    missing_combat_metadata: true,
};
const BOTH: EntryWarnings = EntryWarnings {
    incomplete_video: true,
    missing_combat_metadata: true,
};

#[cfg(windows)]
const VIDEO: &[u8] = b"\0\0\0\x08ftyp\0\0\0\x08moov\0\0\0\x09mdatx";

fn version(file: &File) -> VideoVersion {
    VideoVersion {
        metadata: VideoMetadata::read(file).unwrap(),
        sha256: VideoVersion::digest(file).unwrap(),
    }
}

#[cfg(windows)]
fn publish(folder: &Path, media: &[u8]) -> PublishedRecording {
    let (path, reservation, _) =
        quota::prepare_recording_storage(folder, "video", "20261001_120000", u64::MAX, 0).unwrap();
    let source = folder.join("stage.mp4");
    fs::write(&source, media).unwrap();
    publish_recording(&source, Path::new(&path), reservation).unwrap()
}

#[cfg(windows)]
#[test]
fn missing_reservation_keeps_warning_evidence() {
    with_library(|folder| {
        let (path, reservation, _) =
            quota::prepare_recording_storage(folder, "video", "now", u64::MAX, 0).unwrap();
        fs::remove_file(&path).unwrap();
        let source = folder.join("stage.mp4");
        fs::write(&source, VIDEO).unwrap();
        let publication = publish_recording(&source, Path::new(&path), reservation).unwrap();
        assert!(crate::owned_recording_metadata(publication.path())
            .unwrap()
            .is_some());
        SaveWarningStore::new(folder)
            .record_entry(publication.into_warning_version().unwrap(), METADATA)
            .unwrap();
        let snapshot = SaveWarningStore::new(folder).snapshot().unwrap();
        assert_eq!(
            snapshot.warnings_for(&File::open(path).unwrap()).unwrap(),
            METADATA
        );
    });
}

#[cfg(windows)]
#[test]
fn naming_error_does_not_erase_warning_evidence() {
    with_library(|folder| {
        let mut publication = publish(folder, VIDEO);
        let path = publication.path().to_owned();
        fs::write(path.with_extension("meta.json"), b"invalid").unwrap();
        publication.rename_if_named(|| unreachable!()).unwrap();
        let published = publication.into_warning_version().unwrap();
        assert_eq!(version(&File::open(path).unwrap()), published);
    });
}

#[cfg(windows)]
#[test]
fn tracks_stamped_and_unstamped_publications_without_sidecars() {
    for media in [VIDEO, b"unstampable"] {
        with_library(|folder| {
            let publication = publish(folder, media);
            let path = publication.path().to_owned();
            assert_eq!(
                crate::owned_recording_metadata(&path).unwrap().is_some(),
                media.starts_with(b"\0")
            );
            let version = publication.into_warning_version().unwrap();
            let mut store = SaveWarningStore::new(folder);
            store.record_entry(version, BOTH).unwrap();
            let renamed = folder.join("renamed.mp4");
            fs::rename(&path, &renamed).unwrap();
            fs::copy(&renamed, &path).unwrap();
            let snapshot = SaveWarningStore::new(folder).snapshot().unwrap();
            assert_eq!(
                snapshot
                    .warnings_for(&File::open(&renamed).unwrap())
                    .unwrap(),
                BOTH
            );
            assert_eq!(
                snapshot.warnings_for(&File::open(&path).unwrap()).unwrap(),
                EntryWarnings::default()
            );
            fs::write(&renamed, b"other").unwrap();
            assert_eq!(
                snapshot
                    .warnings_for(&File::open(&renamed).unwrap())
                    .unwrap(),
                EntryWarnings::default()
            );
        });
    }
}

#[cfg(windows)]
#[test]
fn rejects_replacement_before_binding_warnings() {
    with_library(|folder| {
        let publication = publish(folder, b"unstampable");
        fs::rename(publication.path(), folder.join("original.mp4")).unwrap();
        fs::write(publication.path(), b"unstampable").unwrap();
        assert!(publication.into_warning_version().is_err());
    });
}

#[cfg(windows)]
#[test]
fn prevents_unstamped_in_place_overwrite_before_binding_warnings() {
    with_library(|folder| {
        let publication = publish(folder, b"unstampable");
        let path = publication.path().to_owned();
        assert!(fs::write(&path, b"replacement").is_err());
        let published = publication.into_warning_version().unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"unstampable");
        assert_eq!(version(&File::open(path).unwrap()), published);
    });
}

#[cfg(windows)]
#[test]
fn warns_for_a_read_only_pin_without_claiming_ownership() {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_DELETE, FILE_SHARE_READ};

    with_library(|folder| {
        let (path, reservation, _) =
            quota::prepare_recording_storage(folder, "video", "now", u64::MAX, 0).unwrap();
        let source = folder.join("stage.mp4");
        fs::write(&source, VIDEO).unwrap();
        let reader = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
            .open(&source)
            .unwrap();
        let publication = publish_recording(&source, Path::new(&path), reservation).unwrap();
        drop(reader);
        assert!(crate::owned_recording_metadata(publication.path())
            .unwrap()
            .is_none());
        assert!(fs::write(&path, b"replacement").is_err());
        let published = publication.into_warning_version().unwrap();
        assert_eq!(version(&File::open(path).unwrap()), published);
    });
}

#[cfg(windows)]
#[test]
fn an_existing_writer_prevents_warning_evidence_but_not_publication() {
    with_library(|folder| {
        let (path, reservation, _) =
            quota::prepare_recording_storage(folder, "video", "now", u64::MAX, 0).unwrap();
        let source = folder.join("stage.mp4");
        fs::write(&source, VIDEO).unwrap();
        let writer = OpenOptions::new().write(true).open(&source).unwrap();
        let publication = publish_recording(&source, Path::new(&path), reservation).unwrap();
        drop(writer);
        assert!(publication.into_warning_version().is_err());
        assert_eq!(fs::read(path).unwrap(), VIDEO);
    });
}

#[cfg(windows)]
#[test]
fn equal_length_overwrite_with_restored_mtime_cannot_inherit_warnings_after_restart() {
    with_library(|folder| {
        let publication = publish(folder, VIDEO);
        let path = publication.path().to_owned();
        let published = publication.into_warning_version().unwrap();
        SaveWarningStore::new(folder)
            .record_entry(published.clone(), PARTIAL)
            .unwrap();
        let mut replacement = fs::read(&path).unwrap();
        replacement[VIDEO.len() - 1] = b'y';
        fs::write(&path, &replacement).unwrap();
        OpenOptions::new()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(published.metadata.modified)
            .unwrap();
        assert!(crate::owned_recording_metadata(&path).unwrap().is_some());
        let (file, _) = open_recording_source(&path).unwrap();
        let replaced = version(&file);
        assert_eq!(published.metadata, replaced.metadata);
        assert_ne!(published.sha256, replaced.sha256);
        let mut restarted = SaveWarningStore::new(folder);
        let snapshot = restarted.snapshot().unwrap();
        assert_eq!(
            snapshot.warnings_for(&file).unwrap(),
            EntryWarnings::default()
        );
        let snapshot = restarted.record_entry(replaced, METADATA).unwrap();
        assert_eq!(snapshot.warnings_for(&file).unwrap(), METADATA);
    });
}

#[test]
fn only_matching_candidates_need_read_access_to_video_bytes() {
    with_library(|folder| {
        let first = folder.join("warned.mp4");
        let other = folder.join("unrelated.mp4");
        fs::write(&first, b"media").unwrap();
        fs::write(&other, b"media").unwrap();
        let published = version(&File::open(&first).unwrap());
        let snapshot = SaveWarningStore::new(folder)
            .record_entry(published, PARTIAL)
            .unwrap();
        let write_only = |path| OpenOptions::new().write(true).open(path).unwrap();
        assert_eq!(
            snapshot.warnings_for(&write_only(&other)).unwrap(),
            EntryWarnings::default()
        );
        assert!(snapshot.warnings_for(&write_only(&first)).is_err());
    });
}

#[test]
fn independent_flags_accumulate_and_survive_notice_dismissal() {
    with_library(|folder| {
        let mut store = SaveWarningStore::new(folder);
        let path = folder.join("entry.mp4");
        fs::write(&path, b"video").unwrap();
        let file = File::open(path).unwrap();
        let version = version(&file);
        let first = store.record_entry(version.clone(), METADATA).unwrap();
        assert_eq!(first.warnings_for(&file).unwrap(), METADATA);
        store.record_entry(version, PARTIAL).unwrap();
        let snapshot = store.record_missing(AttemptDetails::default()).unwrap();
        let id = snapshot.attempts().next().unwrap().id;
        assert_eq!(
            store.dismiss(&[id]).unwrap().warnings_for(&file).unwrap(),
            BOTH
        );
    });
}

#[test]
fn distinct_attempts_survive_restart_and_stale_dismissal() {
    with_library(|folder| {
        let mut store = SaveWarningStore::new(folder);
        let details = AttemptDetails {
            time_unix_ms: Some(1776546840000),
            activity: Some("Ashen Vault".into()),
            reason: Some(SaveReason::DiskFull),
        };
        for _ in 0..128 {
            store.record_missing(details.clone()).unwrap();
        }
        let old = SaveWarningStore::new(folder).snapshot().unwrap();
        assert_eq!(old.attempts().len(), 128);
        assert!(old.attempts().all(|attempt| attempt.details == details));
        let ids: Vec<_> = old.attempts().map(|attempt| attempt.id).collect();
        assert!(ids.windows(2).all(|pair| pair[0] > pair[1]));
        let latest = store.record_missing(AttemptDetails::default()).unwrap();
        let last_id = latest.attempts().next().unwrap().id;
        let mut restarted = SaveWarningStore::new(folder);
        let result = restarted.dismiss(&ids).unwrap();
        assert!(result.revision() > latest.revision());
        assert_eq!(result.attempts().len(), 1);
        assert_eq!(result.attempts().next().unwrap().id, last_id);
        assert_eq!(store.dismiss(&ids).unwrap().revision(), result.revision());
        assert_eq!(store.dismiss(&[last_id]).unwrap().attempts().len(), 0);
        let mut reopened = SaveWarningStore::new(folder);
        assert_eq!(reopened.snapshot().unwrap().attempts().len(), 0);
        reopened.record_missing(details).unwrap();
        assert!(
            store
                .dismiss(&[last_id])
                .unwrap()
                .attempts()
                .next()
                .unwrap()
                .id
                > last_id
        );
    });
}

#[test]
fn failed_writes_queue_additions_but_not_dismissals() {
    with_library(|folder| {
        let mut store = SaveWarningStore::new(folder);
        let original = store.record_missing(AttemptDetails::default()).unwrap();
        let id = original.attempts().next().unwrap().id;
        let temp = folder.join("save-warnings-v1.tmp");
        fs::create_dir(&temp).unwrap();
        assert!(store.dismiss(&[id]).is_err());
        assert!(store.record_missing(AttemptDetails::default()).is_err());
        let path = folder.join("entry.mp4");
        fs::write(&path, b"media").unwrap();
        let file = File::open(path).unwrap();
        assert!(store.record_entry(version(&file), PARTIAL).is_err());
        assert!(store.snapshot().is_err());
        assert_eq!(
            SaveWarningStore::new(folder).snapshot().unwrap().revision(),
            original.revision()
        );
        fs::remove_dir(temp).unwrap();
        let retried = store.snapshot().unwrap();
        assert_eq!(retried.attempts().len(), 2);
        assert_eq!(retried.attempts().last().unwrap().id, id);
        assert_eq!(retried.warnings_for(&file).unwrap(), PARTIAL);
        assert_eq!(store.snapshot().unwrap().revision(), retried.revision());
        assert_eq!(store.dismiss(&[id]).unwrap().attempts().len(), 1);
    });
}

#[test]
fn unreadable_history_is_not_treated_as_empty_or_overwritten() {
    with_library(|folder| {
        let path = folder.join("save-warnings-v1.json");
        let mut store = SaveWarningStore::new(folder);
        store.record_missing(AttemptDetails::default()).unwrap();
        let saved = fs::read(&path).unwrap();
        fs::write(&path, b"invalid").unwrap();
        assert!(store.snapshot().is_err());
        assert!(store.record_missing(AttemptDetails::default()).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"invalid");
        fs::write(&path, saved).unwrap();
        assert_eq!(store.snapshot().unwrap().attempts().len(), 2);
    });
}

#[cfg(windows)]
#[test]
fn scanning_does_not_pin_reservations_or_other_recordings_during_publication() {
    with_library(|folder| {
        let saved = publish(folder, VIDEO);
        let previous = saved.path().to_owned();
        let warnings = SaveWarningStore::new(&folder.join("private"))
            .record_entry(saved.into_warning_version().unwrap(), PARTIAL)
            .unwrap();
        let (path, reservation, _) =
            quota::prepare_recording_storage(folder, "video", "next", u64::MAX, 0).unwrap();
        let path = Path::new(&path);
        let staged = folder.join("staged");
        fs::write(&staged, VIDEO).unwrap();
        let other = folder.join("other.mp4");
        fs::copy(&previous, &other).unwrap();
        let _writer = OpenOptions::new().write(true).open(&other).unwrap();
        let rows = crate::library::read_recordings_list(folder).unwrap();
        let reservation_row = rows.iter().find(|row| row.size_bytes == 0).unwrap();
        let other_row = rows
            .iter()
            .find(|row| Path::new(&row.file_path) == other)
            .unwrap();
        assert_eq!(
            warnings.warnings_for_row(other_row).unwrap(),
            EntryWarnings::default()
        );
        let previous_row = rows
            .iter()
            .find(|row| Path::new(&row.file_path) == previous)
            .unwrap();
        assert_eq!(previous_row.size_bytes, other_row.size_bytes);
        assert_eq!(warnings.warnings_for_row(previous_row).unwrap(), PARTIAL);
        // Check a stale directory entry as well as fresh scans on both sides of the move.
        // Exclusive access makes even a short-lived open of the reservation observable.
        {
            use std::os::windows::fs::OpenOptionsExt;
            let _reservation = OpenOptions::new()
                .read(true)
                .share_mode(0)
                .open(path)
                .unwrap();
            assert_eq!(
                warnings.warnings_for_row(reservation_row).unwrap(),
                EntryWarnings::default()
            );
        }
        std::thread::scope(|scope| {
            let (started, scanning) = std::sync::mpsc::channel();
            let (stop, done) = std::sync::mpsc::channel();
            let warnings = &warnings;
            let scan = scope.spawn(move || {
                let scan = || {
                    for row in crate::library::read_recordings_list(folder).unwrap() {
                        let expected = if row.file_path == previous_row.file_path {
                            PARTIAL
                        } else {
                            EntryWarnings::default()
                        };
                        assert_eq!(warnings.warnings_for_row(&row).unwrap(), expected);
                    }
                };
                scan();
                started.send(()).unwrap();
                while matches!(done.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty)) {
                    scan();
                }
            });
            scanning.recv().unwrap();
            let published = publish_recording(&staged, path, reservation).unwrap();
            assert_eq!(
                warnings.warnings_for_row(reservation_row).unwrap(),
                EntryWarnings::default()
            );
            stop.send(()).unwrap();
            scan.join().unwrap();
            assert_eq!(published.path(), path);
        });
    });
}

#[cfg(windows)]
#[test]
fn a_name_reused_for_a_reservation_cannot_be_pinned_as_the_previous_video() {
    with_library(|folder| {
        let path = folder.join("video_recording_next.mp4");
        fs::write(&path, VIDEO).unwrap();
        let mut options = OpenOptions::new();
        options.read(true);
        let (probe, _) = crate::file::open_library_recording(&path, options)
            .unwrap()
            .unwrap();
        fs::rename(&path, folder.join("kept")).unwrap();
        let (reserved, identity, _) =
            quota::prepare_recording_storage(folder, "video", "next", u64::MAX, 0).unwrap();
        assert_eq!(Path::new(&reserved), path);
        assert!(crate::file::pin_recording_source(&probe, &path).is_err());
        let staged = folder.join("next");
        fs::write(&staged, VIDEO).unwrap();
        assert_eq!(
            publish_recording(&staged, &path, identity).unwrap().path(),
            path
        );
    });
}

#[cfg(windows)]
#[test]
fn publication_waits_for_stale_warning_and_quota_probes_of_a_reused_name() {
    use std::{sync::mpsc, time::Duration};
    for quota_scan in [false, true] {
        with_library(|folder| {
            let saved = publish(folder, VIDEO);
            let path = saved.path().to_owned();
            let warnings = SaveWarningStore::new(&folder.join("private"))
                .record_entry(saved.into_warning_version().unwrap(), PARTIAL)
                .unwrap();
            let row = crate::library::read_recordings_list(folder)
                .unwrap()
                .remove(0);
            assert!(row.size_bytes > 0);
            fs::rename(&path, folder.join("kept")).unwrap();
            let (reserved, identity, _) =
                quota::prepare_recording_storage(folder, "video", "20261001_120000", u64::MAX, 0)
                    .unwrap();
            assert_eq!(Path::new(&reserved), path);
            let staged = folder.join("next");
            fs::write(&staged, VIDEO).unwrap();
            std::thread::scope(|scope| {
                let (opened, held) = mpsc::channel();
                let (release, wait) = mpsc::channel();
                let scan = scope.spawn(move || {
                    crate::file::EMPTY_PROBE.set(Some(Box::new(move || {
                        opened.send(()).unwrap();
                        wait.recv_timeout(Duration::from_secs(5)).unwrap();
                    })));
                    if quota_scan {
                        assert_eq!(quota::measure_recording_storage(folder).unwrap(), 0);
                    } else {
                        assert_eq!(
                            warnings.warnings_for_row(&row).unwrap(),
                            EntryWarnings::default()
                        );
                    }
                });
                held.recv_timeout(Duration::from_secs(5)).unwrap();
                // The publisher must encounter the held probe at the reservation gate, not
                // release the name while the scan still has the Windows handle open.
                crate::file::PUBLISH_WAITING.set(Some(Box::new(move || release.send(()).unwrap())));
                let published = publish_recording(&staged, &path, identity).unwrap();
                scan.join().unwrap();
                assert_eq!(published.path(), path);
                assert!(published.into_warning_version().is_ok());
            });
        });
    }
}
