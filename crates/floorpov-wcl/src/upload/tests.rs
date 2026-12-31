use super::*;
use crate::ParserFight;
use serde_json::json;
use std::cell::RefCell;
use std::io::{Cursor, Read};

const START: &str = "7/17/2026 18:16:18.128  ENCOUNTER_START,42,Queen,16,20,1";
const END: &str = "7/17/2026 18:16:19.128  ENCOUNTER_END,42,Queen,16,20,1";

fn selected() -> ParserFight {
    serde_json::from_value(json!({"eventCount": 2, "eventsString": "selected"})).unwrap()
}

#[derive(Default)]
struct Parser {
    batches: Vec<Vec<String>>,
    cleared: usize,
    masters: usize,
}

impl UploadParser for Parser {
    fn parse_lines(&mut self, lines: &[String], region: u8) -> Result<(), UploadError> {
        assert_eq!(region, 2);
        self.batches.push(lines.to_vec());
        Ok(())
    }

    fn collect_fights(&mut self, push: bool) -> Result<CollectFightsResponse, UploadError> {
        assert!(push);
        let mut fights = vec![serde_json::from_value(
            json!({"eventCount": 5, "eventsString": "skipped"}),
        )?];
        if self.batches.last().unwrap()[0] != "skip" {
            fights.push(selected());
        }
        let start_time = self.batches.len() as i64 * 10;
        Ok(CollectFightsResponse {
            ok: true,
            error: None,
            log_version: 1,
            game_version: 2,
            mythic: 1,
            start_time,
            end_time: start_time + 5,
            fights,
        })
    }

    fn collect_master_info(&mut self) -> Result<CollectMasterInfoResponse, UploadError> {
        self.masters += 1;
        Ok(serde_json::from_value(json!({"ok": true,
            "lastAssignedActorID": 1, "actorsString": "",
            "lastAssignedAbilityID": 1, "abilitiesString": "",
            "lastAssignedTupleID": 1, "tuplesString": "",
            "lastAssignedPetID": if self.masters < 3 { 1 } else { 2 }, "petsString": ""
        }))?)
    }

    fn clear_fights(&mut self) -> Result<(), UploadError> {
        self.cleared += 1;
        Ok(())
    }
}

#[derive(Default)]
struct Server {
    trace: RefCell<Vec<String>>,
    fail_at: &'static str,
    cancel_at: &'static str,
    cancelled: AtomicBool,
}

impl Server {
    fn record(&self, action: &str) -> Result<(), UploadError> {
        self.trace.borrow_mut().push(action.to_owned());
        if action == self.cancel_at {
            self.cancelled.store(true, Ordering::SeqCst);
        }
        if action == self.fail_at {
            return Err(UploadError::Message(action.to_owned()));
        }
        Ok(())
    }

    fn upload(&self, input: &str, parser: &mut Parser) -> Result<String, UploadError> {
        FileUpload {
            file_name: "fixture.txt".into(),
            parser_version: 7,
            region: 2,
            visibility: 1,
            guild_id: Some(5),
            description: "fixture".into(),
            total_lines: input.lines().count() as u64,
            selected_fight_keys: HashSet::from([fight_selection_key(&selected())]),
            cancel_flag: &self.cancelled,
        }
        .run(input.as_bytes(), self, parser, |step, message, percent| {
            self.record(&format!("{step}:{percent}:{message}")).unwrap();
        })
    }
}

impl ReportTransport for Server {
    fn create_report(&self, request: &CreateReportRequest) -> Result<String, UploadError> {
        assert_eq!(
            (request.region, request.visibility, request.guild_id),
            (2, 1, Some(5))
        );
        assert_eq!(
            (
                request.file_name.as_str(),
                request.description.as_str(),
                request.parser_version
            ),
            ("fixture.txt", "fixture", 7)
        );
        self.record(&format!(
            "create {}-{}",
            request.start_time, request.end_time
        ))?;
        Ok("code".into())
    }
    fn set_master_table(&self, code: &str, id: u64, _: Vec<u8>) -> Result<(), UploadError> {
        assert_eq!(code, "code");
        self.record(&format!("master {id}"))
    }
    fn add_segment(&self, request: AddSegmentRequest) -> Result<u64, UploadError> {
        assert_eq!(request.report_code, "code");
        assert!(!request.is_live_log);
        assert_eq!(request.mythic, 1);
        let mut zip = zip::ZipArchive::new(Cursor::new(request.zip_bytes))?;
        let mut text = String::new();
        zip.by_name("log.txt")?.read_to_string(&mut text)?;
        assert_eq!(text, "1|2\n2\nselected");
        self.record(&format!("segment {}", request.segment_id))?;
        Ok(request.segment_id + 4)
    }
    fn terminate_report(&self, code: &str) -> Result<(), UploadError> {
        assert_eq!(code, "code");
        self.record("terminate")
    }
}

