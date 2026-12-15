Harness `bench-baseline-2026-12-14 (e1fdae014)`, 2026-12-14. Windows 10, Intel i7-12700 (12 cores, 20 threads), 63.7 GB RAM. 10-minute limit per engine, 4 GB memory cap, 8 CPUs. HermitCrab for every grammar. PanGloss v0.40.0.

Total wall time, grammar loading included. PanGloss is timed on exactly the words the Machine run attempted and finished at least as many. "Faster" is rounded down.

**Machine as of early 2026** (HermitCrab 3.8.1)

| grammar | Machine | PanGloss, same words | PanGloss faster by at least |
|---|---|---|---:|
| indonesian | 70 words in 3.5 s | 70 words in 0.30 s | 11x |
| aweti | 13 words in 600 s (out of memory) ‡ † | 24 words in 0.28 s | 2,100x |
| amharic | 136 words in 600 s (time limit) ‡ † | 175 words in 0.28 s | 2,100x |
| mbugwe | 126 words in 600 s (time limit) ‡ † | 140 words in 0.27 s | 2,200x |
| sena | 3,142 words in 297 s (out of memory) ‡ † | 3,143 words in 0.81 s | 360x |
| tam | 6,959 words in 10.1 s | 6,959 words in 0.28 s | 36x |
| swh | 143 words in 203 s (out of memory) ‡ | 151 words in 0.28 s | 720x |
| sme | 0 words in 602 s (time limit) † | 8 words in 0.27 s | 2,200x § |

**Machine today** (HermitCrab 3.9.8)

| grammar | Machine | PanGloss, same words | PanGloss faster by at least |
|---|---|---|---:|
| indonesian | 70 words in 2.2 s | 70 words in 0.28 s | 7x |
| aweti | 194 words in 14 s ‡ † | 194 words in 0.81 s | 17x |
| amharic | 669 words in 23 s ‡ † | 669 words in 0.27 s | 84x |
| mbugwe | 560 words in 600 s (time limit) ‡ | 577 words in 2.4 s | 240x |
| sena | 5,134 words in 67 s ‡ † | 5,134 words in 1.1 s | 61x |
| tam | 6,959 words in 6.7 s | 6,959 words in 0.28 s | 24x |
| swh | 4,421 words in 58 s ‡ | 4,421 words in 0.80 s | 73x |
| sme | 164 words in 600 s (time limit) ‡ † | 172 words in 0.82 s | 730x |

Read with these:

- Loading is included in every time (total wall time).
- tam, swh and sme have phonological rules, so they are compared in HermitCrab. Their FieldWorks projects have no ActiveParser set (XAmple by default); FieldWorks' own loader converted them and that conversion is in no time.
- swh uses the 2026-12-10 grammar: the 2026-11-03 copy has two "+" boundary markers and FieldWorks refuses it. Same 6,346 words.
- Words with characters a grammar does not define are not counted (swh 1,925, sena 1,012 of the full lists). sme uses 2,000 word types from the screen set.
- One measurement per cell, and the quiet wait was off (other load on the machine was allowed), so treat a ratio as the least it can be, not a precise figure.
- PanGloss is equivalent* to Machine: the asterisk is the documented divergences ([list](https://github.com/sillsdev/PanGloss/blob/main/docs/divergences/README.md)), mostly HermitCrab bugs PanGloss does not copy and work limits. PanGloss is timed on exactly the words Machine attempted and finishes at least as many.
- ‡ Machine errored on some words in this row. Errored words are not counted as finished; for swh and sena they are the words with characters the grammar does not define, for aweti, amharic and mbugwe the cause is unconfirmed.
- † Other load on the machine rose while this Machine row ran (a contested row).
- § Machine finished 0 words, so this is a ratio of times, not of work done.
- Run data and the manifest that picks each row: [tools/bench/results/2026-12-14](https://github.com/sillsdev/PanGloss/tree/main/tools/bench/results/2026-12-14).
