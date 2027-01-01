use super::*;
use crate::recording::{
    self, metadata,
    session::tests::{launch_scripted, InterruptAt, Script},
    tests::{write_library_mp4_fixture, RecordingTestFolder},
    RecordingOnQuit,
};
use floorpov_storage::{open_recording_source, save_warnings::EntryWarnings};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::mpsc as sync,
};

const RAID: &str = "2/22 20:15:00.000  ENCOUNTER_START,1,Training Boss,16";
const END: &str = "2/22 20:15:04.500  ENCOUNTER_END,1,Training Boss,16,20,1";
const KEY: &str = "2/22 20:15:11.000  CHALLENGE_MODE_START,\"Voidscar Arena\",2805,557,14";
const PVP: &str = "2/22 20:15:12.000  ARENA_MATCH_START,1505";
const KEY_END: &str = "2/22 20:15:22.000  CHALLENGE_MODE_END,2805,1,14,1000";

struct Desktop {
    state: SharedRecordingState,
    jobs: mpsc::UnboundedReceiver<Work>,
    warnings: Warnings,
    folder: RecordingTestFolder,
}

impl Desktop {
    fn new(minimum: u64) -> Self {
        let folder = RecordingTestFolder::new();
        let warnings = Warnings::new(&folder.path().join("private"), |_| {});
        let (work, mut jobs) = mpsc::unbounded_channel();
        let (updates, listener) = mpsc::unbounded_channel();
        drop(listener);
        let mut gate = RecordingState {
            controller: Some(Controller::new(warnings.clone(), work, updates)),
            ..Default::default()
        };
        gate.apply_settings(
            Applied::parse(serde_json::json!({
                "enableAutoRecording": true, "wowFolder": "Logs", "outputFolder": folder.path(),
                "minAutoRaidRecordingSeconds": minimum,
            }))
            .unwrap(),
        );
        assert!(matches!(
            jobs.try_recv(),
            Ok(Work::Watch { generation: 1, .. })
        ));
        Self {
            state: std::sync::Arc::new(tokio::sync::RwLock::new(gate)),
            jobs,
            warnings,
            folder,
        }
    }

    fn snapshot(&self) -> Snapshot {
        let gate = self.state.blocking_read();
        gate.controller.as_ref().unwrap().snapshot(&gate)
    }

    fn line(&self, line: &str) {
        self.line_from(1, line);
    }

    fn line_from(&self, generation: u64, line: &str) {
        let metadata = watch::synthetic_metadata(&self.state.blocking_read().combat_watch);
        let (trigger, _) = tauri::async_runtime::block_on(watch::apply_live_line(
            &self.state,
            generation,
            &metadata,
            line,
            0.0,
        ))
        .unwrap();
        assert!(trigger.is_some());
    }

    fn start(&mut self, script: Script) -> (PathBuf, recording::model::RecordingCompletion) {
        let Work::Start(job) = self.jobs.try_recv().unwrap() else {
            panic!("expected one admission")
        };
        assert_eq!(job.capture.settings.unattended, job.reply.is_none());
        assert_eq!(job.capture.folder, self.folder.path_arg());
        let completion = self.state.blocking_read().completion.clone().unwrap();
        let media = tauri::async_runtime::block_on(launch_scripted(
            self.state.clone(),
            job.admission,
            &self.folder,
            script,
        ))
        .unwrap();
        if job.reply.is_none() {
            assert!(matches!(self.jobs.try_recv(), Ok(Work::Poll(_))));
        }
        (media.output_path.into(), completion)
    }

    fn fire(&self, deadline: Deadline, input: Input) {
        let mut gate = self.state.blocking_write();
        let at = gate.controller.as_ref().unwrap().epoch + deadline.at;
        gate.input_at(at, input);
    }

    fn grace(&mut self) -> Deadline {
        let Work::Grace(deadline) = self.jobs.try_recv().unwrap() else {
            panic!("expected grace")
        };
        deadline
    }

    fn flags(&self, path: &Path) -> EntryWarnings {
        let snapshot = tauri::async_runtime::block_on(self.warnings.snapshot()).unwrap();
        snapshot
            .warnings_for(&open_recording_source(path).unwrap().0)
            .unwrap()
    }
}

fn finish(mut completion: recording::model::RecordingCompletion) -> Result<(), RecordingSaveError> {
    tauri::async_runtime::block_on(async {
        tokio::time::timeout(Duration::from_secs(5), completion.wait_for(Option::is_some))
            .await
            .unwrap()
            .unwrap()
            .clone()
            .unwrap()
    })
}

#[test]
fn no_listener_repull_keeps_one_video_and_flushes_combat_metadata() {
    let mut desktop = Desktop::new(0);
    desktop.line(RAID);
    let pending = desktop.snapshot();
    assert_eq!(pending.phase, "starting");
    assert_eq!(pending.mode, Some("raid"));
    assert_eq!(desktop.snapshot().revision, pending.revision);
    let (_, completion) = desktop.start(Script::Capture);
    desktop.line(END);
    let first = desktop.grace();
    let grace = desktop.snapshot();
    assert_eq!(pending.session_id, grace.session_id);
    assert!((4500..=5000).contains(&grace.grace_remaining_ms.unwrap()));
    desktop.line(RAID);
    desktop.fire(first, Input::GraceElapsed(first));
    assert_eq!(desktop.snapshot().phase, "recording");
    desktop.line(END);
    let last = desktop.grace();
    desktop.fire(last, Input::GraceElapsed(last));
    finish(completion).unwrap();
    let videos = floorpov_storage::library::read_recordings_list(desktop.folder.path()).unwrap();
    assert_eq!(videos.len(), 1);
    let path = Path::new(&videos[0].file_path);
    assert!(fs::metadata(path).unwrap().len() > 1024);
    let metadata = metadata::read_recording_metadata(path).unwrap().unwrap();
    assert_eq!(metadata.encounters.len(), 2);
    assert_eq!(metadata.encounters[0].name, "Training Boss");
    assert_eq!(desktop.snapshot().phase, "idle");
    assert!(desktop.jobs.is_empty());
}

