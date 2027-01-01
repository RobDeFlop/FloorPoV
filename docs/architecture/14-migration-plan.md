# 14. Migration plan

**The native switch and save warning display are in place. Windows qualification remains open.**
The [workspace decision](../adr/0001-recording-workspace.md) defines the targets.

Move one responsibility at a time and keep the app runnable at each step. Preserve existing
settings, IPC contracts, MP4s and sidecars unless a separate change explicitly migrates them.
Use synthetic logs and disposable recording directories. Never exercise deletion against a
user's library.

## 1. Workspace and dependency check

The [virtual workspace](../../Cargo.toml) contains the [desktop package](../../src-tauri/Cargo.toml),
[recording library](../../crates/floorpov-recording/Cargo.toml),
[combat log library](../../crates/floorpov-combat-log/Cargo.toml),
[capture library](../../crates/floorpov-capture/Cargo.toml),
[storage library](../../crates/floorpov-storage/Cargo.toml) and
[Warcraft Logs library](../../crates/floorpov-wcl/Cargo.toml). Cargo uses one
[root lockfile](../../Cargo.lock) and `target/` directory. Add each library with its first behavior.

The [checker and allowlist](../../scripts/check-workspace.ts) enforce the
[dependency rules](13-target-architecture.md#dependency-rules) in [CI](../../.github/workflows/ci.yml),
[release packaging](../../.github/workflows/release.yml) and every [local gate](../../scripts/gate.ps1)
mode, including `-Frontend`. The check matches declared path dependencies to member manifests
and checks resolved package IDs for patched sources. Cargo can omit binary-only providers
from the graph. If a registry or Git declaration names a member, the check requires a
resolved edge for each declaration with that name, kind and target. It rejects unknown
members, unreadable or ambiguous metadata and unlisted direct dependencies. Errors identify
the consumer, provider and dependency kind.

Run `bun test scripts/check-workspace.test.ts` for [disposable workspace fixtures](../../scripts/check-workspace.test.ts).
They cover the allowed app and WCL dependencies, forbidden recording-to-capture dependencies
(including renamed, optional, target-specific, build and dev declarations), invalid inputs
and third-party packages with a member's name.

Repeat the [workspace, frontend and release checks](11-quality-and-release.md) as members
land. Test each new library separately with `cargo test --locked -p <package>`.

## 2. Recording decisions without a second controller

[RecordingPolicy](../../crates/floorpov-recording/src/lib.rs) takes ordered inputs and
monotonic times. It returns decisions, not commands to the desktop. Step 6 connects the library to the app.

The [sequence tests](../../crates/floorpov-recording/tests/decisions.rs) exercise the
[trigger rules](07-auto-recording.md) and the
[target behavior](13-target-architecture.md#recording-control) with simulated session results.
They check which actions occur and how many times:

| Sequence | Required result |
| --- | --- |
| Raid repull during grace; previous deadline fires | Continue one video. The stale deadline does nothing. |
| Stop A manually, start key B, delay A's save past the UI timeout | No early start. Once the recorder is free, start B once if eligible, on success or failure. |
| Video, partial or metadata save error with no pending start | Stay idle. Accept the next eligible trigger even if the warning is still visible. |
| B ends, auto-recording is disabled or quit begins before A finishes | Do not start B. |
| B started after a failed save, then ends | Stop once after five seconds. An earlier manual stop cancels that deadline. |
| Dismiss a notice or reconnect during B | Do not start a second recording or interrupt B. |

Run `cargo test --locked -p floorpov-recording` without Tauri, FFmpeg or WoW. Verify its
[dependency rules](13-target-architecture.md#dependency-rules) with `cargo tree --locked -p floorpov-recording`.

## 3. Log interpretation and uploads

[floorpov-combat-log](../../crates/floorpov-combat-log/src/lib.rs) interprets complete lines and
exposes read-only activity details. The [desktop](06-combat-log.md) handles file discovery,
split UTF-8 lines, rotation I/O and media alignment. Run `cargo test --locked -p floorpov-combat-log`
for the [parser tests](../../crates/floorpov-combat-log/tests/interpretation.rs) and
`cargo tree --locked -p floorpov-combat-log` to verify it has no dependencies.

The [reader comparison](../../src-tauri/src/combat_log/import.rs) checks raw headers, live
triggers, debug rows and saved events on the same input. A floor change keeps the key open.
Only the watcher sends triggers. Import retains deaths beyond the live limit.
The [clock and cutoff tests](../../src-tauri/src/combat_log/tests.rs) check 2.0 s and 4.5 s
across midnight, an inherited encounter without probe time and no changes to A's events
or roster when B starts after A's cutoff.

Run `cargo test --locked -p floorpov-wcl` for these offline checks:

- [Scan sessions](../../crates/floorpov-wcl/src/scan/tests.rs): batch boundaries, byte
  progress, cancellation between lines, retry after failure and fingerprint checks.
  Replace the scan during a file recheck and confirm the old request cannot consume it.
- [Activity selection](../../crates/floorpov-wcl/src/selection.rs): raw boundary times, group
  order, fight keys and membership.
- [Authentication](../../crates/floorpov-wcl/src/auth_service.rs): use an in-memory store
  and simulated login results to check stale restores, competing logins, retries, session
  reuse and the difference between signing out and forgetting credentials.
- [API client](../../crates/floorpov-wcl/src/client.rs): guild mapping, segment numbering and
  retry delays. [Error tests](../../crates/floorpov-wcl/src/error.rs) check status messages
  and authentication failures.
- [Payloads](../../crates/floorpov-wcl/src/payload.rs): decompress each ZIP and check master
  IDs, event counts and line endings.
- [File uploads and segment delivery](../../crates/floorpov-wcl/src/upload/tests.rs): use a
  synthetic parser and simulated server to verify batch boundaries, selected fights,
  lazy report creation, master changes, server segment IDs and progress order. Check that
  cancellation and failed sends stop delivery and that termination precedes success.
- [Live reports](../../crates/floorpov-wcl/src/live/tests.rs): check Stop before creation
  and during delivery, encounter filtering and fallback, bounded batches, a forced final
  parser flush and termination after failure. A second failure must not mask the first.

Run `cargo tree --locked -p floorpov-wcl --depth 1` to check dependencies.
The [desktop test](../../src-tauri/src/wcl_upload/core.rs)
`upload_selects_only_scanned_fights_and_rejects_a_replaced_log` checks selected IDs and
file replacement with synthetic fights and no login or network requests.

[Desktop tests](../../src-tauri/src/wcl_upload/state.rs) cover Stop during restoration
and overlapping stops. `live_stop_drains_pending_lines_and_rotation_before_termination`
in `core.rs` runs the library with synthetic files and a simulated parser and server.
The same module checks cancellation during the final batch and before publication, and
retry after a worker panic. The desktop keeps [saved login storage](../../src-tauri/src/wcl_upload/auth.rs),
[resource lookup](../../src-tauri/src/wcl_upload/filesystem.rs), log I/O, worker dispatch
and Tauri event delivery. With the bundled Node runtime, run
`cargo test --locked -p FloorPoV wcl_upload::parser:: -- --ignored` for the
[restricted process fixtures](../../src-tauri/src/wcl_upload/parser.rs).

[Upload error handlers](../../src/contexts/WclUploadContext.tsx) update upload state, not
[recording control](../../src-tauri/src/recording/controller.rs). The [sidebar](../../src/components/app/Sidebar.tsx)
calls separate commands. [Recording Stop](../../src-tauri/src/recording/mod.rs) signals
only the recording session. [Live report Stop](../../src-tauri/src/wcl_upload/mod.rs)
uses the live upload slot. This is source evidence. The offline checks do not exercise
simultaneous capture and upload in the running app, renderer loss or service delivery.

## 4. Recording library

The desktop uses `floorpov-storage` for [metadata updates](09-storage.md#metadata-updates)
and [regular file access and identity](../../crates/floorpov-storage/src/file.rs).
Run `cargo test --locked -p floorpov-storage` for [sidecar tests](../../crates/floorpov-storage/src/metadata/tests.rs).
They cover legacy reads, naming collisions, failed replacement on Windows and delayed marker
edits before and after another file replaces the renamed video. The desktop tests cover
[concurrent import, note and marker edits](../../src-tauri/src/combat_log/import.rs) and
[watch finalization before rename](../../src-tauri/src/combat_log/watch.rs).

[Discovery and explicit deletion](09-storage.md#library-operations) also run in storage.
The [library tests](../../crates/floorpov-storage/src/library/tests.rs) check creation order,
serialized fields, legacy and unreadable sidecars, rejection of invalid paths and cleanup
of only the selected video's files. The [desktop tests](../../src-tauri/src/settings/tests.rs)
check that listing includes videos that quota cleanup ignores.

[Storage](09-storage.md#reserving-space) reserves the output before applying the quota.
The [desktop](../../src-tauri/src/settings.rs) keeps folder permissions and dispatches
measurement and cleanup to blocking workers. [Quota tests](../../crates/floorpov-storage/src/quota/tests.rs)
check ownership, rollback and deletion results. The [desktop reservation test](../../src-tauri/src/recording/tests.rs)
checks that a failed reservation leaves other files untouched.

Step 6 connects the [short-pull guard](09-storage.md#short-pull-discard) and step 2 policy.
The [policy tests](../../crates/floorpov-recording/tests/decisions.rs) require a short
automatic raid, automatic Stop and a complete save. The [Windows storage tests](../../crates/floorpov-storage/src/publication/tests.rs)
check the matching renamed video and sidecars, unrelated and stamped replacements, lost
ownership, missing evidence and denied deletion. While the stamp writer remains open, a
marker edit at the original path must reach the renamed sidecar and Windows must block an
in-place overwrite with a different stamped MP4. The [segment tests](../../src-tauri/src/recording/segments.rs)
exercise reserved publication and retained inputs after partial recovery or a failed move.

## 5. Capture and diagnostics

The desktop uses `floorpov-capture` for [Windows targets and Direct eligibility](../../crates/floorpov-capture/src/window_capture.rs),
[encoder selection, listing and segment commands](../../crates/floorpov-capture/src/ffmpeg.rs),
[generated encoder probes and startup hints](../../crates/floorpov-capture/src/probe.rs),
[WASAPI loopback, PCM buffering and queue writes](../../crates/floorpov-capture/src/audio_pipeline.rs),
[MP4 flags, probes, fragment completeness and color tags](../../crates/floorpov-capture/src/mp4.rs)
and [packet timing, cuts and join verification](../../crates/floorpov-capture/src/packets.rs).
The [desktop](../../src-tauri/src/recording/ffmpeg.rs) resolves FFmpeg paths and verifies the
clocked pin. The [capture plan](../../crates/floorpov-capture/src/recorder.rs) holds the verified
file open through publication while that writer is selected. Capture chooses candidates,
manages probe files and decides retries. For the [GPU test](../../crates/floorpov-capture/src/diagnostics.rs),
the desktop supplies a [reserved file](09-storage.md#gpu-test-reports), a cancellation check
and one deadline for probe, capture and playback.

The [desktop adapter](../../src-tauri/src/recording/session/windows.rs) translates the request
into `CaptureOptions` and `CaptureTarget`. It implements `CaptureControl` and `SegmentControl`
to report cancellation and the first Stop cutoff, accept media, emit warnings and collect
segments. The session owns admission, [recovery and publication](09-storage.md#publication-and-recovery).
The [segment runner](../../crates/floorpov-capture/src/segment_runner.rs) owns one FFmpeg process,
its readers and any per-segment audio workers. The [clocked writer](../../crates/floorpov-capture/src/recorder/clocked.rs)
uses that runner for window video and coordinates continuous audio and paced black video.

Run `cargo test --locked -p floorpov-capture` for [encoder and argument tests](../../crates/floorpov-capture/src/ffmpeg/tests.rs).
They inspect commands without launching FFmpeg and cover Direct input rates, cursor capture,
NVENC timing and AMF tuning. In-memory MP4 and packet report tests cover torn fragments,
invalid timestamps, reordered frames, changes at cuts, rounding, audio end times and lost
packets.

On Windows, the [probe tests](../../crates/floorpov-capture/src/probe/tests.rs) check failure
classification, bounded pipe reads, cancellation and timeout before launch, and startup hint
matching, expiry and invalidation without running FFmpeg.
The [runner tests](../../crates/floorpov-capture/src/segment_runner.rs) check source timing,
shutdown diagnostics and restore replies with a missing cutoff or disconnected writer.
The [scripted recorder](../../src-tauri/src/recording/session/tests.rs) checks
[Stop during fallback](13-target-architecture.md#stop-during-a-writer-switch), late media
from both writers, repeated Stop and retention after an interrupted save. Without Stop,
the replacement uses the same session and completion channel.
The [writer tests](../../crates/floorpov-capture/src/recorder/tests.rs) check pin selection,
startup deadlines, sampling and fallback before media. The [desktop dev-dependency](../../src-tauri/Cargo.toml)
enables the [qualification feature](../../crates/floorpov-capture/src/recorder/qualification.rs)
for synthetic tests and fault injection. Normal app builds omit it.
The [Windows tests](../../src-tauri/src/recording/session/windows/clocked_tests.rs) simulate
Stop during the preroll join, replacement probe and audio handoff. They check that a
peer failure interrupts a waiting writer without accepting Stop and that unavailable game
audio does not open desktop loopback. On restore they compare
black frames, generated PCM and combat events against the same cutoff.
The [audio tests](../../crates/floorpov-capture/src/audio_pipeline/tests.rs) check process names,
loopback selection, PCM format, backpressure, write timeouts, failure and Stop in memory.
The library rejects `test-pulses`. Only [desktop qualification tests](../../src-tauri/src/recording/audio_pipeline.rs)
substitute generated audio for WASAPI.
The [target tests](../../crates/floorpov-capture/src/window_capture.rs) use synthetic
window lists and adapters to check same-title replacements, changed process identities,
SDR outputs and Direct encoder selection. The [desktop serialization test](../../src-tauri/src/recording/tests.rs)
checks string handles and nullable fields. These tests do not verify live Windows capture.
Run `cargo tree --locked -p floorpov-capture --depth 1` on Windows. Expect only `serde`, `tracing`, `wasapi`,
`windows` and `windows-sys` at runtime, with no Tauri or workspace dependencies.
Tests also use `serde_json` and `tracing-subscriber`.

The [GPU test](04-video.md#on-demand-gpu-test) uses an owned window and generated PCM.
[Capture tests](../../crates/floorpov-capture/src/diagnostics/tests.rs) check cancellation and
expiry before target setup, bounded traces and retries. [Writer tests](../../crates/floorpov-capture/src/diagnostics/fixture.rs)
check interrupted attempts. [Playback tests](../../crates/floorpov-capture/src/diagnostics/media.rs)
check synthetic colors, motion, restore and cue timing. [Desktop tests](../../src-tauri/src/recording/session/diagnostics/tests.rs)
cover early cancellation, quit, report privacy and scripted starts that preempt a test
without waiting for file deletion. The interactive tests remain ignored by default.
These checks do not qualify hardware, gameplay or device audio.

## 6. Switch control to Rust

The [controller](../../src-tauri/src/recording/controller.rs) uses applied settings, the live
watcher, monotonic deadlines, WoW process checks and native session completion. React no
longer issues automatic commands, binds the watch, schedules a restart or discards short pulls.
If validation fails, revert the switch as one unit. Never enable both controllers.

Run `cargo test --locked -p FloorPoV recording::controller::` for the [synthetic desktop tests](../../src-tauri/src/recording/controller/tests.rs).
They feed complete lines through the live adapter, simulate deadlines, use scripted writers
and inspect disposable videos and sidecars. They hold the gate across a key start or end to
check its ordering against Stop and completion. They pause an interrupted writer before
metadata persistence, then check the old and new rosters separately. They test footage
flushed before acceptance with and without cancellation, and rejection without footage.
Other cases include queued starts on success or failure, abandoned keys and matches on
rotation, manual Stop, quit, folder recovery and changes, blocked sidecar renames, replacement
after publication and listener loss. Warning tests hold
verification across the next start and first library read, check both flags together and
reopen the missing-video store. They check manual activity at attachment and during capture
against a different start after Stop. The [warning worker](../../src-tauri/src/recording/warnings.rs)
tests retry and dismissal.

[Mounted tests](../../src/contexts/RecordingContext.test.ts) exercise revision ordering,
stale Stop handlers, missing replies, null settings and reload during
[settings commit or rollback](../../src-tauri/src/recording/applied.rs) with simulated IPC.
[Mounted warning tests](../../src/components/app/sidebar/SaveNotice.test.ts) exercise Home row
replacement, first-read failure and retry, reload with selection, reconnect, expired reads
and dismissals, concurrent arrivals and focus handoff during held gestures with simulated
IPC. They remount the sidebar with synthetic row measurements to check fullscreen anchor
restoration. Verify [save warnings](../design/specs/recording-save-warnings.md) and the
[single Home Refresh button](../design/specs/home-recordings-refresh.md) in both themes on Windows.
[Storage tests](../../crates/floorpov-storage/src/save_warnings/tests.rs) check persisted
video identity and hold stale warning and quota probes open during publication. These tests
do not qualify hardware, an actual WebView2 crash, simultaneous live upload, the warning
visuals or a complete app restart.

Before shipping, repeat the sequences from step 2 through the desktop adapter. With no UI
listener, start an eligible pull, stop it and verify the saved video and metadata. Drop listeners
at startup, during grace and while saving. Verify on Windows that losing the renderer does not
cancel an accepted start, lose the next eligible pull or dismiss a save notice. A simulated
listener disconnect alone does not establish renderer behavior. Reconnect without duplicating a
watcher, timer or command. Check [quit during a save](02-desktop.md) and a failed save separately.

Verify the [save warnings](13-target-architecture.md#after-a-save-error) after a full app restart.
Distinguish a partial video from a metadata failure on the correct library entry. Simulate three
attempts with no saved video. Expect one notice listing all three, even after a later success.
Dismiss it once and restart again. None of the three should reappear.
