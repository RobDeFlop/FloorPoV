# Quit with unsaved recording notices

Source: [quit-unsaved-notices.mazok](../../../design/quit-unsaved-notices.mazok). Screens `j29d85`, Edge Cases `bpya7i`, Parts and states `7ec4q3`. Mazok records approval of the original design. The [supplement](../../../design/quit-unsaved-notices-supplement.mazok) is ready for review. It replaces only the populated owner in the original fallback illustration and adds collision and recovery states. Use the original Parts and states page for all controls.

## Scope and acceptance

Add one FloorPoV warning in the active app theme to the real quit path. Use a Windows warning only if the main WebView is unavailable or unresponsive. Ask only if the final persistence attempt leaves pending recording notices unsaved. Give the user a safe way to stay open. Only an explicit **Quit anyway** may accept that loss.

`Behind / Owner` (`lvf3n0`) shows the unchanged title bar, sidebar and Home bounds. Its contents are illustrative. Do not change Home controls, existing recording confirmation, save errors or [recording save warnings](recording-save-warnings.md). No superseded specs.

## Screens and states

Windows logical pixels at 100%. The parent sizes are test fixtures, not dialog breakpoints. Center `mymcm2` in the entire main viewport. Width min(448 px, viewport minus 32 px), height from content (198 px here). Keep 16 px clear on each side, wrap the message and allow internal vertical scrolling if text scaling exhausts the height. Keep both choices reachable. The native fallback `qvs7x0` measures 440×184 only in the diagram. Windows owns its dimensions, wrapping, chrome, placement and scaling.

| Item and state | Frame or variant ID | Logical size | How to reproduce | Expected result |
| --- | --- | --- | --- | --- |
| Window quit | dark `r73b25` / `mtu44y` | 800×600 | Turn off close to tray. Close with one pending failed write. | Warning above owner, Stay open focused. |
| Tray quit restored | light `7m8eqx` / `ydth2m` | 1280×800 | Quit from tray with the same failure, first hidden, then minimized. | Restore and foreground owner. Show one reachable prompt. |
| Minimum window | dark `f3ea5v` / `p2b0oy`, light `6txvbf` / `w1h9t1` | 800×500, sidebar 224×436, Home outer 540×436 | Use 128 attempts, missing details and a long recording name. | Same warning. Bounds x=176, y=151. Both actions and close remain visible. |
| App Stay open | `9mnst1`, `d7s8r7`, `nj1hj1`, `mjl1s8` | 83×32 | Rest, hover, hold, focus | Neutral with a clear initial focus ring. |
| App Quit anyway | `mkkerz`, `ikifzu`, `g0k8gv`, `i8a1up` | 98×32 | Rest, hover, hold, Tab | Rose, no default activation. |
| App Close | `q88dp3`, `b92mjo`, `4pthwf`, `3z8fic` | 32×32 | Rest, hover, hold, Shift+Tab | X cancels. |
| Native warning reference | `2isje9` / `h8ggbx` | 800×500 | Inspect the Windows prompt only. | Use the cleared owner below, not the populated background in this original frame. |

Compare individual controls on App dark `z6y57g` / `4gfvva` and App light `s73kw3` / `4b0i4y`. Within either instance, Stay open `x0jf47`, `28i6w3`, `qqm3xy`, `3fg8tr`; Quit anyway `36n74l`, `y9agev`, `j8mnad`, `rg6okr`; Close `1b2rw9`, `v9y6z4`, `cvuzpu`, `pleyyp`, in table order.

### Recovery and collision frames

In the supplement, choose light or dark for every row. The first ID is the fixed 800×500 minimum. The second ID renders at 800×600 with width 800 and 1280×800 with width 1280. Windows uses the same system colors in either app theme. Pages: Windows recovery `windows-recovery/main`, Edge cases `edge-cases/main`, Focus return `focus-return/main`.

