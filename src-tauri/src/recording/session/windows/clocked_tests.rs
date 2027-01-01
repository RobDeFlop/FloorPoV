use super::*;
use clocked::*;
use floorpov_capture::{
    audio_pipeline::SYSTEM_AUDIO_CHANNEL_COUNT,
    probe::Failure,
    segment_runner::{Outcome, Restart, Transition},
    MediaError,
};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc, Arc,
};
use std::thread::{self, sleep};

use WindowCaptureAvailability::{Available, Closed, Minimized};

fn switched(frames: u64) -> Outcome {
    Outcome {
        transition: Transition::Switch(RuntimeCaptureMode::Black),
        frames,
        duration: Duration::from_secs_f64(frames as f64 / 60.0),
        damaged: false,
    }
}

fn stopped(frames: u64) -> Outcome {
    Outcome {
        transition: Transition::Stop,
        ..switched(frames)
    }
}

fn black_writer(state: &SharedRecordingState) -> BlackWriter {
    let state = state.clone();
    let (resume, next) = mpsc::channel();
    let writer = thread::spawn(move || {
        write_black(
            std::io::sink(),
            &media_clock(&state),
            &AtomicBool::new(false),
            || Available,
            60,
            60,
            resume,
        )
    });
    BlackWriter {
        writer,
        next,
        path: "black.mp4".into(),
    }
}

fn restoring_session(start: Instant) -> Session {
    let state = SharedRecordingState::default();
    let (stop_tx, stop) = tokio::sync::mpsc::channel(1);
    {
        let mut gate = state.blocking_write();
        gate.started_at = Some(start);
        gate.stop_tx = Some(stop_tx);
    }
    Session {
        state,
        stop,
        started: None,
        emit: Box::new(|_| panic!("No visible media was confirmed")),
        requested_at: start,
        output: RecordingStartedPayload {
            output_path: String::new(),
            width: 640,
            height: 360,
            elapsed_ms: 0,
        },
        workspace: PathBuf::new(),
        paths: Vec::new(),
        durations: Vec::new(),
        retain_parts: false,
        audio_start: None,
        writer_interrupted: Default::default(),
        visible_warning: None,
    }
}

fn starting_session() -> (Session, tokio::sync::oneshot::Receiver<StartResult>) {
    let mut session = restoring_session(Instant::now());
    session.state.blocking_write().started_at = None;
    let (started, result) = tokio::sync::oneshot::channel();
    session.started = Some(started);
    (session, result)
}

fn request_stop(state: &SharedRecordingState) -> Instant {
    let mut gate = state.blocking_write();
    gate.take_stop_signal().unwrap().try_send(()).unwrap();
    gate.stop_requested_at().unwrap()
}

#[test]
fn stop_cancels_an_initial_segment_and_rejects_late_media() {
    let mut session = restoring_session(Instant::now());
    let cutoff = request_stop(&session.state);
    let outcome =
        Outcome::before_spawn(&session, &mut None, || panic!("No restore pending")).unwrap();
    assert!(matches!(
        outcome.transition,
        Transition::Failure(Failure::Cancelled)
    ));
    assert!(SegmentControl::media_started(&mut session, cutoff + Duration::from_secs(1)).is_err());
    assert_eq!(session.stop_cutoff(), Some(cutoff));
    assert!(session.state.blocking_read().segment_started_at.is_none());
}

