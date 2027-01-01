use super::*;
use crate::app_close::CloseRequest;
use std::cell::Cell;

fn quit() -> Response {
    Response::Reply {
        choice: Choice::QuitAnyway,
    }
}

#[test]
fn only_the_first_main_window_answer_to_the_presented_attempt_counts() {
    let mut prompt = Prompt::default();
    let now = Instant::now();
    let (first, mut result) = prompt.begin(now).unwrap();
    assert!(prompt.begin(now).is_none());
    assert!(!prompt.respond("main", first, quit(), now));
    assert!(prompt.respond("main", first, Response::Presented, now));
    assert!(!prompt.respond("other", first, quit(), now));
    assert!(prompt.respond(
        "main",
        first,
        Response::Reply {
            choice: Choice::StayOpen
        },
        now
    ));
    assert!(!prompt.respond("main", first, quit(), now));
    assert_eq!(result.try_recv(), Ok(Outcome::Answer(Choice::StayOpen)));

    let (second, mut result) = prompt.begin(now).unwrap();
    assert_ne!(first, second);
    assert!(prompt.respond("main", second, Response::Presented, now));
    assert!(!prompt.respond("main", first, quit(), now));
    assert!(prompt.respond("main", second, quit(), now));
    assert!(!prompt.cancel_granted());
    assert_eq!(result.try_recv(), Ok(Outcome::Answer(Choice::QuitAnyway)));
}

#[test]
fn no_presentation_or_late_renderer_recovery_cannot_win_a_race_with_expiry() {
    let mut prompt = Prompt::default();
    let now = Instant::now();
    let (id, mut result) = prompt.begin(now).unwrap();
    prompt.next_probe(now + PROBE_INTERVAL).unwrap();
    assert!(prompt.respond(
        "main",
        id,
        Response::Alive { probe: 1 },
        now + PROBE_INTERVAL
    ));
    assert!(prompt.next_probe(now + GRACE).is_none());
    assert!(!prompt.respond("main", id, Response::Presented, now + GRACE));
    assert_eq!(result.try_recv(), Ok(Outcome::Unavailable));

    let (id, mut result) = prompt.begin(now).unwrap();
    assert!(prompt.respond("main", id, Response::Presented, now));
    assert!(prompt.respond("main", id, Response::Check, now + PROBE_INTERVAL));
    assert!(!prompt.respond("main", id, quit(), now + GRACE));
    assert_eq!(result.try_recv(), Ok(Outcome::Unavailable));
    assert!(!prompt.respond("main", id, Response::Check, now + GRACE));
}

#[test]
fn deliberation_is_unbounded_but_replayed_responses_do_not_renew_liveness() {
    let mut prompt = Prompt::default();
    let mut now = Instant::now();
    let (id, mut result) = prompt.begin(now).unwrap();
    assert!(prompt.respond("main", id, Response::Presented, now));
    for probe in 1..=30 {
        now += PROBE_INTERVAL;
        let (event, _) = prompt.next_probe(now).unwrap();
        assert_eq!(
            serde_json::to_value(event).unwrap(),
            serde_json::json!({
                "kind":"Probe", "attemptId":id, "probe":probe
            })
        );
        assert!(prompt.respond("main", id, Response::Alive { probe }, now));
    }
    let late = now + GRACE - PROBE_INTERVAL;
    for response in [
        Response::Presented,
        Response::Alive { probe: 30 },
        Response::Alive { probe: 31 },
    ] {
        assert!(prompt.respond("main", id, response, late));
    }
    assert!(!prompt.respond("main", id, Response::Alive { probe: 30 }, now + GRACE));
    assert_eq!(result.try_recv(), Ok(Outcome::Unavailable));
}

#[test]
fn repeated_tray_quit_is_ignored_and_main_close_cancels_without_queuing() {
    let state = AppExitState::default();
    assert!(state.request(&CloseRequest::TrayQuit));
    let outcome = tauri::async_runtime::block_on(ask_webview(&state, |event| {
        if let NoticeEvent::Request { attempt_id } = event {
            assert!(!state.request(&CloseRequest::MainWindow));
            assert!(state.notices().respond(
                "main",
                attempt_id,
                Response::Presented,
                Instant::now()
            ));
            assert!(!state.request(&CloseRequest::TrayQuit));
            assert!(!state.request(&CloseRequest::MainWindow));
            assert!(!state
                .notices()
                .respond("main", attempt_id, quit(), Instant::now()));
        }
        true
    }));
    assert_eq!(outcome, Outcome::Answer(Choice::StayOpen));
    assert!(!state.close_dispatch().finish_and_take_queued_quit());
    assert!(state.request(&CloseRequest::MainWindow));
}

