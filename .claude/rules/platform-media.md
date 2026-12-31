---
paths:
  - "src-tauri/src/recording/**"
  - "src-tauri/src/screenshot.rs"
  - "src-tauri/src/playback_window.rs"
  - "crates/**/src/**"
---

# Sound, video and operating systems

Read the relevant architecture pages for recording, video, audio and playback.
Apply these rules to platform and media code, not unrelated domain logic.

## What is known

- What a driver, a codec or a system does is a hypothesis until it was seen. Structures and numbers taken from memory
  or from another project are checked against the vendor's header or a machine, and the evidence goes into a
  `spike-report` before other code rests on it.
- Describe the setup without identifying the machine: a result on one GPU, driver or version of a system says nothing about the next.

## Code

- `unsafe` stays behind a safe API; every block states the invariant it relies on. No lint table looser than the
  crate has.
- A device, a driver or a permission may be missing or go away at any moment. That is a typed error and a way on
  (another encoder, no sound), not a panic.
- Real-time audio callbacks do not allocate, lock, log or wait.
- Prefer GPU-resident frames where the selected path supports them. Document CPU copies
  and measure their cost. Do not claim zero-copy from the encoder name.
- Screen capture or a microphone is only on when the user turned it on, and the user can see that it is.

## Trials

- Tests that need a screen, a camera, a microphone or a GPU are `#[ignore]`d with the reason, and run only with the
  owner's word where they touch their devices or screen.
- Titles of windows, names of devices and pictures of a screen are the owner's: print counts.
- Measure in a run of about a minute unless the qualification procedure specifies otherwise, with the numbers and the way to repeat it in the report.
