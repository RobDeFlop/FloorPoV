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

## Save warnings

The [desktop worker](../../src-tauri/src/recording/warnings.rs) owns one
[save warning store](../../crates/floorpov-storage/src/save_warnings.rs) in app data.
It receives only confirmed native losses. The sidecar format is unchanged.

For partial video or metadata loss, `session_finished` hands the [publication](#short-pull-discard)
to the worker after any library rename. `PublishedRecording::into_warning_version` consumes
the publication, so it cannot also authorize discard. Normal saves do not hash video content.
[Holding verification](../../src-tauri/src/recording/controller/tests.rs) does not block the
next automatic admission or media start.

On Windows, the worker hashes the entire pinned video with SHA-256. Closing the stamp
writer can finalize the modification time. Storage keeps the file ID live across that
handoff and checks the identity and full digest again on a reader that denies writes
and replacement. These two reads cost time on large recordings but catch another stamped
video written in place during the handoff.

If a Windows sharing or lock violation interrupts the destination check, storage disables
discard but keeps the original staged handle for the warning worker. Only that worker waits
and retries. The checks share six retries with delays from 25 to 800 ms, doubling each time.
A failed hash can require another full read. Each retry keeps the current handle and, after
closing the writer, the original digest. See the [handoff tests](../../crates/floorpov-storage/src/publication/tests.rs).

An [existing writer](../../crates/floorpov-storage/src/save_warnings/tests.rs) can prevent
both staged opens. Without a pin, storage cannot safely retry by name. Missing proof,
a replacement, a digest mismatch, an unsupported platform or exhausted retries leave the
save result unchanged. The [worker](../../src-tauri/src/recording/warnings.rs) logs the
failure and continues without adding a row warning or a missing-video notice.

`record_entry` accumulates `incomplete_video` and `missing_combat_metadata` independently.
[Library scans](../../src-tauri/src/settings.rs) expose both booleans. The worker seeds the
library cache before processing publication hashes. Readers can use the last confirmed data
during verification or a persistence retry.

On a blocking worker, `warnings_for_row` skips zero-byte reservations and sizes absent from
the warning store. A fully shared handle checks volume, file ID, timestamps and size. On Windows,
[pin_recording_source](../../crates/floorpov-storage/src/file.rs) reopens only a matching file
by handle, not a path that could now name a reservation. It verifies the name again before
`warnings_for` checks the pinned metadata and content. An equal-size overwrite with a restored
timestamp still needs matching bytes. See the [publication races](../../crates/floorpov-storage/src/save_warnings/tests.rs).

For each attempted save without a video, `record_missing` stores the attempt time in Unix
milliseconds, a safe activity when available and an optional classified reason. No raw
failure text crosses this boundary. [Publication](../../crates/floorpov-storage/src/publication.rs)
returns I/O errors to the [segment worker](../../src-tauri/src/recording/segments.rs).
The [clocked writer](../../crates/floorpov-capture/src/recorder/clocked.rs) preserves `join_video`
errors and uses `MediaError` for writer, mux and [packet](../../crates/floorpov-capture/src/packets.rs)
failures. `VideoError` keeps the final OS code separate from diagnostic text. The
[controller](../../src-tauri/src/recording/controller.rs) classifies only known Windows codes.
Unknown codes and text alone supply no reason. See the [notice tests](../../src-tauri/src/recording/controller/tests.rs).

For manual recordings the controller
uses the activity at [watch attachment](06-combat-log.md) or an activity start before the
cutoff. It records `Mythic+`, `PvP` or a validated raid boss name with `Raid` as the fallback.
An unknown activity stays absent. A start during the save cannot relabel the failed attempt.

`get_save_notices` returns `{revision, attempts}` newest first. `dismiss_save_notices`
takes `ids` and returns the updated snapshot. The insertion revision is the ID and survives
dismissal. `save-warnings-changed` carries the new revision or `null` on an initial read
failure or failed addition. Subscribe before reading and reconcile by revision. See
[TypeScript payloads](../../src/types/recording.ts).

[SaveNoticeProvider](../../src/contexts/SaveNoticeContext.tsx) subscribes before the first read,
checks again on window focus and polls every five seconds when no request is pending. A newer
notification sets a minimum revision for replies. The [Home list](08-playback.md) refreshes on
a revision from the event or a reconciled snapshot, whichever arrives first. The
[sidebar](02-desktop.md) displays attempts separately from live recording errors.

Each subscription, read and dismissal wait uses the [15-second reply limit](../../src/services/tauri.ts).
A missing subscription reply does not prevent polling. A missing dismissal reply triggers a
separate bounded read, never a second dismissal. A newer snapshot without the captured IDs
can confirm success before the reply. A failed reconciliation retains the list with Retry.
If the next authoritative read still contains a targeted ID, show the dismissal failure.
Late replies from an expired wait cannot replace the current result. The deadline does not
cancel a native operation or classify a recording as lost.

Under `save-warnings.lock`, storage rereads `save-warnings-v1.json` before each update,
flushes a temporary file and replaces the snapshot by rename. Only an absent file starts
empty. On a read or write error, keep the last confirmed display. The store queues new
losses in memory until a successful update or `snapshot` retry. Do not resubmit them.
Failed dismissals do not queue. Retry them explicitly after reconciling the list. See the
[disposable storage tests](../../crates/floorpov-storage/src/save_warnings/tests.rs).

On real quit, [Warnings::flush_for_quit](../../src-tauri/src/recording/warnings.rs) queues
a read behind earlier video verifications. The same worker reports
`SaveWarningStore::has_pending_writes` immediately after the retry. This includes unsaved
row warnings as well as missing videos. A read failure alone leaves no new loss to confirm.
[Quit anyway](02-desktop.md#unsaved-recording-notices) permits losing pending changes on
exit. Staying open leaves the queue intact. Neither choice dismisses persisted notices.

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

On Windows even a reader that shares deletion can keep a file pending deletion and prevent
an immediate move into its name. The [reservation lock](../../crates/floorpov-storage/src/file.rs)
serializes release and the no-replace move with short named probes. Warning and quota scans
close any empty handle before releasing the read lock, even when a stale row described a
nonempty file. Marker inspection and full-video hashing run outside the lock. See the
[overlapping probe tests](../../crates/floorpov-storage/src/save_warnings/tests.rs).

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
tracks one particular video. On Windows it opens the staged segment or MP4 before
stamping. The same handle denies other writers but allows renames through the no-replace
move, library naming and discard decision. Storage verifies the destination's identity
and ownership marker, not the empty reservation's identity. Ordinary `File::open` readers
can read the video immediately. Readers that deny write sharing must wait for the stamp
handle to close.

If storage cannot open the writer, it tries a read-only handle that also excludes writers.
A failed stamp, missing reservation or naming error disables discard without losing a
verified [warning candidate](#save-warnings). Missing evidence prevents discard without
turning a successful publication into a save error.

`PublishedRecording::discard_short_pull` takes no path. Under the metadata lock it opens
the final path without following a reparse point. This handle shares the stamp writer but
excludes replacement. The stamp handle still denies new writers. Storage rechecks the
ownership marker and file identity on the deleting handle, marks the file for deletion
and holds both handles through sidecar and backup cleanup. If verification or deletion fails,
or the platform lacks support, storage logs the reason and leaves the video and metadata
alone. Sidecar cleanup errors after deletion are logged separately.

The [storage tests](../../crates/floorpov-storage/src/publication/tests.rs) exercise this guard.
The [controller](07-auto-recording.md) passes only the matching complete publication to this
guard. Explicit library deletion still supports legacy recordings.

## Metadata updates

[floorpov-storage](../../crates/floorpov-storage/src/metadata.rs) reads and writes `.meta.json`
sidecars. One lock covers the full read, edit and replacement sequence for
[combat imports](../../src-tauri/src/combat_log/import.rs), notes, manual markers,
live snapshots and renames. Imports can back up the previous sidecar as `.meta.json.bak`.
Explicit deletion and quota cleanup use this same lock. A naming error disables automatic
discard. If the MP4 moved without its sidecar, `PublishedRecording::rename_if_named` also
reports metadata loss while retaining the final video path and identity for the warning.
A failed video rename alone does not establish metadata loss.

A delayed marker name edit can follow one of the last 32 renames if the original video and
sidecar paths are absent. Storage checks the [file identity](../../crates/floorpov-storage/src/file.rs)
and holds the matching file open through the edit. On Windows the marker reader shares
the [publication writer](#short-pull-discard) but blocks renames and deletion. This lets a
[delayed edit](../../crates/floorpov-storage/src/publication/tests.rs) reach the renamed
sidecar before the writer closes. This lookup does not authorize deletion or verify video
content.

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
