use floorpov_wcl::{
    ends_activity_boundary, fight_selection_key, starts_activity_boundary, ActivityScan,
    ParserFight,
};
use regex::Regex;
use reqwest::blocking::{
    multipart::{Form, Part},
    Client, RequestBuilder, Response,
};
use serde::Deserialize;
use serde_json::json;
use std::collections::{BTreeSet, HashSet};
use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Take};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tauri::AppHandle;
use tokio::sync::watch;

use crate::combat_log::tail::{complete_log_end_offset, open_log_tail, read_complete_log_line};
use crate::combat_log::{
    build_combat_log_directory_path, find_latest_combat_log_excluding, find_latest_combat_log_path,
};
use crate::wcl_upload::constants::{
    BASE_URL, BATCH_SIZE, CHROME_VERSION_FALLBACK, CLIENT_VERSION_FALLBACK,
    ELECTRON_VERSION_FALLBACK, LIVE_FLUSH_INTERVAL_MS, LIVE_MAX_READ_LINES_PER_POLL,
    LIVE_POLL_INTERVAL_MS, MAX_RETRIES, PARSER_VERSION_FALLBACK, RETRY_BASE_DELAY_MS,
};
use crate::wcl_upload::error::UploadError;
use crate::wcl_upload::events::{
    emit_live_report_created, emit_live_upload_complete, emit_log_scan_progress,
    emit_upload_complete, emit_upload_error, emit_upload_progress,
};
use crate::wcl_upload::filesystem::{
    check_node_runtime, resolve_node_binary_path, resolve_parser_harness_path,
};
use crate::wcl_upload::parser::ParserBridge;
use crate::wcl_upload::payload::{
    is_encounter_fight_candidate, normalize_report_description, parse_start_date_from_filename,
};
use crate::wcl_upload::state::{
    begin_scan_session, begin_upload_session, check_cancelled, clear_scan, end_scan_session,
    end_upload_session, get_scan, set_live_report_info, PendingLiveUpload, ACTIVE_LIVE_UPLOAD,
    ACTIVE_UPLOAD,
};
use crate::wcl_upload::types::{
    AddSegmentResponse, CreateReportRequest, CreateReportResponse, FetchWclGuildsResponse,
    LiveUploadRuntime, LoginResponse, MasterIds, ParserAssets, SidebarGuildsResponse,
    StartWclLiveUploadRequest, StartWclLiveUploadResponse, StartWclUploadRequest,
    StartWclUploadResponse, UploadSessionParams, WclGuild, WclLiveUploadState, WclLogScanResponse,
    WclScanSession,
};
use crate::wcl_upload::upload_pipeline::UploadPipeline;
use crate::wcl_upload::validation::validate_request;

pub async fn scan_wcl_log(
    app_handle: AppHandle,
    log_file_path: String,
    region: u8,
    session: WclSession,
) -> Result<WclLogScanResponse, String> {
    crate::wcl_upload::validation::validate_scan_request(&log_file_path, region)?;
    if ACTIVE_UPLOAD
        .lock()
        .map_err(|error| format!("Failed to lock upload state: {error}"))?
        .is_some()
        || ACTIVE_LIVE_UPLOAD
            .lock()
            .map_err(|error| format!("Failed to lock live upload state: {error}"))?
            .is_some()
    {
        return Err("Stop the active WarcraftLogs upload before scanning a log".to_string());
    }

    let app_handle_for_task = app_handle.clone();
    let response = run_scan_task(move |cancel_flag| {
        run_log_scan(
            app_handle_for_task,
            log_file_path,
            region,
            session,
            cancel_flag,
        )
    })
    .await?;
    emit_log_scan_progress(
        &app_handle,
        "Activity scan complete",
        response.file_size_bytes,
        response.file_size_bytes,
    );
    Ok(response)
}

async fn run_scan_task(
    scan: impl FnOnce(Arc<AtomicBool>) -> Result<WclScanSession, UploadError> + Send + 'static,
) -> Result<WclLogScanResponse, String> {
    let cancel_flag = begin_scan_session()?;
    let result = tokio::task::spawn_blocking(move || scan(cancel_flag))
        .await
        .map_err(|error| format!("Combat-log scan task failed: {error}"))
        .and_then(|result| result.map_err(|error| error.to_string()));
    end_scan_session(result)
}

pub fn cancel_wcl_log_scan() -> Result<(), String> {
    crate::wcl_upload::state::cancel_scan_session()
}

pub fn validate_wcl_upload_scan(request: &StartWclUploadRequest) -> Result<(), String> {
    validate_request(request)?;
    let scan = get_scan(
        request
            .scan_id
            .as_deref()
            .ok_or_else(|| "Scan the combat log before uploading".to_string())?,
    )?;
    validate_scan_fingerprint(&scan, &request.log_file_path)?;
    for activity_id in &request.selected_activity_ids {
        if !scan.activity_fight_keys.contains_key(activity_id) {
            return Err(
                "The selected activities are no longer available. Scan the file again.".to_string(),
            );
        }
    }
    Ok(())
}

fn run_log_scan(
    app_handle: AppHandle,
    log_file_path: String,
    region: u8,
    session: WclSession,
    cancel_flag: Arc<AtomicBool>,
) -> Result<WclScanSession, UploadError> {
    let log_path = PathBuf::from(log_file_path.trim());
    let metadata = std::fs::metadata(&log_path)?;
    let file_name = log_path
        .file_name()
        .and_then(OsStr::to_str)
        .ok_or_else(|| UploadError::Message("Invalid combat log filename".to_string()))?
        .to_string();
    let total_bytes = metadata.len();
    let modified_at_ms = file_modified_at_ms(&metadata)?;
    let canonical_path = log_path.canonicalize()?.to_string_lossy().to_string();

    emit_log_scan_progress(
        &app_handle,
        "Preparing combat-log scanner...",
        0,
        total_bytes,
    );
    check_cancelled(&cancel_flag)?;
    let node_binary_path = resolve_node_binary_path(&app_handle)?;
    check_node_runtime(&node_binary_path)?;
    let parser_assets = session.fetch_parser_assets()?;
    let parser_harness_path = resolve_parser_harness_path(&app_handle)?;
    let mut parser = ParserBridge::new(
        &node_binary_path,
        &parser_harness_path,
        &parser_assets.gamedata_code,
        &parser_assets.parser_code,
    )?;
    parser.clear_state()?;
    if let Some(start_date) = parse_start_date_from_filename(&file_name) {
        parser.set_start_date(&start_date)?;
    }

    let scan = read_scan_batches(
        BufReader::new(File::open(&log_path)?),
        &cancel_flag,
        |batch| {
            parser.parse_lines(batch, region)?;
            let fights = parser.collect_fights(true)?.fights;
            parser.clear_fights()?;
            Ok(fights)
        },
        |processed_bytes| {
            emit_log_scan_progress(
                &app_handle,
                "Scanning combat log activities...",
                processed_bytes,
                total_bytes,
            );
        },
    )?;

    if scan.is_empty() {
        return Err(UploadError::Message(
            "No fights or activities were detected in this combat log".to_string(),
        ));
    }

    let (groups, activity_fight_keys) = scan.finish();
    if groups.is_empty() {
        return Err(UploadError::Message(
            "No selectable activities were detected in this combat log".to_string(),
        ));
    }
    let scan_id = format!(
        "scan-{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or_default()
    );
    Ok(WclScanSession {
        response: WclLogScanResponse {
            scan_id,
            file_name,
            file_size_bytes: total_bytes,
            modified_at_ms,
            groups,
        },
        canonical_path,
        activity_fight_keys,
    })
}

fn read_scan_batches(
    mut reader: impl BufRead,
    cancel_flag: &AtomicBool,
    mut parse_batch: impl FnMut(&[String]) -> Result<Vec<ParserFight>, UploadError>,
    mut report_progress: impl FnMut(u64),
) -> Result<ActivityScan, UploadError> {
    let mut flush = |batch: &mut Vec<String>, scan: &mut ActivityScan| -> Result<(), UploadError> {
        if !batch.is_empty() {
            let fights = parse_batch(batch)?;
            check_cancelled(cancel_flag)?;
            scan.record_batch(fights);
            batch.clear();
        }
        Ok(())
    };
    let mut line = String::new();
    let mut batch = Vec::with_capacity(BATCH_SIZE);
    let mut processed_bytes = 0u64;
    let mut scan = ActivityScan::default();

    loop {
        check_cancelled(cancel_flag)?;
        line.clear();
        let bytes_read = reader.read_line(&mut line)?;
        if bytes_read == 0 {
            flush(&mut batch, &mut scan)?;
            return Ok(scan);
        }
        processed_bytes = processed_bytes.saturating_add(bytes_read as u64);
        let trimmed_line = line.trim_end_matches(['\r', '\n']);
        if starts_activity_boundary(trimmed_line) {
            flush(&mut batch, &mut scan)?;
        }
        scan.observe_line(trimmed_line);
        batch.push(trimmed_line.to_string());
        if ends_activity_boundary(trimmed_line) || batch.len() >= BATCH_SIZE {
            flush(&mut batch, &mut scan)?;
            report_progress(processed_bytes);
        }
    }
}

