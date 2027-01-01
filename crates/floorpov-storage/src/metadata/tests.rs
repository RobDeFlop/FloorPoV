use super::*;
use std::time::{SystemTime, UNIX_EPOCH};

mod edits;
mod rename;
fn unique_temp_directory() -> std::path::PathBuf {
    let timestamp_nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let process_id = std::process::id();
    std::env::temp_dir().join(format!(
        "floorpov_metadata_test_{process_id}_{timestamp_nanos}"
    ))
}

#[test]
fn derives_sidecar_path_from_recording_path() {
    let recording_path = Path::new(r"C:\Recordings\capture.mp4");
    let sidecar_path = metadata_sidecar_path(recording_path);

    assert_eq!(
        sidecar_path.to_string_lossy(),
        r"C:\Recordings\capture.meta.json"
    );
    assert_eq!(
        metadata_sidecar_backup_path(recording_path).to_string_lossy(),
        r"C:\Recordings\capture.meta.json.bak"
    );
}

#[test]
fn writes_reads_and_deletes_recording_metadata() {
    let temp_directory = unique_temp_directory();
    std::fs::create_dir_all(&temp_directory)
        .expect("Failed to create temporary metadata test directory");

    let recording_path = temp_directory.join("screen_recording_20260222_153012.mp4");
    std::fs::write(&recording_path, b"test")
        .expect("Failed to create test recording file for metadata roundtrip");

    let mut metadata = RecordingMetadata::new(&recording_path);
    metadata.zone_name = Some("Nerub-ar Palace".to_string());
    metadata.encounter_name = Some("Queen Ansurek".to_string());
    metadata.encounter_category = Some("raid".to_string());
    metadata.key_level = Some(12);

    write_recording_metadata(&recording_path, &metadata)
        .expect("Expected metadata write to succeed");

    let loaded_metadata = read_recording_metadata(&recording_path)
        .expect("Expected metadata read to succeed")
        .expect("Expected metadata sidecar to exist");

    assert_eq!(loaded_metadata.zone_name, metadata.zone_name);
    assert_eq!(loaded_metadata.encounter_name, metadata.encounter_name);
    assert_eq!(
        loaded_metadata.encounter_category,
        metadata.encounter_category
    );
    assert_eq!(loaded_metadata.key_level, metadata.key_level);
    assert_eq!(
        loaded_metadata.important_events_dropped_count,
        metadata.important_events_dropped_count
    );

    delete_recording_metadata(&recording_path).expect("Expected metadata delete to succeed");
    let sidecar_path = metadata_sidecar_path(&recording_path);
    assert!(!sidecar_path.exists());

    std::fs::remove_file(&recording_path).expect("Failed to remove test recording file");
    std::fs::remove_dir_all(&temp_directory)
        .expect("Failed to remove temporary metadata test directory");
}

#[cfg(target_os = "windows")]
#[test]
fn failed_write_preserves_sidecar() {
    use std::os::windows::fs::OpenOptionsExt;

    let folder = unique_temp_directory();
    std::fs::create_dir(&folder).unwrap();
    let recording_path = folder.join("capture.mp4");
    let mut metadata = RecordingMetadata::new(&recording_path);
    let sidecar_path = write_recording_metadata(&recording_path, &metadata)
        .expect("Expected original metadata write to succeed");
    let original = std::fs::read(&sidecar_path).expect("Expected original metadata");
    let destination_lock = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&sidecar_path)
        .expect("Failed to lock the metadata sidecar");

    metadata.key_level = Some(12);
    assert!(write_recording_metadata(&recording_path, &metadata).is_err());
    drop(destination_lock);
    assert_eq!(std::fs::read(&sidecar_path).unwrap(), original);
    assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 1);

    write_recording_metadata(&recording_path, &metadata).unwrap();
    let saved = read_recording_metadata(&recording_path).unwrap().unwrap();
    assert_eq!(saved.key_level, Some(12));
    std::fs::remove_dir_all(folder).unwrap();
}

