---
name: spike-report
description: Turn supplied FloorPoV hardware and performance evidence into a reproducible trial report. Use for GPU, encoder, audio or service experiments.
---

Read docs/spikes/README.md. This request authorizes documentation only unless the
user expressly approved testing. Do not start a recording, access a device or show
a window to fill an evidence gap. Never use private logs or identifying images.

Use template.md in this skill directory. Pick an unused three-digit prefix in
docs/spikes/ and name the file NNN-<subject>.md. Fill every section. For missing
data state what was not measured and why. Preserve the order of the successful and
failed commands; clearly label redactions. Keep sanitized assets in a dedicated
numbered folder. Confirm each measurement's unit, sample size and scope.

Label personal measurements observed, user accounts and references reported with
their source, and untested explanations assumed with a falsification check.
Include failed attempts and unresolved contradictions. Link the report to its
architecture context. A measured result alone does not approve an architecture change.