fn file_modified_at_ms(metadata: &std::fs::Metadata) -> Result<u64, UploadError> {
    Ok(metadata
        .modified()?
        .duration_since(UNIX_EPOCH)
        .map_err(|error| {
            UploadError::Message(format!("Invalid combat-log modified time: {error}"))
        })?
        .as_millis() as u64)
}

fn validate_scan_fingerprint(scan: &WclScanSession, requested_path: &str) -> Result<(), String> {
    let current_path = PathBuf::from(requested_path.trim())
        .canonicalize()
        .map_err(|error| format!("Could not re-check combat log before upload: {error}"))?;
    if current_path.to_string_lossy() != scan.canonical_path {
        return Err(
            "The selected combat log path changed since scanning. Scan it again.".to_string(),
        );
    }
    let metadata = std::fs::metadata(&current_path)
        .map_err(|error| format!("Could not re-check combat log before upload: {error}"))?;
    let modified_at_ms = file_modified_at_ms(&metadata).map_err(|error| error.to_string())?;
    if metadata.len() != scan.response.file_size_bytes
        || modified_at_ms != scan.response.modified_at_ms
    {
        return Err(
            "The combat log changed since scanning. Scan it again before uploading.".to_string(),
        );
    }
    Ok(())
}

#[derive(Clone)]
pub(crate) struct WclSession {
    client: Client,
    client_version: String,
    user_agent: String,
}

impl WclSession {
    pub(crate) fn new(client_version: String) -> Result<Self, UploadError> {
        let client = Client::builder()
            .cookie_store(true)
            .timeout(Duration::from_secs(60))
            .build()?;

        let chrome_version = std::env::var("WCL_CHROME_VERSION")
            .unwrap_or_else(|_| CHROME_VERSION_FALLBACK.to_string());
        let electron_version = std::env::var("WCL_ELECTRON_VERSION")
            .unwrap_or_else(|_| ELECTRON_VERSION_FALLBACK.to_string());
        let user_agent = format!(
            "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) ArchonApp/{} Chrome/{} Electron/{} Safari/537.36",
            client_version, chrome_version, electron_version,
        );

        Ok(Self {
            client,
            client_version,
            user_agent,
        })
    }

    fn request_with_retry<F>(
        &self,
        request_label: &str,
        mut make_request: F,
    ) -> Result<Response, UploadError>
    where
        F: FnMut() -> RequestBuilder,
    {
        for attempt in 0..=MAX_RETRIES {
            let response = make_request().send();

            match response {
                Ok(response) => {
                    let status = response.status();
                    if status.is_success() {
                        return Ok(response);
                    }

                    if (status.as_u16() == 429 || status.is_server_error()) && attempt < MAX_RETRIES
                    {
                        sleep_with_backoff(attempt);
                        continue;
                    }

                    return Err(UploadError::HttpStatus {
                        request_label: request_label.to_string(),
                        status: status.as_u16(),
                    });
                }
                Err(error) => {
                    if attempt < MAX_RETRIES {
                        sleep_with_backoff(attempt);
                        continue;
                    }
                    return Err(UploadError::Http(error));
                }
            }
        }

        Err(UploadError::Message(
            "WarcraftLogs request failed after retries".to_string(),
        ))
    }

    pub(crate) fn login(&self, email: &str, password: &str) -> Result<Option<String>, UploadError> {
        let response = self.request_with_retry("POST /desktop-client/log-in", || {
            self.client
                .post(format!("{BASE_URL}/desktop-client/log-in"))
                .header("User-Agent", &self.user_agent)
                .json(&json!({
                    "email": email,
                    "password": password,
                    "version": self.client_version,
                }))
        })?;

        let parsed = response.json::<LoginResponse>()?;
        Ok(parsed.user.map(|user| user.user_name))
    }

    pub(crate) fn fetch_sidebar_guilds(&self) -> Result<Vec<WclGuild>, UploadError> {
        let response = self.request_with_retry("GET /user-sidebar/v2/", || {
            self.client
                .get(format!("{BASE_URL}/user-sidebar/v2/"))
                .header("User-Agent", &self.user_agent)
        })?;

        let payload = response.json::<SidebarGuildsResponse>()?;
        let sections = payload
            .guilds
            .and_then(|guilds| guilds.guilds_panel)
            .map(|panel| panel.sections)
            .unwrap_or_default();

        let mut unique_ids = BTreeSet::new();
        let mut guilds = Vec::<WclGuild>::new();

        for section in sections {
            let Some(header) = section.header else {
                continue;
            };
            let Some(id_string) = header.id else {
                continue;
            };
            let Ok(id) = id_string.parse::<u32>() else {
                continue;
            };
            if !unique_ids.insert(id) {
                continue;
            }

            let name = header
                .title
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty())
                .unwrap_or_else(|| format!("Guild {id}"));
            guilds.push(WclGuild { id, name });
        }

        Ok(guilds)
    }

    pub(crate) fn fetch_parser_assets(&self) -> Result<ParserAssets, UploadError> {
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_millis())
            .unwrap_or(0);
        let parser_url = format!(
            "{BASE_URL}/desktop-client/parser?id=1&ts={timestamp}&gameContentDetectionEnabled=false&metersEnabled=false&liveFightDataEnabled=false"
        );

        let parser_page = self
            .request_with_retry("GET /desktop-client/parser", || {
                self.client
                    .get(&parser_url)
                    .header("User-Agent", &self.user_agent)
            })?
            .text()?;

        let parser_asset_regex =
            Regex::new(r#"src=\"(https://assets\.rpglogs\.com/js/parser-warcraft[^\"]+)\""#)
                .map_err(|error| {
                    UploadError::Message(format!("Invalid parser URL regex: {error}"))
                })?;
        let parser_asset_url = parser_asset_regex
            .captures(&parser_page)
            .and_then(|captures| captures.get(1))
            .map(|match_value| match_value.as_str().to_string())
            .ok_or_else(|| {
                UploadError::Message(
                    "Could not find parser-warcraft asset URL in parser page".to_string(),
                )
            })?;

        let parser_version_regex =
            Regex::new(r"const parserVersion\s*=\s*(\d+)").map_err(|error| {
                UploadError::Message(format!("Invalid parser version regex: {error}"))
            })?;
        let parser_version = parser_version_regex
            .captures(&parser_page)
            .and_then(|captures| captures.get(1))
            .and_then(|match_value| match_value.as_str().parse::<u32>().ok())
            .unwrap_or(PARSER_VERSION_FALLBACK);

        let gamedata_regex =
            Regex::new(r"<script[^>]*>([\s\S]*?window\.gameContentTypes[\s\S]*?)</script>")
                .map_err(|error| {
                    UploadError::Message(format!("Invalid gamedata regex: {error}"))
                })?;
        let gamedata_code = gamedata_regex
            .captures(&parser_page)
            .and_then(|captures| captures.get(1))
            .map(|match_value| match_value.as_str().trim().to_string())
            .unwrap_or_default();

        let parser_code = self
            .request_with_retry("GET parser-warcraft asset", || {
                self.client
                    .get(&parser_asset_url)
                    .header("User-Agent", &self.user_agent)
            })?
            .text()?;

        Ok(ParserAssets {
            gamedata_code,
            parser_code,
            parser_version,
        })
    }

    pub(crate) fn create_report(
        &self,
        request: &CreateReportRequest,
    ) -> Result<String, UploadError> {
        let response = self.request_with_retry("POST /desktop-client/create-report", || {
            self.client
                .post(format!("{BASE_URL}/desktop-client/create-report"))
                .header("User-Agent", &self.user_agent)
                .json(&json!({
                    "clientVersion": self.client_version,
                    "parserVersion": request.parser_version,
                    "startTime": request.start_time,
                    "endTime": request.end_time,
                    "guildId": request.guild_id,
                    "fileName": request.file_name,
                    "serverOrRegion": request.region,
                    "visibility": request.visibility,
                    "reportTagId": serde_json::Value::Null,
                    "description": request.description,
                }))
        })?;

        let payload = response.json::<CreateReportResponse>()?;
        Ok(payload.code)
    }

    pub(crate) fn set_master_table(
        &self,
        report_code: &str,
        segment_id: u64,
        zip_bytes: Vec<u8>,
    ) -> Result<(), UploadError> {
        let endpoint = format!("{BASE_URL}/desktop-client/set-report-master-table/{report_code}");

        self.request_with_retry(
            "POST /desktop-client/set-report-master-table/{reportCode}",
            || {
                self.client
                    .post(&endpoint)
                    .header("User-Agent", &self.user_agent)
                    .multipart(
                        Form::new()
                            .text("segmentId", segment_id.to_string())
                            .text("isRealTime", "false")
                            .part(
                                "logfile",
                                Part::bytes(zip_bytes.clone())
                                    .file_name("blob")
                                    .mime_str("application/zip")
                                    .expect("application/zip is a valid MIME type"),
                            ),
                    )
            },
        )?;

        Ok(())
    }

    pub(crate) fn add_segment(
        &self,
        request: crate::wcl_upload::types::AddSegmentRequest,
    ) -> Result<u64, UploadError> {
        let endpoint = format!(
            "{BASE_URL}/desktop-client/add-report-segment/{}",
            request.report_code
        );
        let parameters = json!({
            "startTime": request.start_time,
            "endTime": request.end_time,
            "mythic": request.mythic,
            "isLiveLog": request.is_live_log,
            "isRealTime": false,
            "inProgressEventCount": 0,
            "segmentId": request.segment_id,
        })
        .to_string();

        let response = self.request_with_retry(
            "POST /desktop-client/add-report-segment/{reportCode}",
            || {
                self.client
                    .post(&endpoint)
                    .header("User-Agent", &self.user_agent)
                    .multipart(
                        Form::new().text("parameters", parameters.clone()).part(
                            "logfile",
                            Part::bytes(request.zip_bytes.clone())
                                .file_name("blob")
                                .mime_str("application/zip")
                                .expect("application/zip is a valid MIME type"),
                        ),
                    )
            },
        )?;

        let payload = response.json::<AddSegmentResponse>()?;
        Ok(payload.next_segment_id.unwrap_or(request.segment_id + 1))
    }

    fn terminate_report(&self, report_code: &str) -> Result<(), UploadError> {
        self.request_with_retry("POST /desktop-client/terminate-report/{reportCode}", || {
            self.client
                .post(format!(
                    "{BASE_URL}/desktop-client/terminate-report/{report_code}"
                ))
                .header("User-Agent", &self.user_agent)
        })?;

        Ok(())
    }
}

