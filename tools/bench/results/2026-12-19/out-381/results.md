# PanGloss vs HermitCrab / XAmple, wall-clock

Machine: 12th Gen Intel(R) Core(TM) i7-12700, 20 threads, 31.3 GB RAM, Ubuntu 26.04 LTS
Run: 2026-12-19 12:34:09Z, time limit 10m per engine run, 8 CPUs, memory cap 4 GB (outer cgroup (MemoryMax + MemorySwapMax=0)), HermitCrab NuGet 3.8.1, PanGloss v0.47.0.
Wall time includes grammar load; parse ms = wall minus load (for XAmple the load includes opening the FieldWorks project), so it includes process start, output writing and teardown. Speed-ups use parse ms; the time limit applies to wall. Load before/after is how many cores other processes kept busy; contested = it rose by more than 1 during the row. Errored = words whose parse threw; they are never finished.

| grammar | engine | version | row | comparator | cpus | words total | words attempted | words finished | words errored | wall ms | load ms | parse ms | exit | stopped at limit | avg MB | peak MB | hit memory cap | GC ms | parses | load before | load after | contested |
|---|---|---|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---|---:|---:|---|---:|---:|---:|---:|---|
| indonesian | HermitCrab | 3.8.1 | comparator | hermitcrab | 8 | 70 | 70 | 70 | 0 | 3530 | 141 | 3389 | 0 | False | 100.7 | 122.6 | False | 1470 | 57 | 2 | 2 | False |
| indonesian | PanGloss | v0.47.0 | all-words | hermitcrab | 8 | 70 | 70 | 70 | 0 | 40 | 13 | 27 | 0 | False |  |  | False |  | 57 | 2 | 2 | False |
| aweti | HermitCrab | 3.8.1 | comparator | hermitcrab | 8 | 206 | 27 | 13 | 10 | 600325 | 2083 | 598242 | 3 | False | 2808.5 | 3114.2 | True | 401330 | 16 | 7 | 3.8 | True |
| aweti | PanGloss | v0.47.0 | matched | hermitcrab | 8 | 27 | 27 | 24 | 0 | 151 | 44 | 107 | 0 | False |  |  | False |  | 38 | 2 | 2 | False |
| amharic | HermitCrab | 3.8.1 | comparator | hermitcrab | 8 | 673 | 179 | 136 | 35 | 600261 | 278 | 599983 | 0 | True | 2828.2 | 3111.2 | False | 531403 | 26 | 3 | 2.6 | True |
| amharic | PanGloss | v0.47.0 | matched | hermitcrab | 8 | 179 | 179 | 175 | 0 | 53 | 19 | 34 | 0 | False |  |  | False |  | 65 | 1 | 1 | False |
| mbugwe | HermitCrab | 3.8.1 | comparator | hermitcrab | 8 | 1645 | 140 | 126 | 6 | 600323 | 1452 | 598871 | 0 | True | 2761.6 | 3112.5 | False | 484564 | 463 | 2 | 3 | True |
| mbugwe | PanGloss | v0.47.0 | matched | hermitcrab | 8 | 140 | 140 | 140 | 0 | 155 | 34 | 121 | 0 | False |  |  | False |  | 520 | 1 | 1 | False |
| sena | HermitCrab | 3.8.1 | comparator | hermitcrab | 8 | 6146 | 3695 | 3142 | 552 | 297065 | 599 | 296466 | 3 | False | 2028.1 | 3113.6 | True | 184782 | 3654 | 2 | 2 | True |
| sena | PanGloss | v0.47.0 | matched | hermitcrab | 8 | 3695 | 3695 | 3143 | 0 | 329 | 17 | 312 | 0 | False | 70.4 | 70.4 | False |  | 3654 | 1 | 1 | False |
| tam | HermitCrab | 3.8.1 | comparator | hermitcrab | 8 | 6959 | 6959 | 6959 | 0 | 10143 | 491 | 9652 | 0 | False | 119.7 | 132.4 | False | 3295 | 424 | 2 | 3 | False |
| tam | PanGloss | v0.47.0 | all-words | hermitcrab | 8 | 6959 | 6959 | 6959 | 0 | 123 | 20 | 103 | 0 | False |  |  | False |  | 476 | 1 | 1 | False |
| swh | HermitCrab | 3.8.1 | comparator | hermitcrab | 8 | 6346 | 178 | 143 | 27 | 202802 | 1821 | 200981 | -536852669 | False | 2298.6 | 4119 | True | 73068 | 199 | 4 | 2 | False |
| swh | PanGloss | v0.47.0 | matched | hermitcrab | 8 | 178 | 178 | 151 | 0 | 103 | 65 | 38 | 0 | False |  |  | False |  | 215 | 1 | 1 | False |
| sme | HermitCrab | 3.8.1 | comparator | hermitcrab | 8 | 2000 | 8 | 0 | 0 | 601991 | 3021 | 598970 | 0 | True | 2534.6 | 3110.8 | False | 422487 | 0 | 2 | 1.8 | True |
| sme | PanGloss | v0.47.0 | matched | hermitcrab | 8 | 8 | 8 | 8 | 0 | 160 | 117 | 43 | 0 | False |  |  | False |  | 8 | 1 | 1 | False |

