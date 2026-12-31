# 08. Playback and analysis

[useRecordingsList](../../src/hooks/useRecordingsList.ts) tracks the latest folder
request. The [storage library](../../crates/floorpov-storage/src/library.rs) scans that directory,
not its subdirectories, for lowercase `.mp4` entries. It returns rows in ascending
creation order. A bad sidecar logs a warning but does not hide the video. A visible
recording is not necessarily [eligible for cleanup](09-storage.md).

## From selection to time on screen

1. [Selection](../../src/components/playback/useRecordingSelection.ts) tracks paths.
   Range selection uses the visible rows. Selection alone need not load a player.
2. [RecordingsList](../../src/components/playback/RecordingsList.tsx) guards activation
   during capture, deletion or loading. It resolves a playable source, loads video
   and requests metadata. Check [folder access](02-desktop.md) if a listed file will
   not play.
3. [RecordingContext](../../src/contexts/RecordingContext.tsx) guards metadata updates
   by request and path so that an earlier result does not populate a later selection.
   Only a `recording` or `saving` snapshot with accepted media owns the live timeline.
   When a writer [flushes footage before acceptance](03-recording.md#stop-and-save),
   playback metadata still loads and [marker edits](../../src/components/events/PlaybackEventList.tsx)
   target the selected video, not the last capture. See the [mounted regression](../../src/contexts/RecordingContext.test.ts).
4. `get_recording_metadata` can [rebase](../../src-tauri/src/combat_log/metadata.rs)
   event times in memory. With at least two parseable log times, it anchors to the
   greatest stored video time among them and recomputes offsets from the log clock.
   Changes under 50 ms are ignored. Reading does not rewrite the sidecar.
5. [events.ts](../../src/types/events.ts) filters and merges timeline entries including
   notes. Manual markers at the same time use occurrence order. The
   [player](../../src/components/playback/VideoPlayer.tsx) seeks five seconds before a
   marker, clamped to zero. A seek landing early need not be a timestamp error.

[Comparison](../../src/utils/compare-playback.ts) requires exactly two selections.
In [shared seek mode](../../src/components/playback/useComparePlayback.ts), the longer
video supplies the clock and each seek clamps to the individual duration. The resync
tolerance is 250 ms, separate from metadata rebasing. Dual seek keeps independent
timelines instead of correcting one player against the other.

During recording, [VideoPlayer](../../src/components/playback/VideoPlayer.tsx) renders only
one upper notice: fullscreen error, screenshot error, [live status](03-recording.md), then
screenshot success, in that order. A covered error remains dismissible once revealed.
Success still expires after three seconds. A source change invalidates pending screenshot
replies. Only visible playback can mark the player busy. Starting a recording while a file
loads clears `aria-busy` so the live status is not delayed. Outside recording, playback
keeps its own notices. See the [mounted player tests](../../src/components/playback/VideoPlayer.test.ts).

## Outputs

- [Notes](../../src/utils/recording-notes.ts) share the
  [recording sidecar](09-storage.md#metadata-updates) with markers. The
  [analysis export](../../src/utils/export-analysis-report.ts) reads metadata again
  and writes Markdown or JSON. Its [payload](../../src/utils/analysis-report.ts)
  includes the dropped-event count but not notes. It is not a full combat report.
- [Screenshot capture](../../src-tauri/src/screenshot.rs) extracts a frame with FFmpeg
  using the file path and playback time. It saves a uniquely named PNG under
  `screenshots` in the output folder. It does not capture the webview or its overlays.

Use the tests next to `events.ts`, `compare-playback.ts` and `analysis-report.ts` for
projection changes. For a time mismatch, compare the stored time, rebased time, requested
seek and decoded frame separately.
