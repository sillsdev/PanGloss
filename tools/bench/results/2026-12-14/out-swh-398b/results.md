# PanGloss vs HermitCrab / XAmple, wall-clock

Machine: 12th Gen Intel(R) Core(TM) i7-12700, 12 cores / 20 threads, 63.7 GB RAM, Microsoft Windows 10.0.26300
Run: 2026-12-15 00:42:33Z, time limit 10m per engine run, 8 CPUs, memory cap 4 GB (Windows Job Object (JOB_OBJECT_LIMIT_JOB_MEMORY, a commit limit)), HermitCrab NuGet 3.9.8, PanGloss v0.40.0.
Wall time includes grammar load; parse ms = wall minus load (for XAmple the load includes opening the FieldWorks project), so it includes process start, output writing and teardown. Speed-ups use parse ms; the time limit applies to wall. Load before/after is how many cores other processes kept busy; contested = it rose by more than 1 during the row. Errored = words whose parse threw; they are never finished.

| grammar | engine | version | row | comparator | cpus | words total | words attempted | words finished | words errored | wall ms | load ms | parse ms | exit | stopped at limit | avg MB | peak MB | hit memory cap | GC ms | parses | load before | load after | contested |
|---|---|---|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---|---:|---:|---|---:|---:|---:|---:|---|
| swh | HermitCrab | 3.9.8 | comparator | hermitcrab | 8 | 6346 | 6346 | 4421 | 1925 | 58364 | 1823 | 56541 | 0 | False | 395.2 | 452.1 | False | 29594 | 5979 | 3 | 2 | False |
| swh | PanGloss | v0.40.0 | all-words | hermitcrab | 8 | 6346 | 6346 | 4421 | 0 | 797 | 49 | 748 | 0 | False | 29.5 | 47.6 | False |  | 5979 | 2 | 2 | False |

## Speed-up

A figure appears only when both rows ran the same word set, both exited 0 with the runner's final flag, PanGloss finished every word it attempted, PanGloss hit no cap and both parse times are at least 100 ms; otherwise "no claim" and the reason (claim.ps1).

- swh: no claim (the comparator errored on 1925 words)

## Notes

- swh / HermitCrab / comparator: GC collections gen0/1/2: 7156/1655/178; 1925 words errored (the parse threw); they are not finished