| Item and state | Frame IDs, minimum / default and wide | Logical size | How to reproduce | Expected result |
| --- | --- | --- | --- | --- |
| Fallback | `7kmgbi` / `7j7bnk` | Full client, Windows `mwvlls` 440×184 illustration | Freeze a presented warning until the probe expires. | Windows alone takes input. Stay open has focus. No WebView pixels, including the custom title bar. |
| Pending | `6zn4qa` / `51zd46` | Entire client | Cancel Windows while the revoked prompt cannot confirm removal. | Intentionally blank owner, no warning or app controls. Tray quit remains available. |
| Delete | `u0opir` / `qrlzjk` | 448×218 behind quit | Open Delete recording? with the long Stonevault filename. Tab to Delete. Request quit from the tray. | The centered warning covers both deletion actions. Neither can fire. |
| Scan | `yl13vl` / `kw6xhj` | 768 px wide behind quit | Start a Warcraft Logs scan. Request quit with Cancel scan focused at 86%. | Only quit has focus. The scan can finish behind it. |
| Results | `bzv0u9` / `r85duo` | 768 px wide behind quit | Complete that scan with two runs and one selected. | Cancel scan disappears. Close and Upload selected cannot take input yet. |
| Region | `8snzvc` / `3a19ri` | 476 px trigger at 800, 308 px at 1280, list 190 px high | Expand Region with EU selected. Request tray quit without clicking the page. | The entire list stays below the warning and shade. Exposed options cannot change the value or intercept Escape. |
| Delete restored | `44vduq` / `vxr7z5` | 448×218 | Hold Enter on Stay open through app or Windows dismissal and recovery. | The previously focused Delete regains focus, not activation. The recording still exists. |
| Close restored | `xs57th` / `z9ur33` | 768 px wide, 24 px Close | Stay open after the scan finishes. | Focus the surviving modal’s header Close (`fqy0kh`), not Upload selected or the page. Keep the selection. |

`wks61p` reproduces `mymcm2` at (176,151), (176,201) and (416,301) respectively. `Behind / Owner` (`wtd0xg`), Delete (`f37tan`), Scanning (`0850nd`), Activities (`fwao7a`) and Region (`ag45k6`) are existing context, not implementation targets. Keep the 16 px modal gutter, the activities panel’s 780 px height cap or viewport minus 32 px, whichever is smaller, and its own scrolling. Keep the list aligned to its trigger with the existing 4 px gap and 240 px cap. It can flip or close normally. Do not move the warning to avoid underlying controls. Only its three controls remain reachable until dismissal.

Pending is a cleared native client, not a loading panel. App focus, progress, retry, error copy and disabled actions are N/A while the child is hidden. No pending interval is required if no outstanding presentation could remain. Compare a blank capture only with evidence of the owner bounds and the preceding dismissal, not a blank WebView screenshot alone.

### Windows fallback only

| Item and state | Frame or variant ID | Logical size | How to reproduce | Expected result |
| --- | --- | --- | --- | --- |
| Stay open | `i70ros`, `9c5rvh`, `9bkjuh`, `h1swoj` | 112×40 | Rest, hover, hold, focus | Native action feedback. Initial default. |
| Quit anyway | `c6p3an`, `cgsxem`, `pd8tvm`, `9mzhsy` | 112×40 | Rest, hover, hold, Tab | Same feedback. Never initially focused. |
| Caption close | `s3x374`, `ypd6yl`, `g0nnzk` | 40×40 | Rest, hover, hold | Native close feedback. Release on X cancels. |

Compare individual instances on **Native fallback controls** `9r4wxb`. Shared Native action variants in table order: `7soh0k`, `a6t4k9`, `8wpml1`, `z16cp6`. Native close: `l3q0nn`, `r9d2sq`, `za1gm2`. Disabled and loading are N/A: both choices and close remain enabled until dismissal. Caption focus is N/A: nonclient close is outside the Tab sequence.

This is the populated warning state, not a results panel. Empty, loading, busy, inline retry, variable labels, counts, list overflow and truncation are N/A. Zero unsaved notices means no dialog or reserved space. One or many use the same fixed message. Long or unknown details remain in the owner. The tray menu closes before the prompt. Underlying scroll areas, alerts and expanded fields cannot cover it or take input. Do not stack with the recording confirmation or a save error.

## Implementation map

In `src-tauri/src/app_close.rs`, extend `finish_quit` after the final retry. Restore the main window with `tray::show_main_window`. Add `src/components/app/QuitUnsavedNoticesDialog.tsx` at the main window root, independent of the current route. Follow `src/components/ui/DeleteConfirmDialog.tsx` and `src/hooks/useModalFocus.ts`, not the deletion behavior. Both presentations use identical copy:

- Title: `Save notices not saved`
- Message: `FloorPoV could not save all recording notices. If you quit now, unsaved notices will be lost.`
- First and default: `Stay open`
- Second: `Quit anyway`