#[test]
fn disconnected_manual_start_and_first_cutoff_survive_save_then_start_one_eligible_key() {
    for (partial, metadata_failed) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut desktop = Desktop::new(300);
        drop(
            desktop
                .state
                .blocking_write()
                .manual_start(Some("A".into()), None, None)
                .unwrap(),
        );
        desktop.line(RAID);
        let (release, hold) = sync::channel();
        let (path, completion) = desktop.start(Script::Hold(hold, partial));
        desktop.line(END);
        assert_eq!(desktop.snapshot().phase, "recording");
        if metadata_failed {
            fs::create_dir(path.with_extension("meta.json")).unwrap();
        }
        let stop =
            || tauri::async_runtime::block_on(recording::request_stop(&desktop.state, Some("A")));
        assert_eq!(stop(), path.to_str().unwrap());
        let first = desktop.state.blocking_read().stop_requested_at().unwrap();
        assert_eq!(stop(), path.to_str().unwrap());
        assert_eq!(
            desktop.state.blocking_read().stop_requested_at(),
            Some(first)
        );
        desktop.line(KEY);
        assert_eq!(desktop.snapshot().pending_start, Some("mythicPlus"));
        assert!(desktop.jobs.is_empty());
        release.send(()).unwrap();
        assert_eq!(finish(completion).is_err(), partial || metadata_failed);
        assert_eq!(desktop.snapshot().phase, "starting");
        let (_, next) = desktop.start(Script::Capture);
        assert!(
            tauri::async_runtime::block_on(recording::request_stop(&desktop.state, Some("A")))
                .is_empty()
        );
        assert_eq!(desktop.snapshot().origin, Some("auto"));
        assert_eq!(desktop.snapshot().mode, Some("mythicPlus"));
        assert_eq!(
            desktop.flags(&path),
            EntryWarnings {
                incomplete_video: partial,
                missing_combat_metadata: metadata_failed
            }
        );
        if !metadata_failed {
            assert_eq!(
                metadata::read_recording_metadata(&path)
                    .unwrap()
                    .unwrap()
                    .key_level,
                None
            );
        }
        desktop.line(KEY_END);
        let due = desktop.grace();
        desktop.fire(due, Input::GraceElapsed(due));
        finish(next).unwrap();
        assert!(desktop.jobs.is_empty());
        assert_eq!(desktop.snapshot().phase, "idle");
        let rows = floorpov_storage::library::read_recordings_list(desktop.folder.path()).unwrap();
        assert!(rows.iter().any(|row| row.key_level == Some(14)));
    }
}

#[test]
fn pending_start_cancellation_rejects_late_media_and_quit_blocks_reentry() {
    let mut desktop = Desktop::new(0);
    desktop.line(RAID);
    let Work::Start(job) = desktop.jobs.try_recv().unwrap() else {
        panic!()
    };
    let (ready, waiting) = sync::channel();
    let state = desktop.state.clone();
    let folder = &desktop.folder;
    std::thread::scope(|scope| {
        let pending = scope.spawn(move || {
            tauri::async_runtime::block_on(launch_scripted(
                state,
                job.admission,
                folder,
                Script::WaitingForMedia(ready),
            ))
        });
        waiting.recv_timeout(Duration::from_secs(3)).unwrap();
        {
            desktop.line(END);
            let gate = desktop.state.blocking_read();
            assert_eq!(
                gate.controller.as_ref().unwrap().snapshot(&gate).phase,
                "cancelling"
            );
        }
        let quit =
            tauri::async_runtime::block_on(recording::prepare_for_window_quit(&desktop.state));
        assert!(matches!(
            quit,
            RecordingOnQuit::Saving(_) | RecordingOnQuit::Idle
        ));
        assert!(pending.join().unwrap().is_err());
    });
    desktop.line(KEY);
    assert_eq!(desktop.snapshot().phase, "idle");
    assert!(desktop.jobs.is_empty());
    assert_eq!(
        tauri::async_runtime::block_on(desktop.warnings.snapshot())
            .unwrap()
            .attempts()
            .len(),
        0
    );
}

#[test]
fn only_known_io_codes_supply_notice_reasons() {
    use std::io::Error;

    for (code, expected) in [
        (39, Some(SaveReason::DiskFull)),
        (112, Some(SaveReason::DiskFull)),
        (5, Some(SaveReason::AccessDenied)),
        (1167, Some(SaveReason::DriveDisconnected)),
        (80, Some(SaveReason::AlreadyExists)),
        (183, Some(SaveReason::AlreadyExists)),
        (32, None),
    ] {
        let error = VideoError::io("private path", Error::from_raw_os_error(code))
            .with_context("Failed to finalize recording");
        assert_eq!(reason(&error), expected);
        assert_eq!(reason(&VideoError::from(error.to_string())), None);
    }
    let spoof = r"C:\private\capture.mp4 (os error 112)";
    assert_eq!(reason(&VideoError::from(spoof)), None);
    assert_eq!(
        reason(&VideoError::io("capture", Error::other(spoof))),
        None
    );
}

#[test]
fn accepted_clocked_join_failure_reports_the_staging_reason() {
    let mut desktop = Desktop::new(0);
    desktop.line(RAID);
    let (path, completion) = desktop.start(Script::BlockClockedJoin);
    let error = finish(completion).unwrap_err();
    assert!(error
        .to_string()
        .contains("Failed to stage recording segment"));
    assert!(!path.exists());
    let notices = tauri::async_runtime::block_on(desktop.warnings.snapshot()).unwrap();
    let attempt = notices.attempts().next().unwrap();
    assert_eq!(attempt.details.reason, Some(SaveReason::AccessDenied));
}

