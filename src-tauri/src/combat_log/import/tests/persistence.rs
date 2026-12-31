use super::*;

#[test]
fn import_does_not_recreate_metadata_when_the_recording_is_deleted_during_parsing() {
    let directory = unique_temp_directory();
    let recording_path = directory.join("screen_recording_20260911_175201.mp4");
    std::fs::write(&recording_path, b"test").unwrap();
    upsert_recording_note(&recording_path, None, 2.0, "Review the pull").unwrap();
    lock_recording_metadata_update()
        .unwrap()
        .backup(&recording_path)
        .unwrap();
    let log_path = write_log(
        &directory,
        "WoWCombatLog.txt",
        &format!(
            "{}\n",
            player_death_line("9/11/2026 17:52:05.000", "Enemy0")
        ),
    );
    let parsed_snapshot = parse_combat_log_file_to_snapshot(&log_path).unwrap();
    tauri::async_runtime::block_on(crate::settings::delete_recording(
        recording_path.to_string_lossy().into_owned(),
    ))
    .unwrap();

    let result = commit_import_snapshot(
        &recording_path,
        ImportCombatLogMode::Overwrite,
        parsed_snapshot,
        40.0,
    );
    assert!(!metadata_sidecar_path(&recording_path).exists());
    assert!(!metadata_sidecar_backup_path(&recording_path).exists());
    assert!(result.unwrap_err().contains("Recording file not found"));
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn concurrent_import_note_save_and_marker_rename_all_persist() {
    let directory = unique_temp_directory();
    let recording_path = directory.join("screen_recording_20260911_175201.mp4");
    std::fs::write(&recording_path, b"test").unwrap();
    let log_path = write_log(
        &directory,
        "WoWCombatLog.txt",
        &format!(
            "{}\n",
            player_death_line("9/11/2026 17:52:05.000", "Enemy0")
        ),
    );
    append_manual_marker(&recording_path, 8.0).unwrap();

    let start = Barrier::new(4);
    std::thread::scope(|scope| {
        let import = scope.spawn(|| {
            start.wait();
            import_combat_log_onto_recording_inner(
                recording_path.to_string_lossy().to_string(),
                log_path.to_string_lossy().to_string(),
                ImportCombatLogMode::Overwrite,
                Some(40.0),
            )
        });
        let note = scope.spawn(|| {
            start.wait();
            upsert_recording_note(&recording_path, None, 2.0, "Review the pull")
        });
        let marker = scope.spawn(|| {
            start.wait();
            update_manual_marker_name_in_sidecar(
                &recording_path,
                8.0,
                0,
                Some("Check positioning".to_string()),
            )
        });
        start.wait();
        import.join().unwrap().unwrap();
        note.join().unwrap().unwrap();
        marker.join().unwrap().unwrap();
    });

    let metadata = read_recording_metadata(&recording_path).unwrap().unwrap();
    assert_eq!(metadata.notes.len(), 1);
    assert_eq!(metadata.notes[0].text, "Review the pull");
    assert!(metadata
        .important_events
        .iter()
        .any(|event| event.event_type == "UNIT_DIED"));
    assert!(metadata.important_events.iter().any(|event| {
        event.event_type == "MANUAL_MARKER" && event.name.as_deref() == Some("Check positioning")
    }));
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn overwrites_sidecar_and_keeps_manual_markers() {
    let directory = unique_temp_directory();
    let recording_path = directory.join("screen_recording_20260911_175201.mp4");
    std::fs::write(&recording_path, b"test").expect("recording file");

    let mut metadata = RecordingMetadata::new(&recording_path);
    metadata.zone_name = Some("Old Zone".to_string());
    metadata.important_events = vec![
        RecordingImportantEventMetadata {
            timestamp_seconds: 8.0,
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
            name: None,
        },
        RecordingImportantEventMetadata {
            timestamp_seconds: 3.0,
            log_timestamp: Some("9/11/2026 17:52:03.000".to_string()),
            event_type: "UNIT_DIED".to_string(),
            source: None,
            target: Some("OldPlayer".to_string()),
            target_kind: Some("PLAYER".to_string()),
            extra_spell_name: None,
            ability_name: None,
            amount: None,
            zone_name: Some("Old Zone".to_string()),
            encounter_name: None,
            encounter_category: None,
            key_level: None,
            name: None,
        },
    ];
    lock_recording_metadata_update()
        .unwrap()
        .write(&recording_path, &metadata)
        .expect("write sidecar");

    let log_path = write_log(
        &directory,
        "WoWCombatLog.txt",
        &format!(
            "{}\n{}\n",
            player_death_line("9/11/2026 17:52:05.000", "Enemy0"),
            player_death_line("9/11/2026 17:52:20.000", "Enemy1")
        ),
    );

    let result = import_combat_log_onto_recording_inner(
        recording_path.to_string_lossy().to_string(),
        log_path.to_string_lossy().to_string(),
        ImportCombatLogMode::Overwrite,
        Some(40.0),
    )
    .expect("import");

    assert_eq!(result.mode, "overwrite");
    assert!(result.backup_path.is_some());
    assert!(metadata_sidecar_backup_path(&recording_path).exists());

    let loaded = read_recording_metadata(&recording_path)
        .expect("read")
        .expect("sidecar");
    assert_eq!(
        loaded
            .important_events
            .iter()
            .filter(|event| event.event_type == "MANUAL_MARKER")
            .count(),
        1
    );
    assert_eq!(
        loaded
            .important_events
            .iter()
            .filter(|event| event.event_type == "UNIT_DIED")
            .count(),
        2
    );

    std::fs::remove_dir_all(&directory).ok();
}

#[test]
fn merge_keeps_existing_unique_events() {
    let directory = unique_temp_directory();
    let recording_path = directory.join("screen_recording_20260911_175201.mp4");
    std::fs::write(&recording_path, b"test").expect("recording file");

    let mut metadata = RecordingMetadata::new(&recording_path);
    metadata.important_events = vec![RecordingImportantEventMetadata {
        timestamp_seconds: 12.0,
        log_timestamp: Some("9/11/2026 17:52:12.000".to_string()),
        event_type: "UNIT_DIED".to_string(),
        source: None,
        target: Some("MageOne".to_string()),
        target_kind: Some("PLAYER".to_string()),
        extra_spell_name: None,
        ability_name: None,
        amount: None,
        zone_name: None,
        encounter_name: None,
        encounter_category: None,
        key_level: None,
        name: None,
    }];
    lock_recording_metadata_update()
        .unwrap()
        .write(&recording_path, &metadata)
        .expect("write sidecar");

    let log_path = write_log(
        &directory,
        "WoWCombatLog.txt",
        &format!(
            "{}\n",
            player_death_line("9/11/2026 17:52:05.000", "Enemy0")
        ),
    );

    let result = import_combat_log_onto_recording_inner(
        recording_path.to_string_lossy().to_string(),
        log_path.to_string_lossy().to_string(),
        ImportCombatLogMode::Merge,
        Some(40.0),
    )
    .expect("merge");

    assert_eq!(result.mode, "merge");
    let loaded = read_recording_metadata(&recording_path)
        .expect("read")
        .expect("sidecar");
    assert_eq!(
        loaded
            .important_events
            .iter()
            .filter(|event| event.event_type == "UNIT_DIED")
            .count(),
        2
    );

    std::fs::remove_dir_all(&directory).ok();
}

#[test]
fn unmatched_long_log_returns_user_facing_error() {
    let directory = unique_temp_directory();
    let recording_path = directory.join("screen_recording_20260911_175201.mp4");
    std::fs::write(&recording_path, b"test").expect("recording file");
    let log_path = write_log(
        &directory,
        "WoWCombatLog.txt",
        &format!(
            "{}\n{}\n",
            player_death_line("9/10/2026 10:00:00.000", "A"),
            player_death_line("9/10/2026 18:00:00.000", "B")
        ),
    );

    let error = import_combat_log_onto_recording_inner(
        recording_path.to_string_lossy().to_string(),
        log_path.to_string_lossy().to_string(),
        ImportCombatLogMode::Overwrite,
        Some(60.0),
    )
    .expect_err("unmatched");
    assert!(
        error.to_lowercase().contains("overlap")
            || error.to_lowercase().contains("unmatch")
            || error.to_lowercase().contains("timeline")
    );

    std::fs::remove_dir_all(&directory).ok();
}

#[test]
fn snapshot_without_events_still_has_zone_content() {
    let snapshot = RecordingMetadataSnapshot {
        zone_name: Some("Voidscar Arena".to_string()),
        encounter_name: None,
        encounter_category: None,
        key_level: Some(14),
        encounters: Vec::new(),
        important_events: Vec::new(),
        important_event_counts: BTreeMap::new(),
        important_events_dropped_count: 0,
        players: Vec::new(),
    };
    assert!(snapshot.has_content());
}
