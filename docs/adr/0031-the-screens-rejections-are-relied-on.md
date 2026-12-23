---
status: accepted
---

# The screen's rejections are relied on

Owner decision, 2026-12-23.

The screen ([ADR 0017](0017-screen-never-loses-an-hc-reading.md)) answers `no` only for a wordform HermitCrab gives no reading.

## Decision

- A word the screen rejects counts as having no reading and need not be parsed, including in a run that authorizes an Apply.
  No extra checking is built around the screen.
- A word later found to be wrongly rejected is a PanGloss defect and gets an issue.
- A word the screen leaves `undecided` is still parsed.
- A word that had a reading before a change and is rejected after it still counts as a lost reading.

## Trade-off

About 14 to 17% of parse work is saved on two measured grammars, against trusting the screen's tests.