#[test]
fn unavailable_renderer_is_revoked_before_fallback_and_cannot_override_a_reply() {
    let state = AppExitState::default();
    for reply in [false, true] {
        let withdrawn = Cell::new(false);
        let outcome = tauri::async_runtime::block_on(ask_webview(&state, |event| {
            match event {
                NoticeEvent::Request { attempt_id } if reply => assert!(state.notices().respond(
                    "main",
                    attempt_id,
                    Response::Reply {
                        choice: Choice::StayOpen
                    },
                    Instant::now(),
                )),
                NoticeEvent::Withdraw { attempt_id } => {
                    assert!(!state
                        .notices()
                        .respond("main", attempt_id, quit(), Instant::now()));
                    withdrawn.set(true);
                }
                _ => (),
            }
            false
        }));
        assert!(withdrawn.get());
        assert_eq!(
            outcome,
            if reply {
                Outcome::Answer(Choice::StayOpen)
            } else {
                Outcome::Unavailable
            }
        );
    }
}

#[cfg(windows)]
#[test]
fn windows_requires_a_successful_call_and_the_destructive_button_id() {
    use windows_sys::Win32::UI::WindowsAndMessaging::IDCANCEL;
    for clicked in [0, IDCANCEL, STAY_OPEN, -1, 999] {
        assert!(!confirmed(0, clicked));
    }
    assert!(!confirmed(-1, QUIT_ANYWAY));
    assert!(!confirmed(1, QUIT_ANYWAY));
    assert!(confirmed(0, QUIT_ANYWAY));
}

#[test]
fn main_close_after_presentation_grant_cancels_before_acknowledgement() {
    let state = AppExitState::default();
    assert!(state.request(&CloseRequest::TrayQuit));
    let outcome = tauri::async_runtime::block_on(ask_webview(&state, |event| {
        if let NoticeEvent::Request { attempt_id } = event {
            let now = Instant::now();
            assert!(state
                .notices()
                .respond("main", attempt_id, Response::Check, now));
            assert!(!state.notices().respond("main", attempt_id, quit(), now));
            assert!(!state.request(&CloseRequest::TrayQuit));
            assert!(!state.request(&CloseRequest::MainWindow));
            assert!(!state
                .notices()
                .respond("main", attempt_id, Response::Presented, now));
            assert!(!state.notices().respond("main", attempt_id, quit(), now));
        }
        true
    }));
    assert_eq!(outcome, Outcome::Answer(Choice::StayOpen));
    assert_eq!(
        state.notices().recovery.next_step(),
        Some(RecoveryStep::Withdraw(1))
    );
    assert!(!state.close_dispatch().finish_and_take_queued_quit());
    assert!(state.request(&CloseRequest::TrayQuit));
}

#[test]
fn a_frozen_granted_surface_stays_hidden_until_the_matching_withdrawal_is_confirmed() {
    for acknowledged in [false, true] {
        let state = AppExitState::default();
        let now = Instant::now();
        let (id, mut result) = state.notices().begin(now).unwrap();
        {
            let mut prompt = state.notices();
            assert!(prompt.respond("main", id, Response::Check, now));
            if acknowledged {
                assert!(prompt.respond("main", id, Response::Presented, now));
            }
            assert!(!prompt.respond("main", id, Response::Withdrawn, now));
            assert!(prompt.next_probe(now + GRACE).is_none());
            assert_eq!(result.try_recv(), Ok(Outcome::Unavailable));
            prompt.recovery.hidden = true;
            prompt.recovery.dialog_open = true;
            assert_eq!(prompt.recovery.next_step(), None);
            prompt.recovery.dialog_open = false;
            // Neither successful dispatch nor failed delivery proves the DOM was removed.
            assert_eq!(
                prompt.recovery.next_step(),
                Some(RecoveryStep::Withdraw(id))
            );
            assert!(!prompt.respond("other", id, Response::Withdrawn, now));
            assert!(!prompt.respond("main", id + 1, Response::Withdrawn, now));
            assert!(!prompt.respond("main", id, quit(), now));
            assert_eq!(
                prompt.recovery.next_step(),
                Some(RecoveryStep::Withdraw(id))
            );
        }
        let next =
            tauri::async_runtime::block_on(ask_webview(&state, |_| panic!("hidden WebView")));
        assert_eq!(next, Outcome::Unavailable);
        let mut prompt = state.notices();
        prompt.recovery.dialog_open = true;
        assert!(prompt.respond("main", id, Response::Withdrawn, now));
        assert_eq!(prompt.recovery.next_step(), None);
        prompt.recovery.dialog_open = false;
        assert_eq!(prompt.recovery.next_step(), Some(RecoveryStep::Restore));
        assert!(prompt.recovery.schedule_retry());
        assert!(!prompt.recovery.schedule_retry());
        prompt.recovery.retry_scheduled = false;
        assert_eq!(prompt.recovery.next_step(), Some(RecoveryStep::Restore));
        prompt.recovery.hidden = false;
        assert_eq!(prompt.recovery.next_step(), None);
    }
}

