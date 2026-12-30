# FloorPoV Coding Guidelines

Use plain English in names, comments and documentation. Use technical terms when they add precision.

## Naming principles

- Prefer names that describe intent over names that describe implementation details.
- Use concise names and established abbreviations when the context is clear. Short names like
  `e` are acceptable in `catch (e)` and small, obvious closures.
- Replace vague placeholders with specific names: `unsubscribe` instead of `fn`, `recordingItem`
  instead of `obj` and `eventList` instead of `arr`.

### Contract-bound names

Keep the names of serialized fields and external contracts stable unless you coordinate a migration.

Examples:

- frontend/backend payload fields such as `file_path`, `size_bytes`, `created_at`
- persisted settings fields
- platform/API names like `hwnd`

If you want cleaner local naming, map contract fields into local variables at the boundary.

## TypeScript and React

- Indent with 2 spaces. Use double quotes and semicolons. Aim for 100 characters per line.
- Keep functionality in existing files unless it forms a new logical component.
- Prefer explicit parameter and return types for public functions.
- Use `interface` for object shapes and `type` for unions and aliases.
- Avoid `any`. Use `unknown` when needed.
- Use an enum for operation outcomes shared across modules. Compare enum members rather than
  string literals.
- Use only function components and hooks. Destructure props in component signatures.
- Prefer early returns for conditional branches. Use `async`/`await` over chained promises.

### TypeScript and React naming

- Use `PascalCase` for components and types, `camelCase` for functions and variables, and
  `UPPER_SNAKE_CASE` for constants.
- Use `kebab-case` for non-component files when practical.
- Examples of accepted abbreviations: `idx`, `config` and `canvasCtx` (canvas rendering context).

### Imports

- Order imports by source: external packages, internal modules, then styles and assets.
- Prefer named imports where natural. Keep the import style consistent within a file.

### Keyboard handlers

Compare `KeyboardEvent.key` against the shared `KeyCode` enum in `src/types/key-code.ts`.
Add new shortcut keys there. For case-insensitive letter shortcuts, compare `event.key.toLowerCase()`
against the lowercase enum value. Keep display labels separate from event values.

### Tailwind

- Prefer utility classes over custom CSS.
- Extract repeated utility sets into shared components or helpers.
- Use responsive prefixes for mobile-first behavior.
- Use arbitrary values only for one-off cases.

## Rust

- Run `cargo fmt` before committing Rust changes.
- Keep struct fields private by default. Use `pub(crate)` for internal cross-module access and
  `pub` only for the public API.
- Prefer `Result<T, E>` for fallible operations. Use `?` to propagate errors and return meaningful
  error messages. Avoid `.unwrap()` in production code.
- Discard errors with `let _ = ...` only when intentional and documented.
- Prefer Tokio async primitives and avoid blocking work on async threads.
- Prefer `tracing` macros for backend logs over `println!` or `eprintln!`.

### Rust naming

- Follow standard Rust naming conventions. Keep function names short and readable.
- Use clear names for long-lived variables and public APIs. Keep established systems and API
  terms, such as `*_tx` and `*_rx` for channels and `hwnd` for a window handle.
- Name tests for the behavior without repeating the module or function name.

### Clippy enforcement

Each workspace member must inherit the root `[workspace.lints.clippy]` rules by setting
`workspace = true` under `[lints]` in its `Cargo.toml`. The root rules are:

- `dbg_macro = "forbid"`
- `todo = "forbid"`
- `unimplemented = "forbid"`

## Tauri commands and events

- Mark command handlers with `#[tauri::command]`. Keep handlers thin by delegating heavy logic
  to modules or services.
- Call commands from the frontend with `invoke()` from `@tauri-apps/api/core`.
- Keep event names stable and type event payloads on the frontend.

## Reliability in state and async operations

- Guard async UI actions against double clicks with a busy state.
- Define how to handle failures or roll back changes before using optimistic UI updates.
- Treat event-driven state as eventually consistent. Avoid assumptions about event ordering.
- Make state transitions explicit. Ensure each phase of starting and stopping can be retried
  safely. Keep start and stop operations idempotent where practical.

## Error handling

- Use `try`/`catch` for async operations in TypeScript.
- Show user-friendly errors in UI flows.
- Keep detailed diagnostic logs. Log failures with enough context to debug command and event ordering.
- Avoid swallowing errors unless there is a clear fallback path.

## Comments and documentation

- Explain why, not what. Write comments as durable documentation rather than changelog notes.
- Avoid organizational comments and section dividers in code.
- Remove obsolete comments during refactors. Refactor code that needs extensive explanation.
- Add a short module-level `//!` doc comment when it helps clarify a Rust module's purpose.
- Write short, direct sentences in the active voice. Prefer concrete language over vague claims.
  Avoid cliches, metaphors and hype terms.

## User-facing copy

Apply these rules to text shown in the frontend, README, and user-facing documentation. They replace any dependency on an external writing skill.

- State the point directly. Remove staged openings, fake objections, dramatic closers, and repeated conclusions.
- Keep the supported facts and the writer's uncertainty. Do not add claims, sources, numbers, or promises.
- Prefer concrete verbs and specific relationships over inflated significance, vague associations, sales language, and filler.
- Use sentence case for headings and labels. Avoid decorative bold labels, emojis, repeated separators, and em dashes used as universal connectors.
- Remove chatbot residue such as greetings, praise, offers to continue, and knowledge-limit disclaimers.
- Keep technical names, commands, paths, quotes, accessibility text, warnings, and security guidance accurate.

Before finishing a copy change, read the surrounding text as a whole and check that each sentence adds information, the wording remains natural when read aloud, and no fact or qualifier was lost.
