//! Live reports finish pending sends and drain a fixed snapshot on explicit stop.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::{
    is_encounter_fight_candidate, CreateReportRequest, ReportSegments, ReportTransport,
    UploadError, UploadParser, BATCH_SIZE,
};

const POLL_INTERVAL: Duration = Duration::from_secs(1);
const FLUSH_INTERVAL: Duration = Duration::from_secs(5);
pub const LIVE_MAX_READ_LINES_PER_POLL: usize = 4_000;

pub trait LiveLog {
    /// Append up to LIVE_MAX_READ_LINES_PER_POLL complete lines. Return true once
    /// the initial contents have been read or the log has rotated.
    fn poll(&mut self, lines: &mut Vec<String>) -> Result<bool, UploadError>;

    /// Fix all file boundaries before yielding any remaining complete lines.
    fn snapshot(self) -> Result<impl Iterator<Item = Result<String, UploadError>>, UploadError>;
}

pub enum LiveEvent<'a> {
    Progress {
        step: &'a str,
        message: &'a str,
        percent: u8,
    },
    ReportCreated {
        url: &'a str,
        code: &'a str,
    },
    CloseFailedAfterUploadError,
}

pub struct LiveUpload<'a> {
    pub file_name: String,
    pub parser_version: u32,
    pub description: String,
    pub region: u8,
    pub visibility: u8,
    pub guild_id: Option<u32>,
    pub include_existing_contents: bool,
    pub stop_requested: &'a AtomicBool,
}

impl LiveUpload<'_> {
    /// Returns no report if stopped before creation, otherwise waits for closure.
    pub fn run(
        self,
        log: impl LiveLog,
        session: &dyn ReportTransport,
        parser: &mut dyn UploadParser,
        mut emit: impl FnMut(LiveEvent<'_>),
    ) -> Result<Option<(String, String)>, UploadError> {
        let last_flush_at = Instant::now();
        // A live report needs a valid range before the first encounter exists.
        let start_time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_millis() as i64)
            .unwrap_or(0);
        emit(LiveEvent::Progress {
            step: "report",
            message: "Creating WarcraftLogs live report...",
            percent: 10,
        });
        if self.stop_requested.load(Ordering::SeqCst) {
            return Ok(None);
        }
        let code = session.create_report(&CreateReportRequest {
            file_name: self.file_name,
            parser_version: self.parser_version,
            start_time,
            end_time: start_time.saturating_add(1),
            description: self.description,
            region: self.region,
            visibility: self.visibility,
            guild_id: self.guild_id,
        })?;
        let url = format!("https://www.warcraftlogs.com/reports/{code}");
        emit(LiveEvent::Progress {
            step: "report",
            message: &format!("Live report created: {url}"),
            percent: 12,
        });
        emit(LiveEvent::ReportCreated {
            url: &url,
            code: &code,
        });
        emit(LiveEvent::Progress {
            step: "live",
            message: if self.include_existing_contents {
                "Live upload is active. Processing existing combat log contents..."
            } else {
                "Live upload is active. Waiting for new combat log lines..."
            },
            percent: 14,
        });

        let result = LiveReport {
            segments: ReportSegments::new(code.clone()),
            session,
            parser,
            region: self.region,
            last_flush_at,
            total_uploaded_lines: 0,
            progress: &mut |message, percent| {
                emit(LiveEvent::Progress {
                    step: "live",
                    message,
                    percent,
                })
            },
        }
        .follow(log, self.stop_requested, self.include_existing_contents);
        let close = session.terminate_report(&code);
        if let Err(error) = result {
            if close.is_err() {
                emit(LiveEvent::CloseFailedAfterUploadError);
            }
            return Err(error);
        }
        close?;
        Ok(Some((url, code)))
    }
}

struct LiveReport<'a> {
    segments: ReportSegments,
    session: &'a dyn ReportTransport,
    parser: &'a mut dyn UploadParser,
    region: u8,
    last_flush_at: Instant,
    total_uploaded_lines: u64,
    progress: &'a mut dyn FnMut(&str, u8),
}

impl LiveReport<'_> {
    fn follow(
        mut self,
        mut log: impl LiveLog,
        stop_requested: &AtomicBool,
        mut processing_existing: bool,
    ) -> Result<(), UploadError> {
        let mut lines = Vec::new();
        while !stop_requested.load(Ordering::SeqCst) {
            let caught_up = log.poll(&mut lines)?;
            if lines.len() >= BATCH_SIZE
                || (!lines.is_empty() && self.last_flush_at.elapsed() >= FLUSH_INTERVAL)
            {
                self.flush(&mut lines, false)?;
            }
            if processing_existing && caught_up {
                processing_existing = false;
                (self.progress)(
                    "Existing combat log contents processed. Waiting for new lines...",
                    30,
                );
            }
            if !stop_requested.load(Ordering::SeqCst) {
                std::thread::sleep(POLL_INTERVAL);
            }
        }

        // Capture after any in-flight send, before sending any of the drain batches.
        for line in log.snapshot()? {
            lines.push(line?);
            if lines.len() >= BATCH_SIZE {
                self.flush(&mut lines, false)?;
            }
        }
        // The parser may still hold an unfinished fight even with no new lines.
        self.flush(&mut lines, true)
    }

    fn flush(
        &mut self,
        buffered_lines: &mut Vec<String>,
        push_fight_if_needed: bool,
    ) -> Result<(), UploadError> {
        if !buffered_lines.is_empty() {
            self.parser.parse_lines(buffered_lines, self.region)?;
        }
        let mut fights_data = self.parser.collect_fights(push_fight_if_needed)?;
        let original_fights = fights_data.fights.clone();

        let original_count = fights_data.fights.len();
        fights_data.fights.retain(is_encounter_fight_candidate);
        let filtered_count = fights_data.fights.len();
        if filtered_count != original_count {
            (self.progress)(
                &format!("Encounter filter kept {filtered_count}/{original_count} fights"),
                34,
            );
        }

        if fights_data.fights.is_empty() && !original_fights.is_empty() {
            let non_challenge_fights = original_fights
                .iter()
                .filter(|fight| !fight.events_string.contains("CHALLENGE_MODE_START"))
                .cloned()
                .collect::<Vec<_>>();

            fights_data.fights = if non_challenge_fights.is_empty() {
                original_fights
            } else {
                non_challenge_fights
            };

            (self.progress)(
                concat!(
                    "Encounter markers are missing from this batch. ",
                    "Using fallback fight selection to continue uploading."
                ),
                34,
            );
        }

        if fights_data.fights.is_empty() {
            self.parser.clear_fights()?;
            buffered_lines.clear();
            self.last_flush_at = Instant::now();
            return Ok(());
        }

        (self.progress)(
            &format!(
                "Live flush encounter fights: {} (pushFightIfNeeded={})",
                fights_data.fights.len(),
                push_fight_if_needed
            ),
            33,
        );

        let total_events = self
            .segments
            .send_live(self.session, self.parser, &fights_data)?;
        self.total_uploaded_lines += buffered_lines.len() as u64;
        buffered_lines.clear();
        self.last_flush_at = Instant::now();

        (self.progress)(
            &format!(
                "Uploaded live segment with {total_events} events. Total lines sent: {}",
                self.total_uploaded_lines
            ),
            60,
        );

        Ok(())
    }
}

#[cfg(test)]
mod tests;
