use std::collections::HashMap;

use super::{
    build_activity_groups, fight_selection_key, record_fight_activity, ActivityKind, ActivityScan,
    RawActivityTracker,
};
use crate::ParserFight;

fn fight(
    events: &str,
    name: Option<&str>,
    zone: Option<&str>,
    start: i64,
    end: i64,
) -> ParserFight {
    ParserFight {
        event_count: 1,
        events_string: events.to_string(),
        boss_percentage: None,
        encounter_id: name.map(|_| 42),
        encounter_name: name.map(str::to_string),
        start_time: Some(start),
        end_time: Some(end),
        is_trash: Some(false),
        enemy_npc_id: None,
        enemy_id: None,
        difficulty: Some(16),
        zone_id: Some(1),
        zone_name: zone.map(str::to_string),
    }
}

#[test]
fn preserves_parser_fight_keys_and_serialized_scan_fields() {
    let parsed: ParserFight = serde_json::from_value(serde_json::json!({
        "eventCount": 2, "eventsString": "0,SPELL_DAMAGE", "bossPercentage": 50.0,
        "encounterId": 42, "encounterName": "Queen", "startTime": 100, "endTime": 200,
        "isTrash": false, "enemyNpcId": 19, "enemyId": 3, "difficulty": 16,
        "zoneId": 1, "zoneName": "Raid"
    }))
    .unwrap();
    let key = fight_selection_key(&parsed);
    // DefaultHasher is toolchain and platform dependent. This is the desktop fixture key.
    #[cfg(all(target_pointer_width = "64", target_endian = "little"))]
    assert_eq!(key, "fight-2eb4ecb0a99232da");
    let mut scan = ActivityScan::default();
    scan.observe_line("7/17/2026 18:16:18.128  ENCOUNTER_START,42,Queen,16,20,1");
    scan.observe_line("7/17/2026 18:16:21.128  ENCOUNTER_END,42,Queen,16,20,1");
    scan.record_batch(vec![parsed]);
    let (groups, keys) = scan.finish();
    assert_eq!(keys["activity-0"], [key]);
    assert_eq!(
        serde_json::to_value(groups).unwrap(),
        serde_json::json!([{
            "id": "group-0", "kind": "raid", "title": "Queen", "subtitle": "Mythic",
            "activities": [{
                "id": "activity-0", "kind": "raid", "title": "Pull 1", "subtitle": "Queen",
                "startedAt": 1_784_312_178_128_i64, "endedAt": 1_784_312_181_128_i64,
                "durationMs": 3000, "status": "kill", "difficulty": 16, "keyLevel": null,
                "fightCount": 1
            }]
        }])
    );
}

#[test]
fn keeps_batch_fights_with_their_run_or_match_across_raw_boundaries() {
    let mut scan = ActivityScan::default();
    let mut keys = Vec::new();
    for (index, event) in [
        "CHALLENGE_MODE_START,Training Hall,2805,557,14",
        "ENCOUNTER_START,42,Boss,8,5,2805",
        "ENCOUNTER_END,42,Boss,8,5,1",
        "CHALLENGE_MODE_END,2805,1,14",
        "ARENA_MATCH_START,1",
        "ARENA_MATCH_END,1",
        "CHALLENGE_MODE_START,Training Hall,2805,557,15",
    ]
    .iter()
    .enumerate()
    {
        let line = format!("7/17/2026 18:16:0{index}.000  {event}");
        assert!(super::starts_activity_boundary(&line) || super::ends_activity_boundary(&line));
        let start = index as i64 * 100;
        let parsed = fight("0,SPELL_DAMAGE", None, None, start, start + 50);
        keys.push(fight_selection_key(&parsed));
        scan.observe_line(&line);
        scan.record_batch(vec![parsed]);
    }
    let (groups, membership) = scan.finish();
    assert_eq!(groups.len(), 2);
    assert_eq!(groups[0].kind, "mythicPlus");
    assert_eq!(groups[0].activities[0].id, "activity-0");
    assert_eq!(groups[0].activities[0].status, "complete");
    assert_eq!(groups[0].activities[1].id, "activity-2");
    assert_eq!(groups[0].activities[1].status, "incomplete");
    assert_eq!(groups[1].kind, "pvp");
    assert_eq!(groups[1].subtitle.as_deref(), Some("Arena"));
    assert_eq!(groups[1].activities[0].id, "activity-1");
    assert_eq!(groups[1].activities[0].status, "complete");
    assert_eq!(membership["activity-0"], keys[..4]);
    assert_eq!(membership["activity-1"], keys[4..6]);
    assert_eq!(membership["activity-2"], keys[6..]);
}

