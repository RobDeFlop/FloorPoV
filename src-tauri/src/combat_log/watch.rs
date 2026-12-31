use floorpov_combat_log::{extract_combat_trigger_event, extract_log_timestamp, LogTimestamp};
use notify::{Event, EventKind, RecursiveMode, Watcher};
use std::collections::HashSet;
use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use crate::recording::metadata::{update_manual_marker_name_in_sidecar, RecordingMetadataSnapshot};
use crate::recording::{RecordingCutoff, SharedRecordingState};

use super::metadata::{
    persist_recording_metadata_snapshot, write_recording_metadata_snapshot,
    RecordingMetadataAccumulator,
};
use super::tail::{
    complete_log_end_offset, complete_log_end_offset_at, open_log_tail, read_complete_log_line,
    seek_log_tail,
};
use super::{
    build_combat_log_directory_path, find_latest_combat_log_excluding, find_latest_combat_log_path,
    is_combat_log_file_name, CombatEvent, CombatTriggerEvent, CombatWatchStatusEvent,
};

struct WatchState {
    handle: Option<JoinHandle<()>>,
    start_time: Instant,
    recording_output_path: Option<PathBuf>,
    metadata_accumulator: Arc<Mutex<RecordingMetadataAccumulator>>,
}

#[derive(Default)]
struct WatchLifecycle {
    generation: u64,
    running: Option<WatchState>,
}

impl WatchLifecycle {
    fn stop(&mut self) -> Option<WatchState> {
        self.generation = self.generation.wrapping_add(1);
        self.running.take()
    }
}

static WATCH_STATE: LazyLock<Mutex<WatchLifecycle>> = LazyLock::new(Mutex::default);

struct PreparedWatch {
    logs_directory: PathBuf,
    log_path: Option<PathBuf>,
    initial_offset: WatchLogOffset,
    start_time: Instant,
    metadata_accumulator: Arc<Mutex<RecordingMetadataAccumulator>>,
    seed_status: Option<SeedStatus>,
}

#[derive(Default)]
struct WatchLogOffset {
    bytes: u64,
    needs_alignment: bool,
}

impl WatchLogOffset {
    fn open(&mut self, path: &Path) -> io::Result<BufReader<File>> {
        if !self.needs_alignment {
            return open_log_tail(path, &mut self.bytes);
        }

        let mut file = File::open(path)?;
        self.bytes = if file.metadata()?.len() < self.bytes {
            0
        } else {
            complete_log_end_offset_at(&mut file, self.bytes)?
        };
        let reader = seek_log_tail(file, &mut self.bytes)?;
        self.needs_alignment = false;
        Ok(reader)
    }
}

struct SeedStatus {
    level: &'static str,
    message: String,
}

#[tauri::command]
pub async fn start_combat_watch(app_handle: AppHandle, wow_folder: String) -> Result<(), String> {
    let generation = WATCH_STATE
        .lock()
        .map_err(|error| error.to_string())?
        .generation;
    tokio::task::spawn_blocking(move || {
        start_watch(
            &WATCH_STATE,
            generation,
            || prepare_watch(&wow_folder),
            |_| emit_combat_watch_status(&app_handle, "info", "Combatlog watcher active!", None),
            |prepared| activate_watch(&app_handle, prepared),
        )
    })
    .await
    .map_err(|error| error.to_string())?
}

fn start_watch<T>(
    lifecycle: &Mutex<WatchLifecycle>,
    generation: u64,
    prepare: impl FnOnce() -> Result<T, String>,
    reuse: impl FnOnce(&mut WatchState),
    activate: impl FnOnce(T) -> WatchState,
) -> Result<(), String> {
    {
        let mut state = lifecycle.lock().map_err(|error| error.to_string())?;
        if state.generation != generation {
            return Err("Combat watch startup was stopped".into());
        }
        if let Some(running) = &mut state.running {
            reuse(running);
            return Ok(());
        }
    }
    let prepared = prepare()?;
    let mut state = lifecycle.lock().map_err(|error| error.to_string())?;
    if state.generation != generation {
        return Err("Combat watch startup was stopped".into());
    }
    if let Some(running) = &mut state.running {
        reuse(running);
    } else {
        state.running = Some(activate(prepared));
    }
    Ok(())
}

