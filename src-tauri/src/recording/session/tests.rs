use super::*;
use crate::recording::{
    self,
    tests::{write_library_mp4_fixture, RecordingTestFolder},
    RecordingOnQuit,
};
use std::fs;
use std::sync::{Arc, Mutex};

pub(super) enum Script {
    Picker,
    Cancel,
    Denied,
    Capture,
    Revoke,
    Wait,
    WaitingForMedia(std::sync::mpsc::Sender<()>),
    WrongScope,
}

impl Recorder for Script {
    type Selection = ();
    type Plan = ();
    fn prepare(&self, request: &Request<()>, stop: &Stop) -> Result<Ready<()>, StartError> {
        assert!(matches!(request.source, Source::Window(None)));
        match self {
            Self::Picker => return Err(StartError::ActionRequired),
            Self::Cancel => return Err(StartError::Cancelled),
            Self::Denied => return Err(StartError::Unavailable("Source unavailable".into())),
            Self::Wait => {
                while !cancelled(stop) {
                    std::thread::sleep(Duration::from_millis(5));
                }
                return Err(StartError::Cancelled);
            }
            _ => {}
        }
        Ok(Ready {
            platform: (),
            window_only: !matches!(self, Self::WrongScope),
            audio: Audio::Game,
            width: 640,
            height: 360,
            estimated_bytes: 64,
            prefix: "picker".into(),
        })
    }
    fn record(&self, _: &mut (), session: &mut Session) -> Result<(), String> {
        if let Self::WaitingForMedia(ready) = self {
            ready.send(()).unwrap();
            while !session.stopping() {
                std::thread::sleep(Duration::from_millis(5));
            }
            // A late first frame racing cancellation must not reactivate the session.
            return session.media_started(Instant::now());
        }
        let path = session.workspace.join("native.mp4");
        write_library_mp4_fixture(&path, 1024);
        session.media_started(Instant::now() - Duration::from_secs(2))?;
        session.finished_segment(path, Duration::from_secs(3));
        if matches!(self, Self::Revoke) {
            return Err("Source access revoked".into());
        }
        while !session.stopping() {
            std::thread::sleep(Duration::from_millis(5));
        }
        Ok(())
    }
}

pub(super) fn request(folder: &RecordingTestFolder) -> Request<()> {
    Request {
        session_id: None,
        source: Source::Window(None),
        audio: Audio::Game,
        rate: 30,
        quality: "high".into(),
        folder: folder.path().to_owned(),
        max_bytes: u64::MAX,
        unattended: true,
    }
}

#[test]
fn picker_does_not_consume_quota_or_start_time_and_can_retry_without_a_window_id() {
    let folder = RecordingTestFolder::new();
    let state = SharedRecordingState::default();
    for name in ["older.mp4", "newer.mp4"] {
        let path = folder.path().join(name);
        write_library_mp4_fixture(&path, 1024);
        recording::finish_library_recording(path.to_str().unwrap());
    }
    tauri::async_runtime::block_on(async {
        for script in [
            Script::Picker,
            Script::Cancel,
            Script::Denied,
            Script::WrongScope,
        ] {
            let needs_action = matches!(script, Script::Picker);
            let mut blocked = request(&folder);
            blocked.max_bytes = 1;
            let error = start(state.clone(), blocked, script, PathBuf::new(), |_| {
                panic!("No media events while blocked")
            })
            .await
            .unwrap_err();
            if needs_action {
                assert!(error.contains("Automatic recording needs access"));
            }
            let idle = state.read().await;
            assert!(idle.completion.is_none() && !idle.is_recording);
            assert!(recording::record_manual_marker(&idle).unwrap().is_none());
            assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 2);
        }
        let published = Arc::new(Mutex::new(Vec::new()));
        let events = published.clone();
        let output = start(
            state.clone(),
            request(&folder),
            Script::Capture,
            PathBuf::new(),
            move |event| {
                if let Event::Finalized(path) = event {
                    events.lock().unwrap().push(path.to_owned());
                }
            },
        )
        .await
        .unwrap();
        assert!(output.elapsed_ms >= 2000);
        let marker = recording::record_manual_marker(&*state.read().await)
            .unwrap()
            .unwrap();
        assert!((2.0..3.0).contains(&marker.timestamp));
        let RecordingOnQuit::Capturing(completion) =
            recording::prepare_for_window_quit(&state).await
        else {
            panic!("missing session");
        };
        recording::save_before_window_quit(&state, completion)
            .await
            .unwrap();
        assert_eq!(*published.lock().unwrap(), vec![output.output_path.clone()]);
        let path = Path::new(&output.output_path);
        assert!(path.is_file());
        let metadata = recording::metadata::read_recording_metadata(path)
            .unwrap()
            .unwrap();
        assert_eq!(
            metadata.important_events[0].timestamp_seconds,
            marker.timestamp
        );
    });
}

