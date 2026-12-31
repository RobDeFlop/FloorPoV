# 07. Auto-recording

The [desktop controller](../../src-tauri/src/recording/controller.rs) serializes native
inputs and admission under the session gate. [RecordingPolicy](../../crates/floorpov-recording/src/lib.rs)
receives monotonic time and returns actions, never Tauri commands. The [live watcher](06-combat-log.md)
feeds activity edges directly. A webview reload, missing listener or upload failure is not
an input to the policy.

## Trigger rules

A recording's origin is manual or automatic. The mode of an automatic recording identifies
its activity, not its capture source. With automatic recording enabled:

| Condition | Result |
| --- | --- |
| Idle, eligible start | Claim the gate and start once. |
| Starting, matching automatic end | Cancel startup, even if automatic recording was just disabled. Ignore other triggers during startup. |
| Uncanceled startup, writer exits with flushed footage | Enter `saving` without announcing a media start. Without footage, reject the start instead. |
| Stable manual capture | Activity starts can identify the [save attempt](09-storage.md#save-warnings) but cannot stop or replace the recording. |
| Automatic raid, repull during grace | Cancel the grace deadline and keep one video. |
| Automatic capture, another start | Ignore a raid start. Otherwise remember the latest mode and stop. |
| Automatic capture, matching end | Schedule one stop after five seconds. Ignore unrelated or repeated ends. |
| Saving after Stop or capture failure | Remember the latest eligible non-raid start. Its matching end, including an abandoned activity on [log rotation](06-combat-log.md), clears it. |
| Native completion | Start that activity once if still eligible, even if the previous save failed. |

A [manual Stop](03-recording.md#stop-and-save) bypasses short-pull discard and fixes the
first media and metadata cutoff. It does not disable auto-recording. A new key during
publication can still start. A canceled startup does not queue a restart, even if the
writer flushes a partial video. Changing the [watch folder](06-combat-log.md), losing the
watcher, disabling auto-recording or beginning [quit](02-desktop.md#closing-while-work-is-in-flight)
clears the pending start. While quit awaits confirmation, a matching end can still schedule
grace and a raid repull can still cancel it.

## Native deadlines and completion

Each automatic start schedules an immediate WoW check. The desktop runs the [process lookup](../../crates/floorpov-capture/src/audio_pipeline.rs)
on a blocking worker. Polls are three seconds apart. Two consecutive missing results stop
the session. A positive result resets the count. Grace and poll callbacks return their
original deadline tokens so old callbacks cannot stop a replacement session.

The policy compares the media origin, not probe time, with the automatic Stop cutoff and
the applied raid minimum. Only a complete save of a short automatic raid after automatic
Stop can produce `ConsiderDiscard`. The desktop checks the session and passes the actual
publication to the [storage guard](09-storage.md#short-pull-discard), never a client path.
[Save warnings](09-storage.md#save-warnings) do not gate admission.

See the [decision table tests](../../crates/floorpov-recording/tests/decisions.rs),
[desktop sequences](../../src-tauri/src/recording/controller/tests.rs) and
[reconnect checks](../../src/contexts/RecordingContext.test.ts). For remaining Windows
verification see [step 6](14-migration-plan.md#6-switch-control-to-rust).
