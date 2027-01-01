# Home recordings refresh

Source: [home-recordings-refresh.mazok](../../../design/home-recordings-refresh.mazok). The user approved this design in Mazok and in chat.

## Scope and acceptance

Home → Recent recordings has one `Refresh` button, including when results are visible. Keep the 28 px header button. Move its right border 8 px right to align with the Search input border. Remove the 24 px toolbar button, its focus hook and its place in the Tab order. Leave no empty actions wrapper or placeholder. Keep select all even with nothing selected.

This supersedes [recording-save-warnings.md](recording-save-warnings.md) for Home's two-button requirement, inset header coordinates, toolbar variants, action spacing, retry from either location, focus fallback, Tab order and related verification. Its warning, read, operation, scrolling and sidebar rules otherwise stand. Use the dimensions below rather than treating the old comparison crops as actual window interiors.

[HomePage](../../../src/components/app/HomePage.tsx) hosts [RecordingsList](../../../src/components/playback/RecordingsList.tsx). Only the latter needs a visual change. `Behind /` Home, page and library headings, media, splitter, Search, status messages, selection controls, results, warnings, scrollbars, update banner and delete dialog are unchanged context. Blank areas mask unrelated chrome and media. Do not change Game Modes, Sidebar Retry, Warcraft Logs, playback, storage or the backend.

## Screens and states

Recent recordings `p58c4p`, Edge cases `5ydd05`, Parts and states `lf9z2n`. Use both light and dark. Compare a control to its individual variant, not a scaled board.

| Item and state | Frame or variant ID | Logical size | How to reproduce | Expected result |
| --- | --- | --- | --- | --- |
| Header states | `tzwrhd` | 800×104 | Compare the six instances from left to right | Fixed layout slot in every state. |
| Rest | `03dy4c` / `ivvpyj` | 80×28 | Configure a folder | Neutral action with visible label. |
| Hover | `396149` / `l4m9id` | 80×28 | Point at Refresh | Lighter fill and text, 1 px lift. |
| Pressed | `ra9qj7` / `zjnlx6` | 80×28 | Hold primary pointer | Scale to .98 without moving neighbors. |
| Focus | `bev5hp` / `uztfqr` | 80×28 | Tab from splitter | 2 px ring outside border. |
| Disabled | `3xrfu6` / `6c49k6` | 80×28 | Unset folder | Half opacity, stationary icon, no activation. |
| Loading | `tuciou` / `kg9fka` | 80×28 | Hold a read | Disabled with rotating icon. Static snapshot shows phase zero. |
| Minimum · Home bottom | `x12fe4` / `aslckt` | 800×500 / 528×336 | Scroll Home to end and focus Home | Whole panel reachable. Outer focus stays outside the library. |
| Default · Home bottom | `qwzhr5` / `xbuh0j` | 800×600 / 528×336 | Scroll down and focus Refresh | Ring clears right gutter. |
| Wide · Home bottom | `mbmu0v` / `0nbotp` | 1280×800 / 1008×336 | Select two and scroll down | Same inset, not a fixed x coordinate. |
| No output folder | `tcveon` | 520×336 | Clear output folder | No Search or toolbar. `Choose an output folder in Settings to see recordings here.` |
| First read or retry | `3pjvfk` | 520×336 | Delay first read or retry without rows | Search stays available. Busy blank results, no stale error or guidance. |
| First failure · keyboard retry | `6q7n4u` | 520×336 | Fail first read, Tab to Refresh | Enabled retry above Search. One read error, no empty state even with a query. |
| Empty folder | `d7jr1s` | 520×336 | Successfully read an empty folder | Existing Home guidance and wrapping folder path. |
| No results · Search owns focus | `zxfatv` | 520×336 | Search for `Hollow Gate` | `No recordings match your search` and `Try a different title, zone, encounter, or file name.` No toolbar. |
| One recording | `vev151` | 520×336 | Return Ashen Vault, select none | Only select all above the row. No extra region Tab stop. |
| Two selected · start / End | `q17tsy` / `vys48y` | 520×336 | Select first two of four, focus results, End then Home | Only rows scroll. Northreach gives way to Mistfall Keep. Region ring excludes management. |
| Wide · reading known rows | `ctbhgt` | 1000×336 | Refresh with results | Keep query, selection and rows. Only the header shows read progress. |
| Known rows · read failed | `ztypwg` | 520×336 | Select one of two, fail read | Retain rows, disable Compare, return focus if owned. |
| Retry · Search owns focus / Recovered | `ma6agi` / `936zl0` | 520×336 | Focus Search during retry, type `Ashen`, remove that match before resolution | Search keeps focus and query as management disappears. |
| Selection boundaries | `lmdcpn` | 1000×150 | Compare zero, one, two and ten digits | No count at zero. Compare requires exactly two. |
| Long count and title | `74xbhj` | 520×336 | Stress with `1234567890 selected` and `The Unbroken Citadel of the Northern Watch` | Count fits, title truncates, warning remains readable. |
| Read and delete / playback / compare failures | `5ehksd` / `6jrhef` / `2qx6wc` | 520×342 | Fail a read, then the named operation | Read status first, independent operation status second. |
| Partial deletion | `dlxv8l` | 520×342 | Delete three, only one succeeds | `Deleted 1 recording, but 2 failed to delete.` Keep failures selected. |
| New operation failure during retry | `vg7qv5` | 520×336 | Fail Compare after starting a manual read | New message survives completion. |
| Wrap stress · enlarged action metrics | `1ci1f0` | 520×374 | Combine two statuses and synthetic large action text | Actions wrap together below count. Rows retain 112 px. |
| Recording · selection locked | `5cevg5` | 520×336 | Start recording, Tab to Refresh | Row actions locked, warnings readable. Recording alone does not disable Refresh. |
| Minimum · tall media at top | `fodj4y` | 800×500 | Set media to 330 px and scroll Home to start during update | Only 7 px of library visible. Scroll or Tab down to reach Refresh. Update stays above Home without intercepting input. |
| Minimum · delete confirmation | `wizmi4` | 800×500 | Delete two selected rows | Modal and backdrop take precedence over even the visible header button. Cancel owns initial focus. Close before retrying. |

