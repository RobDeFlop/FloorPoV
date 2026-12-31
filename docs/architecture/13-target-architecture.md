# 13. Target architecture

**The workspace rules and combat log boundary apply today. Native automatic control remains a target.**
[T-01 through T-13](12-decisions.md#target-decisions)
record the owner's decisions. The [system map](01-system.md) describes the running app.
The [migration plan](14-migration-plan.md) proposes how to get from one to the other.

## Recording control

Today [RecordingContext](../../src/contexts/RecordingContext.tsx) listens for triggers, manages
timers and issues commands. [Rust](../../src-tauri/src/recording/session/mod.rs) admits one
recording at a time and reports the save result. The target moves automatic decisions into Rust
as well. With auto-recording enabled, the next eligible pull must start,
stop and save even if the webview reloads or crashes.

React sends user commands and displays native state. Losing the renderer is neither Stop nor Quit.
The native app must still be running. This does not require a Windows service or promise recovery
after a native process crash.

### A new key starts while the last video is saving

1. The user stops recording A. Rust fixes the first cutoff. Repeated Stop requests cannot move it.
   The user has not disabled auto-recording.
2. The live watcher sees key B. It keeps B's context without adding events or roster changes to A.
   The policy remembers the eligible start. A UI timeout cannot release the recorder.
3. Once A finishes saving, whether it succeeds or fails, start B once if the recorder is
   available and B is still eligible. Do not ask whether to join B. If B has ended, the user
   disabled auto-recording or the app is quitting, do not start B.
4. Record the rest of B as an automatic Mythic+ recording. Stop five seconds after its
   matching end unless the user stops earlier. Without a new eligible start, stay idle.

Keep the [existing raid rules](07-auto-recording.md): a repull during the five-second grace
period continues the same video. A stable manual recording ignores ordinary automatic triggers.
Manual Stop bypasses short-pull discard. A stop reply, a completed save and a stopped session
remain [different signals](03-recording.md).

### After a save error

Report the failure without blocking new recordings. A later start must not erase the warning.
Use the [native save result](../../src-tauri/src/recording/session/mod.rs), not a missing
event or a UI timeout, to decide what to show.

| Outcome | What the user sees |
| --- | --- |
| Video saved only in part | A warning on the library entry that the recording is incomplete. A playable partial video is not necessarily corrupt. |
| Video saved but combat metadata failed | A warning on the entry that combat events may be missing. Do not label the video damaged. |
| No video saved | One notice in the main window listing every undismissed failed attempt, with its time, boss or activity and reason when known. |

Keep warnings with their library entries across restarts. Keep the missing-video notice
through webview reloads and full app restarts. Dismissing it clears all listed attempts.
Dismissing a notice neither starts nor stops recording.

A failed save still cannot authorize short-pull deletion. Preserve recovery material under
[the existing rules](09-storage.md#publication-and-recovery). A Warcraft Logs upload failure
is not a recording save error.

### Short raid recordings

Keep the [existing filename and collision rules](../../crates/floorpov-storage/src/quota.rs).
Only consider discarding a short automatic raid recording after an automatic stop and
a complete save. The recording policy checks the duration against the configured minimum.

Immediately before deletion, storage must verify that FloorPoV owns the file and that it
is the exact MP4 published for this recording. A matching name or ownership stamp alone
does not identify the recording. [Publication](../../src-tauri/src/recording/segments.rs)
can replace the empty reservation with a different file.

If either check fails or cannot run, leave the video and its metadata untouched. Log the
reason without notifying the user. This does not suppress [save warnings](#after-a-save-error).

### Stop during a writer switch

Only the native recording controller puts the session into the stopping phase.
[RecordingState::take_stop_signal](../../src-tauri/src/recording/model.rs) accepts Stop.
[Session::capture_and_publish](../../src-tauri/src/recording/session/mod.rs) also marks
capture as over when the recorder returns, without inventing a Stop time on failure.
The [clocked writer](../../crates/floorpov-capture/src/recorder/clocked.rs) interrupts
its peers separately. A failed writer cannot consume Stop or authorize a complete save.

Before media starts, fallback keeps the same session, output reservation and pending start.
The first accepted Stop cancels a pending switch and fixes one cutoff for audio, video and
[combat metadata](06-combat-log.md). Repeated requests cannot move it. Late media from
either writer cannot restart the session. Usable footage follows the existing
[recovery rules](09-storage.md#publication-and-recovery). See the [scripted and Windows checks](14-migration-plan.md#5-capture-and-diagnostics).

## Workspace and ownership

The [virtual workspace](../../Cargo.toml) has six members sharing one [lockfile](../../Cargo.lock).
The [desktop package](../../src-tauri/Cargo.toml) depends on
[floorpov-capture](../../crates/floorpov-capture/Cargo.toml),
[floorpov-combat-log](../../crates/floorpov-combat-log/Cargo.toml),
[floorpov-storage](../../crates/floorpov-storage/Cargo.toml) and
[floorpov-wcl](../../crates/floorpov-wcl/Cargo.toml).
[floorpov-recording](../../crates/floorpov-recording/Cargo.toml) remains standalone.
The tree below shows the target layout.

```text
Cargo.toml
Cargo.lock
crates/
  floorpov-recording/
  floorpov-combat-log/
  floorpov-wcl/
  floorpov-capture/
  floorpov-storage/
src/                     React frontend
src-tauri/
  Cargo.toml             desktop package
  src/                   Tauri adapters and session coordination
```

| Target owner | Responsibility | Current code |
| --- | --- | --- |
| `floorpov-recording` | Recording state machine, automatic rules, deadlines, pending starts, save outcomes and short-pull decisions. No Tauri, FFmpeg or Windows dependencies. | [Standalone decisions](../../crates/floorpov-recording/src/lib.rs); running app: [policy](../../src/utils/auto-record-policy.ts), [recording context](../../src/contexts/RecordingContext.tsx) |
| `floorpov-combat-log` | Interpret complete lines, track activity context, classify events and calculate log-time differences. No file watcher or recording commands. | [Parser and activity context](../../crates/floorpov-combat-log/src/lib.rs), [clock](../../crates/floorpov-combat-log/src/clock.rs) |
| `floorpov-wcl` | Authentication state, scan sessions, fight selection, API requests, file uploads, live reports and final drain. | [Authentication state](../../crates/floorpov-wcl/src/auth_service.rs), [scan sessions](../../crates/floorpov-wcl/src/scan.rs), [activity selection](../../crates/floorpov-wcl/src/selection.rs), [API client](../../crates/floorpov-wcl/src/client.rs), [payloads](../../crates/floorpov-wcl/src/payload.rs), [file uploads and segment delivery](../../crates/floorpov-wcl/src/upload.rs), [live reports and final drain](../../crates/floorpov-wcl/src/live.rs); desktop: [log I/O and worker dispatch](../../src-tauri/src/wcl_upload/core.rs), [saved login storage](../../src-tauri/src/wcl_upload/auth.rs) |
| `floorpov-capture` | Window and display capture, FFmpeg, encoder probes, WASAPI, segments and GPU diagnostics. Audio and video share a media timeline and stop cutoff. | [Windows targets and Direct eligibility](../../crates/floorpov-capture/src/window_capture.rs), [encoders and segment commands](../../crates/floorpov-capture/src/ffmpeg.rs), [encoder probes and startup hints](../../crates/floorpov-capture/src/probe.rs), [single-segment execution](../../crates/floorpov-capture/src/segment_runner.rs), [WASAPI capture and the PCM queue](../../crates/floorpov-capture/src/audio_pipeline.rs), [MP4 probes and flags](../../crates/floorpov-capture/src/mp4.rs), [packet timing and verification](../../crates/floorpov-capture/src/packets.rs), [writer selection and fallback](../../crates/floorpov-capture/src/recorder.rs), [clocked audio and black writers](../../crates/floorpov-capture/src/recorder/clocked.rs), [GPU test execution and results](../../crates/floorpov-capture/src/diagnostics.rs); desktop: [test admission](03-recording.md#recording-priority-over-a-gpu-test), [cleanup and reports](09-storage.md#gpu-test-reports), [recovery](09-storage.md#publication-and-recovery) |
| `floorpov-storage` | The full recording library: discovery, metadata, notes, MP4 and sidecar operations, quotas, ownership and deletion rules. | [Sidecars and naming](../../crates/floorpov-storage/src/metadata.rs), [file identity](../../crates/floorpov-storage/src/file.rs), [discovery and explicit deletion](../../crates/floorpov-storage/src/library.rs), [reservations and quota](../../crates/floorpov-storage/src/quota.rs), [ownership marker](../../crates/floorpov-storage/src/quota/marker.rs), [publication and short-pull guard](09-storage.md#short-pull-discard) |
| Desktop app | Tauri commands, resource lookup, settings, log watching, native session coordination, playback permissions, event delivery and quit. | [Startup](../../src-tauri/src/lib.rs), [watcher](../../src-tauri/src/combat_log/watch.rs), [session](03-recording.md) |

## Dependency rules

Allow only documented direct dependencies between workspace members. No library may depend on
the app. Keep recording policy independent of capture and log interpretation. Do not introduce
a shared `core` crate just to pass data between them.

**[Approved initial allowlist](../adr/0001-recording-workspace.md#follow-up-workspace-enforcement).**
The [shared check](../../scripts/check-workspace.ts) rejects unknown members and unlisted
direct dependencies, including those disabled in the current build.
The table allows dependencies as libraries join the workspace. It does not require them.

| Consumer | Allowed workspace dependencies | Reason |
| --- | --- | --- |
| `FloorPoV` in `src-tauri/` | All five libraries above | Coordinate work and translate between interfaces. |
| `floorpov-wcl` | `floorpov-combat-log` | [Activity selection](../../crates/floorpov-wcl/src/selection.rs) needs raw event names and timestamps. |
| `floorpov-recording`, `floorpov-capture`, `floorpov-storage`, `floorpov-combat-log` | None | Each can work on inputs from the app. |

WCL may read raw log event names and timestamps. The parser must not call the uploader.
Review how each consumer uses its dependencies: Cargo cannot limit a dependency to
specific functions.

The [combat log readers](06-combat-log.md) already use separate parser state. The desktop
handles partial lines, rotation, media alignment and live event caps. Only the live watcher
feeds policy. [Raw header inspection](10-warcraft-logs.md) does not advance parser state.

## Proposed interfaces

These interfaces illustrate one way to implement the decisions. They do not define new IPC
commands or change the [sidecar format](09-storage.md).

- **Policy and time.** Feed one native controller ordered inputs and monotonic time. The policy
  returns actions and deadlines. The app wakes it at a deadline and reports the result of each
  action. Only the native session can admit a start. Load validated saved settings without
  React; apply committed updates, never form drafts. Keep the native start receiver alive even
  if the UI disconnects. In [`media_started`](../../src-tauri/src/recording/session/mod.rs),
  a dropped Rust receiver can cancel startup. That alone does not establish what a webview
  reload does.
- **Reconnect.** Subscribe before requesting a snapshot. Include a revision, session identity,
  phase, origin, mode, elapsed time, pending action, watcher health and undismissed save failures.
  Ignore older updates. A reconnect must not replay Start or reset a deadline.
- **Capture and publication.** The app passes a validated request, output reservation and
  cancellation to capture. Capture reports the media origin and usable segments. The session
  flushes markers before a rename and combines video and metadata results. Apply the
  [short-pull deletion rule](#short-raid-recordings) only after a complete save.
- **Uploads.** Keep the [restricted Node parser](10-warcraft-logs.md) for WCL reports. The app
  supplies resources and file access, and translates progress and outcomes to Tauri events.
  Stopping local capture does not stop a live report. An explicit upload stop attempts a final
  drain and closure; the stop reply does not confirm delivery.
