# Using Pi for FloorPoV

Start Pi from a trusted checkout with the project dependencies installed.
Use `/reload` after changing extensions or prompts. Check `/subagents-models`
for the worker, reviewer, designer and scout. The list shows defaults. The
[dev loop](../../.pi/prompts/dev-loop.md) selects reasoning per launch.

## Choose a workflow

**Investigation only.** Ask in chat: "Trace the duplicate stop event. Read only.
Show the call path and likely failure conditions. No commits or PR."
Do not use the development loop for a question.

**Bug fix.** Include reproduction steps, actual and expected behavior, version
and sanitized logs. Example:

```text
/dev-loop Bug: double-clicking Stop starts two saves. Expect exactly one.
Reproduce it and add a regression test. Keep the existing UI. No live capture.
```

**Feature.** Say what should change, what must stay stable and what counts as
success. Example:

```text
/dev-loop Add a duration filter to the recordings list. Support keyboard use,
reset and empty results. Keep it local to this view. Do not edit recordings.
```

**Measurement.** Attach sanitized results and version information. Example:

```text
/skill:spike-report Document these 60 FPS NVENC measurements.
Separate observations from assumptions. Do not start a recording.
```

This creates a [trial report](../spikes/README.md), not permission to access
devices. Ask for explicit approval before opening a visible test window,
recording, playing audio or using a camera.

## What to expect

1. The lead checks decisions and prepares a [brief](task-brief.md) with a starting
   commit, scope, exclusions and evidence for each criterion. It proceeds unless
   a decision is missing.
2. For visible changes, choose a direction in Mazok. A missing spec blocks UI work.
3. The worker implements, tests and reports the gate results. Its edit hook reports
   source limit violations. It cannot undo edits or observe shell writes.
4. A fresh reviewer inspects the full change independently. It uses `git_status`,
   `git_diff`, `git_show` and `quality_gate`, not a shell. The gate runs in a
   disposable copy, not a security sandbox. Run only trusted changes.
5. The same worker usually receives fixes. A higher reasoning level requires
   a new session and handoff. After three review rounds the lead reports any
   remaining blockers instead of starting another round.
6. The designer checks actual UI screenshots against the spec. Missing evidence
   stays pending. Nonvisual work skips both design steps.
7. The lead reruns checks, commits, pushes and follows the PR. Only the lead
   manages Git and GitHub. Merging and releasing require separate approvals.

## Run checks from the repository root

```powershell
bun run check -Changed
bun run check -Frontend -FrontendTest src/utils/auto-record-policy.test.ts
bun run check -Backend -Test tray_quit_queued_during_hide_runs_once_after_the_hide
bun run check -Full
```

Use focused tests while iterating. A filter matching no executed tests fails.
Use the [unfiltered gate](../architecture/11-quality-and-release.md) before approval.
SKIP does not mean PASS. See [source limits](../../.claude/rules/clean-code.md)
for handling existing exceptions.

## Setup and troubleshooting

- Use Pi with `pi-subagents`. The project supplies the role files, native edit
  hook, reviewer tools and spike skill. The designer also needs Mazok MCP.
- For automatic rule loading enable `extensions/claude-rules.ts` in the
  `pi-code` package extension list (tested with 1.10.5). Approve the project
  only after inspecting its files. Child sessions must still read the relevant
  rules directly. Do not also enable the Claude hooks bridge for this hook.
- If the reviewer lacks a tool, check the project role and its
  `subagentOnlyExtensions` path. Do not grant a general shell as a workaround.
  Missing assets, blocked tests and unavailable tools must be reported.
- If the loop stalls, inspect the open finding IDs and evidence before revising
  the brief. Keep unrelated changes and active branches intact.

## Reference and differences

Adapted from [Parties](https://github.com/Parties-App/parties/tree/c811b08472362daabc976a6831ae0248df999698/.claude)
under its [MIT license](parties-license.txt). The brief keeps all nine sections.
Pi roles replace Claude agents. A native Pi hook and the Claude settings entry
share one PowerShell checker. FloorPoV uses React, Tauri and Mazok, checks the
selected suites before merge and keeps real screenshot verification mandatory.
The gate chooses by area rather than Parties package names. Its optional filters
accept test names or files instead of arbitrary command arguments. The loop
preserves the PR branch and cleans up only disposable work it owns.
