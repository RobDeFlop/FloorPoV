use floorpov_wcl::{WclActivityGroup, WclGuild};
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
pub(crate) struct ParseLinesResponse {
    pub ok: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct MasterIds {
    pub actor_id: i64,
    pub ability_id: i64,
    pub tuple_id: i64,
    pub pet_id: i64,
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