fn prepare_watch(wow_folder: &str) -> Result<PreparedWatch, String> {
    let wow_folder_path = Path::new(wow_folder);
    if !wow_folder_is_valid(wow_folder_path) {
        return Err(format!(
            "WoW folder is invalid: '{wow_folder}'. Select the retail client folder or its Logs directory."
        ));
    }

    let logs_directory = build_combat_log_directory_path(wow_folder);
    std::fs::create_dir_all(&logs_directory).map_err(|error| {
        format!(
            "Failed to prepare combat log directory '{}': {error}",
            logs_directory.display()
        )
    })?;

    let log_path = find_latest_combat_log_path(wow_folder)?;
    let start_time = Instant::now();
    let metadata_accumulator = Arc::new(Mutex::new(RecordingMetadataAccumulator::default()));
    let (initial_offset, seed_status) = log_path
        .as_deref()
        .map(|path| probe_watch_tail(path, &metadata_accumulator))
        .unwrap_or_default();
    Ok(PreparedWatch {
        logs_directory,
        log_path,
        initial_offset,
        start_time,
        metadata_accumulator,
        seed_status,
    })
}

fn probe_watch_tail(
    path: &Path,
    metadata_accumulator: &Arc<Mutex<RecordingMetadataAccumulator>>,
) -> (WatchLogOffset, Option<SeedStatus>) {
    let inspected = File::open(path).and_then(|mut file| {
        let bytes = complete_log_end_offset(&mut file)?;
        Ok((file, bytes))
    });
    let (file, bytes) = match inspected {
        Ok(inspected) => inspected,
        Err(error) => {
            // Register the watcher even when another process has the current log open exclusively.
            let bytes = std::fs::metadata(path)
                .map(|metadata| metadata.len())
                .unwrap_or_default();
            return (
                WatchLogOffset {
                    bytes,
                    needs_alignment: true,
                },
                Some(SeedStatus {
                    level: "warn",
                    message: format!("Combat context seed failed: {error}"),
                }),
            );
        }
    };
    let status = match seed_metadata_context_from_log_tail(file, bytes, metadata_accumulator) {
        Err(error) => Some(SeedStatus {
            level: "warn",
            message: format!("Combat context seed failed: {error}"),
        }),
        Ok(()) => metadata_accumulator
            .lock()
            .ok()
            .and_then(|accumulator| accumulator.current_context_zone_name())
            .map(|name| SeedStatus {
                level: "info",
                message: format!("Context seeded: {name}"),
            }),
    };
    (
        WatchLogOffset {
            bytes,
            needs_alignment: false,
        },
        status,
    )
}

fn activate_watch(app_handle: &AppHandle, prepared: PreparedWatch) -> WatchState {
    let PreparedWatch {
        logs_directory,
        log_path,
        initial_offset,
        start_time,
        metadata_accumulator,
        seed_status,
    } = prepared;
    if let Some(SeedStatus { level, message }) = seed_status {
        emit_combat_watch_status(app_handle, level, &message, log_path.as_deref());
    }
    let app_handle_clone = app_handle.clone();
    let log_path_clone = log_path.clone();
    let metadata_accumulator_clone = Arc::clone(&metadata_accumulator);
    let handle = tokio::spawn(async move {
        if let Err(error) = watch_combat_log(
            app_handle_clone,
            logs_directory,
            log_path_clone,
            initial_offset,
            start_time,
            metadata_accumulator_clone,
        )
        .await
        {
            tracing::error!("Combat log watcher stopped: {error}");
        }
    });

    if log_path.is_some() {
        emit_combat_watch_status(app_handle, "info", "Combatlog watcher active!", None);
    } else {
        emit_combat_watch_status(
            app_handle,
            "info",
            "Combatlog watcher waiting for WoWCombatLog*.txt",
            None,
        );
    }

    WatchState {
        handle: Some(handle),
        start_time,
        recording_output_path: None,
        metadata_accumulator,
    }
}