#[test]
fn first_selected_batch_opens_report_and_only_changed_masters_follow_server_ids() {
    let mut parser = Parser::default();
    let server = Server::default();
    let input = format!("skip\r\n{START}\n{END}\n{END}\ntail");
    assert_eq!(server.upload(&input, &mut parser).unwrap(), "code");
    assert_eq!(
        parser.batches,
        [vec!["skip"], vec![START, END], vec![END], vec!["tail"]]
    );
    assert_eq!((parser.cleared, parser.masters), (4, 3));
    assert_eq!(
        *server.trace.borrow(),
        [
            "parse:20:Batch 1/1: no fights found yet",
            "report:21:Creating WarcraftLogs report...",
            "create 20-25",
            "report:22:Created report code",
            "master:23:Uploading master table for segment 1...",
            "segment:24:Uploading segment 1...",
            "master 1",
            "segment 1",
            "upload:24:Batch 2/1: uploaded 2 events",
            "upload:63:Processed 3/5 lines",
            "master:23:Master table unchanged for segment 5",
            "segment:24:Uploading segment 5...",
            "segment 5",
            "upload:24:Batch 3/1: uploaded 2 events",
            "upload:79:Processed 4/5 lines",
            "master:23:Uploading master table for segment 9...",
            "segment:24:Uploading segment 9...",
            "master 9",
            "segment 9",
            "upload:24:Batch 4/1: uploaded 2 events",
            "finalize:98:Finalizing WarcraftLogs report...",
            "terminate",
            "done:100:Upload complete",
        ]
    );
}

#[test]
fn unmatched_fights_are_cleared_without_creating_a_report() {
    let mut parser = Parser::default();
    let server = Server::default();
    assert_eq!(
        server.upload("skip", &mut parser).unwrap_err().to_string(),
        "No fights found in combat log. Nothing was uploaded."
    );
    assert_eq!((parser.cleared, parser.masters), (1, 0));
    assert_eq!(
        *server.trace.borrow(),
        ["parse:20:Batch 1/1: no fights found yet"]
    );
}

#[test]
fn cancellation_stops_before_master_segment_or_termination() {
    for (cancel_at, last) in [
        (
            "segment:24:Uploading segment 1...",
            "segment:24:Uploading segment 1...",
        ),
        ("master 1", "master 1"),
        ("segment 1", "upload:24:Batch 1/1: uploaded 2 events"),
    ] {
        let server = Server {
            cancel_at,
            ..Server::default()
        };
        assert!(matches!(
            server.upload("tail", &mut Parser::default()),
            Err(UploadError::Cancelled)
        ));
        assert_eq!(server.trace.borrow().last().unwrap(), last);
    }
}

#[test]
fn failures_stop_delivery_without_reporting_success() {
    for fail_at in ["create 10-15", "master 1", "segment 1", "terminate"] {
        let server = Server {
            fail_at,
            ..Server::default()
        };
        let mut parser = Parser::default();
        assert_eq!(
            server.upload("tail", &mut parser).unwrap_err().to_string(),
            fail_at
        );
        assert_eq!(server.trace.borrow().last().unwrap(), fail_at);
        assert_eq!(parser.cleared, usize::from(fail_at == "terminate"));
    }
}

#[test]
fn live_delivery_reuses_master_and_segment_state_without_file_cancellation() {
    let mut parser = Parser::default();
    let server = Server {
        cancel_at: "master 1",
        ..Server::default()
    };
    let mut segments = ReportSegments::new("code".into());
    for _ in 0..2 {
        parser.parse_lines(&["fixture".into()], 2).unwrap();
        let mut fights = parser.collect_fights(true).unwrap();
        fights.fights.remove(0);
        assert_eq!(
            segments.send_live(&server, &mut parser, &fights).unwrap(),
            2
        );
    }
    assert_eq!(parser.cleared, 2);
    assert_eq!(
        *server.trace.borrow(),
        ["master 1", "segment 1", "segment 5"]
    );
}
