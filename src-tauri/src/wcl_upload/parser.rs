use std::collections::VecDeque;
use std::ffi::OsStr;
use std::io::{self, BufRead, BufReader, BufWriter, Read, Write};
use std::path::Path;
use std::process::{Child, ChildStderr, ChildStdin, ChildStdout, Stdio};
use std::sync::{mpsc, Arc, Mutex, PoisonError};
use std::thread;
use std::time::Duration;

use serde_json::json;

use crate::wcl_upload::error::UploadError;
use crate::wcl_upload::filesystem::node_runtime_command;
use crate::wcl_upload::types::{
    CollectFightsResponse, CollectMasterInfoResponse, ParseLinesResponse,
};

const STDERR_TAIL_BYTES: usize = 8 * 1024;
const STDERR_DRAIN_TIMEOUT: Duration = Duration::from_millis(100);

struct ParserStderr {
    tail: Arc<Mutex<VecDeque<u8>>>,
    finished: mpsc::Receiver<()>,
}

impl ParserStderr {
    fn start(mut stderr: ChildStderr) -> io::Result<Self> {
        let tail = Arc::new(Mutex::new(VecDeque::with_capacity(STDERR_TAIL_BYTES)));
        let drain_tail = Arc::clone(&tail);
        let (finished_tx, finished) = mpsc::channel();
        thread::Builder::new()
            .name("wcl-parser-stderr".to_string())
            .spawn(move || {
                let mut chunk = [0; 4096];
                loop {
                    match stderr.read(&mut chunk) {
                        Ok(0) => break,
                        Ok(size) => {
                            let mut tail =
                                drain_tail.lock().unwrap_or_else(PoisonError::into_inner);
                            let overflow = (tail.len() + size).saturating_sub(STDERR_TAIL_BYTES);
                            tail.drain(..overflow);
                            tail.extend(&chunk[..size]);
                        }
                        Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                        Err(error) => {
                            tracing::warn!(%error, "Failed to drain WarcraftLogs parser stderr");
                            break;
                        }
                    }
                }
                drop(finished_tx);
            })?;
        Ok(Self { tail, finished })
    }

    fn crash_tail(&self) -> String {
        // Give the reader time to catch up without waiting indefinitely for pipe EOF.
        let _ = self.finished.recv_timeout(STDERR_DRAIN_TIMEOUT);
        let mut tail = self.tail.lock().unwrap_or_else(PoisonError::into_inner);
        String::from_utf8_lossy(tail.make_contiguous())
            .trim()
            .to_string()
    }
}

pub(crate) struct ParserBridge {
    child: Child,
    stdin: BufWriter<ChildStdin>,
    stdout: BufReader<ChildStdout>,
    stderr: ParserStderr,
}

impl ParserBridge {
    pub(crate) fn new(
        node_binary_path: &Path,
        parser_harness_path: &Path,
        gamedata_code: &str,
        parser_code: &str,
    ) -> Result<Self, UploadError> {
        if !node_binary_path.is_file() {
            return Err(UploadError::Message(format!(
                "Bundled Node runtime was not found at {}",
                node_binary_path.display()
            )));
        }

        if !parser_harness_path.is_file() {
            return Err(UploadError::Message(format!(
                "Parser harness path is not a file: {}",
                parser_harness_path.display()
            )));
        }

        let harness_parent = parser_harness_path.parent().ok_or_else(|| {
            UploadError::Message(format!(
                "Parser harness has no parent directory: {}",
                parser_harness_path.display()
            ))
        })?;
        let harness_file_name = parser_harness_path
            .file_name()
            .and_then(OsStr::to_str)
            .ok_or_else(|| {
                UploadError::Message(format!(
                    "Parser harness filename could not be resolved: {}",
                    parser_harness_path.display()
                ))
            })?;

        let mut command = node_runtime_command(node_binary_path);
        command.current_dir(harness_parent);
        // Node implicitly permits reading the entrypoint. Assets and log lines arrive on stdin.
        command.arg("--permission");
        command.arg(harness_file_name);
        command.stdin(Stdio::piped());
        command.stdout(Stdio::piped());
        command.stderr(Stdio::piped());

        let mut child = command.spawn().map_err(|error| {
            UploadError::Message(format!(
                "Could not launch Node.js parser harness '{}'. Ensure bundled Node runtime is available. Details: {error}",
                parser_harness_path.display(),
            ))
        })?;

        let (Some(stdin), Some(stdout), Some(stderr)) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take())
        else {
            terminate_parser(&mut child);
            return Err(UploadError::Message(
                "Failed to open parser pipes".to_string(),
            ));
        };
        let stderr = ParserStderr::start(stderr).map_err(|error| {
            terminate_parser(&mut child);
            UploadError::Message(format!("Failed to start parser stderr reader: {error}"))
        })?;