#[test]
fn an_empty_parser_result_does_not_assign_the_next_batch_to_a_closed_activity() {
    let mut scan = ActivityScan::default();
    scan.observe_line("7/17/2026 18:16:18.128  ENCOUNTER_START,42,Queen,16,20,1");
    scan.observe_line("7/17/2026 18:16:21.128  ENCOUNTER_END,42,Queen,16,20,1");
    scan.record_batch(vec![]);
    scan.observe_line("7/17/2026 18:16:22.128  SPELL_DAMAGE,1");
    scan.record_batch(vec![fight("0,SPELL_DAMAGE", None, None, 100, 200)]);
    let (groups, _) = scan.finish();
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].kind, "other");
}

#[test]
fn groups_whole_mythic_run_and_repeated_raid_pulls() {
    let fights = vec![
        fight(
            "CHALLENGE_MODE_START,1,14",
            None,
            Some("The Dawning Halls"),
            0,
            100,
        ),
        fight(
            "ENCOUNTER_START",
            Some("Boss One"),
            Some("The Dawning Halls"),
            100,
            200,
        ),
        fight(
            "CHALLENGE_MODE_END",
            None,
            Some("The Dawning Halls"),
            200,
            300,
        ),
        fight(
            "ENCOUNTER_START\nENCOUNTER_END,1",
            Some("Queen"),
            Some("Raid"),
            400,
            500,
        ),
        fight(
            "ENCOUNTER_START\nENCOUNTER_END,0",
            Some("Queen"),
            Some("Raid"),
            600,
            700,
        ),
    ];

    let (groups, keys) = build_activity_groups(&fights, &[], &HashMap::new());

    assert_eq!(groups.len(), 2);
    assert_eq!(groups[0].kind, "mythicPlus");
    assert_eq!(groups[0].activities.len(), 1);
    assert_eq!(groups[0].activities[0].key_level, Some(14));
    assert_eq!(groups[0].subtitle.as_deref(), Some("Keystone +14"));
    assert_eq!(groups[1].kind, "raid");
    assert_eq!(groups[1].activities.len(), 2);
    assert_eq!(groups[1].activities[0].status, "kill");
    assert_eq!(groups[1].activities[1].status, "wipe");
    assert_eq!(keys.len(), 3);
    assert_eq!(
        keys["activity-0"],
        fights[..3]
            .iter()
            .map(fight_selection_key)
            .collect::<Vec<_>>()
    );
    assert_eq!(keys["activity-1"], [fight_selection_key(&fights[3])]);
    assert_eq!(keys["activity-2"], [fight_selection_key(&fights[4])]);
}

#[test]
fn uses_readable_activity_and_difficulty_labels() {
    let mut raid_fight = fight(
        "ENCOUNTER_START,3071,\"Arcanotron Custos\",233,5,2811\nENCOUNTER_END,3071,\"Arcanotron Custos\",233,5,1",
        Some("Arcanotron Custos"),
        Some("Raid"),
        0,
        100,
    );
    raid_fight.difficulty = Some(233);

    let (groups, _) = build_activity_groups(&[raid_fight], &[], &HashMap::new());

    assert_eq!(groups[0].kind, "raid");
    assert_eq!(groups[0].subtitle.as_deref(), Some("Mythic flex"));
}

#[test]
fn derives_pull_times_from_combat_log_events_when_parser_times_are_missing() {
    let fights = [fight(
        "7/17/2026 18:16:18.1282  ENCOUNTER_START,3071,\"Arcanotron Custos\",8,5,2811\n\
         7/17/2026 18:19:19.9022  ENCOUNTER_END,3071,\"Arcanotron Custos\",8,5,1,181780",
        Some("Arcanotron Custos"),
        Some("Raid"),
        0,
        0,
    )];
    let mut fight_without_parser_times = fights[0].clone();
    fight_without_parser_times.start_time = None;
    fight_without_parser_times.end_time = None;

    let (groups, _) = build_activity_groups(&[fight_without_parser_times], &[], &HashMap::new());
    let activity = &groups[0].activities[0];

    assert_eq!(activity.started_at, Some(1_784_312_178_128));
    assert_eq!(activity.duration_ms, Some(181_774));
}

#[test]
fn derives_encounter_times_from_boundary_lines_when_parser_data_has_none() {
    let start_line =
        "7/17/2026 18:16:18.1282  ENCOUNTER_START,3071,\"Arcanotron Custos\",233,5,2811";
    let end_line = "7/17/2026 18:19:19.9022  ENCOUNTER_END,3071,\"Arcanotron Custos\",233,5,1";
    let mut tracker = RawActivityTracker::default();
    tracker.observe_line(start_line);

    let mut encounter_fight = fight(
        "0,SPELL_DAMAGE",
        Some("Arcanotron Custos"),
        Some("Raid"),
        0,
        0,
    );
    encounter_fight.start_time = None;
    encounter_fight.end_time = None;
    let mut activity_by_fight = HashMap::new();
    record_fight_activity(
        &[encounter_fight.clone()],
        tracker.active_activity_id(),
        &mut activity_by_fight,
    );
    tracker.observe_line(end_line);

    let (groups, _) =
        build_activity_groups(&[encounter_fight], &tracker.finish(), &activity_by_fight);
    let activity = &groups[0].activities[0];

    assert_eq!(activity.started_at, Some(1_784_312_178_128));
    assert_eq!(activity.ended_at, Some(1_784_312_359_902));
    assert_eq!(activity.duration_ms, Some(181_774));
}

