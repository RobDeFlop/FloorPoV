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

## Quit from the tray (#55)

1. With **Close to tray** on, start a recording and add a marker. Close the main window with
   **X**. Verify the window hides without a prompt and recording continues.
2. From the notification area, right-click the FloorPoV icon and choose **Quit**. Verify that
   the confirmation opens in front. Choose **Keep recording** and verify capture continues.
3. Choose **Quit** again and select **Stop recording and quit**. While saving, try another
   **Quit** or **Alt+F4**. Verify no second prompt appears and FloorPoV exits only after saving.
   Check Task Manager for leftover FFmpeg processes. Relaunch FloorPoV and verify the video
   plays and its marker appears in playback.
4. Without recording, choose **Quit** from the tray with **Close to tray** still on. FloorPoV
   should exit without a prompt. Turn **Close to tray** off and save; verify **X** and **Alt+F4**
   quit when idle and open the same confirmation when recording.
5. With playback fullscreen, repeat **Alt+F4** with **Close to tray** on and off. Verify it hides
   or quits as configured and that reopening restores the windowed placement.
6. In a disposable recording folder, induce a save failure (for example, make the output volume
   unavailable during capture). Confirm **Stop recording and quit** before capture stops on its
   own. Verify the save error is visible and FloorPoV stays open.
