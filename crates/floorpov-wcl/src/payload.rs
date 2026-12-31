use std::io::{Cursor, Write};

use regex::Regex;
use serde::{Deserialize, Deserializer};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use crate::{ParserFight, UploadError};

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CollectFightsResponse {
    pub ok: bool,
    pub error: Option<String>,
    pub log_version: i64,
    pub game_version: i64,
    #[serde(deserialize_with = "deserialize_i64_from_bool_or_int")]
    pub mythic: i64,
    pub start_time: i64,
    pub end_time: i64,
    pub fights: Vec<ParserFight>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CollectMasterInfoResponse {
    pub ok: bool,
    pub error: Option<String>,
    #[serde(rename = "lastAssignedActorID")]
    pub last_assigned_actor_id: i64,
    pub actors_string: String,
    #[serde(rename = "lastAssignedAbilityID")]
    pub last_assigned_ability_id: i64,
    abilities_string: String,
    #[serde(rename = "lastAssignedTupleID")]
    pub last_assigned_tuple_id: i64,
    tuples_string: String,
    #[serde(rename = "lastAssignedPetID")]
    pub last_assigned_pet_id: i64,
    pets_string: String,
}

fn deserialize_i64_from_bool_or_int<'de, D>(deserializer: D) -> Result<i64, D::Error>
where
    D: Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    match value {
        serde_json::Value::Bool(boolean) => Ok(i64::from(boolean)),
        serde_json::Value::Number(number) => {
            if let Some(as_i64) = number.as_i64() {
                return Ok(as_i64);
            }
            Err(serde::de::Error::custom(
                "expected boolean or integer for numeric field",
            ))
        }
        _ => Err(serde::de::Error::custom(
            "expected boolean or integer value",
        )),
    }
}

fn make_zip_payload(content: &str) -> Result<Vec<u8>, UploadError> {
    let mut buffer = Cursor::new(Vec::<u8>::new());
    let mut zip = ZipWriter::new(&mut buffer);
    let options = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .compression_level(Some(6));
    zip.start_file("log.txt", options)?;
    zip.write_all(content.as_bytes())?;
    zip.finish()?;
    Ok(buffer.into_inner())
}

pub fn build_master_table_payload(
    master_info: &CollectMasterInfoResponse,
    log_version: i64,
    game_version: i64,
) -> Result<Vec<u8>, UploadError> {
    let mut parts = vec![format!("{log_version}|{game_version}|")];

    append_master_table_part(
        &mut parts,
        master_info.last_assigned_actor_id,
        &master_info.actors_string,
    );
    append_master_table_part(
        &mut parts,
        master_info.last_assigned_ability_id,
        &master_info.abilities_string,
    );
    append_master_table_part(
        &mut parts,
        master_info.last_assigned_tuple_id,
        &master_info.tuples_string,
    );
    append_master_table_part(
        &mut parts,
        master_info.last_assigned_pet_id,
        &master_info.pets_string,
    );

    make_zip_payload(&format!("{}\n", parts.join("\n")))
}

fn append_master_table_part(parts: &mut Vec<String>, id: i64, entries: &str) {
    parts.push(id.to_string());
    if !entries.is_empty() {
        parts.push(entries.trim_end_matches('\n').to_string());
    }
}

pub fn build_fights_payload(fights_data: &CollectFightsResponse) -> Result<Vec<u8>, UploadError> {
    let total_events: u64 = fights_data
        .fights
        .iter()
        .map(|fight| fight.event_count)
        .sum();
    let events_combined = fights_data
        .fights
        .iter()
        .map(|fight| fight.events_string.as_str())
        .collect::<String>();

    make_zip_payload(&format!(
        "{}|{}\n{}\n{}",
        fights_data.log_version, fights_data.game_version, total_events, events_combined
    ))
}

pub fn is_encounter_fight_candidate(fight: &ParserFight) -> bool {
    fight.events_string.contains("ENCOUNTER_START")
        || fight.encounter_id.unwrap_or(0) > 0
        || fight
            .encounter_name
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .is_some_and(|name| !name.eq_ignore_ascii_case("Unknown"))
        || fight.boss_percentage.is_some()
}