### Geometry and collisions

[Layout](../../../src/components/app/Layout.tsx) at these widths uses a 40 px title bar, two 12 px insets, 224 px sidebar and 12 px gap. Home starts at (248,52). Outer width is window width minus 260: 540 or 1020. Inside the border, (249,53), width is 538 or 1018 and height is 434, 534 or 734. Subtract the actual Home scrollbar once for the panel width P. Window frames model a 10 px gutter, not a measured WebView guarantee. At 8 px the panel is 530 or 1010; with overlay scrollbars it can use the whole interior. **520 and 1000 are conservative component crops**, not window measurements.

- Library `iw0848`: 1 px top border, 12 px vertical and 16 px horizontal padding. Header `1omrn9` at (16,13), height 40. Center `q0he2g` vertically at y=19. At rest its right edge and Search `hcgczk` right edge are P−16. Search starts at (16,89), height 38. At 520 the action starts at x=424, not 416. At minimum in `x12fe4` the action is (681,170), Search (265,240), both end at x=761. Compare layout borders, not focus paint or transformed press bounds.
- Home scrolls independently of results. Keep 52% starting media height clamped to 320 through max(320, rounded 66%), 12 px splitter and growing Home header. Do not make Refresh sticky. At Home end a 336 px panel starts at y=151, 251 or 451. Taller content moves that start upward. Fullscreen retains existing behavior.
- Search is single-line. Long input scrolls horizontally within it. No expanding field, new overlay or menu. Status lines start at y=135, each 16 px plus 8 px below. Management `qmiz3y` takes 31 px plus 4 below. Its left group and actions share the line if their widths plus 8 fit. At 488 available, ten digits measure 147 plus 8 plus 272, so they still fit. `1ci1f0` forces 337 px of actions with 17 px specimen text only, not a new app size. Wrapping adds 32 px. No count cap or unknown value: the count comes from the current selection, not an optional server total.
- Results `9n9382` start at y=170 normally, 194 after one status, 218 after two or 250 after two plus wrap. Keep at least 112 px, growing the panel beyond 336 when necessary. Rows use P−32 minus their own stable gutter. At 520 with a 10 px gutter, 478 px rows and 216 px content scroll in 154 px. Cropped edges represent offscreen rows. Do not clip actions, warnings or the final delete target permanently. No interaction states for passive statuses, no alternate button label, toggle or toolbar fallback.

## Implementation map

