use super::*;

pub(super) fn build_activity_groups(
    fights: &[ParserFight],
    raw_activities: &[RawActivity],
    activity_by_fight: &HashMap<String, usize>,
) -> (Vec<WclActivityGroup>, HashMap<String, Vec<String>>) {
    let windows = build_activity_windows(fights, raw_activities, activity_by_fight);
    let mut groups = Vec::<WclActivityGroup>::new();
    let mut group_indexes = HashMap::<String, usize>::new();
    let mut activity_fight_keys = HashMap::<String, Vec<String>>::new();
    let mut occurrence_by_group = HashMap::<String, usize>::new();

    for (window_index, window) in windows.into_iter().enumerate() {
        let kind = window.kind;
        let group_key = group_key(&window);
        let group_index = if let Some(index) = group_indexes.get(&group_key) {
            *index
        } else {
            let index = groups.len();
            groups.push(WclActivityGroup {
                id: format!("group-{index}"),
                kind: kind.as_str().to_string(),
                title: group_title(&window),
                subtitle: group_subtitle(&window),
                activities: Vec::new(),
            });
            group_indexes.insert(group_key.clone(), index);
            index
        };

        let occurrence = occurrence_by_group.entry(group_key).or_insert(0);
        *occurrence += 1;
        let activity_id = format!("activity-{window_index}");
        let keys = window
            .fights
            .iter()
            .map(fight_selection_key)
            .collect::<Vec<_>>();
        let activity = build_activity(&window, &activity_id, *occurrence);
        activity_fight_keys.insert(activity_id, keys);
        groups[group_index].activities.push(activity);
    }

    (groups, activity_fight_keys)
}

fn build_activity(window: &ActivityWindow, activity_id: &str, occurrence: usize) -> WclActivity {
    let kind = window.kind;
    let fights = &window.fights;
    let event_time_range = fights.iter().filter_map(fight_event_time_range).fold(
        None,
        |range: Option<(i64, i64)>, (start, end)| {
            Some(match range {
                Some((current_start, current_end)) => {
                    (current_start.min(start), current_end.max(end))
                }
                None => (start, end),
            })
        },
    );
    let started_at = window
        .raw_activity
        .as_ref()
        .and_then(|activity| activity.started_at)
        .or_else(|| fights.iter().filter_map(|fight| fight.start_time).min())
        .or_else(|| event_time_range.map(|(start, _)| start));
    let ended_at = window
        .raw_activity
        .as_ref()
        .and_then(|activity| activity.ended_at)
        .or_else(|| fights.iter().filter_map(|fight| fight.end_time).max())
        .or_else(|| event_time_range.map(|(_, end)| end));
    let duration_ms = match (started_at, ended_at) {
        (Some(start), Some(end)) if end >= start => Some(end - start),
        _ => None,
    };
    let incomplete = !has_end_marker(kind, fights);
    let status = window.raw_activity.as_ref().map_or_else(
        || match kind {
            ActivityKind::Raid => raid_status(fights)
                .unwrap_or_else(|| if incomplete { "incomplete" } else { "unknown" }.to_string()),
            ActivityKind::MythicPlus | ActivityKind::Pvp => {
                if incomplete {
                    "incomplete".to_string()
                } else {
                    "complete".to_string()
                }
            }
            ActivityKind::Other => "unknown".to_string(),
        },
        |activity| activity.status.clone(),
    );

    let title = match kind {
        ActivityKind::Raid => format!("Pull {occurrence}"),
        ActivityKind::MythicPlus => format!("Run {occurrence}"),
        ActivityKind::Pvp => format!("Match {occurrence}"),
        ActivityKind::Other => format!("Fight {occurrence}"),
    };
    let subtitle = match kind {
        ActivityKind::Raid => fights
            .first()
            .and_then(|fight| fight.encounter_name.clone()),
        ActivityKind::MythicPlus => window
            .raw_activity
            .as_ref()
            .and_then(|activity| activity.key_level)
            .or_else(|| extract_key_level(fights))
            .map(|level| format!("Keystone +{level}")),
        ActivityKind::Pvp => fights.first().and_then(|fight| fight.zone_name.clone()),
        ActivityKind::Other => fights
            .first()
            .and_then(|fight| fight.encounter_name.clone()),
    };

    WclActivity {
        id: activity_id.to_string(),
        kind: kind.as_str().to_string(),
        title,
        subtitle,
        started_at,
        ended_at,
        duration_ms,
        status,
        difficulty: window
            .raw_activity
            .as_ref()
            .and_then(|activity| activity.difficulty)
            .or_else(|| fights.iter().find_map(|fight| fight.difficulty)),
        key_level: window
            .raw_activity
            .as_ref()
            .and_then(|activity| activity.key_level)
            .or_else(|| extract_key_level(fights)),
        fight_count: fights.len(),
    }
}
fn group_key(window: &ActivityWindow) -> String {
    let kind = window.kind;
    let fight = window.fights.first();
    if let Some(title) = window
        .raw_activity
        .as_ref()
        .and_then(|activity| activity.title.as_deref())
    {
        return format!(
            "{}:{title}:{}",
            kind.as_str(),
            window
                .raw_activity
                .as_ref()
                .and_then(|activity| activity.difficulty)
                .unwrap_or_default()
        );
    }
    let Some(fight) = fight else {
        return format!("{}:unknown", kind.as_str());
    };

    match kind {
        ActivityKind::Raid => format!(
            "raid:{}:{}:{}",
            fight.zone_id.unwrap_or_default(),
            fight.encounter_name.as_deref().unwrap_or("Unknown"),
            fight.difficulty.unwrap_or_default()
        ),
        ActivityKind::MythicPlus => format!(
            "mythicPlus:{}:{}",
            fight.zone_id.unwrap_or_default(),
            fight.zone_name.as_deref().unwrap_or("Unknown")
        ),
        ActivityKind::Pvp => format!(
            "pvp:{}:{}",
            fight.zone_id.unwrap_or_default(),
            fight.zone_name.as_deref().unwrap_or("Unknown")
        ),
        ActivityKind::Other => "other".to_string(),
    }
}

