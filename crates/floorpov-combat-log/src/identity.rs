use super::extract_event_type;

#[derive(Debug, Clone)]
pub struct CombatantInfoSnapshot {
    pub player_guid: String,
    pub spec_id: Option<u32>,
    pub class_name: Option<String>,
    pub spec_name: Option<String>,
}

#[derive(Debug, Clone)]
pub struct PlayerIdentity {
    pub guid: String,
    pub name: Option<String>,
}
pub(super) fn classify_unit_type(
    unit_flags: Option<&str>,
    unit_guid: Option<&str>,
) -> Option<&'static str> {
    if let Some(flags_value) = parse_combat_log_flags(unit_flags) {
        const TYPE_PLAYER: u32 = 0x0000_0400;
        const TYPE_NPC: u32 = 0x0000_0800;
        const TYPE_PET: u32 = 0x0000_1000;
        const TYPE_GUARDIAN: u32 = 0x0000_2000;
        const TYPE_OBJECT: u32 = 0x0000_4000;

        if flags_value & TYPE_PLAYER != 0 {
            return Some("PLAYER");
        }
        if flags_value & TYPE_PET != 0 {
            return Some("PET");
        }
        if flags_value & TYPE_GUARDIAN != 0 {
            return Some("GUARDIAN");
        }
        if flags_value & TYPE_NPC != 0 {
            return Some("NPC");
        }
        if flags_value & TYPE_OBJECT != 0 {
            return Some("OBJECT");
        }
    }

    let normalized_guid = normalize_name(unit_guid);
    if let Some(guid) = normalized_guid.as_deref() {
        if guid.starts_with("Player-") {
            return Some("PLAYER");
        }
        if guid.starts_with("Pet-") {
            return Some("PET");
        }
        if guid.starts_with("Creature-") || guid.starts_with("Vehicle-") {
            return Some("NPC");
        }
        if guid.starts_with("GameObject-") {
            return Some("OBJECT");
        }

        return Some("UNKNOWN");
    }

    None
}

fn parse_combat_log_flags(raw_flags: Option<&str>) -> Option<u32> {
    let value = raw_flags?.trim();
    if value.is_empty() || value == "nil" {
        return None;
    }

    let unquoted = value.trim_matches('"');
    if let Some(hex_value) = unquoted
        .strip_prefix("0x")
        .or_else(|| unquoted.strip_prefix("0X"))
    {
        return u32::from_str_radix(hex_value, 16).ok();
    }

    unquoted.parse::<u32>().ok()
}
pub(super) fn normalize_entity_name(name: Option<&str>, unit_kind: Option<&str>) -> Option<String> {
    let normalized_name = normalize_name(name)?;
    if unit_kind != Some("PLAYER") {
        return Some(normalized_name);
    }

    Some(trim_player_region_suffix(&normalized_name))
}

fn trim_player_region_suffix(name: &str) -> String {
    let Some((without_region, region)) = name.rsplit_once('-') else {
        return name.to_string();
    };

    if !without_region.contains('-') {
        return name.to_string();
    }

    if looks_like_region_code(region) {
        return without_region.to_string();
    }

    name.to_string()
}

fn looks_like_region_code(value: &str) -> bool {
    let length = value.len();
    if !(2..=4).contains(&length) {
        return false;
    }

    value
        .chars()
        .all(|character| character.is_ascii_uppercase())
}

pub fn normalize_name(name: Option<&str>) -> Option<String> {
    let value = name?.trim();
    if value.is_empty() || value == "nil" {
        return None;
    }

    let normalized = value.trim_matches('"').trim();
    if normalized.is_empty() {
        return None;
    }

    Some(normalized.to_string())
}

pub fn parse_player_identities_from_log_line(
    line: &str,
) -> Option<(Option<PlayerIdentity>, Option<PlayerIdentity>)> {
    let trimmed_line = line.trim();
    if trimmed_line.is_empty() {
        return None;
    }

    let mut fields = trimmed_line.split(',');
    let header = fields.next()?.trim();
    let event_type = extract_event_type(header)?;
    if event_type == "COMBATANT_INFO" {
        return None;
    }

    let remaining_fields = fields.map(str::trim).collect::<Vec<&str>>();
    if remaining_fields.is_empty() {
        return None;
    }

    let source_identity = parse_player_identity(
        remaining_fields.first().copied(),
        remaining_fields.get(1).copied(),
        remaining_fields.get(2).copied(),
    );
    let target_identity = parse_player_identity(
        remaining_fields.get(4).copied(),
        remaining_fields.get(5).copied(),
        remaining_fields.get(6).copied(),
    );

    if source_identity.is_none() && target_identity.is_none() {
        return None;
    }

    Some((source_identity, target_identity))
}

fn parse_player_identity(
    raw_guid: Option<&str>,
    raw_name: Option<&str>,
    raw_flags: Option<&str>,
) -> Option<PlayerIdentity> {
    let guid = normalize_name(raw_guid)?;
    if classify_unit_type(raw_flags, Some(guid.as_str())) != Some("PLAYER") {
        return None;
    }

    let name = normalize_entity_name(raw_name, Some("PLAYER"));
    Some(PlayerIdentity { guid, name })
}

