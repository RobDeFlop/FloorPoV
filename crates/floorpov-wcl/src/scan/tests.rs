use super::*;
use crate::{fight_selection_key, BATCH_SIZE};
use serde_json::json;

const START: &str = "7/17/2026 18:16:18.128  ENCOUNTER_START,42,Queen,16,20,1";
const END: &str = "7/17/2026 18:16:21.128  ENCOUNTER_END,42,Queen,16,20,1";

fn fingerprint() -> LogFingerprint {
    LogFingerprint {
        canonical_path: "fixture.txt".into(),
        file_size_bytes: START.len() as u64,
        modified_at_ms: 123,
    }
}

fn fight(events: &str) -> ParserFight {
    serde_json::from_value(json!({"eventCount": 1, "eventsString": events})).unwrap()
}

fn publish(scans: &ScanSessions, events: &str) -> WclLogScanResponse {
    scans
        .begin()
        .unwrap()
        .read(
            "fixture.txt".into(),
            fingerprint(),
            START.as_bytes(),
            |lines| {
                assert_eq!(lines, [START]);
                Ok(vec![fight(events)])
            },
            |_| panic!("no progress at EOF"),
        )
        .unwrap()
        .publish()
        .unwrap()
}

#[test]
fn raw_starts_count_ends_and_eof_keep_batch_membership_and_byte_progress() {
    let prefix = format!(
        "preamble\r\n{START}\r\n{}",
        "damage\n".repeat(BATCH_SIZE - 1)
    );
    let complete = format!("{prefix}{END}\r\n");
    let log = format!("{complete}{START}");
    let mut progress = Vec::new();
    let mut lengths = Vec::new();
    let scan = read_scan_batches(
        log.as_bytes(),
        &AtomicBool::new(false),
        |lines| {
            lengths.push(lines.len());
            match lengths.len() {
                1 => {
                    assert_eq!(lines, ["preamble"]);
                    Ok(vec![])
                }
                2 => {
                    assert_eq!(lines[0], START);
                    Ok(vec![])
                }
                3 => {
                    assert_eq!(lines, [END]);
                    Ok(vec![fight("first")])
                }
                4 => {
                    assert_eq!(lines, [START]);
                    Ok(vec![fight("second")])
                }
                _ => panic!("unexpected batch"),
            }
        },
        |bytes| progress.push(bytes),
    )
    .unwrap();
    assert_eq!(lengths, [1, BATCH_SIZE, 1, 1]);
    assert_eq!(progress, [prefix.len() as u64, complete.len() as u64]);
    let (groups, keys) = scan.finish();
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].title, "Queen");
    assert_eq!(groups[0].activities[0].status, "kill");
    assert_eq!(groups[0].activities[1].status, "incomplete");
    assert_eq!(keys["activity-0"], [fight_selection_key(&fight("first"))]);
    assert_eq!(keys["activity-1"], [fight_selection_key(&fight("second"))]);
}

#[test]
fn a_new_start_flushes_the_previous_pull_before_opening_the_next_one() {
    let log = format!("{START}\n{START}");
    let mut pulls = ["first", "second"].into_iter();
    let scan = read_scan_batches(
        log.as_bytes(),
        &AtomicBool::new(false),
        |lines| {
            assert_eq!(lines, [START]);
            Ok(vec![fight(pulls.next().unwrap())])
        },
        |_| panic!("neither a start nor EOF reports progress"),
    )
    .unwrap();
    let (groups, keys) = scan.finish();
    assert_eq!(groups[0].activities.len(), 2);
    assert_eq!(groups[0].activities[0].status, "incomplete");
    assert_eq!(groups[0].activities[1].status, "incomplete");
    assert_eq!(keys["activity-0"], [fight_selection_key(&fight("first"))]);
    assert_eq!(keys["activity-1"], [fight_selection_key(&fight("second"))]);
}