#[test]
fn library_zone_prefers_the_mythic_plus_start_zone_over_later_floors() {
    let mut metadata = RecordingMetadata::new(Path::new("augurs-terrace-13.mp4"));
    metadata.zone_name = Some("Augurs' Terrace".to_string());
    metadata.encounter_category = Some("mythicPlus".to_string());
    metadata.key_level = Some(13);
    metadata
        .important_events
        .push(RecordingImportantEventMetadata {
            timestamp_seconds: 17.0,
            log_timestamp: None,
            event_type: "BLOODLUST".to_string(),
            source: None,
            target: None,
            target_kind: None,
            extra_spell_name: None,
            ability_name: None,
            amount: None,
            zone_name: Some("Murder Row".to_string()),
            encounter_name: None,
            encounter_category: Some("mythicPlus".to_string()),
            key_level: Some(13),
            name: None,
        });
    metadata
        .important_events
        .push(RecordingImportantEventMetadata {
            timestamp_seconds: 1600.0,
            log_timestamp: None,
            event_type: "SPELL_INTERRUPT".to_string(),
            source: None,
            target: None,
            target_kind: None,
            extra_spell_name: None,
            ability_name: None,
            amount: None,
            zone_name: Some("Augurs' Terrace".to_string()),
            encounter_name: None,
            encounter_category: Some("mythicPlus".to_string()),
            key_level: Some(13),
            name: None,
        });

    assert_eq!(metadata.library_zone_name().as_deref(), Some("Murder Row"));
}

#[test]
fn roundtrips_important_events_and_counts() {
    let temp_directory = unique_temp_directory();
    std::fs::create_dir_all(&temp_directory)
        .expect("Failed to create temporary metadata test directory");

    let recording_path = temp_directory.join("screen_recording_20260222_153013.mp4");
    std::fs::write(&recording_path, b"test")
        .expect("Failed to create test recording file for metadata roundtrip");

    let mut metadata = RecordingMetadata::new(&recording_path);
    metadata
        .important_events
        .push(RecordingImportantEventMetadata {
            timestamp_seconds: 12.5,
            log_timestamp: Some("2/22 20:15:11.000".to_string()),
            event_type: "SPELL_INTERRUPT".to_string(),
            source: Some("PlayerOne".to_string()),
            target: Some("Boss".to_string()),
            target_kind: Some("NPC".to_string()),
            extra_spell_name: Some("Void Bolt".to_string()),
            ability_name: Some("Pummel".to_string()),
            amount: None,
            zone_name: Some("Test Zone".to_string()),
            encounter_name: Some("Test Encounter".to_string()),
            encounter_category: Some("raid".to_string()),
            key_level: None,
            name: None,
        });
    metadata
        .important_events
        .push(RecordingImportantEventMetadata {
            timestamp_seconds: 30.0,
            log_timestamp: Some("2/22 20:15:29.000".to_string()),
            event_type: "SPELL_DISPEL".to_string(),
            source: Some("PlayerTwo".to_string()),
            target: Some("PlayerThree".to_string()),
            target_kind: Some("PLAYER".to_string()),
            extra_spell_name: Some("Fear".to_string()),
            ability_name: None,
            amount: None,
            zone_name: Some("Test Zone".to_string()),
            encounter_name: Some("Test Encounter".to_string()),
            encounter_category: Some("raid".to_string()),
            key_level: None,
            name: None,
        });
    metadata
        .important_event_counts
        .insert("SPELL_INTERRUPT".to_string(), 42);
    metadata
        .important_event_counts
        .insert("SPELL_DISPEL".to_string(), 7);
    metadata.important_events_dropped_count = 5;

    write_recording_metadata(&recording_path, &metadata)
        .expect("Expected metadata write to succeed");

    let loaded_metadata = read_recording_metadata(&recording_path)
        .expect("Expected metadata read to succeed")
        .expect("Expected metadata sidecar to exist");

    assert_eq!(loaded_metadata.important_events.len(), 2);
    assert_eq!(
        loaded_metadata.important_events[0].ability_name.as_deref(),
        Some("Pummel")
    );
    assert_eq!(
        loaded_metadata
            .important_event_counts
            .get("SPELL_INTERRUPT")
            .copied(),
        Some(42)
    );
    assert_eq!(
        loaded_metadata
            .important_event_counts
            .get("SPELL_DISPEL")
            .copied(),
        Some(7)
    );
    assert_eq!(
        loaded_metadata.important_events[0]
            .extra_spell_name
            .as_deref(),
        Some("Void Bolt")
    );
    assert_eq!(
        loaded_metadata.important_events[1]
            .extra_spell_name
            .as_deref(),
        Some("Fear")
    );
    assert_eq!(loaded_metadata.important_events_dropped_count, 5);

    delete_recording_metadata(&recording_path).expect("Expected metadata delete to succeed");
    let sidecar_path = metadata_sidecar_path(&recording_path);
    assert!(!sidecar_path.exists());

    std::fs::remove_file(&recording_path).expect("Failed to remove test recording file");
    std::fs::remove_dir_all(&temp_directory)
        .expect("Failed to remove temporary metadata test directory");
}

