mod groups;
use groups::build_activity_groups;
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
fn contains_event(fight: &ParserFight, event: &str) -> bool {
    fight.events_string.contains(event)
}

fn contains_any_event(fight: &ParserFight, events: &[&str]) -> bool {
    events.iter().any(|event| contains_event(fight, event))
}

#[cfg(test)]
mod tests;