#[test]
fn accepted_mux_and_packet_launch_failures_reach_the_notice() {
    for script in [
        Script::BlockClockedMux,
        Script::BlockClockedVerification,
        Script::BlockPacketInspection,
    ] {
        let mut desktop = Desktop::new(0);
        desktop.line(RAID);
        let (path, completion) = desktop.start(script);
        let Err(RecordingSaveError::Video(error)) = finish(completion) else {
            panic!("A failed launch cannot publish video");
        };
        assert_eq!(error.raw_os_error(), Some(5), "{error}");
        assert!(!path.exists());
        let notices = tauri::async_runtime::block_on(desktop.warnings.snapshot()).unwrap();
        let attempt = notices.attempts().next().unwrap();
        assert_eq!(attempt.details.reason, Some(SaveReason::AccessDenied));
    }
}

#[test]
fn publication_collision_reports_only_the_classified_reason() {
    let mut desktop = Desktop::new(0);
    desktop.line(RAID);
    let (release, hold) = sync::channel();
    let (path, completion) = desktop.start(Script::Hold(hold, false));
    fs::write(&path, b"other").unwrap();
    desktop.state.blocking_write().manual_stop();
    release.send(()).unwrap();

    let error = finish(completion).unwrap_err();
    assert!(error
        .to_string()
        .starts_with("Could not publish recording: "));
    let notices = tauri::async_runtime::block_on(desktop.warnings.snapshot()).unwrap();
    let attempt = notices.attempts().next().unwrap();
    assert_eq!(attempt.details.reason, Some(SaveReason::AlreadyExists));
    assert_eq!(fs::read(path).unwrap(), b"other");
}

#[test]
fn ended_disabled_or_quitting_cancels_the_pending_key_even_after_a_failed_save() {
    for action in ["ended", "disabled", "quit", "eligible"] {
        let mut desktop = Desktop::new(0);
        desktop.line(RAID);
        let (release, hold) = sync::channel();
        let (path, completion) = desktop.start(Script::Hold(hold, false));
        fs::remove_file(&path).unwrap();
        fs::write(&path, b"other").unwrap();
        desktop.line(KEY);
        assert_eq!(desktop.snapshot().pending_start, Some("mythicPlus"));
        match action {
            "ended" => desktop.line(KEY_END),
            "disabled" => {
                desktop.state.blocking_write().apply_settings(
                    Applied::parse(serde_json::json!({"wowFolder":"Other"})).unwrap(),
                );
                assert!(desktop.jobs.is_empty());
            }
            "quit" => assert!(matches!(
                tauri::async_runtime::block_on(recording::prepare_for_window_quit(&desktop.state)),
                RecordingOnQuit::Saving(_)
            )),
            _ => {}
        }
        release.send(()).unwrap();
        if action == "quit" {
            let result = tauri::async_runtime::block_on(recording::save_before_window_quit(
                &desktop.state,
                completion,
            ));
            assert!(matches!(result, Err(RecordingSaveError::Video(_))));
            tauri::async_runtime::block_on(recording::cancel_window_quit(&desktop.state));
            assert!(!desktop.state.blocking_read().starts_blocked_for_quit);
        } else {
            assert!(matches!(
                finish(completion),
                Err(RecordingSaveError::Video(_))
            ));
        }
        assert_eq!(fs::read(path).unwrap(), b"other");
        assert_eq!(
            tauri::async_runtime::block_on(desktop.warnings.snapshot())
                .unwrap()
                .attempts()
                .len(),
            1
        );
        if action == "eligible" {
            let (_, next) = desktop.start(Script::Capture);
            desktop.line(KEY_END);
            let due = desktop.grace();
            desktop.state.blocking_write().manual_stop();
            desktop.fire(due, Input::GraceElapsed(due));
            finish(next).unwrap();
        }
        if action == "disabled" {
            assert!(matches!(
                desktop.jobs.try_recv(),
                Ok(Work::Watch { folder: None, .. })
            ));
        }
        assert_eq!(desktop.snapshot().phase, "idle");
        assert!(desktop.jobs.is_empty());
    }
}

#[test]
fn short_raid_only_discards_a_complete_matching_publication_after_automatic_stop() {
    for case in ["automatic", "manual", "replacement", "partial"] {
        let mut desktop = Desktop::new(300);
        desktop.line(RAID);
        let (release, hold) = sync::channel();
        let (path, completion) = desktop.start(Script::Hold(hold, case == "partial"));
        if case == "manual" {
            desktop.state.blocking_write().manual_stop();
        } else {
            desktop.line(END);
            let due = desktop.grace();
            desktop.fire(due, Input::GraceElapsed(due));
        }
        if case == "replacement" {
            fs::remove_file(&path).unwrap();
            write_library_mp4_fixture(&path, 512);
            floorpov_storage::stamp_recording_ownership(&path).unwrap();
        }
        release.send(()).unwrap();
        let result = finish(completion);
        assert_eq!(result.is_err(), matches!(case, "partial" | "replacement"));
        assert_eq!(path.exists(), case != "automatic");
        if case == "partial" {
            assert!(desktop.flags(&path).incomplete_video);
        }
    }
}

#[test]
fn a_stamped_replacement_after_publication_keeps_its_sidecar() {
    let mut desktop = Desktop::new(300);
    desktop.line(RAID);
    let (path, completion) = desktop.start(Script::ReplacePublished);
    desktop.line(END);
    let due = desktop.grace();
    desktop.fire(due, Input::GraceElapsed(due));
    finish(completion).unwrap();
    assert!(path.exists());
    assert_eq!(
        fs::read(path.with_extension("meta.json")).unwrap(),
        b"replacement"
    );
    assert!(path.with_extension("kept").exists());
}