- Keep `Recent recordings`, `Your latest sessions across Mythic+, raid, and PvP.`, `Search`, `Search by title, zone, encounter, or file name` and the Home empty message unchanged. Remove only header `pr-2` and toolbar Refresh. Render the right actions group only for positive selection. Preserve `Clear`, `Compare`, `Delete selected` and the existing conditions on management.
- Use the existing native `motion.button` type `button`, accessible name `Refresh`, `h-7 min-w-20`, `px-2`, `gap-1`, `rounded-sm`, 1 px border, centered 14 px Lucide `RefreshCw` and 12/16 regular label. Keep `REFRESH_BUTTON` and `pressFeedback`. No new React components, fonts, assets or app tokens.
- [Theme](../../../src/index.css): `$surface` approximates `--surface-1`, `$ui` models Windows Segoe UI Variable Text with Segoe UI. `$field`, `$line`, `$ink` map to black/20, white/20, neutral-200. `$over` and `$bright` are white/10 and neutral-100. `$ring` is white/45, focus-visible ring-2 with outline suppressed. `$error` is red-300. Keep light remaps, disabled opacity-50 and not-allowed cursor. Native controls, row metadata and backdrop blur are illustrative.

## Behavior

Click, Enter or Space requests one read. Keep `preventRepeatedRefresh` for repeated Enter and Space, including after focus returns. Disable while loading or without an output folder. Keep `aria-busy` on `Recent recordings`. No separate retry control. `refresh` clears old operation feedback and calls `loadRecordings`, never the failed operation. [useRecordingsList](../../../src/hooks/useRecordingsList.ts) guards active scans, retries missing subscriptions and invokes `get_recordings_list` with `folderPath`. Keep the separate 15 second subscription and five minute read limits, stale reply protection, folder reset and deleted-path filtering. Preserve `recording-stopped`, `combat-log-imported`, Home-only `save-warnings-changed` and revision reconciliation.

Clear read feedback when scanning starts. On rejection or expiry show `Could not load recordings from the output folder.` Keep known rows from this folder. Show empty guidance only after success. Keep separate `role=status` messages: `Could not load the selected recording.`, `Could not load the selected recordings for compare.` or `Could not delete the selected recordings.` Preserve exact partial counts and singular/plural handling. New operations clear only previous operation feedback. Background reads never clear operation failures. No rollback of successful deletions.

Retain `headerRefresh = useActionFocus(isLoading)` and remove `toolbarRefresh`, not the shared fallback API. Return focus only if Refresh owned it before disabling and focus did not move. Never take focus from Search, a dialog or another control. Tab and Shift+Tab traverse enabled controls: Home if overflowing, player, splitter, Refresh, Search, select all, Clear, Compare, Delete selected, overflowing results, then row controls. Skip absent or disabled controls. Home and Recent recordings use tab index 0 only for real overflow, otherwise −1. No focus on errors.

Preserve [Motion defaults](../../../src/lib/motion.ts): hover y=−1, tap scale .98, no new gesture timing. Tailwind color transition 150 ms, CSS `animate-spin` one second linear loop during loading only. Keep `MotionConfig reducedMotion="user"` for transforms. It does not disable CSS spin. No new animation or reduced-motion policy.

## Decisions

The user chose a single aligned header action and unchanged behavior. Reuse its permanent position so filtering and selection cannot remove the retry target. The two crop widths and synthetic wrap case test tighter space than the modeled Windows layout. No product decision remains open.

## Verification

Reopened the saved Mazok document in review at stamp 30. All 27 boards and four sets present. Checks at 520, 800, 1000 and 1280 and Kit in light and dark: 0 failures, 0 warnings, 0 waivers. Four complete sets. No open threads. These are design checks, not app captures or runtime measurements.

1. Before and after implementation, use a disposable Windows profile, both themes, 100% scale and zoom, and each window above. Save real foreground captures outside Git. Record actual client width, both gutters, panel and button/input border rectangles. Capture Home top and end, inner start and end, selection, focus, pending and failures. Compare equal logical sizes and matching states. Verify the header action count is always one, including with results.
2. Use Ashen Vault, Stone Watch, Northreach and Mistfall Keep, with warnings on the first, second and last. Exercise zero, one, two and many selections, long unbroken titles, a long query, recording lock, the splitter, dialog cancellation and the final row. Check keyboard reachability and no horizontal panel scroll.
3. For first failure replace a disposable configured directory with a regular file while closed. A missing path alone can return empty. Restore the directory and retry. Test retained failures in a mounted library, double clicks, held keys, delayed success, expiry, listener recovery, folder changes, background updates, partial deletion and focus movement while pending. Verify calls and focus programmatically, not from pixels.
4. Implementation follow-up: replace two-button expectations and toolbar indices in [SaveNotice.test.ts](../../../src/components/app/sidebar/SaveNotice.test.ts) and obsolete wording in [playback](../../architecture/08-playback.md). Retain [read tests](../../../src/hooks/useRecordingsList.test.ts) and [storage](../../architecture/09-storage.md) and [migration](../../architecture/14-migration-plan.md) contracts. No implementation or live validation is part of this design pass.
