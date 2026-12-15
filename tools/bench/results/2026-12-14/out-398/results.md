# PanGloss vs HermitCrab / XAmple, wall-clock

Harness: bench-baseline-2026-12-14 (e1fdae014)

Machine: 12th Gen Intel(R) Core(TM) i7-12700, 12 cores / 20 threads, 63.7 GB RAM, Microsoft Windows 10.0.26300
Run: 2026-12-15 00:02:48Z, time limit 10m per engine run, 8 CPUs, memory cap 4 GB (Windows Job Object (JOB_OBJECT_LIMIT_JOB_MEMORY, a commit limit)), HermitCrab NuGet 3.9.8, PanGloss v0.40.0.
Wall time includes grammar load; parse ms = wall minus load (for XAmple the load includes opening the FieldWorks project), so it includes process start, output writing and teardown. Speed-ups use parse ms; the time limit applies to wall. Load before/after is how many cores other processes kept busy; contested = it rose by more than 1 during the row. Errored = words whose parse threw; they are never finished.

| grammar | engine | version | row | comparator | cpus | words total | words attempted | words finished | words errored | wall ms | load ms | parse ms | exit | stopped at limit | avg MB | peak MB | hit memory cap | GC ms | parses | load before | load after | contested |
|---|---|---|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---|---:|---:|---|---:|---:|---:|---:|---|
| indonesian | HermitCrab | 3.9.8 | comparator | hermitcrab | 8 | 70 | 70 | 70 | 0 | 2174 | 147 | 2027 | 0 | False | 77.6 | 96.8 | False | 916 | 57 | 3 | 3.5 | False |
| indonesian | PanGloss | v0.40.0 | all-words | hermitcrab | 8 | 70 | 70 | 70 | 0 | 277 | 3 | 274 | 0 | False |  | 12.1 | False |  | 57 | 3 | 3 | False |
| aweti | HermitCrab | 3.9.8 | comparator | hermitcrab | 8 | 206 | 206 | 194 | 12 | 14060 | 1448 | 12612 | 0 | False | 448.8 | 656.4 | False | 5205 | 273 | 4 | 4.4 | True |
| aweti | PanGloss | v0.40.0 | all-words | hermitcrab | 8 | 206 | 206 | 194 | 0 | 808 | 44 | 764 | 0 | False | 20.4 | 33.5 | False |  | 270 | 3 | 3 | False |
| amharic | HermitCrab | 3.9.8 | comparator | hermitcrab | 8 | 673 | 673 | 669 | 4 | 23004 | 306 | 22698 | 0 | False | 150.5 | 244.8 | False | 13057 | 219 | 3 | 3.4 | True |
| amharic | PanGloss | v0.40.0 | all-words | hermitcrab | 8 | 673 | 673 | 669 | 0 | 273 | 18 | 255 | 0 | False |  | 21.4 | False |  | 219 | 3 | 3 | False |
| mbugwe | HermitCrab | 3.9.8 | comparator | hermitcrab | 8 | 1645 | 578 | 560 | 10 | 600332 | 1628 | 598704 | 0 | True | 2594.6 | 3115.2 | False | 458510 | 1680 | 4 | 2 | False |
| mbugwe | PanGloss | v0.40.0 | all-words | hermitcrab | 8 | 1645 | 1645 | 1643 | 0 | 8284 | 40 | 8244 | 0 | False | 38.9 | 49 | False |  | 4111 | 2 | 1.8 | False |
| mbugwe | PanGloss | v0.40.0 | matched | hermitcrab | 8 | 578 | 578 | 577 | 0 | 2407 | 34 | 2373 | 0 | False | 26.8 | 33.2 | False |  | 1728 | 2 | 2 | False |
| sena | HermitCrab | 3.9.8 | comparator | hermitcrab | 8 | 6146 | 6146 | 5134 | 1012 | 66863 | 663 | 66200 | 0 | False | 185.6 | 315.9 | False | 33725 | 5816 | 3 | 2.4 | True |
| sena | PanGloss | v0.40.0 | all-words | hermitcrab | 8 | 6146 | 6146 | 5134 | 0 | 1079 | 14 | 1065 | 0 | False | 21.6 | 32 | False |  | 5816 | 2 | 2 | False |
| tam | HermitCrab | 3.9.8 | comparator | hermitcrab | 8 | 6959 | 6959 | 6959 | 0 | 6659 | 524 | 6135 | 0 | False | 115.7 | 134 | False | 1687 | 476 | 2 | 2.4 | False |
| tam | PanGloss | v0.40.0 | all-words | hermitcrab | 8 | 6959 | 6959 | 6959 | 0 | 276 | 20 | 256 | 0 | False |  | 20.5 | False |  | 476 | 3 | 3 | False |
| swh | HermitCrab | 3.9.8 | comparator | hermitcrab | 8 | 6346 |  |  |  |  |  |  |  |  |  |  |  |  |  |  |  |  |
| swh | PanGloss | v0.40.0 | all-words | hermitcrab | 8 | 6346 | 6346 | 4421 | 0 | 539 | 88 | 451 | 0 | False | 26.9 | 57.3 | False |  | 5737 | 2 | 2 | False |
| sme | HermitCrab | 3.9.8 | comparator | hermitcrab | 8 | 2000 | 173 | 164 | 1 | 600330 | 3128 | 597202 | 0 | True | 1525.9 | 1996 | False | 409981 | 168 | 2 | 1.4 | True |
| sme | PanGloss | v0.40.0 | all-words | hermitcrab | 8 | 2000 | 2000 | 1955 | 0 | 5899 | 122 | 5777 | 0 | False | 92.6 | 112.4 | False |  | 1179 | 2 | 2.2 | False |
| sme | PanGloss | v0.40.0 | matched | hermitcrab | 8 | 173 | 173 | 172 | 0 | 822 | 130 | 692 | 0 | False | 66.3 | 109.3 | False |  | 180 | 2 | 2 | False |

