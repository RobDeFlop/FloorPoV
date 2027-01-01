use super::*;
use crate::recording::{
    self,
    tests::{write_library_mp4_fixture, RecordingTestFolder},
    RecordingOnQuit,
};
use floorpov_capture::recorder::{qualification::finish_tracks, CaptureControl};
use std::fs;
use std::sync::{Arc, Mutex};

pub(in crate::recording) enum InterruptAt {
    Recording,
    Startup,
    CancelledStartup,
}

pub(in crate::recording) enum Script {
    Picker,
    Cancel,
    Denied,
    Capture,
    BlockClockedJoin,
    BlockClockedMux,
    BlockClockedVerification,
    BlockPacketInspection,
    Revoke,
    ReplacePublished,
    Hold(std::sync::mpsc::Receiver<()>, bool),
    Interrupt {
        at: InterruptAt,
        saving: std::sync::mpsc::Sender<PathBuf>,
        resume: std::sync::mpsc::Receiver<()>,
    },
    Switch(fn(&mut Session) -> Result<(), String>),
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
    fn record(&self, _: &mut (), session: &mut Session) -> Result<(), VideoError> {
        if let Self::Switch(run) = self {
            return run(session).map_err(Into::into);
        }
        if let Self::WaitingForMedia(ready) = self {
            ready.send(()).unwrap();
            while !session.stopping() {
                std::thread::sleep(Duration::from_millis(5));
            }
            // A late first frame racing cancellation must not reactivate the session.
            return session.media_started(Instant::now()).map_err(Into::into);
        }
        let path = session.workspace.join("native.mp4");
        write_library_mp4_fixture(&path, 1024);
        if let Self::Interrupt { at, .. } = self {
            match at {
                InterruptAt::Recording => {
                    session.media_started(Instant::now() - Duration::from_secs(2))?
                }
                InterruptAt::CancelledStartup => session.state.blocking_write().manual_stop(),
                InterruptAt::Startup => {}
            }
            session.finished_segment(path, Duration::from_secs(1));
            return Err("Writer exited after flushing frames".into());
        }
        session.media_started(Instant::now() - Duration::from_secs(2))?;
        if matches!(self, Self::BlockClockedJoin) {
            session.state.blocking_write().manual_stop();
            // Windows denies copying the segment over a directory.
            fs::create_dir(session.workspace.join("finalized.mp4")).unwrap();
            return session.join_video(
                Path::new(""),
                &[path],
                &session.workspace.join("video.mp4"),
            );
        }
        if matches!(
            self,
            Self::BlockClockedMux | Self::BlockClockedVerification | Self::BlockPacketInspection
        ) {
            session.state.blocking_write().manual_stop();
            // Launching a directory as an executable fails with Windows access denied.
            let binary = session.workspace.join("blocked.exe");
            fs::create_dir(&binary).unwrap();
            let video = session.workspace.join("video.mp4");
            if matches!(self, Self::BlockPacketInspection) {
                let second = session.workspace.join("second.mp4");
                write_library_mp4_fixture(&second, 1024);
                return session.join_video(&binary, &[path, second], &video);
            }
            session.join_video(&binary, &[path], &video).unwrap();
            if matches!(self, Self::BlockClockedMux) {
                return finish_tracks(&binary, video, None, 121, 120)
                    .map(|_| ())
                    .map_err(Into::into);
            }
            return floorpov_capture::packets::verify_clocked(&binary, &video, 120, 60, None)
                .map_err(Into::into);
        }
        session.finished_segment(path, Duration::from_secs(3));
        if let Self::Hold(release, failed) = self {
            release.recv_timeout(Duration::from_secs(8)).unwrap();
            if *failed {
                return Err("Source access revoked".into());
            }
        }
        if matches!(self, Self::Revoke) {
            return Err("Source access revoked".into());
        }
        while !session.stopping() {
            std::thread::sleep(Duration::from_millis(5));
        }
        Ok(())
    }

    fn before_save(&self, output: &Path) {
        if let Self::Interrupt { saving, resume, .. } = self {
            saving.send(output.to_owned()).unwrap();
            resume.recv_timeout(Duration::from_secs(8)).unwrap();
        }
    }
}

