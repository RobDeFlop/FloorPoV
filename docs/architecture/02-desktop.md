# 02. Desktop and settings

[Layout](../../src/components/app/Layout.tsx) switches views in the main window. Leaving
dirty settings queues a navigation request for the settings page instead of immediately
unmounting it. Debug access depends on `is_debug_build`. Fullscreen uses video state to
change the shell; Rust saves and restores native placement in
[playback_window.rs](../../src-tauri/src/playback_window.rs). The tray generation prevents
a delayed fullscreen entry from undoing a restore.

[Sidebar](../../src/components/app/Sidebar.tsx) keeps Start cancellable during startup.
Once canceled, the same button shows disabled **Stopping…** until [recording recovery](03-recording.md)
finishes. A missing window changes the tint and detail, not the recovery label. If Stop
fails with capture still live, the button offers Stop again. See the [interaction spec](../design/specs/recording-stop-recovery.md)
and [mounted Sidebar tests](../../src/contexts/RecordingContext.test.ts).

[SaveNotice](../../src/components/app/sidebar/SaveNotice.tsx) lists attempts without a video
between the recording action and any unrelated alert. Only the attempts scroll within the
notice. A read failure keeps known attempts and offers Retry. Dismiss all captures the listed
IDs on primary pointer down or the first Space or Enter press. Direct activation without
a preceding press captures them at activation. Later arrivals stay in the list.
An uncertain reply triggers a read, not another dismissal.
Retry and Dismiss all use separate buttons. If a background read replaces the focused
button, [focus follows the action](../../src/hooks/useActionFocus.ts) in either direction,
not a held key or pointer gesture. If the action disappears, focus continues at GitHub.
A held Enter cannot open the link. A user who moved elsewhere keeps focus there.
Neither action uses the recording gate.

The [provider](../../src/contexts/SaveNoticeContext.tsx) stays mounted across navigation and
fullscreen. It keeps the visible attempt and text offset in the previous list order while
the sidebar is absent. On return or resize the list clamps the offset and falls back to
the nearest surviving attempt. At the top, new arrivals stay visible. A confirmed empty
list resets the anchor. See the [mounted tests](../../src/components/app/sidebar/SaveNotice.test.ts).

## Three different settings states

- **Form:** the user can edit without committing. A pending navigation request is not a save.
- **Applied:** [Rust](../../src-tauri/src/recording/applied.rs) reads the saved recording
  options at startup, applies defaults and validates sources, quality, frame rate, encoder
  and limits. Invalid options cannot enable unattended capture. The desktop converts GiB
  to bytes and maps the [quality presets](../../src/types/settings.ts) to bits per second.
  Rust migrates the legacy output folder and one-time update preference before admission.
  [SettingsProvider](../../src/contexts/SettingsContext.tsx) reads `get_recording_settings`
  instead of the store. A native lock serializes this read with `commit_recording_settings`,
  including rollback. Only a successful save advances the process-local settings revision
  and updates the controller. An active session keeps its original capture request and
  [watch binding](06-combat-log.md).
- **On disk:** Rust reads `recording-settings` in the app data directory's `settings.json`
  for startup playback access and the saved close preference. An absent or `null` settings
  entry loads [defaults](../../src/types/settings.ts) with automatic recording off and
  remains editable. An absent or blank output folder falls back to the user's
  `Videos/FloorPoV` directory. Only an explicit saved
  `closeToTray: true` requests hiding.

The [native commit](../../src-tauri/src/recording/applied.rs) rejects a stale revision
before changing the marker shortcut. If registration fails, it skips the save. If saving
fails, Rust restores the shared store values and tries to restore the previous shortcut
before releasing the lock. The webview never writes a second copy to roll back a failure.
A [recording snapshot](03-recording.md#start) carries `settingsRevision` so a reloaded
webview can detect a late commit and reread the confirmed options. Rust also checks that
revision on manual Start. See the [reload tests](../../src/contexts/RecordingContext.test.ts).

After a folder change or earlier playback failure, the [save service](../../src/services/save-recording-settings.ts) asks Rust to allow the
folder for playback. A failed grant sets `playbackUnavailable` without undoing the save.
A retry can therefore matter even with the same path. See
[save tests](../../src/services/save-recording-settings.test.ts) and
[hotkey replacement tests](../../src-tauri/src/hotkey.rs).

[Enhanced GPU recording](../design/specs/enhanced-gpu-recording.md) keeps the saved
`enableDirectGpuCapture` boolean. Missing means off. A saved true applies to the next
manual or automatic start, not the current draft. The [video policy](04-video.md)
selects the transport, recorder and input cap without changing the saved frame rate.

[Test GPU capture](../../src/components/settings/GpuCaptureDiagnostics.tsx) snapshots the draft
encoder preference, quality and rate. It does not save settings or consult the selected
source. It works with the checkbox off. Collapsing Recording cancels pending work but keeps the
last completed result. Opening the leave dialog does not end a test. Starting another test
or leaving Settings releases the previous report by handle, including late replies.
The visit ends when the exit transition starts, even on a fast return. Only an admission
token survives a remount. Test stays disabled until the original test or export invocation
settles. A cancel acknowledgment cannot release it. Authorized writes finish without
restoring a result, feedback or focus. The [cleanup query](03-recording.md) tracks pending
deletion independently on entry and expansion.

Only the focused test action hands focus to its cleanup notice. The notice and recording
lock use the shared [keyboard outline](../../src/index.css) without becoming Tab stops.
When the result grows or shrinks, [Settings](../../src/components/settings/Settings.tsx)
scrolls only enough to keep the focused control and visible outline in view. Pointer focus
alone does not shift a fully visible trigger. Open [selector portals](../../src/components/settings/SettingsSelect.tsx),
including Audio source, Manual marker hotkey and Video encoder, follow their triggers on
reflow, scroll and resize. If a trigger crosses the scrollport edge, the portal closes
without applying a highlighted option before any focus scroll. Lock, save, navigation
and the leave dialog also close these menus and block stale selections.
[Settings tests](../../src/components/settings/Settings.test.ts) exercise these lifetimes,
keyboard focus, pending actions and separate retry paths.

## Closing while work is in flight

[app_close.rs](../../src-tauri/src/app_close.rs) intercepts main-window close. Hiding
leaves capture running. Tray Quit requests an exit even if a hide is in progress.
The quit path blocks new starts, cancels pending startup and asks before stopping
active capture. It retains the recording completion receiver before waiting for a GPU
test or native report export, even if the session clears its slot during that wait.
[Quit preparation](../../src-tauri/src/recording/mod.rs) waits for the
[export owner](09-storage.md) to join the worker even if the caller disappears or the
worker panics. It waits for a pending save without asking again. Cancellation releases
the start gate. A [save error](03-recording.md) keeps the app open.
Before exit `finish_quit` waits for queued warning verification and retries persistence once.
A persistent warning-store failure is logged and can lose queued changes on exit.

Run the [Windows lifecycle checks](../windows-window-lifecycle.md) for changes to
single-instance launch, tray or fullscreen behavior. The Rust tests cover queued quit
and stale fullscreen requests; they do not establish foreground behavior on every desktop.
[Trial 004](../spikes/004-quit-during-export.md) records automated quit results and the
outstanding native checks.
