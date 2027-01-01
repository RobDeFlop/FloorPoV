use super::*;

#[test]
fn challenge_mode_lines_emit_start_and_end_triggers() {
    let mut context = ActivityContext::default();
    let start_event = parse_important_combat_event(
        &build_line(
            "CHALLENGE_MODE_START",
            &["\"Augurs' Terrace\"", "2805", "557", "15"],
        ),
        &mut context,
    )
    .expect("challenge start should parse");
    let start_trigger =
        extract_combat_trigger_event(&start_event).expect("challenge start should trigger record");
    assert_eq!(start_trigger.trigger_type, "start");
    assert_eq!(start_trigger.mode, "mythicPlus");

    let end_event = parse_important_combat_event(
        &build_line(
            "CHALLENGE_MODE_END",
            &["2805", "1", "15", "1116000", "0", "0"],
        ),
        &mut context,
    )
    .expect("challenge end should parse");
    let end_trigger =
        extract_combat_trigger_event(&end_event).expect("challenge end should trigger stop");
    assert_eq!(end_trigger.trigger_type, "end");
    assert_eq!(end_trigger.mode, "mythicPlus");
}

#[test]
fn dungeon_encounters_do_not_emit_raid_auto_record_triggers() {
    let mut context = ActivityContext::default();
    parse_important_combat_event(
        &build_line(
            "CHALLENGE_MODE_START",
            &["\"Augurs' Terrace\"", "2805", "557", "15"],
        ),
        &mut context,
    );

    let encounter_start = parse_important_combat_event(
        &build_line("ENCOUNTER_START", &["1", "\"Kystia Manaheart\"", "8"]),
        &mut context,
    )
    .expect("encounter start should parse");
    assert!(
        extract_combat_trigger_event(&encounter_start).is_none(),
        "M+ boss pulls must not start a raid auto-recording"
    );
}

#[test]
fn abandoned_key_emits_mythic_plus_end_when_log_rotates() {
    let mut accumulator = RecordingMetadataAccumulator::default();
    accumulator.consume_combat_log_line(
        &build_line(
            "CHALLENGE_MODE_START",
            &["\"Augurs' Terrace\"", "2805", "557", "15"],
        ),
        0.0,
    );
    accumulator.begin_recording_session(1.0);

    let trigger = accumulator
        .take_abandoned_auto_session_end_trigger()
        .expect("open key should emit an end trigger when the combat log is abandoned");
    assert_eq!(trigger.trigger_type, "end");
    assert_eq!(trigger.mode, "mythicPlus");
    assert_eq!(trigger.event_type, "CHALLENGE_MODE_END");
    assert_eq!(trigger.key_level, Some(15));
    assert!(
        accumulator
            .take_abandoned_auto_session_end_trigger()
            .is_none(),
        "abandoned end must be emitted only once"
    );
}

#[test]
fn completed_key_does_not_emit_abandoned_end() {
    let mut accumulator = RecordingMetadataAccumulator::default();
    accumulator.consume_combat_log_line(
        &build_line(
            "CHALLENGE_MODE_START",
            &["\"Augurs' Terrace\"", "2805", "557", "15"],
        ),
        0.0,
    );
    accumulator.begin_recording_session(1.0);
    accumulator.consume_combat_log_line(
        &build_line(
            "CHALLENGE_MODE_END",
            &["2805", "1", "15", "1116000", "0", "0"],
        ),
        1200.0,
    );

    assert!(accumulator
        .take_abandoned_auto_session_end_trigger()
        .is_none());
}

#[test]
fn idle_recording_does_not_emit_abandoned_end() {
    let mut accumulator = RecordingMetadataAccumulator::default();
    accumulator.begin_recording_session(0.0);

    assert!(accumulator
        .take_abandoned_auto_session_end_trigger()
        .is_none());
}

#[test]
fn new_key_start_still_emits_start_while_already_in_challenge_mode() {
    let mut context = ActivityContext::default();
    parse_important_combat_event(
        &build_line(
            "CHALLENGE_MODE_START",
            &["\"Augurs' Terrace\"", "2805", "557", "15"],
        ),
        &mut context,
    )
    .expect("first challenge start should parse");

    let second_start = parse_important_combat_event(
        &build_line(
            "CHALLENGE_MODE_START",
            &["\"Ruby Life Pools\"", "2521", "402", "14"],
        ),
        &mut context,
    )
    .expect("second challenge start should parse");
    let start_trigger = extract_combat_trigger_event(&second_start)
        .expect("a new key must still emit a start trigger while recording");
    assert_eq!(start_trigger.trigger_type, "start");
    assert_eq!(start_trigger.mode, "mythicPlus");
    assert_eq!(start_trigger.key_level, Some(14));
}