pub async fn start_wcl_upload(
    app_handle: AppHandle,
    request: StartWclUploadRequest,
    session: WclSession,
    user_name: Option<String>,
) -> Result<StartWclUploadResponse, String> {
    let selected_fight_keys = selected_fight_keys_for_request(&request)?;
    clear_scan()?;

    let cancel_flag = begin_upload_session()?;
    let app_handle_for_task = app_handle.clone();
    let request_for_task = request.clone();
    let cancel_flag_for_task = cancel_flag.clone();

    let upload_result = tokio::task::spawn_blocking(move || {
        run_upload(
            app_handle_for_task,
            request_for_task,
            cancel_flag_for_task,
            session,
            user_name,
            selected_fight_keys,
        )
    })
    .await;

    end_upload_session();

    let upload_result = upload_result.map_err(|error| format!("Upload task failed: {error}"))?;

    match upload_result {
        Ok(response) => {
            emit_upload_complete(&app_handle, &response);
            Ok(response)
        }
        Err(error) => {
            let message = error.to_string();
            emit_upload_error(&app_handle, "wcl-upload-error", &message);
            Err(message)
        }
    }
}

fn selected_fight_keys_for_request(
    request: &StartWclUploadRequest,
) -> Result<HashSet<String>, String> {
    validate_wcl_upload_scan(request)?;
    let scan_id = request
        .scan_id
        .as_deref()
        .ok_or_else(|| "Scan the combat log before uploading".to_string())?;
    let scan = get_scan(scan_id)?;
    let mut keys = HashSet::new();
    for activity_id in &request.selected_activity_ids {
        let Some(activity_keys) = scan.activity_fight_keys.get(activity_id) else {
            return Err(
                "The selected activities are no longer available. Scan the file again.".to_string(),
            );
        };
        keys.extend(activity_keys.iter().cloned());
    }
    if keys.is_empty() {
        return Err("The selected activities contain no uploadable fights".to_string());
    }
    Ok(keys)
}

pub fn cancel_wcl_upload() -> Result<(), String> {
    let state = ACTIVE_UPLOAD
        .lock()
        .map_err(|error| format!("Failed to lock upload state: {error}"))?;

    let Some(active_upload) = state.as_ref() else {
        return Err("No WarcraftLogs upload is currently in progress".to_string());
    };

    active_upload.cancel_flag.store(true, Ordering::SeqCst);
    Ok(())
}

pub fn get_latest_combat_log_path(wow_folder: Option<String>) -> Result<Option<String>, String> {
    let Some(folder) = wow_folder else {
        return Ok(None);
    };

    let trimmed_folder = folder.trim();
    if trimmed_folder.is_empty() {
        return Ok(None);
    }

    find_latest_combat_log_path(trimmed_folder)
        .map(|maybe_path| maybe_path.map(|path| path.to_string_lossy().to_string()))
}

pub fn fetch_wcl_guilds(
    session: &WclSession,
    email: String,
) -> Result<FetchWclGuildsResponse, UploadError> {
    let guilds = session.fetch_sidebar_guilds()?;

    Ok(FetchWclGuildsResponse { email, guilds })
}

pub fn get_wcl_live_upload_state() -> Result<WclLiveUploadState, String> {
    let state = ACTIVE_LIVE_UPLOAD
        .lock()
        .map_err(|error| format!("Failed to lock live upload state: {error}"))?;
    if let Some(active) = state.as_ref() {
        return Ok(WclLiveUploadState {
            is_running: active.is_running,
            report_url: active.report_url.clone(),
            report_code: active.report_code.clone(),
        });
    }

    Ok(WclLiveUploadState {
        is_running: false,
        report_url: None,
        report_code: None,
    })
}

pub fn start_wcl_live_upload(
    app_handle: AppHandle,
    request: StartWclLiveUploadRequest,
    session: WclSession,
    user_name: Option<String>,
    auth_service: crate::wcl_upload::auth_service::WclAuthService,
    pending: PendingLiveUpload<'_>,
) -> Result<StartWclLiveUploadResponse, String> {
    let (completion_sender, completion) = watch::channel(false);
    let worker_stop_requested = pending.activate(completion)?;

    std::thread::spawn(move || {
        let result = run_live_upload(
            &app_handle,
            request,
            &worker_stop_requested,
            session,
            user_name,
        );
        if let Ok(mut state) = ACTIVE_LIVE_UPLOAD.lock() {
            if let Some(active) = state.as_mut() {
                active.is_running = false;
            }
        }
        match result {
            Ok(Some((report_url, report_code))) => {
                emit_live_upload_complete(&app_handle, Some(report_url), Some(report_code));
            }
            Ok(None) => emit_live_upload_complete(&app_handle, None, None),
            Err(error) => {
                if let Err(invalidation_error) =
                    auth_service.invalidate_if_authentication_failed(&error.to_string())
                {
                    tracing::warn!(
                        "Failed to invalidate WarcraftLogs session: {invalidation_error}"
                    );
                }
                emit_upload_error(&app_handle, "wcl-live-upload-error", &error.to_string());
            }
        }

        if let Ok(mut state) = ACTIVE_LIVE_UPLOAD.lock() {
            *state = None;
        }
        completion_sender.send_replace(true);
    });

    Ok(StartWclLiveUploadResponse {
        report_url: None,
        report_code: None,
    })
}

