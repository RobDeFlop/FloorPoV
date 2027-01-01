# Contributing to FloorPoV

Thanks for contributing to FloorPoV. Please keep changes focused, explain the reason for non-obvious decisions, and run the relevant checks before opening a pull request.

## Commit messages

FloorPoV uses [Conventional Commits](https://www.conventionalcommits.org/). Each commit must use this format:

```text
<type>(<optional-scope>): <imperative description>
```

The subject must be lowercase, must not end with a period, and must be no longer than 72 characters. Use English for commit messages so they remain consistent across the project.

Allowed types:

| Type | Use for |
| --- | --- |
| `feat` | A new user-facing capability |
| `fix` | A bug fix |
| `docs` | Documentation-only changes |
| `refactor` | Structural changes without behavior changes |
| `perf` | Performance improvements |
| `test` | Adding or changing tests |
| `build` | Build system or dependency changes |
| `ci` | Continuous integration changes |
| `chore` | Maintenance that does not fit another type |
| `revert` | Reverting an earlier commit |

Use a short, lowercase scope when it adds useful context. Common scopes include `recording`, `combat-log`, `wcl`, `ui`, `release`, and `deps`.

Good examples:

```text
feat(recording): add automatic raid recording
fix(wcl): preserve live upload state after restart
docs(readme): clarify beta installation steps
refactor(combat-log): split event parsing into modules
test(combat-log): cover encounter start events
chore(release): bump version to 0.1.8-beta
```

Avoid vague or past-tense subjects:

```text
fix: stuff
fixed the uploader
updates
```

Use a commit body when the reason for the change is important or cannot fit in the subject. Separate it from the subject with a blank line. Reference issues in a footer when useful, for example `Refs #42`.

For breaking changes, add `!` after the type or scope and explain the migration in a `BREAKING CHANGE:` footer:

```text
feat(api)!: replace the legacy upload request

BREAKING CHANGE: callers must use the new upload request format
```

The local `commit-msg` hook runs automatically after `bun install`. Pull requests also run the same validation in GitHub Actions.

To validate a range manually:

```powershell
bun run commitlint -- --from <base-sha> --to <head-sha> --verbose
```

## Checks and merging

Every pull request runs these checks. `main` accepts a pull request only after `frontend`, `rust`, and `commitlint` pass.

| Check | Commands |
| --- | --- |
| `frontend` | `bun scripts/check-workspace.ts`, `bunx tsc --noEmit`, `bun test`, `bun run build` |
| `rust` | `cargo fmt --all --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo test --workspace --locked` |
| `commitlint` | Validates the pull request title and every commit |

After `bun install --frozen-lockfile`, run `bun run check -Full` from the repository root on
Windows for the frontend and Rust checks. Omit `-Full` to skip the production build, or use
`-Frontend` or `-Backend` to check just one side without the build. All modes check the
[workspace dependency rules](docs/architecture/13-target-architecture.md#dependency-rules).
Even `-Frontend` needs Cargo for metadata, but it does not compile Rust. The script reports
each result and exits nonzero if any check fails. Run commitlint and any live recording
tests separately.

Pull requests are squash merged. The title becomes the commit message on `main`, so it must follow the commit message format above.

CI, releases, and local builds use the Rust version in `rust-toolchain.toml` and the Bun version in `.bun-version`. To upgrade, change the file in its own pull request and fix any new warnings there. `rustup` picks up the Rust version automatically. Install the matching Bun version yourself.

## Branches and pull requests

Use a branch prefix that describes the change:

- `feat/<short-description>`
- `fix/<short-description>`
- `refactor/<short-description>`
- `chore/<short-description>`
- `docs/<short-description>`
- `test/<short-description>`
- `build/<short-description>` or `ci/<short-description>`

Keep pull requests focused and include:

- A short summary of the user-visible or technical change.
- Validation steps and their results.
- Screenshots or recordings for relevant UI changes.
- Any known limitations or follow-up work.

See [AGENTS.md](AGENTS.md) and the [coding guidelines](docs/coding-guidelines.md) for repository-specific engineering rules.
