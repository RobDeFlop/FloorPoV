# 07. Auto-recording

Rust identifies [activity boundaries](06-combat-log.md). React decides whether a trigger
should change the recording. A recording's **origin** is manual or automatic; its **mode**
identifies the activity that owns an automatic recording. These are not capture sources.

## Trigger rules

[resolveAutoRecordTriggerAction](../../src/utils/auto-record-policy.ts) returns an action.
[RecordingContext](../../src/contexts/RecordingContext.tsx) owns timers, the pending mode
and the actual start and stop calls. During startup a matching end cancels a pending
automatic start even if the user has since disabled auto-recording. The context ignores
other triggers during startup. If native startup succeeds after cancellation, the context
blocks new starts until [confirmed completion](03-recording.md). It ignores triggers
before evaluating policy for a canceled start, even if watch binding settles before
the Stop reply. Outside startup, the context ignores both edges when auto-recording is
disabled. Otherwise it applies the following rules:

| Condition | Result |
| --- | --- |
| Raid start during a pending raid stop | Cancel the timer and keep the recording. |
| Stop in flight | Queue a non-raid start; ignore other triggers. |
| Idle, start | Start an automatic recording for that mode. |
| Stable manual recording | Leave it alone. |
| Automatic recording, another start | Ignore a raid start; otherwise queue the new mode and request stop. |
| Automatic recording, matching end | Schedule one stop after five seconds. Ignore unrelated or repeated ends. |

The grace timer rechecks that recording is active, automatic and not busy. A separate
three-second poll calls [is_wow_process_running](../../src-tauri/src/recording/mod.rs).
The command uses the same [process lookup](../../crates/floorpov-capture/src/audio_pipeline.rs)
as WoW audio capture. Two consecutive missing checks can stop
an automatic session when no operation is underway. A positive check resets the count.

## Ordering cases to preserve or decide explicitly

There is one pending start slot, not a queue of all triggers. A later eligible start
replaces the pending mode. A rejected or unanswered stop command reports the error
and leaves the slot available for an automatic retry of the same live session. A manual
caller also receives the rejection. [RecordingContext](../../src/contexts/RecordingContext.tsx)
clears any leftover mode when it admits a new start. A later recording cannot consume
the old slot, whether the stopped event came before or after the failure or only
[native idle](03-recording.md) confirmed termination. See the [ordering tests](../../src/contexts/RecordingContext.test.ts).

An event timeout after acknowledgment still clears UI recording state and reaches the
queued start check. That check requires auto-recording enabled and an idle UI; Rust can
still reject the start. Start completion does not drain the slot.

A manual stop clears the slot before awaiting the backend, so a new non-raid start
during that wait can repopulate it. [T-02](12-decisions.md#target-decisions) resolves Q-01
for the target: reconsider the start on native save completion, not a UI timeout.

For an automatic raid stop, the context compares elapsed wall time with the configured
minimum. A manual stop bypasses discard. The delete attempt requires a finalized event
but uses the path captured before stop. The [final path](03-recording.md) can differ.
React calls the same [explicit deletion command](09-storage.md#library-operations) as the
library. It does not yet have the [exact-file guard](13-target-architecture.md#short-raid-recordings).

Run `bun test src/utils/auto-record-policy.test.ts` for the decision table. Test delayed
stop events with the [mounted session tests](../../src/contexts/RecordingContext.test.ts):
a pure policy test does not exercise timers or Tauri delivery.

## Standalone Rust decisions

[RecordingPolicy](../../crates/floorpov-recording/src/lib.rs) does not run in the app.
Its [tests](../../crates/floorpov-recording/tests/decisions.rs) supply monotonic times and
return the exact deadline or poll token with each callback. Replaced timers and callbacks
from an earlier session cannot stop the current recording. The first WoW check is due
when an automatic recording starts. After each rejected Stop, the policy waits three
seconds before checking again.

Unlike the webview, the policy waits for native completion before starting the latest
eligible non-raid activity. A matching end, disabling auto-recording or beginning quit
clears that pending start. While [quit awaits confirmation](02-desktop.md#closing-while-work-is-in-flight),
the policy blocks new starts and splits. With auto-recording enabled, a matching end still
starts the grace period for a live automatic recording and a raid repull still cancels it.

Save errors do not block a restart. `ConsiderDiscard` identifies a short automatic raid
by session, not by path. It requires an automatic stop and a complete
save. The [storage guard](09-storage.md#short-pull-discard) verifies the exact file
separately. The app does not connect these two decisions yet.
