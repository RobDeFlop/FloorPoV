//! Interpret complete WoW combat log lines. Use a separate activity context for each reader.

mod amount;
mod clock;
mod identity;
pub use amount::{parse_combat_amount_sample, CombatAmountKind, CombatAmountSample};
use identity::{classify_unit_type, normalize_entity_name};
pub use identity::{
    normalize_name, parse_combatant_info_snapshot, parse_player_identities_from_log_line,
    CombatantInfoSnapshot, PlayerIdentity,
};

pub use clock::{log_clock_diff_seconds, log_clock_origin_seconds, LogTimestamp};

const EVENT_ENCOUNTER_START: &str = "ENCOUNTER_START";
const EVENT_ENCOUNTER_END: &str = "ENCOUNTER_END";
#[derive(Debug, Clone)]
pub struct ImportantCombatEvent {
    effective_event_type: String,
    pub log_timestamp: Option<String>,
    pub event_type: String,
    pub source: Option<String>,
    pub target: Option<String>,
    pub target_kind: Option<String>,
    pub extra_spell_name: Option<String>,
    pub dest_guid: Option<String>,
    pub amount: Option<u64>,
    pub ability_name: Option<String>,
    pub zone_name: Option<String>,
    pub encounter_name: Option<String>,
    pub encounter_category: Option<String>,
    pub key_level: Option<u32>,
}

#[derive(Debug, Clone)]
pub struct CombatTrigger {
    pub trigger_type: &'static str,
    pub mode: &'static str,
    pub event_type: String,
    pub encounter_name: Option<String>,
    pub key_level: Option<u32>,
}

impl ImportantCombatEvent {
    pub fn is_challenge_start(&self) -> bool {
        self.effective_event_type == "CHALLENGE_MODE_START"
    }

    pub fn is_context_only(&self) -> bool {
        let event_type = self.effective_event_type.as_str();
        is_zone_context_event_type(event_type)
            || matches!(
                event_type,
                "CHALLENGE_MODE_START"
                    | "CHALLENGE_MODE_END"
                    | "ARENA_MATCH_START"
                    | "ARENA_MATCH_END"
                    | "PVP_MATCH_START"
                    | "PVP_MATCH_COMPLETE"
                    | "BATTLEGROUND_START"
                    | "BATTLEGROUND_END"
            )
    }
}

fn trigger_kind(event_type: &str) -> Option<(&'static str, &'static str, bool)> {
    match event_type {
        "CHALLENGE_MODE_START" => Some(("start", "mythicPlus", false)),
        "CHALLENGE_MODE_END" => Some(("end", "mythicPlus", false)),
        "ENCOUNTER_START" => Some(("start", "raid", true)),
        "ENCOUNTER_END" => Some(("end", "raid", true)),
        "ARENA_MATCH_START" | "PVP_MATCH_START" | "BATTLEGROUND_START" => {
            Some(("start", "pvp", false))
        }
        "ARENA_MATCH_END" | "PVP_MATCH_COMPLETE" | "BATTLEGROUND_END" => {
            Some(("end", "pvp", false))
        }
        _ => None,
    }
}

/// Check the header without advancing context. A zone change can end an open key.
pub fn may_trigger_activity(line: &str) -> bool {
    extract_raw_event_type_from_line(line)
        .is_some_and(|kind| trigger_kind(kind).is_some() || is_zone_context_event_type(kind))
}

pub fn extract_combat_trigger_event(event: &ImportantCombatEvent) -> Option<CombatTrigger> {
    let (trigger_type, mode, requires_raid_category) = trigger_kind(&event.effective_event_type)?;
    if requires_raid_category && event.encounter_category.as_deref() != Some("raid") {
        return None;
    }

    Some(CombatTrigger {
        trigger_type,
        mode,
        event_type: event.effective_event_type.clone(),
        encounter_name: event.encounter_name.clone(),
        key_level: event.key_level,
    })
}

