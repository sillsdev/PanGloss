PanGloss v0.57.0 against the C# HermitCrab, the parser it is a port of. Both read the same words with the same grammars. **Each had 8 processor cores.**

**Against HermitCrab 3.9.8** (the newest release)

| Grammar | Words tried | C# finished | C#, 8 cores | PanGloss, 8 cores | PanGloss is faster by |
|---|---:|---:|---:|---:|---:|
| North Sámi | 173 of 2,000 | 164 | 597 s | 0.12 s | at least 5,100× † |
| Mbugwe | 578 of 1,645 | 560 | 599 s | 1.2 s | at least 480× |
| Amharic | 673 (all) | 669 | 19 s | 0.078 s | 240× |
| Indonesian | 70 (all) | 70 | 1.9 s | 0.0098 s | 190× |
| Sena | 6,146 (all) | 5,134 | 57 s | 0.36 s | 150× |
| Swahili | 6,346 (all) | 4,421 | 48 s | 0.33 s | 140× |
| Awetí | 206 (all) | 194 | 12 s | 0.12 s | 99× |
| Tamil | 6,959 (all) | 6,959 | 5.3 s | 0.065 s | 81× |

**Against HermitCrab 3.8.1** (early 2026)

| Grammar | Words tried | C# finished | C#, 8 cores | PanGloss, 8 cores | PanGloss is faster by |
|---|---:|---:|---:|---:|---:|
| North Sámi | 8 of 2,000 | 0 | 599 s | 0.017 s | at least 36,000× † |
| Amharic | 179 of 673 | 136 | 600 s | 0.026 s | at least 23,000× † |
| Swahili | 178 of 6,346 | 143 | 201 s | 0.012 s | at least 16,000× |
| Awetí | 27 of 206 | 13 | 598 s | 0.039 s | at least 15,000× † |
| Mbugwe | 140 of 1,645 | 126 | 599 s | 0.088 s | at least 6,700× † |
| Sena | 3,695 of 6,146 | 3,142 | 296 s | 0.24 s | at least 1,200× † |
| Indonesian | 70 (all) | 70 | 2.9 s | 0.0099 s | 290× |
| Tamil | 6,959 (all) | 6,959 | 9.5 s | 0.070 s | 130× |

**Against HermitCrab 3.9.8** (the newest release, grammars and word lists that are public)

| Grammar | Words tried | C# finished | C#, 8 cores | PanGloss, 8 cores | PanGloss is faster by |
|---|---:|---:|---:|---:|---:|
| Icelandic | 269 of 9,588 | 261 | 598 s | 0.077 s | at least 7,700× † |
| Tamil | 14,334 (all) | 14,250 | 501 s | 2.2 s | 220× |
| Swahili | 6,705 (all) | 6,683 | 191 s | 1.0 s | 180× |
| Cebuano | 7,044 (all) | 7,039 | 84 s | 0.89 s | 94× |
| Turkish | 11,089 (all) | 11,066 | 50 s | 0.73 s | 68× |

**How to read the numbers**

- **The times cover parsing only.** Loading the grammar is left out on both sides. PanGloss loads each of these grammars in under half a second.
- **Both had 8 processor cores.** Each time is the time that passed while the parser worked through the words.
- **C# had 10 minutes and 4 GB of memory for each grammar.** "N of M" means that it had started N words when its time or memory ran out. PanGloss is timed on those same N words. Where C# stopped with words left, the true difference is larger: **at least**. "(all)" means that C# started every word of the list.
- **PanGloss times** are one pass over those words, the median of five runs (one run when it takes over a minute). There is no figure where the five differ by more than 30%.
- **Words that C# did not finish** had run out of time or memory, have letters that the grammar does not define (above all in Swahili and Sena), or stopped with an error whose cause we have not confirmed (a few in Mbugwe, and with 3.8.1 also in Amharic and Awetí).
- **PanGloss reached no limit** in any row with a figure. The only words it did not parse have letters that the grammar does not define (12 in Awetí, 4 in Amharic, 1 in Mbugwe, 1,012 in Sena, 1,925 in Swahili, 1 in North Sámi, 84 in Tamil, 23 in Turkish, 5 in Cebuano). C# does not parse those either.
- **Same answers:** the known differences between the two parsers are listed in [docs/divergences](https://github.com/sillsdev/PanGloss/blob/main/docs/divergences/README.md).
- Factors are rounded down to two figures.
- † Other programs made the machine busier during this run.

**What to keep in mind:** Where C# stopped before the end of a list in the first two tables, its time is a stored one from 14 December 2026: the same kind of processor (Intel i7-12700), under Windows, with other programs running during some of the runs. All other C# times, and all PanGloss times, are from the night of 28 December 2026 on one Linux machine that was kept quiet. † stands only on C# runs. A busier machine can slow C# down, so those factors may be somewhat too high. Much of C#'s time is memory clean-up, during which its cores wait: 410 of the 597 seconds for North Sámi with 3.9.8. 2026-12-28, harness `bench-parse-only a7f31ce8e`, Intel i7-12700 (12 cores, 20 threads); PanGloss and the C# runs of 28 December on Ubuntu 26.04 LTS under WSL2, the stored C# results on Windows 10. Data: [`tools/bench/results/2026-12-28`](https://github.com/sillsdev/PanGloss/tree/main/tools/bench/results/2026-12-28).
