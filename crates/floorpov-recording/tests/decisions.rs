use floorpov_recording::{
    Action,
    Input::*,
    Mode::{self, *},
    Origin::{self, *},
    RecordingPolicy,
    SaveError::*,
    SaveWarning, SessionId, Settings, StopRequest,
};
use std::time::Duration;

const SETTINGS: Settings = Settings {
    auto_record: true,
    min_raid_duration: Duration::from_secs(30),
};
const DISABLED: Settings = Settings {
    auto_record: false,
    ..SETTINGS
};
const MODES: [Mode; 3] = [Raid, MythicPlus, Pvp];

fn at(seconds: u64) -> Duration {
    Duration::from_secs(seconds)
}

fn only_start(actions: &[Action], origin: Origin) -> SessionId {
    let [Action::Start(session, actual)] = actions else {
        panic!("expected one start, got {actions:?}")
    };
    assert_eq!(*actual, origin);
    *session
}

fn only_stop(actions: &[Action], session: SessionId, cutoff: Duration) -> StopRequest {
    let [Action::Stop(stop)] = actions else {
        panic!("expected one stop, got {actions:?}")
    };
    assert_eq!(stop.session, session);
    assert_eq!(stop.cutoff, cutoff);
    *stop
}

fn live(origin: Origin) -> (RecordingPolicy, SessionId) {
    let mut policy = RecordingPolicy::new(SETTINGS);
    let input = match origin {
        Manual => ManualStart,
        Automatic(mode) => ActivityStarted(mode),
    };
    let id = only_start(&policy.handle(at(0), input), origin);
    assert!(policy.handle(at(1), Started(id, at(1))).is_empty());
    (policy, id)
}

fn saving_with_key() -> (RecordingPolicy, SessionId) {
    let (mut policy, id) = live(Manual);
    only_stop(&policy.handle(at(2), ManualStop(id)), id, at(2));
    assert!(policy.handle(at(3), ActivityStarted(MythicPlus)).is_empty());
    (policy, id)
}

#[test]
fn matching_end_schedules_one_five_second_grace_period() {
    for mode in MODES {
        let (mut policy, id) = live(Automatic(mode));
        for other in MODES.into_iter().filter(|other| *other != mode) {
            assert!(policy.handle(at(2), ActivityEnded(other)).is_empty());
            assert_eq!(policy.grace_deadline(), None);
        }
        assert!(policy.handle(at(2), ActivityStarted(Raid)).is_empty());
        assert!(policy.handle(at(2), ActivityEnded(mode)).is_empty());
        let deadline = policy.grace_deadline().unwrap();
        assert_eq!(deadline.at, at(7));
        assert!(policy.handle(at(4), ActivityEnded(mode)).is_empty());
        assert_eq!(policy.grace_deadline(), Some(deadline));
        assert!(policy.handle(at(6), GraceElapsed(deadline)).is_empty());
        only_stop(&policy.handle(at(7), GraceElapsed(deadline)), id, at(7));
        assert!(policy.handle(at(8), GraceElapsed(deadline)).is_empty());
        assert!(policy.handle(at(8), ActivityEnded(mode)).is_empty());
        assert_eq!(policy.grace_deadline(), None);
    }
}

#[test]
fn raid_repull_keeps_the_video_and_invalidates_the_old_timer() {
    let (mut policy, id) = live(Automatic(Raid));
    assert!(policy.handle(at(2), ActivityEnded(Raid)).is_empty());
    let old = policy.grace_deadline().unwrap();
    assert!(policy.handle(at(3), ActivityStarted(Raid)).is_empty());
    assert_eq!(policy.grace_deadline(), None);
    assert!(policy.handle(at(4), ActivityEnded(Raid)).is_empty());
    let new = policy.grace_deadline().unwrap();
    assert!(policy.handle(at(9), GraceElapsed(old)).is_empty());
    only_stop(&policy.handle(at(9), GraceElapsed(new)), id, at(9));
}

