# Interface

Follow docs/design/specs/TEMPLATE.md. Keep user-facing text plain. Reuse shared
React controls, theme tokens and layout conventions. Identify all new components,
assets, actions and capabilities. Keep transient selections local and use typed
Tauri commands for backend changes. Guard repeated clicks, stale responses and
rollback. Do not add a control without working behavior.

Test keyboard, focus order, pointer, disabled states, waits, errors, empty and
overflowing data, overlapping overlays and minimum width. Check motion with reduced
motion on and off. Verify controls in the actual app using synthetic data, not a
mock canvas. Get permission before opening visible windows or capturing a screen.
