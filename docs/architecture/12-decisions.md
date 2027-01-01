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
| D-06 | Preserve manual recordings during normal automatic triggers. A raid repull during grace continues one video; a new key splits an automatic session. | [Policy tests](../../crates/floorpov-recording/tests/decisions.rs) |
| D-07 | Require reselection for stale windows. Never capture the desktop as a substitute. This resolves Q-02. | [Video capture](04-video.md), [#69](https://github.com/RobDeFlop/FloorPoV/pull/69) |
| D-08 | Reserve successful finalization for complete saves. A playable partial MP4 must not trigger automatic deletion. | [Session](03-recording.md) |
| D-09 | Test GPU capture on an owned synthetic window, not the selected source. Real recording preempts the test. A pass describes the fixture, not the user’s window, audio devices or gameplay. [Failed file deletion](09-storage.md) delays test results and retries, not recording. | [Approved scope](../design/specs/gpu-capture-diagnostics.md), [isolation and arbitration](03-recording.md), [checks](04-video.md) |
| D-10 | Never replace an unconfirmed GPU report destination. Bind new files to the approved local directory handle and reject redirection. An authorized overwrite requires a matching file version and a Windows filesystem transaction. Where TxF is unavailable, use a new name rather than risk a competing file. | [Export boundary](09-storage.md), [race and rollback tests](../../src-tauri/src/recording/session/diagnostics/tests.rs) |
| D-11 | Use the saved GPU preference for Direct and, on eligible NVIDIA windows, clocked 4×. Existing opt-ins get the new behavior without migration. A missing or unverified local pin keeps the previous recorder and reports a warning instead of losing the recording. Explicit clocked trials still require the pin. | [Approved scope](../design/specs/enhanced-gpu-recording.md), [selection and retries](04-video.md), [tests](../../src-tauri/src/recording/session/windows/tests.rs) |
| D-12 | Send session-tagged recording events before their legacy copies. Use the same optional ID on Stop so a delayed cancellation cannot stop the next session. Legacy callers can still omit it. The webview distinguishes late save failures from live status and rejects stale stops and finalizations without changing existing event payloads. | [Event boundary](03-recording.md), [restart tests](../../src/contexts/RecordingContext.test.ts) |
| D-13 | `FLOORPOV_WGC_4X` was introduced by the explicit sampling trial in `9aa38d2`, before the preference integration in `64ff8b0`. The preference preserves that override. Any value, even empty or invalid, suppresses automatic clocked selection and 4× sampling. Only `1` requests the explicit 4× trial on an eligible clocked window. | [Owner approval for the developer override](../design/specs/enhanced-gpu-recording.md#scope-and-acceptance), [selection](04-video.md), [override tests](../../src-tauri/src/recording/session/windows/tests.rs) |
| D-14 | Apply native NVENC timing independently of the enhanced preference. Reverting standard capture alone failed marker alignment at 30 FPS and cadence at 60 FPS on one NVIDIA system. This changes standard timing relative to `13ac99c`, not transport selection. | [Comparison](../spikes/005-standard-nvenc-timing.md), [timing regression tests](../../crates/floorpov-capture/src/ffmpeg/tests.rs) |
| D-15 | Ask about loss only when the final retry leaves queued recording notices. Rust revokes an unresponsive app dialog before using a parented Windows warning. Keep the owner blank during renderer recovery rather than expose a stale choice. Only explicit consent permits losing notices. This does not override D-01. | [Approved scope](../design/specs/quit-unsaved-notices.md), [quit flow](02-desktop.md#unsaved-recording-notices), [tests](../../src-tauri/src/app_close/notices/tests.rs) |

## Target decisions

[ADR 0001](../adr/0001-recording-workspace.md) records the owner's acceptance of T-01 through
T-13. The [native controller](07-auto-recording.md) implements T-01, T-02 and T-04 through T-06.
T-03 connects [native persistence and IPC](09-storage.md#save-warnings) to the
[sidebar notice](02-desktop.md) and [Home rows](08-playback.md).
T-07 through T-13 are implemented.
For T-10, `floorpov-capture` owns [Windows targets and adapter checks](04-video.md#resolving-a-target),
[encoder selection, probes and segment commands](04-video.md#encoder-and-timing),
[writer selection and fallback](../../crates/floorpov-capture/src/recorder.rs),
[clocked audio and black video](../../crates/floorpov-capture/src/recorder/clocked.rs),
[single-segment execution](../../crates/floorpov-capture/src/segment_runner.rs),
[WASAPI capture and PCM delivery](05-audio.md), [MP4 and packet checks](09-storage.md#publication-and-recovery)
and [GPU test execution and playback checks](04-video.md#on-demand-gpu-test).
The desktop coordinates [test admission and preemption](03-recording.md#recording-priority-over-a-gpu-test),
[temporary files and report export](09-storage.md#gpu-test-reports).
For T-11, `floorpov-storage` owns [sidecars and naming](09-storage.md#metadata-updates),
[discovery and explicit deletion](09-storage.md#library-operations),
[reservations, ownership and quota cleanup](09-storage.md#reserving-space) and the
[exact-file guard](09-storage.md#short-pull-discard). The controller connects the guard to T-06.
Keep the IDs and add implementation evidence as changes land. See the
[target architecture](13-target-architecture.md) for how the decisions fit together.

| ID | Choice | Consequence |
| --- | --- | --- |
| T-01 | Rust owns recording control while the native app runs. React sends intent and displays state. | A renderer reload or crash must not prevent an eligible start, stop or save. |
| T-02 | Manual Stop ends one recording, not auto-recording. This resolves Q-01. | Remember a new eligible non-raid start during the save. After success or failure, start it once if still eligible. Keep D-06. |
| T-03 | Save errors never block subsequent automatic starts. | Flag incomplete video or missing combat data on the recording. If no video was saved, group failed attempts in one notice that survives app restarts until dismissed. |
| T-04 | If a Mythic+ key started during a save and is still eligible when the recorder becomes available, record the rest without prompting. | Do not wait for another trigger or for the user to dismiss a warning. Never replay an ended key. |
| T-05 | Joining a running key this way starts an automatic recording. | The matching end uses the usual five-second grace period. No manual stop is required. |
| T-06 | Put the state machine, automatic policy and save-error handling in `floorpov-recording`. | Test decisions independently of Tauri, FFmpeg and Windows. |
| T-07 | Use a repository-root Cargo workspace and shared lockfile. Keep the app in `src-tauri/`. | Release checks and CI must follow the new workspace paths. |
| T-08 | Put parsing, event recognition and log-clock arithmetic in `floorpov-combat-log`. | Keep file watching and recording commands outside the parser. |
| T-09 | Put Warcraft Logs API calls, upload logic and report state in `floorpov-wcl`. | Keep Tauri integration in the app and preserve D-04 and D-05. |
| T-10 | Keep video, audio, encoders and GPU diagnostics together in `floorpov-capture`. | One capture implementation coordinates media timing across segment changes. |
| T-11 | Give `floorpov-storage` the full recording library, including metadata, notes, files, quotas and deletion rules. | Storage verifies file ownership and identity independently of recording policy. |
| T-12 | Allow only explicitly documented internal dependencies. | Reuse requires a named consumer, provider and purpose. |
| T-13 | Enforce the dependency rules in every local gate run and in GitHub Actions. | An unlisted dependency must fail both checks. |

The [follow-up to ADR 0001](../adr/0001-recording-workspace.md#follow-up-workspace-enforcement)
confirms the [initial dependency list](13-target-architecture.md#dependency-rules) for T-12
and the [shared check and fixture tests](14-migration-plan.md#1-workspace-and-dependency-check)
for T-13. The [root workspace](../../Cargo.toml) shares one [lockfile](../../Cargo.lock).
The [checker](../../scripts/check-workspace.ts) runs in every [gate](../../scripts/gate.ps1)
mode and in [CI](../../.github/workflows/ci.yml).

For T-08 the desktop uses [floorpov-combat-log](../../crates/floorpov-combat-log/src/lib.rs)
for [log interpretation](06-combat-log.md). The [reader comparison](../../src-tauri/src/combat_log/import.rs)
checks the same synthetic log through live, debug and import paths.

For T-09 `floorpov-wcl` handles [scan sessions](../../crates/floorpov-wcl/src/scan.rs),
[activity selection](../../crates/floorpov-wcl/src/selection.rs),
[authentication state](../../crates/floorpov-wcl/src/auth_service.rs), [API requests](../../crates/floorpov-wcl/src/client.rs),
[upload payloads](../../crates/floorpov-wcl/src/payload.rs),
[file uploads and segment delivery](../../crates/floorpov-wcl/src/upload.rs) and
[live reports and final drain](../../crates/floorpov-wcl/src/live.rs). The desktop
manages [saved login storage](../../src-tauri/src/wcl_upload/auth.rs),
[log I/O and worker dispatch](../../src-tauri/src/wcl_upload/core.rs). The
[parser and live stop rules](10-warcraft-logs.md) in D-04 and D-05 still apply.

The [save-error revision](../adr/0001-recording-workspace.md#follow-up-keep-recording-after-save-errors)
replaces the pause and confirmation rules in T-02 through T-05. See the
[reporting rules](13-target-architecture.md#after-a-save-error). The T-06
[policy](../../crates/floorpov-recording/src/lib.rs) and [sequence tests](../../crates/floorpov-recording/tests/decisions.rs)
cover these decisions with simulated native results. [Desktop adapter tests](../../src-tauri/src/recording/controller/tests.rs)
exercise listener loss, publication, restart and replacement with synthetic inputs. They do
not establish Windows renderer or hardware behavior.

For T-06 and T-11, the owner confirmed the [short-pull deletion rule](13-target-architecture.md#short-raid-recordings).
Keep the existing filenames. If storage cannot verify the saved file, keep it without
an extra notification.

For T-01 and T-10, the owner confirmed that [only the native controller ends a session](13-target-architecture.md#stop-during-a-writer-switch).
Capture can switch writers, but Stop takes precedence over a pending switch. The
[desktop session](03-recording.md#stop-and-save) enforces this rule today. See the
[scripted and Windows tests](14-migration-plan.md#5-capture-and-diagnostics).

## Needs evidence

| Question | How to resolve it |
| --- | --- |
| How much A/V drift occurs during sustained load or target loss? | Compare timed cues and queue counters using the [audio procedure](05-audio.md) on named hardware. The [60 FPS NVENC trial](../spikes/002-nvenc-60-fps.md) covers short synthetic runs only. [Clocked 4×](../spikes/003-clocked-wgc.md) has longer synthetic evidence on one NVIDIA system, not device audio or gameplay. |
| Can a retried report submission create duplicates? | Check the service contract or an authorized test environment with a simulated lost response. Local retry counts do not answer this. |
| What happens to a live report when the app exits mid-send? | Compare explicit live stop and app quit with synthetic input and a controlled endpoint. Record final batch and report closure separately. |

Attach [trial reports](../spikes/README.md) to the relevant entry. A failed trial, a
missing prerequisite and an untested assumption are different results.