#[test]
fn held_warning_hash_does_not_delay_admission_or_next_media() {
    let mut desktop = Desktop::new(300);
    let (entered, hashing) = sync::channel();
    let (release, wait) = sync::channel();
    let directory = desktop.folder.path().join("private");
    floorpov_storage::save_warnings::SaveWarningStore::new(&directory)
        .record_missing(AttemptDetails::default())
        .unwrap();
    desktop.warnings = Warnings::with_verifier(
        &directory,
        |_| {},
        move |video| {
            entered.send(()).unwrap();
            wait.recv_timeout(Duration::from_secs(8)).unwrap();
            video.into_warning_version()
        },
    );
    desktop
        .state
        .blocking_write()
        .controller
        .as_mut()
        .unwrap()
        .warnings = desktop.warnings.clone();
    desktop.line(RAID);
    let (release_capture, hold) = sync::channel();
    let (path, completion) = desktop.start(Script::Hold(hold, true));
    desktop.line(KEY);
    release_capture.send(()).unwrap();
    assert_eq!(finish(completion), Err(RecordingSaveError::Partial));
    hashing.recv_timeout(Duration::from_secs(3)).unwrap();
    let cold = tauri::async_runtime::block_on(async {
        tokio::time::timeout(Duration::from_secs(1), desktop.warnings.for_library())
            .await
            .unwrap()
    });
    assert_eq!(cold.revision(), 1);
    assert_eq!(cold.attempts().len(), 1);
    let (_, next) = desktop.start(Script::Capture);
    assert_eq!(desktop.snapshot().phase, "recording");
    release.send(()).unwrap();
    assert!(desktop.flags(&path).incomplete_video);
    desktop.state.blocking_write().manual_stop();
    finish(next).unwrap();
}

#[test]
fn three_missing_attempts_survive_success_and_restart_then_dismiss_during_capture() {
    let mut desktop = Desktop::new(0);
    let directory = desktop.folder.path().join("private");
    for _ in 0..3 {
        desktop.line(RAID);
        let (release, hold) = sync::channel();
        let (path, completion) = desktop.start(Script::Hold(hold, false));
        fs::remove_file(&path).unwrap();
        fs::write(&path, b"other").unwrap();
        desktop.state.blocking_write().manual_stop();
        release.send(()).unwrap();
        assert!(finish(completion).is_err());
        assert_eq!(desktop.snapshot().phase, "idle");
    }
    desktop.line(RAID);
    let (_, completion) = desktop.start(Script::Capture);
    desktop.state.blocking_write().manual_stop();
    finish(completion).unwrap();
    let snapshot = tauri::async_runtime::block_on(desktop.warnings.snapshot()).unwrap();
    let ids = snapshot.attempts().map(|a| a.id).collect::<Vec<_>>();
    assert_eq!(ids, [3, 2, 1]);
    for attempt in snapshot.attempts() {
        assert!(attempt.details.time_unix_ms.is_some());
        assert_eq!(attempt.details.activity.as_deref(), Some("Training Boss"));
    }
    let reopened = Warnings::new(&directory, |_| {});
    assert_eq!(
        tauri::async_runtime::block_on(reopened.snapshot())
            .unwrap()
            .attempts()
            .len(),
        3
    );
    desktop.line(KEY);
    let (_, next) = desktop.start(Script::Capture);
    let before = desktop.snapshot();
    let dismissed = tauri::async_runtime::block_on(reopened.read(ids)).unwrap();
    assert_eq!(dismissed.attempts().len(), 0);
    let restarted = Warnings::new(&directory, |_| {});
    assert_eq!(
        tauri::async_runtime::block_on(restarted.snapshot())
            .unwrap()
            .attempts()
            .len(),
        0
    );
    assert_eq!(desktop.snapshot().revision, before.revision);
    desktop.state.blocking_write().manual_stop();
    finish(next).unwrap();
}

#[test]
fn two_missing_wow_polls_stop_only_the_original_automatic_recording() {
    let mut desktop = Desktop::new(0);
    desktop.line(KEY);
    let (_, first) = desktop.start(Script::Capture);
    let mut poll = desktop
        .state
        .blocking_read()
        .controller
        .as_ref()
        .unwrap()
        .policy
        .wow_poll()
        .unwrap();
    for running in [false, true, false] {
        desktop.fire(poll, Input::WowChecked { poll, running });
        let Work::Poll(next) = desktop.jobs.try_recv().unwrap() else {
            panic!()
        };
        assert_eq!(next.at - poll.at, Duration::from_secs(3));
        assert_eq!(desktop.snapshot().phase, "recording");
        poll = next;
    }
    desktop.fire(
        poll,
        Input::WowChecked {
            poll,
            running: false,
        },
    );
    finish(first).unwrap();
    desktop.line(KEY);
    let (_, second) = desktop.start(Script::Capture);
    desktop.fire(
        poll,
        Input::WowChecked {
            poll,
            running: false,
        },
    );
    assert_eq!(desktop.snapshot().phase, "recording");
    desktop.state.blocking_write().manual_stop();
    finish(second).unwrap();
}