#[test]
fn roundtrips_defensive_ability_name() {
    let temp_directory = unique_temp_directory();
    std::fs::create_dir_all(&temp_directory)
        .expect("Failed to create temporary metadata test directory");

    let recording_path = temp_directory.join("screen_recording_20260223_101500.mp4");
    std::fs::write(&recording_path, b"test")
        .expect("Failed to create test recording file for defensive roundtrip");

    let mut metadata = RecordingMetadata::new(&recording_path);
    metadata
        .important_events
        .push(RecordingImportantEventMetadata {
            timestamp_seconds: 31.5,
            log_timestamp: Some("2/23 10:15:31.000".to_string()),
            event_type: "DEFENSIVE".to_string(),
            source: Some("PriestOne-NA".to_string()),
            target: Some("TankOne-NA".to_string()),
            target_kind: Some("PLAYER".to_string()),
            extra_spell_name: None,
            ability_name: Some("Pain Suppression".to_string()),
            amount: None,
            zone_name: Some("Test Zone".to_string()),
            encounter_name: None,
            encounter_category: None,
            key_level: None,
            name: None,
        });

    write_recording_metadata(&recording_path, &metadata)
        .expect("Expected metadata write to succeed");

    let sidecar_path = metadata_sidecar_path(&recording_path);
    let sidecar_contents =
        std::fs::read_to_string(&sidecar_path).expect("Expected metadata sidecar to be written");
    assert!(
        sidecar_contents.contains("\"abilityName\""),
        "Defensive spell names must persist under the camelCase frontend contract"
    );

    let loaded_metadata = read_recording_metadata(&recording_path)
        .expect("Expected metadata read to succeed")
        .expect("Expected metadata sidecar to exist");

    assert_eq!(loaded_metadata.important_events.len(), 1);
    assert_eq!(
        loaded_metadata.important_events[0].ability_name.as_deref(),
        Some("Pain Suppression")
    );

    delete_recording_metadata(&recording_path).expect("Expected metadata delete to succeed");
    std::fs::remove_file(&recording_path).expect("Failed to remove test recording file");
    std::fs::remove_dir_all(&temp_directory)
        .expect("Failed to remove temporary metadata test directory");
}

#[test]
fn reads_legacy_sidecar_without_ability_name() {
    let temp_directory = unique_temp_directory();
    std::fs::create_dir_all(&temp_directory)
        .expect("Failed to create temporary metadata test directory");

    let recording_path = temp_directory.join("screen_recording_20260223_102000.mp4");
    std::fs::write(&recording_path, b"test")
        .expect("Failed to create test recording file for legacy sidecar read");

    let sidecar_path = metadata_sidecar_path(&recording_path);
    std::fs::write(
        &sidecar_path,
        r#"{
  "schemaVersion": 2,
  "recordingFile": "screen_recording_20260223_102000.mp4",
  "importantEvents": [
{ "timestampSeconds": 4.0, "eventType": "UNIT_DIED", "target": "TankOne-NA" }
  ],
  "capturedAtUnix": 1771843200
}"#,
    )
    .expect("Failed to write legacy metadata sidecar");

    let loaded_metadata = read_recording_metadata(&recording_path)
        .expect("Expected legacy metadata read to succeed")
        .expect("Expected metadata sidecar to exist");

    assert_eq!(loaded_metadata.important_events.len(), 1);
    assert_eq!(loaded_metadata.important_events[0].ability_name, None);

    delete_recording_metadata(&recording_path).expect("Expected metadata delete to succeed");
    std::fs::remove_file(&recording_path).expect("Failed to remove test recording file");
    std::fs::remove_dir_all(&temp_directory)
        .expect("Failed to remove temporary metadata test directory");
}

#[test]
fn loads_important_events_when_ability_name_is_missing() {
    let metadata = serde_json::from_str::<RecordingMetadata>(
        r#"{
            "schemaVersion": 2,
            "recordingFile": "clip.mp4",
            "capturedAtUnix": 1,
            "importantEvents": [{
                "timestampSeconds": 16.0,
                "eventType": "CROWD_CONTROL",
                "source": "PaladinOne",
                "target": "WarriorOne",
                "targetKind": "PLAYER"
            }]
        }"#,
    )
    .expect("legacy sidecars without abilityName should still load");

    assert_eq!(metadata.important_events.len(), 1);
    assert_eq!(metadata.important_events[0].ability_name, None);
    assert_eq!(metadata.important_events[0].event_type, "CROWD_CONTROL");
}
