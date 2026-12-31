use super::*;
use crate::{AddSegmentRequest, CollectFightsResponse, CollectMasterInfoResponse};
use serde_json::json;
use std::cell::RefCell;
use std::io::{Cursor, Read};

struct Log(usize);

impl LiveLog for Log {
    fn poll(&mut self, lines: &mut Vec<String>) -> Result<bool, UploadError> {
        assert!(lines.is_empty());
        lines.push("poll".into());
        Ok(true)
    }

    fn snapshot(self) -> Result<impl Iterator<Item = Result<String, UploadError>>, UploadError> {
        Ok((0..self.0).map(|_| Ok("snapshot".into())))
    }
}

#[derive(Default)]
struct Parser {
    batches: Vec<usize>,
    pushes: Vec<bool>,
    cleared: usize,
    events: Vec<&'static str>,
}

impl UploadParser for Parser {
    fn parse_lines(&mut self, lines: &[String], region: u8) -> Result<(), UploadError> {
        assert_eq!(region, 2);
        self.batches.push(lines.len());
        Ok(())
    }
    fn collect_fights(&mut self, push: bool) -> Result<CollectFightsResponse, UploadError> {
        self.pushes.push(push);
        let fights: Vec<_> = self
            .events
            .iter()
            .map(|event| json!({"eventCount": 1, "eventsString": event}))
            .collect();
        Ok(serde_json::from_value(json!({
            "ok": true, "logVersion": 1, "gameVersion": 2, "mythic": true,
            "startTime": 10, "endTime": 15, "fights": fights
        }))?)
    }
    fn collect_master_info(&mut self) -> Result<CollectMasterInfoResponse, UploadError> {
        Ok(serde_json::from_value(json!({
            "ok": true,
            "lastAssignedActorID": 1, "actorsString": "",
            "lastAssignedAbilityID": 1, "abilitiesString": "",
            "lastAssignedTupleID": 1, "tuplesString": "",
            "lastAssignedPetID": 1, "petsString": ""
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
    stop: AtomicBool,
    fail_send: bool,
    fail_close: bool,
}

impl Server {
    fn upload(
        &self,
        log: Log,
        parser: &mut Parser,
    ) -> Result<Option<(String, String)>, UploadError> {
        LiveUpload {
            file_name: "fixture.txt".into(),
            parser_version: 7,
            region: 2,
            visibility: 1,
            guild_id: Some(5),
            description: "fixture".into(),
            include_existing_contents: false,
            stop_requested: &self.stop,
        }
        .run(log, self, parser, |event| match event {
            LiveEvent::ReportCreated { url, code } => {
                assert_eq!(url, "https://www.warcraftlogs.com/reports/code");
                assert_eq!(code, "code");
                self.trace.borrow_mut().push("created".into());
                self.stop.store(true, Ordering::SeqCst);
            }
            LiveEvent::CloseFailedAfterUploadError => {
                self.trace.borrow_mut().push("warning".into())
            }
            LiveEvent::Progress { .. } => {}
        })
    }
}

impl ReportTransport for Server {
    fn create_report(&self, request: &CreateReportRequest) -> Result<String, UploadError> {
        assert_eq!(request.end_time, request.start_time + 1);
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
        self.trace.borrow_mut().push("create".into());
        Ok("code".into())
    }
    fn set_master_table(&self, code: &str, id: u64, _: Vec<u8>) -> Result<(), UploadError> {
        assert_eq!((code, id), ("code", 1));
        self.trace.borrow_mut().push("master".into());
        self.stop.store(true, Ordering::SeqCst);
        Ok(())
    }
    fn add_segment(&self, request: AddSegmentRequest) -> Result<u64, UploadError> {
        assert_eq!(request.report_code, "code");
        assert!(!request.is_live_log);
        assert_eq!(request.mythic, 1);
        let mut zip = zip::ZipArchive::new(Cursor::new(request.zip_bytes))?;
        let mut text = String::new();
        zip.by_name("log.txt")?.read_to_string(&mut text)?;
        self.trace
            .borrow_mut()
            .push(format!("{}:{text}", request.segment_id));
        if self.fail_send {
            return Err(UploadError::Message("send failed".into()));
        }
        Ok(request.segment_id + 4)
    }
    fn terminate_report(&self, code: &str) -> Result<(), UploadError> {
        assert_eq!(code, "code");
        self.trace.borrow_mut().push("terminate".into());
        if self.fail_close {
            return Err(UploadError::Message("close failed".into()));
        }
        Ok(())
    }
}

#[test]
fn stop_before_creation_does_not_open_or_close_a_report() {
    let server = Server::default();
    server.stop.store(true, Ordering::SeqCst);
    assert!(server
        .upload(Log(1), &mut Parser::default())
        .unwrap()
        .is_none());
    assert!(server.trace.borrow().is_empty());
}

#[test]
fn live_stop_sends_the_final_batch_before_closing_the_report() {
    let server = Server::default();
    let mut parser = Parser {
        events: vec!["other", "ENCOUNTER_START"],
        ..Parser::default()
    };
    assert_eq!(
        server
            .upload(Log(BATCH_SIZE), &mut parser)
            .unwrap()
            .unwrap()
            .1,
        "code"
    );
    assert_eq!(parser.batches, [BATCH_SIZE]);
    assert_eq!(parser.pushes, [false, true]);
    assert_eq!(parser.cleared, 2);
    assert_eq!(
        *server.trace.borrow(),
        [
            "create",
            "created",
            "master",
            "1:1|2\n1\nENCOUNTER_START",
            "5:1|2\n1\nENCOUNTER_START",
            "terminate"
        ]
    );
}

#[test]
fn live_stop_while_sending_finishes_that_send_then_finalizes() {
    let server = Server::default();
    let mut parser = Parser {
        events: vec!["CHALLENGE_MODE_START", "other"],
        ..Parser::default()
    };
    LiveReport {
        session: &server,
        parser: &mut parser,
        region: 2,
        segments: ReportSegments::new("code".into()),
        last_flush_at: Instant::now() - FLUSH_INTERVAL,
        total_uploaded_lines: 0,
        progress: &mut |_, _| {},
    }
    .follow(Log(BATCH_SIZE + 1), &server.stop, false)
    .unwrap();
    assert_eq!(parser.batches, [1, BATCH_SIZE, 1]);
    assert_eq!(parser.pushes, [false, false, true]);
    assert_eq!(
        *server.trace.borrow(),
        [
            "master",
            "1:1|2\n1\nother",
            "5:1|2\n1\nother",
            "9:1|2\n1\nother"
        ]
    );
}

#[test]
fn live_final_send_failure_still_attempts_to_close_the_report() {
    for (fail_send, fail_close, error) in [
        (true, false, "send failed"),
        (true, true, "send failed"),
        (false, true, "close failed"),
    ] {
        let server = Server {
            fail_send,
            fail_close,
            ..Server::default()
        };
        let mut parser = Parser {
            events: vec!["CHALLENGE_MODE_START"],
            ..Parser::default()
        };
        assert_eq!(
            server.upload(Log(1), &mut parser).unwrap_err().to_string(),
            error
        );
        let mut expected = vec![
            "create",
            "created",
            "master",
            "1:1|2\n1\nCHALLENGE_MODE_START",
            "terminate",
        ];
        if fail_send && fail_close {
            expected.push("warning");
        }
        assert_eq!(*server.trace.borrow(), expected);
    }
}

#[test]
fn no_lines_or_pending_fights_still_forces_collection_and_closure() {
    let server = Server::default();
    let mut parser = Parser::default();
    assert!(server.upload(Log(0), &mut parser).unwrap().is_some());
    assert!(parser.batches.is_empty());
    assert_eq!(parser.pushes, [true]);
    assert_eq!(parser.cleared, 1);
    assert_eq!(*server.trace.borrow(), ["create", "created", "terminate"]);
}