#[test]
fn applied_options_match_presets_and_folder_replacement_invalidates_old_watch_inputs() {
    for rate in [30, 60] {
        let mut desktop = Desktop::new(0);
        let applied = Applied::parse(serde_json::json!({
            "enableAutoRecording": true, "wowFolder": " Other ", "outputFolder": desktop.folder.path(),
            "maxStorageGB": 22, "videoQuality": "ultra", "frameRate": rate,
            "captureSource": "window", "captureWindowHwnd": "42", "captureWindowTitle": "Game",
            "captureWindowIdentity": "stable", "enableDirectGpuCapture": true,
            "enableSystemAudio": true, "audioCaptureMode": "wow", "videoEncoderPreference": "libx264",
        })).unwrap();
        desktop
            .state
            .blocking_write()
            .apply_settings(applied.clone());
        desktop.state.blocking_write().apply_settings(applied);
        let Work::Watch { generation, folder } = desktop.jobs.try_recv().unwrap() else {
            panic!()
        };
        assert_eq!(folder.as_deref(), Some("Other"));
        desktop.line(RAID);
        assert!(desktop.jobs.is_empty());
        desktop.line_from(generation, RAID);
        let Work::Start(job) = desktop.jobs.try_recv().unwrap() else {
            panic!()
        };
        assert_eq!(job.capture.max_bytes, 22 << 30);
        let request = &job.capture.settings;
        assert!(
            request.unattended && request.enable_direct_gpu_capture && request.enable_system_audio
        );
        assert_eq!(request.frame_rate, rate);
        assert_eq!(request.bitrate, 20_000_000);
        assert_eq!(request.capture_window_identity.as_deref(), Some("stable"));
        assert_eq!(request.video_encoder_preference, "libx264");
        assert_eq!(request.audio_capture_mode, "wow");
    }
    for invalid in [
        serde_json::json!({"captureSource":"other"}),
        serde_json::json!({"frameRate":0}),
        serde_json::json!({"maxStorageGB":1}),
        serde_json::json!({"minAutoRaidRecordingSeconds":9000}),
    ] {
        assert!(Applied::parse(invalid).is_err());
    }
}

#[test]
fn a_blocked_sidecar_move_reports_metadata_loss_on_the_renamed_video() {
    let mut desktop = Desktop::new(0);
    desktop.line(KEY);
    let (release, hold) = sync::channel();
    let (original, completion) = desktop.start(Script::Hold(hold, false));
    let stem = original.file_stem().unwrap().to_str().unwrap();
    let date = &stem[stem.len() - 15..];
    let target = desktop.folder.path().join(format!(
        "voidscar-arena-14-{}-{}.mp4",
        &date[..8],
        &date[9..13]
    ));
    fs::create_dir(target.with_extension("meta.json")).unwrap();
    desktop.state.blocking_write().manual_stop();
    release.send(()).unwrap();
    assert!(matches!(
        finish(completion),
        Err(RecordingSaveError::Metadata(_))
    ));
    assert!(target.exists());
    assert!(original.with_extension("meta.json").exists());
    assert_eq!(
        desktop.flags(&target),
        EntryWarnings {
            incomplete_video: false,
            missing_combat_metadata: true
        }
    );
    assert_eq!(
        tauri::async_runtime::block_on(desktop.warnings.snapshot())
            .unwrap()
            .attempts()
            .len(),
        0
    );
}

#[test]
fn unavailable_folder_recovers_on_same_settings_or_manual_admission() {
    for manual in [false, true] {
        let mut desktop = Desktop::new(0);
        let logs = desktop.folder.path().join("Logs");
        let settings = Applied::parse(serde_json::json!({
            "wowFolder": logs, "enableAutoRecording": true, "outputFolder": desktop.folder.path()
        }))
        .unwrap();
        desktop
            .state
            .blocking_write()
            .apply_settings(settings.clone());
        let configure = |work| {
            let Work::Watch { generation, folder } = work else {
                panic!()
            };
            let watch = desktop.state.blocking_read().combat_watch.clone();
            tauri::async_runtime::block_on(watch::configure_without_events(
                &watch,
                &desktop.state,
                generation,
                folder,
            ))
            .unwrap()
        };
        assert!(!configure(desktop.jobs.try_recv().unwrap()));
        assert!(desktop
            .snapshot()
            .watcher_status
            .unwrap()
            .contains("invalid"));
        fs::create_dir(&logs).unwrap();
        if manual {
            drop(
                desktop
                    .state
                    .blocking_write()
                    .manual_start(None, None, None)
                    .unwrap(),
            );
        } else {
            desktop.state.blocking_write().apply_settings(settings);
        }
        assert!(configure(desktop.jobs.try_recv().unwrap()));
        desktop.state.blocking_write().watcher_failed(2);
        assert_eq!(desktop.snapshot().watcher_status, None);
        if !manual {
            desktop.line_from(3, RAID);
        }
        let (_, completion) = desktop.start(Script::Capture);
        desktop.state.blocking_write().manual_stop();
        finish(completion).unwrap();
        assert!(desktop.jobs.is_empty());
    }
}

#[test]
fn retained_folder_can_end_startup_but_cannot_supply_a_replacement_after_a_switch() {
    for phase in ["starting", "recording", "saving"] {
        let mut desktop = Desktop::new(0);
        let next = Applied::parse(serde_json::json!({
            "wowFolder": "Other", "enableAutoRecording": true, "outputFolder": desktop.folder.path(),
            "minAutoRaidRecordingSeconds": 0,
        }))
        .unwrap();
        desktop.line(RAID);
        if phase == "starting" {
            desktop.state.blocking_write().apply_settings(next);
            desktop.line(END);
            assert_eq!(desktop.snapshot().phase, "cancelling");
            let Work::Start(job) = desktop.jobs.try_recv().unwrap() else {
                panic!()
            };
            assert!(tauri::async_runtime::block_on(
                job.admission.reject(&desktop.state, "cancelled".into())
            )
            .is_err());
        } else {
            let (release, hold) = sync::channel();
            let (_, completion) = desktop.start(Script::Hold(hold, false));
            if phase == "saving" {
                desktop.line(KEY);
                assert_eq!(desktop.snapshot().pending_start, Some("mythicPlus"));
            }
            desktop.state.blocking_write().apply_settings(next);
            assert_eq!(desktop.snapshot().pending_start, None);
            if phase == "recording" {
                assert_eq!(desktop.snapshot().phase, "recording");
                desktop.line(END);
                let first = desktop.grace();
                desktop.line(RAID);
                desktop.fire(first, Input::GraceElapsed(first));
                assert_eq!(desktop.snapshot().phase, "recording");
                desktop.line(END);
                let due = desktop.grace();
                desktop.line(KEY);
                assert_eq!(desktop.snapshot().phase, "recording");
                desktop.fire(due, Input::GraceElapsed(due));
            }
            desktop.line(KEY);
            assert_eq!(desktop.snapshot().pending_start, None);
            assert!(desktop.jobs.is_empty());
            release.send(()).unwrap();
            finish(completion).unwrap();
            let rows =
                floorpov_storage::library::read_recordings_list(desktop.folder.path()).unwrap();
            assert_eq!(rows.len(), 1);
            let video = Path::new(&rows[0].file_path);
            assert!(metadata::read_recording_metadata(video).unwrap().is_some());
        }
        assert_eq!(desktop.snapshot().phase, "idle");
        assert!(
            matches!(desktop.jobs.try_recv(), Ok(Work::Watch { generation:2, folder:Some(folder) }) if folder == "Other")
        );
        desktop.line(KEY);
        assert!(desktop.jobs.is_empty());
    }
}