fn run_live_upload(
    app_handle: &AppHandle,
    request: StartWclLiveUploadRequest,
    stop_requested: &AtomicBool,
    session: WclSession,
    user_name: Option<String>,
) -> Result<Option<(String, String)>, UploadError> {
    if stop_requested.load(Ordering::SeqCst) {
        return Ok(None);
    }
    let normalized_description = normalize_report_description(request.description.as_deref());

    let wow_folder = request.wow_folder.trim();
    if wow_folder.is_empty() {
        return Err(UploadError::Message("WoW folder is required".to_string()));
    }

    let log_path = find_latest_combat_log_path(wow_folder)
        .map_err(UploadError::Message)?
        .ok_or_else(|| UploadError::Message("No WoWCombatLog*.txt file found".to_string()))?;

    let file_name = log_path
        .file_name()
        .and_then(OsStr::to_str)
        .ok_or_else(|| UploadError::Message("Invalid combat log filename".to_string()))?
        .to_string();

    emit_upload_progress(
        app_handle,
        "wcl-live-upload-progress",
        "live",
        "Starting live upload session...",
        2,
    );
    if stop_requested.load(Ordering::SeqCst) {
        return Ok(None);
    }

    let node_binary_path = resolve_node_binary_path(app_handle)?;
    check_node_runtime(&node_binary_path)?;

    emit_upload_progress(
        app_handle,
        "wcl-live-upload-progress",
        "auth",
        "Authenticating with WarcraftLogs...",
        4,
    );
    if let Some(user_name) = user_name {
        emit_upload_progress(
            app_handle,
            "wcl-live-upload-progress",
            "auth",
            &format!("Logged in as {user_name}"),
            6,
        );
    } else {
        emit_upload_progress(
            app_handle,
            "wcl-live-upload-progress",
            "auth",
            "Authenticated with WarcraftLogs",
            6,
        );
    }

    emit_upload_progress(
        app_handle,
        "wcl-live-upload-progress",
        "parser",
        "Fetching latest WarcraftLogs parser...",
        8,
    );
    let parser_assets = session.fetch_parser_assets()?;
    let parser_harness_path = resolve_parser_harness_path(app_handle)?;
    let mut parser = ParserBridge::new(
        &node_binary_path,
        &parser_harness_path,
        &parser_assets.gamedata_code,
        &parser_assets.parser_code,
    )?;
    parser.clear_state()?;
    if let Some(start_date) = parse_start_date_from_filename(&file_name) {
        parser.set_start_date(&start_date)?;
    }

    let initial_complete_end_offset = complete_log_end_offset(&mut File::open(&log_path)?)?;
    let initial_offset = if request.include_existing_contents {
        0
    } else {
        initial_complete_end_offset
    };
    let mut runtime = LiveUploadRuntime {
        parser,
        parser_version: parser_assets.parser_version,
        report_code: None,
        segment_id: 1,
        last_master_ids: None,
        upload_params: UploadSessionParams {
            region: request.region,
            visibility: request.visibility,
            guild_id: request.guild_id,
            description: normalized_description,
        },
        wow_folder: wow_folder.to_string(),
        file_name,
        log_path,
        file_offset: initial_offset,
        last_flush_at: Instant::now(),
        total_uploaded_lines: 0,
        initial_complete_end_offset,
        include_existing_contents: request.include_existing_contents,
        reported_existing_contents: !request.include_existing_contents,
    };

    // WarcraftLogs requires a valid initial time range even when no encounter
    // has been parsed yet. The live segments update the report with real event
    // timestamps as soon as combat data becomes available.
    let report_start_time = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0);
    emit_upload_progress(
        app_handle,
        "wcl-live-upload-progress",
        "report",
        "Creating WarcraftLogs live report...",
        10,
    );
    if stop_requested.load(Ordering::SeqCst) {
        return Ok(None);
    }
    let created_code = session.create_report(&CreateReportRequest {
        file_name: runtime.file_name.clone(),
        parser_version: runtime.parser_version,
        start_time: report_start_time,
        end_time: report_start_time.saturating_add(1),
        description: runtime.upload_params.description.clone(),
        region: runtime.upload_params.region,
        visibility: runtime.upload_params.visibility,
        guild_id: runtime.upload_params.guild_id,
    })?;
    let report_url = format!("https://www.warcraftlogs.com/reports/{created_code}");
    runtime.report_code = Some(created_code.clone());
    emit_upload_progress(
        app_handle,
        "wcl-live-upload-progress",
        "report",
        &format!("Live report created: {report_url}"),
        12,
    );
    emit_live_report_created(app_handle, &report_url, &created_code);
    set_live_report_info(report_url.clone(), created_code.clone());

    emit_upload_progress(
        app_handle,
        "wcl-live-upload-progress",
        "live",
        if runtime.include_existing_contents {
            "Live upload is active. Processing existing combat log contents..."
        } else {
            "Live upload is active. Waiting for new combat log lines..."
        },
        14,
    );

    let mut buffered_lines = Vec::new();
    let mut retired_log_paths = HashSet::new();
    run_live_report(
        stop_requested,
        |final_batch| {
            if final_batch {
                let snapshots = capture_live_log_snapshots(
                    &runtime.wow_folder,
                    &runtime.log_path,
                    runtime.file_offset,
                    &retired_log_paths,
                )?;
                return flush_stopped_live_log(
                    snapshots,
                    &mut buffered_lines,
                    |lines, final_batch| {
                        flush_live_buffer(app_handle, &session, &mut runtime, lines, final_batch)
                    },
                );
            }

            let rotated = read_live_log_lines(
                &runtime.wow_folder,
                &mut runtime.log_path,
                &mut runtime.file_offset,
                &mut retired_log_paths,
                &mut buffered_lines,
            )?;

            let should_flush = buffered_lines.len() >= BATCH_SIZE
                || (!buffered_lines.is_empty()
                    && runtime.last_flush_at.elapsed()
                        >= Duration::from_millis(LIVE_FLUSH_INTERVAL_MS));

            if should_flush {
                flush_live_buffer(
                    app_handle,
                    &session,
                    &mut runtime,
                    &mut buffered_lines,
                    false,
                )?;
            }

            if runtime.include_existing_contents
                && !runtime.reported_existing_contents
                && (rotated || runtime.file_offset >= runtime.initial_complete_end_offset)
            {
                runtime.reported_existing_contents = true;
                emit_upload_progress(
                    app_handle,
                    "wcl-live-upload-progress",
                    "live",
                    "Existing combat log contents processed. Waiting for new lines...",
                    30,
                );
            }

            if !stop_requested.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(LIVE_POLL_INTERVAL_MS));
            }
            Ok(())
        },
        || session.terminate_report(&created_code),
    )?;

    Ok(Some((report_url, created_code)))
}

// A stop request only ends polling. Both the in-flight and final batches can still send.
fn run_live_report(
    stop_requested: &AtomicBool,
    mut process_batch: impl FnMut(bool) -> Result<(), UploadError>,
    close_report: impl FnOnce() -> Result<(), UploadError>,
) -> Result<(), UploadError> {
    let upload_result = loop {
        let final_batch = stop_requested.load(Ordering::SeqCst);
        let result = process_batch(final_batch);
        if final_batch || result.is_err() {
            break result;
        }
    };

    let close_result = close_report();
    if let Err(error) = upload_result {
        if let Err(close_error) = close_result {
            tracing::warn!(
                "Failed to close WarcraftLogs live report after upload failed: {close_error}"
            );
        }
        return Err(error);
    }
    close_result
}

