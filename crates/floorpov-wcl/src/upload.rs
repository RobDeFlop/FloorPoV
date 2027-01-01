//! File uploads and segment delivery shared with live reports.

use std::collections::HashSet;
use std::io::BufRead;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::{
    build_fights_payload, build_master_table_payload, ends_activity_boundary, fight_selection_key,
    starts_activity_boundary, AddSegmentRequest, CollectFightsResponse, CollectMasterInfoResponse,
    CreateReportRequest, UploadError,
};

pub const BATCH_SIZE: usize = 100_000;

pub fn check_cancelled(cancel_flag: &AtomicBool) -> Result<(), UploadError> {
    if cancel_flag.load(Ordering::SeqCst) {
        Err(UploadError::Cancelled)
    } else {
        Ok(())
    }
}

pub trait UploadParser {
    fn parse_lines(&mut self, lines: &[String], selected_region: u8) -> Result<(), UploadError>;
    fn collect_fights(
        &mut self,
        push_fight_if_needed: bool,
    ) -> Result<CollectFightsResponse, UploadError>;
    fn collect_master_info(&mut self) -> Result<CollectMasterInfoResponse, UploadError>;
    fn clear_fights(&mut self) -> Result<(), UploadError>;
}

pub trait ReportTransport {
    fn create_report(&self, request: &CreateReportRequest) -> Result<String, UploadError>;
    fn set_master_table(
        &self,
        report_code: &str,
        segment_id: u64,
        zip_bytes: Vec<u8>,
    ) -> Result<(), UploadError>;
    fn add_segment(&self, request: AddSegmentRequest) -> Result<u64, UploadError>;
    fn terminate_report(&self, report_code: &str) -> Result<(), UploadError>;
}

#[derive(PartialEq, Eq)]
struct MasterIds {
    actor: i64,
    ability: i64,
    tuple: i64,
    pet: i64,
}

pub struct ReportSegments {
    code: String,
    next_id: u64,
    last_master_ids: Option<MasterIds>,
}

impl ReportSegments {
    pub fn new(code: String) -> Self {
        Self {
            code,
            next_id: 1,
            last_master_ids: None,
        }
    }

    /// Live stop drains pending fights rather than cancelling sends.
    pub fn send_live(
        &mut self,
        session: &dyn ReportTransport,
        parser: &mut dyn UploadParser,
        fights: &CollectFightsResponse,
    ) -> Result<u64, UploadError> {
        self.send(session, parser, fights, || Ok(()), |_| {})
    }

    fn send(
        &mut self,
        session: &dyn ReportTransport,
        parser: &mut dyn UploadParser,
        fights: &CollectFightsResponse,
        check: impl Fn() -> Result<(), UploadError>,
        prepared: impl FnOnce(bool),
    ) -> Result<u64, UploadError> {
        check()?;
        let master = parser.collect_master_info()?;
        let ids = MasterIds {
            actor: master.last_assigned_actor_id,
            ability: master.last_assigned_ability_id,
            tuple: master.last_assigned_tuple_id,
            pet: master.last_assigned_pet_id,
        };
        let changed = self.last_master_ids.as_ref() != Some(&ids);
        prepared(changed);
        check()?;
        if changed {
            check()?;
            let payload =
                build_master_table_payload(&master, fights.log_version, fights.game_version)?;
            session.set_master_table(&self.code, self.next_id, payload)?;
            self.last_master_ids = Some(ids);
        }
        check()?;
        let total_events = fights.fights.iter().map(|fight| fight.event_count).sum();
        self.next_id = session.add_segment(AddSegmentRequest {
            report_code: self.code.clone(),
            segment_id: self.next_id,
            start_time: fights.start_time,
            end_time: fights.end_time,
            mythic: fights.mythic,
            // Both file and live batches use the non-real-time submission format.
            is_live_log: false,
            zip_bytes: build_fights_payload(fights)?,
        })?;
        parser.clear_fights()?;
        Ok(total_events)
    }
}

pub struct FileUpload<'a> {
    pub file_name: String,
    pub parser_version: u32,
    pub description: String,
    pub region: u8,
    pub visibility: u8,
    pub guild_id: Option<u32>,
    pub total_lines: u64,
    pub selected_fight_keys: HashSet<String>,
    pub cancel_flag: &'a AtomicBool,
}