## Speed-up

A figure appears only when both rows ran the same word set, both exited 0 with the runner's final flag, PanGloss finished every word it attempted, PanGloss hit no cap and both parse times are at least 100 ms; otherwise "no claim" and the reason (claim.ps1).

- indonesian: no claim (PanGloss parse under 100 ms: use more words)
- aweti: no claim (the comparator hit the memory cap) (contested: the machine was not quiet)
- amharic: no claim (the comparator errored on 35 words) (contested: the machine was not quiet)
- mbugwe: no claim (the comparator errored on 6 words) (contested: the machine was not quiet)
- sena: no claim (the comparator hit the memory cap) (contested: the machine was not quiet)
- tam: both finished all words; PanGloss is 93.7x faster (9652 ms vs 103 ms parse time)
- swh: no claim (the comparator hit the memory cap)
- sme: no claim (PanGloss parse under 100 ms: use more words) (contested: the machine was not quiet)

## Notes

- indonesian / HermitCrab / comparator: GC collections gen0/1/2: 236/106/28; stored Machine baseline (bench-baseline-2026-12-14 (e1fdae014), measured 2026-12-14), not re-measured
- indonesian / PanGloss / all-words: join with the baseline (indonesian/join.tsv): 70 of 70 words finished by PanGloss; same parse count on 70, Machine more on 0, PanGloss more on 0
- aweti / HermitCrab / comparator: MEMORY CAP HIT (4 GB): HermitCrab threw OutOfMemoryException (the .NET heap limit follows the memory cap); GC collections gen0/1/2: 38819/4530/119; 10 words errored (the parse threw); they are not finished; stored Machine baseline (bench-baseline-2026-12-14 (e1fdae014), measured 2026-12-14), not re-measured
- aweti / PanGloss / matched: matched to the 27 words HermitCrab attempted; cap hit: no speed claim; join with the baseline (aweti/join.tsv): 24 of 27 words finished by PanGloss; same parse count on 15, Machine more on 0, PanGloss more on 9
- amharic / HermitCrab / comparator: GC collections gen0/1/2: 26164/11513/317; 35 words errored (the parse threw); they are not finished; stored Machine baseline (bench-baseline-2026-12-14 (e1fdae014), measured 2026-12-14), not re-measured
- amharic / PanGloss / matched: matched to the 179 words HermitCrab attempted; join with the baseline (amharic/join.tsv): 175 of 179 words finished by PanGloss; same parse count on 143, Machine more on 0, PanGloss more on 32
- mbugwe / HermitCrab / comparator: GC collections gen0/1/2: 57511/15916/234; 6 words errored (the parse threw); they are not finished; stored Machine baseline (bench-baseline-2026-12-14 (e1fdae014), measured 2026-12-14), not re-measured
- mbugwe / PanGloss / matched: matched to the 140 words HermitCrab attempted; join with the baseline (mbugwe/join.tsv): 140 of 140 words finished by PanGloss; same parse count on 126, Machine more on 0, PanGloss more on 14
- sena / HermitCrab / comparator: MEMORY CAP HIT (4 GB): HermitCrab threw OutOfMemoryException (the .NET heap limit follows the memory cap); GC collections gen0/1/2: 48590/8402/104; 552 words errored (the parse threw); they are not finished; stored Machine baseline (bench-baseline-2026-12-14 (e1fdae014), measured 2026-12-14), not re-measured
- sena / PanGloss / matched: matched to the 3695 words HermitCrab attempted; cap hit: no speed claim; join with the baseline (sena/join.tsv): 3143 of 3695 words finished by PanGloss; same parse count on 3143, Machine more on 0, PanGloss more on 0
- tam / HermitCrab / comparator: GC collections gen0/1/2: 2016/308/18; stored Machine baseline (bench-baseline-2026-12-14 (e1fdae014), measured 2026-12-14), not re-measured
- tam / PanGloss / all-words: join with the baseline (tam/join.tsv): 6959 of 6959 words finished by PanGloss; same parse count on 6907, Machine more on 0, PanGloss more on 52
- swh / HermitCrab / comparator: MEMORY CAP HIT (4 GB): exit -536852669; GC collections gen0/1/2: 44953/1865/19; result is a non-final snapshot: the runner did not end cleanly; 27 words errored (the parse threw); they are not finished; stored Machine baseline (bench-baseline-2026-12-14 (e1fdae014), measured 2026-12-14), not re-measured
- swh / PanGloss / matched: matched to the 178 words HermitCrab attempted; cap hit: no speed claim; no word-by-word join: the baseline has no per-word file for this grammar or PanGloss wrote no TSV
- sme / HermitCrab / comparator: GC collections gen0/1/2: 67850/17174/157; stored Machine baseline (bench-baseline-2026-12-14 (e1fdae014), measured 2026-12-14), not re-measured
- sme / PanGloss / matched: matched to the 8 words HermitCrab attempted; join with the baseline (sme/join.tsv): 8 of 8 words finished by PanGloss; same parse count on 1, Machine more on 0, PanGloss more on 7
