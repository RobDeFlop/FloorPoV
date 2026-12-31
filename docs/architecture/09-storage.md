# 09. Storage and retention

Library visibility, playback permission and eligibility for automatic deletion are
different properties. In particular, never infer ownership from a filename or sidecar.

| Operation | Selection rule |
| --- | --- |
| [List recordings](08-playback.md) | Top-level lowercase `.mp4` entries, with optional metadata |
| Playback | Webview asset scope granted to the configured folder |
| Folder usage and quota cleanup | Top-level regular lowercase `.mp4` files with a recognized embedded FloorPoV ownership marker. Windows reparse points are excluded. |
| Explicit `delete_recording` | Existing file with a lowercase `.mp4` extension; no ownership check |

## Library operations

The [desktop commands](../../src-tauri/src/settings.rs) dispatch `get_recordings_list` and
`delete_recording` to blocking workers. The desktop grants playback access separately.
[Storage](../../crates/floorpov-storage/src/library.rs) lists videos in creation order and
omits unavailable metadata fields. Explicit deletion holds the [metadata lock](#metadata-updates)
from path validation through cleanup. It removes the video first. If that fails, it leaves
the sidecars alone. If removing the sidecar or its backup fails, it logs a warning and
still reports success. See the [library tests](../../crates/floorpov-storage/src/library/tests.rs).

## GPU test reports

The [isolated GPU test](03-recording.md) uses one create-new temporary file in the app
cache, not the library. The desktop supplies [capture](../../crates/floorpov-capture/src/diagnostics.rs)
with the pinned path for playback and a fresh handle to the same file for each write. FFmpeg
logs stay in memory. The test never applies a library stamp or publishes clips. Before writing
media the [workspace owner](../../src-tauri/src/recording/session/diagnostics/workspace.rs)
reserves the file with Windows delete-on-close. Closing the handle, including on process
exit, removes an incomplete reservation. Once the 32-byte alternate-stream marker is
flushed, the owner clears delete-on-close and reopens without delete access for FFmpeg
compatibility. It checks the signature again before writing. The marker binds the
file and cache directory identities and creation times without storing paths or report
data. Storage without the required identity and stream support cannot run the test.

Startup and completion check only that fixed file. They reject reparse points and
mismatched markers, recheck identity on the deleting handle and verify absence. Unknown
ownership blocks diagnostics without authorizing deletion. A sharing violation delays
the result. Native retries back off from 250 ms to five seconds and resume on restart.
There is no recursive removal, cache scan or recovery of old reports. See the restart,
replacement and denied-delete tests in the workspace owner and [diagnostic tests](../../src-tauri/src/recording/session/diagnostics/tests.rs).

Only the latest report stays in memory for the Settings visit.
`release_gpu_capture_report` discards a matching handle.
[Export](../../src-tauri/src/recording/session/diagnostics/export.rs) takes that opaque
handle, not a path or a client-supplied payload. A detached owner keeps the export
slot through worker termination, even if the invoking view disappears. It then releases
admission and wakes [quit](02-desktop.md), including after a worker panic. Failure does
not discard a retained report. Local failure traces use steps, categories and error
codes, not selected paths, worker payloads or FFmpeg logs.

Native Save As chooses a local JSON path. Authorization keeps the local directory handle.
The writer rejects redirection, checks the directory identity and pins it against rename
before writing. For a new name,
creation and non-replacing publication both use single filenames relative to that handle.
The writer flushes the file and rechecks the selected directory before publication.
A changed destination or competing filename fails without replacing a file. The writer
removes its own partial file by handle.

For an existing file, the writer records its identity, timestamps and size **before**
a separate native overwrite confirmation (default No). It rejects reparse points,
multiple hard links and alternate streams. On Yes it opens only an existing file in a
Windows Transactional NTFS (TxF) transaction. It rechecks the approved version on that
same handle before truncating, writing and flushing. Only a committed transaction saves
the replacement. A changed destination, failed write or unsupported volume fails closed.
TxF is a legacy facility and may be unavailable even on NTFS. There is no unguarded
rename fallback. Use a new name instead.

The [desktop report allowlist](../../src-tauri/src/recording/session/diagnostics/mod.rs) contains
versions, broad hardware eligibility, requested video options, effective path and encoder,
bounded reasons, durations, checks, measurements and limits.
It excludes the handle, logs, wall times, media, paths, window and device identities and
account data. There is no upload. See [report, race and rollback tests](../../src-tauri/src/recording/session/diagnostics/tests.rs).

## Reserving space

The [desktop session](../../src-tauri/src/recording/session/mod.rs) supplies the folder,
prefix, local timestamp, limit and estimate. [prepare_recording_storage](../../crates/floorpov-storage/src/quota.rs)
tries the original name and variants numbered 2 through 100 with create-new access. It records the
file identity **before** automatic deletion. A failed reservation cannot evict other
recordings. If identity lookup or cleanup fails, storage attempts to discard only the
reservation by handle. The empty reservation has no ownership marker.

[cleanup_recording_storage](../../crates/floorpov-storage/src/quota.rs) aims for the quota minus the
requested space, floored at zero. Capture estimates one hour at the effective bitrate plus
10%. That estimate is not a disk-space guarantee. Cleanup sorts owned files oldest first
by creation time, falling back to modification time, then path for ties. It spares the
newest. If the sole owned recording already meets or exceeds the limit and space is
needed, cleanup returns an error. Otherwise skipped deletions or the protected newest
file can leave usage above target.

The [marker check](../../crates/floorpov-storage/src/quota/marker.rs) requires the 24-byte
`uuid` trailer after complete top-level boxes starting with `ftyp` and including `moov`
and `mdat`. Bytes inside a payload do not count. On Windows, `delete_owned_recording`
rechecks ownership on the deleting handle and keeps it open under the metadata lock
through sidecar cleanup. A sidecar failure can leave metadata behind. Cleanup skips
unverifiable files and failed deletions and reports only deleted names, count and bytes.
Outside Windows, guarded stamping, rollback and quota deletion remain unsupported.

## Short-pull discard

Unlike quota cleanup, [publish_recording](../../crates/floorpov-storage/src/publication.rs)
tracks one particular video. On Windows it takes the file identity from the stamped segment
or staged MP4, not the empty reservation. Storage keeps that identity live while closing
the stamp writer and opening a read handle that denies writes but allows renames.
Before publication it rechecks the marker and identity on that handle. It keeps the handle
open through the no-replace move, library naming and discard decision so another writer
cannot overwrite the published video in place. Storage also checks that the destination
matches the staged file. A missing reservation, failed stamp or unverified file prevents
discard without turning a successful publication into a save error.

`PublishedRecording::discard_short_pull` takes no path. Under the metadata lock it opens
the final path without following a reparse point or allowing writes or replacement. It
checks the ownership marker and file identity on that handle, marks the file for deletion
and holds the handle through sidecar and backup cleanup. If verification or deletion fails,
or the platform lacks support, storage logs the reason and leaves the video and metadata
alone. Sidecar cleanup errors after deletion are logged separately.

The [storage tests](../../crates/floorpov-storage/src/publication/tests.rs) exercise this guard.
The [session](03-recording.md#stop-and-save) drops the evidence without requesting discard.
[React](07-auto-recording.md) still uses explicit deletion until the controller switch.

## Metadata updates

[floorpov-storage](../../crates/floorpov-storage/src/metadata.rs) reads and writes `.meta.json`
sidecars. One lock covers the full read, edit and replacement sequence for
[combat imports](../../src-tauri/src/combat_log/import.rs), notes, manual markers,
live snapshots and renames. Imports can back up the previous sidecar as `.meta.json.bak`.
Explicit deletion and quota cleanup use this same lock.

A delayed marker name edit can follow one of the last 32 renames if the original video and
sidecar paths are absent. Storage checks the [file identity](../../crates/floorpov-storage/src/file.rs)
and holds the matching file open through the edit. On Windows this excludes replacement.
This lookup does not authorize deletion.

The desktop supplies media and combat times and the [local time fallback](../../src-tauri/src/recording/mod.rs)
for filenames without a timestamp. Storage uses system time for `capturedAtUnix`, generated
note IDs and the suffix when all numbered filenames are taken.

## Publication and recovery

[MP4 probes](../../crates/floorpov-capture/src/mp4.rs) distinguish a live fragmented file
from a library-ready file. `probe_segment_media` separately checks for complete media
and reports the last complete fragment boundary for a torn segment. Neither check
establishes ownership. A failed stamp can leave playable footage outside the automatic quota.

The [desktop](../../src-tauri/src/recording/segments.rs) decides what to recover, remuxes
monitor fragments and assembles window segments. For a clocked recording, `join_video`
assembles the video in the workspace without deleting the inputs. The [clocked writer](../../crates/floorpov-capture/src/recorder/clocked.rs)
then cuts and verifies the tracks before handing the result back to the session. [Packet checks](../../crates/floorpov-capture/src/packets.rs)
reject changes to stream headers or MP4 color tags at a cut, calculate [join durations](05-audio.md#where-sync-can-change)
and verify both packet counts after joining.

[uses_nvenc_window_timing](../../crates/floorpov-capture/src/ffmpeg.rs) enables `delay_moov`
for the [default writer and GPU test](04-video.md) on NVENC windows with audio at
30 or 60 FPS. This covers Direct and standard capture, including fallback to standard
with NVENC. It excludes black segments, probes, Direct 2× and the clocked writer.
The fragment limit remains 500 ms. The live file can remain empty until FFmpeg flushes its first
fragment, including on an early clean stop. An abrupt exit before any complete media
fragment leaves nothing playable, even with an initial header. See the stop and recovery
checks at [30 FPS](../spikes/001-nvenc-window-timing.md) and [60 FPS](../spikes/002-nvenc-60-fps.md).

A complete segmented save cleans up its workspace. Partial recovery can produce a
playable MP4 but reports an incomplete save. Both partial recovery and failed publication
retain the workspace, which can include private, untrimmed tracks. Check the logged
path before removing anything. [Metadata naming](../../crates/floorpov-storage/src/metadata/naming.rs)
can use the zone and key level to rename a finalized MP4 and its `.meta.json` sidecar.
Use the [finalization event](03-recording.md) for the resulting path.

[Storage tests](../../crates/floorpov-storage/src/quota/tests.rs) cover rollback, marker
validation, path replacement and locked files. [Desktop tests](../../src-tauri/src/recording/tests.rs)
check that exhausting all 100 names leaves recordings untouched.
[Settings tests](../../src-tauri/src/settings/tests.rs) cover unrelated files with sidecars,
renamed Mythic+ recordings and failed stamps. `segments.rs` covers torn media and failed
publication.
Use disposable directories for deletion tests.
