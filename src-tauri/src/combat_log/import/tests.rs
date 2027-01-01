use super::{
    commit_import_snapshot, import_combat_log_onto_recording_inner,
    looks_like_complete_combat_log_line, parse_combat_log_file_to_snapshot,
    parse_recording_clock_from_stem, window_snapshot_to_clock, ImportCombatLogMode, RecordingClock,
    MATCH_SLACK_SECONDS,
};
use crate::recording::metadata::{
    append_manual_marker, lock_recording_metadata_update, metadata_sidecar_backup_path,
    metadata_sidecar_path, read_recording_metadata, update_manual_marker_name_in_sidecar,
    upsert_recording_note, RecordingImportantEventMetadata, RecordingMetadata,
    RecordingMetadataSnapshot,
};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Barrier;
use std::time::{SystemTime, UNIX_EPOCH};

fn unique_temp_directory() -> PathBuf {
    let timestamp_nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let directory = std::env::temp_dir().join(format!(
        "floorpov_combat_log_import_{}_{timestamp_nanos}",
        std::process::id()
    ));
    std::fs::create_dir_all(&directory).expect("temp directory");
    directory
}

fn write_log(directory: &Path, file_name: &str, contents: &str) -> PathBuf {
    let path = directory.join(file_name);
    std::fs::write(&path, contents).expect("write combat log");
    path
}

fn player_death_line(timestamp: &str, player_name: &str) -> String {
    format!(
        "{timestamp}  UNIT_DIED,0000000000000000,nil,0x80000000,0x80000000,Player-1111-00000001,\"{player_name}\",0x512,0x80000000,0"
    )
}

#[cfg(debug_assertions)]
#[test]
fn live_debug_and_import_agree_on_events_but_only_live_returns_triggers() {
    use crate::combat_log::{debug::parse_combat_log_file, watch::consume_live_line};
    use floorpov_combat_log::extract_raw_event_type_from_line;
    use serde_json::json;
    use std::sync::Mutex;

    let lines = [
        "2/22 20:15:10.000  CHALLENGE_MODE_START,Training Hall,2805,557,14",
        "2/22 20:15:11.000  ZONE_CHANGE,2805,Upper Hall,8",
        "2/22 20:15:12.000  ENCOUNTER_START,1,Training Boss,8",
        "2/22 20:15:13.000  SWING_DAMAGE,Creature-1,Boss,0x800,0,Player-1,Mage,0x400,0,1500",
        "2/22 20:15:14.000  UNIT_DIED,nil,nil,0,0,Player-1,Mage,0x400,0,0",
        "2/22 20:15:15.000  ENCOUNTER_END,1,Training Boss,8,5,1",
        "2/22 20:15:16.000  ZONE_CHANGE,2444,City,0",
    ];
    let directory = unique_temp_directory();
    let path = write_log(&directory, "synthetic.txt", &lines.join("\n"));
    let live = Mutex::new(super::RecordingMetadataAccumulator::default());
    let (start, event) = consume_live_line(&live, lines[0], 0.0).unwrap();
    assert!(event.is_none());
    assert_eq!(
        json!(start),
        json!({
            "triggerType": "start", "mode": "mythicPlus", "eventType": "CHALLENGE_MODE_START",
            "encounterName": null, "keyLevel": 14
        })
    );

    let debug = parse_combat_log_file(path.to_string_lossy().into_owned()).unwrap();
    let imported = parse_combat_log_file_to_snapshot(&path).unwrap();
    std::fs::remove_dir_all(directory).unwrap();

    let (trigger, event) = consume_live_line(&live, lines[1], 1.0).unwrap();
    assert!(trigger.is_none());
    assert!(event.is_none());
    live.lock()
        .unwrap()
        .begin_media_session(2.0, Default::default());
    let mut events = Vec::new();
    for (index, line) in lines.iter().enumerate().skip(2) {
        let (trigger, event) = consume_live_line(&live, line, index as f64).unwrap();
        if index == lines.len() - 1 {
            assert_eq!(extract_raw_event_type_from_line(line), Some("ZONE_CHANGE"));
            assert_eq!(
                json!(trigger),
                json!({
                    "triggerType": "end", "mode": "mythicPlus", "eventType": "CHALLENGE_MODE_END",
                    "encounterName": null, "keyLevel": null
                })
            );
        } else {
            assert!(trigger.is_none());
        }
        events.extend(event);
    }
    let saved = live.lock().unwrap().snapshot();
    assert_eq!(
        json!(saved.important_events),
        json!(imported.important_events)
    );
    assert_eq!(saved.important_event_counts, debug.event_counts);
    assert_eq!(debug.parsed_events.len(), 3);
    assert_eq!(saved.important_events.len(), 3);
    assert_eq!(events.len(), 3);
    for (index, row) in debug.parsed_events.iter().enumerate() {
        let stored = &saved.important_events[index];
        assert_eq!(row.event_type, stored.event_type);
        assert_eq!(row.event_type, events[index].event_type);
        assert_eq!(row.log_timestamp, stored.log_timestamp.as_deref().unwrap());
        assert_eq!(row.zone_name.as_deref(), Some("Training Hall"));
        assert_eq!(row.encounter_category.as_deref(), Some("mythicPlus"));
        assert_eq!(stored.key_level, Some(14));
        assert_eq!(stored.timestamp_seconds, events[index].timestamp);
    }
    assert_eq!(debug.parsed_events[1].line_number, 5);
    assert_eq!(
        json!(events[1]),
        json!({
            "timestamp": 2.0, "eventType": "UNIT_DIED", "source": null,
            "target": "Mage", "amount": 1500, "abilityName": null
        })
    );
    assert_eq!(saved.important_events[1].amount, Some(1500));
}

