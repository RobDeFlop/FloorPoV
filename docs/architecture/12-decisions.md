# 12. Decision log and open questions

**Implemented** means the code or a merged change establishes the behavior. It does not
attribute a decision to the owner. **Proposed** means a choice still needs approval.
**Needs evidence** means source inspection cannot answer the question. Link an explicit
approval or accepted ADR before calling a choice approved. Keep the ID when superseding
an entry and link the replacement.

## Implemented

| ID | Choice and consequence | Evidence |
| --- | --- | --- |
| D-01 | Quit waits for recording completion instead of treating a stop request as a save. Quitting can take longer and a save error keeps the app open. | [Close flow](02-desktop.md), [#62](https://github.com/RobDeFlop/FloorPoV/pull/62) |
| D-02 | Limit automatic cleanup to stamped recordings rather than every listed MP4. This protects unrelated and legacy videos but the quota cannot bound total disk usage. | [Retention](09-storage.md), [#64](https://github.com/RobDeFlop/FloorPoV/pull/64) |
| D-03 | Keep source segments after partial recovery or a failed publish. This uses additional space so the remaining footage is available for recovery. | [publish_segments](../../src-tauri/src/recording/segments.rs), [#64](https://github.com/RobDeFlop/FloorPoV/pull/64) |
| D-04 | Run the Warcraft Logs parser in a restricted Node process. The app must ship a compatible runtime rather than rely on the user's PATH. | [Parser boundary](10-warcraft-logs.md), [#63](https://github.com/RobDeFlop/FloorPoV/pull/63) |
| D-05 | Explicit live stop attempts a final drain instead of cancelling the current upload. The reply confirms stop, not successful delivery. | [Live report](10-warcraft-logs.md), [#65](https://github.com/RobDeFlop/FloorPoV/pull/65) |
| D-06 | Preserve manual recordings during normal automatic triggers. A raid repull during grace continues one video; a new key splits an automatic session. | [Policy tests](../../src/utils/auto-record-policy.test.ts) |
| D-07 | Require reselection for stale windows. Never capture the desktop as a substitute. This resolves Q-02. | [Video capture](04-video.md), [#69](https://github.com/RobDeFlop/FloorPoV/pull/69) |
| D-08 | Reserve successful finalization for complete saves. A playable partial MP4 must not trigger automatic deletion. | [Session](03-recording.md) |

## Target decisions

[ADR 0001](../adr/0001-recording-workspace.md) records the owner's acceptance of T-01 through
T-13. These IDs describe the target, not shipped behavior. Keep the IDs and add implementation
evidence as changes land. See the [target architecture](13-target-architecture.md) for how
the decisions fit together.

| ID | Choice | Consequence |
| --- | --- | --- |
| T-01 | Rust owns recording control while the native app runs. React sends intent and displays state. | A renderer reload or crash must not prevent an eligible start, stop or save. |
| T-02 | Manual Stop ends one recording, not auto-recording. This resolves Q-01. | Remember a new eligible non-raid start during the save. After success, start it once if still eligible. Keep D-06. |
| T-03 | Any recording save failure, including partial video or metadata failure, pauses automatic starts. | The user must explicitly acknowledge the error. A new trigger or a reload cannot clear it. |
| T-04 | When acknowledging an error during an eligible Mythic+ key, let the user record the remainder or skip it. | Acknowledgement alone does not start capture. Skipping waits for the next eligible trigger. |
| T-05 | Joining a running key this way starts an automatic recording. | The matching end uses the usual five-second grace period. No manual stop is required. |
| T-06 | Put the state machine, automatic policy and save-error handling in `floorpov-recording`. | Test decisions independently of Tauri, FFmpeg and Windows. |
| T-07 | Use a repository-root Cargo workspace and shared lockfile. Keep the app in `src-tauri/`. | Release checks and CI must follow the new workspace paths. |
| T-08 | Put parsing, event recognition and log-clock arithmetic in `floorpov-combat-log`. | Keep file watching and recording commands outside the parser. |
| T-09 | Put Warcraft Logs API calls, upload logic and report state in `floorpov-wcl`. | Keep Tauri integration in the app and preserve D-04 and D-05. |
| T-10 | Keep video, audio, encoders and GPU diagnostics together in `floorpov-capture`. | One capture implementation coordinates media timing across segment changes. |
| T-11 | Give `floorpov-storage` the full recording library, including metadata, notes, files, quotas and deletion rules. | Storage verifies file ownership and identity independently of recording policy. |
| T-12 | Allow only explicitly documented internal dependencies. | Reuse requires a named consumer, provider and purpose. |
| T-13 | Enforce the dependency rules in every local gate run and in GitHub Actions. | An unlisted dependency must fail both checks. |

## Open design questions

- Confirm the [initial dependency list](13-target-architecture.md#dependency-rules) before
  implementing T-13. The enforcement requirement does not approve each proposed dependency.
- How should the app preserve an outstanding save error across a full process restart?
  T-03 requires acknowledgement; a webview reload must never dismiss the error.

## Needs evidence

| Question | How to resolve it |
| --- | --- |
| How much A/V drift occurs during sustained load or target loss? | Compare timed cues and queue counters using the [audio procedure](05-audio.md) on named hardware. |
| Can a retried report submission create duplicates? | Check the service contract or an authorized test environment with a simulated lost response. Local retry counts do not answer this. |
| What happens to a live report when the app exits mid-send? | Compare explicit live stop and app quit with synthetic input and a controlled endpoint. Record final batch and report closure separately. |

Attach [trial reports](../spikes/README.md) to the relevant entry. A failed trial, a
missing prerequisite and an untested assumption are different results.
