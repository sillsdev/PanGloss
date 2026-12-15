# PanGloss vs HermitCrab / XAmple, wall-clock

Machine: 12th Gen Intel(R) Core(TM) i7-12700, 12 cores / 20 threads, 63.7 GB RAM, Microsoft Windows 10.0.26300
Run: 2026-12-15 00:39:49Z, time limit 10m per engine run, 8 CPUs, memory cap 4 GB (Windows Job Object (JOB_OBJECT_LIMIT_JOB_MEMORY, a commit limit)), HermitCrab NuGet 3.8.1, PanGloss v0.40.0.
Wall time includes grammar load; parse ms = wall minus load (for XAmple the load includes opening the FieldWorks project), so it includes process start, output writing and teardown. Speed-ups use parse ms; the time limit applies to wall. Load before/after is how many cores other processes kept busy; contested = it rose by more than 1 during the row. Errored = words whose parse threw; they are never finished.

| grammar | engine | version | row | comparator | cpus | words total | words attempted | words finished | words errored | wall ms | load ms | parse ms | exit | stopped at limit | avg MB | peak MB | hit memory cap | GC ms | parses | load before | load after | contested |
|---|---|---|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---|---:|---:|---|---:|---:|---:|---:|---|
| swh | HermitCrab | 3.8.1 | comparator | hermitcrab | 8 | 6346 | 178 | 143 | 27 | 202802 | 1821 | 200981 | -536852669 | False | 2298.6 | 4119 | True | 73068 | 199 | 4 | 2 | False |
| swh | PanGloss | v0.40.0 | all-words | hermitcrab | 8 | 6346 | 6346 | 4421 | 0 | 823 | 49 | 774 | 0 | False | 30.2 | 48.6 | False |  | 5979 | 2 | 2 | False |
| swh | PanGloss | v0.40.0 | matched | hermitcrab | 8 | 178 | 178 | 151 | 0 | 278 | 49 | 229 | 0 | False |  | 38.1 | False |  | 215 | 2 | 2 | False |

## Speed-up

A figure appears only when both rows ran the same word set, both exited 0 with the runner's final flag, PanGloss finished every word it attempted, PanGloss hit no cap and both parse times are at least 100 ms; otherwise "no claim" and the reason (claim.ps1).

- swh: no claim (the comparator hit the memory cap)

## Notes

- swh / HermitCrab / comparator: MEMORY CAP HIT (4 GB): exit -536852669; GC collections gen0/1/2: 44953/1865/19; result is a non-final snapshot: the runner did not end cleanly; 27 words errored (the parse threw); they are not finished
- swh / PanGloss / matched: matched to the 178 words HermitCrab attempted; cap hit: no speed claim
