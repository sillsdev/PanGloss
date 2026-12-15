# PanGloss vs HermitCrab / XAmple, wall-clock

Harness: bench-baseline-2026-12-14 (e1fdae014)

Machine: 12th Gen Intel(R) Core(TM) i7-12700, 12 cores / 20 threads, 63.7 GB RAM, Microsoft Windows 10.0.26300
Run: 2026-12-15 00:15:20Z, time limit 10m per engine run, 8 CPUs, memory cap 4 GB (Windows Job Object (JOB_OBJECT_LIMIT_JOB_MEMORY, a commit limit)), HermitCrab NuGet 3.8.1, PanGloss v0.40.0.
Wall time includes grammar load; parse ms = wall minus load (for XAmple the load includes opening the FieldWorks project), so it includes process start, output writing and teardown. Speed-ups use parse ms; the time limit applies to wall. Load before/after is how many cores other processes kept busy; contested = it rose by more than 1 during the row. Errored = words whose parse threw; they are never finished.

| grammar | engine | version | row | comparator | cpus | words total | words attempted | words finished | words errored | wall ms | load ms | parse ms | exit | stopped at limit | avg MB | peak MB | hit memory cap | GC ms | parses | load before | load after | contested |
|---|---|---|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---|---:|---:|---|---:|---:|---:|---:|---|
| indonesian | HermitCrab | 3.8.1 | comparator | hermitcrab | 8 | 70 | 70 | 70 | 0 | 3530 | 141 | 3389 | 0 | False | 100.7 | 122.6 | False | 1470 | 57 | 2 | 2 | False |
| indonesian | PanGloss | v0.40.0 | all-words | hermitcrab | 8 | 70 | 70 | 70 | 0 | 296 | 3 | 293 | 0 | False |  | 12.2 | False |  | 57 | 4 | 4 | False |
| tam | HermitCrab | 3.8.1 | comparator | hermitcrab | 8 | 6959 | 6959 | 6959 | 0 | 10143 | 491 | 9652 | 0 | False | 119.7 | 132.4 | False | 3295 | 424 | 2 | 3 | False |
| tam | PanGloss | v0.40.0 | all-words | hermitcrab | 8 | 6959 | 6959 | 6959 | 0 | 276 | 27 | 249 | 0 | False |  | 20.5 | False |  | 476 | 6 | 6 | False |
| swh | HermitCrab | 3.8.1 | comparator | hermitcrab | 8 | 6346 |  |  |  |  |  |  |  |  |  |  |  |  |  |  |  |  |
| swh | PanGloss | v0.40.0 | all-words | hermitcrab | 8 | 6346 | 6346 | 4421 | 0 | 542 | 93 | 449 | 0 | False | 26.6 | 56.6 | False |  | 5737 | 4 | 4 | False |
| sme | HermitCrab | 3.8.1 | comparator | hermitcrab | 8 | 2000 | 8 | 0 | 0 | 601991 | 3021 | 598970 | 0 | True | 2534.6 | 3110.8 | False | 422487 | 0 | 2 | 1.8 | True |
| sme | PanGloss | v0.40.0 | all-words | hermitcrab | 8 | 2000 | 2000 | 1955 | 0 | 5917 | 115 | 5802 | 0 | False | 87.1 | 104.6 | False |  | 1179 | 2 | 2.2 | False |
| sme | PanGloss | v0.40.0 | matched | hermitcrab | 8 | 8 | 8 | 8 | 0 | 268 | 116 | 152 | 0 | False |  | 89.8 | False |  | 8 | 2 | 2 | False |

## Speed-up

A figure appears only when both rows ran the same word set, both exited 0 with the runner's final flag, PanGloss finished every word it attempted, PanGloss hit no cap and both parse times are at least 100 ms; otherwise "no claim" and the reason (claim.ps1).

- indonesian: both finished all words; PanGloss is 11.6x faster (3389 ms vs 293 ms parse time)
- tam: both finished all words; PanGloss is 38.8x faster (9652 ms vs 249 ms parse time)
- swh: no claim (the comparator has no time)
- sme: HermitCrab did not finish in 10m; on the same 8 words PanGloss is **at least 3940.5x** faster (598970 ms vs 152 ms parse time) (contested: the machine was not quiet)

## Notes

- indonesian / HermitCrab / comparator: GC collections gen0/1/2: 236/106/28
- tam / HermitCrab / comparator: GC collections gen0/1/2: 2016/308/18
- swh / HermitCrab / comparator: skipped: XampleProjector project failed (exit 5)
- sme / HermitCrab / comparator: GC collections gen0/1/2: 67850/17174/157
- sme / PanGloss / matched: matched to the 8 words HermitCrab attempted
