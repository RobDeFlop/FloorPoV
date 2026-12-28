# 09. Storage and retention

Library visibility, playback permission and eligibility for automatic deletion are
different properties. In particular, never infer ownership from a filename or sidecar.

| Operation | Selection rule |
| --- | --- |
| [List recordings](08-playback.md) | Top-level lowercase `.mp4` entries, with optional metadata |
| Playback | Webview asset scope granted to the configured folder |
| Folder usage and quota cleanup | Top-level regular lowercase `.mp4` files with a recognized embedded FloorPoV ownership marker. Windows reparse points are excluded. |
| Explicit `delete_recording` | Existing file with a lowercase `.mp4` extension; no ownership check |

## Reserving space

[prepare_recording_storage](../../src-tauri/src/recording/mod.rs) reserves a new path and
records the file identity **before** automatic deletion. An existing output must not be
truncated and a failed reservation must not evict other recordings. A rejected cleanup
attempts to discard the reservation.

[cleanup_recording_storage](../../src-tauri/src/settings.rs) aims for the quota minus the
requested space, floored at zero. Capture estimates one hour at the effective bitrate plus
10%. That estimate is not a disk-space guarantee. Cleanup sorts owned files oldest first
by creation time, falling back to modification time, then path for ties. It spares the
newest. If the sole owned recording already meets or exceeds the limit and space is
needed, cleanup returns an error. Otherwise skipped deletions or the protected newest
file can leave usage above target.

On Windows, [delete_owned_recording](../../src-tauri/src/recording/storage.rs) rechecks
ownership through a handle and holds it through sidecar cleanup. Explicit deletion also
serializes with metadata updates. A sidecar cleanup failure can leave metadata behind
after the MP4 is gone.

## Publication and recovery

[MP4 probes](../../src-tauri/src/recording/mp4.rs) distinguish a live fragmented file
from a library-ready file. [segments.rs](../../src-tauri/src/recording/segments.rs)
remuxes monitor fragments and assembles window segments. Joining uses wall-clock
durations to align segment boundaries. Ownership stamping is separate from media
validity. A failed stamp can leave playable footage outside the automatic quota.

A complete segmented save cleans up its workspace. Partial recovery can produce a
playable MP4 but reports an incomplete save. Both partial recovery and failed publication
retain the workspace, which can include private, untrimmed tracks. Check the logged
path before removing anything. [Metadata naming](../../src-tauri/src/recording/metadata.rs)
can use the zone and key level to rename a finalized MP4 and its `.meta.json` sidecar.
Use the [finalization event](03-recording.md) for the resulting path.

Regression cases in `settings.rs` cover unrelated files with sidecars, renamed Mythic+
recordings and failed stamps. `segments.rs` covers torn media and failed publication.
Use disposable directories for deletion tests.
