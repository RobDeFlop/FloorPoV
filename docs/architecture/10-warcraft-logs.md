# 10. Warcraft Logs

Uploads read combat log files, not recording metadata. A [local log watch](06-combat-log.md)
can be running without a live report, and stopping capture is not the live upload stop
command. [WclUploadContext](../../src/contexts/WclUploadContext.tsx) queries live state and
subscribes to progress and completion [events](../../src-tauri/src/wcl_upload/events.rs).
[mod.rs](../../src-tauri/src/wcl_upload/mod.rs) connects Tauri commands to the services.

## Authentication and parser

The desktop registers one [WclAuthService](../../crates/floorpov-wcl/src/auth_service.rs)
from `floorpov-wcl`. The service serializes session changes with saved login access.
The [desktop adapter](../../src-tauri/src/wcl_upload/auth.rs) handles the OS keyring,
account matching and legacy migration. The service releases its lock before looking up
the client version or sending a login request.

Sign-out invalidates pending authentication and drops the session. Forget also clears
saved credentials. Generation checks prevent stale restores from replacing a newer
session and stale logins from saving credentials. See the service tests for both cases.

[WclSession](../../crates/floorpov-wcl/src/client.rs) manages cookies and sends login,
guild, parser and report requests.
[UploadError](../../crates/floorpov-wcl/src/error.rs) identifies HTTP 401 and 403 as
authentication failures. The desktop passes errors to the service for invalidation and
requests a session before starting an upload.

The [parser launcher](../../src-tauri/src/wcl_upload/parser.rs) starts a separate Node
process with permission restrictions. [Runtime lookup](../../src-tauri/src/wcl_upload/filesystem.rs)
checks bundled and local executable paths, not a user's PATH. It requires Node 24.2.0
or later for permission mode. The [runtime](../node-runtime-bundling.md) and
[harness](../../src-tauri/bin/parser-harness.cjs) ship with the app, but the harness
executes parser and game-data JavaScript fetched by `fetch_parser_assets` from remote
sources. A scan needs these assets even with a local input file. Check asset retrieval
and runtime startup before attributing a failure to the log format.

## Activity selection

The [scanner](../../crates/floorpov-wcl/src/scan.rs) and
[file uploader](../../crates/floorpov-wcl/src/upload.rs) split batches before raw activity
starts, after ends and at 100,000 lines. They flush remaining lines at EOF.
[ActivityScan](../../crates/floorpov-wcl/src/selection.rs) observes each line. It assigns
parser fights to the activity on the batch's first line and resets that association even
when the parser returns no fights.
An end marker alone belongs to the activity it closes. The scan reads only event names
and timestamps from [floorpov-combat-log](../../crates/floorpov-combat-log/src/lib.rs).
It does not advance the watcher's activity context or use its synthetic end triggers. See
`outdoor_zone_change_does_not_replace_the_raw_key_end`.

`floorpov-wcl` returns [activity groups](../../crates/floorpov-wcl/src/lib.rs) and a map from
activity IDs to fight keys. Dungeon bosses stay in their run. Raid repulls share a group
but have separate IDs. Upload uses the same `fight_selection_key` on newly parsed fights.

## File upload versus live report

File and live uploads share [ReportSegments](../../crates/floorpov-wcl/src/upload.rs).
It starts at segment 1 and sends the master table with the first segment and whenever
an actor, ability, tuple or pet ID changes. The library
[encodes each payload](../../crates/floorpov-wcl/src/payload.rs) as a ZIP containing
`log.txt`. The client uses the server's `nextSegmentId` or increments the submitted ID
if the response omits it. See `segment_number_uses_server_value_or_advances_once`.

- **File:** The [desktop](../../src-tauri/src/wcl_upload/core.rs) admits the worker, opens
  the file, prepares the restricted parser and delivers progress events.
  [ScanSessions](../../crates/floorpov-wcl/src/scan.rs) holds one running scan or published
  selection. Starting a scan replaces the previous selection. Cancellation checks run
  between lines, after parsing each batch and under the publication lock after worker join.
  Cancellation blocks a late result or clears a published scan. Dropping an unpublished
  scan releases its slot, including on worker failure. See the desktop tests
  `cancellation_during_the_final_batch_or_before_publication_allows_a_retry` and
  `a_panicked_scan_releases_its_slot`.

  The library checks the scan ID again after the desktop reads the file's canonical path,
  length and modification time in milliseconds. These values cannot prove file identity
  or detect every content change. A mismatch requires a fresh scan. Validation leaves
  the selection available. Upload resolves all selected IDs to fight keys before clearing
  that same selection under the lock. See the [replacement and selection tests](../../crates/floorpov-wcl/src/scan/tests.rs).

  `FileUpload::run` filters each batch by the selected fight keys. The first matching
  batch supplies the report time range. No match means no report. Cancellation checks
  run between lines, before creating the report, before sends and before termination.
  A failed send stops the upload without closing the report. Completion requires successful
  termination. See the [offline delivery tests](../../crates/floorpov-wcl/src/upload/tests.rs).
- **Live:** [PendingLiveUpload](../../src-tauri/src/wcl_upload/state.rs) reserves a slot
  before session restoration. Stop can invalidate a pending start. The desktop worker
  prepares the restricted parser. [DesktopLiveLog](../../src-tauri/src/wcl_upload/core.rs)
  starts at byte zero or after the last complete line, retries partial lines and drains
  complete lines before abandoning a rotated file's incomplete tail.
  [LiveUpload](../../crates/floorpov-wcl/src/live.rs) checks Stop before report creation
  and announces the report before sending segments. It polls up to 4,000 lines once per
  second and flushes at 100,000 lines or after five seconds with buffered input. If no
  encounter matches, it prefers fights without a challenge start, then all fights.
  Stop lets an in-flight send finish. The desktop fixes byte limits for the current and
  next log before the library drains complete lines in batches of up to 100,000. The
  library forces a final parser flush even with an empty buffer. It attempts termination
  once per open report, including on failure. If both delivery and termination fail, the
  desktop logs a warning without the secondary error details and reports the original error.

A successful `stop_wcl_live_upload` reply does not guarantee upload success. The worker
signals completion even after an error. Observe `wcl-live-upload-complete` or
`wcl-live-upload-error` for the outcome. A completed worker can also have no report URL.

`WclSession::request_with_retry` retries send errors, HTTP 429 and server errors with
one-, two- and four-second delays. Report creation and segment submissions can be retried.
A lost response does not establish whether the remote service accepted the request.

See the startup and overlapping Stop tests in `state.rs`, rotation and late-append tests
in `core.rs` and [offline live report tests](../../crates/floorpov-wcl/src/live/tests.rs).
They do not prove [remote deduplication or exit behavior](12-decisions.md).
Never include credentials, cookies or private report links in trial reports.