pub(in crate::recording) async fn launch_scripted(
    state: SharedRecordingState,
    admission: Admission,
    folder: &RecordingTestFolder,
    script: Script,
) -> StartResult {
    let replace = matches!(script, Script::ReplacePublished);
    launch(
        state,
        admission,
        request(folder),
        script,
        PathBuf::new(),
        move |event| {
            if let Event::Finalized(path) = event {
                if replace {
                    let path = Path::new(path);
                    fs::rename(path, path.with_extension("kept")).unwrap();
                    write_library_mp4_fixture(path, 512);
                    storage::stamp_recording_ownership(path).unwrap();
                    fs::write(path.with_extension("meta.json"), b"replacement").unwrap();
                }
            }
        },
    )
    .await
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

fn stop_twice(session: &Session) -> Instant {
    let state = &session.state;
    let cutoff = state.blocking_read().cutoff.clone();
    let path = state
        .blocking_read()
        .current_output_path
        .clone()
        .unwrap_or_default();
    let stop = || {
        assert_eq!(
            tauri::async_runtime::block_on(recording::request_stop(state, Some("switch"))),
            path
        );
        let gate = state.blocking_read();
        assert!(gate.is_stopping && gate.stop_tx.is_none());
        assert!(Arc::ptr_eq(&cutoff, &gate.cutoff));
        gate.stop_requested_at().unwrap()
    };
    let first = stop();
    assert_eq!(stop(), first);
    first
}

fn reject_late_writers(session: &mut Session, cutoff: Instant) {
    let original = session.state.blocking_read().started_at;
    let durations = session.durations.clone();
    // The failed writer reports an older sample. Its replacement reports a newer one.
    for origin in [
        cutoff - Duration::from_secs(1),
        cutoff + Duration::from_secs(1),
    ] {
        assert_eq!(session.media_started(origin).unwrap_err(), CANCELLED);
        let gate = session.state.blocking_read();
        assert!(gate.is_stopping);
        assert_eq!(gate.stop_requested_at(), Some(cutoff));
        assert_eq!(gate.is_recording, original.is_some());
        assert_eq!(gate.started_at, original);
        assert_eq!(gate.segment_started_at, original);
        assert_eq!(session.durations, durations);
    }
}

#[test]
fn stop_during_replacement_rejects_both_writers_and_keeps_flushed_media() {
    let folder = RecordingTestFolder::new();
    let state = SharedRecordingState::default();
    let mut request = request(&folder);
    request.session_id = Some("switch".into());
    let (tx, rx) = std::sync::mpsc::channel();
    let script = Script::Switch(|session| {
        let mut cutoff = None;
        let result = session.verify_replacement(|session| {
            cutoff = Some(stop_twice(session));
            Ok(())
        });
        assert_eq!(result.as_ref().unwrap_err(), CANCELLED);
        reject_late_writers(session, cutoff.unwrap());
        assert!(session.started.is_some());
        // A joined reader can report usable footage even though startup was cancelled.
        let path = session.workspace.join("flushed.mp4");
        write_library_mp4_fixture(&path, 1024);
        session.finished_segment(path, Duration::from_secs(1));
        result
    });
    let error = tauri::async_runtime::block_on(start(
        state.clone(),
        request,
        script,
        PathBuf::new(),
        move |event| match event {
            Event::SaveWarning(message) => tx.send(message.to_owned()).unwrap(),
            _ => panic!("Cancelled startup cannot announce media or a complete save"),
        },
    ))
    .unwrap_err();
    assert_eq!(error, RecordingSaveError::Partial.to_string());
    assert!(rx
        .recv_timeout(Duration::from_secs(3))
        .unwrap()
        .contains("part"));
    assert!(state.blocking_read().completion.is_none());
    let paths: Vec<_> = fs::read_dir(folder.path())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    assert!(paths
        .iter()
        .any(|path| path.is_file() && path.extension().unwrap() == "mp4"));
    assert!(paths.iter().any(|path| path.join("flushed.mp4").is_file()));
}

#[test]
fn fallback_keeps_one_session_until_stop_and_preserves_a_failed_replacement() {
    for failed in [false, true] {
        let folder = RecordingTestFolder::new();
        let state = SharedRecordingState::default();
        let mut request = request(&folder);
        request.session_id = Some("switch".into());
        let (tx, rx) = std::sync::mpsc::channel();
        fn replace(session: &mut Session) -> Result<(), String> {
            let gate = session.state.blocking_read();
            let cutoff = gate.cutoff.clone();
            let completion = gate.completion.clone().unwrap();
            drop(gate);
            session.verify_replacement(|session| {
                assert!(session.started.is_some() && !session.stopping());
                Ok(())
            })?;
            session.media_started(Instant::now() - Duration::from_secs(2))?;
            let gate = session.state.blocking_read();
            assert!(gate.is_recording && !gate.is_stopping);
            assert_eq!(gate.session_id.as_deref(), Some("switch"));
            assert!(completion.same_channel(gate.completion.as_ref().unwrap()));
            assert!(Arc::ptr_eq(&cutoff, &gate.cutoff));
            assert!(cutoff.get().is_none());
            drop(gate);
            let path = session.workspace.join("replacement.mp4");
            write_library_mp4_fixture(&path, 1024);
            session.finished_segment(path, Duration::from_secs(2));
            let at = stop_twice(session);
            assert_eq!(cutoff.get(), Some(&at));
            reject_late_writers(session, at);
            Ok(())
        }
        let script = if failed {
            Script::Switch(|session| {
                replace(session)?;
                Err("replacement failed while draining".into())
            })
        } else {
            Script::Switch(replace)
        };
        let output = tauri::async_runtime::block_on(start(
            state.clone(),
            request,
            script,
            PathBuf::new(),
            move |event| match event {
                Event::Finalized(_) => tx.send("finalized").unwrap(),
                Event::Stopped => tx.send("stopped").unwrap(),
                Event::SaveWarning(_) => tx.send("warning").unwrap(),
                _ => {}
            },
        ))
        .unwrap();
        let events: Vec<_> = rx.iter().collect();
        assert_eq!(
            events,
            if failed {
                ["stopped", "warning"]
            } else {
                ["finalized", "stopped"]
            }
        );
        assert!(Path::new(&output.output_path).is_file());
        assert_eq!(
            fs::read_dir(folder.path())
                .unwrap()
                .flatten()
                .any(|entry| entry.path().join("replacement.mp4").is_file()),
            failed
        );
        assert!(state.blocking_read().completion.is_none());
    }
}
