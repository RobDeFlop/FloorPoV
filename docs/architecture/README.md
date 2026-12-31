# FloorPoV architecture

Start with [the system map](01-system.md) for a cross-cutting change. Otherwise read the
page for the behavior you are changing. Each page names the code that owns the behavior,
what can fail and where to verify it. Source paths are relative to the repository root.

| If you are changing… | Read |
| --- | --- |
| Startup, process boundaries or Tauri commands | [01 System map](01-system.md) |
| Navigation, settings, shortcuts, tray or quit | [02 Desktop and settings](02-desktop.md) |
| Start, stop, save or recording events | [03 Recording session](03-recording.md) |
| Window selection, black frames, FFmpeg or video quality | [04 Video capture and encoding](04-video.md) |
| Game audio, desktop audio or sync | [05 Audio pipeline](05-audio.md) |
| Log rotation, event times or saved markers | [06 Combat log](06-combat-log.md) |
| Automatic starts, stops or short pulls | [07 Auto-recording](07-auto-recording.md) |
| Library selection, comparison, notes or export | [08 Playback and analysis](08-playback.md) |
| File ownership, recovery or deletion | [09 Storage and retention](09-storage.md) |
| Authentication, scans or live reports | [10 Warcraft Logs](10-warcraft-logs.md) |
| Build, checks, packaging or updates | [11 Quality and release](11-quality-and-release.md) |
| Tradeoffs, target decisions or evidence gaps | [12 Decision log](12-decisions.md) |
| Recording control, crate ownership or dependency rules | [13 Target architecture](13-target-architecture.md) |
| Workspace rollout, acceptance checks or switching controllers | [14 Migration plan](14-migration-plan.md) |

## What the pages establish

Pages 01–11 describe the checked-in implementation. The recording pages cover `1407394`
(0.2.4). Page 12 separates implemented behavior from accepted targets. Page 13 describes
the target and the current dependency rules. Page 14 links the workspace checks and tests
for the standalone recording policy, combat log readers and Warcraft Logs scans, selection,
authentication, API client, payloads, file uploads and live reports. It also covers
[recording metadata](09-storage.md#metadata-updates) and [Windows targets, audio capture and media checks](14-migration-plan.md#5-capture-and-diagnostics)
and proposes the remaining migration.
Update the affected pages with the code. Cite a symbol or focused test for behavior and a
[trial report](../spikes/README.md) for results that depend on a machine or service.

The [implementation plan](../implementation-plan.md) describes the original sequence of
work. For example, its single `recording.rs` and fixed High bitrate do not describe the
current recording modules or bitrate calculation. Use the subsystem pages to find the
implementation. If it differs from an accepted decision, flag the conflict before choosing
which to change. A proposal in the decision log is not approval.
