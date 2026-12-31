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
        super::read_complete_log_line(&mut reader, &mut buffer, &mut prepared.initial_offset.bytes)
            .unwrap(),
        Some(partial_line)
    );
    assert_eq!(
        super::read_complete_log_line(&mut reader, &mut buffer, &mut prepared.initial_offset.bytes)
            .unwrap(),
        None
    );
    drop(reader);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn finishing_a_recording_saves_its_markers_before_mythic_plus_rename() {
    use crate::recording::metadata::{
        append_manual_marker, read_recording_metadata, update_manual_marker_name_in_sidecar,
        MANUAL_MARKER_EVENT_TYPE,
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
    )
    .unwrap();
    {
        let mut accumulator = watch_state.metadata_accumulator.lock().unwrap();
        accumulator.consume_combat_log_line(
            "2/22 20:15:11.000  CHALLENGE_MODE_START,\"Voidscar Arena\",2805,557,14",
            0.25,
        );
    }
    append_manual_marker(&output_path, 1.0).unwrap();
    update_manual_marker_name_in_sidecar(&output_path, 1.0, 0, Some("Hold kick".into())).unwrap();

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

    let renamed_path =
        crate::recording::rename_finalized_recording_if_named(output_path.to_str().unwrap());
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
