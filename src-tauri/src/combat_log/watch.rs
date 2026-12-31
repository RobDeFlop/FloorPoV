use floorpov_combat_log::{
    extract_combat_trigger_event, extract_log_timestamp, may_trigger_activity, LogTimestamp,
};
use notify::{Event, EventKind, RecursiveMode, Watcher};
use std::collections::HashSet;
use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use crate::recording::metadata::{
    update_manual_marker_name_in_sidecar, write_recording_metadata_snapshot,
    RecordingMetadataSnapshot,
};
use crate::recording::{RecordingCutoff, SharedRecordingState};

use super::metadata::{
    persist_recording_metadata_snapshot, BoundActivity, RecordingMetadataAccumulator,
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
pub(crate) struct WatchLifecycle {
    generation: u64,
    running: Option<WatchState>,
}

impl WatchLifecycle {
    fn stop(&mut self) -> Option<WatchState> {
        self.generation = self.generation.wrapping_add(1);
        self.running.take()
    }
}

pub(crate) type CombatWatch = Arc<Mutex<WatchLifecycle>>;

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

pub(crate) async fn configure(
    watch: &CombatWatch,
    app: AppHandle,
    generation: u64,
    folder: Option<String>,
) -> Result<(), String> {
    let state = app.state::<SharedRecordingState>().inner().clone();
    let emitter = app.clone();
    configure_with(
        watch,
        &state,
        generation,
        folder,
        move || emit_combat_watch_status(&emitter, "info", "Combatlog watcher stopped", None),
        move |prepared| activate_watch(&app, generation, prepared),
    )
    .await
}

async fn configure_with(
    watch: &CombatWatch,
    state: &SharedRecordingState,
    generation: u64,
    folder: Option<String>,
    stopped: impl FnOnce() + Send + 'static,
    activate: impl FnOnce(PreparedWatch) -> WatchState + Send + 'static,
) -> Result<(), String> {
    let watch = watch.clone();
    let status = tokio::task::spawn_blocking(move || {
        let token = {
            let mut state = watch.lock().map_err(|error| error.to_string())?;
            if let Some(previous) = state.stop() {
                if let Some(handle) = previous.handle.as_ref() {
                    handle.abort();
                }
                persist_watch_metadata_if_configured(&previous);
                stopped();
            }
            state.generation
        };
        let Some(folder) = folder else {
            return Ok(None);
        };
        if folder.is_empty() {
            return Ok(Some("Auto recording: set WoW folder in Settings.".into()));
        }
        let started = start_watch(&watch, token, || prepare_watch(&folder), |_| {}, activate);
        if started.is_err() && !validate_wow_folder(folder) {
            return Ok(Some("Auto recording: WoW folder is invalid.".into()));
        }
        started?;
        Ok::<_, String>(None)
    })
    .await
    .map_err(|error| error.to_string())??;
    if let Some(message) = status {
        state.write().await.watcher_unavailable(generation, message);
    }
    Ok(())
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

fn activate_watch(app_handle: &AppHandle, generation: u64, prepared: PreparedWatch) -> WatchState {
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
            &app_handle_clone,
            generation,
            logs_directory,
            log_path_clone,
            initial_offset,
            start_time,
            metadata_accumulator_clone,
        )
        .await
        {
            tracing::error!("Combat log watcher stopped: {error}");
            app_handle_clone
                .state::<SharedRecordingState>()
                .write()
                .await
                .watcher_failed(generation);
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

pub(crate) fn attach_recording(
    watch: &CombatWatch,
    output: &Path,
    origin: Instant,
    cutoff: RecordingCutoff,
) -> Result<Option<BoundActivity>, String> {
    let mut state = watch.lock().map_err(|error| error.to_string())?;
    let Some(watch_state) = state.running.as_mut() else {
        return Ok(None);
    };
    if watch_state.recording_output_path.as_deref() == Some(output) {
        return Ok(None);
    }
    begin_watch_recording_session(watch_state, output.to_path_buf(), origin, cutoff)
}

pub(crate) fn detach_combat_watch_recording(
    watch: &CombatWatch,
    output_path: &Path,
) -> Result<Option<RecordingMetadataSnapshot>, String> {
    let mut state = watch.lock().map_err(|error| error.to_string())?;
    let Some(watch_state) = state.running.as_mut() else {
        return Ok(None);
    };
    take_watch_recording_snapshot(watch_state, output_path)
}

pub(crate) fn persist_final_metadata(
    output_path: &Path,
    snapshot: Option<RecordingMetadataSnapshot>,
) -> Result<(), String> {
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
    watch_state.recording_output_path = None;
    Ok(Some(accumulator.take_final_snapshot()))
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
) -> Result<Option<BoundActivity>, String> {
    watch_state.recording_output_path = Some(output_path);
    let elapsed_seconds =
        watch_state.start_time.elapsed().as_secs_f64() - origin.elapsed().as_secs_f64();

    let mut accumulator = watch_state
        .metadata_accumulator
        .lock()
        .map_err(|error| error.to_string())?;
    accumulator.begin_media_session(elapsed_seconds, cutoff);
    Ok(accumulator.current_activity())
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
    app_handle: &AppHandle,
    generation: u64,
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

    let status = if initial_log_path.is_some() {
        "Combatlog watcher active!"
    } else {
        "Combatlog watcher waiting for WoWCombatLog*.txt"
    };
    app_handle
        .state::<SharedRecordingState>()
        .write()
        .await
        .watcher_status(generation, Some(status.into()));
    let mut current_log_path = initial_log_path;
    let mut file_offset = initial_offset;
    let mut retired_log_paths = HashSet::new();
    // Catch up after subscribing, including lines completed while the watcher was arming.
    loop {
        if let Some(latest_log_path) =
            find_latest_combat_log_excluding(&logs_directory, &retired_log_paths)?
        {
            apply_latest_combat_log_path(
                (app_handle, generation),
                &mut current_log_path,
                &mut file_offset,
                &mut retired_log_paths,
                latest_log_path,
                start_time,
                &metadata_accumulator,
            )
            .await?;
        }

        if let Some(log_path) = current_log_path.as_ref() {
            if let Err(error) = read_and_emit_new_events(
                app_handle,
                generation,
                log_path,
                &mut file_offset,
                start_time,
                &metadata_accumulator,
            )
            .await
            {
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

async fn apply_latest_combat_log_path(
    (app_handle, generation): (&AppHandle, u64),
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
            generation,
            &old_log_path,
            file_offset,
            start_time,
            metadata_accumulator,
        )
        .await
        {
            tracing::warn!(
                old_log = %old_log_path.display(),
                "Failed to drain combat log before switching files: {error}"
            );
        }

        retired_log_paths.insert(old_log_path);
        let state = app_handle.state::<SharedRecordingState>();
        for trigger_event in retire_log(&state, generation, metadata_accumulator).await? {
            tracing::info!(
                mode = %trigger_event.mode,
                "Combat log rotated with an open activity; emitting end trigger"
            );
            emit_combat_trigger_event(app_handle, &trigger_event);
        }
    }

    *current_log_path = Some(latest_log_path);
    *file_offset = WatchLogOffset::default();
    app_handle
        .state::<SharedRecordingState>()
        .write()
        .await
        .watcher_status(generation, Some("Combatlog watcher active!".into()));
    emit_combat_watch_status(app_handle, "info", "Combatlog watcher active!", None);
    Ok(())
}

async fn retire_log(
    state: &SharedRecordingState,
    generation: u64,
    metadata: &Mutex<RecordingMetadataAccumulator>,
) -> Result<Vec<CombatTriggerEvent>, String> {
    // Completion must not admit a queued activity between detecting its abandonment
    // and applying the end. A log can contain both a key and a match without ends.
    let mut gate = state.write().await;
    let mut accumulator = metadata.lock().map_err(|error| error.to_string())?;
    let mut ends = Vec::new();
    while let Some(end) = accumulator.take_abandoned_auto_session_end_trigger() {
        gate.combat_trigger(generation, &end);
        ends.push(end);
    }
    Ok(ends)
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

async fn read_and_emit_new_events(
    app_handle: &AppHandle,
    generation: u64,
    log_path: &Path,
    file_offset: &mut WatchLogOffset,
    start_time: Instant,
    metadata_accumulator: &Arc<Mutex<RecordingMetadataAccumulator>>,
) -> Result<(), String> {
    let mut reader = file_offset
        .open(log_path)
        .map_err(|error| error.to_string())?;
    let mut buffer = Vec::new();
    let state = app_handle.state::<SharedRecordingState>();

    while let Some(line) = read_complete_log_line(&mut reader, &mut buffer, &mut file_offset.bytes)
        .map_err(|error| error.to_string())?
    {
        let (trigger, event) = apply_live_line(
            &state,
            generation,
            metadata_accumulator,
            line,
            start_time.elapsed().as_secs_f64(),
        )
        .await?;
        if let Some(trigger) = trigger {
            emit_combat_trigger_event(app_handle, &trigger);
        }
        if let Some(event) = event {
            emit_combat_event(app_handle, &event);
        }
    }

    Ok(())
}

pub(crate) async fn apply_live_line(
    state: &SharedRecordingState,
    generation: u64,
    metadata: &Mutex<RecordingMetadataAccumulator>,
    line: &str,
    elapsed_seconds: f64,
) -> Result<(Option<CombatTriggerEvent>, Option<CombatEvent>), String> {
    if !may_trigger_activity(line) {
        let result = consume_live_line(metadata, line, elapsed_seconds)?;
        debug_assert!(result.0.is_none());
        return Ok(result);
    }
    // As at rotation, lock the gate before the accumulator. Stop and completion
    // must see the context change and its policy input together.
    let mut gate = state.write().await;
    let (trigger, event) = consume_live_line(metadata, line, elapsed_seconds)?;
    if let Some(trigger) = &trigger {
        gate.combat_trigger(generation, trigger);
    }
    Ok((trigger, event))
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
pub(crate) async fn configure_without_events(
    watch: &CombatWatch,
    state: &SharedRecordingState,
    generation: u64,
    folder: Option<String>,
) -> Result<bool, String> {
    configure_with(
        watch,
        state,
        generation,
        folder,
        || {},
        |prepared| WatchState {
            handle: None,
            start_time: prepared.start_time,
            recording_output_path: None,
            metadata_accumulator: prepared.metadata_accumulator,
        },
    )
    .await?;
    let active = watch.lock().unwrap().running.is_some();
    Ok(active)
}

#[cfg(test)]
pub(crate) async fn synthetic_rotation(
    state: &SharedRecordingState,
    watch: &CombatWatch,
    generation: u64,
) -> Vec<CombatTriggerEvent> {
    let metadata = watch
        .lock()
        .unwrap()
        .running
        .as_ref()
        .unwrap()
        .metadata_accumulator
        .clone();
    retire_log(state, generation, &metadata).await.unwrap()
}

#[cfg(test)]
pub(crate) fn synthetic_metadata(watch: &CombatWatch) -> Arc<Mutex<RecordingMetadataAccumulator>> {
    let mut lifecycle = watch.lock().unwrap();
    let state = lifecycle.running.get_or_insert_with(|| WatchState {
        handle: None,
        start_time: Instant::now(),
        recording_output_path: None,
        metadata_accumulator: Default::default(),
    });
    state.metadata_accumulator.clone()
}

#[cfg(test)]
mod tests;
