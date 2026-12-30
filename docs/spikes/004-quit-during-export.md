# 004. Quit during GPU report export

## Question

Does [quit preparation](../../src-tauri/src/recording/mod.rs) wait for the export worker
and retain a concurrent save failure? Returning early, losing that failure or blocking
later exports after a worker panic would violate [D-01 and D-10](../architecture/12-decisions.md).

## Setup

Windows 10.0.26300.10253, x86-64, Rust 1.99.0 (`x86_64-pc-windows-msvc`), Cargo 1.99.0,
FloorPoV 0.2.4, unoptimized test profile with debug info. The working tree was based
on `5261005d9c30b9bc481df1fd000befb683c36339` with the export owner and regression
changes applied. The [tests](../../src-tauri/src/recording/session/diagnostics/tests.rs)
use synthetic reports, isolated recording state, channels and a controlled blocking
worker. No encoder, graphics driver, audio device or installed app is part of the quit
fixture. The report's AMF setting is test data, not a hardware observation.

## Procedure and observed results

From `src-tauri`, the latest serial run per filter on the revised checkout:

```powershell
cargo test --locked --lib quit -- --test-threads=1
cargo test --locked --lib recording::session::diagnostics::tests:: -- --test-threads=1
```

| Filter | Passed | Failed | Ignored | Test time |
| --- | ---: | ---: | ---: | ---: |
| `quit` | 9 | 0 | 0 | 0.04 s |
| `recording::session::diagnostics::tests::` | 22 | 0 | 3 | 1.66 s |

The filters overlap. Times are harness totals, not exit latency. The three ignored
cases require interactive capture. The default `cargo test` run also passed (271 passed,
0 failed, 75 ignored). It includes [placement tests](../../src-tauri/src/playback_window.rs)
with their own Win32 test windows, not the FloorPoV window.

- `quit_waits_for_a_panicking_export_even_if_the_caller_disappears` aborted the invoking
  task after the worker started. A second export and a test were refused. Releasing the
  report did not release the worker. Quit remained pending for the 20 ms check with
  starts blocked. On release the worker panicked. The owner signaled completion, the
  export slot cleared and quit returned `Idle` within the 3 s test bound.
- `a_panicking_export_worker_releases_the_same_report_for_retry` returned `failed` after
  a panic. The same handle supplied identical bytes for failed, canceled and saved
  simulated outcomes. Another test could then enter.
- `quit_keeps_a_failed_save_that_finishes_while_export_is_pending` cleared the recording
  slot and delivered a partial-save error before signaling export completion. Quit
  returned `Saving` and the retained completion yielded `RecordingSaveError::Partial`.
  This checks the save decision, not presentation of an error dialog.

## Limits and follow-up

An existing user instance prevented an isolated app run. No launch, tray operation,
real Save As dialog, live capture or induced media failure was attempted. All manual
[Windows lifecycle checks](../windows-window-lifecycle.md) remain outstanding:

- Relaunch from Start, taskbar and shortcut while covered, minimized and hidden. Check
  focus, keyboard input, process reuse, recording continuity, a fresh launch after
  quit and, when available, signed update relaunch.
- Hide while recording, keep recording, confirm quit and repeat Quit or Alt+F4 during
  save. Check prompt ordering, child cleanup, playback and marker recovery. Check idle
  close, both tray preferences and fullscreen placement on reopen.
- In a disposable folder force a save failure and verify the visible error and continued
  app operation. Also repeat quit with a pending picker or authorized write and check
  that no second modal opens over it.

## Conclusion

The controlled cases support waiting for the worker and preserving the recording
result independently of the export outcome. They do not establish native foreground,
modal, media or exit behavior. Run the checklist in an isolated Windows profile before
claiming those behaviors are verified.