pub fn parse_important_combat_event(
    line: &str,
    context: &mut ActivityContext,
) -> Option<ImportantCombatEvent> {
    let parsed_line = parse_log_line_fields(line)?;
    // Vote-to-abandon / hearth never writes CHALLENGE_MODE_END. An outdoor
    // ZONE_CHANGE is the combat-log signal that the key is over.
    let effective_event_type = remap_instance_leave_to_challenge_end(context, &parsed_line);

    update_activity_context(context, &effective_event_type, &parsed_line);

    if let Some(zone_name) = extract_zone_name(&parsed_line.raw_event_type, &parsed_line.fields) {
        // MAP_CHANGE/ZONE_CHANGED fire for dungeon floors (Augurs' Terrace inside Murder
        // Row). Keep the CHALLENGE_MODE_START dungeon name as the M+ zone.
        if parsed_line.raw_event_type == "CHALLENGE_MODE_START" || !context.in_challenge_mode() {
            context.current_zone = Some(zone_name);
        }
    }

    let (encounter_name, encounter_category) =
        resolve_encounter_state_for_event(context, &parsed_line);

    if is_guardian_target(parsed_line.target_kind.as_deref()) {
        return None;
    }

    if should_ignore_unconscious_death(&parsed_line) {
        return None;
    }

    if parsed_line.normalized_event_type == "UNIT_DIED"
        && parsed_line.target_kind.as_deref() != Some("PLAYER")
    {
        return None;
    }

    Some(ImportantCombatEvent {
        effective_event_type,
        log_timestamp: Some(parsed_line.log_timestamp),
        event_type: parsed_line.normalized_event_type,
        source: parsed_line.source,
        target: parsed_line.target,
        target_kind: parsed_line.target_kind,
        extra_spell_name: parsed_line.extra_spell_name,
        dest_guid: parsed_line.dest_guid,
        amount: None,
        ability_name: parsed_line.ability_name,
        zone_name: context.current_zone.clone(),
        encounter_name,
        encounter_category,
        key_level: context.current_key_level,
    })
}

fn resolve_encounter_state_for_event(
    context: &mut ActivityContext,
    parsed_line: &ParsedLogLine,
) -> (Option<String>, Option<String>) {
    let mut encounter_name = context.current_encounter.clone();
    let mut encounter_category = context.current_encounter_category.clone();

    match parsed_line.raw_event_type.as_str() {
        EVENT_ENCOUNTER_START => {
            if let Some(new_encounter_name) = extract_encounter_name(&parsed_line.fields) {
                context.current_encounter = Some(new_encounter_name.clone());
                encounter_name = Some(new_encounter_name);
            }
            let category = classify_encounter_category(context, &parsed_line.fields).to_string();
            context.current_encounter_category = Some(category.clone());
            encounter_category = Some(category);
            context.current_encounter_log_timestamp = Some(parsed_line.log_timestamp.clone());
        }
        EVENT_ENCOUNTER_END => {
            if let Some(finished_encounter_name) = extract_encounter_name(&parsed_line.fields) {
                encounter_name = Some(finished_encounter_name);
            }
            if encounter_category.is_none() {
                encounter_category =
                    Some(classify_encounter_category(context, &parsed_line.fields).to_string());
            }
            context.current_encounter = None;
            context.current_encounter_category = None;
            context.current_encounter_log_timestamp = None;
        }
        _ => {}
    }

    (encounter_name, encounter_category)
}

#[derive(Debug, Default)]
pub struct ActivityContext {
    current_zone: Option<String>,
    current_encounter: Option<String>,
    current_encounter_category: Option<String>,
    current_encounter_log_timestamp: Option<String>,
    current_key_level: Option<u32>,
    challenge_mode_start_log_timestamp: Option<String>,
    pvp_match_start_log_timestamp: Option<String>,
}

impl ActivityContext {
    pub fn zone_name(&self) -> Option<&str> {
        self.current_zone.as_deref()
    }

    pub fn encounter_name(&self) -> Option<&str> {
        self.current_encounter.as_deref()
    }

    pub fn encounter_category(&self) -> Option<&str> {
        self.current_encounter_category.as_deref()
    }