#[tauri::command]
pub async fn stop_combat_watch(app_handle: AppHandle) -> Result<(), String> {
    let mut state = WATCH_STATE.lock().map_err(|error| error.to_string())?;

    if let Some(watch_state) = state.stop() {
        if let Some(handle) = watch_state.handle.as_ref() {
            handle.abort();
        }

        persist_watch_metadata_if_configured(&watch_state);
    }

    emit_combat_watch_status(&app_handle, "info", "Combatlog watcher stopped", None);

    Ok(())
}

#[tauri::command]
pub async fn set_combat_watch_recording_output(
    recording_output_path: String,
    recording_state: tauri::State<'_, SharedRecordingState>,
) -> Result<(), String> {
    // Keep finalization from passing between the active-path check and attachment.
    let recording = recording_state.read().await;
    if recording.is_stopping
        || recording.current_output_path.as_deref() != Some(recording_output_path.as_str())
    {
        return Ok(());
    }

    if let Some(origin) = recording.started_at {
        attach_recording(
            Path::new(&recording_output_path),
            origin,
            recording.cutoff.clone(),
        )?;
    }
    Ok(())
}

pub(crate) fn attach_recording(
    output: &Path,
    origin: Instant,
    cutoff: RecordingCutoff,
) -> Result<(), String> {
    let mut state = WATCH_STATE.lock().map_err(|error| error.to_string())?;
    let Some(watch_state) = state.running.as_mut() else {
        return Ok(());
    };
    if watch_state.recording_output_path.as_deref() != Some(output) {
        begin_watch_recording_session(watch_state, output.to_path_buf(), origin, cutoff);
    }
    Ok(())
}

pub(crate) fn finish_combat_watch_recording(output_path: &Path) -> Result<(), String> {
    let snapshot = {
        let mut state = WATCH_STATE.lock().map_err(|error| error.to_string())?;
        let Some(watch_state) = state.running.as_mut() else {
            return Ok(());
        };
        take_watch_recording_snapshot(watch_state, output_path)?
    };
    if let Some(snapshot) = snapshot {
        retry_final_metadata_write(|| {
            write_recording_metadata_snapshot(output_path, snapshot.clone())
        })?;
    }
    Ok(())
}

fn take_watch_recording_snapshot(
    watch_state: &mut WatchState,
    output_path: &Path,
) -> Result<Option<RecordingMetadataSnapshot>, String> {
    if watch_state.recording_output_path.as_deref() != Some(output_path) {
        return Ok(None);
    }
    let mut accumulator = watch_state
        .metadata_accumulator
        .lock()
        .map_err(|error| error.to_string())?;
    accumulator.finish_recording_session();
    watch_state.recording_output_path = None;
    Ok(Some(accumulator.snapshot()))
}

fn retry_final_metadata_write(mut write: impl FnMut() -> Result<(), String>) -> Result<(), String> {
    // A scanner or sync client can briefly hold the sidecar open on Windows.
    for _ in 0..2 {
        if write().is_ok() {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(100));
    }
    write()
}

fn begin_watch_recording_session(
    watch_state: &mut WatchState,
    output_path: PathBuf,
    origin: Instant,
    cutoff: RecordingCutoff,
) {
    watch_state.recording_output_path = Some(output_path);
    let elapsed_seconds =
        watch_state.start_time.elapsed().as_secs_f64() - origin.elapsed().as_secs_f64();

    match watch_state.metadata_accumulator.lock() {
        Ok(mut metadata_accumulator) => {
            metadata_accumulator.begin_media_session(elapsed_seconds, cutoff)
        }
        Err(error) => {
            tracing::warn!(
                metadata_error = %error,
                "Failed to lock metadata accumulator while starting recording session"
            );
        }
    }
}

fn seed_metadata_context_from_log_tail(
    mut file: File,
    complete_end_offset: u64,
    metadata_accumulator: &Arc<Mutex<RecordingMetadataAccumulator>>,
) -> Result<(), String> {
    const CONTEXT_SEED_BYTES: u64 = 256 * 1024;

    let seed_start_offset = complete_end_offset.saturating_sub(CONTEXT_SEED_BYTES);

    file.seek(SeekFrom::Start(seed_start_offset))
        .map_err(|error| error.to_string())?;

    let mut buffer = Vec::new();
    file.take(complete_end_offset - seed_start_offset)
        .read_to_end(&mut buffer)
        .map_err(|error| error.to_string())?;

    let text = String::from_utf8_lossy(&buffer);
    let mut lines = text.lines();
    if seed_start_offset > 0 {
        let _ = lines.next();
    }

    let mut accumulator = metadata_accumulator
        .lock()
        .map_err(|error| error.to_string())?;
    for line in lines {
        let _ = accumulator.consume_combat_log_line(line, 0.0);
    }

    Ok(())
}

