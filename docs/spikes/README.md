# Technical trials

Use a trial when a decision depends on behavior outside the codebase: a driver, encoder,
device, Windows build or external service. Save the result as `NNN-<subject>.md` using
the next free number. Link it from the relevant [architecture page](../architecture/README.md)
or [decision](../architecture/12-decisions.md). Use synthetic data. Omit credentials,
personal paths, player identities and private logs.

## Report template

- **Question:** What choice depends on the result? What outcome would change it?
- **Setup:** Commit, build, operating system, hardware, driver and runtime versions,
  input fixture and settings that affect the outcome.
- **Procedure:** Exact commands or actions, duration, repetitions and comparison case.
- **Observed:** Measurements with units, failures and sanitized evidence. If blocked,
  name the missing prerequisite and which steps did not run.
- **Limits:** What remains untested? Which results apply only to this setup?
- **Conclusion:** What does the evidence support? Separate any recommendation from
  an approved decision and link the follow-up.
