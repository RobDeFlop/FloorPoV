use super::super::notes::normalize_note_text;
use super::*;

fn manual_marker_event(
    timestamp_seconds: f64,
    name: Option<&str>,
) -> RecordingImportantEventMetadata {
    RecordingImportantEventMetadata {
        timestamp_seconds,
        log_timestamp: None,
        event_type: "MANUAL_MARKER".to_string(),
        source: None,
        target: None,
        target_kind: None,
        extra_spell_name: None,
        ability_name: None,
        amount: None,
        zone_name: None,
        encounter_name: None,
        encounter_category: None,
        key_level: None,
        name: name.map(str::to_string),
    }
}

#[test]
fn normalizes_manual_marker_names() {
    assert_eq!(
        normalize_manual_marker_name(Some("  bad   soak  ".to_string())).as_deref(),
        Some("bad soak")
    );
    assert_eq!(normalize_manual_marker_name(Some("   ".to_string())), None);
    assert_eq!(normalize_manual_marker_name(None), None);

    let too_long = "x".repeat(MANUAL_MARKER_NAME_MAX_CHARS + 8);
    assert_eq!(
        normalize_manual_marker_name(Some(too_long))
            .expect("name should truncate")
            .chars()
            .count(),
        MANUAL_MARKER_NAME_MAX_CHARS
    );
}

#[test]
fn names_the_matching_manual_marker() {
    let mut events = vec![
        manual_marker_event(12.0, None),
        RecordingImportantEventMetadata {
            timestamp_seconds: 12.0,
            log_timestamp: None,
            event_type: "UNIT_DIED".to_string(),
            source: None,
            target: Some("PlayerOne".to_string()),
            target_kind: Some("PLAYER".to_string()),
            extra_spell_name: None,
            ability_name: None,
            amount: None,
            zone_name: None,
            encounter_name: None,
            encounter_category: None,
            key_level: None,
            name: None,
        },
        manual_marker_event(40.0, None),
    ];

    assert!(apply_manual_marker_name(
        &mut events,
        12.0,
        0,
        Some("hold kick".to_string())
    ));
    assert_eq!(events[0].name.as_deref(), Some("hold kick"));
    assert_eq!(events[2].name, None);
}

#[test]
fn names_the_selected_same_timestamp_marker() {
    let mut events = vec![
        manual_marker_event(8.0, Some("already named")),
        manual_marker_event(8.0, None),
    ];

    assert!(apply_manual_marker_name(
        &mut events,
        8.0,
        1,
        Some("bad soak".to_string())
    ));
    assert_eq!(events[0].name.as_deref(), Some("already named"));
    assert_eq!(events[1].name.as_deref(), Some("bad soak"));
}

#[test]
fn clears_only_the_selected_same_timestamp_marker() {
    let mut events = vec![
        manual_marker_event(8.0, Some("keep")),
        manual_marker_event(8.0, Some("bad soak")),
    ];

    assert!(apply_manual_marker_name(&mut events, 8.0, 1, None));
    assert_eq!(events[0].name.as_deref(), Some("keep"));
    assert_eq!(events[1].name, None);
}

#[test]
fn reports_no_match_for_an_unknown_marker_timestamp() {
    let mut events = vec![manual_marker_event(8.0, None)];

    assert!(!apply_manual_marker_name(
        &mut events,
        30.0,
        0,
        Some("bad soak".to_string())
    ));
    assert_eq!(events[0].name, None);
}

#[test]
fn reads_sidecars_written_before_markers_had_names() {
    let temp_directory = unique_temp_directory();
    std::fs::create_dir_all(&temp_directory)
        .expect("Failed to create temporary metadata test directory");

    let recording_path = temp_directory.join("screen_recording_20260222_153016.mp4");
    let legacy_sidecar_json = r#"{
        "schemaVersion": 2,
        "recordingFile": "screen_recording_20260222_153016.mp4",
        "importantEvents": [
            { "timestampSeconds": 15.5, "eventType": "MANUAL_MARKER" }
        ],
        "capturedAtUnix": 1771000000
    }"#;
    std::fs::write(metadata_sidecar_path(&recording_path), legacy_sidecar_json)
        .expect("Failed to write legacy metadata sidecar");

    let metadata = read_recording_metadata(&recording_path)
        .expect("Expected metadata read to succeed")
        .expect("Expected metadata sidecar to exist");
    assert_eq!(metadata.important_events[0].name, None);

    delete_recording_metadata(&recording_path).expect("Expected metadata delete to succeed");
    std::fs::remove_dir_all(&temp_directory)
        .expect("Failed to remove temporary metadata test directory");
}

