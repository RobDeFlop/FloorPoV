mod naming;
mod notes;
pub use naming::rename_finalized_recording_if_named;
pub(crate) use naming::{rename_for_library, Naming};
pub use notes::{delete_recording_note, upsert_recording_note};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, VecDeque};
use std::fs::File;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

const RECORDING_METADATA_SCHEMA_VERSION: u32 = 2;
pub const MANUAL_MARKER_EVENT_TYPE: &str = "MANUAL_MARKER";
const MANUAL_MARKER_NAME_MAX_CHARS: usize = 64;
const MANUAL_MARKER_TIMESTAMP_EPSILON_SECONDS: f64 = 0.05;

const RECENT_RENAME_LIMIT: usize = 32;
static RECORDING_METADATA_UPDATE: Mutex<RecordingMetadataUpdate> =
    Mutex::new(RecordingMetadataUpdate {
        recent_renames: VecDeque::new(),
    });

pub struct RecordingMetadataUpdate {
    recent_renames: VecDeque<RecentRecordingRename>,
}

struct RecentRecordingRename {
    original: PathBuf,
    finalized: PathBuf,
    identity: crate::file::RecordingFileIdentity,
}

impl RecentRecordingRename {
    fn open_for_marker_edit(&self) -> Option<File> {
        let mut options = File::options();
        options.read(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};

            // A sidecar edit needs a stable path, not video bytes. Share the stamp
            // writer but exclude rename and deletion until the edit finishes.
            options.share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE);
        }
        let (file, _) = crate::file::open_library_recording(&self.finalized, options).ok()??;
        let identity = crate::file::recording_file_identity(&file).ok()?;
        (identity == self.identity).then_some(file)
    }
}

impl RecordingMetadataUpdate {
    pub fn write(
        &self,
        recording_path: &Path,
        metadata: &RecordingMetadata,
    ) -> Result<PathBuf, String> {
        write_recording_metadata(recording_path, metadata)
    }

    pub fn backup(&self, recording_path: &Path) -> Result<Option<PathBuf>, String> {
        backup_recording_metadata(recording_path)
    }

    pub fn delete(&self, recording_path: &Path) -> Result<(), String> {
        delete_recording_metadata(recording_path)
    }

    fn record_rename(
        &mut self,
        original: &Path,
        finalized: &Path,
        identity: crate::file::RecordingFileIdentity,
    ) {
        self.recent_renames
            .retain(|rename| rename.original != original);
        if self.recent_renames.len() == RECENT_RENAME_LIMIT {
            self.recent_renames.pop_front();
        }
        self.recent_renames.push_back(RecentRecordingRename {
            original: original.to_path_buf(),
            finalized: finalized.to_path_buf(),
            identity,
        });
    }

