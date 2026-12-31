//! Warcraft Logs authentication, activity selection, HTTP requests and uploads.

mod auth_service;
mod client;
mod error;
mod live;
mod payload;
mod scan;
mod selection;
mod upload;
pub use live::{LiveEvent, LiveLog, LiveUpload, LIVE_MAX_READ_LINES_PER_POLL};
pub use upload::{
    check_cancelled, FileUpload, ReportSegments, ReportTransport, UploadParser, BATCH_SIZE,
};

pub use auth_service::{
    AuthenticatedWclSession, SavedLoginStore, WclAuthService, WclAuthState, WclAuthStatus,
    WclLoginRequest,
};
pub use client::{
    resolve_client_version, AddSegmentRequest, CreateReportRequest, ParserAssets, WclGuild,
    WclSession,
};
pub use error::UploadError;
pub use payload::{
    build_fights_payload, build_master_table_payload, is_encounter_fight_candidate,
    normalize_report_description, parse_start_date_from_filename, CollectFightsResponse,
    CollectMasterInfoResponse,
};
pub use scan::{
    CompletedScan, LogFingerprint, RunningScan, ScanSessions, SelectionUse, WclLogScanResponse,
};
pub use selection::fight_selection_key;
use selection::{ends_activity_boundary, starts_activity_boundary, ActivityScan};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParserFight {
    pub event_count: u64,
    pub events_string: String,
    pub boss_percentage: Option<f64>,
    pub encounter_id: Option<i64>,
    pub encounter_name: Option<String>,
    #[serde(default)]
    start_time: Option<i64>,
    #[serde(default)]
    end_time: Option<i64>,
    #[serde(default)]
    is_trash: Option<bool>,
    #[serde(default)]
    enemy_npc_id: Option<i64>,
    #[serde(default)]
    enemy_id: Option<i64>,
    #[serde(default)]
    difficulty: Option<i64>,
    #[serde(default)]
    zone_id: Option<i64>,
    #[serde(default)]
    pub zone_name: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WclActivityGroup {
    id: String,
    kind: String,
    title: String,
    subtitle: Option<String>,
    activities: Vec<WclActivity>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct WclActivity {
    id: String,
    kind: String,
    title: String,
    subtitle: Option<String>,
    started_at: Option<i64>,
    ended_at: Option<i64>,
    duration_ms: Option<i64>,
    status: String,
    difficulty: Option<i64>,
    key_level: Option<u32>,
    fight_count: usize,
}
