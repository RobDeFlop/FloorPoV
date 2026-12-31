---
paths:
  - "src/**"
  - "docs/design/specs/**"
---

# Client window

Read the desktop and playback architecture pages for affected screens.

## Framework

- Use the existing React, Tailwind and Tauri stack. Check installed versions before
  relying on APIs. Reuse shared components, commands and styles before adding variants.
- Keep media processing out of React. Do not send decoded frames through UI events.

## State and mutation

- Keep window-only selections local unless explicitly persisted. Send typed commands
  through existing services. Treat backend events as asynchronous, not acknowledgments.
- Guard repeated input while busy and provide feedback and rollback on failure.
- No inert controls. Disable unavailable actions with an explanation or omit them.

## Look

- Use named theme tokens for colors, spacing, radii and type. Document new tokens.
- Follow project copy rules. Errors state what happened and what the user can do.
- Cover default, hover, pressed, focused, disabled, empty, loading and failed states.
  Check single and many rows, long content, overlays and the smallest supported window.
- Verify keyboard navigation, focus, accessible names and global hotkeys where applicable.
  Check animation frames and reduced motion, not just implementation code.

## Design handoff

- Build visible changes from the standalone handoff in `docs/design/specs/`.
  Only the designer edits Mazok and design specs. Escalate missing or ambiguous layouts.
- Preserve adjacent UI. Comparison kits and contextual frames are not deliverables.

## Trials and automation

- Use isolated browser profiles and synthetic data. Follow the screenshot procedure in
  `.pi/prompts/dev-loop.md`. Never operate the user's running client. Ask before opening
  a visible window, taking focus or capturing their screen. Avoid the primary monitor.
- Automation uses the same commands, permissions and state as the app. Do not introduce
  a production debug bypass. Verify behavior separately from screenshots.
