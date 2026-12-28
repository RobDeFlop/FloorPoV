# Experimental GPU capture

Source: `design/experimental-gpu-capture.mazok` (approved). Designs → Settings `5wskes`, Edge cases `3sxlc7`, Parts and states `y7wqjq`. Frame and variant IDs refer to the approved solid-border revision unless marked supplemental.

Supplement: `design/experimental-gpu-capture-collision.mazok` (approved), Edge cases `edge-cases/main` → `9x924a`. This adds collision evidence only. The original design and checkbox variants still govern implementation.

## Scope and acceptance

Add one full-width checkbox to Settings → Recording → Video, below Quality preset and Frame rate, before Audio. It stores a preference, not the current recording path. Off for fresh and legacy settings. Keep it editable even for a monitor, unsupported GPU or different encoder. Only the existing form lock prevents edits. No superseded spec.

Only `GPU` (`uoy804` inside context `b29wmf`) changes. All `Behind /` items are existing context: title bar, sidebar, panel, header, Recording, Capture, Video selects, Audio, footer, menus and dialogs. Preserve their behavior, geometry and source styles. Context icons, system rendering, disabled footer tint, overlay blur and sidebar content are illustrative. Do not copy the viewport component into the app.

## Screens and states

| Frame | ID | Logical px | Reproduction and expected result |
| --- | --- | --- | --- |
| Video · default off | `cdmas5` | 800×600 | Dark, High, 30 FPS, system audio off, clean settings. Scroll Video divider to top. Unchecked row and saved footer. |
| Video · unsaved on | `wervjx` | 800×600 | Light, same settings. Click label once. Checked, Unsaved changes, Cancel and Save changes enabled. |
| Recording · saved on | `glm6ac` | 1200×800 | Dark, Primary monitor, High, 60 FPS. Save on and scroll Recording group to top. Still checked despite fallback. |
| Specific window · overflowing list (supplement) | `9x924a` | 1200×800 | Dark, High, 60 FPS, saved on. Align Recording to the top. Open Window with the first of eight windows selected. The list covers the checkbox and most of its label, not the helper or footer. |
| Minimum · keyboard focus | `yp0jpb` | 800×500 | Light, Medium (5 Mbps), 30 FPS. Tab from Frame rate, press Space. Checked and focused. Helper wraps, footer remains available. |
| Quality menu · minimum | `ckso34` | 800×500 | Dark, clean off. Open Quality preset. Four options cover left part of row, ending above footer at this scroll position. |
| Frame rate menu · minimum | `64blxb` | 800×500 | Dark, unsaved on. Open Frame rate. Two options above right part of row. |
| Saving · minimum | `x2rzo8` | 800×500 | Save on with pending update. Checked but disabled, Saving changes… and disabled actions. |
| Save failed · minimum | `c61yh1` | 800×500 | Reject save. Keep checked draft, show existing error and allow Save changes or Cancel. |
| Recording lock · minimum | `ugj47c` | 800×500 | Start recording with saved off. Settings overlay blocks whole panel, not sidebar stop action. |
| Leave unsaved · minimum | `xdzzbz` | 800×500 | Change to on, navigate Home. Leave dialog above entire window; only its actions are available. |
| GPU capture · off and on | `gnlfto` | 1200×538 | Compare individual 448×78 instances below at 100%, not the whole comparison board. |

Kit → `SettingsToggleField`. Each cell lists variant / instance on `gnlfto`. Repeat each test from both initial values.

| State | Off | On | Trigger and appearance |
| --- | --- | --- | --- |
| Default | `9t960r` / `lzdqfl` | `fvlc32` / `rgn550` | Pointer away, no focus. Only on has a check. |
| Hover | `1zv9ec` / `770y1w` | `ww35du` / `ltu0i6` | Hover native square. Native feedback, no row fill change. |
| Pressed | `9hrznn` / `b5lbvc` | `ylqgcx` / `blu8l2` | Hold primary button on square before releasing. Retain prior value until activation. |
| Keyboard focus | `3h0wyf` / `zbvg61` | `w0hxtk` / `6kznwj` | Tab to input. Emerald outline on square only. |
| Disabled | `bk0cty` / `bqbcgy` | `czmnn6` / `z2jr52` | Save either change or record with either saved value. Native muted square, unchanged copy and border. Recording adds overlay. |

