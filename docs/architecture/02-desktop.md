# 02. Desktop and settings

[Layout](../../src/components/app/Layout.tsx) switches views in the main window. Leaving
dirty settings queues a navigation request for the settings page instead of immediately
unmounting it. Debug access depends on `is_debug_build`. Fullscreen uses video state to
change the shell; Rust saves and restores native placement in
[playback_window.rs](../../src-tauri/src/playback_window.rs). The tray generation prevents
a delayed fullscreen entry from undoing a restore.

## Three different settings states

- **Form:** the user can edit without committing. A pending navigation request is not a save.
- **Applied:** [SettingsProvider](../../src/contexts/SettingsContext.tsx) loads the Tauri
  store, merges defaults and normalizes saved settings. It rejects overlapping saves.
  [settings.ts](../../src/types/settings.ts) defines frontend defaults and quality presets.
- **On disk:** Rust reads `recording-settings` in the app data directory's `settings.json`
  for startup playback access and the saved close preference. An absent or blank output
  folder falls back to the user's `Videos/FloorPoV` directory. Only an explicit saved
  `closeToTray: true` requests hiding.

[saveRecordingSettings](../../src/services/save-recording-settings.ts) applies a changed
marker shortcut before writing settings. If registration fails, the new settings are not
saved. If persistence fails after a shortcut change, it tries to restore both the old
shortcut and the stored settings. Check the restoration logs before assuming rollback succeeded.

After a folder change or earlier playback failure, the service asks Rust to allow the
folder for playback. A failed grant sets `playbackUnavailable` without undoing the save.
A retry can therefore matter even with the same path. See
[save tests](../../src/services/save-recording-settings.test.ts) and
[hotkey replacement tests](../../src-tauri/src/hotkey.rs).

## Closing while work is in flight

[app_close.rs](../../src-tauri/src/app_close.rs) intercepts main-window close. Hiding
leaves capture running. Tray Quit requests an exit even if a hide is in progress.
The quit path blocks new starts, cancels pending startup and asks before stopping
active capture. It waits for a pending save without asking again. Cancellation releases the start gate. A
[save error](03-recording.md) keeps the app open.

Run the [Windows lifecycle checks](../windows-window-lifecycle.md) for changes to
single-instance launch, tray or fullscreen behavior. The Rust tests cover queued quit
and stale fullscreen requests; they do not establish foreground behavior on every desktop.