        let mut bridge = Self {
            child,
            stdin: BufWriter::new(stdin),
            stdout: BufReader::new(stdout),
            stderr,
        };

        bridge.send_json_line(&json!({
            "gamedataCode": gamedata_code,
            "parserCode": parser_code,
        }))?;

        let ready_payload = bridge.read_json_line()?;
        let is_ready = ready_payload
            .get("ready")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        if !is_ready {
            let message = ready_payload
                .get("error")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("Parser did not signal readiness");
            return Err(UploadError::Message(format!(
                "Failed to initialize WarcraftLogs parser harness: {message}"
            )));
        }

        Ok(bridge)
    }

    pub(crate) fn clear_state(&mut self) -> Result<(), UploadError> {
        self.send_action_and_expect_ok(json!({ "action": "clear-state" }))
    }

    pub(crate) fn set_start_date(&mut self, start_date: &str) -> Result<(), UploadError> {
        self.send_action_and_expect_ok(json!({
            "action": "set-start-date",
            "startDate": start_date,
        }))
    }

    pub(crate) fn parse_lines(
        &mut self,
        lines: &[String],
        selected_region: u8,
    ) -> Result<(), UploadError> {
        let payload = self.send_action(json!({
            "action": "parse-lines",
            "lines": lines,
            "selectedRegion": selected_region,
        }))?;
        let parsed = serde_json::from_value::<ParseLinesResponse>(payload)?;

        if parsed.ok {
            Ok(())
        } else {
            Err(UploadError::Message(format!(
                "Parser failed to parse lines: {}",
                parsed
                    .error
                    .unwrap_or_else(|| "Unknown parser error".to_string())
            )))
        }
    }

    pub(crate) fn collect_fights(
        &mut self,
        push_fight_if_needed: bool,
    ) -> Result<CollectFightsResponse, UploadError> {
        let payload = self.send_action(json!({
            "action": "collect-fights",
            "pushFightIfNeeded": push_fight_if_needed,
            "scanningOnly": false,
        }))?;
        let parsed = serde_json::from_value::<CollectFightsResponse>(payload)?;

        if parsed.ok {
            Ok(parsed)
        } else {
            Err(UploadError::Message(format!(
                "Parser failed to collect fights: {}",
                parsed
                    .error
                    .unwrap_or_else(|| "Unknown parser error".to_string())
            )))
        }
    }

    pub(crate) fn collect_master_info(&mut self) -> Result<CollectMasterInfoResponse, UploadError> {
        let payload = self.send_action(json!({ "action": "collect-master-info" }))?;
        let parsed = serde_json::from_value::<CollectMasterInfoResponse>(payload)?;

        if parsed.ok {
            Ok(parsed)
        } else {
            Err(UploadError::Message(format!(
                "Parser failed to collect master info: {}",
                parsed
                    .error
                    .unwrap_or_else(|| "Unknown parser error".to_string())
            )))
        }
    }

    pub(crate) fn clear_fights(&mut self) -> Result<(), UploadError> {
        self.send_action_and_expect_ok(json!({ "action": "clear-fights" }))
    }

    fn send_action(
        &mut self,
        payload: serde_json::Value,
    ) -> Result<serde_json::Value, UploadError> {
        self.send_json_line(&payload)?;
        self.read_json_line()
    }

    fn send_action_and_expect_ok(&mut self, payload: serde_json::Value) -> Result<(), UploadError> {
        let response = self.send_action(payload)?;
        let is_ok = response
            .get("ok")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);

        if is_ok {
            Ok(())
        } else {
            let message = response
                .get("error")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("Unknown parser bridge error")
                .to_string();
            Err(UploadError::Message(message))
        }
    }

    fn send_json_line(&mut self, payload: &serde_json::Value) -> Result<(), UploadError> {
        let encoded = serde_json::to_string(payload)?;
        if let Err(error) = self.stdin.write_all(encoded.as_bytes()) {
            return Err(self.map_stdin_write_error(error));
        }
        if let Err(error) = self.stdin.write_all(b"\n") {
            return Err(self.map_stdin_write_error(error));
        }
        if let Err(error) = self.stdin.flush() {
            return Err(self.map_stdin_write_error(error));
        }
        Ok(())
    }

    fn map_stdin_write_error(&mut self, error: io::Error) -> UploadError {
        if error.kind() != io::ErrorKind::BrokenPipe {
            return UploadError::Io(error);
        }
        self.unexpected_exit()
    }

    fn unexpected_exit(&mut self) -> UploadError {
        let stderr_tail = self.stderr.crash_tail();
        let mut message = "Parser process exited unexpectedly".to_string();
        match self.child.try_wait() {
            Ok(Some(status)) => message.push_str(&format!(" ({status})")),
            Ok(None) => {}
            Err(error) => tracing::warn!(%error, "Failed to get WarcraftLogs parser exit status"),
        }
        message.push('.');
        if !stderr_tail.is_empty() {
            message.push_str(" Recent stderr: ");
            message.push_str(&stderr_tail);
        }
        UploadError::Message(message)
    }

    fn read_json_line(&mut self) -> Result<serde_json::Value, UploadError> {
        let mut line = Vec::new();
        self.stdout.read_until(b'\n', &mut line)?;
        if !line.ends_with(b"\n") {
            return Err(self.unexpected_exit());
        }

        serde_json::from_slice(&line).map_err(|error| {
            UploadError::Message(format!("Failed to parse parser response JSON: {error}"))
        })
    }
}

