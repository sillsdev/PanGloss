# PanGloss vs HermitCrab / XAmple, wall-clock

Harness: bench-baseline-2026-12-14 (e1fdae014)

Machine: 12th Gen Intel(R) Core(TM) i7-12700, 12 cores / 20 threads, 63.7 GB RAM, Microsoft Windows 10.0.26300
Run: 2026-12-14 22:35:18Z, time limit 10m per engine run, 8 CPUs, memory cap 4 GB (Windows Job Object (JOB_OBJECT_LIMIT_JOB_MEMORY, a commit limit)), HermitCrab NuGet 3.8.1, PanGloss v0.40.0.
Wall time includes grammar load; parse ms = wall minus load (for XAmple the load includes opening the FieldWorks project), so it includes process start, output writing and teardown. Speed-ups use parse ms; the time limit applies to wall. Load before/after is how many cores other processes kept busy; contested = it rose by more than 1 during the row. Errored = words whose parse threw; they are never finished.

| grammar | engine | version | row | comparator | cpus | words total | words attempted | words finished | words errored | wall ms | load ms | parse ms | exit | stopped at limit | avg MB | peak MB | hit memory cap | GC ms | parses | load before | load after | contested |
|---|---|---|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---|---:|---:|---|---:|---:|---:|---:|---|
| indonesian | HermitCrab | 3.8.1 | comparator | hermitcrab | 8 | 70 | 70 | 70 | 0 | 5066 | 221 | 4845 | 0 | False | 108.1 | 162 | False | 2330 | 57 | 10 | 8 | False |
| indonesian | PanGloss | v0.40.0 | all-words | hermitcrab | 8 | 70 | 70 | 70 | 0 | 292 | 3 | 289 | 0 | False |  | 12.3 | False |  | 57 | 9 | 9 | False |
| aweti | HermitCrab | 3.8.1 | comparator | hermitcrab | 8 | 206 | 27 | 13 | 10 | 600325 | 2083 | 598242 | 3 | False | 2808.5 | 3114.2 | True | 401330 | 16 | 7 | 3.8 | True |
| aweti | PanGloss | v0.40.0 | all-words | hermitcrab | 8 | 206 | 206 | 194 | 0 | 810 | 41 | 769 | 0 | False | 20.8 | 34.6 | False |  | 270 | 3 | 3 | False |
| aweti | PanGloss | v0.40.0 | matched | hermitcrab | 8 | 27 | 27 | 24 | 0 | 279 | 43 | 236 | 0 | False |  | 23.6 | False |  | 38 | 3 | 3 | False |
| amharic | HermitCrab | 3.8.1 | comparator | hermitcrab | 8 | 673 | 179 | 136 | 35 | 600261 | 278 | 599983 | 0 | True | 2828.2 | 3111.2 | False | 531403 | 26 | 3 | 2.6 | True |
| amharic | PanGloss | v0.40.0 | all-words | hermitcrab | 8 | 673 | 673 | 669 | 0 | 275 | 18 | 257 | 0 | False |  | 21.5 | False |  | 219 | 2 | 2 | False |
| amharic | PanGloss | v0.40.0 | matched | hermitcrab | 8 | 179 | 179 | 175 | 0 | 282 | 18 | 264 | 0 | False |  | 19.9 | False |  | 65 | 2 | 2 | False |
| mbugwe | HermitCrab | 3.8.1 | comparator | hermitcrab | 8 | 1645 | 140 | 126 | 6 | 600323 | 1452 | 598871 | 0 | True | 2761.6 | 3112.5 | False | 484564 | 463 | 2 | 3 | True |
| mbugwe | PanGloss | v0.40.0 | all-words | hermitcrab | 8 | 1645 | 1645 | 1643 | 0 | 8008 | 36 | 7972 | 0 | False | 39.6 | 50.3 | False |  | 4111 | 4 | 2.2 | False |
| mbugwe | PanGloss | v0.40.0 | matched | hermitcrab | 8 | 140 | 140 | 140 | 0 | 272 | 34 | 238 | 0 | False |  | 21 | False |  | 520 | 2 | 2 | False |
| sena | HermitCrab | 3.8.1 | comparator | hermitcrab | 8 | 6146 | 3695 | 3142 | 552 | 297065 | 599 | 296466 | 3 | False | 2028.1 | 3113.6 | True | 184782 | 3654 | 2 | 2 | True |
| sena | PanGloss | v0.40.0 | all-words | hermitcrab | 8 | 6146 | 6146 | 5134 | 0 | 1088 | 15 | 1073 | 0 | False | 21.6 | 31.7 | False |  | 5816 | 2 | 3 | False |
| sena | PanGloss | v0.40.0 | matched | hermitcrab | 8 | 3695 | 3695 | 3143 | 0 | 809 | 15 | 794 | 0 | False | 16.8 | 27.2 | False |  | 3654 | 2 | 2 | False |
| tam | XAmple | FieldWorks 9 xample.dll | comparator | xample | 1 | 6959 | 6959 | 6959 | 0 | 2665 | 1244 | 1421 | 0 | False | 84.5 | 119.9 | False |  | 294 | 2 | 1.5 | False |
| tam | PanGloss | v0.40.0 | all-words | xample | 8 | 6959 | 6959 | 6959 | 0 | 275 | 41 | 234 | 0 | False |  | 28.4 | False |  | 476 | 2 | 2 | False |
| swh | XAmple | FieldWorks 9 xample.dll | comparator | xample | 8 | 6346 |  |  |  |  |  |  |  |  |  |  |  |  |  |  |  |  |
| swh | PanGloss | v0.40.0 | all-words | xample | 8 | 6346 | 6346 | 4421 | 0 | 547 | 85 | 462 | 0 | False | 26.8 | 56.9 | False |  | 5737 | 2 | 2 | False |
| sme | XAmple | FieldWorks 9 xample.dll | comparator | xample | 1 | 2000 | 2000 | 2000 | 0 | 7503 | 1658 | 5845 | 0 | False | 136 | 160.1 | False |  | 377 | 2 | 1.8 | False |
| sme | PanGloss | v0.40.0 | all-words | xample | 8 | 2000 | 2000 | 1997 | 0 | 6187 | 312 | 5875 | 0 | False | 116.8 | 138 | False |  | 1179 | 2 | 2.2 | False |

