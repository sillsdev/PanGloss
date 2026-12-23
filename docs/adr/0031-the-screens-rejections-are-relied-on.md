---
status: accepted
---

# The screen's rejections are relied on

Owner decision, 2026-12-23.

The screen ([ADR 0017](0017-screen-never-loses-an-hc-reading.md)) answers `no` only for a wordform HermitCrab gives no reading.

## Decision

The owner's points:

- A caller relies on the screen's rejections, in a run that authorizes an Apply too.
- A word later found to be wrongly rejected is a PanGloss defect and gets an issue.

## What follows from it

These are ours, not the owner's words.

- A rejected word counts as having no reading and need not be parsed. No extra checking is built around the screen.
- A word the screen leaves `undecided` is still parsed.
- A word that had a reading before a change and is rejected after it still counts as a lost reading.

## Trade-off

The words the screen rejects carry 14% (North Sámi) and 17% (Tamil) of corpus parse work, measured on 400 words per
grammar. That work is saved by trusting the screen's tests in place of parsing.
