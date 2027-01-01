use super::super::naming::{
    library_filename_stem, slugify_library_name, timestamp_label_from_stem,
};
use super::*;

#[test]
fn slugs_dungeon_names_for_library_files() {
    assert_eq!(slugify_library_name("Voidscar Arena"), "voidscar-arena");
    assert_eq!(
        slugify_library_name("Magisters' Terrace"),
        "magisters-terrace"
    );
    assert_eq!(slugify_library_name("Nerub-ar Palace"), "nerub-ar-palace");
}

#[test]
fn builds_library_filename_from_dungeon_and_key() {
    assert_eq!(
        library_filename_stem("Voidscar Arena", 14, "20260908-1518").as_deref(),
        Some("voidscar-arena-14-20260908-1518")
    );
    assert_eq!(
        timestamp_label_from_stem("screen_recording_20260908_151832").as_deref(),
        Some("20260908-1518")
    );
}

#[test]
fn renames_a_legacy_recording_with_the_supplied_timestamp_and_next_free_number() {
    let folder = unique_temp_directory();
    std::fs::create_dir(&folder).unwrap();
    let original = folder.join("legacy.mp4");
    let existing = folder.join("arena-12-20260908-1518.mp4");
    std::fs::write(&existing, b"other").unwrap();
    std::fs::write(&original, b"video").unwrap();
    std::fs::write(
        metadata_sidecar_path(&original),
        r#"{
        "schemaVersion": 2, "recordingFile": "legacy.mp4", "capturedAtUnix": 42,
        "zoneName": "Arena", "keyLevel": 12,
        "importantEvents": [{"timestampSeconds": 3.0, "eventType": "MANUAL_MARKER"}],
        "notes": [{"id": "note-0001_ABC", "timestampSeconds": 2.0, "text": "Keep"}]
    }"#,
    )
    .unwrap();

    let renamed =
        rename_finalized_recording_if_named(original.to_str().unwrap(), || "20260908-1518".into());
    let expected = folder.join("arena-12-20260908-1518-2.mp4");
    assert_eq!(Path::new(&renamed), expected);
    assert_eq!(std::fs::read(existing).unwrap(), b"other");
    update_manual_marker_name_in_sidecar(&original, 3.0, 0, Some("Late".into())).unwrap();
    let saved = read_recording_metadata(&expected).unwrap().unwrap();
    assert_eq!(saved.captured_at_unix, 42);
    assert_eq!(saved.notes[0].id, "note-0001_ABC");
    assert_eq!(saved.important_events[0].name.as_deref(), Some("Late"));
    std::fs::remove_dir_all(folder).unwrap();
}

#[test]
fn renames_finalized_mythic_plus_recording() {
    let temp_directory = unique_temp_directory();
    std::fs::create_dir_all(&temp_directory)
        .expect("Failed to create temporary library rename directory");

    let recording_path = temp_directory.join("screen_recording_20260908_151832.mp4");
    std::fs::write(&recording_path, b"video")
        .expect("Failed to create test recording for library rename");

    let mut metadata = RecordingMetadata::new(&recording_path);
    metadata.zone_name = Some("Voidscar Arena".to_string());
    metadata.key_level = Some(14);
    write_recording_metadata(&recording_path, &metadata)
        .expect("Expected metadata write to succeed");
    append_manual_marker(&recording_path, 15.5).unwrap();

    let renamed_path = rename_finalized_recording_if_named(
        recording_path.to_str().expect("test path is utf-8"),
        || panic!("unexpected timestamp fallback"),
    );
    let expected_path = temp_directory.join("voidscar-arena-14-20260908-1518.mp4");

    assert_eq!(Path::new(&renamed_path), expected_path.as_path());
    assert!(expected_path.exists());
    assert!(!recording_path.exists());
    update_manual_marker_name_in_sidecar(&recording_path, 15.5, 0, Some("Interrupt".into()))
        .unwrap();

    let renamed_metadata = read_recording_metadata(&expected_path)
        .expect("Expected metadata read to succeed")
        .expect("Expected renamed sidecar to exist");
    assert_eq!(
        renamed_metadata.recording_file,
        "voidscar-arena-14-20260908-1518.mp4"
    );
    assert_eq!(
        renamed_metadata.important_events[0].name.as_deref(),
        Some("Interrupt")
    );

    let unrelated_path = temp_directory.join("other.mp4");
    std::fs::write(&unrelated_path, b"other video").unwrap();
    std::fs::rename(&unrelated_path, &expected_path).unwrap();
    assert!(update_manual_marker_name_in_sidecar(
        &recording_path,
        15.5,
        0,
        Some("Wrong recording".into()),
    )
    .is_err());
    let metadata_after_replacement = read_recording_metadata(&expected_path).unwrap().unwrap();
    assert_eq!(
        metadata_after_replacement.important_events[0]
            .name
            .as_deref(),
        Some("Interrupt")
    );

    delete_recording_metadata(&expected_path).expect("Expected metadata delete to succeed");
    std::fs::remove_file(&expected_path).expect("Failed to remove renamed recording");
    std::fs::remove_dir_all(&temp_directory)
        .expect("Failed to remove temporary library rename directory");
}

#[cfg(windows)]
#[test]
fn marker_reader_excludes_rename_and_deletion_during_the_edit() {
    crate::with_library(|folder| {
        let original = folder.join("original.mp4");
        let finalized = folder.join("renamed.mp4");
        std::fs::write(&finalized, b"video").unwrap();
        let (_, identity) = crate::open_recording_source(&finalized).unwrap();
        let mut update = RecordingMetadataUpdate {
            recent_renames: VecDeque::new(),
        };
        update.record_rename(&original, &finalized, identity);
        let (resolved, reader) = update.resolve_marker_path(&original);
        assert_eq!(resolved, finalized);
        assert!(std::fs::rename(&finalized, &original).is_err());
        assert!(std::fs::remove_file(&finalized).is_err());
        drop(reader);
        std::fs::rename(&finalized, &original).unwrap();
    });
}

#[test]
fn keeps_timestamp_name_without_key_metadata() {
    let temp_directory = unique_temp_directory();
    std::fs::create_dir_all(&temp_directory)
        .expect("Failed to create temporary library rename directory");

    let recording_path = temp_directory.join("screen_recording_20260908_151832.mp4");
    std::fs::write(&recording_path, b"video")
        .expect("Failed to create test recording for library rename");

    let metadata = RecordingMetadata::new(&recording_path);
    write_recording_metadata(&recording_path, &metadata)
        .expect("Expected metadata write to succeed");

    let renamed_path = rename_finalized_recording_if_named(
        recording_path.to_str().expect("test path is utf-8"),
        || panic!("unexpected timestamp fallback"),
    );

    assert_eq!(Path::new(&renamed_path), recording_path.as_path());
    assert!(recording_path.exists());

    delete_recording_metadata(&recording_path).expect("Expected metadata delete to succeed");
    std::fs::remove_file(&recording_path).expect("Failed to remove test recording");
    std::fs::remove_dir_all(&temp_directory)
        .expect("Failed to remove temporary library rename directory");
}