#[test]
fn stop_before_spawn_fixes_one_cutoff_for_black_pcm_and_combat() {
    let start = Instant::now() - Duration::from_secs(2);
    let session = restoring_session(start);
    let mut combat = crate::combat_log::metadata::RecordingMetadataAccumulator::default();
    combat.begin_media_session(0.0, session.state.blocking_read().cutoff.clone());
    combat.consume_combat_log_line("2/22 20:15:00.000  ENCOUNTER_START,1,Fixture,16,20", 0.1);
    let black = black_writer(&session.state);
    let mut reply = Some(black.next.recv_timeout(Duration::from_secs(1)).unwrap());
    assert!(Outcome::before_spawn(&session, &mut reply, || Available).is_none());
    let cutoff = request_stop(&session.state);
    assert!(session.state.blocking_write().take_stop_signal().is_none());
    let window = Outcome::before_spawn(&session, &mut reply, || Available).unwrap();
    let mut paths = Vec::new();
    let written = black.finish(&mut paths).unwrap();
    assert!(window.clean() && !window.bounced());
    assert!(matches!(window.transition, Transition::Stop));
    assert_eq!(window.frames, 0);
    assert_eq!(paths, [PathBuf::from("black.mp4")]);
    assert_eq!(
        session.state.blocking_read().stop_requested_at(),
        Some(cutoff)
    );
    assert_eq!(60 + written, frame_index(start, cutoff, 60));

    let mut pcm = Vec::new();
    let expected = sample_index(start, cutoff) * SYSTEM_AUDIO_CHANNEL_COUNT * 2;
    write_pcm(
        &mut pcm,
        [vec![1; expected + 3840]],
        &session.clock(),
        start,
        None,
    )
    .unwrap();
    assert_eq!(pcm.len(), expected);
    combat.consume_combat_log_line("2/22 20:15:03.000  ENCOUNTER_END,1,Fixture,16,20,1", 3.0);
    let saved = combat.snapshot();
    assert_eq!(saved.important_events.len(), 1);
    assert_eq!(saved.important_events[0].event_type, "ENCOUNTER_START");
}

#[test]
fn interrupted_or_closed_restore_before_spawn_fails_the_waiting_writer() {
    for availability in [Available, Minimized, Closed] {
        let session = restoring_session(Instant::now() - Duration::from_secs(2));
        let black = black_writer(&session.state);
        let mut reply = Some(black.next.recv_timeout(Duration::from_secs(1)).unwrap());
        if availability == Closed {
            request_stop(&session.state);
        } else {
            session.writer_interrupted.store(true, Ordering::Release);
            assert!(!session.stopping());
        }
        let window = Outcome::before_spawn(&session, &mut reply, || availability).unwrap();
        assert!(!window.clean() && !window.bounced());
        assert!(black.finish(&mut Vec::new()).is_err());
    }
}

#[test]
fn clean_stop_after_launch_without_window_media_finishes_black() {
    let start = Instant::now() - Duration::from_secs(2);
    let session = restoring_session(start);
    let state = &session.state;
    let black = black_writer(state);
    let reply = black.next.recv_timeout(Duration::from_secs(1)).unwrap();
    let cutoff = request_stop(state);
    let window = stopped(0).finish_restart(reply, None, Available, || {
        state.blocking_read().stop_requested_at()
    });
    assert!(window.clean() && !window.bounced());
    let written = black.finish(&mut Vec::new()).unwrap();
    assert_eq!(60 + written, frame_index(start, cutoff, 60));
}

#[test]
fn reminimize_before_progress_keeps_the_flushed_window_frames() {
    let state = SharedRecordingState::default();
    let start = Instant::now() - Duration::from_secs(2);
    state.blocking_write().started_at = Some(start);
    let black = black_writer(&state);
    let reply = black.next.recv_timeout(Duration::from_secs(1)).unwrap();
    // Switch(Black) won the race with media_started. Only the joined reader
    // has the six encoded frames and the pre-encode origin for this restart.
    let sampled = Instant::now();
    sleep(Duration::from_millis(100));
    // Stop arrives while q drains. It must not extend black over those frames.
    {
        let mut gate = state.blocking_write();
        gate.cutoff
            .set(sampled + Duration::from_millis(100))
            .unwrap();
        gate.is_stopping = true;
    }
    let window = switched(6).finish_restart(reply, Some(sampled), Minimized, || {
        state.blocking_read().stop_requested_at()
    });
    assert!(!window.damaged && !window.bounced());
    let written = black.finish(&mut Vec::new()).unwrap();
    assert_eq!(
        60 + written + window.frames,
        frame_index(start, sampled, 60) + 6
    );
}