Use `QuitUnsavedNoticesDialog.tsx` as a modal `<dialog>` in the browser top layer above the portals in `src/components/ui/DeleteConfirmDialog.tsx`, `src/components/warcraftlogs/WclActivitySelectionModal.tsx` and `src/components/settings/SettingsSelect.tsx`. Use `data-modal-root`, `fixed inset-0`, `p-4`, `bg-black/70` (`shade`) and `backdrop-blur-sm`. Match `max-w-md rounded-sm border border-white/15 bg-(--surface-2) p-4 shadow-(--surface-glow)`. `surface` illustrates the composited panel. Top row: 32 px rose warning tile with Lucide AlertTriangle and a 32 px button with Lucide X. Both glyphs are decorative, 16 px. After 12 px use `text-base font-semibold` (16/24), then 8 px and `text-sm text-neutral-300` (14/20, `muted`). After 16 px right-align `h-8 px-3 text-xs` buttons with `gap-2`, 1 px borders and 4 px corners. Widths hug labels. Use `--text-body` for `body`, `border-white/20` for `rim`, black/20 for `soft`, white/5 and white/15 for `over` and `press`. X starts transparent. Loss uses rose-100 semibold, rose-300/35 edge and rose-500 at 14%, 22%, 30% for rest, hover and press. Use a 2 px outer ring in body color or rose-300 on loss. Keep focus visible while hovering. Take colors from `src/index.css` including `.theme-light`, not the OS theme. No new global palette.

Fallback only: use a parented system warning with Windows icon and push buttons. `paper`, `bar`, `face`, `ink`, `line`, `focus`, `hot`, `down`, `close`, `held`, `warning`, `depth` and `ui` illustrate system styling, not app tokens. Use the actual Windows font and icon, not Inter or the diagram glyph. `app`, `surface` and `body` approximate `--app-bg-1`, `--surface-2` and `--text-body` from `src/index.css`. `src/components/app/{Layout,TitleBar,Sidebar}.tsx` supply `md:p-3`, `md:gap-3`, `h-10` and `md:w-56` context only. No changes to these context components or new icon assets.

## Behavior

1. Keep `CloseRequest::MainWindow` with saved close-to-tray enabled on the hide path. `TrayQuit` always requests quit. Preserve close dispatch serialization, including queued tray quit during hide. Repeated requests during quit must not create another prompt or bypass a choice.
2. Keep the start guard, stop confirmation and save wait. Canceling stop, video failure, partial save or metadata failure follows the existing path. Never offer to override these protections. Idle or successful save proceeds to final notice persistence.
3. Wait for queued verification and keep the final retry. Determine whether pending writes remain from the native warning store, not from a failed snapshot read, the visible count or a sidebar error. A read failure alone must not trigger the warning. A successful retry or no pending writes follows normal exit.
4. On remaining unsaved writes, request one warning from the main WebView. `src/hooks/useQuitNotice.ts` receives `quit-unsaved-notices` (`Request`, `Probe`, `Withdraw`) and invokes `quit_notice_response` with the attempt ID and `Check`, `Presented`, `Alive` with probe number, `Withdrawn` or `Reply` with `StayOpen` or `QuitAnyway`. Rust owns the attempt. Accept only the first valid reply from the current main window. Ignore stale, duplicate or wrong-window replies. If unavailable, fall back immediately. If no presentation acknowledgement or liveness response for 5 seconds (probe every second while open), revoke the app request before opening the native fallback. On recovery reconcile with Rust before presenting or processing input and dismiss stale UI. Never treat user deliberation as unresponsiveness. No decision timeout or timeout-based exit.
5. Give the app modal `role="alertdialog"`, `aria-modal="true"`, title and description IDs, and accessible names from the labels. Name X `Close`. Suspend other focus traps, shortcuts and pointer input behind it. Backdrop clicks do nothing. Focus Stay open on mount. Tab cycles Stay open → Quit anyway → Close → Stay open; Shift+Tab reverses. Native focus cycles between commands. Enter initially stays open. Click or activate the focused button with Space or Enter. Escape, X and Alt+F4 cancel even with Quit anyway focused. Route a main-window close while the app prompt is visible to cancellation, not a second quit.
6. On Stay open, cancellation, missing answer, unexpected result or dialog failure, keep notices in memory, cancel quit, release the start guard and finish close dispatch. Restore focus to the visible owner. Do not resume a stopped recording or dismiss notices. The next real quit retries and asks again only if needed. Only explicit Quit anyway proceeds through the normal guarded exit. No app animation or delay. Respect Windows motion and reduced-motion settings.

### Withdrawal and input handoff