N/A: no new panel, list, count, text entry, mixed state, field validation, loading skeleton, row error, retry button or dynamic label. The field is a populated boolean whenever Recording is expanded. A missing value means false; unknown hardware never changes the row. The save footer owns pending, failure and retry. A collapsed group hides its existing contents. The longest actual preset and full fixed helper are shown at minimum width. Never truncate the GPU label or helper. The existing Window selector truncates long titles.

### Layout and stacking

At 800×500, title bar 40, layout padding 12, sidebar 224 and gap 12 put the outer Settings panel at (248,52), 540×436. At 800×600 and 1200×800 it measures 540×536 and 940×736. Subtract 2 panel border, 48 scroll padding, nominal 8 stable thin gutter and 34 group border/padding: row 448 or 848. Use available width, not hardcoded pixels. Windows gutter and font metrics can vary.

Header 85 and footer 71 sit outside the scrollport (278 high at minimum). With Video divider at y=138, selects are 216 wide with 16 gap. After the taller helper, leave 16 before the row at (290,309), ending at y=387, 29 above the footer. Audio divider follows after 24. At wide width the row is 848×62. Let text and row grow naturally. Scroll to expose controls; never pin the row or overlap footer actions. Upstream window selection and warnings move Video in normal flow. Footer messages can wrap and reduce scroll height.

Keep `SettingsSelect.tsx` portal at z=200 above the row and footer. Match trigger width, 4 gap, 8 viewport clearance, max height 240; flip above when below is insufficient and above has more room. Reposition on scroll/resize. At the shown minimum, Quality spans y=261–415, Frame rate y=261–343. At other offsets the portal may cover actions. No click-through. Escape dismisses before accessing obscured content. Recording lock z=50 over panel only; leave dialog z=300 above all. Keep existing focus containment.

### Specific window collision (`9x924a`)

With Recording at y=138 and a live selection, the expanded Window block `cc2w81` starts at (290,355). Its 116 px height plus 16 px gap shifts Video and the GPU row down 132 px from `glm6ac`. Trigger `kdsknb` at (303,396), 706×38, leaves 354 px below after gap and clearance. Portal `xsvnoq` opens downward at (303,438), 706×240. Both trigger and selected option use one line with an ellipsis. Keep the chevron, checkmark, scrollbar and Refresh visible. The exact cutoff and width depend on system metrics.

The portal covers x=303–1009 across the top 28 px of `2xlnpr` (290,650; 848×62). It takes pointer input there, even where content shows through. The square starts at (303,663). The helper and outer strips of the label remain exposed and clickable. Outside pointer-down closes the menu without swallowing the exposed control’s normal action. The row ends at y=712, above the footer at y=716. The clean footer remains visible with actions disabled. Dismiss the menu to use the whole row. Do not move the row or change the portal.

## Implementation map

In `src/components/settings/Settings.tsx`, add a `col-span-full` grid child after Frame rate, using `SettingsToggleField.tsx` in the same disabled fieldset. Keep `SettingsSection.tsx` and `SettingsSelect.tsx` unchanged. No new UI component or asset. Add an opt-in experimental border to the existing toggle (currently always `border-white/20`); choose one border color class, not both. Other toggles retain their original border.

- Label: **Direct GPU capture (experimental)**
- Description: **Try direct capture for windows on supported NVIDIA systems with Auto or NVENC. Otherwise, use standard capture.**
- `$experimental`: 1px **solid** `border-amber-300/60` in every state, not dashed or dotted. `$field`: `bg-black/20`. `$r`: `rounded-sm`. Use existing `src/index.css` theme variables, including light amber remapping. No new app palette.
- `flex items-start gap-3 px-3 py-2.5`, 16×16 native checkbox `mt-0.5 shrink-0`, text `min-w-0`. `$label` neutral-200 `text-sm` 14/20; `$help` neutral-400 `mt-1 text-xs font-normal` 12/16. At minimum the text starts 41 from left, 11 from top and has 394 available. `$ui` Inter approximates the app system stack; keep Segoe UI on Windows. `$focus` is the global 2px emerald-300 outline with 2px offset. Native mark colors are illustrative, not custom CSS.

## Behavior

Use a stable input ID and associated full-row label. Preserve the native checkbox role, checked and disabled states. The label and enclosed helper supply accessible text. Tab order: Frame rate → checkbox → Enable system audio. Shift+Tab reverses. Space or clicking the label changes the draft once. No new shortcut or animation; immediate native feedback also with reduced motion.