fn persist_watch_metadata_if_configured(watch_state: &WatchState) {
    let Some(recording_output_path) = watch_state.recording_output_path.as_deref() else {
        return;
    };

    if let Err(error) = persist_recording_metadata_snapshot(
        recording_output_path,
        &watch_state.metadata_accumulator,
    ) {
        tracing::warn!(
            recording_path = %recording_output_path.display(),
            metadata_error = %error,
            "Failed to persist combat metadata sidecar"
        );
    }
}

#[tauri::command]
pub fn validate_wow_folder(path: String) -> bool {
    wow_folder_is_valid(Path::new(path.trim()))
}

#[tauri::command]
pub async fn update_manual_marker_name(
    file_path: Option<String>,
    timestamp_seconds: f64,
    occurrence: Option<u32>,
    name: Option<String>,
) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let recording_path = file_path
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| "Recording path is required to name a marker".to_string())?;
        update_manual_marker_name_in_sidecar(
            Path::new(recording_path),
            timestamp_seconds,
            occurrence.unwrap_or(0) as usize,
            name,
        )
    })
    .await
    .map_err(|error| format!("Save manual marker name task failed: {error}"))?
}

fn emit_combat_event(app_handle: &AppHandle, event: &CombatEvent) {
    if let Err(error) = app_handle.emit("combat-event", event) {
        tracing::warn!(
            event_type = %event.event_type,
            emit_error = %error,
            "Failed to emit combat event"
        );
    }
}

fn emit_combat_trigger_event(app_handle: &AppHandle, event: &CombatTriggerEvent) {
    if let Err(error) = app_handle.emit("combat-trigger", event) {
        tracing::warn!(
            event_type = %event.event_type,
            emit_error = %error,
            "Failed to emit combat trigger event"
        );
    }
}

fn emit_combat_watch_status(
    app_handle: &AppHandle,
    level: &str,
    message: &str,
    watched_log_path: Option<&Path>,
) {
    let status_event = CombatWatchStatusEvent {
        level: level.to_string(),
        message: message.to_string(),
        watched_log_path: watched_log_path.map(|path| path.to_string_lossy().to_string()),
    };

    if let Err(error) = app_handle.emit("combat-watch-status", status_event) {
        tracing::warn!(emit_error = %error, "Failed to emit combat watch status event");
    }
}

fn directory_name_eq(path: &Path, expected: &str) -> bool {
    path.file_name()
        .and_then(|value| value.to_str())
        .map(|value| value.eq_ignore_ascii_case(expected))
        .unwrap_or(false)
}

fn wow_folder_is_valid(path: &Path) -> bool {
    if path.as_os_str().is_empty() || !path.is_dir() {
        return false;
    }

    if directory_name_eq(path, "Logs") {
        return true;
    }

    const WOW_CLIENT_DIRECTORY_NAMES: &[&str] =
        &["_retail_", "_classic_", "_classic_era_", "_ptr_", "_beta_"];
    if WOW_CLIENT_DIRECTORY_NAMES
        .iter()
        .any(|name| directory_name_eq(path, name))
    {
        return true;
    }

    path.join("Wow.exe").is_file()
        || path.join("WowClassic.exe").is_file()
        || path.join("Logs").is_dir()
}

