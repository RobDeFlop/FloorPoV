# Review checklist

Start with the repository's coding guidelines, domain rules and architecture.
Read ui.md for src/ and design handoffs, domain.md for policies, services,
commands and crates, and capture.md for media, devices and platform integration.
Apply all relevant lists when crossing boundaries.

Check one coherent responsibility per unit, domain names, no duplicate policy,
unrelated churn, dead paths, placeholders or redundant comments. Reject panics
on external data and hidden lint or test failures. Test edge cases and recovery.
The source budget limits new code to 150 characters per line and
600 lines per file. Split by ownership. Preserve the existing exception ceiling.
