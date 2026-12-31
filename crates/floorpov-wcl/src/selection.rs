use std::collections::HashMap;
use std::hash::{Hash, Hasher};

use chrono::{Datelike, NaiveDateTime, Utc};
use floorpov_combat_log::{extract_log_timestamp, extract_raw_event_type_from_line};

use crate::{ParserFight, WclActivity, WclActivityGroup};

#[derive(Default)]
pub struct ActivityScan {
    tracker: RawActivityTracker,
    // None means no lines yet. Some(None) means the first line had no activity.
    first_line_activity: Option<Option<usize>>,
    fights: Vec<ParserFight>,
    activity_by_fight: HashMap<String, usize>,
}

impl ActivityScan {
    /// Observe each raw line as it is read. Split batches before starts and after ends.
    pub fn observe_line(&mut self, line: &str) {
        let previous = self.tracker.active_activity_id();
        self.tracker.observe_line(line);
        if self.first_line_activity.is_none() {
            // An end marker on its own belongs to the activity it closes.
            self.first_line_activity = Some(self.tracker.active_activity_id().or(previous));
        }
    }

    /// Finish the observed batch, even when the parser returned no fights.
    pub fn record_batch(&mut self, fights: Vec<ParserFight>) {
        let Some(activity_id) = self.first_line_activity.take() else {
            return;
        };
        record_fight_activity(&fights, activity_id, &mut self.activity_by_fight);
        self.fights.extend(fights);
    }

    pub fn is_empty(&self) -> bool {
        self.fights.is_empty()
    }

    pub fn finish(self) -> (Vec<WclActivityGroup>, HashMap<String, Vec<String>>) {
        build_activity_groups(
            &self.fights,
            &self.tracker.finish(),
            &self.activity_by_fight,
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActivityKind {
    Raid,
    MythicPlus,
    Pvp,
    Other,
}

impl ActivityKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Raid => "raid",
            Self::MythicPlus => "mythicPlus",
            Self::Pvp => "pvp",
            Self::Other => "other",
        }
    }
}

#[derive(Debug)]
struct ActivityWindow {
    kind: ActivityKind,
    fights: Vec<ParserFight>,
    raw_activity: Option<RawActivity>,
}

#[derive(Debug, Clone)]
struct RawActivity {
    id: usize,
    kind: ActivityKind,
    title: Option<String>,
    status: String,
    difficulty: Option<i64>,
    key_level: Option<u32>,
    pvp_format: Option<String>,
    started_at: Option<i64>,
    ended_at: Option<i64>,
}

#[derive(Debug)]
struct OpenRawActivity {
    id: usize,
    kind: ActivityKind,
    title: Option<String>,
    difficulty: Option<i64>,
    key_level: Option<u32>,
    pvp_format: Option<String>,
    started_at: Option<i64>,
}

#[derive(Debug, Default)]
struct RawActivityTracker {
    activities: Vec<RawActivity>,
    open_activity: Option<OpenRawActivity>,
    next_activity_id: usize,
}

