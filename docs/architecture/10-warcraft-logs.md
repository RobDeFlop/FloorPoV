# 10. Warcraft Logs

Uploads read combat log files, not recording metadata. A [local log watch](06-combat-log.md)
can be running without a live report, and stopping capture is not the live upload stop
command. [WclUploadContext](../../src/contexts/WclUploadContext.tsx) queries live state and
subscribes to progress and completion [events](../../src-tauri/src/wcl_upload/events.rs).
[mod.rs](../../src-tauri/src/wcl_upload/mod.rs) connects Tauri commands to the services.

## Authentication and parser

[auth.rs](../../src-tauri/src/wcl_upload/auth.rs) uses the OS keyring for saved logins.
[WclAuthService](../../src-tauri/src/wcl_upload/auth_service.rs) separates a current
session from saved credentials. Sign-out invalidates pending authentication and drops
the session. Forget also clears saved credentials. Generation checks prevent stale
restores from overwriting newer login decisions. Check the stale-login tests here when
changing the order of UI actions.

The [parser launcher](../../src-tauri/src/wcl_upload/parser.rs) starts a separate Node
process with permission restrictions. [Runtime lookup](../../src-tauri/src/wcl_upload/filesystem.rs)
checks bundled and local executable paths, not a user's PATH. It requires Node 24.2.0
or later for permission mode. The [runtime](../node-runtime-bundling.md) and
[harness](../../src-tauri/bin/parser-harness.cjs) ship with the app, but the harness
executes parser and game-data JavaScript fetched by `fetch_parser_assets` from remote
sources. A scan needs these assets even with a local input file. Check asset retrieval
and runtime startup before attributing a failure to the log format.

[Activity selection](../../src-tauri/src/wcl_upload/selection.rs) reads raw event names and
log timestamps from [floorpov-combat-log](../../crates/floorpov-combat-log/src/lib.rs).
It does not advance the local watcher's activity context or use its synthetic end triggers.
See `outdoor_zone_change_does_not_replace_the_raw_key_end` in `selection.rs`.

## File upload versus live report

- **File:** [core.rs](../../src-tauri/src/wcl_upload/core.rs) scans activities and saves
  a scan ID and fight mapping. Upload validates the selected IDs and the file's canonical
  path, length and modification time. This is not a content hash. It resolves the selection
  before clearing the scan. A changed file needs a fresh scan. Cancellation is cooperative.
- **Live:** [PendingLiveUpload](../../src-tauri/src/wcl_upload/state.rs) reserves a slot
  before session restoration. Stop can invalidate a pending start. Once active, the worker
  retries partial lines while following the same file. On rotation it drains complete
  lines and abandons the incomplete tail of the old file.
  [Limits](../../src-tauri/src/wcl_upload/constants.rs) set a one-second poll, 4,000 lines
  per poll and a five-second flush interval. On explicit stop the worker drains complete
  lines from bounded snapshots and attempts report closure even on final send failure.

A successful `stop_wcl_live_upload` reply does not guarantee upload success. The worker
signals completion even after an error. Observe `wcl-live-upload-complete` or
`wcl-live-upload-error` for the outcome. A completed worker can also have no report URL.

`WclSession::request_with_retry` retries send errors, HTTP 429 and server errors with
one-, two- and four-second delays. Report creation and segment submissions can be retried.
A lost response does not establish whether the remote service accepted the request.

See the stop-during-restore tests in `state.rs` and rotation, final-drain and send-failure
tests in `core.rs`. They do not prove [remote deduplication or exit behavior](12-decisions.md).
Never include credentials, cookies or private report links in trial reports.
