use serde::de::Deserializer;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Instant;

use crate::wcl_upload::parser::ParserBridge;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StartWclUploadRequest {
    pub log_file_path: String,
    pub scan_id: Option<String>,
    #[serde(default)]
    pub selected_activity_ids: Vec<String>,
    pub description: Option<String>,
    pub region: u8,
    pub visibility: u8,
    pub guild_id: Option<u32>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StartWclLiveUploadRequest {
    pub wow_folder: String,
    #[serde(default)]
    pub include_existing_contents: bool,
    pub description: Option<String>,
    pub region: u8,
    pub visibility: u8,
    pub guild_id: Option<u32>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WclGuild {
    pub id: u32,
    pub name: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FetchWclGuildsResponse {
    pub email: String,
    pub guilds: Vec<WclGuild>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WclAuthStatusRequest {
    pub email: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum WclAuthState {
    SignedOut,
    Authenticated,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WclAuthStatus {
    pub status: WclAuthState,
    pub authenticated_email: Option<String>,
    pub user_name: Option<String>,
    pub saved_email: Option<String>,
    pub has_any_saved_credentials: bool,
    pub has_saved_credentials_for_email: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WclLoginRequest {
    pub email: String,
    pub password: Option<String>,
    pub use_saved_login: Option<bool>,
    pub remember_login: Option<bool>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StartWclUploadResponse {
    pub report_url: String,
    pub report_code: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StartWclLiveUploadResponse {
    pub report_url: Option<String>,
    pub report_code: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WclLiveUploadState {
    pub is_running: bool,
    pub report_url: Option<String>,
    pub report_code: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WclLogScanProgressEvent {
    pub message: String,
    pub processed_bytes: u64,
    pub total_bytes: u64,
    pub percent: u8,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WclActivityGroup {
    pub id: String,
    pub kind: String,
    pub title: String,
    pub subtitle: Option<String>,
    pub activities: Vec<WclActivity>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WclActivity {
    pub id: String,
    pub kind: String,
    pub title: String,
    pub subtitle: Option<String>,
    pub started_at: Option<i64>,
    pub ended_at: Option<i64>,
    pub duration_ms: Option<i64>,
    pub status: String,
    pub difficulty: Option<i64>,
    pub key_level: Option<u32>,
    pub fight_count: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WclLogScanResponse {
    pub scan_id: String,
    pub file_name: String,
    pub file_size_bytes: u64,
    pub modified_at_ms: u64,
    pub groups: Vec<WclActivityGroup>,
}

#[derive(Debug, Clone)]
pub(crate) struct WclScanSession {
    pub(crate) response: WclLogScanResponse,
    pub(crate) canonical_path: String,
    pub(crate) activity_fight_keys: HashMap<String, Vec<String>>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WclUploadProgressEvent {
    pub step: String,
    pub message: String,
    pub percent: u8,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WclUploadErrorEvent {
    pub message: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WclUploadCompleteEvent {
    pub report_url: String,
    pub report_code: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WclLiveUploadCompleteEvent {
    pub report_url: Option<String>,
    pub report_code: Option<String>,
}

pub(crate) struct ActiveUpload {
    pub cancel_flag: Arc<AtomicBool>,
}

pub(crate) struct ActiveLiveUpload {
    pub(crate) stop_requested: Arc<AtomicBool>,
    // A reserved start has no worker to wait for until authentication succeeds.
    pub(crate) completion: Option<tokio::sync::watch::Receiver<bool>>,
    pub(crate) is_running: bool,
    pub(crate) report_url: Option<String>,
    pub(crate) report_code: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LoginResponse {
    pub user: Option<LoginUser>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SidebarGuildsResponse {
    pub guilds: Option<SidebarGuildsContainer>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SidebarGuildsContainer {
    pub guilds_panel: Option<SidebarGuildsPanel>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SidebarGuildsPanel {
    #[serde(default)]
    pub sections: Vec<SidebarGuildSection>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SidebarGuildSection {
    pub header: Option<SidebarGuildHeader>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SidebarGuildHeader {
    pub id: Option<String>,
    pub title: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LoginUser {
    pub user_name: String,
}

#[derive(Debug)]
pub(crate) struct ParserAssets {
    pub gamedata_code: String,
    pub parser_code: String,
    pub parser_version: u32,
}

#[derive(Debug, Deserialize)]
pub(crate) struct CreateReportResponse {
    pub code: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AddSegmentResponse {
    pub next_segment_id: Option<u64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ParseLinesResponse {
    pub ok: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ParserFight {
    pub event_count: u64,
    pub events_string: String,
    pub boss_percentage: Option<f64>,
    pub encounter_id: Option<i64>,
    pub encounter_name: Option<String>,
    #[serde(default)]
    pub start_time: Option<i64>,
    #[serde(default)]
    pub end_time: Option<i64>,
    #[serde(default)]
    pub is_trash: Option<bool>,
    #[serde(default)]
    pub enemy_npc_id: Option<i64>,
    #[serde(default)]
    pub enemy_id: Option<i64>,
    #[serde(default)]
    pub difficulty: Option<i64>,
    #[serde(default)]
    pub zone_id: Option<i64>,
    #[serde(default)]
    pub zone_name: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CollectFightsResponse {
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
pub(crate) struct CollectMasterInfoResponse {
    pub ok: bool,
    pub error: Option<String>,
    #[serde(rename = "lastAssignedActorID")]
    pub last_assigned_actor_id: i64,
    pub actors_string: String,
    #[serde(rename = "lastAssignedAbilityID")]
    pub last_assigned_ability_id: i64,
    pub abilities_string: String,
    #[serde(rename = "lastAssignedTupleID")]
    pub last_assigned_tuple_id: i64,
    pub tuples_string: String,
    #[serde(rename = "lastAssignedPetID")]
    pub last_assigned_pet_id: i64,
    pub pets_string: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct MasterIds {
    pub actor_id: i64,
    pub ability_id: i64,
    pub tuple_id: i64,
    pub pet_id: i64,
}

pub(crate) struct AddSegmentRequest {
    pub report_code: String,
    pub segment_id: u64,
    pub start_time: i64,
    pub end_time: i64,
    pub mythic: i64,
    pub is_live_log: bool,
    pub zip_bytes: Vec<u8>,
}

#[derive(Debug, Clone)]
pub(crate) struct CreateReportRequest {
    pub file_name: String,
    pub parser_version: u32,
    pub start_time: i64,
    pub end_time: i64,
    pub description: String,
    pub region: u8,
    pub visibility: u8,
    pub guild_id: Option<u32>,
}

#[derive(Debug, Clone)]
pub(crate) struct UploadSessionParams {
    pub region: u8,
    pub visibility: u8,
    pub guild_id: Option<u32>,
    pub description: String,
}

pub(crate) struct LiveUploadRuntime {
    pub parser: ParserBridge,
    pub parser_version: u32,
    pub report_code: Option<String>,
    pub segment_id: u64,
    pub last_master_ids: Option<MasterIds>,
    pub upload_params: UploadSessionParams,
    pub wow_folder: String,
    pub file_name: String,
    pub log_path: PathBuf,
    pub file_offset: u64,
    pub last_flush_at: Instant,
    pub total_uploaded_lines: u64,
    pub initial_complete_end_offset: u64,
    pub include_existing_contents: bool,
    pub reported_existing_contents: bool,
}

#[derive(Debug, Deserialize, Serialize)]
pub(crate) struct SavedLoginMetadata {
    pub saved_email: String,
}

#[derive(Debug)]
pub(crate) struct ResolvedLoginCredentials {
    pub email: String,
    pub password: String,
}

pub(crate) fn deserialize_i64_from_bool_or_int<'de, D>(deserializer: D) -> Result<i64, D::Error>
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