fn group_title(window: &ActivityWindow) -> String {
    if let Some(title) = window
        .raw_activity
        .as_ref()
        .and_then(|activity| activity.title.clone())
    {
        return title;
    }
    let kind = window.kind;
    let fight = window.fights.first();
    match kind {
        ActivityKind::Raid => fight
            .and_then(|fight| fight.encounter_name.clone())
            .unwrap_or_else(|| "Raid encounter".to_string()),
        ActivityKind::MythicPlus => fight
            .and_then(|fight| fight.zone_name.clone())
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| "Mythic+ dungeon".to_string()),
        ActivityKind::Pvp => fight
            .and_then(|fight| fight.zone_name.clone())
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| "PvP".to_string()),
        ActivityKind::Other => "Other fights".to_string(),
    }
}

fn group_subtitle(window: &ActivityWindow) -> Option<String> {
    let kind = window.kind;
    let fight = window.fights.first();
    match kind {
        ActivityKind::Raid => window
            .raw_activity
            .as_ref()
            .and_then(|activity| activity.difficulty)
            .or_else(|| fight.and_then(|fight| fight.difficulty))
            .map(difficulty_label),
        ActivityKind::MythicPlus => window
            .raw_activity
            .as_ref()
            .and_then(|activity| activity.key_level)
            .or_else(|| extract_key_level(&window.fights))
            .map(|level| format!("Keystone +{level}")),
        ActivityKind::Pvp => window
            .raw_activity
            .as_ref()
            .and_then(|activity| activity.pvp_format.clone())
            .or_else(|| pvp_format(&window.fights)),
        ActivityKind::Other => None,
    }
}

fn pvp_format(fights: &[ParserFight]) -> Option<String> {
    if fights
        .iter()
        .any(|fight| contains_event(fight, "ARENA_MATCH_START"))
    {
        return Some("Arena".to_string());
    }
    if fights
        .iter()
        .any(|fight| contains_event(fight, "BATTLEGROUND_START"))
    {
        return Some("Battleground".to_string());
    }
    if fights
        .iter()
        .any(|fight| contains_event(fight, "PVP_MATCH_START"))
    {
        return Some("PvP match".to_string());
    }
    None
}

fn difficulty_label(difficulty: i64) -> String {
    match difficulty {
        1 | 14 => "Normal".to_string(),
        2 | 15 => "Heroic".to_string(),
        7 | 17 => "Raid finder".to_string(),
        8 => "Mythic+".to_string(),
        16 | 23 => "Mythic".to_string(),
        233 => "Mythic flex".to_string(),
        _ => format!("Difficulty {difficulty}"),
    }
}

fn has_end_marker(kind: ActivityKind, fights: &[ParserFight]) -> bool {
    match kind {
        ActivityKind::Raid => fights
            .iter()
            .any(|fight| contains_event(fight, "ENCOUNTER_END")),
        ActivityKind::MythicPlus => fights
            .iter()
            .any(|fight| contains_event(fight, "CHALLENGE_MODE_END")),
        ActivityKind::Pvp => fights.iter().any(|fight| {
            contains_any_event(
                fight,
                &["ARENA_MATCH_END", "PVP_MATCH_COMPLETE", "BATTLEGROUND_END"],
            )
        }),
        ActivityKind::Other => true,
    }
}

fn raid_status(fights: &[ParserFight]) -> Option<String> {
    let end_line = fights
        .iter()
        .flat_map(|fight| fight.events_string.lines())
        .find(|line| line.contains("ENCOUNTER_END"))?;
    let success = end_line
        .split(',')
        .rev()
        .find_map(|value| value.trim().trim_matches('"').parse::<u8>().ok())?;
    Some(if success == 1 {
        "kill".to_string()
    } else {
        "wipe".to_string()
    })
}

fn extract_key_level(fights: &[ParserFight]) -> Option<u32> {
    fights
        .iter()
        .flat_map(|fight| fight.events_string.lines())
        .filter(|line| line.contains("CHALLENGE_MODE_START"))
        .flat_map(|line| line.split(','))
        .filter_map(|value| {
            value
                .trim()
                .trim_matches('"')
                .parse::<u32>()
                .ok()
                .filter(|level| (1..=40).contains(level))
        })
        .next_back()
}