    pub fn encounter_log_timestamp(&self) -> Option<&str> {
        self.current_encounter_log_timestamp.as_deref()
    }

    pub fn activity_start_log_timestamp(&self) -> Option<&str> {
        self.encounter_log_timestamp()
            .or(self.challenge_mode_start_log_timestamp.as_deref())
            .or(self.pvp_match_start_log_timestamp.as_deref())
    }

    pub fn key_level(&self) -> Option<u32> {
        self.current_key_level
    }

    pub fn in_challenge_mode(&self) -> bool {
        self.challenge_mode_start_log_timestamp.is_some()
    }

    pub fn in_pvp_match(&self) -> bool {
        self.pvp_match_start_log_timestamp.is_some()
    }

    /// Close an abandoned key or match once. A raid can span multiple log files.
    pub fn take_abandoned_end(
        &mut self,
        latest_encounter_name: Option<&str>,
        key_level: Option<u32>,
    ) -> Option<CombatTrigger> {
        let (mode, event_type, key_level) = if self.in_challenge_mode() {
            self.end_challenge();
            ("mythicPlus", "CHALLENGE_MODE_END", key_level)
        } else if self.in_pvp_match() {
            self.pvp_match_start_log_timestamp = None;
            ("pvp", "PVP_MATCH_COMPLETE", None)
        } else {
            return None;
        };
        Some(CombatTrigger {
            trigger_type: "end",
            mode,
            event_type: event_type.to_string(),
            encounter_name: latest_encounter_name.map(str::to_owned),
            key_level,
        })
    }

    fn end_challenge(&mut self) {
        self.current_key_level = None;
        self.challenge_mode_start_log_timestamp = None;
    }
}

#[derive(Debug)]
struct ParsedLogLine {
    raw_event_type: String,
    normalized_event_type: String,
    log_timestamp: String,
    source: Option<String>,
    target: Option<String>,
    target_kind: Option<String>,
    extra_spell_name: Option<String>,
    dest_guid: Option<String>,
    ability_name: Option<String>,
    fields: Vec<String>,
}

fn parse_log_line_fields(line: &str) -> Option<ParsedLogLine> {
    let trimmed_line = line.trim();
    if trimmed_line.is_empty() {
        return None;
    }

    let mut fields = trimmed_line.split(',');
    let header = fields.next()?.trim();
    let raw_event_type = extract_event_type(header)?;
    let remaining_fields = fields
        .map(|value| value.trim().to_string())
        .collect::<Vec<String>>();
    let normalized_event_type = normalize_important_event_type(raw_event_type, &remaining_fields)?;

    let source_name = remaining_fields.get(1).map(|value| value.as_str());
    let source_guid = remaining_fields.first().map(|value| value.as_str());
    let source_flags = remaining_fields.get(2).map(|value| value.as_str());
    let dest_guid = remaining_fields.get(4).map(|value| value.as_str());
    let dest_name = remaining_fields.get(5).map(|value| value.as_str());
    let dest_flags = remaining_fields.get(6).map(|value| value.as_str());
    let source_kind = classify_unit_type(source_flags, source_guid).map(str::to_string);
    let target_kind = classify_unit_type(dest_flags, dest_guid).map(str::to_string);

    Some(ParsedLogLine {
        raw_event_type: raw_event_type.to_string(),
        normalized_event_type: normalized_event_type.to_string(),
        log_timestamp: extract_log_timestamp(header),
        source: normalize_entity_name(source_name, source_kind.as_deref()),
        target: normalize_entity_name(dest_name, target_kind.as_deref()),
        target_kind,
        extra_spell_name: None,
        dest_guid: normalize_name(dest_guid),
        ability_name: None,
        fields: remaining_fields,
    })
}
fn normalize_important_event_type(event_type: &str, fields: &[String]) -> Option<&'static str> {
    match event_type {
        "UNIT_DIED" | "UNIT_DESTROYED" => Some("UNIT_DIED"),
        "SPELL_CAST_SUCCESS" => classify_bloodlust_cast(fields),
        "ENCOUNTER_START" => Some("ENCOUNTER_START"),
        "ENCOUNTER_END" => Some("ENCOUNTER_END"),
        event_type if is_zone_context_event_type(event_type) => Some("ZONE_CONTEXT"),
        "CHALLENGE_MODE_START" | "CHALLENGE_MODE_END" => Some("CHALLENGE_CONTEXT"),
        "ARENA_MATCH_START" | "ARENA_MATCH_END" | "PVP_MATCH_START" | "PVP_MATCH_COMPLETE"
        | "BATTLEGROUND_START" | "BATTLEGROUND_END" => Some("PVP_CONTEXT"),
        _ => None,
    }
}

