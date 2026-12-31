//! Convert parsed combat log data to desktop event payloads.

use floorpov_combat_log::{
    parse_important_combat_event, ActivityContext, CombatTrigger, ImportantCombatEvent,
};

use super::{CombatEvent, CombatTriggerEvent, ParsedCombatEvent};

impl From<CombatTrigger> for CombatTriggerEvent {
    fn from(trigger: CombatTrigger) -> Self {
        Self {
            trigger_type: trigger.trigger_type.to_owned(),
            mode: trigger.mode.to_owned(),
            event_type: trigger.event_type,
            encounter_name: trigger.encounter_name,
            key_level: trigger.key_level,
        }
    }
}

impl CombatEvent {
    pub(crate) fn from_parsed(
        event: ImportantCombatEvent,
        recording_elapsed_seconds: Option<f64>,
    ) -> Option<Self> {
        let timestamp = recording_elapsed_seconds?;
        match event.event_type.as_str() {
            "UNIT_DIED" | "BLOODLUST" | "ENCOUNTER_START" | "ENCOUNTER_END" => {
                let name = matches!(
                    event.event_type.as_str(),
                    "ENCOUNTER_START" | "ENCOUNTER_END"
                )
                .then_some(event.encounter_name)
                .flatten();
                Some(Self {
                    timestamp,
                    event_type: event.event_type,
                    source: event.source,
                    target: event.target,
                    extra_spell_name: event.extra_spell_name,
                    amount: event.amount,
                    ability_name: event.ability_name,
                    name,
                })
            }
            _ => None,
        }
    }
}

pub(crate) fn parse_important_log_line(
    line: &str,
    line_number: u64,
    context: &mut ActivityContext,
) -> Option<ParsedCombatEvent> {
    let parsed_event = parse_important_combat_event(line, context)?;

    if parsed_event.is_context_only() {
        return None;
    }

    Some(ParsedCombatEvent {
        line_number,
        log_timestamp: parsed_event.log_timestamp.unwrap_or_default(),
        event_type: parsed_event.event_type,
        source: parsed_event.source,
        target: parsed_event.target,
        target_kind: parsed_event.target_kind,
        ability_name: parsed_event.ability_name,
        zone_name: parsed_event.zone_name,
        encounter_name: parsed_event.encounter_name,
        encounter_category: parsed_event.encounter_category,
        key_level: parsed_event.key_level,
    })
}