#[test]
fn empty_restarts_keep_one_black_span_until_resume_or_stop() {
    for stop in [false, true] {
        let state = SharedRecordingState::default();
        let start = Instant::now() - Duration::from_secs(2);
        state.blocking_write().started_at = Some(start);
        let black = black_writer(&state);
        let retry = || black.next.recv_timeout(Duration::from_secs(1)).unwrap();
        for _ in 0..2 {
            assert!(switched(0)
                .finish_restart(retry(), None, Minimized, || state
                    .blocking_read()
                    .stop_requested_at())
                .bounced());
        }
        let reply = retry();
        let at = Instant::now();
        if stop {
            let mut gate = state.blocking_write();
            gate.cutoff.set(at).unwrap();
            gate.is_stopping = true;
            drop(gate);
            assert!(switched(0)
                .finish_restart(reply, None, Minimized, || state
                    .blocking_read()
                    .stop_requested_at())
                .bounced());
            assert!(black.next.recv_timeout(Duration::from_secs(1)).is_err());
        } else {
            reply.send(Restart::Window(at)).unwrap();
        }
        let mut paths = Vec::new();
        let written = black.finish(&mut paths).unwrap();
        assert_eq!(paths, [PathBuf::from("black.mp4")]);
        assert_eq!(60 + written, frame_index(start, at, 60));
    }
}

#[test]
fn a_failed_or_ambiguous_restart_cannot_resume_black() {
    let mut damaged = switched(0);
    damaged.damaged = true;
    let mut device = switched(0);
    device.transition = Transition::Failure(Failure::Device);
    for (window, availability) in [
        (damaged, Minimized),
        (device, Minimized),
        (switched(0), Closed),
        (switched(0), Available),
        (switched(6), Minimized),
    ] {
        let (reply, result) = mpsc::channel();
        let window = window.finish_restart(reply, None, availability, || None);
        assert!(!window.clean() && !window.bounced());
        assert!(result.recv().is_err());
    }
}

#[test]
fn a_cutoff_cannot_override_a_failed_or_ambiguous_restart() {
    let session = restoring_session(Instant::now());
    let state = &session.state;
    let cutoff = request_stop(state);
    let mut damaged = stopped(0);
    damaged.damaged = true;
    let mut storage = stopped(0);
    storage.transition = Transition::Failure(Failure::Storage);
    for (window, sample, availability) in [
        (switched(0), None, Available),
        (storage, None, Available),
        (damaged, None, Available),
        (stopped(0), None, Closed),
        (stopped(0), Some(cutoff), Available),
        (stopped(6), None, Available),
    ] {
        let (reply, result) = mpsc::channel();
        let window = window.finish_restart(reply, sample, availability, || Some(cutoff));
        assert!(!window.clean() && !window.bounced());
        assert!(result.recv().is_err());
    }
}

#[test]
fn stop_during_preroll_join_or_probe_cancels_the_handoff_before_signal_delivery() {
    for during_join in [true, false] {
        let (mut session, mut accepted) = starting_session();
        let state = session.state.clone();
        let (origin, waiting) = mpsc::channel::<Instant>();
        session.audio_start = Some(Box::new(move |time| {
            origin.send(time).map_err(|e| e.to_string())
        }));
        let (signal, pending) = mpsc::channel();
        let stop = move || {
            let sender = state.blocking_write().take_stop_signal().unwrap();
            signal.send(sender).unwrap();
        };
        let stop_during_join = stop.clone();
        let worker = thread::spawn(move || {
            assert!(waiting.recv().is_err());
            if during_join {
                stop_during_join();
            }
            Ok(())
        });
        let mut probed = false;
        let result = finish_attempt(
            &mut session,
            Some(worker),
            Ok(ClockedVideo::RetryPrevious { next_segment: 1 }),
            |session| {
                probed = true;
                stop();
                assert!(session.capture_cancelled());
                Ok(())
            },
        );
        assert_eq!(probed, !during_join);
        assert_eq!(
            result.err().unwrap().to_string(),
            crate::recording::session::CANCELLED
        );
        let _sender = pending.try_recv().unwrap();
        assert!(!cancelled(&session.stop));
        let cutoff = session.stop_cutoff().unwrap();
        session.audio_start = Some(Box::new(|_| panic!("late audio handoff")));
        assert!(SegmentControl::media_started(&mut session, cutoff).is_err());
        assert!(matches!(
            accepted.try_recv(),
            Err(tokio::sync::oneshot::error::TryRecvError::Empty)
        ));
        assert!(session.state.blocking_write().take_stop_signal().is_none());
        assert_eq!(session.stop_cutoff(), Some(cutoff));
    }
}