#[test]
fn new_key_or_match_splits_an_automatic_session_even_during_grace() {
    for mode in [MythicPlus, Pvp] {
        for during_grace in [false, true] {
            let (mut policy, id) = live(Automatic(MythicPlus));
            if during_grace {
                assert!(policy.handle(at(2), ActivityEnded(MythicPlus)).is_empty());
            }
            let grace = policy.grace_deadline();
            only_stop(&policy.handle(at(3), ActivityStarted(mode)), id, at(3));
            assert_eq!(policy.grace_deadline(), None);
            let next = only_start(
                &policy.handle(at(4), Completed(id, Ok(()))),
                Automatic(mode),
            );
            assert_ne!(id, next);
            assert!(policy.handle(at(5), Started(next, at(5))).is_empty());
            if let Some(deadline) = grace {
                assert!(policy.handle(at(7), GraceElapsed(deadline)).is_empty());
            }
            assert!(policy.handle(at(8), ManualStop(id)).is_empty());
            only_stop(&policy.handle(at(9), ManualStop(next)), next, at(9));
        }
    }
}

#[test]
fn manual_recording_ignores_triggers_and_never_polls_wow() {
    let (mut policy, id) = live(Manual);
    for mode in MODES {
        assert!(policy.handle(at(2), ActivityStarted(mode)).is_empty());
        assert!(policy.handle(at(2), ActivityEnded(mode)).is_empty());
        assert_eq!(policy.grace_deadline(), None);
    }
    assert_eq!(policy.wow_poll(), None);
    assert!(policy.handle(at(4), ManualStart).is_empty());
    only_stop(&policy.handle(at(5), ManualStop(id)), id, at(5));
    assert!(policy.handle(at(6), ActivityStarted(Raid)).is_empty());
    assert!(policy.handle(at(7), Completed(id, Ok(()))).is_empty());
}

#[test]
fn disabled_ignores_both_trigger_edges_but_allows_manual_recording() {
    let (mut policy, id) = live(Automatic(MythicPlus));
    assert!(policy.handle(at(2), SettingsApplied(DISABLED)).is_empty());
    assert!(policy.handle(at(3), ActivityEnded(MythicPlus)).is_empty());
    assert_eq!(policy.grace_deadline(), None);
    assert!(policy.handle(at(4), ActivityStarted(Pvp)).is_empty());
    only_stop(&policy.handle(at(5), ManualStop(id)), id, at(5));
    assert!(policy.handle(at(6), Completed(id, Ok(()))).is_empty());
    assert!(policy.handle(at(7), ActivityStarted(Raid)).is_empty());
    only_start(&policy.handle(at(8), ManualStart), Manual);
}

#[test]
fn matching_end_still_cancels_an_automatic_start_after_disabling_auto_recording() {
    let mut policy = RecordingPolicy::new(SETTINGS);
    let id = only_start(
        &policy.handle(at(0), ActivityStarted(MythicPlus)),
        Automatic(MythicPlus),
    );
    assert!(policy.handle(at(1), SettingsApplied(DISABLED)).is_empty());
    assert!(policy.handle(at(2), ActivityEnded(Raid)).is_empty());
    assert_eq!(
        policy.handle(at(3), ActivityEnded(MythicPlus)),
        [Action::CancelStart(id)]
    );
    assert!(policy.handle(at(3), ActivityEnded(MythicPlus)).is_empty());
    only_stop(&policy.handle(at(4), Started(id, at(2))), id, at(3));
    assert_eq!(policy.wow_poll(), None);
    assert!(policy.handle(at(5), Completed(id, Ok(()))).is_empty());
    assert!(policy.handle(at(6), ActivityStarted(MythicPlus)).is_empty());
}