    fn resolve_marker_path<'a>(&'a self, path: &'a Path) -> (&'a Path, Option<File>) {
        // A live marker edit can reach the worker after the recording and sidecar move.
        if path.exists() || metadata_sidecar_path(path).exists() {
            return (path, None);
        }
        let Some(rename) = self
            .recent_renames
            .iter()
            .find(|rename| rename.original == path)
        else {
            return (path, None);
        };
        match rename.open_for_marker_edit() {
            Some(file) => (&rename.finalized, Some(file)),
            None => (path, None),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecordingEncounterMetadata {
    pub name: String,
    pub category: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub started_at_seconds: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ended_at_seconds: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecordingImportantEventMetadata {
    pub timestamp_seconds: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub log_timestamp: Option<String>,
    pub event_type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_kind: Option<String>,
    /// Dispelled aura or interrupted cast, when the combat log reports one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extra_spell_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ability_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub amount: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub zone_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub encounter_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub encounter_category: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key_level: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecordingNoteMetadata {
    pub id: String,
    pub timestamp_seconds: f64,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecordingPlayerMetadata {
    pub guid: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub class_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spec_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spec_id: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecordingMetadata {
    pub schema_version: u32,
    pub recording_file: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub zone_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub encounter_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub encounter_category: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key_level: Option<u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub encounters: Vec<RecordingEncounterMetadata>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub important_events: Vec<RecordingImportantEventMetadata>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub important_event_counts: BTreeMap<String, u64>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub important_events_dropped_count: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub players: Vec<RecordingPlayerMetadata>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<RecordingNoteMetadata>,
    pub captured_at_unix: u64,
}

#[derive(Debug, Clone)]
pub struct RecordingEncounterSnapshot {
    pub name: String,
    pub category: String,
    pub started_at_seconds: f64,
    pub ended_at_seconds: Option<f64>,
}

#[derive(Debug, Clone)]
pub struct RecordingMetadataSnapshot {
    pub zone_name: Option<String>,
    pub encounter_name: Option<String>,
    pub encounter_category: Option<String>,
    pub key_level: Option<u32>,
    pub encounters: Vec<RecordingEncounterSnapshot>,
    pub important_events: Vec<RecordingImportantEventMetadata>,
    pub important_event_counts: BTreeMap<String, u64>,
    pub important_events_dropped_count: u64,
    pub players: Vec<RecordingPlayerMetadata>,
}

fn is_zero(value: &u64) -> bool {
    *value == 0
}

impl RecordingMetadata {
    pub fn new(recording_path: &Path) -> Self {
        let recording_file = recording_path
            .file_name()
            .map(|value| value.to_string_lossy().to_string())
            .unwrap_or_else(|| recording_path.to_string_lossy().to_string());

        let captured_at_unix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_secs())
            .unwrap_or(0);

        Self {
            schema_version: RECORDING_METADATA_SCHEMA_VERSION,
            recording_file,
            zone_name: None,
            encounter_name: None,
            encounter_category: None,
            key_level: None,
            encounters: Vec::new(),
            important_events: Vec::new(),
            important_event_counts: BTreeMap::new(),
            important_events_dropped_count: 0,
            players: Vec::new(),
            notes: Vec::new(),
            captured_at_unix,
        }
    }

    pub fn apply_combat_log_snapshot(&mut self, snapshot: RecordingMetadataSnapshot) {
        self.zone_name = snapshot.zone_name;
        self.encounter_name = snapshot.encounter_name;
        self.encounter_category = snapshot.encounter_category;
        self.key_level = snapshot.key_level;
        self.encounters = snapshot
            .encounters
            .into_iter()
            .map(|encounter| RecordingEncounterMetadata {
                name: encounter.name,
                category: encounter.category,
                started_at_seconds: Some(encounter.started_at_seconds),
                ended_at_seconds: encounter.ended_at_seconds,
            })
            .collect();
        self.important_events = snapshot.important_events;
        self.important_event_counts = snapshot.important_event_counts;
        self.important_events_dropped_count = snapshot.important_events_dropped_count;
        self.players = snapshot.players;
    }

    pub fn has_combat_content(&self) -> bool {
        self.zone_name.is_some()
            || self.encounter_name.is_some()
            || self.encounter_category.is_some()
            || self.key_level.is_some()
            || !self.encounters.is_empty()
            || !self.important_events.is_empty()
            || !self.important_event_counts.is_empty()
            || self.important_events_dropped_count > 0
            || !self.players.is_empty()
    }

    fn is_mythic_plus(&self) -> bool {
        match self.encounter_category.as_deref() {
            Some("mythicPlus") => true,
            Some("raid") | Some("pvp") => false,
            _ => self.key_level.is_some(),
        }
    }

    /// M+ combat logs report floor names (Augurs' Terrace) after MAP_CHANGE.
    /// Library titles should keep the dungeon from the start of the key.
    fn library_zone_name(&self) -> Option<String> {
        let trimmed_zone_name = |value: Option<&String>| {
            value
                .map(|name| name.trim())
                .filter(|name| !name.is_empty())
                .map(str::to_string)
        };

        if !self.is_mythic_plus() {
            return trimmed_zone_name(self.zone_name.as_ref());
        }

        self.important_events
            .iter()
            .find_map(|event| trimmed_zone_name(event.zone_name.as_ref()))
            .or_else(|| trimmed_zone_name(self.zone_name.as_ref()))
    }

    fn apply_library_zone_name(&mut self) {
        if let Some(zone_name) = self.library_zone_name() {
            self.zone_name = Some(zone_name);
        }
    }
}

impl RecordingMetadataSnapshot {
    pub fn has_content(&self) -> bool {
        self.zone_name.is_some()
            || self.encounter_name.is_some()
            || self.encounter_category.is_some()
            || self.key_level.is_some()
            || !self.encounters.is_empty()
            || !self.important_events.is_empty()
            || !self.important_event_counts.is_empty()
            || self.important_events_dropped_count > 0
            || !self.players.is_empty()
    }
}

pub fn metadata_sidecar_path(recording_path: &Path) -> PathBuf {
    recording_path.with_extension("meta.json")
}

/// Collapses whitespace and caps the length so a stray paste cannot bloat the sidecar.
/// A name that holds no visible characters is stored as absent rather than as an empty string.
fn normalize_manual_marker_name(name: Option<String>) -> Option<String> {
    let collapsed = name?.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return None;
    }

    Some(
        collapsed
            .chars()
            .take(MANUAL_MARKER_NAME_MAX_CHARS)
            .collect(),
    )
}

/// Sets or clears the name of the manual marker the caller selected.
///
/// `occurrence` is the 0-based index among `MANUAL_MARKER` events inside the timestamp
/// epsilon, in sidecar order. The UI sends that same index for the clicked event, so two
/// markers dropped on the same frame rename independently.
fn apply_manual_marker_name(
    events: &mut [RecordingImportantEventMetadata],
    timestamp_seconds: f64,
    occurrence: usize,
    name: Option<String>,
) -> bool {
    let normalized_name = normalize_manual_marker_name(name);
    let matching_indexes = events
        .iter()
        .enumerate()
        .filter(|(_, event)| {
            event.event_type == MANUAL_MARKER_EVENT_TYPE
                && (event.timestamp_seconds - timestamp_seconds).abs()
                    <= MANUAL_MARKER_TIMESTAMP_EPSILON_SECONDS
        })
        .map(|(index, _)| index)
        .collect::<Vec<_>>();

    let Some(&index) = matching_indexes.get(occurrence) else {
        return false;
    };

    events[index].name = normalized_name;
    true
}

/// Sidecar edits must hold this guard across both reading and replacing the metadata.
pub fn lock_recording_metadata_update(
) -> Result<MutexGuard<'static, RecordingMetadataUpdate>, String> {
    RECORDING_METADATA_UPDATE
        .lock()
        .map_err(|error| format!("Failed to lock recording metadata for update: {error}"))
}

pub fn write_recording_metadata_snapshot(
    recording_output_path: &Path,
    mut snapshot: RecordingMetadataSnapshot,
) -> Result<(), String> {
    if !snapshot.has_content() {
        return Ok(());
    }

    let _metadata_update = lock_recording_metadata_update()?;
    let mut metadata = read_recording_metadata(recording_output_path)?
        .unwrap_or_else(|| RecordingMetadata::new(recording_output_path));
    // The recorder owns manual markers even when there is no combat-log watcher.
    let events_before_markers = snapshot.important_events.len();
    snapshot.important_events.extend(
        metadata
            .important_events
            .drain(..)
            .filter(|event| event.event_type == MANUAL_MARKER_EVENT_TYPE),
    );
    let marker_count = snapshot.important_events.len() - events_before_markers;
    if marker_count > 0 {
        snapshot
            .important_event_counts
            .insert(MANUAL_MARKER_EVENT_TYPE.to_string(), marker_count as u64);
    }
    metadata.apply_combat_log_snapshot(snapshot);

    write_recording_metadata(recording_output_path, &metadata)?;
    Ok(())
}

pub fn append_manual_marker(recording_path: &Path, timestamp_seconds: f64) -> Result<(), String> {
    let _metadata_update = lock_recording_metadata_update()?;
    let mut metadata = read_recording_metadata(recording_path)?
        .unwrap_or_else(|| RecordingMetadata::new(recording_path));
    metadata
        .important_events
        .push(RecordingImportantEventMetadata {
            timestamp_seconds,
            log_timestamp: None,
            event_type: MANUAL_MARKER_EVENT_TYPE.to_string(),
            source: None,
            target: None,
            target_kind: None,
            extra_spell_name: None,
            ability_name: None,
            amount: None,
            zone_name: None,
            encounter_name: None,
            encounter_category: None,
            key_level: None,
            name: None,
        });
    *metadata
        .important_event_counts
        .entry(MANUAL_MARKER_EVENT_TYPE.to_string())
        .or_insert(0) += 1;
    write_recording_metadata(recording_path, &metadata)?;
    Ok(())
}

pub fn update_manual_marker_name_in_sidecar(
    recording_path: &Path,
    timestamp_seconds: f64,
    occurrence: usize,
    name: Option<String>,
) -> Result<(), String> {
    let metadata_update = lock_recording_metadata_update()?;
    let (recording_path, _recording_handle) = metadata_update.resolve_marker_path(recording_path);
    let Some(mut metadata) = read_recording_metadata(recording_path)? else {
        return Err("Recording metadata sidecar not found".to_string());
    };

    if !apply_manual_marker_name(
        &mut metadata.important_events,
        timestamp_seconds,
        occurrence,
        name,
    ) {
        return Err("Manual marker not found".to_string());
    }

    write_recording_metadata(recording_path, &metadata)?;
    Ok(())
}

pub fn metadata_sidecar_backup_path(recording_path: &Path) -> PathBuf {
    recording_path.with_extension("meta.json.bak")
}

fn backup_recording_metadata(recording_path: &Path) -> Result<Option<PathBuf>, String> {
    let sidecar_path = metadata_sidecar_path(recording_path);
    if !sidecar_path.exists() {
        return Ok(None);
    }

    let backup_path = metadata_sidecar_backup_path(recording_path);
    std::fs::copy(&sidecar_path, &backup_path).map_err(|error| {
        format!(
            "Failed to back up recording metadata '{}' to '{}': {error}",
            sidecar_path.display(),
            backup_path.display()
        )
    })?;

    Ok(Some(backup_path))
}

pub fn read_recording_metadata(recording_path: &Path) -> Result<Option<RecordingMetadata>, String> {
    let sidecar_path = metadata_sidecar_path(recording_path);
    let raw_json = match std::fs::read_to_string(&sidecar_path) {
        Ok(content) => content,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(format!(
                "Failed to read recording metadata '{}': {error}",
                sidecar_path.display()
            ));
        }
    };

    let mut metadata = serde_json::from_str::<RecordingMetadata>(&raw_json).map_err(|error| {
        format!(
            "Failed to parse recording metadata '{}': {error}",
            sidecar_path.display()
        )
    })?;
    metadata.apply_library_zone_name();

    Ok(Some(metadata))
}

fn write_recording_metadata(
    recording_path: &Path,
    metadata: &RecordingMetadata,
) -> Result<PathBuf, String> {
    let sidecar_path = metadata_sidecar_path(recording_path);
    if let Some(parent_directory) = sidecar_path.parent() {
        std::fs::create_dir_all(parent_directory).map_err(|error| {
            format!(
                "Failed to create recording metadata directory '{}': {error}",
                parent_directory.display()
            )
        })?;
    }

    let temp_path = temporary_sidecar_path(&sidecar_path);
    let serialized = serde_json::to_string_pretty(metadata)
        .map_err(|error| format!("Failed to serialize recording metadata: {error}"))?;

    std::fs::write(&temp_path, serialized).map_err(|error| {
        format!(
            "Failed to write temporary recording metadata '{}': {error}",
            temp_path.display()
        )
    })?;

    if let Err(error) = std::fs::rename(&temp_path, &sidecar_path) {
        let cleanup_error = std::fs::remove_file(&temp_path).err();
        if let Some(cleanup_error) = cleanup_error {
            return Err(format!(
                "Failed to finalize recording metadata '{}': {error}; temporary cleanup failed '{}': {cleanup_error}",
                sidecar_path.display(),
                temp_path.display()
            ));
        }

        return Err(format!(
            "Failed to finalize recording metadata '{}': {error}",
            sidecar_path.display()
        ));
    }

    Ok(sidecar_path)
}

fn delete_recording_metadata(recording_path: &Path) -> Result<(), String> {
    let sidecar_path = metadata_sidecar_path(recording_path);
    let backup_path = metadata_sidecar_backup_path(recording_path);
    if backup_path.exists() {
        if let Err(error) = std::fs::remove_file(&backup_path) {
            tracing::warn!(
                backup_path = %backup_path.display(),
                "Failed to delete recording metadata backup: {error}"
            );
        }
    }

    match std::fs::remove_file(&sidecar_path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!(
            "Failed to delete recording metadata '{}': {error}",
            sidecar_path.display()
        )),
    }
}
fn temporary_sidecar_path(sidecar_path: &Path) -> PathBuf {
    let Some(file_name) = sidecar_path.file_name().and_then(|value| value.to_str()) else {
        return sidecar_path.with_extension("meta.json.tmp");
    };

    sidecar_path.with_file_name(format!("{file_name}.tmp"))
}

#[cfg(test)]
mod tests;
