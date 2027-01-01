---
description: Run FloorPoV design, implementation, independent review and visual verification with Pi subagents.
argument-hint: "<task>"
---
Run the following task through the FloorPoV dev loop. I authorize delegation for this task.

Task: $ARGUMENTS

If the task is empty, ask for it and stop. You coordinate, make no design or source edits,
and retain final acceptance. Follow `AGENTS.md` and the `pi-subagents` skill. Use `subagent`
with fresh context for initial launches in this checkout, one child at a time. Wait for each result.
Pass paths, criteria and prior decisions explicitly. Resolve questions from the brief,
code or agreed decisions. Relay remaining product decisions to the user before continuing. Follow the agent workflow in `AGENTS.md`. Only you manage branches, commits,
pushes and PRs. Tell each child to use Git and GitHub only for reading.

For large tasks (multiple independent behaviors or a brief too long for one screen),
announce the split and run steps 1–7 for each independently testable change in order.
Never run overlapping writers. If another authorized task runs concurrently, isolate
worktrees and build outputs. Limit concurrent builds to two.
Treat reports as claims. Check the actual files and gate summary. If a child fails or
returns unusable output, report it and retry safely or stop. Never invent results.
Allow at most three reviewer rounds per change, including visual fixes. Stop and report
if another edit would require a fourth review. List achieved criteria, unresolved IDs
and why the loop stalled (scope, unclear requirement or unsuitable approach).
Otherwise continue through all changes.

Use the configured roles and respect the user's model choices. When a fix
fails, return the case and evidence to the worker. If the same defect persists,
reassess the approach before another attempt. Count all reviews against the
same limit.

## Run the change

1. **Brief.** Before launching any child, fill out `.pi/brief.md` in context.
   For an issue, start from its current body, relevant comments and linked decisions.
   Follow docs/agents/issue-tracker.md. Map each requirement to a criterion and
   link the issue in the brief. If unavailable, report the gap rather than guess.
   Read the owning architecture pages, relevant `.pi/rules/`, code and decisions
   yourself. Compare the request with `docs/architecture/12-decisions.md` and user
   decisions. Flag contradictions and ask before proceeding. Record HEAD's full hash,
   existing diffs and untracked files. Protect unrelated work.
   Derive testable criteria from the request and documents. Name a check for each.
   For bugfixes record reproduction, expected vs actual and a regression check.
   For features record affected behavior, failure cases and exclusions.
   Group unresolved questions that affect the outcome. State other assumptions and
   share the short brief without waiting for approval unless a decision is required.
   For a new or changed visible layout, control or interaction, include
   the UI stages below. Skip both for backend, copy-only or other nonvisual changes.
2. **UI design.** Confirm missing Mazok brief details together: direction or references,
   screens, widths, platform, inputs and scope. Propose desktop, pointer and keyboard.
   Distinguish the window sizes in `src-tauri/tauri.conf.json` from the space available to
   the component. For a single control, propose a feature-sized kit, its surrounding context
   and likely edge cases. No app-wide design is required. Agree on a kebab-case slug.
   Ensure `design/` exists (`mkdir -p design`). Give `designer` the absolute
   `design/<slug>.mazok` path and brief. Present alternatives for new screens. Require READY,
   a saved and checked design, resolved decisions and a standalone `docs/design/specs/<slug>.md`
   before implementation. Add the spec to the brief. Stop if blocked or Mazok is
   unavailable. Report missing components and resolve open layout decisions with the
   user. Do not have the worker invent a design.
3. **Implement.** Assign `worker` the brief, scope, baseline and spec path if present. It alone
   edits code and tests. Implement only the feature. `Behind /` context and comparison pages
   are not deliverables. No design edits, reinterpretation of unresolved choices or progress
   files. Run `bun run check -Frontend` for frontend or Pi tooling, `-Backend` for Rust
   and `-Full` for mixed or build changes. Include targeted checks from the brief.
   The gate checks source budgets with `bun scripts/source-budget.ts`.
   Fix violations instead of changing the allowances.
   Keep the worker run ID. Require the report in `.pi/agents/worker.md` including
   the complete gate summary. Resolve blocked work, contradictions and failed
   checks before review. Verify scope against status and diff yourself.
4. **Review.** Give a fresh read-only `reviewer` the brief, spec, exact task diff (including
   added files), starting commit, baseline, gate mode and prior findings verbatim. Withhold the worker's explanation,
   test results and your opinion. Require the format in `.pi/agents/reviewer.md`.
   Require independent git inspection and a fresh `quality_gate` result. Never
   treat missing tools, skipped checks or a missing verdict as success.
   For UI tasks, explicitly instruct `reviewer` to check every affected control,
   panel, list and screen against `docs/design/specs/TEMPLATE.md`. Verify each `N/A` against
   the intended behavior and code. Check narrow layouts, content boundaries, collisions and
   any unintended changes to surrounding UI. Block approval for unjustified exclusions or
   applicable states missing a Mazok ID or implementation. Route design gaps to `designer`, then send
   the updated spec to the worker.
5. **Fix and repeat.** On any required fix (including visual or CI failures),
   resume the worker by run ID with the verbatim findings. Save the returned ID
   for the next fix. If the worker cannot resume, hand off the brief, current diff
   and findings to a fresh worker. Retest and start a fresh reviewer every round.
   Require fixes for blockers and majors. Fix cheap minors in scope; report others.
   Resolve disputes by citing the code and requirements or ask the user. Never dismiss
   a finding silently. Recheck all IDs. Count visual and CI fixes in the same budget.
6. **UI verification after approval.** Capture each applicable state in the running app,
   including the specified collision cases. Compare controls to their variants; don't expect
   kit or comparison pages in the app. Keep screenshots outside git. For a browser-compatible state,
   use `bun run dev` and Chrome on the local Vite URL (port 1420), for example:

   ```bash
   capture=$(mktemp -d)
   '/c/Program Files/Google/Chrome/Application/chrome.exe' --headless --no-first-run \
     --user-data-dir="$(cygpath -w "$capture/profile")" --force-device-scale-factor=1 \
     --window-size=800,600 --virtual-time-budget=3000 \
     --screenshot="$(cygpath -w "$capture/app.png")" http://localhost:1420/
   ```

   Adapt size and route. Confirm the page is FloorPoV in the right state. For native data,
   dialogs or unreachable states, ask before opening a visible test window or capturing
   the screen. Never operate the user’s client. Use an isolated Tauri instance or request
   cropped screenshots from the user. Never use a mock, a Mazok render or a blank browser
   shell as app evidence. Stop only processes you started. Send absolute screenshot paths,
   sizes, states and the spec to `designer` in read-only visual check mode. On FIX,
   return to implementation, re-review and capture fresh evidence. Missing evidence means
   visual verification is pending, not passed.
7. **Close.** Require reviewer approval and any applicable visual verification. Rerun the selected
   gate and targeted checks yourself. Report PASS, FAIL and SKIP separately.
   If a check fails, return to implementation and review.
   Commit the verified change locally. Follow `AGENTS.md` for when to push, how to check
   the combined branch tip, and how to manage the PR and monitor CI. Route CI fixes through the same review process. Report
   changed files, checks, review rounds and verdict, visual evidence or skipped stages,
   deferred minors, unverified criteria, out-of-scope observations and PR status.
   Include the actual gate summary and CI results. Clean up only disposable worktrees,
   temporary branches and build directories you created once no longer needed.
   Preserve the PR branch, user changes, active checkouts and requested evidence.
