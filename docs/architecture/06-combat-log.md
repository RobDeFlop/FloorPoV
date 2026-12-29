# 06. Combat log and metadata

The watcher can follow a log before a video exists. The distinction matters: an activity
start can trigger capture, so the parser must retain context while the recorder is idle.

## From file to session

[activate_watch](../../src-tauri/src/combat_log/watch.rs) spawns `watch_combat_log`.
Command success does not confirm a directory subscription. The worker logs asynchronous
failure, and another start can reuse existing state without checking worker health.
Stop the failed watch before restarting it.

The worker subscribes to directory changes before catching up. Startup seeds context
from complete lines. [tail.rs](../../src-tauri/src/combat_log/tail.rs)
retains incomplete input for the next read, including split UTF-8. On rotation the watcher
tries to drain the old file before retiring it. An active Mythic+ or PvP session can
produce a synthetic end trigger on rotation; a raid does not get that synthetic end.

[parse.rs](../../src-tauri/src/combat_log/parse.rs) recognizes activity boundaries.
[RecordingMetadataAccumulator](../../src-tauri/src/combat_log/metadata.rs) tracks roster,
encounter context and recent damage even when a line is not a displayed event. It can
associate a death with the last damage to that target.

| Output | Consumer | Lifetime |
| --- | --- | --- |
| `combat-trigger` | [Auto-record policy](07-auto-recording.md) | Can fire while idle |
| `combat-event` | Recording and marker contexts | Live display during recording, also used by manual markers |
| `.meta.json` snapshot | [Library and analysis](08-playback.md) | Saved by Rust independently of UI event delivery |

At media start, `attach_recording` binds an available watch to the provisional MP4 path,
media origin and stop cutoff. A later `set_combat_watch_recording_output` call ignores
a stale path or a session already stopping. The session inherits the activity context.

For live capture, [`begin_media_session`](../../src-tauri/src/combat_log/metadata.rs) clears
the activity's log-clock anchor so that encoder startup time does not count as video time.
`record_important_event` aligns the first usable log timestamp to elapsed media time.
Events use log-clock differences when possible and recording-relative elapsed time otherwise.
High-volume events have a live persistence cap; structural events bypass it. A dropped count
means the saved list may be incomplete.

## Other writers

- [Manual markers](../../src-tauri/src/recording/mod.rs) use elapsed time from the recorder's
  start instant and work without a watch. Rust writes before emitting. Snapshot updates
  preserve these markers. Finalization flushes the watch before renaming the recording.
- [Import](../../src-tauri/src/combat_log/import.rs) parses without the live high-volume
  cap. `commit_import_snapshot` locks metadata updates, aligns events to the recording,
  backs up existing combat content when present, then merges or overwrites. Overwrite
  preserves manual markers. Import is separate from uploading a report to Warcraft Logs.

See [parser and clock tests](../../src-tauri/src/combat_log/tests.rs) and the locked-log,
partial-line and pre-rename tests in `watch.rs`. When investigating a missing marker,
compare the input line, session binding, sidecar and playback projection in that order.
