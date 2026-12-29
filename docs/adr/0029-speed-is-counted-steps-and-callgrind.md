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
- The verdict statistics and the weight refitting are gone. The parser-work report and its weights
  (200 / 1.25 / 0 / 150) stay as they are.
- `rust/tools/instruction-count-windows.ps1` counts two `pangloss.exe` with the Windows hardware counters. It is a check
  that callgrind still holds there, not a second measure and not a gate: callgrind decides. Run it after a change of
  compiler, allocator, processor or build profile, and for a doubtful filter change.

## Checked against Windows, 2026-12-28

On four pairs of released versions over up to six grammars, callgrind was within 0.84 points of the Windows counters on all
18 comparisons, with the same direction wherever Windows moved 1% or more. Counted steps were off by up to 15 points and
the cost column by up to 6, so size a speed change, or say it has none, by callgrind.

## Cost

Linux instruction counts can misjudge a filter's cost, by up to an order of magnitude in either direction against the Windows
counters. So a claim that is small, surprising or about a filter's own overhead also gets CPU time of the release binaries on
a few heavy words, and is labelled as such. `screen`, `suggest` and `stems` have no instruction count, only CPU time.
