---
status: accepted
---

# Keep recording control in Rust when the webview is unavailable

Rust manages the [recording session](../architecture/03-recording.md), but the
[current automatic policy](../architecture/07-auto-recording.md) needs React to act on the
next trigger. The owner chose native control so recording can continue during a renderer
outage. A failed save must pause automatic starts until the user acknowledges the error.

The owner accepted [T-01 through T-13](../architecture/12-decisions.md#target-decisions).
A root Cargo workspace separates the recording rules from hardware, log parsing, storage and
uploads. This costs a dependency check and more integration tests, but lets us test the policy
without opening a window or running WoW. Acceptance does not mean the migration has shipped.

## Follow-up: workspace enforcement

The owner approved the [initial dependency list](../architecture/13-target-architecture.md#dependency-rules)
and [workspace checks](../architecture/14-migration-plan.md#1-workspace-and-dependency-check)
before extracting application logic. Start with the desktop package alone. Add each library
with its first behavior. Check all declared internal dependencies, even those the current
build skips, so a change of platform or features cannot bypass the rules.

The recording interfaces and the order of later extractions remain proposals.