#[test]
fn marks_open_activity_incomplete_at_end_of_file() {
    let fights = vec![fight(
        "PVP_MATCH_START",
        None,
        Some("Warsong Gulch"),
        0,
        100,
    )];

    let (groups, _) = build_activity_groups(&fights, &[], &HashMap::new());

    assert_eq!(groups[0].kind, "pvp");
    assert_eq!(groups[0].subtitle.as_deref(), Some("PvP match"));
    assert_eq!(groups[0].activities[0].status, "incomplete");
}

#[test]
fn classifies_wcl_encoded_fight_from_raw_mythic_plus_batch_context() {
    let mut tracker = RawActivityTracker::default();
    tracker.observe_line(
        "7/14/2026 21:46:23.8302  CHALLENGE_MODE_START,\"Windrunner Spire\",2805,557,10,[148,9,10]",
    );
    let fights = vec![fight(
        "0,SPELL_DAMAGE,Player-1,Creature-1,123",
        None,
        None,
        100,
        200,
    )];
    let mut activity_by_fight = HashMap::new();
    record_fight_activity(
        &fights,
        tracker.active_activity_id(),
        &mut activity_by_fight,
    );
    tracker.observe_line("7/14/2026 22:05:00.0002  CHALLENGE_MODE_END,2805,1,10,1116000,0,0");

    let (groups, _) = build_activity_groups(&fights, &tracker.finish(), &activity_by_fight);

    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].kind, "mythicPlus");
    assert_eq!(groups[0].title, "Windrunner Spire");
    assert_eq!(groups[0].subtitle.as_deref(), Some("Keystone +10"));
}

#[test]
fn marks_failed_mythic_run_incomplete() {
    let mut tracker = RawActivityTracker::default();
    tracker.observe_line(
        "7/14/2026 21:46:23.8302  CHALLENGE_MODE_START,\"Windrunner Spire\",2805,557,10,[148,9,10]",
    );
    let fights = vec![fight("0,SPELL_DAMAGE", None, None, 100, 200)];
    let mut activity_by_fight = HashMap::new();
    record_fight_activity(
        &fights,
        tracker.active_activity_id(),
        &mut activity_by_fight,
    );
    tracker
        .observe_line("7/14/2026 21:55:00.0002  CHALLENGE_MODE_END,2805,0,0,0,0.000000,0.000000");

    let (groups, _) = build_activity_groups(&fights, &tracker.finish(), &activity_by_fight);

    assert_eq!(groups[0].activities[0].status, "incomplete");
}

#[test]
fn outdoor_zone_change_does_not_replace_the_raw_key_end() {
    let mut tracker = RawActivityTracker::default();
    tracker.observe_line("7/17/2026 18:16:18.128  CHALLENGE_MODE_START,Training Hall,2805,557,14");
    let leave = "7/17/2026 18:16:20.000  ZONE_CHANGE,2444,City,0";
    assert!(!super::ends_activity_boundary(leave));
    tracker.observe_line(leave);
    assert!(tracker.active_activity_id().is_some());
    tracker.observe_line("7/17/2026 18:16:21.128  CHALLENGE_MODE_END,2805,1,14");
    let activities = tracker.finish();
    assert_eq!(activities.len(), 1);
    assert_eq!(activities[0].status, "complete");
    assert_eq!(activities[0].started_at, Some(1_784_312_178_128));
    assert_eq!(activities[0].ended_at, Some(1_784_312_181_128));
}

#[test]
fn keeps_dungeon_encounters_inside_the_mythic_plus_run() {
    let mut tracker = RawActivityTracker::default();
    for line in [
        "7/17/2026 18:12:00.8102  CHALLENGE_MODE_END,2811,0,0,0,0.000000,0.000000",
        "7/17/2026 18:12:01.1042  CHALLENGE_MODE_START,\"Magisters' Terrace\",2811,558,20,[10,9,147]",
        "7/17/2026 18:16:18.1282  ENCOUNTER_START,3071,\"Arcanotron Custos\",8,5,2811",
        "7/17/2026 18:19:19.9022  ENCOUNTER_END,3071,\"Arcanotron Custos\",8,5,1,181780",
        "7/17/2026 18:37:39.4782  CHALLENGE_MODE_END,2811,1,20,1529712,494.380310,3982.610596",
    ] {
        tracker.observe_line(line);
    }

    let activities = tracker.finish();

    assert_eq!(activities.len(), 1);
    assert_eq!(activities[0].kind, ActivityKind::MythicPlus);
    assert_eq!(activities[0].status, "complete");
}
