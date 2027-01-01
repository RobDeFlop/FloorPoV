# Game mode labels in Recent recordings

Source: [game-mode-badges.mazok](../../../design/game-mode-badges.mazok). Direction C selected in thread `zqmsox`. The user approved direction C after designer review. Start with `flc2y3` and `cu37va`.

## Scope and acceptance

In [Home](../../../src/components/app/HomePage.tsx#L151) → Recent recordings, replace the drive icon with a fixed, left-aligned text slot. Show “M+”, “Raid” or “PvP”. Leave the slot empty when the mode is unknown. Remove the trailing badge. Titles and their warnings start at the same position in every row. The mode stays visible without hover and remains part of the playback button's accessible name.

Change only the unscoped [RecordingsList row](../../../src/components/playback/RecordingsList.tsx#L518) and the [EntryWarning](../../../src/components/playback/RecordingsList.tsx#L48) indent. This is the only mode badge host. Preserve scoped list icons and titles, Game Modes, Warcraft Logs, categories, roles and status badges. No new badge surfaces, sorting, filters or actions.

`Behind / Recording` (`75iq02`), library, results, checkbox, playback, file details, delete, focus and warning content are context. Blank areas mask unchanged chrome, controls and media. Keep the approved [single header Refresh](home-recordings-refresh.md), not a second toolbar action. Source at `e5d2b2c` still has two refresh hooks. This task does not implement that separate change. Keep [recording save warnings](recording-save-warnings.md) except for the title-aligned indent here.

This replaces the previous pill proposal. The **Leading mode** set is the implementation reference. The older `Game mode` set and Archive · Comparisons only (`o1t7qm`, boards `5dy94m` and `ntxk64`, including C `265hha`) document the choice only. Do not copy their positioning workarounds, icons or pills.

## Screens and states

All sizes are logical px. Use dark and light. Parts and states `2mwrhl` pairs the themes. Compare individual labels at actual size, not the scaled board. The samples beside the headings are a comparison key, not another app surface.

| Item and state | Frame or variant ID | Logical size | How to reproduce | Expected result |
| --- | --- | --- | --- | --- |
| Mode comparison | `flc2y3`, dark `zdzmcy`, light `dib4mb` | 1056×176 | Mix three modes | Same column, unchanged chronology |
| Mythic+ ready / locked | `yhj89x` / `vkfa5i` | 28×16 | Frostgate, key 9 | Violet “M+”, accessible “Mythic+” |
| Raid ready / locked | `59d0b9` / `iq3ml9` | 28×16 | Cinder Hall, Veyra, `raid` | Gold “Raid” |
| PvP ready / locked | `kdgvqk` / `kk9s2r` | 28×16 | Ash Arena, `pvp`, no encounter | Coral “PvP”, title “Ash Arena · Match” |
| Unknown, either host state | `ppoiiw`, `tqz2h0`, `vv5yu7` | 28×16 slot, 478×36 rows | Omit category, key and names | Blank slot, “Session”, no mode announcement |
| Minimum · Home end | `iltik3`, results `8xxj70` | 800×500 → 528×336 panel | Scroll Home to the end with both warnings | Title truncates, mode stays whole |
| Default · Home end | `rw38w8`, results `avl1sp` | 800×600 → 528×336 | Load Frostgate | Emerald current row, violet label |
| Wide · Home end | `sabm2s`, results `eb35zi` | 1280×800 → 1008×336 | Frostgate Depths of the Shattered Mountain · +12 | Full example title, details at right |
| Narrow · One match | `kgww6e`, `lhbxs9` | 520×68, row 478×36 | Filter to StormwatchCitadelOfTheNorthernPass | Unbroken title ellipsizes |
| Narrow · Row states | `cu37va` | 520×344 | Populate six recordings | Full stack before viewport clipping |
| Playback focus, both warnings | `t48b1n` | 478×72 | Tab to long key with 123.45 GB · 12/31/2026, 11:59:59 PM | Ring surrounds label, title and warnings |
| Hover / press | `vwtv6r` | 478×36 | Point at or hold down on PvP | Row hover only, no extra pressed paint |
| Selected / selected hover | `81ep9l` / `z43ebf` | 478×56 / 478×36 | Check a raid with incomplete video, hover a checked key | Checkbox and border retain selection colors |
| Loaded, active or compared | `u3pwq4` | 478×56 | Compare PvP with missing combat data | Current styling takes precedence over selection, warning below |
| Narrow · Scrolled results | `zhj2ru`, viewport `m86d7r` | 520×144, viewport 478×112 | Wrap management or grow feedback, scroll to checked raid and next match | Both warnings fit, next playback and delete reachable |
| Parent lock comparison | `2xrhyn` | 1056×48 | Disable playback | Compare final ink after one 60% layer |
| Narrow · Recording lock | `4z06ei`, `6x9d3y`, `cruge2`, `dyv7wx`, `vv5yu7` | 520×224 | Start recording with warned key, checked raid, current PvP and unknown | Labels dim without moving, warnings stay at full opacity |

**Window versus component.** [Windows bounds](../../../src-tauri/tauri.conf.json) and [Layout](../../../src/components/app/Layout.tsx) give Home an interior starting at (249,53), respectively 538×434, 538×534 or 1018×734. Panel width P is interior width minus the Home scrollbar. The boards assume 10 px for each scrollbar gutter, not a measured Windows constant. Example panel tops are y=151, 251 and 451. Header, search and management occupy 170 px here. The results viewport is 154 px high in these examples, at least 112 px when management or feedback grows. Do not pin these coordinates.

Row width R = P − 32 px panel padding − stable results gutter. Examples give 486 or 966 px. The 520 px stress crop is component space, not another supported window. It gives R=478. Playback starts at row x=37 and spans R−70. The inner line starts at x=47 and spans R−90. Reserve 28 px for mode, 8 px to title and at least 8 px before nonshrinking file details. In `t48b1n`, 388 − 28 − 16 − 212 leaves 132 px for the title. Only the title truncates. Keep its full `title` attribute, existing `sm` viewport breakpoint and clock. Do not hardcode the ellipsis or date width. The key level can disappear at the end of a long title.

Keep the 22 px minimum label line, 36 px normal row and 4 px between rows. Center the slot on the label line, not the whole warned row. Start warnings 4 px below, indented 36 px from the inner edge to title x=83. Use 16 px each: “Incomplete video” then “Combat events may be missing”. One warning gives 56 px total, two give 72. Keep 24 px checkbox and delete slots and the playback button's 2 px focus ring.

Search, feedback and management remain outside the results scroller. Scroll to reach obscured rows. No expanding field, menu or popover anchors to the mode. Delete confirmation takes precedence over all rows and traps focus. No list action is reachable through it. Preserve cancel, focus return and the existing fallback if a row disappears.

## Implementation map

In [RecordingsList](../../../src/components/playback/RecordingsList.tsx#L579), use a passive `w-7 shrink-0 text-left text-xs leading-4 font-normal` span in the former `HardDrive` position for Home. Keep `gap-2`, `min-w-0` and `truncate`. Use `pl-9` instead of `pl-[22px]` on Home warnings. No new React control or asset. Segoe UI on Windows, 12/16 px, weight 400, normal tracking and case. No fill, outline, padding, caps, reveal or tooltip on the mode.

Map `$slot` to 28 px and `$warningIndent` to 36 px. Add mode-only variables `--mode-{key,raid,pvp}-{quiet,lock}` to `:root` and `:root.theme-light` in [index.css](../../../src/index.css). Do not retint global accents. Values below are ready / locked **before** compositing.

| Mazok tokens | Dark | Light |
| --- | --- | --- |
| `$key/quiet`, `$key/lock` | `#BAA4E2` / `#F1E7FF` | `#65458F` / `#220044` |
| `$raid/quiet`, `$raid/lock` | `#D7B876` / `#FFF1C2` | `#795610` / `#180A00` |
| `$pvp/quiet`, `$pvp/lock` | `#E79F96` / `#FFE6E2` | `#993F36` / `#290000` |

Use `group-disabled` to switch the ink. Keep `group-disabled:opacity-60` once on the parent line. Do not dim the mode again. The locked frames simulate that composite on each mode and use readable proxies for unchanged titles and dates. Preserve native checkbox, Lucide controls and their existing disabled rules.

## Behavior

Keep [inferRecordingMode and getRecordingDisplayTitle](../../../src/utils/recording-title.ts) unchanged. A numeric key wins over category. Trimmed `mythicPlus` and `mythic-plus` map to Mythic+, `raid` to Raid and `pvp` to PvP. A venue alone or literal `arena` without a key does not imply PvP. Unsupported or absent modes leave the slot empty. A supplied `gameModeContext` bypasses this treatment entirely.

Keep the existing `aria-labelledby` target. Hide the visual short code from assistive technology and include the full [formatEncounterCategory](../../../src/utils/format.ts) text once with `sr-only` inside that target for known modes. Preserve the full title and file details, `aria-current` and separate warning `aria-describedby`. No new focus stop, role or shortcut. Tab order stays checkbox → playback → delete. Enter or Space on playback activates the button. Clicking the label or empty slot follows the same handlers as the title.

Keep [useRecordingSelection](../../../src/components/playback/useRecordingSelection.ts) and its suppression of duplicate clicks: plain activation calls `handleLoadRecording`, Ctrl/Meta toggles, Shift selects a range and Ctrl/Meta+Shift adds a range. Keep checkbox selection and delete confirmation separate. `isActionLocked` guards selection and playback during recording, recording load, confirmation, deletion or video load. Ignore repeated activation while locked. Restore ready ink on unlock, including failure or cancellation. Keep host feedback, retry and focus recovery.

Independent mode hover, press, focus, selection, disabled input, count, loading, error and retry are N/A: this is synchronous display text. A new panel or list state is N/A. Zero results, initial loading and errors without rows render no slots. During refresh or a failed read with retained rows, keep their current labels. Recompute from the next rendered data. No mode-specific local state, Tauri command, event, failure, rollback, timer or animation. Keep host motion and reduced-motion behavior.

## Decisions

The user selected C after finding the old badges too large relative to titles. The fixed start makes mixed modes comparable without changing chronology or row density. Text distinguishes them without relying on color. The tradeoffs are losing the repeated local-file icon and assuming familiarity with “M+”. The accessible name stays “Mythic+”. The 28 px slot fits all three labels, and the locked colors compensate for parent dimming. No other product decision is open.

## Verification

1. On Windows at 100% display scale and WebView zoom, capture each window size in both themes at Home end. Record actual gutters and compare the results area. Capture the 520 px component crops separately. Verify contrast of at least 4.5:1 on the illustrated surfaces, including locked labels.
2. Use the table fixtures plus conflicting category and numeric key, both key spellings, unknown category, an arena with and without `pvp`, and long localized file details. Check zero, one and overflowing results, retained rows on failure, both warnings independently and together, and no new marks in scoped lists.
3. Check keyboard, screen reader names, pointer modifiers, compare, recording lock, delete/cancel, scroll reachability and focus recovery. Confirm that no interaction shifts the title or exposes a second mode label.
4. Mazok checked 520, 800, 1056, 1280 and 1498 px and the kit in dark and light: 0 failures, 0 warnings, 0 waivers. Three sets complete, including context and archive. No approved exceptions. These are design checks, not app captures or runtime input tests.