#[test]
fn fallback_without_stop_keeps_the_pending_start_and_cutoff() {
    let folder = crate::recording::tests::RecordingTestFolder::new();
    let (mut session, mut accepted) = starting_session();
    session.output.output_path = folder
        .path()
        .join("fallback.mp4")
        .to_string_lossy()
        .into_owned();
    let cutoff = session.state.blocking_read().cutoff.clone();
    let recorder = super::tests::enhanced_recorder(Path::new("unused"));
    let mut plan = fallback_plan(None);
    let video = fallback_video(&recorder.options, &mut plan, &mut session);
    let attempt = finish_attempt(&mut session, None, video, |session| {
        assert!(!session.capture_cancelled());
        Ok(())
    });
    assert!(matches!(
        attempt,
        Ok(ClockedVideo::RetryPrevious { next_segment: 0 })
    ));
    let origin = Instant::now();
    SegmentControl::media_started(&mut session, origin).unwrap();
    assert_eq!(
        accepted.try_recv().unwrap().unwrap().output_path,
        session.output.output_path
    );
    assert_eq!(session.state.blocking_read().started_at, Some(origin));
    assert!(cutoff.get().is_none());
    let stop = request_stop(&session.state);
    assert_eq!(cutoff.get(), Some(&stop));
    assert!(SegmentControl::media_started(&mut session, origin).is_err());
}

#[test]
fn stop_while_audio_opens_rejects_the_replacement_before_start_acceptance() {
    for audio in [Ok(()), Err("late audio failure".to_owned())] {
        let (mut session, mut accepted) = starting_session();
        let state = session.state.clone();
        session.audio_start = Some(Box::new(move |_| {
            request_stop(&state);
            audio
        }));
        let error = SegmentControl::media_started(&mut session, Instant::now()).unwrap_err();
        assert_eq!(error, crate::recording::session::CANCELLED);
        assert!(matches!(
            accepted.try_recv(),
            Err(tokio::sync::oneshot::error::TryRecvError::Empty)
        ));
        let gate = session.state.blocking_read();
        assert!(gate.is_stopping && !gate.is_recording);
        assert!(gate.started_at.is_none() && gate.segment_started_at.is_none());
    }
}

#[test]
fn interrupted_video_cannot_finish_cleanly_even_if_stop_also_arrives() {
    for stop in [false, true] {
        let mut session = restoring_session(Instant::now());
        let failure = spawn_writer(
            session.writer_interrupted.clone(),
            |_| -> Result<(), MediaError> { Err("writer failed".into()) },
        );
        assert_eq!(join(failure).unwrap_err().to_string(), "writer failed");
        assert!(!session.stopping());
        let cutoff = stop.then(|| request_stop(&session.state));
        let result = finish_attempt(&mut session, None, Ok(ClockedVideo::Complete(1)), |_| {
            panic!("no retry")
        });
        assert!(result.is_err());
        assert_eq!(session.stop_cutoff(), cutoff);
    }
}

#[test]
fn only_the_terminal_writer_failure_supplies_an_os_code() {
    for video_failed in [true, false] {
        let mut session = restoring_session(Instant::now());
        request_stop(&session.state);
        let audio = thread::spawn(|| Err(std::io::Error::from_raw_os_error(5).into()));
        let video = if video_failed {
            Err("Video failed (os error 112)".into())
        } else {
            Ok(ClockedVideo::Complete(1))
        };
        let error = finish_attempt(&mut session, Some(audio), video, |_| panic!("no retry"))
            .err()
            .unwrap();
        assert_eq!(
            VideoError::from(error).raw_os_error(),
            (!video_failed).then_some(5)
        );
    }
}

#[test]
fn failed_window_drain_interrupts_peers_before_joining_black() {
    let session = restoring_session(Instant::now());
    let interrupted = &session.writer_interrupted;
    let mut joined = false;
    let result = finish_window_drain(None, interrupted, || {
        assert!(interrupted.load(Ordering::Acquire));
        assert!(!session.stopping());
        assert_eq!(session.stop_cutoff(), None);
        joined = true;
        Err("black pipe interrupted".into())
    });
    assert!(joined);
    assert_eq!(
        result.unwrap_err().to_string(),
        "Window writer did not flush"
    );
    request_stop(&session.state);
}

