# Recording stop recovery

Source: [recording-stop-recovery.mazok](../../../design/recording-stop-recovery.mazok). **Approved by the user in Mazok.** Screens: Default sidebar `40ms1m`, Wide sidebar `uyr7pj`, Minimum sidebar `6jjf7f`. Parts and states `d2ph26`: Action comparison `oboga8` (661×400; compare individual instances, not the board).

## Scope and acceptance

Change only the recording action in [Sidebar](../../../src/components/app/Sidebar.tsx) and its recovery signal from [RecordingContext](../../../src/contexts/RecordingContext.tsx). While a cancelled start prevents manual restart pending native completion, show **Stopping…**, never **Ready to record.** Do not add a message or action. A live recording must remain stoppable after failed cancellation.

`Behind /` Navigation, Integrations, Developer, Scrollbar, Existing error and About are unchanged context. Keep the title bar, player, settings, upload, quit flow and automatic trigger policy intact. No superseded specs or external variant dependencies. Session ownership of deferred auto starts is a separate nonvisual fix.

## Screens and states

Windows, logical pixels at 100%, including the 40 px title bar. All frames support light and dark. Screens show just the sidebar crop at (12,52) in [Layout](../../../src/components/app/Layout.tsx).

| Item and state | Frame or variant ID | Logical size | How to reproduce | Expected result |
| --- | --- | --- | --- | --- |
| Default window | `40ms1m` / `1ajagi` | 800×600 → 224×536 | Release, Home, valid target, no detail, cancel startup and hold completion | Disabled at (12,399) within sidebar, 199×42 |
| Wide | `uyr7pj` / `2pew49` | 1200×800 → 224×736 | Same, with long combat watch detail | 199×78 at (12,563), two detail lines |
| Minimum and error | `6jjf7f` / `wfcc80` | 800×500 → 224×436 | Debug, live upload, watch setup failure, Stop acknowledged, target gone, scroll to bottom | Amber 191×78 at (12,197), existing alert below, no overlap |
| Ready, hover, pressed, keyboard focus | `9m4y7q`, `kgli0y`, `xldxdz`, `r541zy` | 191×42 | Idle with valid target; point, hold, Tab | Ready to record. Hover tint and lift, press shown before scale, focus ring |
| Starting, cancel available | `ibnsmv` | 191×42 | Hold start before cancellation | Starting… Cancel with loader |
| Live or retry Stop | `ir7bld` | 191×42 | Fail cancellation with session live at 684 s | Recording 11:24, rose dot, enabled |
| Recovery, pointer over recovery | `gy5cwi`, `lgofsv` | 191×42 | Hold accepted cancellation, move pointer over it | Stopping… with loader, disabled including hover |
| Short and long detail | `hntgv0`, `4l0ty9` | 191×62 / 78 | Set watch message to `Watching combat log`, then append ` (D:\WoW\Logs\WoWCombatLog-2026-04-04.txt)` | One line then two with ellipsis |
| Target lost, then idle | `4obczu`, `e8cj1f` | 191×78 / 199×78 | Lose window during recovery; confirm idle | Stopping… then Window unavailable, both amber and disabled. Second sample shows no gutter. |

Sidebar stays 224 wide. Subtract 1 right border, 24 padding and actual thin scrollbar (nominal 0–8). Button fills 199–191. Subtract 2 border, 32 padding, 16 icon slot and 8 gap: text starts at (+41,+11), with 141–133 available. Keep the 20 px single-line clipped header, not a wrapping label. The longer unchanged unavailable label may clip at the narrowest font metrics; retain its full accessible name. No unknown progress number or timer in recovery. Null detail takes no space. Otherwise add 4 and one or two 16 px lines. Preserve full detail in `title`, including unbroken paths. Line breaks in the frames illustrate clamping, not hardcoded copy.

Keep the bottom group in normal flow after flexible navigation. Debug precedes recording, then the existing alert with 8 gap, then About with 12 gap. Without an alert allow about 95 below the action. Longer errors wrap and extend the same sidebar scroll area, never cover the action or pin a footer. Keep upload Stop, Debug, enabled recording actions, GitHub and version reachable by scrolling. Do not autoscroll on status changes. Settings locks belong to the neighboring panel. Fullscreen hides the sidebar. N/A: no new panel, list, counts, menu, expanding input, dialog, empty result or retry button. Disabled recovery cannot take keyboard focus or press; the pointer can still hover. No inactive-window variant in the source.

## Implementation map