## Speed-up

A figure appears only when both rows ran the same word set, both exited 0 with the runner's final flag, PanGloss finished every word it attempted, PanGloss hit no cap and both parse times are at least 100 ms; otherwise "no claim" and the reason (claim.ps1).

- indonesian: both finished all words; PanGloss is 16.8x faster (4845 ms vs 289 ms parse time)
- aweti: no claim (the comparator hit the memory cap) (contested: the machine was not quiet)
- amharic: no claim (the comparator errored on 35 words) (contested: the machine was not quiet)
- mbugwe: no claim (the comparator errored on 6 words) (contested: the machine was not quiet)
- sena: no claim (the comparator hit the memory cap) (contested: the machine was not quiet)
- tam: both finished all words; PanGloss is 6.1x faster (1421 ms vs 234 ms parse time)
- swh: no claim (the comparator has no time)
- sme: no claim (PanGloss finished 1997 of 2000 attempted words (of 2000))

## Notes

- indonesian / HermitCrab / comparator: GC collections gen0/1/2: 230/104/24
- aweti / HermitCrab / comparator: MEMORY CAP HIT (4 GB): HermitCrab threw OutOfMemoryException (the .NET heap limit follows the memory cap); GC collections gen0/1/2: 38819/4530/119; 10 words errored (the parse threw); they are not finished
- aweti / PanGloss / matched: matched to the 27 words HermitCrab attempted; cap hit: no speed claim
- amharic / HermitCrab / comparator: GC collections gen0/1/2: 26164/11513/317; 35 words errored (the parse threw); they are not finished
- amharic / PanGloss / matched: matched to the 179 words HermitCrab attempted
- mbugwe / HermitCrab / comparator: GC collections gen0/1/2: 57511/15916/234; 6 words errored (the parse threw); they are not finished
- mbugwe / PanGloss / matched: matched to the 140 words HermitCrab attempted
- sena / HermitCrab / comparator: MEMORY CAP HIT (4 GB): HermitCrab threw OutOfMemoryException (the .NET heap limit follows the memory cap); GC collections gen0/1/2: 48590/8402/104; 552 words errored (the parse threw); they are not finished
- sena / PanGloss / matched: matched to the 3695 words HermitCrab attempted; cap hit: no speed claim
- swh / XAmple / comparator: skipped: XampleProjector project failed (exit 5)