#[test]
fn two_consecutive_missing_polls_stop_only_their_own_live_recording() {
    let (mut policy, id) = live(Automatic(MythicPlus));
    for (time, running) in [(1, false), (4, true), (7, false)] {
        let poll = policy.wow_poll().unwrap();
        assert_eq!(poll.at, at(time));
        let check = WowChecked { poll, running };
        assert!(policy.handle(at(time), check).is_empty());
        assert!(policy.handle(at(time), check).is_empty());
    }
    let poll = policy.wow_poll().unwrap();
    let missing = WowChecked {
        poll,
        running: false,
    };
    assert!(policy.handle(at(9), missing).is_empty());
    only_stop(&policy.handle(at(10), missing), id, at(10));
    assert_eq!(policy.wow_poll(), None);
    assert!(policy.handle(at(11), missing).is_empty());
    assert!(policy.handle(at(12), Completed(id, Ok(()))).is_empty());
    let next = only_start(
        &policy.handle(at(13), ActivityStarted(Raid)),
        Automatic(Raid),
    );
    assert_eq!(policy.wow_poll(), None);
    assert!(policy.handle(at(14), Started(next, at(14))).is_empty());
    let new_poll = policy.wow_poll().unwrap();
    assert!(policy.handle(at(15), missing).is_empty());
    let check = WowChecked {
        poll: new_poll,
        running: false,
    };
    assert!(policy.handle(at(16), check).is_empty());
    assert_eq!(policy.wow_poll().unwrap().at, at(19));
}

#[test]
fn each_rejected_stop_waits_three_seconds_before_checking_for_wow_again() {
    let (mut policy, id) = live(Automatic(MythicPlus));
    let missing = |policy: &RecordingPolicy| WowChecked {
        poll: policy.wow_poll().unwrap(),
        running: false,
    };
    assert_eq!(policy.wow_poll().unwrap().at, at(1));
    assert!(policy.handle(at(1), missing(&policy)).is_empty());
    let mut check = missing(&policy);
    let mut stop = only_stop(&policy.handle(at(4), check), id, at(4));
    for (rejected, due) in [(4, 7), (8, 11)] {
        assert!(policy.handle(at(rejected), StopRejected(stop)).is_empty());
        assert_eq!(policy.wow_poll().unwrap().at, at(due));
        let retry = missing(&policy);
        assert!(policy.handle(at(rejected), retry).is_empty());
        assert!(policy.handle(at(due - 1), retry).is_empty());
        assert!(policy.handle(at(due), check).is_empty());
        stop = only_stop(&policy.handle(at(due), retry), id, at(due));
        check = retry;
    }
}

#[test]
fn only_the_matching_end_cancels_startup_and_late_acceptance_stays_blocked() {
    let mut policy = RecordingPolicy::new(SETTINGS);
    let id = only_start(
        &policy.handle(at(0), ActivityStarted(Raid)),
        Automatic(Raid),
    );
    for input in [ManualStart, ActivityStarted(Pvp), ActivityEnded(Pvp)] {
        assert!(policy.handle(at(1), input).is_empty());
    }
    assert_eq!(
        policy.handle(at(2), ActivityEnded(Raid)),
        [Action::CancelStart(id)]
    );
    assert!(policy.handle(at(3), ManualStop(id)).is_empty());
    only_stop(&policy.handle(at(4), Started(id, at(1))), id, at(2));
    for input in [
        Started(id, at(1)),
        StartRejected(id),
        ManualStart,
        ActivityStarted(MythicPlus),
    ] {
        assert!(policy.handle(at(5), input).is_empty());
    }
    assert!(policy.handle(at(6), Completed(id, Ok(()))).is_empty());
    only_start(&policy.handle(at(7), ManualStart), Manual);
}

#[test]
fn a_rejected_or_completed_start_releases_only_its_own_slot() {
    for rejected in [true, false] {
        let mut policy = RecordingPolicy::new(SETTINGS);
        let first = only_start(&policy.handle(at(0), ManualStart), Manual);
        assert_eq!(
            policy.handle(at(1), ManualStop(first)),
            [Action::CancelStart(first)]
        );
        let terminal = if rejected {
            StartRejected(first)
        } else {
            Completed(first, Ok(()))
        };
        assert!(policy.handle(at(2), terminal).is_empty());
        let next = only_start(&policy.handle(at(3), ManualStart), Manual);
        assert!(policy.handle(at(4), Started(first, at(0))).is_empty());
        assert!(policy.handle(at(4), StartRejected(first)).is_empty());
        assert!(policy.handle(at(4), Started(next, at(4))).is_empty());
        only_stop(&policy.handle(at(5), ManualStop(next)), next, at(5));
    }
}

