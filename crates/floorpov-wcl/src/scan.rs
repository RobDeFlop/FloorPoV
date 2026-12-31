//! One active scan or published selection per desktop session.

use std::collections::{HashMap, HashSet};
use std::io::BufRead;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;

use crate::{
    check_cancelled, ends_activity_boundary, starts_activity_boundary, ActivityScan, ParserFight,
    UploadError, WclActivityGroup, BATCH_SIZE,
};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WclLogScanResponse {
    pub scan_id: String,
    pub file_name: String,
    pub file_size_bytes: u64,
    pub modified_at_ms: u64,
    pub groups: Vec<WclActivityGroup>,
}

pub struct LogFingerprint {
    pub canonical_path: String,
    pub file_size_bytes: u64,
    pub modified_at_ms: u64,
}

struct Selection {
    scan_id: String,
    fingerprint: LogFingerprint,
    activity_fight_keys: HashMap<String, Vec<String>>,
}

#[derive(Default)]
enum ScanState {
    #[default]
    Idle,
    Running(Arc<AtomicBool>),
    Published(Selection),
}

impl ScanState {
    fn selection(&self, scan_id: &str) -> Result<&Selection, String> {
        let Self::Published(selection) = self else {
            return Err("The combat-log scan has expired. Scan the file again.".into());
        };
        if selection.scan_id != scan_id {
            return Err(
                "The combat-log scan does not match this upload. Scan the file again.".into(),
            );
        }
        Ok(selection)
    }
}

#[derive(Default)]
pub struct ScanSessions {
    state: Mutex<ScanState>,
}

pub enum SelectionUse {
    Validate,
    Upload,
}

impl ScanSessions {
    fn lock(&self) -> Result<MutexGuard<'_, ScanState>, String> {
        self.state
            .lock()
            .map_err(|error| format!("Failed to lock scan state: {error}"))
    }

    pub fn begin(&self) -> Result<RunningScan<'_>, String> {
        let mut state = self.lock()?;
        if matches!(*state, ScanState::Running(_)) {
            return Err("A combat log scan is already in progress".into());
        }
        let cancel_flag = Arc::new(AtomicBool::new(false));
        *state = ScanState::Running(cancel_flag.clone());
        Ok(RunningScan {
            sessions: self,
            cancel_flag,
        })
    }

    pub fn cancel(&self) -> Result<(), String> {
        let mut state = self.lock()?;
        if let ScanState::Running(flag) = &*state {
            flag.store(true, Ordering::SeqCst);
        } else {
            *state = ScanState::Idle;
        }
        Ok(())
    }

    pub fn selected_fight_keys(
        &self,
        scan_id: Option<&str>,
        selected_activity_ids: &[String],
        fingerprint: impl FnOnce() -> Result<LogFingerprint, String>,
        usage: SelectionUse,
    ) -> Result<HashSet<String>, String> {
        let scan_id = scan_id.filter(|id| !id.is_empty()).ok_or_else(|| {
            "Scan the combat log and select at least one activity before uploading".to_string()
        })?;
        if selected_activity_ids.is_empty() {
            return Err("Select at least one activity before uploading".to_string());
        }

        self.lock()?.selection(scan_id)?;
        // Never hold the session lock across desktop file I/O. Recheck the ID before consuming.
        let current = fingerprint()?;
        let mut state = self.lock()?;
        let selection = state.selection(scan_id)?;
        let original = &selection.fingerprint;
        if current.canonical_path != original.canonical_path {
            return Err(
                "The selected combat log path changed since scanning. Scan it again.".into(),
            );
        }
        if current.file_size_bytes != original.file_size_bytes
            || current.modified_at_ms != original.modified_at_ms
        {
            return Err(
                "The combat log changed since scanning. Scan it again before uploading.".into(),
            );
        }
        let mut keys = HashSet::new();
        for activity_id in selected_activity_ids {
            let Some(activity_keys) = selection.activity_fight_keys.get(activity_id) else {
                return Err(
                    "The selected activities are no longer available. Scan the file again."
                        .to_string(),
                );
            };
            keys.extend(activity_keys.iter().cloned());
        }
        if matches!(usage, SelectionUse::Upload) {
            if keys.is_empty() {
                return Err("The selected activities contain no uploadable fights".into());
            }
            *state = ScanState::Idle;
        }
        Ok(keys)
    }
}

pub struct RunningScan<'a> {
    sessions: &'a ScanSessions,
    cancel_flag: Arc<AtomicBool>,
}

impl Drop for RunningScan<'_> {
    fn drop(&mut self) {
        if let Ok(mut state) = self.sessions.lock() {
            if matches!(&*state, ScanState::Running(flag) if Arc::ptr_eq(flag, &self.cancel_flag)) {
                *state = ScanState::Idle;
            }
        }
    }
}

impl<'a> RunningScan<'a> {
    pub fn check_cancelled(&self) -> Result<(), UploadError> {
        check_cancelled(&self.cancel_flag)
    }

    pub fn read(
        self,
        file_name: String,
        fingerprint: LogFingerprint,
        reader: impl BufRead,
        parse_batch: impl FnMut(&[String]) -> Result<Vec<ParserFight>, UploadError>,
        report_progress: impl FnMut(u64),
    ) -> Result<CompletedScan<'a>, UploadError> {
        let scan = read_scan_batches(reader, &self.cancel_flag, parse_batch, report_progress)?;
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
        Ok(CompletedScan {
            running: self,
            file_name,
            fingerprint,
            groups,
            activity_fight_keys,
        })
    }
}

pub struct CompletedScan<'a> {
    running: RunningScan<'a>,
    file_name: String,
    fingerprint: LogFingerprint,
    groups: Vec<WclActivityGroup>,
    activity_fight_keys: HashMap<String, Vec<String>>,
}

impl CompletedScan<'_> {
    pub fn publish(self) -> Result<WclLogScanResponse, String> {
        let mut state = self.running.sessions.lock()?;
        self.running
            .check_cancelled()
            .map_err(|error| error.to_string())?;
        let response = WclLogScanResponse {
            scan_id: next_scan_id(),
            file_name: self.file_name,
            file_size_bytes: self.fingerprint.file_size_bytes,
            modified_at_ms: self.fingerprint.modified_at_ms,
            groups: self.groups,
        };
        *state = ScanState::Published(Selection {
            scan_id: response.scan_id.clone(),
            fingerprint: self.fingerprint,
            activity_fight_keys: self.activity_fight_keys,
        });
        Ok(response)
    }
}

// A coarse or adjusted system clock must not let an old request match a later scan.
fn next_scan_id() -> String {
    use std::sync::atomic::AtomicU64;
    static NEXT: std::sync::LazyLock<AtomicU64> = std::sync::LazyLock::new(|| {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        AtomicU64::new(now.as_nanos() as u64)
    });
    format!("scan-{}", NEXT.fetch_add(1, Ordering::Relaxed))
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

#[cfg(test)]
mod tests;