#[test]
fn persists_manual_marker_name_in_sidecar() {
    let temp_directory = unique_temp_directory();
    std::fs::create_dir_all(&temp_directory)
        .expect("Failed to create temporary metadata test directory");

    let recording_path = temp_directory.join("screen_recording_20260222_153014.mp4");
    std::fs::write(&recording_path, b"test")
        .expect("Failed to create test recording file for named marker");

    let mut metadata = RecordingMetadata::new(&recording_path);
    metadata
        .important_events
        .push(manual_marker_event(15.5, None));
    write_recording_metadata(&recording_path, &metadata)
        .expect("Expected metadata write to succeed");

    update_manual_marker_name_in_sidecar(
        &recording_path,
        15.5,
        0,
        Some("  bad soak  ".to_string()),
    )
    .expect("Expected marker name update to succeed");

    let loaded_metadata = read_recording_metadata(&recording_path)
        .expect("Expected metadata read to succeed")
        .expect("Expected metadata sidecar to exist");
    assert_eq!(
        loaded_metadata.important_events[0].name.as_deref(),
        Some("bad soak")
    );

    update_manual_marker_name_in_sidecar(&recording_path, 15.5, 0, None)
        .expect("Expected marker name clear to succeed");

    let cleared_sidecar = std::fs::read_to_string(metadata_sidecar_path(&recording_path))
        .expect("Expected metadata sidecar to be readable");
    assert!(!cleared_sidecar.contains("\"name\""));

    delete_recording_metadata(&recording_path).expect("Expected metadata delete to succeed");
    std::fs::remove_file(&recording_path).expect("Failed to remove test recording file");
    std::fs::remove_dir_all(&temp_directory)
        .expect("Failed to remove temporary metadata test directory");
}

#[test]
fn normalizes_and_rejects_note_text() {
    assert_eq!(
        normalize_note_text("  hold the soak  ").as_deref(),
        Ok("hold the soak")
    );
    assert!(normalize_note_text("   ").is_err());
    assert!(normalize_note_text(&"n".repeat(2001)).is_err());
}

#[test]
fn adds_edits_and_deletes_notes_in_sidecar() {
    let temp_directory = unique_temp_directory();
    std::fs::create_dir_all(&temp_directory)
        .expect("Failed to create temporary notes test directory");

    let recording_path = temp_directory.join("screen_recording_20260911_220512.mp4");
    std::fs::write(&recording_path, b"video").expect("Failed to create test recording for notes");

    let created_note = upsert_recording_note(&recording_path, None, 12.5, "  check the pull  ")
        .expect("Expected note create to succeed");
    assert_eq!(created_note.text, "check the pull");
    assert_eq!(created_note.timestamp_seconds, 12.5);
    assert!(created_note.id.starts_with("note-"));

    let updated_note = upsert_recording_note(
        &recording_path,
        Some(created_note.id.clone()),
        14.0,
        "watch the frontal",
    )
    .expect("Expected note update to succeed");
    assert_eq!(updated_note.id, created_note.id);
    assert_eq!(updated_note.text, "watch the frontal");
    assert_eq!(updated_note.timestamp_seconds, 14.0);

    let loaded_metadata = read_recording_metadata(&recording_path)
        .expect("Expected metadata read to succeed")
        .expect("Expected metadata sidecar to exist");
    assert_eq!(loaded_metadata.notes.len(), 1);
    assert_eq!(loaded_metadata.notes[0].text, "watch the frontal");

    delete_recording_note(&recording_path, &created_note.id)
        .expect("Expected note delete to succeed");
    let after_delete = read_recording_metadata(&recording_path)
        .expect("Expected metadata read to succeed")
        .expect("Expected metadata sidecar to exist");
    assert!(after_delete.notes.is_empty());

    delete_recording_metadata(&recording_path).expect("Expected metadata delete to succeed");
    std::fs::remove_file(&recording_path).expect("Failed to remove test recording");
    std::fs::remove_dir_all(&temp_directory)
        .expect("Failed to remove temporary notes test directory");
}

#[test]
fn preserves_notes_when_applying_combat_log_snapshot() {
    let mut metadata = RecordingMetadata::new(Path::new("notes-preserve.mp4"));
    metadata.notes.push(RecordingNoteMetadata {
        id: "note-keep".to_string(),
        timestamp_seconds: 8.0,
        text: "keep this review note".to_string(),
    });

    metadata.apply_combat_log_snapshot(RecordingMetadataSnapshot {
        zone_name: Some("Voidscar Arena".to_string()),
        encounter_name: None,
        encounter_category: Some("mythicPlus".to_string()),
        key_level: Some(14),
        encounters: Vec::new(),
        important_events: Vec::new(),
        important_event_counts: Default::default(),
        important_events_dropped_count: 0,
        players: Vec::new(),
    });

    assert_eq!(metadata.notes.len(), 1);
    assert_eq!(metadata.notes[0].id, "note-keep");
    assert_eq!(metadata.zone_name.as_deref(), Some("Voidscar Arena"));
}