pub fn parse_start_date_from_filename(file_name: &str) -> Option<String> {
    let regex = Regex::new(r"WoWCombatLog-(\d{2})(\d{2})(\d{2})_").ok()?;
    let captures = regex.captures(file_name)?;

    let month = captures.get(1)?.as_str().parse::<u32>().ok()?;
    let day = captures.get(2)?.as_str().parse::<u32>().ok()?;
    let year_suffix = captures.get(3)?.as_str().parse::<u32>().ok()?;
    let year = 2000 + year_suffix;

    Some(format!("{month}/{day}/{year}"))
}

pub fn normalize_report_description(description: Option<&str>) -> String {
    description
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("")
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::Read;
    use zip::ZipArchive;

    fn uncompressed_log(bytes: Vec<u8>) -> String {
        let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
        assert_eq!(archive.len(), 1);
        let mut file = archive.by_name("log.txt").unwrap();
        assert_eq!(file.compression(), CompressionMethod::Deflated);
        let mut content = String::new();
        file.read_to_string(&mut content).unwrap();
        content
    }

    #[test]
    fn master_table_keeps_all_ids_and_trims_trailing_line_feeds() {
        let master = serde_json::from_value(json!({
            "ok": true,
            "lastAssignedActorID": 12, "actorsString": "actor A\nactor B\n\n",
            "lastAssignedAbilityID": 34, "abilitiesString": "",
            "lastAssignedTupleID": 56, "tuplesString": "tuple",
            "lastAssignedPetID": 78, "petsString": "pet\n",
        }))
        .unwrap();
        let bytes = build_master_table_payload(&master, 20, 1).unwrap();
        assert_eq!(
            uncompressed_log(bytes),
            "20|1|\n12\nactor A\nactor B\n34\n56\ntuple\n78\npet\n"
        );
    }

    #[test]
    fn fights_sum_event_counts_and_preserve_parser_newlines() {
        let mut data = json!({
            "ok": true, "logVersion": 20, "gameVersion": 1,
            "mythic": true, "startTime": 100, "endTime": 200,
            "fights": [
                {"eventCount": 2, "eventsString": "first\r\nsecond\n"},
                {"eventCount": 1, "eventsString": "last"}
            ]
        });
        let fights: CollectFightsResponse = serde_json::from_value(data.clone()).unwrap();
        assert_eq!(fights.mythic, 1);
        let bytes = build_fights_payload(&fights).unwrap();
        assert_eq!(uncompressed_log(bytes), "20|1\n3\nfirst\r\nsecond\nlast");

        data["mythic"] = json!(2);
        let fights: CollectFightsResponse = serde_json::from_value(data).unwrap();
        assert_eq!(fights.mythic, 2);
    }

    fn fight(
        events_string: &str,
        encounter_id: Option<i64>,
        encounter_name: Option<&str>,
        boss_percentage: Option<f64>,
    ) -> ParserFight {
        serde_json::from_value(serde_json::json!({
            "eventCount": 1,
            "eventsString": events_string,
            "bossPercentage": boss_percentage,
            "encounterId": encounter_id,
            "encounterName": encounter_name,
        }))
        .unwrap()
    }

    #[test]
    fn normalizes_optional_description() {
        assert_eq!(normalize_report_description(None), "");
        assert_eq!(
            normalize_report_description(Some("  raid night  ")),
            "raid night"
        );
        assert_eq!(normalize_report_description(Some("   ")), "");
    }

    #[test]
    fn parses_wow_log_start_date() {
        assert_eq!(
            parse_start_date_from_filename("WoWCombatLog-071726_123456.txt"),
            Some("7/17/2026".to_string())
        );
        assert_eq!(parse_start_date_from_filename("combat-log.txt"), None);
    }

    #[test]
    fn recognizes_encounter_fights() {
        assert!(is_encounter_fight_candidate(&fight(
            "ENCOUNTER_START",
            None,
            None,
            None
        )));
        assert!(is_encounter_fight_candidate(&fight(
            "events",
            Some(42),
            None,
            None
        )));
        assert!(is_encounter_fight_candidate(&fight(
            "events",
            None,
            Some("Boss"),
            None
        )));
        assert!(is_encounter_fight_candidate(&fight(
            "events",
            None,
            None,
            Some(50.0)
        )));
        assert!(!is_encounter_fight_candidate(&fight(
            "events",
            None,
            Some("Unknown"),
            None
        )));
    }
}