fn terminate_parser(child: &mut Child) {
    if let Err(error) = child.kill() {
        tracing::warn!(%error, "Failed to stop WarcraftLogs parser");
        return;
    }
    if let Err(error) = child.wait() {
        tracing::warn!(%error, "Failed to reap WarcraftLogs parser");
    }
}

impl Drop for ParserBridge {
    fn drop(&mut self) {
        terminate_parser(&mut self.child);
    }
}

#[cfg(all(test, target_os = "windows"))]
mod tests {
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;
    use crate::wcl_upload::constants::{
        NODE_RESOURCE_PATH_WINDOWS_X64, PARSER_HARNESS_RESOURCE_PATH,
    };
    use crate::wcl_upload::filesystem::check_node_runtime;

    #[test]
    #[ignore = "requires the bundled Windows Node runtime (bun run prepare:node-runtime)"]
    fn parser_bridge_limits_node_apis_and_keeps_scan_upload_and_live_commands() {
        let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
        let node = manifest_dir
            .join(NODE_RESOURCE_PATH_WINDOWS_X64)
            .canonicalize()
            .expect("resolve bundled Node runtime");
        let harness = manifest_dir
            .join(PARSER_HARNESS_RESOURCE_PATH)
            .canonicalize()
            .expect("resolve parser harness");
        check_node_runtime(&node).expect("check bundled Node version");

        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("time since epoch")
            .as_nanos();
        let write_probe = std::env::temp_dir().join(format!("floorpov-parser-write-{timestamp}"));
        let gamedata = format!(
            "const writeProbe = {}; const fixtureZone = 'Fixture zone';",
            json!(write_probe)
        );
        let bridge = ParserBridge::new(
            &node,
            &harness,
            &gamedata,
            r#"
                const fs = process.getBuiltinModule("node:fs");
                const { spawnSync } = process.getBuiltinModule("node:child_process");
                function expectDenied(operation) {
                    try { operation(); }
                    catch (error) {
                        if (error.code === "ERR_ACCESS_DENIED") return;
                        throw error;
                    }
                    throw new Error("Expected permission check to deny the operation");
                }
                fs.readFileSync(process.argv[1]);
                expectDenied(() => fs.readFileSync("README.md"));
                expectDenied(() => fs.readFileSync("../Cargo.toml"));
                expectDenied(() => fs.writeFileSync(writeProbe, "fixture"));
                expectDenied(() => spawnSync(process.execPath, ["--version"]));

                let parsedLineCount, logFights, scannedRaids, logStartDate, logCurrDate;
                const logVersion = 20, gameVersion = 1, mythic = false, startTime = 100, endTime = 200;
                function clearParserState() { logFights = { fights: [] }; }
                function parseLogLine(line) {
                    logFights.fights.push({ eventCount: 1, eventsString: line, zoneName: fixtureZone });
                }
                function pushLogFight() {}
                const lastAssignedActorID = 1, actorsString = "fixture actor";
                const lastAssignedAbilityID = 0, abilitiesString = "";
                const lastAssignedTupleID = 0, tuplesString = "";
                const lastAssignedPetID = 0, petsString = "";
                function buildActorsString() {}
                function buildPetsString() {}
            "#,
        );
        if write_probe.exists() {
            fs::remove_file(write_probe).expect("clean up write probe");
            panic!("parser was able to create a file");
        }
        let mut bridge = bridge.expect("initialize parser with only the harness readable");
        bridge.clear_state().expect("clear parser state");
        bridge.set_start_date("2026-01-01").expect("set log date");

        // Scan, upload and live flush share these commands. Live also pushes the final fight.
        for (line, push_fight) in [
            ("scan", true),
            ("upload", true),
            ("live", false),
            ("finish", true),
        ] {
            bridge
                .parse_lines(&[line.to_string()], 2)
                .expect("parse fixture line");
            let response = bridge.collect_fights(push_fight).expect("collect fights");
            assert_eq!(response.fights.len(), 1);
            assert_eq!(response.fights[0].events_string, line);
            assert_eq!(
                response.fights[0].zone_name.as_deref(),
                Some("Fixture zone")
            );
            if line != "scan" {
                let master_info = bridge.collect_master_info().expect("collect master info");
                assert_eq!(master_info.actors_string, "fixture actor");
            }
            bridge.clear_fights().expect("clear collected fights");
        }
    }

