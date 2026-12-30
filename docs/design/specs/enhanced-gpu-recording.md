# Enhanced GPU recording

Shell and interaction reference: [approved Mazok design](../../../design/enhanced-gpu-recording.mazok). Video `u33bqy`, Edge cases `m9ig9r`, Parts and states `s82ebe`. Frame names and IDs below.

## Scope and acceptance

Change the label and helper of the **one existing** experimental checkbox in Settings → Recording → Video. Apply the saved choice at the next manual or automatic start. If an eligible enhanced start lacks a verified local recorder, use the previous recorder before media starts and explain that choice in the existing player status.

This supersedes only the preference copy and start policy in [Experimental GPU capture](experimental-gpu-capture.md) and [GPU capture diagnostics](gpu-capture-diagnostics.md). Keep their control geometry, menu and focus rules. The GPU test remains separate, works with the box off and tests capture transport, not clocked sampling or device audio. Do not change the test, report, controls or their copy.

All `Behind /` items are existing context: shell, selectors, diagnostics, Audio, footer, lock, leave dialog, player, events and splitter. Preserve their actual geometry, icons, native rendering, tints, blur and behavior. Do not implement the illustrative shell. No new screen, option, overlay, environment control, download or packaging.

**Developer override exception.** During review, the owner agreed to keep `FLOORPOV_WGC_4X` for testing 4× sampling. This is the only exception to the environment control restriction. It adds no Settings control. See [D-13](../../architecture/12-decisions.md#implemented).

**Timing boundary.** The default recorder already includes the [native NVENC timing correction](../../spikes/005-standard-nvenc-timing.md) from `8aabb7b`. This is separate from the preference integration in `64ff8b0`. Off keeps standard transport and the default writer. Toggling the preference does not toggle the timing correction.

## Screens and states

Windows logical pixels including title bar. At 100% use Primary monitor, Auto, High (12 Mbps), 30 FPS, system audio off and Recording expanded unless noted. Coordinates start at client top left. The original Mazok frames predate the NVIDIA requirements. For the checkbox, helper and diagnostics position, use the rendered control crops below instead of the original frames. Audio follows the expanded row in document flow.

| Item and state | Frame or variant ID | Logical size | How to reproduce | Expected result |
| --- | --- | --- | --- | --- |
| Saved off | `khi7vn` / `vnzly9` | 800×600 | Dark, clean false, Video divider y=138 | [Three-line helper](../evidence/gpu-helper-off.png). Test GPU capture sits below, then Audio. |
| Saved on · wide | `hobjfe` / `0plfqb` | 1200×800 | Light, saved true, 60 FPS, same divider | Checked even for a monitor. [Two-line helper](../evidence/gpu-helper-wide.png). |
| Focus · growing result | `ffoumj` / `e030cr` | 800×500 | Light, row y=154. Tab from Frame rate, Space on. Complete a synthetic standard fallback test while focused. | [Ring stays on square](../evidence/gpu-helper-focus.png). Result, actions and notice end at y=404, above footer. |
| Quality menu · running | `7csbyb` / `2subtz` | 800×500 | Dark, off, running test, Quality trigger y=156. Open list. | Portal covers square and left copy. Cancel test starts at its bottom edge. No click-through. |
| Saving | `8bhjyd` / `jqg0ho` | 800×500 | Light, row y=154, turn on and hold save pending | Disabled checked square, test and footer actions. |
| Save failed | `qjxzr8` / `0v3y65` | 800×500 | Dark, reject same save | Checked draft remains editable. Footer alert, Cancel and Save changes available. |
| Recording lock | `ir2zdh` / `k6kluu` | 800×500 | Dark, saved off, keyboard focus in settings, start recording | Panel lock owns focus. Sidebar Stop recording remains reachable. |
| Leave unsaved | `74j52v` / `dle0qf` | 800×500 | Light, unsaved on, navigate Home by keyboard | Dialog above whole window, focus on Cancel. |
| Fallback · Home | `3an8ng` / `4lw9dp` | 800×500 | Dark, no loaded file, qualifying window and missing local pin | One amber status at (261,150), 514×38. Stop remains available. |
| Fallback · narrow player | `hwu5mk` / `fpwhce` | 800×500 | Light, same status with 288 px Events column retained | Dark media surface, 226×78 status with 176 px text column. Wrap without clipping. |
| One player status | `ocg1h9` | 1200×320 comparison only | Compare individual player regions | Fallback/restored `5vvaxz`, existing longer minimized message `rhw03w`, ordinary recording `96m1iy`, stopped without selection `yqzjva`. Only the top status slot matters after stop. |

**Native checkbox** `ykkdne`. Each cell gives kit variant / comparison instance. Compare interaction styling at the current 448×94 size. Use individual rows, not the board, for visual comparison. Test each starting value.

| State | Off | On | Trigger and expected result |
| --- | --- | --- | --- |
| Default | `1kpojf` / `tgcay0` | `n71isx` / `vf7p2t` | Pointer away. Only on has a mark. |
| Hover | `itpf8h` / `cho7th` | `9gn1k5` / `5xyjt2` | Hover square. Native feedback, no new row fill. |
| Pressed | `s9c4z6` / `6342gh` | `1931iw` / `iyjet0` | Hold primary button on square before release. Prior value remains. |
| Focus | `cc4am2` / `akcs78` | `g6rykw` / `93kqja` | Tab to input. Emerald outline on square only. |
| Disabled | `byqeow` / `iwz9yv` | `ng031t` / `1npdqo` | Hold save pending for either value. Native muted square, unchanged border and copy. |

N/A: no new panel, list, count, input validation, mixed value, dynamic label or unknown hardware state. The expanded field is always populated. Collapsing Recording hides it. Saving disables it rather than showing a skeleton or field error. Retry belongs to the footer. The player status is text only: no focus, hover, press, disabled, busy, retry or empty placeholder. Absent means unmounted.

### Layout and collisions

The 40 px title bar, 12 px layout padding, 224 px sidebar and 12 px gap put Settings at (248,52). Outer panel: 540×436 minimum, 540×536 default, 940×736 wide. Header 85 and footer 71 stay outside the scrollport (y=138–416 at minimum). The row fills the current grid: nominal x=290, width 448 or 848 after borders, padding and stable gutter. With Video at y=138 the row starts at y=309 or 293. Text begins at (+41,+11), with 394 or 794 px available. The measured heights are 94 or 78. Let system font metrics and the gutter determine wrapping. Never truncate either string.

- Leave 16 px below the taller selector helper and 12 px before diagnostics. In `ffoumj` the 40 px test row grows to 144 at y=260. Keep focus and its outline visible, scrolling just enough. If the footer wraps, shrink the scrollport, not the field. Scroll to reach later controls.
- `7csbyb`: Quality spans x=290–506, y=198–352 above the row at y=246. Escape dismisses before accessing covered controls. Exposed label still toggles once on outside click. Reuse unchanged [diagnostic references](gpu-capture-diagnostics.md): `5lq9yv` for Frame rate over the right side, `l2bv8x` / `p3xlyk` for long Specific window lists, supplement `scxyob` → `6y96f0` for Audio moving below the fold. These are geometry references only, not old copy. The z=200 portal follows its trigger or closes when clipped. It may temporarily cover footer actions. Close it before lock or dialog. Lock z=50 blocks the panel only. Leave dialog z=300 blocks all background actions.
- The warning anchors to the player, not the window. Home without a file uses a 538×320 media area at minimum. With Events, only 250 px remain. Maintain 12 px top and side insets and grow downward. Preserve the splitter and adjacent Events. No extra banner on Settings, Compare or any view without `VideoPlayer`. Returning to the player during the same recording shows the current status. Playback is hidden during recording. Do not replace recording errors, playback errors or higher-priority alerts with fallback text.

### Upper player notice during recording

[Approved collision supplement](../../../design/enhanced-gpu-recording-supplement.mazok), Edge cases `oemhwu`, Parts and states `pe8gtn`. Use `hwu5mk` for the full 800×500 window. Each edge frame crops (249,138), 538×320: player 250×320 and `Behind / Events` 288×320. Only the notice selection changes. Keep the 12 px insets, splitter, Events and Stop recording accessible.

| Collision | Frame / instance | How to reproduce | Only visible notice |
| --- | --- | --- | --- |
| Fullscreen error + fallback, with or without a screenshot error | `3v0zkd` / `5fqtdj` | Dark. Fail fullscreen entry before recording starts. | “Could not enter fullscreen.” Red alert, 226×32. Keep any screenshot error pending. |
| Screenshot error + fallback | `dlxqtn` / `r1qd7r` | Light. Leave a failed screenshot open, then start fallback with the same source, or clear the fullscreen error above. | “Could not save the screenshot.” Red alert, 226×58. Dismiss remains reachable. |
| Dismiss while minimized | `hv7xbp` / `4zj8s6` | Dark. Minimize the captured window while the screenshot error is visible, then dismiss it. | Current minimized warning, 226×98 for the longer `rhw03w` message. |
| Dismiss while restored, restore after dismissal, or pending screenshot success + fallback | `vnopzu` / `0x6isw` | Light. Dismiss with fallback active, restore from the previous row, or start within three seconds of screenshot success. | Only `fpwhce` fallback, 226×78. No saved path. |
| Longer error and short minimized warning | `quooti` | 800×158 comparison only. Compare individual notices. | Fullscreen `gxnbsn`, wrapped error with keyboard focus `euxl8z`, short minimized `19egce`. |

In `VideoPlayer.tsx`, `showVideo` becomes false during recording, but `videoSrc` may not change. Select one notice before rendering, not by painting several at different z-indices. During recording, use the first applicable item: `VideoContext.fullscreenError`, `screenshotNotice.kind === "error"`, then the current recording warning (minimized before fallback). Keep existing error handling outside this slot. A stale or late screenshot success cannot displace a warning or error. Keep its original three-second expiry; never restart it to replay a missed success. Normal playback stays unchanged.

- Keep the existing fullscreen `role="alert"`, `z-30`, `bg-red-950 text-red-100` and 12/16 text. The same priority applies to “Could not restore the playback window.” in immersive mode. Let `VideoContext.tsx` clear it through the existing fullscreen lifecycle. Do not clear the pending screenshot error just because recording starts or fullscreen takes precedence.
- Keep the existing screenshot `role="alert"`, polite live region, `z-20`, red border and tint, 16 px triangle and 12/20 `break-all` message. At minimum the text has 150 px beside the 18×18 **Dismiss screenshot error** button at player offset (207,21). Preserve its existing Tab stop, white hover and 2 px white/45 focus ring. Click, Enter or Space clears only `screenshotNotice`. The source-change reset still applies. The button is unchanged context, not a new control: pressed uses existing styling, disabled and busy are N/A because it always dismisses synchronously when present.
- On every change, show only the current winner. Hidden candidates have no live region or focus target. Keep processing recording events while covered. On error clearance, reveal the next error or latest live warning immediately without moving focus or adding animation. If the warning cleared or recording stopped, do not resurrect it (`96m1iy` / `yqzjva` for absence). No queue, new retry action or loading panel. Playback loading and playback errors require `showVideo`, so cannot collide with active fallback.

## Implementation map

Exact copy:

- Label: **Enhanced GPU recording (experimental)**
- Helper: **Try direct window capture on NVIDIA or AMD. On supported NVIDIA systems (single GPU, H.264 NVENC, DXGI-reported driver version, SDR on all active outputs), sample windows at up to 4× the saved frame rate.**
- Recording warning: **Enhanced recording is unavailable. Using the previous recorder.**

In `src/components/settings/Settings.tsx` change the existing `SettingsToggleField` props only. Keep `settings-enable-direct-gpu-capture`, `experimental`, `col-span-full space-y-3` and sibling `GpuCaptureDiagnostics.tsx`. Keep `SettingsToggleField.tsx` native input, enclosing label and `flex items-start gap-3 px-3 py-2.5 rounded-sm`. `$amber` is the 1 px solid `border-amber-300/60`, `$field` is `bg-black/20`, `$ink` neutral-200 14/20, `$help` neutral-400 12/16 with `mt-1`. Square 16×16, `mt-0.5 shrink-0`. `$focus` is the existing 2 px emerald-300 outline with 2 px offset in `src/index.css`. Keep its light theme remaps and Windows system stack. Inter, check colors and icon glyphs are Mazok proxies.

Reuse `src/components/playback/VideoPlayer.tsx` warning `kmn2s8` when `isRecording && recordingWarning` wins the upper slot: `role="status"`, `aria-live="polite"`, absolute `left-3 right-3 top-3 z-20`, `rounded-sm border border-amber-300/35 bg-amber-500/15 px-3 py-2 text-amber-100`. Keep the 16 px `AlertTriangle`, 2 px top offset, 8 px gap and 12/20 text. `$tint` approximates the translucent fill over `.theme-on-media` in both themes. No new component, token, font or asset in the app.

## Behavior

- Use the existing native accessible name from the full label and helper. Tab from Frame rate to the checkbox and then the next enabled diagnostic action, then Audio. Shift+Tab reverses. Space or click anywhere on the label toggles the draft once. No new shortcuts, transitions or focus changes. Immediate feedback also with reduced motion.
- Keep `formData.enableDirectGpuCapture`, dirty comparison, `updateSettings(formData)` and `savingRef`. Cancel restores saved values. Save success clears dirty state. Reject with “Could not save settings. Try again.” and allow retry. During save or recording the fieldset blocks input. Leave: Cancel/Escape stays, Discard changes resets, Save and leave waits for success. Save failure keeps the dialog and draft. A test alone does not lock the preference.
- Preserve `enableDirectGpuCapture` and `RecordingCommandSettings.enable_direct_gpu_capture` in `src/contexts/RecordingContext.tsx`. Missing or fresh is false. Keep saved true without migration. No command on toggle. Manual and auto `start_recording` use saved settings. Off retains defaults. On requests Direct as before, including eligible AMD/AMF. Add the clocked writer with continuous selected audio and up to 4× input sampling only for an initially visible eligible window, one verified NVIDIA SDR device, NVENC or qualifying Auto and saved 30 or 60 FPS. Input caps 120 or 240 do not change output FPS or enable audio. Keep previous behavior otherwise, including monitors, minimized starts and unsupported configurations. Preserve explicit developer overrides.
- New integration needed: select that path from the saved bit, verify the local pin before media, and retain fallback reason for this recording. Missing, unreadable or unverifiable pin on an otherwise eligible UI start uses the previous recorder and the exact warning above. Ordinary ineligibility is not a pin failure. Do not switch after media begins or claim success after a failed start.
- `RecordingContext` currently replaces a string on `recording-warning` and clears it on `recording-warning-cleared`. The producer must supply the effective status or retain separate reasons before clearing. Existing minimized warnings, including the shorter black-video message, replace fallback. On restore re-emit fallback if still applicable, otherwise clear. Do not stack notices, move focus, repeat on each frame or overwrite `lastError`. Clear session state on failed/canceled start, stop (`stop_recording` / `recording-stopped`) and before the next start. Ignore stale events.

## Decisions

The user required the exact label, one saved preference, local trial only, existing diagnostics and player presentation. The current helper distinguishes direct window capture on both vendors from NVIDIA sampling and names the saved rate to avoid implying higher output FPS. The warning describes the active recorder rather than exposing deployment details. No promise of performance or audio quality. No open design decision.

## Verification

The three linked crops show `SettingsToggleField` and `GpuCaptureDiagnostics` with the production stylesheet in Windows headless Chrome 159 at 1×. The 448 px dark and 848 px light rows leave a 12 px gap before the 40 px test controls. At 448 px with keyboard focus and a simulated standard result, the group measures 250 px including the 144 px diagnostic result. These are isolated component measurements, not full-window WebView captures or approval of the revised helper.

Original shorter helper only: Mazok stamp 21: 0 failures, 0 warnings, 0 waivers at 800, 1200 and in the kit, light and dark. Inspected cards and all frames. Checked minimum row, wrapped result and 226 px status layout. No exceptions.

The user approved the collision supplement separately. Stamp 19: 0 failures, 0 warnings, 0 waivers at 538, 800 and in the kit, light and dark. Inspected both cards, the four crops and the comparison board. The dismiss glyph represents the existing button, not a new target-size check.

For implementation verification use a disposable Windows profile, 100% display scale and WebView zoom, no trial overrides. Save the theme first. Capture full client PNGs with title bar at the listed sizes, named by frame ID. Use only a synthetic window, generated fixtures and no device audio.

1. Capture `khi7vn`, `hobjfe`, `ffoumj` and `3an8ng`. Use a controlled diagnostic completion for `ffoumj` and a test-only unverified local pin on an eligible start for `3an8ng`. If needed inject the real warning event in a recording fixture for visual evidence only. Distinguish that from a proven start-path fallback.
2. Compare individual 448 px control crops against the variant table. Reuse matching full-frame crops. Capture the remaining states with pointer away, hovering, held before release, Tab focus and pending save from each value. One theme per state suffices with both themes represented. For `hwu5mk`, retain a synthetic recording's Events panel or use a mounted player fixture at 250×320 and compare only the warning. Do not change navigation to force the layout.
3. Check `7csbyb`, `8bhjyd`, `qjxzr8`, `ir2zdh` and `74j52v` for reachability and layering in the same session. They are unchanged context, not a second diagnostics or dialog capture suite. Record deviations. Check minimize → restore → stop using `ocg1h9` as a status reference, not a screenshot of the whole board.
4. Separately verify keyboard order, accessible name and announcement, rapid input, save/retry/cancel/relaunch, preserved true and absent false. Check manual and auto selection at both rates, off, AMD, monitor, developer overrides, all three pin failures, repeated starts and error priority using controlled fixtures. Verify the GPU test stays independent. Static frames do not establish event ordering, device support or timing. No runtime tests or app captures were performed during design.
5. For the supplement, keep a synthetic file loaded with Events visible. Reject `save_playback_screenshot`, leave the error open and start fallback without changing `videoSrc`. Capture `dlxqtn`. Repeat with fullscreen failure (`3v0zkd`), then clear that error in the fixture. Verify exactly one upper notice and one announcement source, and no hidden dismiss target. Dismiss by keyboard and pointer in separate runs. Check `hv7xbp` and `vnopzu` after changing the live status while covered. Repeat with success pending, a late screenshot result, a long unbroken error path, warning clearance and stop before dismissal. Verify wrapping, button reachability, no stale warning and unchanged playback outside recording.