#[test]
fn rejected_cancellation_leaves_the_accepted_recording_stoppable() {
    let mut policy = RecordingPolicy::new(SETTINGS);
    let id = only_start(&policy.handle(at(0), ManualStart), Manual);
    assert_eq!(
        policy.handle(at(1), ManualStop(id)),
        [Action::CancelStart(id)]
    );
    let stop = only_stop(&policy.handle(at(2), Started(id, at(1))), id, at(1));
    assert!(policy.handle(at(3), StopRejected(stop)).is_empty());
    assert!(policy.handle(at(4), ManualStart).is_empty());
    only_stop(&policy.handle(at(5), ManualStop(id)), id, at(5));
    assert!(policy.handle(at(6), Completed(id, Ok(()))).is_empty());
}

#[test]
fn manual_stop_waits_for_native_completion_then_joins_the_running_key_once() {
    for result in [Ok(()), Err(PartialVideo), Err(MetadataFailed), Err(NoVideo)] {
        let (mut policy, first) = saving_with_key();
        assert!(policy.handle(at(20), ManualStart).is_empty());
        assert!(policy.handle(at(21), ManualStop(first)).is_empty());
        assert!(policy.handle(at(22), ActivityStarted(Raid)).is_empty());
        let completed = Completed(first, result);
        let key = only_start(&policy.handle(at(60), completed), Automatic(MythicPlus));
        assert!(policy.handle(at(61), completed).is_empty());
        assert!(policy.handle(at(62), Started(key, at(61))).is_empty());
        let warning = result.err().map(|error| SaveWarning {
            session: first,
            error,
        });
        assert_eq!(policy.warnings(), warning.as_slice());
        assert!(policy.handle(at(63), ActivityEnded(MythicPlus)).is_empty());
        let deadline = policy.grace_deadline().unwrap();
        assert_eq!(deadline.at, at(68));
        assert_eq!(policy.warnings(), warning.as_slice());
        policy.dismiss_missing_videos();
        assert_eq!(policy.grace_deadline(), Some(deadline));
        assert!(policy.handle(at(67), completed).is_empty());
        if result == Err(NoVideo) {
            assert!(policy.warnings().is_empty());
        } else {
            assert_eq!(policy.warnings(), warning.as_slice());
        }
        only_stop(&policy.handle(at(68), GraceElapsed(deadline)), key, at(68));
        assert!(policy.handle(at(69), GraceElapsed(deadline)).is_empty());
        assert!(policy.handle(at(70), Completed(key, Ok(()))).is_empty());
    }
}

#[test]
fn manual_stop_of_joined_key_cancels_grace() {
    let (mut policy, first) = saving_with_key();
    let key = only_start(
        &policy.handle(at(4), Completed(first, Err(NoVideo))),
        Automatic(MythicPlus),
    );
    assert!(policy.handle(at(5), Started(key, at(5))).is_empty());
    assert!(policy.handle(at(6), ActivityEnded(MythicPlus)).is_empty());
    let deadline = policy.grace_deadline().unwrap();
    only_stop(&policy.handle(at(7), ManualStop(key)), key, at(7));
    assert_eq!(policy.grace_deadline(), None);
    assert!(policy.handle(at(11), GraceElapsed(deadline)).is_empty());
}

#[test]
fn ended_disabled_or_quitting_drops_the_key_even_after_reenable() {
    for input in [
        ActivityEnded(MythicPlus),
        SettingsApplied(DISABLED),
        Quitting(true),
    ] {
        for result in [Ok(()), Err(NoVideo)] {
            let (mut policy, first) = saving_with_key();
            assert!(policy.handle(at(4), input).is_empty());
            assert!(policy.handle(at(5), SettingsApplied(SETTINGS)).is_empty());
            assert!(policy.handle(at(6), Quitting(false)).is_empty());
            assert!(policy.handle(at(7), Completed(first, result)).is_empty());
            only_start(&policy.handle(at(8), ActivityStarted(Pvp)), Automatic(Pvp));
        }
    }
}