    fn fixture_parser(parser_code: &str) -> ParserBridge {
        let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
        ParserBridge::new(
            &manifest_dir.join(NODE_RESOURCE_PATH_WINDOWS_X64),
            &manifest_dir.join(PARSER_HARNESS_RESOURCE_PATH),
            "",
            parser_code,
        )
        .expect("start fixture parser")
    }

    #[test]
    #[ignore = "requires the bundled Windows Node runtime (bun run prepare:node-runtime)"]
    fn parser_bridge_reports_the_crash_tail_on_partial_stdout() {
        let mut bridge = fixture_parser(
            r#"
                let parsedLineCount = 0;
                function parseLogLine() {
                    window.setErrorText("fixture parser crashed mid-response");
                    process.stdout.write('{"ok":');
                    process.exit(1);
                }
            "#,
        );
        let error = bridge
            .parse_lines(&["fixture line".to_string()], 2)
            .expect_err("parser exited mid-response")
            .to_string();
        assert!(
            error.contains("fixture parser crashed mid-response"),
            "{error}"
        );
    }

    #[test]
    #[ignore = "requires the bundled Windows Node runtime (bun run prepare:node-runtime)"]
    fn parser_bridge_drains_warnings_and_reports_the_crash_tail() {
        let mut bridge = fixture_parser(
            r#"
                let parsedLineCount = 0;
                function parseLogLine(line) {
                    if (line === "crash") {
                        window.setErrorText("fixture parser crashed");
                        process.exit(1);
                    }
                    window.setWarningText(line);
                }
            "#,
        );

        let mut lines = vec!["x".repeat(4096); 512];
        lines[0] = "old warning".to_string();
        bridge.parse_lines(&lines, 2).expect("parse noisy batch");
        bridge.parse_lines(&lines, 2).expect("parse another batch");

        let error = bridge
            .parse_lines(&["crash".to_string()], 2)
            .expect_err("parser exited")
            .to_string();
        assert!(error.contains("fixture parser crashed"), "{error}");
        assert!(!error.contains("old warning"));
        assert!(error.len() < 9 * 1024, "crash diagnostic exceeded 9 KiB");
    }
}