- `src-tauri/src/app_close/notices/surface.rs` hides only the Wry child and clears the owner client with Windows `COLOR_WINDOW` (`paper` illustrates white). Keep the native owner for `TaskDialogIndirect`. If suppression fails, cancel quit. Do not add a replacement title bar, spinner or recovery overlay.
- `src-tauri/src/app_close/notices.rs` must retain the outstanding withdrawal across main-window cancellation and later quit attempts. If an earlier prompt could still be present, a later attempt with no presentation grant cannot clear that obligation. After cancellation release the start guard and close dispatch immediately. Retry withdrawal and failed restoration outside dispatch. Keep the suppressed child hidden until the renderer removes the stale prompt and acknowledges `Withdrawn` for the matching ID. Restore the child and focus only when safe. A later tray quit can reach Windows during the outage.
- Return focus to the prior connected, visible, enabled target in the active context. If it disappeared, use the surviving modal’s current safe initial target from `src/hooks/useModalFocus.ts` after removing inertness. For the completed scan this is header Close. Do not activate it. If the region trigger survives, return there without changing its value.
- Consume the dismissing gesture across both the HTML and Windows handoffs. An Enter first pressed in Windows is not a new press when the WebView receives repeats. Block repeats and the matching release from activating the restored target. Allow a fresh non-repeat press even if release occurred outside the WebView. Do not use a delay or disable the underlying action.

## Decisions

The user chose FloorPoV light and dark themes with Windows fallback only for an unavailable or unresponsive WebView (thread `27b5sy`). This replaces the native-first proposal. The user set the wording, safe default, explicit exit and both quit paths. The user also approved a blank native owner during continued outage rather than exposing a stale choice. The scan fallback follows the modal’s existing initial focus, not a new default. The existing confirmation layout keeps the neutral safe action first. The liveness interval and grace period are design defaults to distinguish a stalled renderer from a slow decision. No product decision remains open.

Do not simply reverse the existing `OkCancelCustom` labels. In locked `tauri-plugin-dialog` 2.7.1, `src/desktop.rs` maps `Cancel` to the second custom label. In `rfd` 0.16.0, `src/backend/win_cid/message_dialog.rs` uses the first default and returns `Cancel` for `IDCANCEL` or failure. Reversing the labels could turn Escape into permission to quit. Use a native path that preserves distinct results, such as `TaskDialogIndirect` with an explicit safe default, cancellation enabled and a unique destructive button ID. Require successful completion and that exact ID. Preserve the existing recording prompt.

## Verification

- Use an isolated profile. Queue a failed recording attempt at 11:24 in The Stonevault. Force the notice write and final retry to fail. Capture the full desktop including native windows at each parent size above, then capture each individual control state. Repeat at higher Windows scaling and in high contrast. Check readable text, reachability and owner modality rather than matching OS pixels.
- Repeat with a restored tray owner, long sidebar content and an open app overlay. Verify focus, Narrator output, pointer cancellation, Enter on entry, Tab both ways, Escape and X with the destructive button focused, repeated close requests, and explicit exit separately. A screenshot cannot establish those behaviors.
- Exercise hide, read-only failure without pending writes, successful retry, pending writes after partial persistence, failed dialog creation, stop cancellation, save failures and a successful save followed by a notice write failure. After staying open, verify recording can start again and a later successful retry survives restart.
- Repeat in both app themes with the opposite Windows theme. Hold a healthy dialog open beyond 5 seconds, then test missing WebView, stalls before and after acknowledgement, recovery, stale replies and failed fallback. Verify one live choice, no automatic exit and no stale dialog after recovery.
- Capture each supplement row at all three sizes in light and dark. Record active element and action calls separately. Try clicking exposed modal controls and list options, then Tab and Escape. Confirm only quit responds. Finish the scan under the warning, dismiss it and verify Close receives focus and Tab stays in the activity modal.
- Freeze after presentation, cancel by main-window close, request tray quit before recovery, then cancel Windows. Verify the owner stays cleared through a stale or missing acknowledgement. Confirm the start guard is free, retry tray quit, then recover and verify no stale choice returns. Separately hold Enter from Windows Stay open through restoration over Delete. Verify no deletion on repeats or release, then test a fresh press on a harmless action. These are acceptance tests, not claims about the current implementation.
- Supplement: inspected four cards and 16 frames across 24 size fixtures. Minimum layout preserves both actions and the 448×198 warning. Mazok checked 800 and 1280 and the Kit in both themes: 0 failures, 120 warnings, 0 waivers. Mazok reported unknown contrast where it could not sample pixels. The renders show the approved foreground colors and intentional dimming behind quit. Verify actual contrast on Windows. No approved exceptions.
- Original Mazok design: inspected eight cards and eight frames. Minimum layout has no overflow or clipping. Checks at 720 (comparison only), 800 and 1280 plus Kit in light and dark: 0 failures, 0 warnings, 0 waivers. No exceptions. Bridge, focus and native behavior still require implementation testing on Windows.