#[test]
fn disabled_or_quitting_cannot_queue_a_replacement_during_save() {
    for input in [SettingsApplied(DISABLED), Quitting(true)] {
        let (mut policy, first) = saving_with_key();
        assert!(policy.handle(at(4), input).is_empty());
        assert!(policy.handle(at(5), ActivityStarted(Pvp)).is_empty());
        assert!(policy
            .handle(at(6), Completed(first, Err(NoVideo)))
            .is_empty());
        assert!(policy.handle(at(7), ActivityStarted(Raid)).is_empty());
        assert_eq!(
            policy.warnings(),
            [SaveWarning {
                session: first,
                error: NoVideo
            }]
        );
    }
}

#[test]
fn quit_blocks_starts_and_cancels_startup() {
    let mut policy = RecordingPolicy::new(SETTINGS);
    let id = only_start(&policy.handle(at(0), ManualStart), Manual);
    assert_eq!(
        policy.handle(at(1), Quitting(true)),
        [Action::CancelStart(id)]
    );
    assert!(policy.handle(at(2), StartRejected(id)).is_empty());
    assert!(policy.handle(at(3), ManualStart).is_empty());
    assert!(policy.handle(at(4), ActivityStarted(Pvp)).is_empty());
}

#[test]
fn a_key_ending_during_quit_keeps_its_grace_after_cancellation() {
    let (mut policy, id) = live(Automatic(MythicPlus));
    assert!(policy.handle(at(2), Quitting(true)).is_empty());
    assert!(policy.handle(at(3), ActivityEnded(MythicPlus)).is_empty());
    assert!(policy.handle(at(4), ActivityStarted(Pvp)).is_empty());
    assert!(policy.handle(at(5), Quitting(false)).is_empty());
    let deadline = policy.grace_deadline().unwrap();
    assert_eq!(deadline.at, at(8));
    only_stop(&policy.handle(at(8), GraceElapsed(deadline)), id, at(8));
    assert!(policy.handle(at(9), GraceElapsed(deadline)).is_empty());
    assert!(policy.handle(at(10), Completed(id, Ok(()))).is_empty());
}

#[test]
fn a_raid_repull_during_quit_keeps_the_same_video_after_cancellation() {
    let (mut policy, id) = live(Automatic(Raid));
    assert!(policy.handle(at(2), ActivityEnded(Raid)).is_empty());
    let deadline = policy.grace_deadline().unwrap();
    assert!(policy.handle(at(3), Quitting(true)).is_empty());
    assert!(policy.handle(at(4), ActivityStarted(Raid)).is_empty());
    assert!(policy.handle(at(5), Quitting(false)).is_empty());
    assert_eq!(policy.grace_deadline(), None);
    assert!(policy.handle(at(7), GraceElapsed(deadline)).is_empty());
    only_stop(&policy.handle(at(8), ManualStop(id)), id, at(8));
    assert!(policy.handle(at(9), Completed(id, Ok(()))).is_empty());
}

#[test]
fn only_the_latest_non_raid_start_survives_the_save() {
    let (mut policy, first) = saving_with_key();
    for input in [
        ActivityStarted(Pvp),
        ActivityEnded(MythicPlus),
        ActivityStarted(Raid),
    ] {
        assert!(policy.handle(at(4), input).is_empty());
    }
    only_start(
        &policy.handle(at(5), Completed(first, Err(MetadataFailed))),
        Automatic(Pvp),
    );
}

#[test]
fn errors_without_pending_starts_stay_visible_across_independent_starts_and_success() {
    let mut policy = RecordingPolicy::new(SETTINGS);
    let mut warnings = Vec::new();
    for (time, result) in [
        Err(NoVideo),
        Err(PartialVideo),
        Err(NoVideo),
        Err(MetadataFailed),
        Err(NoVideo),
        Ok(()),
    ]
    .into_iter()
    .enumerate()
    {
        let now = at(time as u64);
        let session = only_start(&policy.handle(now, ActivityStarted(Raid)), Automatic(Raid));
        assert_eq!(policy.warnings(), warnings);
        assert!(policy.handle(now, Started(session, now)).is_empty());
        only_stop(&policy.handle(now, ManualStop(session)), session, now);
        assert!(policy.handle(now, Completed(session, result)).is_empty());
        if let Err(error) = result {
            warnings.push(SaveWarning { session, error });
        }
        assert_eq!(policy.warnings(), warnings);
    }
    policy.dismiss_missing_videos();
    assert_eq!(policy.warnings(), [warnings[1], warnings[3]]);
    only_start(&policy.handle(at(7), ManualStart), Manual);
}