#[test]
fn a_manual_request_from_a_stale_settings_view_cannot_record_a_different_source() {
    let mut desktop = Desktop::new(0);
    let mut next = Applied::parse(
        serde_json::json!({"wowFolder":"Logs", "enableAutoRecording":true,
        "outputFolder":desktop.folder.path(), "captureSource":"window", "captureWindowHwnd":"42"}),
    )
    .unwrap();
    next.revision = 1;
    desktop.state.blocking_write().apply_settings(next);
    assert_eq!(desktop.snapshot().settings_revision, 1);
    let mut gate = desktop.state.blocking_write();
    assert!(gate.manual_start(None, None, Some(0)).is_err());
    assert!(desktop.jobs.is_empty());
    drop(gate.manual_start(None, None, Some(1)).unwrap());
    let Work::Start(job) = desktop.jobs.try_recv().unwrap() else {
        panic!()
    };
    assert_eq!(job.capture.settings.capture_source, "window");
    assert_eq!(
        job.capture.settings.capture_window_hwnd.as_deref(),
        Some("42")
    );
}

#[test]
fn interrupted_writer_detaches_the_previous_roster_before_a_key_can_queue() {
    let mut desktop = Desktop::new(300);
    desktop.line(RAID);
    let state = desktop.state.clone();
    let accumulator = watch::synthetic_metadata(&state.blocking_read().combat_watch);
    let roster = |player| {
        let line = format!("2/22 20:15:12.000  COMBATANT_INFO,{player},63,[]");
        tauri::async_runtime::block_on(watch::apply_live_line(&state, 1, &accumulator, &line, 1.0))
            .unwrap();
    };
    roster("Player-1-00000001");
    let (saving, paused) = sync::channel();
    let (resume, wait) = sync::channel();
    let (path, completion) = desktop.start(Script::Interrupt {
        at: InterruptAt::Recording,
        saving,
        resume: wait,
    });
    assert_eq!(paused.recv_timeout(Duration::from_secs(3)).unwrap(), path);
    assert_eq!(desktop.snapshot().phase, "saving");
    assert!(desktop.state.blocking_read().stop_requested_at().is_none());
    assert!(!accumulator.lock().unwrap().is_recording_session_active());
    assert!(!path.with_extension("meta.json").exists());
    desktop.line(END);
    desktop.line(KEY);
    roster("Player-2-00000002");
    assert_eq!(desktop.snapshot().pending_start, Some("mythicPlus"));
    assert!(desktop.state.blocking_read().stop_requested_at().is_none());
    resume.send(()).unwrap();
    assert_eq!(finish(completion), Err(RecordingSaveError::Partial));
    let saved = metadata::read_recording_metadata(&path).unwrap().unwrap();
    assert_eq!(saved.key_level, None);
    assert_eq!(saved.players.len(), 1);
    assert_eq!(saved.players[0].guid, "Player-1-00000001");
    assert_eq!(saved.encounters.len(), 1);
    assert_eq!(saved.encounters[0].name, "Training Boss");
    assert_eq!(saved.encounters[0].ended_at_seconds, None);
    assert!(desktop.flags(&path).incomplete_video);
    let (_, next) = desktop.start(Script::Capture);
    let current = accumulator.lock().unwrap().snapshot();
    assert_eq!(current.key_level, Some(14));
    assert_eq!(current.players.len(), 1);
    assert_eq!(current.players[0].guid, "Player-2-00000002");
    desktop.state.blocking_write().manual_stop();
    finish(next).unwrap();
    assert!(desktop.jobs.is_empty());
}

#[test]
fn flushed_startup_video_queues_a_key_during_partial_publication_unless_cancelled() {
    for cancelled in [false, true] {
        let mut desktop = Desktop::new(300);
        desktop.line(RAID);
        let Work::Start(job) = desktop.jobs.try_recv().unwrap() else {
            panic!()
        };
        let state = desktop.state.clone();
        let completion = state.blocking_read().completion.clone().unwrap();
        let folder = &desktop.folder;
        let (saving, paused) = sync::channel();
        let (resume, wait) = sync::channel();
        let script = Script::Interrupt {
            at: if cancelled {
                InterruptAt::CancelledStartup
            } else {
                InterruptAt::Startup
            },
            saving,
            resume: wait,
        };
        let path = std::thread::scope(|scope| {
            let start = scope.spawn(move || {
                tauri::async_runtime::block_on(launch_scripted(
                    state,
                    job.admission,
                    folder,
                    script,
                ))
            });
            let path = paused.recv_timeout(Duration::from_secs(3)).unwrap();
            let snapshot = desktop.snapshot();
            assert_eq!(
                snapshot.phase,
                if cancelled { "cancelling" } else { "saving" }
            );
            assert!(snapshot.media.is_none());
            {
                let gate = desktop.state.blocking_read();
                assert!(!gate.is_recording && gate.started_at.is_none());
                assert_eq!(gate.stop_requested_at().is_some(), cancelled);
            }
            desktop.line(KEY);
            assert_eq!(
                desktop.snapshot().pending_start,
                (!cancelled).then_some("mythicPlus")
            );
            assert!(desktop.jobs.is_empty());
            resume.send(()).unwrap();
            assert_eq!(
                start.join().unwrap().unwrap_err(),
                RecordingSaveError::Partial.to_string()
            );
            path
        });
        assert_eq!(finish(completion), Err(RecordingSaveError::Partial));
        assert!(desktop.flags(&path).incomplete_video);
        if !cancelled {
            assert_eq!(desktop.snapshot().mode, Some("mythicPlus"));
            let (_, next) = desktop.start(Script::Capture);
            desktop.state.blocking_write().manual_stop();
            finish(next).unwrap();
        }
        assert_eq!(desktop.snapshot().phase, "idle");
        assert!(desktop.jobs.is_empty());
    }
}