#[test]
fn cancellation_stops_before_reading_the_next_line_and_releases_the_slot() {
    let scans = ScanSessions::default();
    let running = scans.begin().unwrap();
    assert!(scans.begin().is_err());
    let log = format!("{END}\n{START}");
    let mut reader = log.as_bytes();
    let result = running.read(
        "fixture.txt".into(),
        fingerprint(),
        &mut reader,
        |_| Ok(vec![]),
        |_| {
            scans.cancel().unwrap();
            assert!(scans.begin().is_err());
        },
    );
    assert!(matches!(result, Err(UploadError::Cancelled)));
    assert_eq!(reader, START.as_bytes());
    publish(&scans, "retry");
}

#[test]
fn failed_parser_and_empty_results_leave_no_selection_and_allow_retry() {
    let scans = ScanSessions::default();
    publish(&scans, "previous");
    for (result, message) in [
        (
            Err(UploadError::Message("parser failed".into())),
            "parser failed",
        ),
        (
            Ok(vec![]),
            "No fights or activities were detected in this combat log",
        ),
    ] {
        let mut result = Some(result);
        let error = scans
            .begin()
            .unwrap()
            .read(
                "fixture.txt".into(),
                fingerprint(),
                START.as_bytes(),
                |_| result.take().unwrap(),
                |_| {},
            )
            .err()
            .unwrap();
        assert_eq!(error.to_string(), message);
        assert!(matches!(*scans.lock().unwrap(), ScanState::Idle));
    }
    publish(&scans, "retry");
}

#[test]
fn only_successful_upload_resolution_consumes_the_selection() {
    let scans = ScanSessions::default();
    let response = publish(&scans, "first");
    let json = serde_json::to_value(&response).unwrap();
    assert_eq!(json["scanId"], response.scan_id);
    assert_eq!(json["fileName"], "fixture.txt");
    assert_eq!(json["fileSizeBytes"], START.len());
    assert_eq!(json["modifiedAtMs"], 123);
    assert_eq!(json["groups"][0]["activities"][0]["id"], "activity-0");
    let ids = ["activity-0".into(), "activity-0".into()];
    let resolve = |current, usage| {
        scans.selected_fight_keys(Some(&response.scan_id), &ids, || Ok(current), usage)
    };
    for changed in [
        LogFingerprint {
            canonical_path: "other.txt".into(),
            ..fingerprint()
        },
        LogFingerprint {
            file_size_bytes: 0,
            ..fingerprint()
        },
        LogFingerprint {
            modified_at_ms: 124,
            ..fingerprint()
        },
    ] {
        assert!(resolve(changed, SelectionUse::Upload).is_err());
    }
    assert!(scans
        .selected_fight_keys(
            Some(&response.scan_id),
            &["activity-0".into(), "missing".into()],
            || Ok(fingerprint()),
            SelectionUse::Upload
        )
        .is_err());
    let expected = HashSet::from([fight_selection_key(&fight("first"))]);
    assert_eq!(
        resolve(fingerprint(), SelectionUse::Validate).unwrap(),
        expected
    );
    assert_eq!(
        resolve(fingerprint(), SelectionUse::Upload).unwrap(),
        expected
    );
    assert!(resolve(fingerprint(), SelectionUse::Upload).is_err());
}

#[test]
fn replacement_during_file_recheck_cannot_be_consumed_by_the_old_request() {
    let scans = ScanSessions::default();
    let old = publish(&scans, "old");
    let ids = ["activity-0".into()];
    let mut replacement = None;
    let result = scans.selected_fight_keys(
        Some(&old.scan_id),
        &ids,
        || {
            replacement = Some(publish(&scans, "new"));
            Ok(fingerprint())
        },
        SelectionUse::Upload,
    );
    assert_eq!(
        result.unwrap_err(),
        "The combat-log scan does not match this upload. Scan the file again."
    );
    let current = replacement.unwrap();
    assert_ne!(old.scan_id, current.scan_id);
    assert_eq!(
        scans
            .selected_fight_keys(
                Some(&current.scan_id),
                &ids,
                || Ok(fingerprint()),
                SelectionUse::Upload
            )
            .unwrap(),
        HashSet::from([fight_selection_key(&fight("new"))])
    );
}
