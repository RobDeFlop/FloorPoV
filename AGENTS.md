# AGENTS.md - FloorPoV Contributor Guide

## Project Overview

FloorPoV is a Tauri 2 desktop application with a React 19 + TypeScript frontend and a Rust backend.

This file defines active engineering rules for contributors and coding agents.
For the current implementation, start at [the architecture index](docs/architecture/README.md).
`docs/implementation-plan.md` records the original plan.
For expanded naming examples, see `docs/coding-guidelines.md`.

## Git Branch Naming

Use a conventional branch type prefix that describes the change:

- `feat/<short-description>` for new functionality.
- `fix/<short-description>` for bug fixes.
- `refactor/<short-description>` for structural changes without intended behavior changes.
- `chore/<short-description>` for maintenance work.
- `docs/<short-description>` for documentation-only changes.
- `test/<short-description>` for test-only changes.
- `build/<short-description>` or `ci/<short-description>` for build and CI changes.

Do not use the `agent/` prefix for new branches in this repository.

## Agent workflow

For project changes, only the lead agent writes to Git and GitHub.
Follow any narrower instructions from the user. Read-only tasks and local research stop
without a branch, commit or PR. Save research notes in the ignored `research/` directory.

1. Reuse the task branch or create a branch from the latest `origin/main` before editing.
   Use a separate worktree if this checkout belongs to another task. Never include unrelated
   edits, staged files or commits.
2. Split large tasks into independently testable changes. State the split, then complete
   each change in turn. Run the relevant checks, inspect the staged diff and commit each
   finished change without waiting for a prompt. Keep tests and docs with the behavior.