#[test]
fn dungeon_floor_zone_change_does_not_emit_auto_record_triggers() {
    let mut context = ActivityContext::default();
    parse_important_combat_event(
        &build_line(
            "CHALLENGE_MODE_START",
            &["\"Augurs' Terrace\"", "2805", "557", "15"],
        ),
        &mut context,
    );

    let zone_event = parse_important_combat_event(
        &build_line("ZONE_CHANGED", &["2805", "\"Augurs' Terrace\"", "8"]),
        &mut context,
    )
    .expect("floor zone change should parse as context");
    assert!(
        extract_combat_trigger_event(&zone_event).is_none(),
        "changing floors inside the key must not stop auto-record"
    );
    assert!(
        context.in_challenge_mode(),
        "floor changes must keep the key session open"
    );
}

#[test]
fn leaving_instance_during_key_emits_mythic_plus_end() {
    let mut context = ActivityContext::default();
    parse_important_combat_event(
        &build_line(
            "CHALLENGE_MODE_START",
            &["\"Augurs' Terrace\"", "2805", "557", "15"],
        ),
        &mut context,
    );

    let leave_event = parse_important_combat_event(
        &build_line("ZONE_CHANGED", &["2444", "\"Valdrakken\"", "0"]),
        &mut context,
    )
    .expect("outdoor zone change should parse");
    let end_trigger = extract_combat_trigger_event(&leave_event)
        .expect("vote-to-abandon / hearth must stop auto-record");
    assert_eq!(end_trigger.trigger_type, "end");
    assert_eq!(end_trigger.mode, "mythicPlus");
    assert_eq!(end_trigger.event_type, "CHALLENGE_MODE_END");
    assert!(
        !context.in_challenge_mode(),
        "leaving the instance ends the key session"
    );
}

#[test]
fn modern_zone_change_outdoor_also_emits_mythic_plus_end() {
    let mut context = ActivityContext::default();
    parse_important_combat_event(
        &build_line(
            "CHALLENGE_MODE_START",
            &["\"Augurs' Terrace\"", "2805", "557", "15"],
        ),
        &mut context,
    );

    let leave_event = parse_important_combat_event(
        &build_line("ZONE_CHANGE", &["2444", "\"Dornogal\"", "0"]),
        &mut context,
    )
    .expect("ZONE_CHANGE should parse");
    let end_trigger = extract_combat_trigger_event(&leave_event)
        .expect("modern ZONE_CHANGE to the open world must stop auto-record");
    assert_eq!(end_trigger.mode, "mythicPlus");
    assert_eq!(end_trigger.trigger_type, "end");
}

#[test]
fn map_change_during_key_does_not_emit_auto_record_stop() {
    let mut context = ActivityContext::default();
    parse_important_combat_event(
        &build_line(
            "CHALLENGE_MODE_START",
            &["\"Augurs' Terrace\"", "2805", "557", "15"],
        ),
        &mut context,
    );

    let map_event = parse_important_combat_event(
        &build_line(
            "MAP_CHANGE",
            &["2805", "\"Augurs' Terrace\"", "1", "0", "1", "0"],
        ),
        &mut context,
    )
    .expect("map change should parse as context");
    assert!(
        extract_combat_trigger_event(&map_event).is_none(),
        "MAP_CHANGE field 3 is a coordinate, not instance type"
    );
    assert!(context.in_challenge_mode());
}

#[test]
fn arena_match_lines_emit_pvp_start_and_end_triggers() {
    let mut context = ActivityContext::default();
    let start_event = parse_important_combat_event(
        &build_line("ARENA_MATCH_START", &["1505", "0", "3", "\"Coliseum\""]),
        &mut context,
    )
    .expect("arena start should parse");
    let start_trigger =
        extract_combat_trigger_event(&start_event).expect("arena start should trigger record");
    assert_eq!(start_trigger.trigger_type, "start");
    assert_eq!(start_trigger.mode, "pvp");

    let end_event = parse_important_combat_event(
        &build_line("ARENA_MATCH_END", &["1", "0", "0"]),
        &mut context,
    )
    .expect("arena end should parse");
    let end_trigger =
        extract_combat_trigger_event(&end_event).expect("arena end should trigger stop");
    assert_eq!(end_trigger.trigger_type, "end");
    assert_eq!(end_trigger.mode, "pvp");
}

