use super::*;
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

pub(crate) struct RecordingTestFolder(PathBuf);

impl RecordingTestFolder {
    pub(crate) fn new() -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "floorpov_storage_test_{}_{nonce}",
            std::process::id()
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    pub(crate) fn path(&self) -> &Path {
        &self.0
    }

    pub(crate) fn path_arg(&self) -> String {
        self.0.to_str().unwrap().to_string()
    }
}

impl Drop for RecordingTestFolder {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_dir_all(&self.0) {
            tracing::warn!("Failed to remove storage test folder: {error}");
        }
    }
}

pub(crate) fn write_library_mp4_fixture(path: &Path, media_bytes: u32) {
    let mut file = File::create(path).unwrap();
    file.write_all(b"\x00\x00\x00\x10ftypisom\x00\x00\x00\x00\x00\x00\x00\x08moov")
        .unwrap();
    file.write_all(&(media_bytes + 8).to_be_bytes()).unwrap();
    file.write_all(b"mdat").unwrap();
    file.set_len(32 + u64::from(media_bytes)).unwrap();
}

#[test]
fn reserve_recording_output_leaves_existing_mp4_untouched() {
    let folder = RecordingTestFolder::new();
    let existing_path = folder.path().join("screen_recording_20260908_151832.mp4");
    fs::write(&existing_path, b"unrelated").unwrap();

    let (reserved, reservation) =
        reserve_recording_output(folder.path(), "screen", "20260908_151832")
            .expect("an unused output filename");
    #[cfg(windows)]
    assert!(fs::rename(&reserved, folder.path().join("moved.mp4")).is_err());
    drop(reservation);
    assert_ne!(Path::new(&reserved), existing_path);
    assert_eq!(fs::metadata(reserved).unwrap().len(), 0);
    assert_eq!(fs::read(existing_path).unwrap(), b"unrelated");
}

#[cfg(windows)]
#[test]
fn prepare_recording_storage_preserves_old_recordings_when_reservation_fails() {
    let folder = RecordingTestFolder::new();
    for name in ["older.mp4", "newer.mp4"] {
        let path = folder.path().join(name);
        write_library_mp4_fixture(&path, 64);
        finish_library_recording(path.to_str().unwrap());
    }
    fs::write(
        folder.path().join("screen_recording_20260908_151832.mp4"),
        [],
    )
    .unwrap();
    for number in 2..=100 {
        let name = format!("screen_{number}_recording_20260908_151832.mp4");
        fs::write(folder.path().join(name), []).unwrap();
    }

    let result = prepare_recording_storage(folder.path(), "screen", "20260908_151832", 1, 1);
    assert!(result.is_err());
    assert!(folder.path().join("older.mp4").is_file());
    assert!(folder.path().join("newer.mp4").is_file());
}

#[cfg(windows)]
#[test]
fn prepare_recording_storage_discards_only_its_reservation_when_quota_refuses_start() {
    let folder = RecordingTestFolder::new();
    let owned = folder.path().join("owned.mp4");
    write_library_mp4_fixture(&owned, 64);
    finish_library_recording(owned.to_str().unwrap());
    let limit = fs::metadata(&owned).unwrap().len();
    let unrelated = folder.path().join("screen_recording_20260908_151832.mp4");
    fs::write(&unrelated, b"unrelated").unwrap();

    let result = prepare_recording_storage(folder.path(), "screen", "20260908_151832", limit, 1);
    assert_eq!(
        result.err().as_deref(),
        Some("Cannot delete the only recording. Increase storage limit.")
    );
    assert!(owned.is_file());
    assert_eq!(fs::read(unrelated).unwrap(), b"unrelated");
    assert!(!folder
        .path()
        .join("screen_2_recording_20260908_151832.mp4")
        .exists());
}

