# <Feature>

Source: `design/<slug>.mazok` · approved frame names and node IDs: <list>

## Scope and acceptance

Describe the requested action and outcome. Name the changed components and the unchanged
`Behind /` context. Identify any superseded specs.

## Screens and states

| Item and state | Frame or variant ID | Logical size | How to reproduce | Expected result |
| --- | --- | --- | --- | --- |
| | | | | |

For each changed item, map every applicable state to visual evidence. Reuse shared variant
IDs and link the `Parts and states` page when present. For an impossible state, write
`N/A` with the concrete reason (e.g. the control disappears instead of becoming disabled).
A missing mockup or an untested state is not an exclusion.

| Item | Required visual states |
| --- | --- |
| Interactive element | Default, hover, pressed, focused, disabled |
| Panel | Empty, loading, populated, error; busy and retry where relevant |
| List | Zero items, one item, many items, overflow |
| Screen | Minimum supported window from `src-tauri/tauri.conf.json` and resulting panel size |
| Content | Relevant boundaries, long labels, unknown values and truncation |
| Adjacent UI | Overlays, expanded fields and other potential collisions |

Specify dimensions, anchoring and resizing. For each collision risk, record the combination
of states, what stays visible and clickable, and which layer takes precedence.

## Implementation map

Map named tokens, assets and controls to existing Tailwind utilities, theme variables and
React component paths. Identify new components explicitly. Include exact UI copy.

## Behavior

Describe when the component appears, changes and disappears. Define thresholds, repeat
input while busy and reset conditions where relevant. Map each action to local state or
a typed Tauri command/event. Specify feedback, failure, rollback, focus order, keyboard use,
accessible names, motion timing and reduced motion where applicable.

## Decisions

Separate user requirements from designer choices. Explain why each significant choice fits
this feature, including any new tokens or components. Flag unresolved product choices.

## Verification

List reproducible data, viewport, scale and screenshot steps for the affected app states,
plus functional checks for behavior not visible in screenshots. Record Mazok check results,
approved exceptions and any blocking questions.