#[test]
fn main_close_then_tray_quits_cannot_uncover_a_frozen_prompt_or_hold_the_start_gate() {
    use crate::recording::{cancel_window_quit, prepare_for_window_quit, SharedRecordingState};

    tauri::async_runtime::block_on(async {
        let state = AppExitState::default();
        let recording = SharedRecordingState::default();
        assert!(state.request(&CloseRequest::TrayQuit));
        prepare_for_window_quit(&recording).await;
        let outcome = ask_webview(&state, |event| {
            if let NoticeEvent::Request { attempt_id } = event {
                let now = Instant::now();
                for response in [Response::Check, Response::Presented] {
                    assert!(state.notices().respond("main", attempt_id, response, now));
                }
                // The renderer freezes before it can process the native cancellation.
                assert!(!state.request(&CloseRequest::MainWindow));
                return true;
            }
            false
        })
        .await;
        assert_eq!(outcome, Outcome::Answer(Choice::StayOpen));
        let id = state.notices().last_id;
        let pending = Some(RecoveryStep::Withdraw(id));
        assert_eq!(state.notices().recovery.next_step(), pending);
        assert!(state.notices().recovery.schedule_retry());

        for _ in 0..2 {
            cancel_window_quit(&recording).await;
            assert!(!state.close_dispatch().finish_and_take_queued_quit());
            assert!(!recording.read().await.starts_blocked_for_quit);
            assert!(state.request(&CloseRequest::TrayQuit));
            prepare_for_window_quit(&recording).await;
            // No new grant, first even before native suppression, then while hidden.
            assert_eq!(
                ask_webview(&state, |_| panic!("unrecovered renderer")).await,
                Outcome::Unavailable
            );
            let mut prompt = state.notices();
            prompt.recovery.hidden = true;
            prompt.recovery.dialog_open = true;
            prompt.recovery.retry_scheduled = false;
            assert_eq!(prompt.recovery.next_step(), None);
            prompt.recovery.dialog_open = false;
            assert!(!prompt.respond("main", id + 1, Response::Withdrawn, Instant::now()));
            assert!(!prompt.respond("other", id, Response::Withdrawn, Instant::now()));
            assert!(!prompt.respond("main", id, quit(), Instant::now()));
            assert_eq!(prompt.recovery.next_step(), pending);
            assert!(prompt.recovery.schedule_retry());
        }
        cancel_window_quit(&recording).await;
        assert!(!state.close_dispatch().finish_and_take_queued_quit());
        assert!(!recording.read().await.starts_blocked_for_quit);
        let mut prompt = state.notices();
        assert!(prompt.respond("main", id, Response::Withdrawn, Instant::now()));
        assert!(!prompt.respond("main", id, Response::Withdrawn, Instant::now()));
        // A pending timer doesn't delay restoration. A failure can still retry.
        assert_eq!(prompt.recovery.next_step(), Some(RecoveryStep::Restore));
        assert!(!prompt.recovery.schedule_retry());
        prompt.recovery.retry_scheduled = false;
        assert!(prompt.recovery.schedule_retry());
        prompt.recovery.hidden = false;
        assert_eq!(prompt.recovery.next_step(), None);
    });
}

#[test]
fn missing_renderer_before_any_grant_needs_no_acknowledgement_to_restore() {
    let state = AppExitState::default();
    let outcome = tauri::async_runtime::block_on(ask_webview(&state, |_| false));
    assert_eq!(outcome, Outcome::Unavailable);
    let mut prompt = state.notices();
    assert_eq!(prompt.recovery.next_step(), None);
    prompt.recovery.hidden = true;
    assert_eq!(prompt.recovery.next_step(), Some(RecoveryStep::Restore));
}

#[test]
fn a_failed_withdrawal_after_presentation_is_retried_without_reopening_consent() {
    let state = AppExitState::default();
    let withdrawn = Cell::new(None);
    let outcome = tauri::async_runtime::block_on(ask_webview(&state, |event| {
        match event {
            NoticeEvent::Request { attempt_id } => {
                let mut prompt = state.notices();
                let now = Instant::now();
                assert!(prompt.respond("main", attempt_id, Response::Check, now));
                assert!(prompt.respond("main", attempt_id, Response::Presented, now));
                // Simulate renderer suspension after acknowledgement, before the next probe.
                assert!(prompt.next_probe(now + GRACE).is_none());
                true
            }
            NoticeEvent::Withdraw { attempt_id } => {
                withdrawn.set(Some(attempt_id));
                false
            }
            NoticeEvent::Probe { .. } => panic!("the attempt already expired"),
        }
    }));
    assert_eq!(outcome, Outcome::Unavailable);
    let id = withdrawn.get().unwrap();
    let mut prompt = state.notices();
    assert_eq!(
        prompt.recovery.next_step(),
        Some(RecoveryStep::Withdraw(id))
    );
    assert!(!prompt.respond("main", id, quit(), Instant::now()));
    assert!(prompt.respond("main", id, Response::Withdrawn, Instant::now()));
    assert_eq!(prompt.recovery.next_step(), None);
}
