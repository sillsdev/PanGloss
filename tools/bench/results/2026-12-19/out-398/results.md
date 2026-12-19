# PanGloss vs HermitCrab / XAmple, wall-clock

Machine: 12th Gen Intel(R) Core(TM) i7-12700, 20 threads, 31.3 GB RAM, Ubuntu 26.04 LTS
Run: 2026-12-19 12:36:10Z, time limit 10m per engine run, 8 CPUs, memory cap 4 GB (outer cgroup (MemoryMax + MemorySwapMax=0)), HermitCrab NuGet 3.9.8, PanGloss v0.47.0.
Wall time includes grammar load; parse ms = wall minus load (for XAmple the load includes opening the FieldWorks project), so it includes process start, output writing and teardown. Speed-ups use parse ms; the time limit applies to wall. Load before/after is how many cores other processes kept busy; contested = it rose by more than 1 during the row. Errored = words whose parse threw; they are never finished.

| grammar | engine | version | row | comparator | cpus | words total | words attempted | words finished | words errored | wall ms | load ms | parse ms | exit | stopped at limit | avg MB | peak MB | hit memory cap | GC ms | parses | load before | load after | contested |
|---|---|---|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---|---:|---:|---|---:|---:|---:|---:|---|
| indonesian | HermitCrab | 3.9.8 | comparator | hermitcrab | 8 | 70 | 70 | 70 | 0 | 2174 | 147 | 2027 | 0 | False | 77.6 | 96.8 | False | 916 | 57 | 3 | 3.5 | False |
| indonesian | PanGloss | v0.47.0 | all-words | hermitcrab | 8 | 70 | 70 | 70 | 0 | 19 | 4 | 15 | 0 | False |  |  | False |  | 57 | 3 | 3 | False |
| aweti | HermitCrab | 3.9.8 | comparator | hermitcrab | 8 | 206 | 206 | 194 | 12 | 14060 | 1448 | 12612 | 0 | False | 448.8 | 656.4 | False | 5205 | 273 | 4 | 4.4 | True |
| aweti | PanGloss | v0.47.0 | all-words | hermitcrab | 8 | 206 | 206 | 194 | 0 | 597 | 45 | 552 | 0 | False | 105.1 | 108.1 | False |  | 270 | 2 | 2 | False |
| amharic | HermitCrab | 3.9.8 | comparator | hermitcrab | 8 | 673 | 673 | 669 | 4 | 23004 | 306 | 22698 | 0 | False | 150.5 | 244.8 | False | 13057 | 219 | 3 | 3.4 | True |
| amharic | PanGloss | v0.47.0 | all-words | hermitcrab | 8 | 673 | 673 | 669 | 0 | 165 | 22 | 143 | 0 | False |  |  | False |  | 219 | 3 | 3 | False |
| mbugwe | HermitCrab | 3.9.8 | comparator | hermitcrab | 8 | 1645 | 578 | 560 | 10 | 600332 | 1628 | 598704 | 0 | True | 2594.6 | 3115.2 | False | 458510 | 1680 | 4 | 2 | False |
| mbugwe | PanGloss | v0.47.0 | matched | hermitcrab | 8 | 578 | 578 | 577 | 0 | 1525 | 42 | 1483 | 0 | False | 94 | 110.1 | False |  | 1728 | 2 | 2 | False |
| sena | HermitCrab | 3.9.8 | comparator | hermitcrab | 8 | 6146 | 6146 | 5134 | 1012 | 66863 | 663 | 66200 | 0 | False | 185.6 | 315.9 | False | 33725 | 5816 | 3 | 2.4 | True |
| sena | PanGloss | v0.47.0 | all-words | hermitcrab | 8 | 6146 | 6146 | 5134 | 0 | 542 | 16 | 526 | 0 | False | 74.1 | 78.1 | False |  | 5816 | 2 | 2 | False |
| tam | HermitCrab | 3.9.8 | comparator | hermitcrab | 8 | 6959 | 6959 | 6959 | 0 | 6659 | 524 | 6135 | 0 | False | 115.7 | 134 | False | 1687 | 476 | 2 | 2.4 | False |
| tam | PanGloss | v0.47.0 | all-words | hermitcrab | 8 | 6959 | 6959 | 6959 | 0 | 117 | 20 | 97 | 0 | False |  |  | False |  | 476 | 1 | 1 | False |
| swh | HermitCrab | 3.9.8 | comparator | hermitcrab | 8 | 6346 | 6346 | 4421 | 1925 | 58364 | 1823 | 56541 | 0 | False | 395.2 | 452.1 | False | 29594 | 5979 | 3 | 2 | False |
| swh | PanGloss | v0.47.0 | all-words | hermitcrab | 8 | 6346 | 6346 | 4421 | 0 | 419 | 53 | 366 | 0 | False | 92.2 | 92.2 | False |  | 5979 | 1 | 1 | False |
| sme | HermitCrab | 3.9.8 | comparator | hermitcrab | 8 | 2000 | 173 | 164 | 1 | 600330 | 3128 | 597202 | 0 | True | 1525.9 | 1996 | False | 409981 | 168 | 2 | 1.4 | True |
| sme | PanGloss | v0.47.0 | matched | hermitcrab | 8 | 173 | 173 | 172 | 0 | 406 | 120 | 286 | 0 | False | 155.9 | 155.9 | False |  | 180 | 1 | 1 | False |

