---
status: accepted
---

# Speed is judged by counted steps and a callgrind instruction count

Owner decision, 2026-12-23 (#1623). Supersedes ADR 0015.

The speed measuring code was about 6,250 lines: a before/after comparison with a Windows hardware-counter backend and
statistical verdicts, a calibration set with its own counts, and a tool that refitted the parser-work weights. Two refits
(#598, #828) left the weights as they were.

## Decision

- The daily measure is counted parser steps: `batch --work-columns`, then `parse_compare.py`.
- A parser speed claim also has a before/after instruction count from `rust/tools/instruction-count.ps1`, which runs callgrind
  over the parse only.
- The Windows counters, the verdict statistics and the weight refitting are gone. The parser-work report and its weights
  (200 / 1.25 / 0 / 150) stay as they are.

## Cost

Linux instruction counts can misjudge a filter's cost, by up to an order of magnitude in either direction against the Windows
counters. So a claim that is small, surprising or about a filter's own overhead also gets CPU time of the release binaries on
a few heavy words, and is labelled as such. `screen`, `suggest` and `stems` have no instruction count, only CPU time.