Bind a new typed boolean in `RecordingSettings` and its defaults (`src/types/settings.ts`) through `formData` and `setFormData`. Include it in dirty comparison, persisted settings and recording-start selection. This binding and the preference-to-Direct mapping are missing from the baseline. Do not issue a capture command from the checkbox. `handleSave` calls `updateSettings(formData)`; guard repeated saves with existing `savingRef` and disable the fieldset during saving or recording. Success clears dirty state. Cancel restores saved settings. On a rejected save retain draft, show “Could not save settings. Try again.” and let the user retry. Do not treat the separate existing playback-folder warning as a checkbox failure. Leaving dirty: Cancel/Escape stays, Discard changes resets and leaves, Save and leave waits for success.

Apply only the saved value at the next manual or automatic recording start. With no explicit `FLOORPOV_WGC` override, on requests Direct at the selected 30 or 60 FPS only for eligible NVIDIA window capture using Auto or NVENC. Reuse eligibility and fallback in `docs/recording-trial.md` (including visible target, verified single NVIDIA adapter and SDR outputs). Otherwise use standard capture; preserve stale-target handling. Off uses standard capture. Preserve explicit trial overrides. No new Direct 2×, clocked mode, writer or encoder changes. No performance guarantee or live capability indicator.

## Decisions

The user specified placement, scope, defaults, locks and save behavior, requested a distinct experimental outline and rejected a dotted appearance in Mazok thread `ttu0ep`. The approved continuous amber border keeps the existing dimensions and leaves the emerald focus indicator distinct. The label spells out experimental status without relying on color. The fixed helper explains fallback without requiring a hardware query. No open design decision.

## Verification

Original Mazok design: approved. Check stamp 30: 0 failures, 0 warnings, 0 waivers at 800 and 1200 and in the kit, light and dark. Inspected cards, frame renders and minimum layout (`y01cgq/uoy804`, 448×78, helper 394×32). No exceptions.

Supplement: user approved `9x924a` in Mazok. Verified both approved tabs and files. Check stamp 10: 0 failures, 0 warnings at 1200 and in the kit. Two intentional `text-clipped` waivers: option 7 (`rostwa/t0zfun`) partly visible and option 8 (`f4q2pr/t0zfun`) below the initial list viewport. Inspected the 1200×800 render, layout and Window title card.

For implementation verification, use a Windows test profile at 100% display scale and WebView zoom, no trial overrides. Run `bun run tauri dev`. Set the logical client area, including custom title bar, to each size above. Save the theme first, use Primary monitor, Auto, High, 30 FPS, system audio off unless the table specifies otherwise. Expand Recording and align the indicated divider with the top of the scrollport. Capture the full client area as PNG per frame ID. For variants, capture the row with pointer away, hovering, held down using delayed capture, keyboard-focused and disabled, from each value. Compare each crop to its corresponding variant. Use a test-only pending/rejected settings update for save states; resume or restore it for retry. Use a disposable recording to verify the recording overlay and sidebar Stop.

For `9x924a`, use eight live windows or equivalent test data. Select **Specific window**. Use `Northwind raid team | Citadel of Embers | Mythic progression notes and assignments for Tuesday evening in the west wing` (chrome.exe) first, followed by Raid planner, World of Warcraft, Northwind | Strategy, Videos, Raid log review, Healing cooldowns and Team calendar. Save with GPU capture on. Open Window by pointer, move off the list and capture the top of the list before scrolling. Compare the full frame and overlap, not the exact final character before each ellipsis.

1. Click option 7 over the square near (311,670). Only the window selection should change. Cancel, reopen and click the exposed GPU helper. Expect dismissal and one toggle. Cancel again.
2. Reopen. Wheel inside the list, then try Home and End. Reveal the last option without moving the trigger. Escape closes without changing either value. Focus stays on Window. Tab through Refresh, Quality preset and Frame rate to the checkbox. Space toggles once.
3. Scroll Settings outside the list. Verify the portal follows the trigger and the row remains reachable after dismissal. Resize to 800×600 and align Recording as before. At trigger y=396, only 154 px remain below and 384 above, so the 240 px list flips above with its bottom at y=392. At 800×500 scroll the trigger near y=160 to open below again. Check clearance, truncation and access to the row and footer after Escape.

Separately test empty and legacy preferences, save/relaunch, reverse toggles, cancellation, leave choices, keyboard and screen-reader output, recording/save locks and rapid repeated activation. Verify Quality preset and Frame rate at additional scroll offsets, including a flip. Verify the row remains reachable. Check actual start-path diagnostics at both rates for eligible and fallback sources, manual and automatic starts, and explicit test overrides. These runtime tests require implementation; static renders do not prove them.