#[test]
fn raid_encounter_lines_emit_start_and_end_triggers_outside_mythic_plus() {
    let mut context = ActivityContext::default();
    let start_event = parse_important_combat_event(
        &build_line("ENCOUNTER_START", &["3135", "\"Plexus Sentinel\"", "16"]),
        &mut context,
    )
    .expect("raid encounter start should parse");
    let start_trigger =
        extract_combat_trigger_event(&start_event).expect("raid pull should trigger record");
    assert_eq!(start_trigger.trigger_type, "start");
    assert_eq!(start_trigger.mode, "raid");

    let end_event = parse_important_combat_event(
        &build_line(
            "ENCOUNTER_END",
            &["3135", "\"Plexus Sentinel\"", "16", "20", "1"],
        ),
        &mut context,
    )
    .expect("raid encounter end should parse");
    let end_trigger =
        extract_combat_trigger_event(&end_event).expect("raid wipe or kill should trigger stop");
    assert_eq!(end_trigger.trigger_type, "end");
    assert_eq!(end_trigger.mode, "raid");
}

#[test]
fn dungeon_encounter_end_does_not_emit_raid_auto_record_stop() {
    let mut context = ActivityContext::default();
    parse_important_combat_event(
        &build_line(
            "CHALLENGE_MODE_START",
            &["\"Augurs' Terrace\"", "2805", "557", "15"],
        ),
        &mut context,
    );

    let encounter_end = parse_important_combat_event(
        &build_line(
            "ENCOUNTER_END",
            &["1", "\"Kystia Manaheart\"", "8", "5", "1"],
        ),
        &mut context,
    )
    .expect("dungeon encounter end should parse");
    assert!(
        extract_combat_trigger_event(&encounter_end).is_none(),
        "M+ boss kills must not stop recording as a raid"
    );
}

#[test]
fn abandoned_pvp_match_emits_end_when_log_rotates() {
    let mut accumulator = RecordingMetadataAccumulator::default();
    accumulator.consume_combat_log_line(
        &build_line("ARENA_MATCH_START", &["1505", "0", "3", "\"Coliseum\""]),
        0.0,
    );
    accumulator.begin_recording_session(1.0);

    let trigger = accumulator
        .take_abandoned_auto_session_end_trigger()
        .expect("open pvp match should emit an end trigger when the combat log is abandoned");
    assert_eq!(trigger.trigger_type, "end");
    assert_eq!(trigger.mode, "pvp");
    assert_eq!(trigger.event_type, "PVP_MATCH_COMPLETE");
    assert!(
        accumulator
            .take_abandoned_auto_session_end_trigger()
            .is_none(),
        "abandoned pvp end must be emitted only once"
    );
}

#[test]
fn raid_recording_does_not_emit_abandoned_end_when_log_rotates() {
    let mut accumulator = RecordingMetadataAccumulator::default();
    accumulator.consume_combat_log_line(
        &build_line("ENCOUNTER_START", &["3135", "\"Plexus Sentinel\"", "16"]),
        0.0,
    );
    accumulator.begin_recording_session(1.0);

    assert!(
        accumulator
            .take_abandoned_auto_session_end_trigger()
            .is_none(),
        "raid VODs must keep recording across combat log rotation"
    );
}

#[test]
fn floor_change_during_key_still_emits_abandoned_end() {
    let mut accumulator = RecordingMetadataAccumulator::default();
    accumulator.consume_combat_log_line(
        &build_line(
            "CHALLENGE_MODE_START",
            &["\"Augurs' Terrace\"", "2805", "557", "15"],
        ),
        0.0,
    );
    accumulator.begin_recording_session(1.0);
    accumulator.consume_combat_log_line(
        &build_line("ZONE_CHANGED", &["2805", "\"Augurs' Terrace\"", "8"]),
        30.0,
    );

    let trigger = accumulator
        .take_abandoned_auto_session_end_trigger()
        .expect("floor changes must leave the key open so log rotate can still stop it");
    assert_eq!(trigger.mode, "mythicPlus");
}

#[test]
fn outdoor_leave_does_not_need_abandoned_end() {
    let mut accumulator = RecordingMetadataAccumulator::default();
    accumulator.consume_combat_log_line(
        &build_line(
            "CHALLENGE_MODE_START",
            &["\"Augurs' Terrace\"", "2805", "557", "15"],
        ),
        0.0,
    );
    accumulator.begin_recording_session(1.0);
    accumulator.consume_combat_log_line(
        &build_line("ZONE_CHANGED", &["2444", "\"Valdrakken\"", "0"]),
        30.0,
    );

    assert!(
        accumulator
            .take_abandoned_auto_session_end_trigger()
            .is_none(),
        "vote-to-abandon already ends the key, so log rotate must not emit a second stop"
    );
}