## Speed-up

A figure appears only when both rows ran the same word set, both exited 0 with the runner's final flag, PanGloss finished every word it attempted, PanGloss hit no cap and both parse times are at least 100 ms; otherwise "no claim" and the reason (claim.ps1).

- indonesian: no claim (PanGloss parse under 100 ms: use more words)
- aweti: no claim (the comparator errored on 12 words) (contested: the machine was not quiet)
- amharic: no claim (the comparator errored on 4 words) (contested: the machine was not quiet)
- mbugwe: no claim (the comparator errored on 10 words)
- sena: no claim (the comparator errored on 1012 words) (contested: the machine was not quiet)
- tam: no claim (PanGloss parse under 100 ms: use more words)
- swh: no claim (the comparator errored on 1925 words)
- sme: no claim (the comparator errored on 1 words) (contested: the machine was not quiet)

## Notes

- indonesian / HermitCrab / comparator: GC collections gen0/1/2: 135/76/24; stored Machine baseline (bench-baseline-2026-12-14 (e1fdae014), measured 2026-12-14), not re-measured
- indonesian / PanGloss / all-words: join with the baseline (indonesian/join.tsv): 70 of 70 words finished by PanGloss; same parse count on 70, Machine more on 0, PanGloss more on 0
- aweti / HermitCrab / comparator: GC collections gen0/1/2: 1761/371/16; 12 words errored (the parse threw); they are not finished; stored Machine baseline (bench-baseline-2026-12-14 (e1fdae014), measured 2026-12-14), not re-measured
- aweti / PanGloss / all-words: join with the baseline (aweti/join.tsv): 194 of 206 words finished by PanGloss; same parse count on 191, Machine more on 3, PanGloss more on 0
- amharic / HermitCrab / comparator: GC collections gen0/1/2: 2273/1050/239; 4 words errored (the parse threw); they are not finished; stored Machine baseline (bench-baseline-2026-12-14 (e1fdae014), measured 2026-12-14), not re-measured
- amharic / PanGloss / all-words: join with the baseline (amharic/join.tsv): 669 of 673 words finished by PanGloss; same parse count on 669, Machine more on 0, PanGloss more on 0
- mbugwe / HermitCrab / comparator: GC collections gen0/1/2: 56760/16741/253; 10 words errored (the parse threw); they are not finished; stored Machine baseline (bench-baseline-2026-12-14 (e1fdae014), measured 2026-12-14), not re-measured
- mbugwe / PanGloss / matched: matched to the 578 words HermitCrab attempted; join with the baseline (mbugwe/join.tsv): 577 of 578 words finished by PanGloss; same parse count on 560, Machine more on 0, PanGloss more on 17
- sena / HermitCrab / comparator: GC collections gen0/1/2: 10786/2587/232; 1012 words errored (the parse threw); they are not finished; stored Machine baseline (bench-baseline-2026-12-14 (e1fdae014), measured 2026-12-14), not re-measured
- sena / PanGloss / all-words: join with the baseline (sena/join.tsv): 5134 of 6146 words finished by PanGloss; same parse count on 5134, Machine more on 0, PanGloss more on 0
- tam / HermitCrab / comparator: GC collections gen0/1/2: 890/426/11; stored Machine baseline (bench-baseline-2026-12-14 (e1fdae014), measured 2026-12-14), not re-measured
- tam / PanGloss / all-words: join with the baseline (tam/join.tsv): 6959 of 6959 words finished by PanGloss; same parse count on 6959, Machine more on 0, PanGloss more on 0
- swh / HermitCrab / comparator: GC collections gen0/1/2: 7156/1655/178; 1925 words errored (the parse threw); they are not finished; stored Machine baseline (bench-baseline-2026-12-14 (e1fdae014), measured 2026-12-14), not re-measured
- swh / PanGloss / all-words: join with the baseline (swh/join.tsv): 4421 of 6346 words finished by PanGloss; same parse count on 4421, Machine more on 0, PanGloss more on 0
- sme / HermitCrab / comparator: GC collections gen0/1/2: 45522/19462/356; 1 words errored (the parse threw); they are not finished; stored Machine baseline (bench-baseline-2026-12-14 (e1fdae014), measured 2026-12-14), not re-measured
- sme / PanGloss / matched: matched to the 173 words HermitCrab attempted; join with the baseline (sme/join.tsv): 172 of 173 words finished by PanGloss; same parse count on 166, Machine more on 0, PanGloss more on 6