#[test]
fn a_rejected_stop_retains_the_latest_start_for_an_automatic_retry_only() {
    for manual in [true, false] {
        let (mut policy, id) = live(Automatic(Raid));
        let rejected = only_stop(&policy.handle(at(2), ActivityStarted(Pvp)), id, at(2));
        assert!(policy.handle(at(3), ActivityStarted(MythicPlus)).is_empty());
        assert!(policy.handle(at(4), StopRejected(rejected)).is_empty());
        let retry = if manual {
            ManualStop(id)
        } else {
            assert!(policy.handle(at(5), ActivityEnded(Raid)).is_empty());
            GraceElapsed(policy.grace_deadline().unwrap())
        };
        only_stop(&policy.handle(at(10), retry), id, at(10));
        assert!(policy.handle(at(11), StopRejected(rejected)).is_empty());
        let actions = policy.handle(at(12), Completed(id, Ok(())));
        if manual {
            assert!(actions.is_empty());
        } else {
            assert_eq!(actions[0], Action::ConsiderDiscard(id));
            only_start(&actions[1..], Automatic(MythicPlus));
        }
    }
}

#[test]
fn unexpected_completion_after_a_rejected_stop_never_replays_the_old_slot() {
    let (mut policy, id) = live(Automatic(Raid));
    let rejected = only_stop(&policy.handle(at(2), ActivityStarted(Pvp)), id, at(2));
    assert!(policy.handle(at(3), StopRejected(rejected)).is_empty());
    assert!(policy.handle(at(4), Completed(id, Ok(()))).is_empty());
    let next = only_start(&policy.handle(at(5), ManualStart), Manual);
    assert!(policy.handle(at(6), Started(next, at(6))).is_empty());
    only_stop(&policy.handle(at(7), ManualStop(next)), next, at(7));
    assert!(policy.handle(at(8), Completed(next, Ok(()))).is_empty());
}

#[test]
fn only_a_complete_short_automatic_raid_is_a_discard_candidate_at_the_first_cutoff() {
    for mode in MODES {
        for result in [Ok(()), Err(PartialVideo), Err(MetadataFailed), Err(NoVideo)] {
            let (mut policy, id) = live(Automatic(mode));
            assert!(policy.handle(at(25), ActivityEnded(mode)).is_empty());
            let deadline = policy.grace_deadline().unwrap();
            only_stop(&policy.handle(at(30), GraceElapsed(deadline)), id, at(30));
            assert!(policy.handle(at(45), GraceElapsed(deadline)).is_empty());
            let actions = policy.handle(at(60), Completed(id, result));
            if mode == Raid && result.is_ok() {
                assert_eq!(actions, [Action::ConsiderDiscard(id)]);
            } else {
                assert!(actions.is_empty());
            }
            assert!(policy.handle(at(61), Completed(id, Ok(()))).is_empty());
        }
    }
}

#[test]
fn the_applied_minimum_at_stop_excludes_probe_time_and_ignores_later_changes() {
    let mut policy = RecordingPolicy::new(Settings {
        min_raid_duration: Duration::ZERO,
        ..SETTINGS
    });
    let id = only_start(
        &policy.handle(at(0), ActivityStarted(Raid)),
        Automatic(Raid),
    );
    assert!(policy.handle(at(15), Started(id, at(10))).is_empty());
    assert!(policy.handle(at(25), SettingsApplied(SETTINGS)).is_empty());
    assert!(policy.handle(at(30), ActivityEnded(Raid)).is_empty());
    let deadline = policy.grace_deadline().unwrap();
    only_stop(&policy.handle(at(35), GraceElapsed(deadline)), id, at(35));
    let keep_all = Settings {
        min_raid_duration: Duration::ZERO,
        ..SETTINGS
    };
    assert!(policy.handle(at(36), SettingsApplied(keep_all)).is_empty());
    assert_eq!(
        policy.handle(at(40), Completed(id, Ok(()))),
        [Action::ConsiderDiscard(id)]
    );
}