#[test]
fn recording_saves_a_manual_marker_without_a_combat_watch() {
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let directory = std::env::temp_dir().join(format!("floorpov-manual-marker-{unique}"));
    std::fs::create_dir(&directory).unwrap();
    let output_path = directory.join("manual.mp4");
    let mut recording = RecordingState {
        current_output_path: Some(output_path.to_string_lossy().into_owned()),
        ..RecordingState::default()
    };

    assert!(record_manual_marker(&recording).unwrap().is_none());
    assert!(metadata::read_recording_metadata(&output_path)
        .unwrap()
        .is_none());

    recording.is_recording = true;
    recording.started_at = Some(Instant::now() - std::time::Duration::from_secs(2));
    let marker = record_manual_marker(&recording).unwrap().unwrap();
    assert_eq!(marker.event_type, "MANUAL_MARKER");
    assert!(marker.timestamp >= 2.0);
    recording.is_stopping = true;
    assert!(record_manual_marker(&recording).unwrap().is_none());

    let metadata = metadata::read_recording_metadata(&output_path)
        .unwrap()
        .unwrap();
    assert_eq!(metadata.important_events.len(), 1);
    assert_eq!(metadata.important_events[0].event_type, marker.event_type);
    assert_eq!(
        metadata.important_events[0].timestamp_seconds,
        marker.timestamp
    );
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn keeping_the_window_open_releases_the_start_gate_without_stopping_capture() {
    tauri::async_runtime::block_on(async {
        let state = SharedRecordingState::default();
        let (stop_tx, mut stop_rx) = mpsc::channel(1);
        let (_completion_tx, completion_rx) = watch::channel(None);
        *state.write().await = RecordingState {
            is_recording: true,
            stop_tx: Some(stop_tx),
            completion: Some(completion_rx),
            ..RecordingState::default()
        };

        assert!(matches!(
            prepare_for_window_quit(&state).await,
            RecordingOnQuit::Capturing(_)
        ));
        assert!(state.read().await.starts_blocked_for_quit);
        cancel_window_quit(&state).await;

        let recording_state = state.read().await;
        assert!(!recording_state.starts_blocked_for_quit);
        assert!(!recording_state.is_stopping);
        assert_eq!(stop_rx.try_recv(), Err(mpsc::error::TryRecvError::Empty));
    });
}

#[test]
fn closing_while_saving_waits_for_the_result_without_sending_a_second_stop() {
    tauri::async_runtime::block_on(async {
        for outcome in [
            Ok(()),
            Err(RecordingSaveError::Video("disk full".into())),
            Err(RecordingSaveError::Metadata("sidecar locked".into())),
        ] {
            let state = SharedRecordingState::default();
            let (stop_tx, mut stop_rx) = mpsc::channel(1);
            let (completion_tx, completion_rx) = watch::channel(None);
            *state.write().await = RecordingState {
                is_recording: true,
                is_stopping: true,
                stop_tx: Some(stop_tx),
                completion: Some(completion_rx),
                ..RecordingState::default()
            };

            let RecordingOnQuit::Saving(completion) = prepare_for_window_quit(&state).await else {
                panic!("expected saving recording");
            };
            let mut pending_save = Box::pin(save_before_window_quit(&state, completion));
            assert!(
                std::future::poll_fn(|cx| {
                    std::task::Poll::Ready(
                        std::future::Future::poll(pending_save.as_mut(), cx).is_pending(),
                    )
                })
                .await
            );
            assert_eq!(stop_rx.try_recv(), Err(mpsc::error::TryRecvError::Empty));

            completion_tx.send_replace(Some(outcome.clone()));
            assert_eq!(pending_save.await, outcome);
        }
    });
}

#[test]
fn repeated_stop_keeps_the_first_cutoff_and_signals_once() {
    tauri::async_runtime::block_on(async {
        let state = SharedRecordingState::default();
        let (stop_tx, mut stop_rx) = mpsc::channel(1);
        *state.write().await = RecordingState {
            session_id: Some("pending".into()),
            stop_tx: Some(stop_tx),
            ..RecordingState::default()
        };
        let before = Instant::now();
        assert!(request_stop(&state, Some("pending")).await.is_empty());
        let cutoff = state.read().await.stop_requested_at().unwrap();
        assert!((before..=Instant::now()).contains(&cutoff));
        assert_eq!(stop_rx.try_recv(), Ok(()));
        assert!(request_stop(&state, None).await.is_empty());
        assert_eq!(state.read().await.stop_requested_at(), Some(cutoff));
        assert_eq!(
            stop_rx.try_recv(),
            Err(mpsc::error::TryRecvError::Disconnected)
        );
    });
}

#[test]
fn an_idle_quit_blocks_new_recordings_until_cancelled() {
    tauri::async_runtime::block_on(async {
        let state = SharedRecordingState::default();
        assert!(matches!(
            prepare_for_window_quit(&state).await,
            RecordingOnQuit::Idle
        ));
        assert!(ensure_recording_can_start(&*state.read().await).is_err());
        cancel_window_quit(&state).await;
        assert!(ensure_recording_can_start(&*state.read().await).is_ok());
    });
}
