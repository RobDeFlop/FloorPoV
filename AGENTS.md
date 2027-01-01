# AGENTS.md - FloorPoV Contributor Guide

Before exploring the codebase, follow the [domain rules](docs/agents/domain.md).
For the current implementation, start at [the architecture index](docs/architecture/README.md).

Before writing or reviewing code or documentation, read and follow the
[coding guidelines](docs/coding-guidelines.md). For user-facing text in `src/`, `README.md`
or documentation, also follow the [copy rules](docs/coding-guidelines.md#user-facing-copy).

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

# Workspace checks from the repository root
bun scripts/check-workspace.ts
cargo check --workspace --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo fmt --all --check
cargo fmt --all
```

### Tests

Frontend unit tests use the built-in Bun test runner. Put `*.test.ts` next to the module under test. `tsc --noEmit` excludes those files so `bun:test` types stay out of the app compile.

```bash
bun test
```

Rust tests:

```bash
cargo test --workspace --locked
cargo test -p floorpov-recording --locked --test decisions
cargo test -p FloorPoV --locked <pattern>
cargo test -p FloorPoV --locked --lib
```

## Shipping app updates

After merging an app PR into `main`, get explicit user approval before tagging,
starting the Release workflow or publishing the update. Skip docs-only PRs.

1. Include a version bump in that PR (or a follow-up `chore/release-*` PR) in `package.json`, `src-tauri/tauri.conf.json`, and `src-tauri/Cargo.toml`.
2. After merge, tag `v<version>` from `main` or run `gh workflow run Release -f tag_name=v<version>`.
3. Wait until the Release workflow uploads `latest.json`. Do not local-install NSIS.

Local NSIS reinstall is only when the updater pubkey or signing key changes, because the already-installed app cannot verify a new key. The 0.1.9-beta pubkey cutover needs one signed NSIS install; later versions update in-app.

Keep `enableAutoUpdate` on. Never point the updater at the official FloorPoV releases.

## Architecture changes

Before changing a subsystem, read its page in `docs/architecture/` and the relevant entries in
`docs/architecture/12-decisions.md`. Flag conflicts between the request, code and accepted
decisions before choosing a direction. Proposals and open questions are not approval.

For recording control, crate ownership or Cargo dependencies, follow the
[target decisions](docs/architecture/12-decisions.md#target-decisions) and
[dependency rules](docs/architecture/13-target-architecture.md#dependency-rules).
Keep one active recording controller.

Before adding a workspace dependency, verify that its direction and purpose are approved.
If not, stop and request a decision. Update the [allowlist](scripts/check-workspace.ts) and
[fixtures](scripts/check-workspace.test.ts) with any approved rule change. Review how each
consumer uses its dependencies. The check enforces direction, not purpose.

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