- Keep `motion.button`, `w-full rounded-sm px-4 py-2.5`, 1 px border, `disabled:opacity-50 disabled:cursor-not-allowed`. `$surface` represents `--surface-1`; `$ui` Inter approximates the [system stack](../../../src/index.css). Keep Segoe UI Variable Text/Segoe UI, `$sm` 14/20 medium and `$xs` 12/16 regular, `$muted` neutral-400. Do not ship design fonts, placeholder context icons or new tokens.
- Available: `$fill` emerald-500/12, `$over` emerald-500/18, `$edge` emerald-300/20, `$ready` emerald-200. Lost target: `$warn` amber-500/15, hover amber-500/20, `$warnEdge` amber-300/40, `$missing` amber-200. Keep source halos, rose live styles, `$ring` focus-visible ring-2 ring-white/45 and existing global focus rules. Use existing Lucide `LoaderCircle` 12×12 amber-300 centered in 16×20. No new React component.
- Recovery visible label `Stopping…` (U+2026); title and aria-label `Stopping recording`. Native disabled, `aria-pressed` follows actual `isRecording` (false in recovered-start wait). No new alert or reliance on a native tooltip appearing on a disabled control. Preserve `Start recording`, `Cancel recording start`, `Stop recording (11:24)` with dynamic time, and `Selected window is not running` for other states.

## Behavior

1. Start calls `startRecording()` → `start_recording`. Uncancelled startup stays cancellable via `stopRecording()` → `stop_recording` with the same session ID. Keep local Stop-in-flight protection. Cancellation during preparation alone needs no native wait. For a sent start, preserve cancellation through its reply; never infer idle before acceptance. A rejected start need not emit stopped.
2. Expose reactive, session-specific cancelled-start recovery. The current mutable `session.current.cancelled` alone cannot notify Sidebar. Do not use blanket `isFinalizing`, the local Stop promise, or a timer. Cover late acceptance after cancellation, cancellation during accepted watch binding, and accepted watch setup failure that signalled Stop. Do not flash readiness between local and context busy states. Once cancellation suppresses restart during recovery, it wins over idle and unavailable copy, even if the target changes. Keep the existing target tint and detail priority: missing window (`Choose the recording window again in Settings.`), watch status, auto configuration.
3. Keep disabled while the same accepted session awaits completion, including pending, failed or timed-out completion checks. Release on matching `recording-session` kind `stopped` or a current post-acceptance `recording_session_pending` result strictly `false`. Preserve the existing 1 s recheck and 15 s reply timeout. An old ID, untagged stop alone, `finalized`, Stop reply or save warning cannot unlock recovery. Idle is not proof of a save. Return to ordinary ready or unavailable unless a newer session owns the action.
4. A failed cancellation signal leaving capture live restores enabled Stop and existing error handling, not a permanent wait. Preserve normal acknowledged live Stop event-timeout behavior, including attempted manual restart and eligible queued start. No new trigger, replay or queue drain. Keep `lastError` ahead of non-recording `recordingWarning` in the one existing `role=alert`; no duplicate. See [recording](../../architecture/03-recording.md), [automatic ordering](../../architecture/07-auto-recording.md) and [D-12](../../architecture/12-decisions.md).
5. Keep native Enter/Space and click on enabled actions. Guard repeats synchronously and ignore activation during recovery, including key repeat and rapid clicks. No press feedback then. Preserve Tab/Shift+Tab order from Upload, optional live Stop and Debug through enabled recording to GitHub. Skip disabled controls. Do not move focus on completion or steal it from other controls.
6. Update recovery copy immediately in the existing non-recording slot. Keep [pressFeedback and contentTransition](../../../src/lib/motion.ts): enabled hover y −1, tap scale .98, live/idle opacity 200 ms cubic-bezier(.22,1,.36,1), no size animation. Loader rotates once per second linearly. With reduced motion use a static recovery loader, no transform feedback; do not rely on MotionConfig to stop CSS spin.

## Decisions

The user chose the disabled button and exact label, not a new alert. Retaining the target palette, half opacity and existing loader avoids changing layout or implying a save. The loader and verb distinguish progress from an unavailable window. The inherited disabled tint also dims detail; check legibility in both themes without changing unrelated controls.

## Verification

Use a Windows test profile with 100% display scale and WebView zoom. Only genuine Windows FloorPoV app captures with the real native recorder qualify. No mocks, test doubles, injected events, forced UI states or edited screenshots. Start on Home with a valid window, cancel during a real start and move the pointer off the button. Record the client losslessly through native completion to catch short waits. Keep the original and extract unscaled sidebar crops using the coordinates above. Capture `40ms1m` dark, `uyr7pj` light with a real long watch status, and `6jjf7f` dark with a real error and unavailable target. For minimum light capture just `wfcc80`. The table's messages are illustrative; use actual runtime text. Report missing evidence if the combination cannot be reproduced. Test doubles are for automated behavior tests only. Compare actual gutter width and line clamp, not illustrative navigation glyphs, spinner angle, version or exact Segoe line breaks. No new screenshot suite for unaffected neighbors. Compare individual controls against the listed IDs if their styling changes.

Functionally test repeated input, accessibility tree and focus traversal, reduced motion, matching and stale events, lost stopped plus true/error/false polling, watch failure, target loss, failed Stop and retry, normal Stop timeout, and no deferred auto start crossing sessions. Screenshots cannot verify these. Reopened the approved Mazok file and checked stamp 19: 0 failures, 0 warnings, 0 waivers at 224, 661 and Kit in both themes. No exceptions or open design decisions. App verification follows implementation.
