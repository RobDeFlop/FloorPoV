use floorpov_combat_log::{
    extract_combat_trigger_event, extract_log_timestamp, extract_raw_event_type_from_line,
    log_clock_diff_seconds, log_clock_origin_seconds, may_trigger_activity,
    parse_combat_amount_sample, parse_combatant_info_snapshot, parse_important_combat_event,
    parse_player_identities_from_log_line, ActivityContext, CombatAmountKind, LogTimestamp,
};

const KEY: &str = "2/22 20:15:10.000  CHALLENGE_MODE_START,\"Training Hall\",2805,557,14";
const PULL: &str = "2/22 20:15:11.000  ENCOUNTER_START,1,\"Training Boss\",16";

#[test]
fn activity_headers_cover_trigger_aliases_and_remapped_key_ends() {
    for kind in [
        "ENCOUNTER_START",
        "ENCOUNTER_END",
        "CHALLENGE_MODE_START",
        "CHALLENGE_MODE_END",
        "ARENA_MATCH_START",
        "ARENA_MATCH_END",
        "PVP_MATCH_START",
        "PVP_MATCH_COMPLETE",
        "BATTLEGROUND_START",
        "BATTLEGROUND_END",
        "ZONE_CHANGE",
        "ZONE_CHANGED",
        "ZONE_CHANGE_NEW_AREA",
    ] {
        assert!(
            may_trigger_activity(&format!("2/22 20:15:12.000  {kind},1")),
            "{kind}"
        );
    }
    for kind in [
        "SPELL_DAMAGE",
        "UNIT_DIED",
        "COMBATANT_INFO",
        "SPELL_CAST_SUCCESS",
    ] {
        assert!(
            !may_trigger_activity(&format!("2/22 20:15:12.000  {kind},1")),
            "{kind}"
        );
    }
}

#[test]
fn readers_classify_the_same_pull_using_only_their_own_context() {
    let mut dungeon = ActivityContext::default();
    let mut raid = ActivityContext::default();
    let start = parse_important_combat_event(KEY, &mut dungeon).unwrap();
    assert!(start.is_challenge_start());
    assert_eq!(
        extract_combat_trigger_event(&start).unwrap().key_level,
        Some(14)
    );
    let boss = parse_important_combat_event(PULL, &mut dungeon).unwrap();
    assert_eq!(boss.encounter_category.as_deref(), Some("mythicPlus"));
    assert!(extract_combat_trigger_event(&boss).is_none());
    assert_eq!(
        dungeon.activity_start_log_timestamp(),
        Some("2/22 20:15:11.000")
    );

    let boss = parse_important_combat_event(PULL, &mut raid).unwrap();
    assert_eq!(extract_combat_trigger_event(&boss).unwrap().mode, "raid");
    assert!(raid.take_abandoned_end(None, None).is_none());
    let end = "2/22 20:15:12.000  ENCOUNTER_END,1,\"Training Boss\",16,20,1";
    let kill = parse_important_combat_event(end, &mut dungeon).unwrap();
    assert!(extract_combat_trigger_event(&kill).is_none());
    assert_eq!(dungeon.encounter_name(), None);
    assert_eq!(
        dungeon.activity_start_log_timestamp(),
        Some("2/22 20:15:10.000")
    );
    assert_eq!(raid.encounter_name(), Some("Training Boss"));
    let kill = parse_important_combat_event(end, &mut raid).unwrap();
    assert_eq!(
        extract_combat_trigger_event(&kill).unwrap().trigger_type,
        "end"
    );
}

#[test]
fn raw_headers_do_not_end_a_key_but_parsing_an_outdoor_leave_does() {
    let mut context = ActivityContext::default();
    parse_important_combat_event(KEY, &mut context);
    let floor = "2/22 20:15:11.000  ZONE_CHANGE,2805,\"Upper Hall\",8";
    let event = parse_important_combat_event(floor, &mut context).unwrap();
    assert!(event.is_context_only());
    assert!(extract_combat_trigger_event(&event).is_none());
    assert_eq!(context.zone_name(), Some("Training Hall"));

    let leave = "2/22 20:15:12.000  ZONE_CHANGE,2444,\"City\",0";
    assert_eq!(extract_raw_event_type_from_line(leave), Some("ZONE_CHANGE"));
    assert_eq!(
        extract_log_timestamp(leave.split(',').next().unwrap()),
        "2/22 20:15:12.000"
    );
    assert_eq!(context.key_level(), Some(14));
    let event = parse_important_combat_event(leave, &mut context).unwrap();
    let trigger = extract_combat_trigger_event(&event).unwrap();
    assert_eq!(trigger.event_type, "CHALLENGE_MODE_END");
    assert_eq!(context.zone_name(), Some("City"));
    assert!(!context.in_challenge_mode());
    assert!(context.take_abandoned_end(None, None).is_none());
}

#[test]
fn abandoned_activity_closes_once_and_clears_its_clock() {
    for (line, mode) in [
        (KEY, "mythicPlus"),
        ("2/22 20:15:10.000  ARENA_MATCH_START,1505", "pvp"),
    ] {
        let mut context = ActivityContext::default();
        parse_important_combat_event(line, &mut context);
        let end = context
            .take_abandoned_end(Some("Training Boss"), context.key_level())
            .unwrap();
        assert_eq!(end.mode, mode);
        assert_eq!(end.trigger_type, "end");
        assert_eq!(end.encounter_name.as_deref(), Some("Training Boss"));
        assert_eq!(context.activity_start_log_timestamp(), None);
        assert_eq!(context.key_level(), None);
        assert!(context.take_abandoned_end(None, None).is_none());
    }
}

#[test]
fn roster_and_damage_samples_do_not_require_a_display_event() {
    let info =
        parse_combatant_info_snapshot("2/22 20:15:10.000  COMBATANT_INFO,Player-1,63,[]").unwrap();
    assert_eq!(info.spec_name.as_deref(), Some("Fire"));
    let line = "2/22 20:15:11.000  SWING_DAMAGE,Creature-1,Boss,0x800,0,Player-1,Mage-Realm-US,0x400,0,1500";
    let (_, target) = parse_player_identities_from_log_line(line).unwrap();
    let target = target.unwrap();
    assert_eq!(target.guid, info.player_guid);
    assert_eq!(target.name.as_deref(), Some("Mage-Realm"));
    let sample = parse_combat_amount_sample(line).unwrap();
    assert_eq!(sample.dest_guid, target.guid);
    assert_eq!(sample.kind, CombatAmountKind::Damage);
    assert_eq!(sample.amount, 1500);
    assert!(parse_important_combat_event(line, &mut ActivityContext::default()).is_none());
}

#[test]
fn clock_offsets_wrap_in_both_directions_without_applying_exporter_timezones() {
    let before = LogTimestamp::parse("9/10/2026 23:59:59.000-3")
        .unwrap()
        .to_seconds_since_midnight();
    let after = LogTimestamp::parse("9/11/2026 00:00:01.500+00:00")
        .unwrap()
        .to_seconds_since_midnight();
    assert_eq!(log_clock_diff_seconds(before, after), 2.5);
    assert_eq!(log_clock_diff_seconds(after, before), -2.5);
    assert_eq!(log_clock_origin_seconds(after, 2.5), before);
    assert_eq!(log_clock_diff_seconds(0.0, 43_200.0), 43_200.0);
    assert_eq!(log_clock_diff_seconds(43_200.0, 0.0), -43_200.0);
    assert!(LogTimestamp::parse("invalid").is_none());
}