async fn watch_combat_log(
    app_handle: AppHandle,
    logs_directory: PathBuf,
    initial_log_path: Option<PathBuf>,
    initial_offset: WatchLogOffset,
    start_time: Instant,
    metadata_accumulator: Arc<Mutex<RecordingMetadataAccumulator>>,
) -> Result<(), String> {
    let (notify_sender, mut notify_receiver) =
        mpsc::unbounded_channel::<Result<Event, notify::Error>>();

    let mut watcher = notify::recommended_watcher(move |result| {
        if notify_sender.send(result).is_err() {
            tracing::debug!("Combat log watcher notification receiver dropped");
        }
    })
    .map_err(|error| error.to_string())?;

    watcher
        .watch(&logs_directory, RecursiveMode::NonRecursive)
        .map_err(|error| error.to_string())?;

    let mut current_log_path = initial_log_path;
    let mut file_offset = initial_offset;
    let mut retired_log_paths = HashSet::new();
    // Catch up after subscribing, including lines completed while the watcher was arming.
    loop {
        if let Some(latest_log_path) =
            find_latest_combat_log_excluding(&logs_directory, &retired_log_paths)?
        {
            apply_latest_combat_log_path(
                &app_handle,
                &mut current_log_path,
                &mut file_offset,
                &mut retired_log_paths,
                latest_log_path,
                start_time,
                &metadata_accumulator,
            )?;
        }

        if let Some(log_path) = current_log_path.as_ref() {
            if let Err(error) = read_and_emit_new_events(
                &app_handle,
                log_path,
                &mut file_offset,
                start_time,
                &metadata_accumulator,
            ) {
                tracing::warn!("Failed to parse combat log update: {error}");
            }
        }

        loop {
            match notify_receiver.recv().await {
                Some(Ok(event)) if is_relevant_notification(&event) => break,
                Some(Ok(_)) => {}
                Some(Err(error)) => tracing::warn!("Combat log watcher error: {error}"),
                None => return Ok(()),
            }
        }
    }
}

fn apply_latest_combat_log_path(
    app_handle: &AppHandle,
    current_log_path: &mut Option<PathBuf>,
    file_offset: &mut WatchLogOffset,
    retired_log_paths: &mut HashSet<PathBuf>,
    latest_log_path: PathBuf,
    start_time: Instant,
    metadata_accumulator: &Arc<Mutex<RecordingMetadataAccumulator>>,
) -> Result<(), String> {
    let switched = match current_log_path.as_ref() {
        None => true,
        Some(current) => current != &latest_log_path,
    };
    if !switched {
        return Ok(());
    }

    if let Some(old_log_path) = current_log_path.take() {
        if let Err(error) = read_and_emit_new_events(
            app_handle,
            &old_log_path,
            file_offset,
            start_time,
            metadata_accumulator,
        ) {
            tracing::warn!(
                old_log = %old_log_path.display(),
                "Failed to drain combat log before switching files: {error}"
            );
        }

        retired_log_paths.insert(old_log_path);
        let abandoned_end = {
            let mut accumulator = metadata_accumulator
                .lock()
                .map_err(|error| error.to_string())?;
            accumulator.take_abandoned_auto_session_end_trigger()
        };
        if let Some(trigger_event) = abandoned_end {
            tracing::info!(
                mode = %trigger_event.mode,
                "Combat log rotated while an auto session was still active; emitting end trigger"
            );
            emit_combat_trigger_event(app_handle, &trigger_event);
        }
    }

    *current_log_path = Some(latest_log_path);
    *file_offset = WatchLogOffset::default();
    emit_combat_watch_status(app_handle, "info", "Combatlog watcher active!", None);
    Ok(())
}

fn is_relevant_notification(event: &Event) -> bool {
    let relevant_kind = matches!(event.kind, EventKind::Modify(_) | EventKind::Create(_));
    if !relevant_kind {
        return false;
    }

    event.paths.iter().any(|path| {
        path.file_name()
            .and_then(|value| value.to_str())
            .map(is_combat_log_file_name)
            .unwrap_or(false)
    })
}

fn read_and_emit_new_events(
    app_handle: &AppHandle,
    log_path: &Path,
    file_offset: &mut WatchLogOffset,
    start_time: Instant,
    metadata_accumulator: &Arc<Mutex<RecordingMetadataAccumulator>>,
) -> Result<(), String> {
    let mut reader = file_offset
        .open(log_path)
        .map_err(|error| error.to_string())?;
    let mut buffer = Vec::new();

    while let Some(line) = read_complete_log_line(&mut reader, &mut buffer, &mut file_offset.bytes)
        .map_err(|error| error.to_string())?
    {
        let (trigger, event) = consume_live_line(
            metadata_accumulator,
            line,
            start_time.elapsed().as_secs_f64(),
        )?;
        if let Some(trigger) = trigger {
            emit_combat_trigger_event(app_handle, &trigger);
        }
        if let Some(event) = event {
            emit_combat_event(app_handle, &event);
        }
    }

    Ok(())
}