#[test]
fn import_keeps_deaths_beyond_the_live_limit() {
    let directory = unique_temp_directory();
    let count = crate::combat_log::MAX_PERSISTED_HIGH_VOLUME_EVENTS + 1;
    let line = player_death_line("2/22 20:15:11.000", "Mage");
    let path = write_log(&directory, "deaths.txt", &format!("{line}\n").repeat(count));
    let snapshot = parse_combat_log_file_to_snapshot(&path).unwrap();
    std::fs::remove_dir_all(directory).unwrap();
    assert_eq!(snapshot.important_events.len(), count);
    assert_eq!(snapshot.important_events_dropped_count, 0);
}

#[test]
fn accepts_complete_combat_log_lines() {
    assert!(looks_like_complete_combat_log_line(
        "9/11/2026 17:52:01.123  SPELL_DAMAGE,Player-1-1,\"Mage\""
    ));
    assert!(looks_like_complete_combat_log_line(
        "2/22 20:15:11.000  ENCOUNTER_START,1,\"Training Boss\",16"
    ));
}

#[test]
fn rejects_truncated_combat_log_lines() {
    assert!(!looks_like_complete_combat_log_line(
        "9/11/2026 17:52:01.123  SPELL_DAMAGE,Player-1-1,\"Mage"
    ));
    assert!(!looks_like_complete_combat_log_line(
        "9/11/2026 17:52:01.123"
    ));
    assert!(!looks_like_complete_combat_log_line(""));
}

#[test]
fn parses_recording_clock_from_common_stems() {
    let screen = parse_recording_clock_from_stem("screen_recording_20260911_175201")
        .expect("screen recording stem");
    assert_eq!(screen.month, 9);
    assert_eq!(screen.day, 11);
    assert!((screen.seconds_since_midnight - (17.0 * 3600.0 + 52.0 * 60.0 + 1.0)).abs() < 0.01);

    let library =
        parse_recording_clock_from_stem("voidscar-arena-14-20260911-1752").expect("library stem");
    assert_eq!(library.month, 9);
    assert_eq!(library.day, 11);
    assert!((library.seconds_since_midnight - (17.0 * 3600.0 + 52.0 * 60.0)).abs() < 0.01);
}

#[test]
fn empty_combat_log_is_rejected() {
    let directory = unique_temp_directory();
    let log_path = write_log(&directory, "WoWCombatLog.txt", "\n\n");
    let error = parse_combat_log_file_to_snapshot(&log_path).expect_err("empty log");
    assert!(error.to_lowercase().contains("empty"));
    std::fs::remove_dir_all(&directory).ok();
}

#[test]
fn truncated_combat_log_is_rejected() {
    let directory = unique_temp_directory();
    let log_path = write_log(
        &directory,
        "WoWCombatLog.txt",
        &format!(
            "{}\n9/11/2026 17:52:01.123  SPELL_DAMAGE,Player-1-1,\"Mage",
            player_death_line("9/11/2026 17:52:01.000", "Enemy0")
        ),
    );
    let error = parse_combat_log_file_to_snapshot(&log_path).expect_err("truncated log");
    assert!(error.to_lowercase().contains("truncated"));
    std::fs::remove_dir_all(&directory).ok();
}

#[test]
fn short_log_maps_first_event_to_zero() {
    let directory = unique_temp_directory();
    let log_path = write_log(
        &directory,
        "WoWCombatLog.txt",
        &format!(
            "{}\n{}\n",
            player_death_line("9/11/2026 17:52:05.000", "Enemy0"),
            player_death_line("9/11/2026 17:52:30.000", "Enemy1")
        ),
    );
    let snapshot = parse_combat_log_file_to_snapshot(&log_path).expect("parse");
    assert_eq!(snapshot.important_events.len(), 2);
    assert!((snapshot.important_events[0].timestamp_seconds - 0.0).abs() < 0.01);
    assert!((snapshot.important_events[1].timestamp_seconds - 25.0).abs() < 0.01);
    std::fs::remove_dir_all(&directory).ok();
}