impl RawActivityTracker {
    fn observe_line(&mut self, line: &str) {
        let Some(event_type) = extract_raw_event_type_from_line(line) else {
            return;
        };
        let fields = raw_event_fields(line);
        let event_timestamp = event_timestamp_millis(line);

        match event_type {
            "CHALLENGE_MODE_START" => {
                self.close_open_activity("incomplete", event_timestamp);
                self.open_activity = Some(OpenRawActivity {
                    id: self.take_activity_id(),
                    kind: ActivityKind::MythicPlus,
                    title: fields.first().and_then(|value| non_empty(value)),
                    difficulty: None,
                    key_level: fields.get(3).and_then(|value| value.parse::<u32>().ok()),
                    pvp_format: None,
                    started_at: event_timestamp,
                });
            }
            "CHALLENGE_MODE_END" => {
                let status = if fields.get(1).is_some_and(|value| value == "1") {
                    "complete"
                } else {
                    "incomplete"
                };
                self.close_matching_activity(ActivityKind::MythicPlus, status, event_timestamp);
            }
            "ARENA_MATCH_START" | "PVP_MATCH_START" | "BATTLEGROUND_START" => {
                self.close_open_activity("incomplete", event_timestamp);
                self.open_activity = Some(OpenRawActivity {
                    id: self.take_activity_id(),
                    kind: ActivityKind::Pvp,
                    title: None,
                    difficulty: None,
                    key_level: None,
                    pvp_format: Some(
                        match event_type {
                            "ARENA_MATCH_START" => "Arena",
                            "BATTLEGROUND_START" => "Battleground",
                            _ => "PvP match",
                        }
                        .to_string(),
                    ),
                    started_at: event_timestamp,
                });
            }
            "ARENA_MATCH_END" | "PVP_MATCH_COMPLETE" | "BATTLEGROUND_END" => {
                self.close_matching_activity(ActivityKind::Pvp, "complete", event_timestamp);
            }
            "ENCOUNTER_START" => {
                if self.open_activity.as_ref().is_some_and(|activity| {
                    matches!(activity.kind, ActivityKind::MythicPlus | ActivityKind::Pvp)
                }) {
                    return;
                }
                self.close_open_activity("incomplete", event_timestamp);
                self.open_activity = Some(OpenRawActivity {
                    id: self.take_activity_id(),
                    kind: ActivityKind::Raid,
                    title: fields.get(1).and_then(|value| non_empty(value)),
                    difficulty: fields.get(2).and_then(|value| value.parse::<i64>().ok()),
                    key_level: None,
                    pvp_format: None,
                    started_at: event_timestamp,
                });
            }
            "ENCOUNTER_END" => {
                let status = if fields.get(4).is_some_and(|value| value == "1") {
                    "kill"
                } else {
                    "wipe"
                };
                self.close_matching_activity(ActivityKind::Raid, status, event_timestamp);
            }
            _ => {}
        }
    }

    fn finish(mut self) -> Vec<RawActivity> {
        if let Some(open_activity) = self.open_activity.take() {
            self.activities.push(RawActivity {
                id: open_activity.id,
                kind: open_activity.kind,
                title: open_activity.title,
                status: "incomplete".to_string(),
                difficulty: open_activity.difficulty,
                key_level: open_activity.key_level,
                pvp_format: open_activity.pvp_format,
                started_at: open_activity.started_at,
                ended_at: None,
            });
        }
        self.activities
    }

    fn active_activity_id(&self) -> Option<usize> {
        self.open_activity.as_ref().map(|activity| activity.id)
    }

    fn take_activity_id(&mut self) -> usize {
        let id = self.next_activity_id;
        self.next_activity_id += 1;
        id
    }

    fn close_matching_activity(&mut self, kind: ActivityKind, status: &str, ended_at: Option<i64>) {
        if self
            .open_activity
            .as_ref()
            .is_some_and(|activity| activity.kind == kind)
        {
            self.close_open_activity(status, ended_at);
        }
    }

    fn close_open_activity(&mut self, status: &str, ended_at: Option<i64>) {
        let Some(open_activity) = self.open_activity.take() else {
            return;
        };
        self.activities.push(RawActivity {
            id: open_activity.id,
            kind: open_activity.kind,
            title: open_activity.title,
            status: status.to_string(),
            difficulty: open_activity.difficulty,
            key_level: open_activity.key_level,
            pvp_format: open_activity.pvp_format,
            started_at: open_activity.started_at,
            ended_at,
        });
    }
}

pub fn starts_activity_boundary(line: &str) -> bool {
    extract_raw_event_type_from_line(line).is_some_and(|event_type| {
        matches!(
            event_type,
            "CHALLENGE_MODE_START"
                | "ENCOUNTER_START"
                | "ARENA_MATCH_START"
                | "PVP_MATCH_START"
                | "BATTLEGROUND_START"
        )
    })
}

pub fn ends_activity_boundary(line: &str) -> bool {
    extract_raw_event_type_from_line(line).is_some_and(|event_type| {
        matches!(
            event_type,
            "CHALLENGE_MODE_END"
                | "ENCOUNTER_END"
                | "ARENA_MATCH_END"
                | "PVP_MATCH_COMPLETE"
                | "BATTLEGROUND_END"
        )
    })
}