pub(super) fn consume_live_line(
    metadata_accumulator: &Mutex<RecordingMetadataAccumulator>,
    line: &str,
    elapsed_seconds: f64,
) -> Result<(Option<CombatTriggerEvent>, Option<CombatEvent>), String> {
    let log_timestamp_seconds = line.trim().split(',').next().and_then(|header| {
        let ts = extract_log_timestamp(header);
        LogTimestamp::parse(&ts).map(|t| t.to_seconds_since_midnight())
    });
    let (parsed_event, recording_active, recording_elapsed_seconds) = {
        let mut accumulator = metadata_accumulator
            .lock()
            .map_err(|error| error.to_string())?;
        let parsed_event = accumulator.consume_combat_log_line(line, elapsed_seconds);
        let recording_active = accumulator.is_recording_session_active();
        let recording_elapsed_seconds =
            accumulator.recording_elapsed_seconds(elapsed_seconds, log_timestamp_seconds);
        (parsed_event, recording_active, recording_elapsed_seconds)
    };

    let trigger = parsed_event
        .as_ref()
        .and_then(extract_combat_trigger_event)
        .map(Into::into);
    let event = if recording_active {
        parsed_event.and_then(|event| CombatEvent::from_parsed(event, recording_elapsed_seconds))
    } else {
        None
    };
    Ok((trigger, event))
}

#[cfg(test)]
mod tests {
    use super::wow_folder_is_valid;
    use crate::combat_log::find_latest_combat_log_in_directory;
    use std::fs;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(label: &str) -> PathBuf {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let directory = std::env::temp_dir().join(format!("floorpov-{label}-{unique}"));
        fs::create_dir_all(&directory).expect("temp directory");
        directory
    }

    fn running_watch() -> super::WatchState {
        super::WatchState {
            handle: None,
            start_time: std::time::Instant::now(),
            recording_output_path: None,
            metadata_accumulator: Default::default(),
        }
    }

    #[test]
    fn stop_invalidates_slow_preparation_without_waiting() {
        let lifecycle = std::sync::Mutex::new(super::WatchLifecycle::default());
        std::thread::scope(|scope| {
            let (entered, preparing) = std::sync::mpsc::channel();
            let (release, delayed) = std::sync::mpsc::channel();
            let pending = scope.spawn(|| {
                super::start_watch(
                    &lifecycle,
                    0,
                    move || {
                        entered.send(()).unwrap();
                        delayed
                            .recv_timeout(std::time::Duration::from_secs(5))
                            .expect("stop must not wait for storage");
                        Ok(())
                    },
                    |_| panic!("stale start reused replacement"),
                    |_| panic!("stale start activated"),
                )
            });
            preparing.recv().unwrap();
            assert!(lifecycle.lock().unwrap().stop().is_none());
            super::start_watch(
                &lifecycle,
                1,
                || Ok(()),
                |_| unreachable!(),
                |_| running_watch(),
            )
            .unwrap();
            release.send(()).unwrap();
            assert!(pending.join().unwrap().is_err());
            assert!(lifecycle.lock().unwrap().running.is_some());
        });
    }

