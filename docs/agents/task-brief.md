# Task brief: <short title>

Keep this brief in the task context, not a tracked progress file. Pass it to every role.
Update it after decisions or a design handoff. Preserve earlier criterion IDs.

## Goal
What must be true when this is done, in two or three sentences. Why it is needed.

## Documents
Section <n> of docs/architecture/<document>.md. Decisions that bear on it: <D-n or T-n>.
List relevant rules under .claude/rules/ and distinguish proposals from accepted decisions.

## Scope
Crates and files expected to change. New files or crates expected to appear.
Starting commit, untracked files and existing edits to protect. Gate mode and targeted checks.

## Acceptance criteria
Each one checkable, with how it is checked:

1. C1: <expected behavior> — checked by <test name | gate | reading X | manual check Y>
2. C2: <failure or boundary case> — checked by <test or precise manual procedure>

## Out of scope
What this task deliberately does not do, especially things that sit right next to it.

## Constraints
The hard constraints from AGENTS.md that bear on this task, and anything specific: public API to keep stable,
formats to match, performance budget.

## UI task
no | yes — spec: docs/design/specs/<feature>.md
List states, inputs, viewport sizes and collision cases.

## Assumptions
Decisions made without asking the user, so the reviewer and the user can see them.

## Cannot be verified here
Criteria that need a device, a screen, a GPU or a second machine, and what stands in for them in this loop.
Name criterion IDs and remaining live checks. Mocks cannot prove hardware behavior.
