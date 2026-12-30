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
| D-09 | Test GPU capture on an owned synthetic window, not the selected source. Real recording preempts the test. A pass describes the fixture, not the user’s window, audio devices or gameplay. [Failed file deletion](09-storage.md) delays test results and retries, not recording. | [Approved scope](../design/specs/gpu-capture-diagnostics.md), [isolation and arbitration](03-recording.md), [checks](04-video.md) |
| D-10 | Never replace an unconfirmed GPU report destination. Bind new files to the approved local directory handle and reject redirection. An authorized overwrite requires a matching file version and a Windows filesystem transaction. Where TxF is unavailable, use a new name rather than risk a competing file. | [Export boundary](09-storage.md), [race and rollback tests](../../src-tauri/src/recording/session/diagnostics/tests.rs) |
| D-11 | Use the saved GPU preference for Direct and, on eligible NVIDIA windows, clocked 4×. Existing opt-ins get the new behavior without migration. A missing or unverified local pin keeps the previous recorder and reports a warning instead of losing the recording. Explicit clocked trials still require the pin. | [Approved scope](../design/specs/enhanced-gpu-recording.md), [selection and retries](04-video.md), [tests](../../src-tauri/src/recording/session/windows/tests.rs) |
| D-12 | Send session-tagged recording events before their legacy copies. Use the same optional ID on Stop so a delayed cancellation cannot stop the next session. Legacy callers can still omit it. The webview distinguishes late save failures from live status and rejects stale stops and finalizations without changing existing event payloads. | [Event boundary](03-recording.md), [restart tests](../../src/contexts/RecordingContext.test.ts) |
| D-13 | `FLOORPOV_WGC_4X` was introduced by the explicit sampling trial in `9aa38d2`, before the preference integration in `64ff8b0`. The preference preserves that override. Any value, even empty or invalid, suppresses automatic clocked selection and 4× sampling. Only `1` requests the explicit 4× trial on an eligible clocked window. | [Owner approval for the developer override](../design/specs/enhanced-gpu-recording.md#scope-and-acceptance), [selection](04-video.md), [override tests](../../src-tauri/src/recording/session/windows/tests.rs) |
| D-14 | Apply native NVENC timing independently of the enhanced preference. Reverting standard capture alone failed marker alignment at 30 FPS and cadence at 60 FPS on one NVIDIA system. This changes standard timing relative to `13ac99c`, not transport selection. | [Comparison](../spikes/005-standard-nvenc-timing.md), [timing gate and regression test](../../src-tauri/src/recording/ffmpeg.rs) |

## Questions for the owner

- **Q-01. Manual stop:** Should a non-raid start arriving during a manual stop restart
  capture immediately, or should the user get an idle recorder until a later trigger?
  [The current slot](07-auto-recording.md) can restart capture. Ignoring the trigger
  instead could miss the next activity.

## Needs evidence

| Question | How to resolve it |
| --- | --- |
| How much A/V drift occurs during sustained load or target loss? | Compare timed cues and queue counters using the [audio procedure](05-audio.md) on named hardware. The [60 FPS NVENC trial](../spikes/002-nvenc-60-fps.md) covers short synthetic runs only. [Clocked 4×](../spikes/003-clocked-wgc.md) has longer synthetic evidence on one NVIDIA system, not device audio or gameplay. |
| Can a retried report submission create duplicates? | Check the service contract or an authorized test environment with a simulated lost response. Local retry counts do not answer this. |
| What happens to a live report when the app exits mid-send? | Compare explicit live stop and app quit with synthetic input and a controlled endpoint. Record final batch and report closure separately. |

Attach [trial reports](../spikes/README.md) to the relevant entry. A failed trial, a
missing prerequisite and an untested assumption are different results.