fn classify_bloodlust_cast(fields: &[String]) -> Option<&'static str> {
    let spell_id = extract_spell_id(fields)?;
    if is_bloodlust_spell_id(spell_id) {
        Some("BLOODLUST")
    } else {
        None
    }
}

fn extract_spell_id(fields: &[String]) -> Option<u32> {
    fields.get(8)?.trim_matches('"').parse().ok()
}

fn is_bloodlust_spell_id(spell_id: u32) -> bool {
    matches!(
        spell_id,
        2825 |     // Bloodlust
        32182 |    // Heroism
        80353 |    // Time Warp
        90355 |    // Ancient Hysteria
        160452 |   // Netherwinds
        264667 |   // Primal Rage
        272678 |   // Primal Rage (command pet)
        390386 |   // Fury of the Aspects
        178207 |   // Drums of Fury
        230935 |   // Drums of the Mountain
        256740 |   // Drums of the Maelstrom
        309658 |   // Drums of Deathly Ferocity
        381301 |   // Feral Hide Drums
        444257 // Thunderous Drums
    )
}

fn should_ignore_unconscious_death(parsed_line: &ParsedLogLine) -> bool {
    if parsed_line.normalized_event_type != "UNIT_DIED" {
        return false;
    }

    matches!(
        extract_unconscious_on_death(&parsed_line.fields),
        Some(true)
    )
}

fn extract_unconscious_on_death(fields: &[String]) -> Option<bool> {
    if fields.len() <= 8 {
        return None;
    }

    let extra_count = fields.len().saturating_sub(8);
    let candidate = match extra_count {
        1 => fields.get(8),
        2 => fields.get(9),
        _ => None,
    }?;

    parse_unconscious_flag(candidate)
}

fn parse_unconscious_flag(value: &str) -> Option<bool> {
    let trimmed = value.trim().trim_matches('"');
    if trimmed.is_empty() || trimmed == "nil" {
        return None;
    }

    match trimmed.to_ascii_lowercase().as_str() {
        "1" | "true" => Some(true),
        "0" | "false" => Some(false),
        _ => None,
    }
}

fn remap_instance_leave_to_challenge_end(
    context: &ActivityContext,
    parsed_line: &ParsedLogLine,
) -> String {
    if context.in_challenge_mode()
        && outdoor_zone_change_left_instance(&parsed_line.raw_event_type, &parsed_line.fields)
    {
        return "CHALLENGE_MODE_END".to_string();
    }

    parsed_line.raw_event_type.clone()
}

fn outdoor_zone_change_left_instance(raw_event_type: &str, fields: &[String]) -> bool {
    if !matches!(
        raw_event_type,
        "ZONE_CHANGE" | "ZONE_CHANGED" | "ZONE_CHANGE_NEW_AREA"
    ) {
        return false;
    }

    matches!(
        fields
            .get(2)
            .map(|value| value.trim().trim_matches('"'))
            .and_then(|value| value.parse::<i64>().ok()),
        Some(0)
    )
}