#[test]
fn quit_cancels_pending_start_and_concurrent_start_cannot_claim_the_gate() {
    let folder = RecordingTestFolder::new();
    let state = SharedRecordingState::default();
    tauri::async_runtime::block_on(async {
        let pending = tauri::async_runtime::spawn(start(
            state.clone(),
            request(&folder),
            Script::Wait,
            PathBuf::new(),
            |_| {},
        ));
        while state.read().await.completion.is_none() {
            tokio::task::yield_now().await;
        }
        assert!(!state.read().await.is_recording);
        assert!(start(
            state.clone(),
            request(&folder),
            Script::Capture,
            PathBuf::new(),
            |_| {}
        )
        .await
        .is_err());
        let RecordingOnQuit::Saving(completion) = recording::prepare_for_window_quit(&state).await
        else {
            panic!("expected pending session");
        };
        recording::save_before_window_quit(&state, completion)
            .await
            .unwrap();
        assert_eq!(pending.await.unwrap().unwrap_err(), CANCELLED);
        assert!(state.read().await.completion.is_none());
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 0);
    });
}

#[test]
fn delayed_stop_cannot_cancel_a_different_session_or_read_its_path() {
    let folder = RecordingTestFolder::new();
    let state = SharedRecordingState::default();
    tauri::async_runtime::block_on(async {
        let mut current = request(&folder);
        current.session_id = Some("current".into());
        let output = start(
            state.clone(),
            current,
            Script::Capture,
            PathBuf::new(),
            |_| {},
        )
        .await
        .unwrap();
        let mut completion = state.read().await.completion.clone().unwrap();
        assert!(recording::request_stop(&state, Some("old"))
            .await
            .is_empty());
        assert_eq!(state.read().await.stop_requested_at(), None);
        assert_eq!(
            recording::request_stop(&state, Some("current")).await,
            output.output_path
        );
        tokio::time::timeout(Duration::from_secs(3), completion.wait_for(Option::is_some))
            .await
            .unwrap()
            .unwrap();
        assert!(state.read().await.session_id.is_none());
    });
}

#[test]
fn stopping_before_first_media_ignores_late_progress_and_releases_the_reservation() {
    let folder = RecordingTestFolder::new();
    let state = SharedRecordingState::default();
    let (ready, waiting) = std::sync::mpsc::channel();
    let pending = tauri::async_runtime::spawn(start(
        state.clone(),
        request(&folder),
        Script::WaitingForMedia(ready),
        PathBuf::new(),
        |_| panic!("No media events before start"),
    ));
    waiting.recv_timeout(Duration::from_secs(3)).unwrap();
    let stop = {
        let mut gate = state.blocking_write();
        assert!(!gate.is_recording && gate.started_at.is_none());
        assert!(recording::record_manual_marker(&gate).unwrap().is_none());
        gate.take_stop_signal().unwrap()
    };
    tauri::async_runtime::block_on(async {
        recording::signal_stop(stop).await;
        assert_eq!(pending.await.unwrap().unwrap_err(), CANCELLED);
        assert!(recording::ensure_recording_can_start(&*state.read().await).is_ok());
    });
    assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 0);
}

#[test]
fn revocation_keeps_the_prepared_segment_and_warns_instead_of_reporting_full_success() {
    let folder = RecordingTestFolder::new();
    let state = SharedRecordingState::default();
    let (tx, rx) = std::sync::mpsc::channel();
    let output = tauri::async_runtime::block_on(start(
        state.clone(),
        request(&folder),
        Script::Revoke,
        PathBuf::new(),
        move |event| match event {
            Event::SaveWarning(message) => tx.send(message.to_owned()).unwrap(),
            Event::Finalized(_) => panic!("revoked session was reported complete"),
            _ => {}
        },
    ))
    .unwrap();
    assert!(rx
        .recv_timeout(Duration::from_secs(3))
        .unwrap()
        .contains("part"));
    assert!(Path::new(&output.output_path).is_file());
    assert!(fs::read_dir(folder.path())
        .unwrap()
        .flatten()
        .any(|entry| entry.path().join("native.mp4").is_file()));
    assert!(!state.blocking_read().is_recording);
}