#[test]
fn video_failure_interrupts_black_without_consuming_stop() {
    let mut session = restoring_session(Instant::now() - Duration::from_secs(2));
    let state = session.state.clone();
    let (resume, next) = mpsc::channel();
    let (done, finished) = mpsc::channel();
    let worker = spawn_writer(session.writer_interrupted.clone(), move |interrupted| {
        let result = write_black(
            std::io::sink(),
            &media_clock(&state),
            interrupted,
            || Available,
            60,
            60,
            resume,
        );
        done.send(result.as_ref().err().map(ToString::to_string))
            .unwrap();
        result.map(|_| ())
    });
    let _pending_reply = next.recv_timeout(Duration::from_secs(1)).unwrap();
    let result = finish_attempt(
        &mut session,
        Some(worker),
        Err("video failed".into()),
        |_| panic!("no retry"),
    );
    assert_eq!(result.err().unwrap().to_string(), "video failed");
    assert_eq!(
        finished.try_recv().unwrap().unwrap(),
        "Window restart interrupted"
    );
    assert!(SegmentControl::stopping(&session));
    assert!(!session.stopping());
    assert_eq!(session.stop_cutoff(), None);
    request_stop(&session.state);
}

#[test]
fn unavailable_game_audio_never_opens_desktop_loopback_or_video() {
    use std::sync::atomic::AtomicUsize;
    static ATTEMPTS: AtomicUsize = AtomicUsize::new(0);
    let mut recorder = super::tests::enhanced_recorder(Path::new("unused"));
    recorder.options.capture_audio = |_, _, _, source, _| {
        assert_eq!(source, "wow");
        ATTEMPTS.fetch_add(1, Ordering::Relaxed);
        Err("Game process unavailable".into())
    };
    let (mut session, mut accepted) = starting_session();
    let mut plan = fallback_plan(Some("wow"));
    let error = start_clocked(&recorder.options, &mut plan, &mut session).unwrap_err();
    assert_eq!(error.to_string(), "No PCM arrived before recording");
    assert_eq!(ATTEMPTS.load(Ordering::Relaxed), 1);
    assert!(matches!(
        accepted.try_recv(),
        Err(tokio::sync::oneshot::error::TryRecvError::Empty)
    ));
    assert!(session.paths.is_empty());
    assert!(session.stop_cutoff().is_none());
}

#[test]
fn failed_audio_start_does_not_stop_the_session_or_open_video() {
    let mut recorder = super::tests::enhanced_recorder(Path::new("unused"));
    recorder.fault = Arc::new(Fault::NoPcm.into());
    let mut plan = fallback_plan(Some("test-pulses"));
    plan.inject(recorder.fault.clone());
    let (mut session, _accepted) = starting_session();
    let error = start_clocked(&recorder.options, &mut plan, &mut session).unwrap_err();
    assert_eq!(error.to_string(), "No PCM arrived before recording");
    assert!(SegmentControl::stopping(&session));
    assert!(!session.stopping());
    assert!(session.stop_cutoff().is_none());
    assert!(SegmentControl::media_started(&mut session, Instant::now()).is_err());
    request_stop(&session.state);
}

#[test]
fn replacement_probe_waits_for_preroll_shutdown_and_propagates_failures() {
    for capture_failed in [false, true] {
        let (origin, waiting) = mpsc::channel::<Instant>();
        let (released, check_release) = mpsc::channel();
        let worker = thread::spawn(move || {
            assert!(waiting.recv().is_err());
            released.send(()).unwrap();
            if capture_failed {
                Err("capture failed".into())
            } else {
                Ok(())
            }
        });
        let (mut session, _accepted) = starting_session();
        session.audio_start = Some(Box::new(move |time| {
            origin.send(time).map_err(|error| error.to_string())
        }));
        let mut probed = false;
        let result = finish_attempt(
            &mut session,
            Some(worker),
            Ok(ClockedVideo::RetryPrevious { next_segment: 1 }),
            |_| {
                // A slow probe is safe only once no worker can time out waiting for video.
                assert_eq!(check_release.try_recv(), Ok(()));
                assert_eq!(
                    check_release.try_recv(),
                    Err(mpsc::TryRecvError::Disconnected)
                );
                probed = true;
                Err("probe failed".into())
            },
        );
        assert!(session.audio_start.is_none());
        assert_eq!(probed, !capture_failed);
        let expected = if capture_failed {
            "capture failed"
        } else {
            "probe failed"
        };
        assert_eq!(result.err().unwrap().to_string(), expected);
    }
}