#[test]
fn windows_long_log_to_recording_clock() {
    let first = player_death_line("9/11/2026 10:00:00.000", "Morning");
    let matched = player_death_line("9/11/2026 17:52:05.000", "Pull");
    let later = player_death_line("9/11/2026 17:52:20.000", "Later");
    let directory = unique_temp_directory();
    let log_path = write_log(
        &directory,
        "WoWCombatLog.txt",
        &format!("{first}\n{matched}\n{later}\n"),
    );
    let snapshot = parse_combat_log_file_to_snapshot(&log_path).expect("parse");
    assert!(snapshot.important_events[2].timestamp_seconds > 7.0 * 3600.0);

    let windowed = window_snapshot_to_clock(
        snapshot,
        RecordingClock {
            month: 9,
            day: 11,
            seconds_since_midnight: 17.0 * 3600.0 + 52.0 * 60.0,
        },
        Some(40.0),
    )
    .expect("window");

    assert_eq!(windowed.important_events.len(), 2);
    assert!((windowed.important_events[0].timestamp_seconds - 5.0).abs() < 0.01);
    assert!((windowed.important_events[1].timestamp_seconds - 20.0).abs() < 0.01);
    std::fs::remove_dir_all(&directory).ok();
}

#[test]
fn unmatched_clock_yields_no_window() {
    let directory = unique_temp_directory();
    let log_path = write_log(
        &directory,
        "WoWCombatLog.txt",
        &format!(
            "{}\n{}\n",
            player_death_line("9/10/2026 10:00:00.000", "A"),
            player_death_line("9/10/2026 18:00:00.000", "B")
        ),
    );
    let snapshot = parse_combat_log_file_to_snapshot(&log_path).expect("parse");
    assert!(window_snapshot_to_clock(
        snapshot,
        RecordingClock {
            month: 9,
            day: 11,
            seconds_since_midnight: 17.0 * 3600.0,
        },
        Some(60.0),
    )
    .is_none());
    std::fs::remove_dir_all(&directory).ok();
}

#[test]
fn short_span_log_still_windows_to_recording_clock() {
    let directory = unique_temp_directory();
    let recording_path = directory.join("screen_recording_20260911_175201.mp4");
    std::fs::write(&recording_path, b"test").expect("recording file");
    let log_path = write_log(
        &directory,
        "WoWCombatLog.txt",
        &format!(
            "{}\n{}\n",
            player_death_line("9/11/2026 17:52:05.000", "Enemy0"),
            player_death_line("9/11/2026 17:52:30.000", "Enemy1")
        ),
    );

    import_combat_log_onto_recording_inner(
        recording_path.to_string_lossy().to_string(),
        log_path.to_string_lossy().to_string(),
        ImportCombatLogMode::Overwrite,
        Some(40.0),
    )
    .expect("import");

    let loaded = read_recording_metadata(&recording_path)
        .expect("read")
        .expect("sidecar");
    let kills: Vec<_> = loaded
        .important_events
        .iter()
        .filter(|event| event.event_type == "UNIT_DIED")
        .collect();
    assert_eq!(kills.len(), 2);
    assert!((kills[0].timestamp_seconds - 4.0).abs() < 0.01);
    assert!((kills[1].timestamp_seconds - 29.0).abs() < 0.01);
    std::fs::remove_dir_all(&directory).ok();
}

#[test]
fn rejects_import_without_video_duration() {
    let directory = unique_temp_directory();
    let recording_path = directory.join("screen_recording_20260911_175201.mp4");
    std::fs::write(&recording_path, b"test").expect("recording file");
    let log_path = write_log(
        &directory,
        "WoWCombatLog.txt",
        &format!(
            "{}\n",
            player_death_line("9/11/2026 17:52:05.000", "Enemy0")
        ),
    );

    let error = import_combat_log_onto_recording_inner(
        recording_path.to_string_lossy().to_string(),
        log_path.to_string_lossy().to_string(),
        ImportCombatLogMode::Overwrite,
        None,
    )
    .expect_err("duration required");
    assert!(error.to_lowercase().contains("duration"));
    std::fs::remove_dir_all(&directory).ok();
}

#[test]
fn backup_copies_existing_sidecar() {
    let directory = unique_temp_directory();
    let recording_path = directory.join("screen_recording_20260911_175201.mp4");
    std::fs::write(&recording_path, b"test").expect("recording file");

    let mut metadata = RecordingMetadata::new(&recording_path);
    metadata.zone_name = Some("Voidscar Arena".to_string());
    lock_recording_metadata_update()
        .unwrap()
        .write(&recording_path, &metadata)
        .expect("write sidecar");

    let backup_path = lock_recording_metadata_update()
        .unwrap()
        .backup(&recording_path)
        .expect("backup")
        .expect("backup path");
    assert_eq!(backup_path, metadata_sidecar_backup_path(&recording_path));
    assert!(backup_path.exists());

    let loaded = read_recording_metadata(&recording_path)
        .expect("read")
        .expect("sidecar");
    assert_eq!(loaded.zone_name.as_deref(), Some("Voidscar Arena"));

    std::fs::remove_dir_all(&directory).ok();
}

#[test]
fn slack_covers_minute_precision_filenames() {
    const { assert!(MATCH_SLACK_SECONDS >= 60.0) };
}

#[test]
fn event_identity_ignores_duplicate_imported_rows() {
    let event = RecordingImportantEventMetadata {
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
    };
    let mut existing = vec![event.clone()];
    super::merge_important_events(&mut existing, vec![event]);
    assert_eq!(existing.len(), 1);
}

mod persistence;
