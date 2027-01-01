# 06. Combat log and metadata

The watcher can follow a log before a video exists. The distinction matters: an activity
start can trigger capture, so the parser must retain context while the recorder is idle.

## From file to session

The [controller](../../src-tauri/src/recording/controller.rs) owns a single watch lifecycle.
[configure](../../src-tauri/src/combat_log/watch.rs) starts the watch for an applied WoW
folder when automatic recording is on, or before a manual capture. It serializes teardown,
preparation and launch. The worker reports subscription health to the native snapshot.
An invalid or empty folder cannot supply triggers and does not prevent manual recording.
The controller marks the configuration unavailable so reapplying the same folder or starting
manually can retry it. A delayed failure from an older generation cannot undo recovery.

The worker subscribes to directory changes before catching up. Startup seeds context
from complete lines. [tail.rs](../../src-tauri/src/combat_log/tail.rs)
retains incomplete input for the next read, including split UTF-8. On rotation the watcher
tries to drain the old file before retiring it. [retire_log](../../src-tauri/src/combat_log/watch.rs)
closes each open key or PvP match once under the recording gate. It uses live parser context,
not the previous video's metadata. A synthetic end can cancel startup, clear a queued start
or begin the usual grace period during capture. A raid can span multiple files. See the
[rotation tests](../../src-tauri/src/recording/controller/tests.rs).

[floorpov-combat-log](../../crates/floorpov-combat-log/src/lib.rs) interprets complete lines.
The watcher, [import](../../src-tauri/src/combat_log/import.rs) and
[debug reader](../../src-tauri/src/combat_log/debug.rs) each use a separate `ActivityContext`.
A dungeon floor change keeps the key open. An outdoor zone change ends it locally but
remains a raw zone change for [Warcraft Logs](10-warcraft-logs.md).

[apply_live_line](../../src-tauri/src/combat_log/watch.rs) checks the header without changing
context. For a possible activity boundary, including a zone change, it takes the recording
gate before locking the accumulator. Parsing and applying the trigger happen under that
same gate. Manual Stop and completion cannot run between them. The watcher reads the file,
handles ordinary damage and roster lines and emits compatibility events outside the gate.
See the [interleaving tests](../../src-tauri/src/recording/controller/tests.rs).

Only the live watcher sends triggers. [Desktop adapters](../../src-tauri/src/combat_log/parse.rs)
translate parser results to Tauri payloads. [RecordingMetadataAccumulator](../../src-tauri/src/combat_log/metadata.rs)
tracks roster and recent damage even when a line is not a displayed event. It can associate
a death with the last damage to that target.

| Output | Consumer | Lifetime |
| --- | --- | --- |
| Native trigger and compatibility `combat-trigger` event | [Native policy](07-auto-recording.md) receives the trigger directly before IPC | Can fire while idle |
| `combat-event` | Recording and marker contexts | Live display during recording, also used by manual markers |
| `.meta.json` snapshot | [Library and analysis](08-playback.md) | Saved by Rust independently of UI event delivery |

At media start, `attach_recording` binds an available watch to the provisional MP4 path,
media origin and stop cutoff. It reads the current activity from the same context that
seeds the metadata. A manual recording can therefore identify an already open key, match
or raid in a [missing-video notice](09-storage.md#save-warnings).

For live capture, [`begin_media_session`](../../src-tauri/src/combat_log/metadata.rs) clears
the activity's log-clock anchor so that encoder startup time does not count as video time.
`record_important_event` aligns the first usable log timestamp to elapsed media time.
Events use [log-clock differences](../../crates/floorpov-combat-log/src/clock.rs) when possible
and recording-relative elapsed time otherwise. High-volume events have a live persistence cap;
structural events bypass it. A dropped count means the saved list may be incomplete.
Once the accumulator sees the stop cutoff, it keeps parsing for the next recording without
adding events or roster changes to the stopped recording.

If the writer fails without Stop, [detach_combat_watch_recording](../../src-tauri/src/combat_log/watch.rs)
freezes the recording under the gate before a new trigger can change its roster or key level.
It moves the recorded event buffers into the final snapshot and leaves the live parser context
for the next video. `persist_final_metadata` writes and retries outside the gate and watch
locks. See the [interrupted writer test](../../src-tauri/src/recording/controller/tests.rs).

Watcher generations reject delayed triggers and status from a replaced folder. An active
session defers teardown and folder changes through completion, even if the renderer
disconnects or Stop was already acknowledged. This lets finalization report a failed
metadata write before naming or discard. Changing the folder clears queued starts. The
retained watcher can still end the original activity or continue a raid repull, but cannot
schedule a replacement session. The next admission uses the latest
applied settings. See [controller sequences](../../src-tauri/src/recording/controller/tests.rs).

## Other writers

- [Manual markers](../../src-tauri/src/recording/mod.rs) use elapsed time from the recorder's
  start instant and work without a watch. Rust writes before emitting.
  [Snapshot writes](../../crates/floorpov-storage/src/metadata.rs)
  preserve these markers. Finalization flushes the watch before renaming the recording.
- [Import](../../src-tauri/src/combat_log/import.rs) parses without the live high-volume
  cap. `commit_import_snapshot` locks metadata updates, aligns events to the recording,
  backs up existing combat content when present, then merges or overwrites. Overwrite
  preserves manual markers. Import is separate from uploading a report to Warcraft Logs.

See the [parser tests](../../crates/floorpov-combat-log/tests/interpretation.rs),
[media clock and cutoff tests](../../src-tauri/src/combat_log/tests.rs) and the locked-log,
partial-line and pre-rename tests in [watch/tests.rs](../../src-tauri/src/combat_log/watch/tests.rs). When investigating a missing marker,
compare the input line, session binding, sidecar and playback projection in that order.
