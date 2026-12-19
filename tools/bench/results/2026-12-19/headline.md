Harness `bench-baseline-2026-12-14 (e1fdae014) + -PanGlossOnly (25 ms poll, outer 4 GB cgroup)`, 2026-12-19. Intel i7-12700 (12 cores, 20 threads); PanGloss v0.47.0 on Ubuntu 26.04 LTS (WSL2, 31.3 GB RAM) vs stored Machine baseline on Windows 10 (63.7 GB RAM). 10-minute limit per engine, 4 GB memory cap, 8 CPUs. HermitCrab for every grammar. PanGloss v0.47.0.

Total wall time, grammar loading included. PanGloss is timed on exactly the words the Machine run attempted and finished at least as many. "Faster" is rounded down.

**Machine as of early 2026** (HermitCrab 3.8.1)

| grammar | Machine | PanGloss, same words | PanGloss faster by at least |
|---|---|---|---:|
| indonesian | no claim: PanGloss wall time under 100 ms: use more words | | |
| aweti | 13 words in 600 s (out of memory) ‡ † | 24 words in 0.15 s | 3,900x |
| amharic | no claim: PanGloss wall time under 100 ms: use more words | | |
| mbugwe | 126 words in 600 s (time limit) ‡ † | 140 words in 0.15 s | 3,800x |
| sena | 3,142 words in 297 s (out of memory) ‡ † | 3,143 words in 0.33 s | 900x |
| tam | 6,959 words in 10.1 s | 6,959 words in 0.12 s | 82x |
| swh | 143 words in 203 s (out of memory) ‡ | 151 words in 0.10 s | 1,900x |
| sme | 0 words in 602 s (time limit) † | 8 words in 0.16 s | 3,700x § |

**Machine today** (HermitCrab 3.9.8)

| grammar | Machine | PanGloss, same words | PanGloss faster by at least |
|---|---|---|---:|
| indonesian | no claim: PanGloss wall time under 100 ms: use more words | | |
| aweti | 194 words in 14 s ‡ † | 194 words in 0.60 s | 23x |
| amharic | 669 words in 23 s ‡ † | 669 words in 0.17 s | 130x |
| mbugwe | 560 words in 600 s (time limit) ‡ | 577 words in 1.5 s | 390x |
| sena | 5,134 words in 67 s ‡ † | 5,134 words in 0.54 s | 120x |
| tam | 6,959 words in 6.7 s | 6,959 words in 0.12 s | 56x |
| swh | 4,421 words in 58 s ‡ | 4,421 words in 0.42 s | 130x |
| sme | 164 words in 600 s (time limit) ‡ † | 172 words in 0.41 s | 1,400x |

Read with these:

- Loading is included in every time (total wall time).
- Machine rows come from the stored 2026-12-14 Windows 10 baseline (tools/bench/baseline); PanGloss v0.47.0 ran via -PanGlossOnly on the same Intel i7-12700 under Ubuntu 26.04 LTS (WSL2) inside a 4 GB outer cgroup (MemoryMax + MemorySwapMax=0) with quiet-load gating (-MaxLoad 4.0 -MaxForeignCores 3.0; all PanGloss rows uncontested).
- Same-host v0.40.0 -> v0.47.0 Linux 3-trial medians (8 CPUs) improved 6 of 8 grammars: sena -34.1%, mbugwe -11.4%, tam -9.7%, indonesian -8.8%, swh -7.5%, amharic -6.5% (aweti +2.1%, sme +5.2% load-dominated). Short-run wall times also reflect fixing the 250 ms polling floor in compare-hermitcrab.ps1 / measure.ps1.
- tam, swh and sme have phonological rules, so they are compared in HermitCrab. Their FieldWorks projects have no ActiveParser set (XAmple by default); FieldWorks' own loader converted them and that conversion is in no time.
- swh uses the 2026-12-10 grammar: the 2026-11-03 copy has two "+" boundary markers and FieldWorks refuses it. Same 6,346 words.
- Words with characters a grammar does not define are not counted (swh 1,925, sena 1,012 of the full lists). sme uses 2,000 word types from the screen set.
- PanGloss is equivalent* to Machine: the asterisk is the documented divergences ([list](https://github.com/sillsdev/PanGloss/blob/main/docs/divergences/README.md)), mostly HermitCrab bugs PanGloss does not copy and work limits. PanGloss is timed on exactly the words Machine attempted and finishes at least as many.
- ‡ Machine errored on some words in this row. Errored words are not counted as finished; for swh and sena they are the words with characters the grammar does not define, for aweti, amharic and mbugwe the cause is unconfirmed.
- † Other load on the machine rose while this Machine row ran (a contested row).
- § Machine finished 0 words, so this is a ratio of times, not of work done.
- Run data and the manifest that picks each row: [tools/bench/results/2026-12-19](https://github.com/sillsdev/PanGloss/tree/main/tools/bench/results/2026-12-19).
