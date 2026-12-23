---
status: superseded by ADR 0029
---

# Instruction-comparison verdicts use Welch's t with a minimum effect

Owner decision, 2026-11-12 (#241). An instruction comparison decides from a Welch's t interval on
the per-round parse-only counts of each build, at 95% two-sided, together with a minimum effect of
0.5%. The decision also asked for the parse to be counted by its threads. That is not built: the
parse-only count stays a paired, per-round empty-list subtraction, because at `--threads 1` the
parse runs on the thread that loaded the grammar. The owner confirmed this deviation on 2026-11-12.

## Context

The former rule called a change real when it exceeded twice the larger max-min spread of either side's
repeats, plus the empty-list spread, with 0.5% as a floor. A max-min spread grows with the number of
repeats while the error of a mean shrinks, so more repeats made the rule less able to see a real
change; in simulation it read a build against itself as a change on 5.6% to 7.1% of grammars. Numbers:
[measurements](../research/instruction-verdict-measurements.md).

## Decision

- **Statistic.** Welch's t interval (95%, two-sided) for the difference of the two means, as a
  percentage of the earlier build. GO needs the interval below zero and a change of at least the
  minimum effect. NO-GO (regression) is the mirror. NO-GO (no change) needs the whole interval inside
  ±0.5%. Anything else is INCONCLUSIVE, which has its own exit code. The interval is printed on every
  comparison.
- **Repeats.** Five rounds per side on the Windows counters by default. Callgrind keeps two.
- **Rounds, not means.** Each round's empty-list run is subtracted from the same round's full run.
  Start-up variance therefore reaches the interval and does not hide in a subtracted mean.
- **Instrument check.** A build compared with itself must read neither GO nor regression. It runs once
  per machine session or when a verdict looks odd. It is not part of every comparison and sets no
  threshold.
- **Parse-only count.** A round's parse-only count is its full-list run minus the same side's
  empty-list run, not a per-thread count: at `--threads 1` the parse runs inline on the thread that
  loaded the grammar. Both backends keep the subtraction.
- **Equal-length neutral run names.** Each run's output files are named `sideA`/`sideB`, never
  `before`/`after`, because the old names biased a build compared with itself.

## Amendment (#277, #278): the parse is counted directly where the backend can

The subtraction stands only for a PMC binary that cannot mark its parse. Callgrind now collects only
inside `Morpher::parse_word_opts` (`--toggle-collect`), and the PMC backend counts what the process runs
between two phase-mark threads that `batch --phase-marks` starts at the edges of the parse loop. Both
builds must list the flag; otherwise the PMC run subtracts and refuses a grammar whose load exceeds
`-MaxLoadRatio` (default 4) times its parse. The two backends measure different scopes; the known caveat
(#294) is in the measurements note.

## Alternatives not taken

- **Counting the parse by its threads.** It is valid only at `--threads 2` or more, and that changes
  what is measured. The parse runs on pool threads through `hc_parse_batch`, not the sequential path
  the comparison uses. The pool threads' total for the same words also varied by 2.3% between two and
  four threads.
- **A marker at the start of the parse.** The counter would be read, or a trace event emitted, where
  the batch starts its first word, and only what follows would be counted. Both builds would need the
  marker, so it could not compare against a build made before it existed. It would also put the
  measuring inside the code being measured. It is the most likely follow-up if the subtraction's
  noise becomes the limit.

## Alternatives rejected

- **Pooled-SD t test.** It assumes the two builds vary alike. A change to the parser can change how
  much a build varies, for example through hash order, and Welch's t costs nothing extra.
- **A multiple of the max-min spread, floored by a no-change control.** The spread grows with repeats,
  as described above. A control's spread is one more noisy draw and does not make a threshold. A
  build against itself checks the setup; its spread does not belong in the rule.

## Consequences

- A comparison can now end INCONCLUSIVE (exit 11). That calls for more repeats or more words and is
  never read as a quiet GO.
- A grammar whose load dwarfs its parse stays hard to measure on the Windows counters while the
  subtraction stays. The wider interval now shows this, where before it could read as a false verdict.
- On the Windows counters a list of about 65 words gives an interval about ±0.6% to ±1% wide with five
  rounds, so a change near the 0.5% minimum effect needs more repeats or more words.
- The parser-work weights are checked against the same callgrind scope, not the PMC one: the standing calibration set
  (`rust/tools/calibration-set.ps1`, `docs/design/parse-cost.md`, "The standing calibration set") collects instructions inside
  `cost_calibrate::parse_one`, which wraps `parse_word_opts` (or the prefilter gate's parse). It stores per-family totals of change pairs
  scored as predicted against measured change, not verdicts, so this ADR's t test and minimum effect do not apply to it, and it has no
  PMC column.