fn run_upload(
    app_handle: AppHandle,
    request: StartWclUploadRequest,
    cancel_flag: Arc<AtomicBool>,
    session: WclSession,
    user_name: Option<String>,
    selected_fight_keys: HashSet<String>,
) -> Result<StartWclUploadResponse, UploadError> {
    let normalized_description = normalize_report_description(request.description.as_deref());

    let log_path = PathBuf::from(request.log_file_path.trim());
    if !log_path.exists() {
        return Err(UploadError::Message(format!(
            "Combat log file does not exist: {}",
            log_path.display()
        )));
    }

    let file_name = log_path
        .file_name()
        .and_then(OsStr::to_str)
        .ok_or_else(|| UploadError::Message("Invalid combat log filename".to_string()))?
        .to_string();

    emit_upload_progress(
        &app_handle,
        "wcl-upload-progress",
        "read",
        "Reading combat log metadata...",
        2,
    );
    check_cancelled(&cancel_flag)?;
    let total_lines = count_file_lines(&log_path, &cancel_flag)?;
    emit_upload_progress(
        &app_handle,
        "wcl-upload-progress",
        "read",
        &format!("Combat log contains {total_lines} lines"),
        4,
    );

    check_cancelled(&cancel_flag)?;
    let node_binary_path = resolve_node_binary_path(&app_handle)?;
    emit_upload_progress(
        &app_handle,
        "wcl-upload-progress",
        "parser",
        &format!(
            "Using bundled Node runtime at {}",
            node_binary_path.display()
        ),
        5,
    );

    check_cancelled(&cancel_flag)?;
    check_node_runtime(&node_binary_path)?;

    check_cancelled(&cancel_flag)?;
    emit_upload_progress(
        &app_handle,
        "wcl-upload-progress",
        "auth",
        "Authenticating with WarcraftLogs...",
        6,
    );
    if let Some(user_name) = user_name {
        emit_upload_progress(
            &app_handle,
            "wcl-upload-progress",
            "auth",
            &format!("Logged in as {user_name}"),
            8,
        );
    } else {
        emit_upload_progress(
            &app_handle,
            "wcl-upload-progress",
            "auth",
            "Authenticated with WarcraftLogs",
            8,
        );
    }

    check_cancelled(&cancel_flag)?;
    emit_upload_progress(
        &app_handle,
        "wcl-upload-progress",
        "parser",
        "Fetching latest WarcraftLogs parser...",
        10,
    );
    let parser_assets = session.fetch_parser_assets()?;
    emit_upload_progress(
        &app_handle,
        "wcl-upload-progress",
        "parser",
        &format!("Loaded parser v{}", parser_assets.parser_version),
        12,
    );

    check_cancelled(&cancel_flag)?;
    let parser_harness_path = resolve_parser_harness_path(&app_handle)?;
    emit_upload_progress(
        &app_handle,
        "wcl-upload-progress",
        "parser",
        &format!("Using parser harness at {}", parser_harness_path.display()),
        13,
    );
    let mut parser = ParserBridge::new(
        &node_binary_path,
        &parser_harness_path,
        &parser_assets.gamedata_code,
        &parser_assets.parser_code,
    )?;
    parser.clear_state()?;

    if let Some(start_date) = parse_start_date_from_filename(&file_name) {
        parser.set_start_date(&start_date)?;
    }

    emit_upload_progress(
        &app_handle,
        "wcl-upload-progress",
        "parser",
        "Parser ready. Beginning upload...",
        14,
    );

    let total_batches = if total_lines == 0 {
        0
    } else {
        (total_lines as usize).div_ceil(BATCH_SIZE)
    };

    let mut line_reader = BufReader::new(File::open(&log_path)?);
    let mut line = String::new();
    let mut batch_lines: Vec<String> = Vec::with_capacity(BATCH_SIZE);
    let mut processed_lines: u64 = 0;
    let mut batch_number: usize = 0;
    let mut report_code: Option<String> = None;
    let mut segment_id: u64 = 1;
    let mut last_master_ids: Option<MasterIds> = None;

    let resolved_guild_id = request.guild_id;

    loop {
        check_cancelled(&cancel_flag)?;

        line.clear();
        let bytes_read = line_reader.read_line(&mut line)?;
        if bytes_read == 0 {
            if !batch_lines.is_empty() {
                batch_number += 1;
                process_batch(
                    &app_handle,
                    &session,
                    &mut parser,
                    &request,
                    &normalized_description,
                    resolved_guild_id,
                    &file_name,
                    &batch_lines,
                    batch_number,
                    total_batches,
                    parser_assets.parser_version,
                    &mut report_code,
                    &mut segment_id,
                    &mut last_master_ids,
                    &cancel_flag,
                    &selected_fight_keys,
                )?;
                batch_lines.clear();
            }
            break;
        }

        let trimmed_line = line.trim_end_matches(['\r', '\n']);
        if starts_activity_boundary(trimmed_line) && !batch_lines.is_empty() {
            batch_number += 1;
            process_batch(
                &app_handle,
                &session,
                &mut parser,
                &request,
                &normalized_description,
                resolved_guild_id,
                &file_name,
                &batch_lines,
                batch_number,
                total_batches,
                parser_assets.parser_version,
                &mut report_code,
                &mut segment_id,
                &mut last_master_ids,
                &cancel_flag,
                &selected_fight_keys,
            )?;
            processed_lines += batch_lines.len() as u64;
            batch_lines.clear();
        }

        batch_lines.push(trimmed_line.to_string());

        if ends_activity_boundary(trimmed_line) || batch_lines.len() >= BATCH_SIZE {
            batch_number += 1;
            process_batch(
                &app_handle,
                &session,
                &mut parser,
                &request,
                &normalized_description,
                resolved_guild_id,
                &file_name,
                &batch_lines,
                batch_number,
                total_batches,
                parser_assets.parser_version,
                &mut report_code,
                &mut segment_id,
                &mut last_master_ids,
                &cancel_flag,
                &selected_fight_keys,
            )?;
            processed_lines += batch_lines.len() as u64;
            batch_lines.clear();

            let progress_percent = if total_lines == 0 {
                90
            } else {
                let fraction = (processed_lines as f64 / total_lines as f64).clamp(0.0, 1.0);
                14 + (fraction * 82.0) as u8
            };
            emit_upload_progress(
                &app_handle,
                "wcl-upload-progress",
                "upload",
                &format!("Processed {processed_lines}/{total_lines} lines"),
                progress_percent.min(96),
            );
        }
    }

    let Some(report_code) = report_code else {
        return Err(UploadError::Message(
            "No fights found in combat log. Nothing was uploaded.".to_string(),
        ));
    };

    check_cancelled(&cancel_flag)?;
    emit_upload_progress(
        &app_handle,
        "wcl-upload-progress",
        "finalize",
        "Finalizing WarcraftLogs report...",
        98,
    );
    session.terminate_report(&report_code)?;

    let report_url = format!("https://www.warcraftlogs.com/reports/{report_code}");
    emit_upload_progress(
        &app_handle,
        "wcl-upload-progress",
        "done",
        "Upload complete",
        100,
    );

    Ok(StartWclUploadResponse {
        report_url,
        report_code,
    })
}

#[allow(clippy::too_many_arguments)]
fn process_batch(
    app_handle: &AppHandle,
    session: &WclSession,
    parser: &mut ParserBridge,
    request: &StartWclUploadRequest,
    description: &str,
    resolved_guild_id: Option<u32>,
    file_name: &str,
    lines: &[String],
    batch_number: usize,
    total_batches: usize,
    parser_version: u32,
    report_code: &mut Option<String>,
    segment_id: &mut u64,
    last_master_ids: &mut Option<MasterIds>,
    cancel_flag: &Arc<AtomicBool>,
    selected_fight_keys: &HashSet<String>,
) -> Result<(), UploadError> {
    check_cancelled(cancel_flag)?;

    parser.parse_lines(lines, request.region)?;
    let mut fights_data = parser.collect_fights(true)?;
    fights_data
        .fights
        .retain(|fight| selected_fight_keys.contains(&fight_selection_key(fight)));

    if fights_data.fights.is_empty() {
        parser.clear_fights()?;
        emit_upload_progress(
            app_handle,
            "wcl-upload-progress",
            "parse",
            &format!("Batch {batch_number}/{total_batches}: no fights found yet"),
            20,
        );
        return Ok(());
    }

    if report_code.is_none() {
        check_cancelled(cancel_flag)?;
        emit_upload_progress(
            app_handle,
            "wcl-upload-progress",
            "report",
            "Creating WarcraftLogs report...",
            21,
        );

        let created_code = session.create_report(&CreateReportRequest {
            file_name: file_name.to_string(),
            parser_version,
            start_time: fights_data.start_time,
            end_time: fights_data.end_time,
            description: description.to_string(),
            region: request.region,
            visibility: request.visibility,
            guild_id: resolved_guild_id,
        })?;

        *report_code = Some(created_code.clone());
        emit_upload_progress(
            app_handle,
            "wcl-upload-progress",
            "report",
            &format!("Created report {created_code}"),
            22,
        );
    }

    let code = report_code
        .as_ref()
        .ok_or_else(|| UploadError::Message("Report code missing during upload".to_string()))?;

    check_cancelled(cancel_flag)?;
    let segment_number = *segment_id;
    let mut pipeline = UploadPipeline::new(
        session,
        parser,
        code,
        segment_id,
        last_master_ids,
        Some(cancel_flag),
    );
    let master_uploaded = pipeline.prepare_master_info()?;
    let master_message = if master_uploaded {
        format!("Uploading master table for segment {segment_number}...")
    } else {
        format!("Master table unchanged for segment {segment_number}")
    };
    emit_upload_progress(
        app_handle,
        "wcl-upload-progress",
        "master",
        &master_message,
        23,
    );

    emit_upload_progress(
        app_handle,
        "wcl-upload-progress",
        "segment",
        &format!("Uploading segment {segment_number}..."),
        24,
    );
    let (total_events, _) = pipeline.upload_segment(&fights_data, false)?;

    emit_upload_progress(
        app_handle,
        "wcl-upload-progress",
        "upload",
        &format!("Batch {batch_number}/{total_batches}: uploaded {total_events} events"),
        24,
    );

    Ok(())
}

