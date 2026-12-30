# Sidebar alert wrapping

Source: [sidebar-alert-wrap.mazok](../../../design/sidebar-alert-wrap.mazok), approved by the user in Mazok. Screens `lvmfqd`, Edge Cases `cn613x`, Parts and states `ocxccy`. All frame and instance IDs below belong to this file.

## Scope and acceptance

Change only how the message inside the existing [Sidebar](../../../src/components/app/Sidebar.tsx) recording alert wraps. Keep ordinary words together when they fit. Make the entire runtime string readable, including uninterrupted paths, individual long tokens and trailing error codes. No horizontal scrolling, spill past the rose border, clipping, ellipsis, hidden text or separate message scroller. The paragraph grows down in the existing vertical flow.

`Behind /` navigation, Upload and optional live Stop, Debug, recording action and detail, scrollbar and About are unchanged context. No superseded specs. The existing error in the recording-stop-recovery design (`6jjf7f` / `d3mxds`) was illustrative context, not an alert variant. Do not change that design, spec or button.

## Screens and states

Windows at 100%, light and dark. Window dimensions include the 40 px title bar. [Layout](../../../src/components/app/Layout.tsx) places the sidebar at (12,52). Dimensions below are logical px. In scrolling examples, manually scroll to the bottom.

| Item and state | Frame or variant ID | Logical size | How to reproduce | Expected result |
| --- | --- | --- | --- | --- |
| Sidebar alert / Message | `atutbv` | 189×58 example | Show an error or eligible warning | One paragraph with one fixed icon |
| Alert comparison | `5mtm78`: prose `k7iy7x`, narrow path `uxg4zs`, wide path `aqwyoh` | 649×254 board; 189×58, 189×178, 199×158 | Compare prose and the path below with 10 or 0 px gutter | Natural prose breaks; path wraps within the token only where necessary; suffix visible |
| Minimum stopping | `1arzt9` / `njuwnr` | 800×500 → 224×436 | Watch failure during recovery, target gone, Debug visible | Disabled `Stopping…` with two detail lines occupies 78 px; 8 px gap before alert at (12,163) |
| Minimum ready | `mr74sc` / `z7rbbh` | 800×500 → 224×436 | Same error after completion with valid target | 42 px ready action, same gap and alert bounds |
| Default sidebar | `xhknpn` / `6emyf6` | 800×600 → 224×536 | Long error with Debug; optional live Stop illustrated | 189 px alert beneath action; earlier controls remain reachable |
| Wide sidebar | `c9srcr` / `dxezuh` | 1200×800 → 224×736 | Long error, release without Debug, no gutter | 199 px alert, footer below |

At the [minimum window](../../../src-tauri/tauri.conf.json) and above, sidebar width is 224. Subtract 1 right border, 24 horizontal padding and the actual 0–10 scrollbar gutter: alert width 189–199. Subtract 2 border, 20 padding, 14 icon and 6 gap: text width 147–157. Icon origin (+11,+11), text (+31,+9). Maintain 8 vertical padding and 20 line height. Heights and breaks are examples, not limits. Even a message taller than the viewport must be readable by scrolling the sidebar from beginning to end.

Keep Upload, optional Stop, optional Debug, action, alert, then About in document order. The footer divider follows the alert by 12 px. No sticky layer or overlap. Earlier items can scroll out of view; enabled controls and GitHub remain clickable and keyboard reachable, with the version below. The recording detail retains its own two-line clamp. Unavailable with detail takes no more space than the stopping example. Fullscreen hides the sidebar. No adjacent expanding input, menu or overlay belongs to this alert.

## Implementation map

- Keep `p[role=alert]` with `mt-2 rounded-sm border border-rose-300/30 bg-rose-500/10 px-2.5 py-2 text-xs leading-5 text-rose-200`. Keep `inline-flex items-start gap-1.5` and the existing decorative Lucide `AlertTriangle` with `mt-0.5 h-3.5 w-3.5 shrink-0 text-rose-300`, `aria-hidden=true`.
- Allow the text span to shrink and wrap intrinsically, e.g. Tailwind `wrap-anywhere` (`overflow-wrap: anywhere`) with `min-w-0` as needed. Avoid `break-all`, hard breaks, string transforms, fixed widths, overflow masking or global CSS changes.
- `$surface` represents `--surface-1`; `$edge`, `$fill`, `$icon`, `$message` represent the rose classes above. `$ui` is an Inter proxy for the [existing system stack](../../../src/index.css), Segoe UI Variable Text/Segoe UI on Windows. Keep 12/20 regular, native theme variables and paragraph wrapping. No new tokens, dependencies, assets or React components in the app.
- No new UI copy. Prose specimen: `Cannot create a file when that file already exists.` Path specimen: `Failed to prepare combat log directory 'D:\Sandbox\WinterExpeditionCaptureArchive\_retail_\Logs': Cannot create a file when that file already exists. (os error 183)` Illustrative line breaks in Mazok are not characters to insert.

## Behavior

Preserve the exact guard `lastError || (!isRecording && recordingWarning)` and text `lastError ?? recordingWarning` from the recording context. An error can show during recording and takes priority. Warning alone appears only outside recording. Keep one alert, update in place, remove it and its gap when the guard becomes false. Do not change upstream events, reset or recovery policy.

N/A: this is passive feedback, not a clickable or focusable control, panel or list. No hover styling, pressed, focused, disabled, loading, busy, retry, empty shell, counts, unknown placeholder or truncation state. No action, repeat handling, rollback, timer or command. No new animation under either motion preference. No focus transfer, extra Tab stop or forced autoscroll. Preserve native keyboard traversal, skipping disabled controls.

## Decisions

The user requires one rendering for errors and warnings and no neighbor changes. The path exercises both long unbroken text and a readable prose suffix. Width examples use the actual gutter range rather than assuming an 8 px scrollbar. As approved by the user, only the **illustrated** `Behind / Stopping` title and detail have stronger contrast for Mazok readability. Keep the app button's `disabled:opacity-50`, styling, dimensions and spacing unchanged. Context glyphs are illustrative. No open decisions.

## Verification

Reopened the approved file and checked stamp 19: 0 failures, 0 warnings, 0 waivers at 224, 649 and Kit in light and dark. No open threads. All five boards rendered in both themes. App verification follows implementation.

1. In an isolated Windows FloorPoV profile at 100% display scale and WebView zoom, select only your own silent test window. Use a disposable long path ending in `_retail_` with an ordinary file named `Logs` inside it. Configure combat log watching there. Start a real capture so watch setup fails after acceptance. No accounts or live uploads. Use actual OS text and retain the original app screenshots. No mocks, injected or forced states, edited screenshots or personal paths.
2. Capture the long alert at 800×500 in both themes. Check at 800×600 and 1200×800 for reflow and a wider text column when the gutter disappears. Compare the alert itself against the corresponding instance, not the board or unrelated controls. Use the genuine surrounding state; no need to stage recovery or live Stop. Check the icon, insets, every path character and suffix. Allow system-font line breaks. Scroll vertically to inspect both ends and footer access. Report missing evidence rather than simulating it.
3. Separately test the guard: error alone, both messages, warning alone while idle versus recording, and clearing. Verify exact text, one or zero alerts, unchanged focus and Tab order, no forced scrolling, ordinary prose and an oversized token. Confirm sidebar scroll width does not exceed client width. Pixels alone do not prove these behaviors.
