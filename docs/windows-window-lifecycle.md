# Windows window lifecycle checks

Use a Windows build with matching privilege levels for both launches. Pin the build to the
taskbar and make Start and desktop shortcuts to the same executable.

## Relaunch (#18)

1. Open FloorPoV and note its app process ID in Task Manager. Cover its window with another app.
2. Launch FloorPoV from Start. Verify that the existing window comes forward, accepts keyboard
   input, and keeps its process ID. Check that no second app process or window remains.
3. Repeat from the taskbar and the desktop shortcut. Try each launch method with FloorPoV behind
   another app, minimized, and hidden in the tray. To hide it, enable **Close to tray** in
   **Settings → App**, save, and close the window. Verify it returns to the taskbar when shown.
4. Start a recording and hide the window. Relaunch FloorPoV. Verify the elapsed recording time
   continues, then stop and check that one playable video contains footage from before and after
   the relaunch.
5. Quit FloorPoV and verify the next launch starts a new instance. When a signed test update is
   available, install it from the app and verify the installer starts the updated app once.
