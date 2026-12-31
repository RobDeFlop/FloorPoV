use regex::Regex;
use reqwest::blocking::{
    multipart::{Form, Part},
    Client, RequestBuilder, Response,
};
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::BTreeSet;
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::UploadError;

const BASE_URL: &str = "https://www.warcraftlogs.com";
const CLIENT_VERSION_FALLBACK: &str = "9.0.1";
const CHROME_VERSION_FALLBACK: &str = "134.0.6998.205";
const ELECTRON_VERSION_FALLBACK: &str = "37.7.0";
const PARSER_VERSION_FALLBACK: u32 = 59;
const MAX_RETRIES: u8 = 3;
const RETRY_BASE_DELAY_MS: u64 = 1_000;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WclGuild {
    id: u32,
    name: String,
}

#[derive(Debug)]
pub struct ParserAssets {
    pub gamedata_code: String,
    pub parser_code: String,
    pub parser_version: u32,
}

pub struct AddSegmentRequest {
    pub report_code: String,
    pub segment_id: u64,
    pub start_time: i64,
    pub end_time: i64,
    pub mythic: i64,
    pub is_live_log: bool,
    pub zip_bytes: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct CreateReportRequest {
    pub file_name: String,
    pub parser_version: u32,
    pub start_time: i64,
    pub end_time: i64,
    pub description: String,
    pub region: u8,
    pub visibility: u8,
    pub guild_id: Option<u32>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LoginResponse {
    user: Option<LoginUser>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SidebarGuildsResponse {
    guilds: Option<SidebarGuildsContainer>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SidebarGuildsContainer {
    guilds_panel: Option<SidebarGuildsPanel>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SidebarGuildsPanel {
    #[serde(default)]
    sections: Vec<SidebarGuildSection>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SidebarGuildSection {
    header: Option<SidebarGuildHeader>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SidebarGuildHeader {
    id: Option<String>,
    title: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LoginUser {
    user_name: String,
}

#[derive(Debug, Deserialize)]
struct CreateReportResponse {
    code: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AddSegmentResponse {
    next_segment_id: Option<u64>,
}

impl AddSegmentResponse {
    fn next_segment_id(&self, current: u64) -> u64 {
        self.next_segment_id.unwrap_or(current + 1)
    }
}

#[derive(Clone)]
pub struct WclSession {
    client: Client,
    client_version: String,
    user_agent: String,
}

impl WclSession {
    pub fn new(client_version: String) -> Result<Self, UploadError> {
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

                    if let Some(delay) = retry_delay(attempt, Some(status)) {
                        thread::sleep(delay);
                        continue;
                    }

                    return Err(UploadError::HttpStatus {
                        request_label: request_label.to_string(),
                        status: status.as_u16(),
                    });
                }
                Err(error) => {
                    if let Some(delay) = retry_delay(attempt, None) {
                        thread::sleep(delay);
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

    pub fn login(&self, email: &str, password: &str) -> Result<Option<String>, UploadError> {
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

    pub fn fetch_sidebar_guilds(&self) -> Result<Vec<WclGuild>, UploadError> {
        let response = self.request_with_retry("GET /user-sidebar/v2/", || {
            self.client
                .get(format!("{BASE_URL}/user-sidebar/v2/"))
                .header("User-Agent", &self.user_agent)
        })?;

        let payload = response.json::<SidebarGuildsResponse>()?;
        Ok(payload.into_guilds())
    }

    pub fn fetch_parser_assets(&self) -> Result<ParserAssets, UploadError> {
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
}

impl crate::ReportTransport for WclSession {
    fn create_report(&self, request: &CreateReportRequest) -> Result<String, UploadError> {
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

    fn set_master_table(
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

    fn add_segment(&self, request: AddSegmentRequest) -> Result<u64, UploadError> {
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
        Ok(payload.next_segment_id(request.segment_id))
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

pub fn resolve_client_version() -> String {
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

impl SidebarGuildsResponse {
    fn into_guilds(self) -> Vec<WclGuild> {
        let sections = self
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

        guilds
    }
}

fn retry_delay(attempt: u8, status: Option<StatusCode>) -> Option<Duration> {
    if attempt >= MAX_RETRIES
        || status.is_some_and(|status| {
            status != StatusCode::TOO_MANY_REQUESTS && !status.is_server_error()
        })
    {
        return None;
    }
    let exponential = 2_u64.pow(attempt as u32);
    let delay = RETRY_BASE_DELAY_MS.saturating_mul(exponential);
    Some(Duration::from_millis(delay))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sidebar_preserves_first_valid_guild_per_id_and_fills_empty_titles() {
        let response: SidebarGuildsResponse = serde_json::from_value(json!({
            "guilds": {"guildsPanel": {"sections": [
                {}, {"header": {"title": "No ID"}},
                {"header": {"id": "invalid"}},
                {"header": {"id": "42", "title": "  First  "}},
                {"header": {"id": "42", "title": "Duplicate"}},
                {"header": {"id": "7", "title": "  "}},
                {"header": {"id": "9"}}
            ]}}
        }))
        .unwrap();
        assert_eq!(
            serde_json::to_value(response.into_guilds()).unwrap(),
            json!([
                {"id": 42, "name": "First"},
                {"id": 7, "name": "Guild 7"},
                {"id": 9, "name": "Guild 9"}
            ])
        );
        let empty: SidebarGuildsResponse = serde_json::from_str("{}").unwrap();
        assert!(empty.into_guilds().is_empty());
    }

    #[test]
    fn segment_number_uses_server_value_or_advances_once() {
        for (payload, expected) in [
            (json!({"nextSegmentId": 9}), 9),
            (json!({}), 4),
            (json!({"nextSegmentId": null}), 4),
        ] {
            let response: AddSegmentResponse = serde_json::from_value(payload).unwrap();
            assert_eq!(response.next_segment_id(3), expected);
        }
    }

    #[test]
    fn send_errors_rate_limits_and_server_errors_retry_three_times() {
        for status in [
            None,
            Some(StatusCode::TOO_MANY_REQUESTS),
            Some(StatusCode::INTERNAL_SERVER_ERROR),
            Some(StatusCode::SERVICE_UNAVAILABLE),
        ] {
            assert_eq!(retry_delay(0, status), Some(Duration::from_secs(1)));
            assert_eq!(retry_delay(1, status), Some(Duration::from_secs(2)));
            assert_eq!(retry_delay(2, status), Some(Duration::from_secs(4)));
            assert_eq!(retry_delay(3, status), None);
        }
        for status in [
            StatusCode::FOUND,
            StatusCode::BAD_REQUEST,
            StatusCode::UNAUTHORIZED,
            StatusCode::FORBIDDEN,
            StatusCode::NOT_FOUND,
        ] {
            assert_eq!(retry_delay(0, Some(status)), None);
        }
    }
}