fn flush_live_buffer(
    app_handle: &AppHandle,
    session: &WclSession,
    runtime: &mut LiveUploadRuntime,
    buffered_lines: &mut Vec<String>,
    push_fight_if_needed: bool,
) -> Result<(), UploadError> {
    if !buffered_lines.is_empty() {
        runtime
            .parser
            .parse_lines(buffered_lines, runtime.upload_params.region)?;
    }
    let mut fights_data = runtime.parser.collect_fights(push_fight_if_needed)?;
    let original_fights = fights_data.fights.clone();

    let original_count = fights_data.fights.len();
    fights_data.fights.retain(is_encounter_fight_candidate);
    let filtered_count = fights_data.fights.len();
    if filtered_count != original_count {
        emit_upload_progress(
            app_handle,
            "wcl-live-upload-progress",
            "live",
            &format!("Encounter filter kept {filtered_count}/{original_count} fights"),
            34,
        );
    }

    if fights_data.fights.is_empty() && !original_fights.is_empty() {
        let non_challenge_fights = original_fights
            .iter()
            .filter(|fight| !fight.events_string.contains("CHALLENGE_MODE_START"))
            .cloned()
            .collect::<Vec<ParserFight>>();

        fights_data.fights = if non_challenge_fights.is_empty() {
            original_fights
        } else {
            non_challenge_fights
        };

        emit_upload_progress(
            app_handle, "wcl-live-upload-progress",  "live",
            "Encounter markers are missing from this batch. Using fallback fight selection to continue uploading.",
            34,
        );
    }

    if fights_data.fights.is_empty() {
        runtime.parser.clear_fights()?;
        buffered_lines.clear();
        runtime.last_flush_at = Instant::now();
        return Ok(());
    }

    emit_upload_progress(
        app_handle,
        "wcl-live-upload-progress",
        "live",
        &format!(
            "Live flush encounter fights: {} (pushFightIfNeeded={})",
            fights_data.fights.len(),
            push_fight_if_needed
        ),
        33,
    );

    let code = runtime
        .report_code
        .as_ref()
        .ok_or_else(|| UploadError::Message("Live upload missing report code".to_string()))?;

    let (total_events, _) = UploadPipeline::new(
        session,
        &mut runtime.parser,
        code,
        &mut runtime.segment_id,
        &mut runtime.last_master_ids,
        None,
    )
    .upload_segment(&fights_data, false)?;

    runtime.total_uploaded_lines += buffered_lines.len() as u64;
    buffered_lines.clear();
    runtime.last_flush_at = Instant::now();

    emit_upload_progress(
        app_handle,
        "wcl-live-upload-progress",
        "live",
        &format!(
            "Uploaded live segment with {total_events} events. Total lines sent: {}",
            runtime.total_uploaded_lines
        ),
        60,
    );

    Ok(())
}

fn read_live_log_lines(
    wow_folder: &str,
    log_path: &mut PathBuf,
    file_offset: &mut u64,
    retired_log_paths: &mut HashSet<PathBuf>,
    buffered_lines: &mut Vec<String>,
) -> Result<bool, UploadError> {
    let next_log = next_live_log_path(wow_folder, log_path, retired_log_paths)?;
    let remaining = match open_current_live_log(log_path, file_offset, next_log.is_some())? {
        Some(mut reader) => append_live_log_batch(
            &mut reader,
            file_offset,
            buffered_lines,
            LIVE_MAX_READ_LINES_PER_POLL,
        )?,
        None => LIVE_MAX_READ_LINES_PER_POLL,
    };

    let Some(next_log) = next_log.filter(|_| remaining > 0) else {
        return Ok(false);
    };
    let mut next_offset = 0;
    let Some(mut reader) = open_live_log(&next_log, &mut next_offset)? else {
        return Ok(false);
    };
    // A partial tail is not a reason to wait on a file WoW has rotated away from.
    append_live_log_batch(&mut reader, &mut next_offset, buffered_lines, remaining)?;
    retired_log_paths.insert(std::mem::replace(log_path, next_log));
    *file_offset = next_offset;
    Ok(true)
}

fn next_live_log_path(
    wow_folder: &str,
    log_path: &Path,
    retired_log_paths: &HashSet<PathBuf>,
) -> Result<Option<PathBuf>, UploadError> {
    let logs_directory = build_combat_log_directory_path(wow_folder);
    find_latest_combat_log_excluding(&logs_directory, retired_log_paths)
        .map(|latest| latest.filter(|latest_path| latest_path != log_path))
        .map_err(UploadError::Message)
}