#[test]
fn manual_stop_or_reaching_the_minimum_keeps_the_raid() {
    for manual in [true, false] {
        let (mut policy, id) = live(Automatic(Raid));
        assert!(policy.handle(at(26), ActivityEnded(Raid)).is_empty());
        let grace = policy.grace_deadline().unwrap();
        if manual {
            only_stop(&policy.handle(at(27), ManualStop(id)), id, at(27));
            assert!(policy.handle(at(31), GraceElapsed(grace)).is_empty());
        } else {
            only_stop(&policy.handle(at(31), GraceElapsed(grace)), id, at(31));
        }
        assert!(policy.handle(at(32), Completed(id, Ok(()))).is_empty());
    }
}

#[test]
fn unexpected_capture_end_accepts_a_new_key_during_publication_but_never_discards() {
    let (mut policy, id) = live(Automatic(Raid));
    assert!(policy.handle(at(2), CaptureEnded(id)).is_empty());
    assert!(policy.wow_poll().is_none());
    assert!(policy.handle(at(3), ActivityStarted(MythicPlus)).is_empty());
    assert_eq!(policy.pending_start(), Some(MythicPlus));
    only_start(
        &policy.handle(at(4), Completed(id, Err(PartialVideo))),
        Automatic(MythicPlus),
    );
    assert_eq!(
        policy.take_warnings(),
        [SaveWarning {
            session: id,
            error: PartialVideo
        }]
    );
    assert!(policy.take_warnings().is_empty());
}

#[test]
fn flushed_startup_footage_accepts_successors_only_if_startup_was_not_cancelled() {
    for result in [Ok(()), Err(PartialVideo), Err(NoVideo)] {
        for cancelled in [false, true] {
            let mut policy = RecordingPolicy::new(SETTINGS);
            let id = only_start(
                &policy.handle(at(0), ActivityStarted(Raid)),
                Automatic(Raid),
            );
            if cancelled {
                assert_eq!(
                    policy.handle(at(1), ActivityEnded(Raid)),
                    [Action::CancelStart(id)]
                );
            }
            assert!(policy.handle(at(2), CaptureEnded(id)).is_empty());
            assert!(policy.handle(at(3), ActivityStarted(MythicPlus)).is_empty());
            assert_eq!(policy.pending_start(), (!cancelled).then_some(MythicPlus));
            assert!(policy.handle(at(4), ActivityEnded(MythicPlus)).is_empty());
            assert_eq!(policy.pending_start(), None);
            assert!(policy.handle(at(5), ActivityStarted(Pvp)).is_empty());
            assert!(policy.handle(at(6), ActivityEnded(Raid)).is_empty());
            assert!(policy.wow_poll().is_none());
            let actions = policy.handle(at(7), Completed(id, result));
            if cancelled {
                assert!(actions.is_empty());
            } else {
                only_start(&actions, Automatic(Pvp));
            }
            assert_eq!(policy.warnings().len(), usize::from(result.is_err()));
        }
    }
}

#[test]
fn changing_activity_source_clears_the_queued_key_without_cancelling_the_current_grace() {
    let (mut saving, id) = saving_with_key();
    assert_eq!(saving.pending_start(), Some(MythicPlus));
    assert!(saving.handle(at(4), ActivitySourceChanged).is_empty());
    assert_eq!(saving.pending_start(), None);
    assert!(saving.handle(at(5), Completed(id, Ok(()))).is_empty());
    let (mut recording, id) = live(Automatic(MythicPlus));
    assert!(recording
        .handle(at(2), ActivityEnded(MythicPlus))
        .is_empty());
    let grace = recording.grace_deadline().unwrap();
    assert!(recording.handle(at(3), ActivitySourceChanged).is_empty());
    only_stop(&recording.handle(at(7), GraceElapsed(grace)), id, at(7));
}
