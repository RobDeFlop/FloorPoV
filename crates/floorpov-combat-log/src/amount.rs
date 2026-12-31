use super::{classify_unit_type, extract_event_type, is_guardian_target, normalize_name};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CombatAmountKind {
    Damage,
    Heal,
}

#[derive(Debug, Clone)]
pub struct CombatAmountSample {
    pub dest_guid: String,
    pub amount: u64,
    pub kind: CombatAmountKind,
}
pub fn parse_combat_amount_sample(line: &str) -> Option<CombatAmountSample> {
    let trimmed_line = line.trim();
    if trimmed_line.is_empty() {
        return None;
    }

    let mut fields = trimmed_line.split(',');
    let header = fields.next()?.trim();
    let raw_event_type = extract_event_type(header)?;
    let remaining_fields = fields.map(|value| value.trim()).collect::<Vec<&str>>();

    let (kind, amount_index) = amount_field_layout(raw_event_type)?;
    let amount = parse_combat_amount_field(remaining_fields.get(amount_index).copied())?;
    if amount == 0 {
        return None;
    }

    let dest_guid = normalize_name(remaining_fields.get(4).copied())?;
    let dest_flags = remaining_fields.get(6).copied();
    let target_kind = classify_unit_type(dest_flags, Some(dest_guid.as_str())).map(str::to_string);
    if is_guardian_target(target_kind.as_deref()) {
        return None;
    }

    Some(CombatAmountSample {
        dest_guid,
        amount,
        kind,
    })
}

fn amount_field_layout(raw_event_type: &str) -> Option<(CombatAmountKind, usize)> {
    match raw_event_type {
        "SPELL_DAMAGE"
        | "SPELL_PERIODIC_DAMAGE"
        | "RANGE_DAMAGE"
        | "DAMAGE_SHIELD"
        | "DAMAGE_SPLIT" => Some((CombatAmountKind::Damage, 11)),
        "SWING_DAMAGE" | "SWING_DAMAGE_LANDED" => Some((CombatAmountKind::Damage, 8)),
        "ENVIRONMENTAL_DAMAGE" => Some((CombatAmountKind::Damage, 9)),
        "SPELL_HEAL" | "SPELL_PERIODIC_HEAL" => Some((CombatAmountKind::Heal, 11)),
        _ => None,
    }
}

fn parse_combat_amount_field(value: Option<&str>) -> Option<u64> {
    let raw = value?.trim().trim_matches('"');
    if raw.is_empty() || raw == "nil" {
        return None;
    }

    if let Ok(amount) = raw.parse::<u64>() {
        return Some(amount);
    }

    raw.parse::<f64>()
        .ok()
        .filter(|amount| amount.is_finite() && *amount >= 0.0)
        .map(|amount| amount as u64)
}
