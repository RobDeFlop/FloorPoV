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

### Unsaved recording notices

Only idle or successful recording completion reaches `finish_quit`. It waits for the
[warning worker](09-storage.md#save-warnings) to retry persistence. A read error alone
allows normal exit. If the worker cannot return a pending-write status, quit is canceled.
If writes remain, Rust keeps the start gate closed and restores the main window, including
a hidden or minimized tray owner.

[The native prompt](../../src-tauri/src/app_close/notices.rs) sends `quit-unsaved-notices`
only to the main WebView. `Request`, `Probe` and `Withdraw` carry an attempt ID.
[The bridge](../../src/hooks/useQuitNotice.ts) calls `quit_notice_response` to check the ID
before presenting or answering. It reconciles on focus, visibility changes and during an
open request. A probe can recover a missed request. The [root dialog](../../src/components/app/QuitUnsavedNoticesDialog.tsx)
uses the active app theme and the browser's modal top layer. Stay open receives focus.
Escape, X and a main-window close cancel. A main-window close can cancel from the first
successful ID check, even before Rust receives `Presented`. Repeated tray quits do not
queue another choice. The first decision removes the dialog before IPC completes. Rust
still checks the attempt and its deadline before accepting an answer.

After dismissal, [modal focus](../../src/hooks/useModalFocus.ts) returns to the previous
visible, enabled control in the active context. If a scan finished and removed Cancel scan,
the surviving activity dialog's current initial target is header Close. The root dialog
tracks where each fresh key press began and clears that record on window focus changes.
A dismissal key pressed in Windows or the app warning cannot activate a restored control
through repeats or keyup. A new press works even if the WebView missed the release.

Rust probes every second. If the WebView is absent or delivery fails, or if presentation
or a fresh probe response is missing for five seconds, Rust revokes the attempt before
opening a parented Windows warning. There is no deadline for a responsive user interface.

[Windows fallback](../../src-tauri/src/app_close/notices/surface.rs) hides Wry's child
window and clears the native owner's client area independently of JavaScript. If the
surface cannot be suppressed, quit is canceled. Native main-window cancellation and
renderer timeout both retain the ID of any granted prompt. Until the main renderer
removes it and confirms `Withdrawn` for that ID, the child stays hidden. Another tray
quit goes straight to Windows without granting a new prompt or clearing the old ID.

Cancellation releases the start gate and finishes close dispatch before recovery retries.
Rust retries withdrawal and failed restoration every second. A reloaded renderer can
acknowledge a repeated withdrawal. A matching acknowledgement allows immediate restoration
unless the Windows dialog is still open. The native owner can remain blank during an outage.

Only the first valid main-window answer to the current attempt can apply. **Quit anyway**
requires a presented app dialog or a successful Windows call returning that exact button's
ID. Otherwise the app stays open, releases the start gate and retains pending writes for
retry. See [the approved behavior](../design/specs/quit-unsaved-notices.md),
[native race tests](../../src-tauri/src/app_close/notices/tests.rs) and
[dialog tests](../../src/components/app/QuitUnsavedNoticesDialog.test.ts).

Run the [Windows lifecycle checks](../windows-window-lifecycle.md) for changes to
single-instance launch, tray or fullscreen behavior. The Rust tests cover queued quit
and stale fullscreen requests; they do not establish foreground behavior on every desktop.
[Trial 004](../spikes/004-quit-during-export.md) records automated quit results and the
outstanding native checks.
