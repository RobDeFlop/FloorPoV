---
paths:
  - "crates/**"
  - "src-tauri/src/**"
  - "src/contexts/**"
  - "src/services/**"
  - "src/utils/**"
---

# Domain and recording control

Read the owning architecture page, accepted decisions and dependency rules.
Distinguish current code from migration targets. Do not migrate without approval.

## Dependencies

- Keep domain rules independent of React, Tauri, platform handles and GPU types.
  Follow the approved dependency directions. Keep one active recording controller.
- Enforce permissions and validation on the backend, not just in the UI.
  Do not duplicate backend policy in React.

## State

- Every state has one owner, a task; others send it commands and read snapshots or events. No shared state behind
  ad-hoc mutexes.
- The media path never waits on the control path, on a database or on a lock an administrator's action can hold.
- State machines take the time and the events as arguments, so that they are tested without devices or sockets.
- Persist related changes atomically or define recovery. Keep start and stop retry-safe.
- Reject stale events. Test cancel, retry and late completion across sessions.

## Input that is not trusted

- Whatever a peer, a file, a link or the clipboard gives is checked where it enters and returns a typed error. No
  panic, no allocation whose size the sender chooses.
- Every queue, buffer and count has a named bound, and a word on what happens when it is reached.
- New parsers need malformed and boundary input fixtures. Document the harness in the
  quality page. Do not add a fuzz dependency without approval.
- Nothing personal in a log: no names, texts, addresses, keys or titles of windows.

## The wire

- Keep event names, payloads, persisted formats and command contracts stable.
  Document intentional changes, migration and compatibility on the owning page.
- Check command arguments and authorization at every trust boundary.

## Tests expected here

Unit-test rules and transitions, including ordering, timeouts and malformed input.
Check parser and sequence invariants across varied inputs. Exercise both sides of
local interfaces together. Never substitute fixtures for evidence of a live service.