impl FileUpload<'_> {
    /// Returns the report code only after the server accepts termination.
    pub fn run(
        self,
        reader: impl BufRead,
        session: &dyn ReportTransport,
        parser: &mut dyn UploadParser,
        mut progress: impl FnMut(&str, &str, u8),
    ) -> Result<String, UploadError> {
        let total_lines = self.total_lines;
        let total_batches = (total_lines as usize).div_ceil(BATCH_SIZE);
        let mut batch_number = 0;
        let mut processed_lines = 0u64;
        let mut report: Option<ReportSegments> = None;
        let check = || check_cancelled(self.cancel_flag);
        let process = |_: &mut (), lines: &[String], progress_bytes: Option<u64>| {
            check()?;
            batch_number += 1;
            parser.parse_lines(lines, self.region)?;
            let mut fights = parser.collect_fights(true)?;
            fights.fights.retain(|fight| {
                self.selected_fight_keys
                    .contains(&fight_selection_key(fight))
            });
            if fights.fights.is_empty() {
                parser.clear_fights()?;
                progress(
                    "parse",
                    &format!("Batch {batch_number}/{total_batches}: no fights found yet"),
                    20,
                );
            } else {
                let segments = match &mut report {
                    Some(segments) => segments,
                    None => {
                        check()?;
                        progress("report", "Creating WarcraftLogs report...", 21);
                        let code = session.create_report(&CreateReportRequest {
                            file_name: self.file_name.clone(),
                            parser_version: self.parser_version,
                            start_time: fights.start_time,
                            end_time: fights.end_time,
                            description: self.description.clone(),
                            region: self.region,
                            visibility: self.visibility,
                            guild_id: self.guild_id,
                        })?;
                        progress("report", &format!("Created report {code}"), 22);
                        report.insert(ReportSegments::new(code))
                    }
                };
                let id = segments.next_id;
                let events = segments.send(session, parser, &fights, check, |changed| {
                    let message = if changed {
                        format!("Uploading master table for segment {id}...")
                    } else {
                        format!("Master table unchanged for segment {id}")
                    };
                    progress("master", &message, 23);
                    progress("segment", &format!("Uploading segment {id}..."), 24);
                })?;
                progress(
                    "upload",
                    &format!("Batch {batch_number}/{total_batches}: uploaded {events} events"),
                    24,
                );
            }
            processed_lines += lines.len() as u64;
            if progress_bytes.is_some() {
                let percent = if total_lines == 0 {
                    90
                } else {
                    let fraction = (processed_lines as f64 / total_lines as f64).clamp(0.0, 1.0);
                    14 + (fraction * 82.0) as u8
                };
                progress(
                    "upload",
                    &format!("Processed {processed_lines}/{total_lines} lines"),
                    percent.min(96),
                );
            }
            Ok(())
        };
        read_batches(reader, self.cancel_flag, &mut (), |_, _| {}, process)?;
        let report = report.ok_or_else(|| {
            UploadError::Message("No fights found in combat log. Nothing was uploaded.".to_string())
        })?;
        check()?;
        progress("finalize", "Finalizing WarcraftLogs report...", 98);
        session.terminate_report(&report.code)?;
        progress("done", "Upload complete", 100);
        Ok(report.code)
    }
}

// Observe starts only after flushing the previous batch. Only ends and size limits report progress.
pub(super) fn read_batches<T>(
    mut reader: impl BufRead,
    cancel_flag: &AtomicBool,
    state: &mut T,
    mut observe: impl FnMut(&mut T, &str),
    mut process: impl FnMut(&mut T, &[String], Option<u64>) -> Result<(), UploadError>,
) -> Result<(), UploadError> {
    let mut batch = Vec::with_capacity(BATCH_SIZE);
    let mut line = String::new();
    let mut processed_bytes = 0u64;
    loop {
        check_cancelled(cancel_flag)?;
        line.clear();
        let bytes_read = reader.read_line(&mut line)?;
        if bytes_read == 0 {
            if !batch.is_empty() {
                process(state, &batch, None)?;
            }
            return Ok(());
        }
        processed_bytes = processed_bytes.saturating_add(bytes_read as u64);
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if starts_activity_boundary(trimmed) && !batch.is_empty() {
            process(state, &batch, None)?;
            batch.clear();
        }
        observe(state, trimmed);
        batch.push(trimmed.to_string());
        if ends_activity_boundary(trimmed) || batch.len() >= BATCH_SIZE {
            process(state, &batch, Some(processed_bytes))?;
            batch.clear();
        }
    }
}

#[cfg(test)]
mod tests;