3. Push a small fix when verified and open or update its PR. For longer tasks, push the
   first verified change early. Reuse the branch's PR or open a draft. Keep later commits separate locally; push
   them together when CI should check an integration point (such as a crate boundary),
   at handoff, or when the task is complete. Before pushing, make sure the relevant
   local checks cover the combined branch tip. Push to the task branch on `origin`
   without waiting for approval. Never force-push or push to `main`. Target `main` and
   mark a draft ready after the final change passes CI. When opening or updating a PR,
   use the [template](.github/pull_request_template.md) and follow the
   [PR guidelines](CONTRIBUTING.md#branches-and-pull-requests).
4. Watch the PR checks for the latest commit. Fix failures caused by the task, rerun the
   relevant checks and push the verified fix promptly. Report blocked checks or unrelated failures
   instead of bypassing them. Report the PR link, commits and final check results.

Merge only with explicit user approval. Before requesting approval, recommend a
[merge method](CONTRIBUTING.md#merge-method) and explain why it fits the PR.
A merge does not authorize a release.

## Commit Messages

Use [Conventional Commits](https://www.conventionalcommits.org/) for every commit. The required format is:

```text
<type>(<optional-scope>): <imperative description>
```

Allowed types are `build`, `chore`, `ci`, `docs`, `feat`, `fix`, `perf`, `refactor`, `revert`, and `test`.

Keep the subject lowercase, omit the final period, and keep it at or below 72 characters. Use a body to explain why a change was made when the subject is not sufficient. See `CONTRIBUTING.md` for examples.

## Command Reference

```bash
# Frontend only
bun run dev
bun run build
bun run preview

# Full Tauri app (frontend + backend)
bun run tauri dev
bun run tauri build
bun run tauri build -- --debug

# Type checking
bunx tsc --noEmit

# Rust lint/format/check
cd src-tauri
cargo check
cargo clippy
cargo fmt --check
cargo fmt
```

### Tests

Frontend unit tests use the built-in Bun test runner. Put `*.test.ts` next to the module under test. `tsc --noEmit` excludes those files so `bun:test` types stay out of the app compile.

```bash
bun test
bun test src/utils/auto-record-policy.test.ts
```

Rust tests:

```bash
cd src-tauri
cargo test
cargo test <pattern>
cargo test --lib
```

## Shipping app updates

After merging an app PR into `main`, get explicit user approval before tagging,
starting the Release workflow or publishing the update. Skip docs-only PRs.

1. Include a version bump in that PR (or a follow-up `chore/release-*` PR) in `package.json`, `src-tauri/tauri.conf.json`, and `src-tauri/Cargo.toml`.
2. After merge, tag `v<version>` from `main` or run `gh workflow run Release -f tag_name=v<version>`.
3. Wait until the Release workflow uploads `latest.json`. Do not local-install NSIS.

Local NSIS reinstall is only when the updater pubkey or signing key changes, because the already-installed app cannot verify a new key. The 0.1.9-beta pubkey cutover needs one signed NSIS install; later versions update in-app.

Keep `enableAutoUpdate` on. Never point the updater at the official FloorPoV releases.

## Code Style

Use plain English in names, comments, and documentation. Use technical terms when they add precision.

### TypeScript and React

- Use 2 spaces for indentation.
- Use double quotes for strings.
- Use semicolons.
- Keep line length reasonable, target 100 chars when possible.
- Don't create many small files. Implement functionality in existing files unless it is a new logical component.
- Prefer clear, intent-revealing names over terse names.
- Professional abbreviations are allowed when the context is obvious (for example `canvasCtx`, `idx`, `*_tx`, `*_rx`, `config`).
- Avoid unclear abbreviations and vague placeholders (for example `fn`, `obj`, `arr`) when a precise name improves readability (for example `unsubscribe`, `recordingItem`, `eventList`).
- In small, obvious closures, concise names like `e` for errors are acceptable.
- Prefer explicit types for public function params and return values.
- Use `interface` for object shapes, `type` for unions and aliases.
- Avoid `any`, prefer `unknown` when needed.
- Use functional components and hooks only.
- Destructure props in component signatures.
- Prefer early returns for conditional branches.
- Use async/await over chained promises.

Imports:

- Order imports: external packages -> internal modules -> styles/assets.
- Prefer named imports where natural.
- Keep import style consistent within a file.

Naming:

- Components and types: PascalCase.
- Functions and variables: camelCase.
- Constants: UPPER_SNAKE_CASE.
- Non-component files: kebab-case when practical.
- Keep API/platform contract names unchanged unless you are doing a coordinated migration (for example `file_path`, `created_at`, `hwnd`).

Tailwind:

- Prefer utility classes over custom CSS.
- Extract repeated utility sets into shared components or helpers.
- Use responsive prefixes for mobile-first behavior.
- Use arbitrary values only for one-off cases.

### Rust

- Run `cargo fmt` before committing Rust changes.
- Follow standard Rust naming conventions.
- Keep function names short and readable. Name tests for the behavior, without repeating the module or function name.
- Prefer clear variable names and avoid unclear abbreviations.
- Keep established systems abbreviations when they are standard for the domain (for example channel names like `*_tx` / `*_rx`, platform types, or API terms).
- Prefer `Result<T, E>` for fallible operations.
- Avoid `.unwrap()` in production code.
- Use `?` for propagation and return meaningful error messages.
- Prefer Tokio async primitives and avoid blocking work on async threads.
- Keep struct fields private by default; use `pub(crate)` for internal cross-module access and `pub` only for true API surface.
- Do not silently discard errors (`let _ = ...`) unless dropping the result is explicitly intentional and documented.
- Prefer `tracing` macros for backend logs over `println!`/`eprintln!`.
- Keep start/stop commands idempotent where practical, and make state transitions explicit.

Clippy enforcement:

- Configure these lints in `Cargo.toml` under `[lints.clippy]`:
  - `dbg_macro = "forbid"`
  - `todo = "forbid"`
  - `unimplemented = "forbid"`

### Tauri Patterns

- Mark command handlers with `#[tauri::command]`.
- Keep command handlers thin, delegate heavy logic to modules/services.
- Call commands from frontend via `invoke()` from `@tauri-apps/api/core`.
- Emit stable event names and keep payload shapes typed on the frontend.

## Reliability Rules (State and Async)

- Guard async UI actions against double clicks with a busy state.
- Do optimistic UI updates only when rollback/error behavior is defined.
- Treat event-driven state as eventually consistent, avoid race-prone assumptions.
- In start/stop flows, ensure each phase can be retried safely.
- Log failures with enough context to debug command/event ordering.
- Prefer idempotent stop operations when practical.

## Error Handling

- Use try/catch for async operations.
- Show user-friendly errors in UI flows.
- Keep detailed logs for development diagnostics.
- Avoid swallowing errors unless there is a clear fallback path.

## Comments and Documentation Style

- Explain why, not what.
- Write comments as durable documentation, not changelog notes.
- Avoid organizational comments and section dividers in code.
- Remove obsolete comments during refactors.
- If a block needs heavy commentary to be understood, refactor it.
- Add a short module-level `//!` doc comment to Rust files when it helps clarify module purpose.

Writing style for docs and comments:

- Use short, direct sentences.
- Use active voice.
- Prefer concrete language over vague claims.
- Avoid cliches, metaphors, and hype terms.

When adding or changing user-facing text in `src/`, `README.md`, or user-facing documentation, read and follow the standalone copy rules in `docs/coding-guidelines.md#user-facing-copy`.

## Project Structure

```text
FloorPoV/
|- src/                    # React frontend
|- src-tauri/              # Rust backend
|- docs/                   # Project documentation
|  |- implementation-plan.md
|- package.json
|- tsconfig.json
|- vite.config.ts
`- AGENTS.md
```

## Architecture changes

Before changing a subsystem, read its page in `docs/architecture/` and the relevant entries in
`docs/architecture/12-decisions.md`. Flag conflicts between the request, code and accepted
decisions before choosing a direction. Proposals and open questions are not approval.

For recording control, crate ownership or Cargo dependencies, follow the
[target decisions](docs/architecture/12-decisions.md#target-decisions) and
[dependency rules](docs/architecture/13-target-architecture.md#dependency-rules).
Keep one active recording controller. Treat the [migration plan](docs/architecture/14-migration-plan.md)
as a proposal, not a description of the current build or permission to migrate.

Before adding a workspace dependency, verify that its direction and purpose are approved.
If not, stop and request a decision. Review manifest changes manually until the shared
local and CI check exists. Once it does, update its allowlist and tests with any approved change.

When a change affects a documented boundary, state transition, persisted format or failure
path, update the page in the same change. Link the owning code or test. Record significant
tradeoffs and unresolved choices in the decision log. For hardware or service claims, use
`docs/spikes/README.md` and distinguish measurements from untested assumptions.

During review, check the affected pages against the implementation and tests. Report any
remaining contradictions and checks that did not run.

## Agent skills

### Issue tracker

For issue operations, including maps and child tickets, follow `docs/agents/issue-tracker.md`.

### Triage labels

When triaging issues, use the role mapping in `docs/agents/triage-labels.md`.

### Domain docs

Before exploring the codebase, follow the single-context rules in `docs/agents/domain.md`.