#[test]
fn writer_failure_without_acceptance_or_footage_rejects_the_start_without_a_save() {
    let mut desktop = Desktop::new(0);
    desktop.line(RAID);
    let Work::Start(job) = desktop.jobs.try_recv().unwrap() else {
        panic!()
    };
    let completion = desktop.state.blocking_read().completion.clone().unwrap();
    let error = tauri::async_runtime::block_on(launch_scripted(
        desktop.state.clone(),
        job.admission,
        &desktop.folder,
        Script::Switch(|_| Err("No frames".into())),
    ))
    .unwrap_err();
    assert_eq!(error, "No frames");
    finish(completion).unwrap();
    assert_eq!(desktop.snapshot().phase, "idle");
    assert!(desktop.snapshot().last_error.is_some());
    assert!(desktop.jobs.is_empty());
    assert_eq!(
        tauri::async_runtime::block_on(desktop.warnings.snapshot())
            .unwrap()
            .attempts()
            .len(),
        0
    );
    desktop.line(KEY);
    let (_, next) = desktop.start(Script::Capture);
    desktop.state.blocking_write().manual_stop();
    finish(next).unwrap();
}

#[test]
fn live_key_boundaries_wait_for_the_gate_before_changing_context_or_policy() {
    use std::{
        future::Future,
        pin::pin,
        task::{Context, Waker},
    };
    for end in [KEY_END, "2/22 20:15:22.000  ZONE_CHANGE,2444,City,0"] {
        let mut desktop = Desktop::new(0);
        let state = desktop.state.clone();
        let accumulator = watch::synthetic_metadata(&state.blocking_read().combat_watch);
        drop(
            state
                .blocking_write()
                .manual_start(None, None, None)
                .unwrap(),
        );
        let (release, hold) = sync::channel();
        let (_, completion) = desktop.start(Script::Hold(hold, false));
        let line = |text| watch::apply_live_line(&state, 1, &accumulator, text, 1.0);
        let mut cx = Context::from_waker(Waker::noop());

        let mut gate = state.blocking_write();
        let mut damage = pin!(line("2/22 20:15:10.000  SPELL_DAMAGE,1"));
        assert!(damage.as_mut().poll(&mut cx).is_ready());
        let mut start = pin!(line(KEY));
        assert!(start.as_mut().poll(&mut cx).is_pending());
        assert!(accumulator.try_lock().unwrap().current_activity().is_none());
        // Stop won the gate. The key must be queued but absent from this video's metadata.
        gate.manual_stop();
        drop(gate);
        tauri::async_runtime::block_on(start).unwrap();
        assert_eq!(desktop.snapshot().pending_start, Some("mythicPlus"));
        assert_eq!(accumulator.lock().unwrap().snapshot().key_level, None);

        let gate = state.blocking_write();
        let mut ending = pin!(line(end));
        assert!(ending.as_mut().poll(&mut cx).is_pending());
        assert_eq!(
            accumulator
                .try_lock()
                .unwrap()
                .current_activity()
                .unwrap()
                .mode,
            Mode::MythicPlus
        );
        // The end is already waiting for the gate before completion can request it.
        release.send(()).unwrap();
        drop(gate);
        tauri::async_runtime::block_on(ending).unwrap();
        finish(completion).unwrap();
        assert!(accumulator.lock().unwrap().current_activity().is_none());
        assert_eq!(desktop.snapshot().phase, "idle");
        assert!(desktop.jobs.is_empty());
    }
}