pub fn parse_combatant_info_snapshot(line: &str) -> Option<CombatantInfoSnapshot> {
    let trimmed_line = line.trim();
    if trimmed_line.is_empty() {
        return None;
    }

    let mut fields = trimmed_line.split(',');
    let header = fields.next()?.trim();
    let event_type = extract_event_type(header)?;
    if event_type != "COMBATANT_INFO" {
        return None;
    }

    let remaining_fields = fields.map(str::trim).collect::<Vec<&str>>();
    let player_guid = normalize_name(remaining_fields.first().copied())?;
    let spec_id = extract_combatant_info_spec_id(&remaining_fields);
    let (class_name, spec_name) = spec_id
        .and_then(resolve_spec_details)
        .map(|(class_name, spec_name)| (Some(class_name.to_string()), Some(spec_name.to_string())))
        .unwrap_or((None, None));

    Some(CombatantInfoSnapshot {
        player_guid,
        spec_id,
        class_name,
        spec_name,
    })
}

fn extract_combatant_info_spec_id(fields: &[&str]) -> Option<u32> {
    const SPEC_INDEX_CANDIDATES: [usize; 2] = [23, 22];

    let indexed_spec = SPEC_INDEX_CANDIDATES.iter().find_map(|index| {
        let spec_id = parse_u32_field_value(fields.get(*index).copied())?;
        let next_field = fields
            .get(index.saturating_add(1))
            .map(|value| value.trim())
            .unwrap_or_default();
        if !next_field.is_empty() && !next_field.starts_with('(') && !next_field.starts_with('[') {
            return None;
        }

        Some(spec_id)
    });

    if indexed_spec.is_some() {
        return indexed_spec;
    }

    // COMBATANT_INFO payloads can shift between patches. The current spec id is
    // the numeric value immediately before the first list-like segment
    // (class talents or powers block), so use that as a resilient fallback.
    for index in 1..fields.len() {
        let current = fields[index].trim();
        if !current.starts_with('(') && !current.starts_with('[') {
            continue;
        }

        let previous = fields[index - 1].trim();
        if let Some(spec_id) = parse_u32_field_value(Some(previous)) {
            return Some(spec_id);
        }
    }

    None
}

fn parse_u32_field_value(value: Option<&str>) -> Option<u32> {
    let raw = value?.trim().trim_matches('"');
    if raw.is_empty() {
        return None;
    }

    if let Ok(parsed) = raw.parse::<u32>() {
        return Some(parsed);
    }

    let digit_prefix = raw
        .chars()
        .take_while(|character| character.is_ascii_digit())
        .collect::<String>();
    if digit_prefix.is_empty() {
        return None;
    }

    digit_prefix.parse::<u32>().ok()
}

fn resolve_spec_details(spec_id: u32) -> Option<(&'static str, &'static str)> {
    match spec_id {
        62 => Some(("Mage", "Arcane")),
        63 => Some(("Mage", "Fire")),
        64 => Some(("Mage", "Frost")),
        65 => Some(("Paladin", "Holy")),
        66 => Some(("Paladin", "Protection")),
        70 => Some(("Paladin", "Retribution")),
        71 => Some(("Warrior", "Arms")),
        72 => Some(("Warrior", "Fury")),
        73 => Some(("Warrior", "Protection")),
        102 => Some(("Druid", "Balance")),
        103 => Some(("Druid", "Feral")),
        104 => Some(("Druid", "Guardian")),
        105 => Some(("Druid", "Restoration")),
        250 => Some(("Death Knight", "Blood")),
        251 => Some(("Death Knight", "Frost")),
        252 => Some(("Death Knight", "Unholy")),
        253 => Some(("Hunter", "Beast Mastery")),
        254 => Some(("Hunter", "Marksmanship")),
        255 => Some(("Hunter", "Survival")),
        256 => Some(("Priest", "Discipline")),
        257 => Some(("Priest", "Holy")),
        258 => Some(("Priest", "Shadow")),
        259 => Some(("Rogue", "Assassination")),
        260 => Some(("Rogue", "Outlaw")),
        261 => Some(("Rogue", "Subtlety")),
        262 => Some(("Shaman", "Elemental")),
        263 => Some(("Shaman", "Enhancement")),
        264 => Some(("Shaman", "Restoration")),
        265 => Some(("Warlock", "Affliction")),
        266 => Some(("Warlock", "Demonology")),
        267 => Some(("Warlock", "Destruction")),
        268 => Some(("Monk", "Brewmaster")),
        269 => Some(("Monk", "Windwalker")),
        270 => Some(("Monk", "Mistweaver")),
        577 => Some(("Demon Hunter", "Havoc")),
        581 => Some(("Demon Hunter", "Vengeance")),
        1480 => Some(("Demon Hunter", "Devourer")),
        1467 => Some(("Evoker", "Devastation")),
        1468 => Some(("Evoker", "Preservation")),
        1473 => Some(("Evoker", "Augmentation")),
        _ => None,
    }
}