## Speed-up

A figure appears only when both rows ran the same word set, both exited 0 with the runner's final flag, PanGloss finished every word it attempted, PanGloss hit no cap and both parse times are at least 100 ms; otherwise "no claim" and the reason (claim.ps1).

- indonesian: both finished all words; PanGloss is 7.4x faster (2027 ms vs 274 ms parse time)
- aweti: no claim (the comparator errored on 12 words) (contested: the machine was not quiet)
- amharic: no claim (the comparator errored on 4 words) (contested: the machine was not quiet)
- mbugwe: no claim (the comparator errored on 10 words)
- sena: no claim (the comparator errored on 1012 words) (contested: the machine was not quiet)
- tam: both finished all words; PanGloss is 24.0x faster (6135 ms vs 256 ms parse time)
- swh: no claim (the comparator has no time)
- sme: no claim (the comparator errored on 1 words) (contested: the machine was not quiet)

## Notes

- indonesian / HermitCrab / comparator: GC collections gen0/1/2: 135/76/24
- aweti / HermitCrab / comparator: GC collections gen0/1/2: 1761/371/16; 12 words errored (the parse threw); they are not finished
- amharic / HermitCrab / comparator: GC collections gen0/1/2: 2273/1050/239; 4 words errored (the parse threw); they are not finished
- mbugwe / HermitCrab / comparator: GC collections gen0/1/2: 56760/16741/253; 10 words errored (the parse threw); they are not finished
- mbugwe / PanGloss / matched: matched to the 578 words HermitCrab attempted
- sena / HermitCrab / comparator: GC collections gen0/1/2: 10786/2587/232; 1012 words errored (the parse threw); they are not finished
- tam / HermitCrab / comparator: GC collections gen0/1/2: 890/426/11
- swh / HermitCrab / comparator: skipped: XampleProjector project failed (exit 5)
- sme / HermitCrab / comparator: GC collections gen0/1/2: 45522/19462/356; 1 words errored (the parse threw); they are not finished
- sme / PanGloss / matched: matched to the 173 words HermitCrab attempted