fn update_activity_context(
    context: &mut ActivityContext,
    raw_event_type: &str,
    parsed_line: &ParsedLogLine,
) {
    match raw_event_type {
        "CHALLENGE_MODE_START" => {
            context.current_key_level = extract_challenge_mode_key_level(&parsed_line.fields);
            context.challenge_mode_start_log_timestamp = Some(parsed_line.log_timestamp.clone());
        }
        "CHALLENGE_MODE_END" => context.end_challenge(),
        "ARENA_MATCH_START" | "PVP_MATCH_START" | "BATTLEGROUND_START" => {
            context.pvp_match_start_log_timestamp = Some(parsed_line.log_timestamp.clone());
        }
        "ARENA_MATCH_END" | "PVP_MATCH_COMPLETE" | "BATTLEGROUND_END" => {
            context.pvp_match_start_log_timestamp = None;
        }
        _ => {}
    }
}

fn extract_challenge_mode_key_level(fields: &[String]) -> Option<u32> {
    fields.iter().find_map(|value| {
        let trimmed = value.trim_matches('"');
        trimmed
            .parse::<u32>()
            .ok()
            .filter(|&level| level > 0 && level <= 40)
    })
}

fn classify_encounter_category(context: &ActivityContext, fields: &[String]) -> &'static str {
    if context.in_challenge_mode() {
        return "mythicPlus";
    }

    if context.in_pvp_match() {
        return "pvp";
    }

    if let Some(difficulty_id) = extract_encounter_difficulty_id(fields) {
        if is_raid_difficulty(difficulty_id) {
            return "raid";
        }
    }

    "unknown"
}

fn extract_encounter_difficulty_id(fields: &[String]) -> Option<u32> {
    fields
        .get(2)
        .and_then(|value| value.trim_matches('"').parse::<u32>().ok())
}

fn is_raid_difficulty(difficulty_id: u32) -> bool {
    matches!(difficulty_id, 3 | 4 | 5 | 6 | 14 | 15 | 16 | 17)
}

fn extract_encounter_name(fields: &[String]) -> Option<String> {
    normalize_name(fields.get(1).map(|value| value.as_str()))
}

fn extract_zone_name(raw_event_type: &str, fields: &[String]) -> Option<String> {
    if !is_zone_context_event_type(raw_event_type) {
        return None;
    }

    fields.iter().find_map(|value| {
        let normalized = normalize_name(Some(value.as_str()))?;
        if is_likely_zone_name(&normalized) {
            Some(normalized)
        } else {
            None
        }
    })
}

fn is_zone_context_event_type(raw_event_type: &str) -> bool {
    matches!(
        raw_event_type,
        "ZONE_CHANGE"
            | "ZONE_CHANGE_NEW_AREA"
            | "ZONE_CHANGED"
            | "ZONE_CHANGED_INDOORS"
            | "PLAYER_ENTERING_WORLD"
            | "MAP_CHANGE"
            | "CHALLENGE_MODE_START"
    )
}

fn is_likely_zone_name(value: &str) -> bool {
    if value.is_empty() {
        return false;
    }

    if value.chars().all(|character| character.is_ascii_digit()) {
        return false;
    }

    value.chars().any(|character| {
        character.is_alphabetic() || character == ' ' || character == '-' || character == '\''
    })
}
fn is_guardian_target(target_kind: Option<&str>) -> bool {
    matches!(target_kind, Some("GUARDIAN"))
}

fn extract_event_type(header: &str) -> Option<&str> {
    if let Some((_, event_type)) = header.rsplit_once("  ") {
        return Some(event_type.trim());
    }

    header.split_whitespace().last().map(str::trim)
}

/// Read the original header without applying local activity transitions.
pub fn extract_raw_event_type_from_line(line: &str) -> Option<&str> {
    let header = line.trim().split(',').next()?.trim();
    extract_event_type(header)
}

pub fn should_reset_player_roster_for_event(raw_event_type: &str) -> bool {
    matches!(
        raw_event_type,
        "ENCOUNTER_START"
            | "CHALLENGE_MODE_START"
            | "ARENA_MATCH_START"
            | "PVP_MATCH_START"
            | "BATTLEGROUND_START"
    )
}

pub fn extract_log_timestamp(header: &str) -> String {
    if let Some((timestamp, _)) = header.rsplit_once("  ") {
        return timestamp.trim().to_string();
    }

    header
        .split_whitespace()
        .take(2)
        .collect::<Vec<&str>>()
        .join(" ")
}
