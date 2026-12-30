# 14. Migration plan

**Step 1 is implemented. Steps 2–6 remain proposals.**
The [workspace decision](../adr/0001-recording-workspace.md#follow-up-workspace-enforcement)
does not authorize the remaining migration. React still runs the automatic policy.

Keep the app runnable at each step. Move one responsibility at a time and update its current
architecture page with the code and tests. Preserve existing settings, IPC contracts, MP4s and
sidecars unless a separate change explicitly migrates them. Use synthetic logs and disposable
recording directories. Never exercise deletion against a user's library.

## 1. Workspace and dependency check

The [virtual workspace](../../Cargo.toml) contains only the [desktop package](../../src-tauri/Cargo.toml).
The app keeps its own version and inherits the workspace Clippy rules. Cargo uses one
[root lockfile](../../Cargo.lock) and `target/` directory. Add each library with its first
behavior and inherit the same lints.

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

Build `floorpov-recording` against a controlled clock and simulated session outcomes. Keep React
as the sole issuer of automatic commands until the switch in step 6. The new policy may return
actions in tests; it must not start, stop or delete anything in the running app yet.

Port the [policy cases](../../src/utils/auto-record-policy.test.ts) and add sequences for the
[new behavior](13-target-architecture.md#recording-control). Assert the actions and their count:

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

Extract `floorpov-combat-log` behind the existing readers. Keep file discovery, split UTF-8
lines and rotation I/O outside it. Give the app a way to inspect activity context without
mutating parser fields. Compare raw headers, triggers, debug rows and saved events on the same
input. A dungeon floor change must not end a key. Import and debug must never trigger capture.

Check the [clock and cutoff tests](../../src-tauri/src/combat_log/tests.rs). The live midnight
case expects 2.0 s and 4.5 s. Add a case where an encounter starts before probing: inherit its
context without adding probe time. Keep [live event limits and import behavior](06-combat-log.md)
separate. Verify that B cannot add events to A after A's cutoff.

Move `floorpov-wcl` in a separate change. Keep [resource lookup](../../src-tauri/src/wcl_upload/filesystem.rs)
and Tauri event delivery in the app. Preserve the [restricted Node process](10-warcraft-logs.md).
Use controlled inputs to test stale login restores, selection after file replacement, stop during
startup, rotation, final drain and [closure after a send failure](../../src-tauri/src/wcl_upload/core.rs).
Confirm upload errors never pause recording and recording stops never close live reports.

## 4. Recording library

Move the [library and quota operations](../../src-tauri/src/settings.rs) and
[metadata writes](../../src-tauri/src/recording/metadata.rs) to `floorpov-storage`. Replace the
current calls between settings and recording with app coordination. Keep folder access in Tauri.

- Read legacy recordings and list videos with missing or unreadable sidecars. Preserve notes,
  manual markers and imports through concurrent edits and a metadata-based rename.
- Reserve output before cleanup. A failed reservation must leave other files untouched. Test
  explicit deletion, quota cleanup and short-pull discard separately. Preserve the
  [ownership checks](09-storage.md) for renamed, replaced and unrelated files.
- Test [short-pull deletion](13-target-architecture.md#short-raid-recordings) with a complete
  automatic raid recording below the minimum. Verify deletion of the matching file. Replace
  it before deletion with an unrelated MP4, then repeat with another FloorPoV recording.
  Both replacements and their sidecars must survive without a deletion notification.
  Manual stops and incomplete saves must never trigger discard. Keep source segments after
  partial recovery or failed publication.

## 5. Capture and diagnostics

Adapt the existing [Recorder interface](../../src-tauri/src/recording/session/mod.rs) so
`floorpov-capture` receives capture options, a target and cancellation rather than the app's
`Session`. Keep resource lookup, session admission and quit coordination in the app. Verify that a stale
window requires reselection, unavailable game audio cannot fall back to desktop audio, and
minimize, restore and stop use the same timeline. Keep hardware selection and fallback behavior
consistent with [video capture](04-video.md).

Test [Stop during a writer switch](13-target-architecture.md#stop-during-a-writer-switch)
with the [scripted recorder](../../src-tauri/src/recording/session/tests.rs). Without Stop,
fallback must continue the same session. With Stop pending, deliver late media and repeat
Stop. Verify that neither writer reactivates the session, the cutoff stays fixed and usable
segments follow the recovery rules. Repeat the timing check with the Windows recorder.

Test GPU diagnostics separately from real capture. Use an owned synthetic window and generated
audio. Check that real recording can preempt the diagnostic worker without waiting for temporary
file deletion. A passing fixture says nothing about gameplay or device audio. Record Windows
capture, playback and [audio sync](05-audio.md) observations in a [trial report](../spikes/README.md).

## 6. Switch control to Rust

Connect the native controller to applied settings, the watcher, WoW process checks and session
completion. In the same change, retire React's automatic timers, pending starts and discard calls.
Keep manual commands and status display. If the switch fails validation, revert the switch as a
unit. Never run two controllers with permission to act.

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

Report results, skipped checks and remaining [evidence gaps](12-decisions.md#needs-evidence).
Update the [system map](01-system.md) and [automatic policy](07-auto-recording.md) in the
same change that switches control.
