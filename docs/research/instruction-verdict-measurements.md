# Instruction-comparison verdicts: measurements

Moved out of [ADR 0015](../adr/0015-instruction-verdict-statistics.md) when it was trimmed.

## Why the old rule failed

The former rule called a change real when it exceeded twice the larger max-min spread of either
side's repeats, plus the spread of the empty-list runs, with 0.5% as a floor. A max-min spread grows
with the number of repeats while the error of a mean shrinks, so more repeats made the rule less able
to see a real change. With two repeats the spread is a single draw. In simulation that read a build
against itself as a change on 5.6% to 7.1% of grammars, once the run noise reached 0.5%. On the
Windows counters the run noise is real: the same baseline and grammar printed noise figures from
0.12% to 1.03%. On callgrind with hash keys pinned it is under 0.005%.


## Why the parse is not counted by thread

- **Parse-only count: per-round paired subtraction, not threads.** The parse-only count of a round is
  that round's full-list run minus the same side's empty-list run. Thread attribution cannot count the
  parse at `--threads 1`: `pangloss batch` then takes its sequential path (`rust/crates/pg-cli/src/main.rs`,
  the `if threads == 1` branch) and parses each word inline on the main thread, the one that loaded
  the grammar. The rayon pool in `pg_parse::hc_parse_batch` is only built for two or more threads. A
  per-thread trace (65 words, one pinned CPU) confirmed it: at `--threads 1` the loading thread read
  344M with no words, 573M with the list and 790M with the list twice. At `--threads 2` it stayed at
  347M and the parse, about 225M, moved to two pool threads. Both backends keep the subtraction, so they
  count the same thing.
- **Equal-length neutral run names.** Each run's output files are named `sideA`/`sideB`, never
  `before`/`after`. With the old names a build compared with itself read +0.96% to +1.12% NO-GO
  (regression), all of it on the parsing thread of the run named `after`. Swapping the names moved
  the bias with them.


## Amendment (#277, #278): the parse is counted directly where the backend can

The subtraction deviation above stands only for a PMC binary that cannot mark its parse. On Swahili
(load 2.55G, parse 0.51G) and Cebuano (load 27.6G, parse 3.2G) the load's noise is larger than the
parse, so a build against itself read +4.3% or -15%, and #272 read +3.88% on Cebuano against +0.30%
inside `parse_word_opts`. Now callgrind collects only inside `Morpher::parse_word_opts`
(`--toggle-collect`), and the PMC backend counts what the process runs between two phase-mark threads
that `batch --phase-marks` starts (each spins about 60M instructions so the reader can tell it from loader threads) at the edges of the parse loop (the marker this ADR named as the likely
follow-up). Both builds must list the flag; otherwise the PMC run subtracts as before and refuses a
grammar whose load exceeds `-MaxLoadRatio` (default 4) times its parse. The trace reader also attributes
a context-switch gap to a process only when that process is its pid's last (#269).

The two backends measure different scopes: callgrind counts only inside `parse_word_opts`; the PMC
phase counts everything the parse thread runs between the markers (STARTED write, signature and TSV
formatting, kernel time). Known caveat (#294): the cebuano.json `HC_RSL=off` pair reads +5.59% on PMC
and +0.14% on callgrind.