    #[test]
    fn directory_failure_allows_overlapping_retries_to_activate_only_once() {
        let lifecycle = std::sync::Mutex::new(super::WatchLifecycle::default());
        let root = temp_dir("watch-retry");
        let retail = root.join("_retail_");
        fs::create_dir(&retail).unwrap();
        fs::write(retail.join("Logs"), b"not a directory").unwrap();
        let prepare = || super::prepare_watch(retail.to_str().unwrap());
        let error = super::start_watch(
            &lifecycle,
            0,
            prepare,
            |_| unreachable!(),
            |_| unreachable!(),
        )
        .unwrap_err();
        assert!(error.contains("Failed to prepare combat log directory"));
        fs::remove_file(retail.join("Logs")).unwrap();
        std::thread::scope(|scope| {
            let (entered, preparing) = std::sync::mpsc::channel();
            let (release, delayed) = std::sync::mpsc::channel();
            let pending = scope.spawn(|| {
                super::start_watch(
                    &lifecycle,
                    0,
                    move || {
                        entered.send(()).unwrap();
                        delayed
                            .recv_timeout(std::time::Duration::from_secs(5))
                            .unwrap();
                        prepare()
                    },
                    |_| (),
                    |_| panic!("duplicate activation"),
                )
            });
            preparing.recv().unwrap();
            super::start_watch(
                &lifecycle,
                0,
                prepare,
                |_| unreachable!(),
                |_| running_watch(),
            )
            .unwrap();
            release.send(()).unwrap();
            pending.join().unwrap().unwrap();
        });
        assert!(lifecycle.lock().unwrap().running.is_some());
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn watcher_starts_when_the_existing_log_is_locked_and_recovers_the_partial_line() {
        use std::io::Write;
        use std::os::windows::fs::OpenOptionsExt;

        let root = temp_dir("watch-locked-log");
        let logs = root.join("Logs");
        fs::create_dir(&logs).unwrap();
        let log = logs.join("WoWCombatLog.txt");
        fs::write(&log, b"complete before watch\nlog line ").unwrap();
        let mut writer = fs::OpenOptions::new()
            .append(true)
            .share_mode(0)
            .open(&log)
            .unwrap();
        assert!(fs::File::open(&log).is_err());

        let mut prepared = super::prepare_watch(logs.to_str().unwrap()).unwrap();
        assert_eq!(prepared.seed_status.unwrap().level, "warn");
        assert_eq!(prepared.log_path.as_deref(), Some(log.as_path()));
        writer.write_all(b"finished\r\n").unwrap();
        drop(writer);

        let mut reader = prepared.initial_offset.open(&log).unwrap();
        let line = super::read_complete_log_line(
            &mut reader,
            &mut Vec::new(),
            &mut prepared.initial_offset.bytes,
        )
        .unwrap()
        .map(str::to_string);
        assert_eq!(line.as_deref(), Some("log line finished"));
        drop(reader);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn watcher_seeds_only_completed_lines_and_starts_reading_at_the_partial_line() {
        let root = temp_dir("watch-seed");
        let logs = root.join("Logs");
        fs::create_dir(&logs).unwrap();
        let complete_line = "2/22 20:15:10.000  ZONE_CHANGED,\"Complete zone\"\r\n";
        let partial_line = "2/22 20:15:11.000  ZONE_CHANGED,\"Partial zone\"";
        use std::io::Write;

        let log = logs.join("WoWCombatLog.txt");
        fs::write(&log, format!("{complete_line}{partial_line}")).unwrap();

        let mut prepared = super::prepare_watch(logs.to_str().unwrap()).unwrap();

        assert_eq!(prepared.initial_offset.bytes, complete_line.len() as u64);
        assert_eq!(
            prepared.seed_status.unwrap().message,
            "Context seeded: Complete zone"
        );
        fs::OpenOptions::new()
            .append(true)
            .open(&log)
            .unwrap()
            .write_all(b"\r\n")
            .unwrap();
        let mut reader = prepared.initial_offset.open(&log).unwrap();
        let mut buffer = Vec::new();
        assert_eq!(
            super::read_complete_log_line(
                &mut reader,
                &mut buffer,
                &mut prepared.initial_offset.bytes
            )
            .unwrap(),
            Some(partial_line)
        );
        assert_eq!(
            super::read_complete_log_line(
                &mut reader,
                &mut buffer,
                &mut prepared.initial_offset.bytes
            )
            .unwrap(),
            None
        );
        drop(reader);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn finishing_a_recording_saves_its_markers_before_mythic_plus_rename() {
        use crate::recording::metadata::{
            append_manual_marker, read_recording_metadata, rename_finalized_recording_if_named,
            update_manual_marker_name_in_sidecar, MANUAL_MARKER_EVENT_TYPE,
        };

        let root = temp_dir("watch-recording-finish");
        let output_path = root.join("screen_recording_20260908_151832.mp4");
        fs::write(&output_path, b"video").unwrap();
        let mut watch_state = running_watch();
        super::begin_watch_recording_session(
            &mut watch_state,
            output_path.clone(),
            std::time::Instant::now(),
            Default::default(),
        );
        {
            let mut accumulator = watch_state.metadata_accumulator.lock().unwrap();
            accumulator.consume_combat_log_line(
                "2/22 20:15:11.000  CHALLENGE_MODE_START,\"Voidscar Arena\",2805,557,14",
                0.25,
            );
        }
        append_manual_marker(&output_path, 1.0).unwrap();
        update_manual_marker_name_in_sidecar(&output_path, 1.0, 0, Some("Hold kick".into()))
            .unwrap();

        assert!(
            super::take_watch_recording_snapshot(&mut watch_state, &root.join("other.mp4"))
                .unwrap()
                .is_none()
        );
        assert_eq!(
            watch_state.recording_output_path.as_ref(),
            Some(&output_path)
        );
        assert_eq!(
            read_recording_metadata(&output_path)
                .unwrap()
                .unwrap()
                .key_level,
            None
        );

        let snapshot = super::take_watch_recording_snapshot(&mut watch_state, &output_path)
            .unwrap()
            .unwrap();
        let mut writes = 0;
        super::retry_final_metadata_write(|| {
            writes += 1;
            if writes == 1 {
                return Err("sidecar temporarily locked".into());
            }
            super::write_recording_metadata_snapshot(&output_path, snapshot.clone())
        })
        .unwrap();
        assert_eq!(writes, 2);
        assert!(watch_state.recording_output_path.is_none());
        assert!(!watch_state
            .metadata_accumulator
            .lock()
            .unwrap()
            .is_recording_session_active());

        let renamed_path = rename_finalized_recording_if_named(output_path.to_str().unwrap());
        assert_eq!(
            PathBuf::from(&renamed_path),
            root.join("voidscar-arena-14-20260908-1518.mp4")
        );
        let renamed_metadata = read_recording_metadata(renamed_path.as_ref())
            .unwrap()
            .unwrap();
        let markers = renamed_metadata
            .important_events
            .iter()
            .filter(|event| event.event_type == MANUAL_MARKER_EVENT_TYPE)
            .collect::<Vec<_>>();
        assert_eq!(markers.len(), 1);
        assert_eq!(markers[0].name.as_deref(), Some("Hold kick"));
        assert_eq!(
            renamed_metadata.important_event_counts[MANUAL_MARKER_EVENT_TYPE],
            1
        );
        assert!(read_recording_metadata(&output_path).unwrap().is_none());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn returns_final_metadata_error_after_bounded_retries() {
        let mut writes = 0;
        let result = super::retry_final_metadata_write(|| {
            writes += 1;
            Err("sidecar locked".into())
        });
        assert_eq!(result, Err("sidecar locked".into()));
        assert_eq!(writes, 3);
    }

    #[test]
    fn accepts_retail_folder_without_combat_log() {
        let root = temp_dir("retail");
        let retail = root.join("_retail_");
        fs::create_dir(&retail).expect("retail directory");

        assert!(wow_folder_is_valid(&retail));
        assert_eq!(
            find_latest_combat_log_in_directory(&retail.join("Logs")).unwrap(),
            None
        );

        fs::remove_dir_all(root).expect("cleanup");
    }

    #[test]
    fn accepts_logs_folder_without_combat_log() {
        let root = temp_dir("logs");
        let logs = root.join("Logs");
        fs::create_dir(&logs).expect("logs directory");

        assert!(wow_folder_is_valid(&logs));
        assert_eq!(find_latest_combat_log_in_directory(&logs).unwrap(), None);

        fs::remove_dir_all(root).expect("cleanup");
    }

    #[test]
    fn rejects_empty_or_missing_folder() {
        assert!(!wow_folder_is_valid(std::path::Path::new("")));
        let missing = std::env::temp_dir().join("floorpov-missing-wow-folder");
        let _ = fs::remove_dir_all(&missing);
        assert!(!wow_folder_is_valid(&missing));
    }
}