#[test]
fn missing_manual_video_uses_bound_or_live_activity_but_not_the_queued_successor() {
    for (seed, live, expected, successor) in [
        (KEY, None, Some("Mythic+"), PVP),
        (PVP, None, Some("PvP"), KEY),
        ("", Some(KEY), Some("Mythic+"), PVP),
        ("", Some(PVP), Some("PvP"), KEY),
        (RAID, None, Some("Training Boss"), KEY),
        (
            "2/22 20:15:00.000  ENCOUNTER_START,1,private/path,16",
            None,
            Some("Raid"),
            KEY,
        ),
        ("", None, None, PVP),
    ] {
        let mut desktop = Desktop::new(0);
        let logs = desktop.folder.path().join("Logs");
        fs::create_dir(&logs).unwrap();
        fs::write(logs.join("WoWCombatLog-test.txt"), format!("{seed}\n")).unwrap();
        let settings = Applied::parse(serde_json::json!({
            "wowFolder": logs, "enableAutoRecording": true, "outputFolder": desktop.folder.path()
        }))
        .unwrap();
        desktop.state.blocking_write().apply_settings(settings);
        let Work::Watch { generation, folder } = desktop.jobs.try_recv().unwrap() else {
            panic!()
        };
        let watch = desktop.state.blocking_read().combat_watch.clone();
        assert!(
            tauri::async_runtime::block_on(watch::configure_without_events(
                &watch,
                &desktop.state,
                generation,
                folder,
            ))
            .unwrap()
        );
        drop(
            desktop
                .state
                .blocking_write()
                .manual_start(None, None, None)
                .unwrap(),
        );
        let (release, hold) = sync::channel();
        let (path, completion) = desktop.start(Script::Hold(hold, false));
        if let Some(line) = live {
            desktop.line_from(generation, line);
        }
        let stale = watch::synthetic_metadata(&Default::default());
        let (trigger, _) = tauri::async_runtime::block_on(watch::apply_live_line(
            &desktop.state,
            generation - 1,
            &stale,
            RAID,
            0.0,
        ))
        .unwrap();
        assert!(trigger.is_some());
        assert_eq!(desktop.snapshot().phase, "recording");
        assert_eq!(desktop.snapshot().origin, Some("manual"));
        fs::remove_file(&path).unwrap();
        fs::write(&path, b"other").unwrap();
        desktop.state.blocking_write().manual_stop();
        desktop.line_from(generation, successor);
        let mode = if successor == KEY {
            "mythicPlus"
        } else {
            "pvp"
        };
        assert_eq!(desktop.snapshot().pending_start, Some(mode));
        release.send(()).unwrap();
        assert!(matches!(
            finish(completion),
            Err(RecordingSaveError::Video(_))
        ));
        let notices = tauri::async_runtime::block_on(desktop.warnings.snapshot()).unwrap();
        assert_eq!(notices.attempts().len(), 1);
        let attempt = notices.attempts().next().unwrap();
        assert_eq!(
            attempt.details.activity.as_deref(),
            expected,
            "seed: {seed}, live: {live:?}"
        );
        assert_eq!(desktop.snapshot().mode, Some(mode));
        let (_, next) = desktop.start(Script::Capture);
        desktop.state.blocking_write().manual_stop();
        finish(next).unwrap();
    }
}

#[test]
fn retained_watcher_describes_the_manual_attempt_but_cannot_supply_a_replacement() {
    let mut desktop = Desktop::new(0);
    let state = desktop.state.clone();
    let watch = state.blocking_read().combat_watch.clone();
    watch::synthetic_metadata(&watch);
    drop(
        state
            .blocking_write()
            .manual_start(None, None, None)
            .unwrap(),
    );
    let (release, hold) = sync::channel();
    let (path, completion) = desktop.start(Script::Hold(hold, false));
    let changed = Applied::parse(serde_json::json!({
        "wowFolder": "Other", "enableAutoRecording": true, "outputFolder": desktop.folder.path()
    }))
    .unwrap();
    state.blocking_write().apply_settings(changed);
    desktop.line(PVP);
    fs::remove_file(&path).unwrap();
    fs::write(&path, b"other").unwrap();
    state.blocking_write().manual_stop();
    desktop.line(KEY);
    assert_eq!(desktop.snapshot().pending_start, None);
    release.send(()).unwrap();
    assert!(matches!(
        finish(completion),
        Err(RecordingSaveError::Video(_))
    ));
    assert_eq!(desktop.snapshot().phase, "idle");
    let notices = tauri::async_runtime::block_on(desktop.warnings.snapshot()).unwrap();
    let attempt = notices.attempts().next().unwrap();
    assert_eq!(attempt.details.activity.as_deref(), Some("PvP"));
}

#[test]
fn rotation_ends_queued_keys_and_matches_without_touching_the_stopped_video() {
    for (lines, expected) in [
        (vec![KEY], vec!["mythicPlus"]),
        (vec![PVP], vec!["pvp"]),
        (vec![KEY, PVP], vec!["mythicPlus", "pvp"]),
    ] {
        let mut desktop = Desktop::new(0);
        desktop.line(RAID);
        let (release, hold) = sync::channel();
        let (path, completion) = desktop.start(Script::Hold(hold, false));
        desktop.line(END);
        let grace = desktop.grace();
        desktop.state.blocking_write().manual_stop();
        for line in lines {
            desktop.line(line);
        }
        assert_eq!(desktop.snapshot().pending_start, expected.last().copied());
        let watch = desktop.state.blocking_read().combat_watch.clone();
        let rotate =
            || tauri::async_runtime::block_on(watch::synthetic_rotation(&desktop.state, &watch, 1));
        let ends = rotate();
        assert_eq!(
            ends.iter().map(|end| end.mode.as_str()).collect::<Vec<_>>(),
            expected
        );
        for end in ends {
            assert_eq!(end.key_level, (end.mode == "mythicPlus").then_some(14));
            assert_eq!(end.encounter_name, None);
        }
        assert!(rotate().is_empty());
        assert_eq!(desktop.snapshot().pending_start, None);
        desktop.fire(grace, Input::GraceElapsed(grace));
        release.send(()).unwrap();
        finish(completion).unwrap();
        assert_eq!(desktop.snapshot().phase, "idle");
        assert!(desktop.jobs.is_empty());
        let saved = metadata::read_recording_metadata(&path).unwrap().unwrap();
        assert_eq!(saved.key_level, None);
        assert_eq!(saved.encounters.len(), 1);
        assert_eq!(saved.encounters[0].name, "Training Boss");
    }
}

#[test]
fn rotation_during_key_startup_cancels_the_matching_admission() {
    let mut desktop = Desktop::new(0);
    desktop.line(KEY);
    let watch = desktop.state.blocking_read().combat_watch.clone();
    let ends = tauri::async_runtime::block_on(watch::synthetic_rotation(&desktop.state, &watch, 1));
    assert_eq!(ends.len(), 1);
    assert_eq!(desktop.snapshot().phase, "cancelling");
    let Work::Start(job) = desktop.jobs.try_recv().unwrap() else {
        panic!()
    };
    assert!(tauri::async_runtime::block_on(
        job.admission.reject(&desktop.state, "cancelled".into())
    )
    .is_err());
    assert_eq!(desktop.snapshot().phase, "idle");
    assert!(desktop.jobs.is_empty());
}