fn open_live_log(path: &Path, offset: &mut u64) -> io::Result<Option<BufReader<File>>> {
    match open_log_tail(path, offset) {
        Ok(reader) => Ok(Some(reader)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn open_current_live_log(
    path: &Path,
    offset: &mut u64,
    rotating: bool,
) -> io::Result<Option<BufReader<File>>> {
    if rotating && std::fs::metadata(path).is_ok_and(|metadata| *offset >= metadata.len()) {
        return Ok(None);
    }
    open_live_log(path, offset)
}

fn append_live_log_batch(
    reader: &mut impl BufRead,
    file_offset: &mut u64,
    buffered_lines: &mut Vec<String>,
    limit: usize,
) -> io::Result<usize> {
    let mut buffer = Vec::new();
    for lines_read in 0..limit {
        let Some(line) = read_complete_log_line(reader, &mut buffer, file_offset)? else {
            return Ok(limit - lines_read);
        };
        buffered_lines.push(line.to_string());
    }
    Ok(0)
}

struct LiveLogSnapshot {
    reader: Take<BufReader<File>>,
    offset: u64,
}

impl LiveLogSnapshot {
    fn capture(reader: BufReader<File>, offset: u64) -> io::Result<Self> {
        let remaining_bytes = reader.get_ref().metadata()?.len().saturating_sub(offset);
        Ok(Self {
            reader: reader.take(remaining_bytes),
            offset,
        })
    }
}

fn capture_live_log_snapshots(
    wow_folder: &str,
    log_path: &Path,
    mut file_offset: u64,
    retired_log_paths: &HashSet<PathBuf>,
) -> Result<impl Iterator<Item = LiveLogSnapshot>, UploadError> {
    let next_log = next_live_log_path(wow_folder, log_path, retired_log_paths)?;
    let current = open_current_live_log(log_path, &mut file_offset, next_log.is_some())?
        .map(|reader| LiveLogSnapshot::capture(reader, file_offset))
        .transpose()?;
    let next = if let Some(path) = next_log {
        let mut next_offset = 0;
        open_live_log(&path, &mut next_offset)?
            .map(|reader| LiveLogSnapshot::capture(reader, next_offset))
            .transpose()?
    } else {
        None
    };
    Ok(current.into_iter().chain(next))
}

fn flush_stopped_live_log(
    snapshots: impl Iterator<Item = LiveLogSnapshot>,
    buffered_lines: &mut Vec<String>,
    mut flush: impl FnMut(&mut Vec<String>, bool) -> Result<(), UploadError>,
) -> Result<(), UploadError> {
    for mut snapshot in snapshots {
        loop {
            if buffered_lines.len() >= BATCH_SIZE {
                flush(buffered_lines, false)?;
            }
            let remaining = append_live_log_batch(
                &mut snapshot.reader,
                &mut snapshot.offset,
                buffered_lines,
                BATCH_SIZE - buffered_lines.len(),
            )?;
            if remaining > 0 {
                break;
            }
        }
    }
    flush(buffered_lines, true)
}

fn count_file_lines(path: &Path, cancel_flag: &Arc<AtomicBool>) -> Result<u64, UploadError> {
    let file = File::open(path)?;
    let mut reader = BufReader::new(file);
    let mut line = String::new();
    let mut count: u64 = 0;

    loop {
        check_cancelled(cancel_flag)?;
        line.clear();
        if reader.read_line(&mut line)? == 0 {
            break;
        }
        count += 1;
    }

    Ok(count)
}

pub(crate) fn resolve_client_version() -> String {
    if let Ok(env_value) = std::env::var("WCL_CLIENT_VERSION") {
        let trimmed = env_value.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }

    if let Ok(version) = fetch_latest_archon_version() {
        return version;
    }

    CLIENT_VERSION_FALLBACK.to_string()
}

fn fetch_latest_archon_version() -> Result<String, UploadError> {
    #[derive(Deserialize)]
    struct LatestRelease {
        name: String,
    }

    let client = Client::builder().timeout(Duration::from_secs(10)).build()?;
    let response = client
        .get("https://api.github.com/repos/RPGLogs/Uploaders-archon/releases/latest")
        .header("Accept", "application/vnd.github+json")
        .header("User-Agent", "floorpov-wcl-upload")
        .send()?;

    if !response.status().is_success() {
        return Err(UploadError::Message(
            "Failed to fetch latest Archon version".to_string(),
        ));
    }

    let payload = response.json::<LatestRelease>()?;
    let version = payload.name.trim();
    if version.is_empty() {
        return Err(UploadError::Message(
            "Latest Archon version response was empty".to_string(),
        ));
    }

    Ok(version.to_string())
}

fn sleep_with_backoff(attempt: u8) {
    let exponential = 2_u64.pow(attempt as u32);
    let delay = RETRY_BASE_DELAY_MS.saturating_mul(exponential);
    thread::sleep(Duration::from_millis(delay));
}

#[cfg(test)]
mod tests {
    use super::{
        begin_scan_session, begin_upload_session, cancel_wcl_log_scan, cancel_wcl_upload,
        capture_live_log_snapshots, check_cancelled, clear_scan, end_scan_session,
        end_upload_session, file_modified_at_ms, flush_stopped_live_log, get_scan,
        read_live_log_lines, read_scan_batches, run_live_report, run_scan_task,
        selected_fight_keys_for_request, validate_wcl_upload_scan, AtomicBool, Ordering,
        StartWclUploadRequest, UploadError, WclLogScanResponse, WclScanSession,
        LIVE_MAX_READ_LINES_PER_POLL,
    };
    use floorpov_wcl::{fight_selection_key, ParserFight};
    use std::cell::RefCell;
    use std::collections::HashSet;
    use std::fs::{self, OpenOptions};
    use std::io::Write;
    use std::sync::Mutex;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    static SCAN_TEST: Mutex<()> = Mutex::new(());

    fn live_log_directory(label: &str) -> std::path::PathBuf {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let logs = std::env::temp_dir()
            .join(format!("floorpov-live-{label}-{unique}"))
            .join("Logs");
        fs::create_dir_all(&logs).unwrap();
        logs
    }

    fn scan_incomplete_activity(
        cancel_flag: &AtomicBool,
        on_parse: impl Fn(),
    ) -> Result<WclScanSession, UploadError> {
        let log = concat!(
            "7/17/2026 18:16:18.128  ENCOUNTER_START,42,Queen,16,20,1\n",
            "7/17/2026 18:16:19.128  SPELL_DAMAGE,1"
        );
        let scan = read_scan_batches(
            log.as_bytes(),
            cancel_flag,
            |batch| {
                assert_eq!(batch.join("\n"), log);
                on_parse();
                Ok(vec![serde_json::from_value(serde_json::json!({
                    "eventCount": 2, "eventsString": "0,SPELL_DAMAGE"
                }))?])
            },
            |_| panic!("the incomplete activity should flush only at EOF"),
        )?;
        let (groups, activity_fight_keys) = scan.finish();
        Ok(WclScanSession {
            response: WclLogScanResponse {
                scan_id: "scan-incomplete".into(),
                file_name: "WoWCombatLog.txt".into(),
                file_size_bytes: log.len() as u64,
                modified_at_ms: 0,
                groups,
            },
            canonical_path: "WoWCombatLog.txt".into(),
            activity_fight_keys,
        })
    }

    #[test]
    fn cancellation_during_the_final_batch_or_before_publication_allows_a_retry() {
        let _guard = SCAN_TEST.lock().unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        runtime.block_on(async {
            let cancelled = run_scan_task(|flag| {
                let result = scan_incomplete_activity(&flag, || cancel_wcl_log_scan().unwrap());
                assert!(matches!(result, Err(UploadError::Cancelled)));
                result
            })
            .await;
            assert_eq!(cancelled.unwrap_err(), UploadError::Cancelled.to_string());
            assert!(get_scan("scan-incomplete").is_err());

            let late_result = run_scan_task(|flag| {
                let session = scan_incomplete_activity(&flag, || {})?;
                cancel_wcl_log_scan().unwrap();
                Ok(session)
            })
            .await;
            assert_eq!(late_result.unwrap_err(), UploadError::Cancelled.to_string());
            assert!(get_scan("scan-incomplete").is_err());

            let retry = run_scan_task(|flag| scan_incomplete_activity(&flag, || {}))
                .await
                .unwrap();
            let groups = serde_json::to_value(&retry.groups).unwrap();
            assert_eq!(groups[0]["title"], "Queen");
            assert_eq!(groups[0]["activities"][0]["status"], "incomplete");
            assert!(get_scan(&retry.scan_id).is_ok());
            cancel_wcl_log_scan().unwrap();
            assert!(get_scan(&retry.scan_id).is_err());
        });
    }

    #[test]
    fn a_panicked_scan_releases_its_slot() {
        let _guard = SCAN_TEST.lock().unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        runtime.block_on(async {
            let error = run_scan_task(|_| panic!("synthetic scan failure"))
                .await
                .unwrap_err();
            assert!(error.starts_with("Combat-log scan task failed:"));
            run_scan_task(|flag| scan_incomplete_activity(&flag, || {}))
                .await
                .unwrap();
            clear_scan().unwrap();
        });
    }

    #[test]
    fn upload_selects_only_scanned_fights_and_rejects_a_replaced_log() {
        let _guard = SCAN_TEST.lock().unwrap();
        let logs = live_log_directory("scan");
        let log = logs.join("WoWCombatLog.txt");
        let lines = [
            "7/17/2026 18:16:18.128  ENCOUNTER_START,42,Queen,16,20,1",
            "7/17/2026 18:16:21.128  ENCOUNTER_END,42,Queen,16,20,0",
            "7/17/2026 18:17:18.128  ENCOUNTER_START,42,Queen,16,20,1",
            "7/17/2026 18:17:21.128  ENCOUNTER_END,42,Queen,16,20,1",
        ]
        .map(String::from);
        fs::write(&log, lines.join("\n")).unwrap();
        let metadata = fs::metadata(&log).unwrap();
        let cancel_flag = begin_scan_session().unwrap();
        let mut keys = Vec::new();
        let scan = read_scan_batches(
            std::io::BufReader::new(fs::File::open(&log).unwrap()),
            &cancel_flag,
            |batch| {
                let fight: ParserFight = serde_json::from_value(serde_json::json!({
                    "eventCount": 2, "eventsString": batch.join("\n")
                }))?;
                keys.push(fight_selection_key(&fight));
                Ok(vec![fight])
            },
            |_| {},
        )
        .unwrap();
        assert_eq!(keys.len(), 2);
        let (groups, activity_fight_keys) = scan.finish();
        end_scan_session(Ok(WclScanSession {
            response: WclLogScanResponse {
                scan_id: "scan-test".into(),
                file_name: "WoWCombatLog.txt".into(),
                file_size_bytes: metadata.len(),
                modified_at_ms: file_modified_at_ms(&metadata).unwrap(),
                groups,
            },
            canonical_path: log.canonicalize().unwrap().to_string_lossy().into_owned(),
            activity_fight_keys,
        }))
        .unwrap();
        let mut request = StartWclUploadRequest {
            log_file_path: log.to_string_lossy().into_owned(),
            scan_id: Some("scan-test".into()),
            selected_activity_ids: vec![],
            description: None,
            region: 1,
            visibility: 1,
            guild_id: None,
        };
        assert_eq!(
            validate_wcl_upload_scan(&request).unwrap_err(),
            "Select at least one activity before uploading"
        );
        for invalid in ["activity-unknown", ""] {
            request.selected_activity_ids = vec!["activity-0".into(), invalid.into()];
            assert_eq!(
                validate_wcl_upload_scan(&request).unwrap_err(),
                "The selected activities are no longer available. Scan the file again."
            );
        }
        for (index, key) in keys.into_iter().enumerate() {
            request.selected_activity_ids = vec![format!("activity-{index}")];
            assert_eq!(
                selected_fight_keys_for_request(&request).unwrap(),
                HashSet::from([key])
            );
        }
        validate_wcl_upload_scan(&request).unwrap();

        fs::rename(&log, logs.join("original.txt")).unwrap();
        fs::write(&log, &lines[0]).unwrap();
        OpenOptions::new()
            .write(true)
            .open(&log)
            .unwrap()
            .set_modified(metadata.modified().unwrap())
            .unwrap();
        assert_eq!(
            selected_fight_keys_for_request(&request).unwrap_err(),
            "The combat log changed since scanning. Scan it again before uploading."
        );
        clear_scan().unwrap();
        fs::remove_dir_all(logs.parent().unwrap()).unwrap();
    }

    #[test]
    fn live_reader_drains_complete_old_lines_then_rotates_past_a_partial_tail() {
        let logs = live_log_directory("rotation");
        let mut current_log = logs.join("WoWCombatLog-old.txt");
        let old_log = current_log.clone();
        let new_log = logs.join("WoWCombatLog-new.txt");
        let mut first_lines = "old complete\n".repeat(LIVE_MAX_READ_LINES_PER_POLL);
        first_lines.push_str("last complete\nold unfinished");
        fs::write(&current_log, &first_lines).unwrap();
        fs::write(&new_log, "new complete\nnew incom").unwrap();
        OpenOptions::new()
            .write(true)
            .open(&current_log)
            .unwrap()
            .set_modified(UNIX_EPOCH + Duration::from_secs(1_000_000_000))
            .unwrap();
        OpenOptions::new()
            .write(true)
            .open(&new_log)
            .unwrap()
            .set_modified(UNIX_EPOCH + Duration::from_secs(1_000_000_001))
            .unwrap();

        let mut offset = 0;
        let mut retired_log_paths = HashSet::new();
        let mut lines = Vec::new();
        let wow_folder = logs.to_str().unwrap();
        assert!(!read_live_log_lines(
            wow_folder,
            &mut current_log,
            &mut offset,
            &mut retired_log_paths,
            &mut lines
        )
        .unwrap());
        assert_eq!(lines, vec!["old complete"; LIVE_MAX_READ_LINES_PER_POLL]);
        assert_ne!(current_log, new_log);
        lines.clear();
        assert!(read_live_log_lines(
            wow_folder,
            &mut current_log,
            &mut offset,
            &mut retired_log_paths,
            &mut lines
        )
        .unwrap());
        assert_eq!(lines, ["last complete", "new complete"]);
        assert_eq!(current_log, new_log);

        OpenOptions::new()
            .append(true)
            .open(new_log)
            .unwrap()
            .write_all(b"plete\r\n")
            .unwrap();
        assert!(!read_live_log_lines(
            wow_folder,
            &mut current_log,
            &mut offset,
            &mut retired_log_paths,
            &mut lines
        )
        .unwrap());
        assert!(!read_live_log_lines(
            wow_folder,
            &mut current_log,
            &mut offset,
            &mut retired_log_paths,
            &mut lines
        )
        .unwrap());
        assert_eq!(lines, ["last complete", "new complete", "new incomplete"]);

        let mut late_writer = OpenOptions::new().append(true).open(old_log).unwrap();
        late_writer.write_all(b"\n").unwrap();
        late_writer
            .set_modified(SystemTime::now() + Duration::from_secs(10))
            .unwrap();
        assert!(!read_live_log_lines(
            wow_folder,
            &mut current_log,
            &mut offset,
            &mut retired_log_paths,
            &mut lines
        )
        .unwrap());
        assert_eq!(lines, ["last complete", "new complete", "new incomplete"]);
        drop(late_writer);
        fs::remove_dir_all(logs.parent().unwrap()).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn live_reader_does_not_reopen_a_drained_locked_log_when_it_rotates() {
        use std::os::windows::fs::OpenOptionsExt;

        let logs = live_log_directory("locked-log");
        let mut current_log = logs.join("WoWCombatLog-old.txt");
        fs::write(&current_log, b"already sent\n").unwrap();
        let mut offset = fs::metadata(&current_log).unwrap().len();
        let blocker = OpenOptions::new()
            .write(true)
            .share_mode(0)
            .open(&current_log)
            .unwrap();
        blocker
            .set_modified(UNIX_EPOCH + Duration::from_secs(1_000_000_000))
            .unwrap();
        assert!(fs::File::open(&current_log).is_err());
        let next_log = logs.join("WoWCombatLog-new.txt");
        fs::write(&next_log, b"new line\n").unwrap();
        let mut lines = Vec::new();

        assert!(read_live_log_lines(
            logs.to_str().unwrap(),
            &mut current_log,
            &mut offset,
            &mut HashSet::new(),
            &mut lines
        )
        .unwrap());
        assert_eq!(lines, ["new line"]);
        assert_eq!(current_log, next_log);
        drop(blocker);
        fs::remove_dir_all(logs.parent().unwrap()).unwrap();
    }

    #[test]
    fn live_reader_waits_for_the_next_log_if_the_current_log_is_removed() {
        let logs = live_log_directory("replacement");
        let mut current_log = logs.join("WoWCombatLog-old.txt");
        fs::write(&current_log, b"already sent\n").unwrap();
        let mut offset = fs::metadata(&current_log).unwrap().len();
        fs::remove_file(&current_log).unwrap();
        let mut retired_log_paths = HashSet::new();
        let mut lines = Vec::new();
        let wow_folder = logs.to_str().unwrap();

        assert!(!read_live_log_lines(
            wow_folder,
            &mut current_log,
            &mut offset,
            &mut retired_log_paths,
            &mut lines
        )
        .unwrap());
        assert!(lines.is_empty());

        let next_log = logs.join("WoWCombatLog-new.txt");
        fs::write(&next_log, b"new line\n").unwrap();
        assert!(read_live_log_lines(
            wow_folder,
            &mut current_log,
            &mut offset,
            &mut retired_log_paths,
            &mut lines
        )
        .unwrap());
        assert_eq!(lines, ["new line"]);
        assert_eq!(current_log, next_log);
        fs::remove_dir_all(logs.parent().unwrap()).unwrap();
    }

    #[test]
    fn live_stop_drains_complete_disk_lines_appended_during_a_send_without_chasing_appends() {
        let logs = live_log_directory("stop");
        let mut current_log = logs.join("WoWCombatLog.txt");
        let existing_line = "written before live upload\n";
        fs::write(&current_log, existing_line).unwrap();
        let mut offset = existing_line.len() as u64;
        let mut writer = OpenOptions::new().append(true).open(&current_log).unwrap();
        writer.write_all(b"in-flight line\n").unwrap();

        let mut buffered_lines = Vec::new();
        let mut retired_log_paths = HashSet::new();
        let mut sent_lines = Vec::new();
        let stop_requested = AtomicBool::new(false);
        let mut report_closed = false;
        let wow_folder = logs.to_str().unwrap();
        run_live_report(
            &stop_requested,
            |final_batch| {
                if final_batch {
                    let snapshots = capture_live_log_snapshots(
                        wow_folder,
                        &current_log,
                        offset,
                        &retired_log_paths,
                    )?;
                    writer.write_all(b"finishes late\nwritten after stop\n")?;
                    return flush_stopped_live_log(
                        snapshots,
                        &mut buffered_lines,
                        |lines, final_batch| {
                            assert!(final_batch);
                            sent_lines.append(lines);
                            Ok(())
                        },
                    );
                }

                read_live_log_lines(
                    wow_folder,
                    &mut current_log,
                    &mut offset,
                    &mut retired_log_paths,
                    &mut buffered_lines,
                )?;
                writer.write_all(b"written during send\npartial ")?;
                stop_requested.store(true, Ordering::SeqCst);
                sent_lines.append(&mut buffered_lines);
                Ok(())
            },
            || {
                report_closed = true;
                Ok(())
            },
        )
        .unwrap();

        assert!(report_closed);
        assert_eq!(sent_lines, ["in-flight line", "written during send"]);
        drop(writer);
        fs::remove_dir_all(logs.parent().unwrap()).unwrap();
    }

    #[test]
    fn live_stop_sends_the_final_batch_before_closing_the_report() {
        let stop_requested = AtomicBool::new(true);
        let requests = RefCell::new(Vec::new());

        run_live_report(
            &stop_requested,
            |final_batch| {
                assert!(final_batch);
                requests.borrow_mut().push("final batch");
                Ok(())
            },
            || {
                requests.borrow_mut().push("close report");
                Ok(())
            },
        )
        .unwrap();

        assert_eq!(*requests.borrow(), ["final batch", "close report"]);
    }

    #[test]
    fn live_stop_while_sending_finishes_that_send_then_finalizes() {
        let stop_requested = AtomicBool::new(false);
        let requests = RefCell::new(Vec::new());

        run_live_report(
            &stop_requested,
            |final_batch| {
                if final_batch {
                    requests.borrow_mut().push("final batch");
                } else {
                    assert!(!stop_requested.swap(true, Ordering::SeqCst));
                    requests.borrow_mut().push("in-flight batch sent");
                }
                Ok(())
            },
            || {
                requests.borrow_mut().push("close report");
                Ok(())
            },
        )
        .unwrap();

        assert_eq!(
            *requests.borrow(),
            ["in-flight batch sent", "final batch", "close report"]
        );
    }

    #[test]
    fn regular_upload_still_observes_cancellation() {
        let cancelled = begin_upload_session().unwrap();
        let result = cancel_wcl_upload().map(|()| check_cancelled(&cancelled));
        end_upload_session();
        assert!(matches!(result, Ok(Err(UploadError::Cancelled))));
    }

    #[test]
    fn live_final_send_failure_still_attempts_to_close_the_report() {
        let stop_requested = AtomicBool::new(true);
        let mut closed = false;

        let result = run_live_report(
            &stop_requested,
            |_| Err(UploadError::Message("send failed".to_string())),
            || {
                closed = true;
                Ok(())
            },
        );

        assert!(closed);
        assert_eq!(result.unwrap_err().to_string(), "send failed");
    }
}