pub fn fight_selection_key(fight: &ParserFight) -> String {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    fight.event_count.hash(&mut hasher);
    fight.events_string.hash(&mut hasher);
    fight.start_time.hash(&mut hasher);
    fight.end_time.hash(&mut hasher);
    fight.encounter_id.hash(&mut hasher);
    fight.encounter_name.hash(&mut hasher);
    fight.enemy_npc_id.hash(&mut hasher);
    fight.enemy_id.hash(&mut hasher);
    fight.difficulty.hash(&mut hasher);
    fight.zone_id.hash(&mut hasher);
    format!("fight-{:016x}", hasher.finish())
}

fn record_fight_activity(
    fights: &[ParserFight],
    activity_id: Option<usize>,
    activity_by_fight: &mut HashMap<String, usize>,
) {
    let Some(activity_id) = activity_id else {
        return;
    };
    for fight in fights {
        activity_by_fight.insert(fight_selection_key(fight), activity_id);
    }
}

fn build_activity_groups(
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

fn build_activity_windows(
    fights: &[ParserFight],
    raw_activities: &[RawActivity],
    activity_by_fight: &HashMap<String, usize>,
) -> Vec<ActivityWindow> {
    let assignments = fights
        .iter()
        .map(|fight| {
            let activity_id = activity_by_fight.get(&fight_selection_key(fight))?;
            raw_activities
                .iter()
                .position(|activity| activity.id == *activity_id)
        })
        .collect::<Vec<_>>();
    let mut windows = Vec::new();
    for (activity_index, raw_activity) in raw_activities.iter().enumerate() {
        let activity_fights = fights
            .iter()
            .zip(&assignments)
            .filter(|(_, assigned_index)| **assigned_index == Some(activity_index))
            .map(|(fight, _)| fight.clone())
            .collect::<Vec<_>>();
        if !activity_fights.is_empty() {
            windows.push(ActivityWindow {
                kind: raw_activity.kind,
                fights: activity_fights,
                raw_activity: Some(raw_activity.clone()),
            });
        }
    }

    let unassigned_fights = fights
        .iter()
        .zip(assignments)
        .filter(|(_, assigned_index)| assigned_index.is_none())
        .map(|(fight, _)| fight.clone())
        .collect::<Vec<_>>();
    windows.extend(build_marker_activity_windows(&unassigned_fights));
    windows.sort_by_key(|window| {
        window
            .fights
            .iter()
            .filter_map(|fight| fight.start_time)
            .min()
            .unwrap_or(i64::MAX)
    });
    windows
}

fn build_marker_activity_windows(fights: &[ParserFight]) -> Vec<ActivityWindow> {
    let mut windows = Vec::new();
    let mut open_window: Option<ActivityWindow> = None;

    for fight in fights {
        let has_mythic_start = contains_event(fight, "CHALLENGE_MODE_START");
        let has_mythic_end = contains_event(fight, "CHALLENGE_MODE_END");
        let has_pvp_start = contains_any_event(
            fight,
            &["ARENA_MATCH_START", "PVP_MATCH_START", "BATTLEGROUND_START"],
        );
        let has_pvp_end = contains_any_event(
            fight,
            &["ARENA_MATCH_END", "PVP_MATCH_COMPLETE", "BATTLEGROUND_END"],
        );

        let starts_same_mode = open_window
            .as_ref()
            .is_some_and(|window| match window.kind {
                ActivityKind::MythicPlus => has_mythic_start,
                ActivityKind::Pvp => has_pvp_start,
                _ => false,
            });
        if starts_same_mode {
            windows.push(open_window.take().expect("open activity window"));
        }

        if let Some(window) = open_window.as_mut() {
            let closes = match window.kind {
                ActivityKind::MythicPlus => has_mythic_end,
                ActivityKind::Pvp => has_pvp_end,
                _ => false,
            };
            window.fights.push(fight.clone());
            if closes {
                windows.push(open_window.take().expect("open activity window"));
            }
            continue;
        }

        if has_mythic_start {
            let window = ActivityWindow {
                kind: ActivityKind::MythicPlus,
                fights: vec![fight.clone()],
                raw_activity: None,
            };
            if has_mythic_end {
                windows.push(window);
            } else {
                open_window = Some(window);
            }
            continue;
        }

        if has_pvp_start {
            let window = ActivityWindow {
                kind: ActivityKind::Pvp,
                fights: vec![fight.clone()],
                raw_activity: None,
            };
            if has_pvp_end {
                windows.push(window);
            } else {
                open_window = Some(window);
            }
            continue;
        }

        if is_raid_fight(fight) {
            windows.push(ActivityWindow {
                kind: ActivityKind::Raid,
                fights: vec![fight.clone()],
                raw_activity: None,
            });
        } else {
            windows.push(ActivityWindow {
                kind: ActivityKind::Other,
                fights: vec![fight.clone()],
                raw_activity: None,
            });
        }
    }

    if let Some(window) = open_window {
        windows.push(window);
    }

    windows
}

fn is_raid_fight(fight: &ParserFight) -> bool {
    contains_event(fight, "ENCOUNTER_START")
        || (fight.is_trash != Some(true)
            && fight.encounter_name.as_deref().is_some_and(|name| {
                !name.trim().is_empty() && !name.eq_ignore_ascii_case("Unknown")
            }))
}

fn fight_event_time_range(fight: &ParserFight) -> Option<(i64, i64)> {
    let mut timestamps = fight
        .events_string
        .lines()
        .filter_map(event_timestamp_millis);
    let start = timestamps.next()?;
    let end = timestamps.next_back().unwrap_or(start);
    Some((start, end))
}

fn event_timestamp_millis(line: &str) -> Option<i64> {
    let header = line.split(',').next()?.trim();
    let timestamp = extract_log_timestamp(header);
    let with_year_formats = ["%m/%d/%Y %H:%M:%S%.f", "%m/%d/%y %H:%M:%S%.f"];
    for format in with_year_formats {
        if let Ok(parsed) = NaiveDateTime::parse_from_str(&timestamp, format) {
            return Some(parsed.and_utc().timestamp_millis());
        }
    }

    let year = Utc::now().year();
    let timestamp_with_year = format!("{year}/{timestamp}");
    NaiveDateTime::parse_from_str(&timestamp_with_year, "%Y/%m/%d %H:%M:%S%.f")
        .ok()
        .map(|parsed| parsed.and_utc().timestamp_millis())
}

fn raw_event_fields(line: &str) -> Vec<String> {
    line.split(',')
        .skip(1)
        .map(|value| value.trim().trim_matches('"').to_string())
        .collect()
}

fn non_empty(value: &str) -> Option<String> {
    (!value.trim().is_empty()).then(|| value.trim().to_string())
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

fn contains_event(fight: &ParserFight, event: &str) -> bool {
    fight.events_string.contains(event)
}

fn contains_any_event(fight: &ParserFight, events: &[&str]) -> bool {
    events.iter().any(|event| contains_event(fight, event))
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::{
        build_activity_groups, fight_selection_key, record_fight_activity, ActivityKind,
        ActivityScan, RawActivityTracker,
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
            "7/17/2026 18:16:18.1282  ENCOUNTER_START,3071,\"Arcanotron Custos\",8,5,2811\n7/17/2026 18:19:19.9022  ENCOUNTER_END,3071,\"Arcanotron Custos\",8,5,1,181780",
            Some("Arcanotron Custos"),
            Some("Raid"),
            0,
            0,
        )];
        let mut fight_without_parser_times = fights[0].clone();
        fight_without_parser_times.start_time = None;
        fight_without_parser_times.end_time = None;

        let (groups, _) =
            build_activity_groups(&[fight_without_parser_times], &[], &HashMap::new());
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
        tracker.observe_line(
            "7/14/2026 21:55:00.0002  CHALLENGE_MODE_END,2805,0,0,0,0.000000,0.000000",
        );

        let (groups, _) = build_activity_groups(&fights, &tracker.finish(), &activity_by_fight);

        assert_eq!(groups[0].activities[0].status, "incomplete");
    }

    #[test]
    fn outdoor_zone_change_does_not_replace_the_raw_key_end() {
        let mut tracker = RawActivityTracker::default();
        tracker
            .observe_line("7/17/2026 18:16:18.128  CHALLENGE_MODE_START,Training Hall,2805,557,14");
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
}
