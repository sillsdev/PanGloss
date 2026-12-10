# Speller measurement (#1059)

Counts and timings only; no word forms. Measured on the PanGloss main commit `dbf090753` (this branch's merge base). Grammars are measured one at a time against `pangloss serve` defaults, on a 20-core host that was not idle: the `load` column is the 1-minute load average when that grammar started and finished, and absolute ms are inflated by it. Seed 1059, request timeout 10000 ms, at most 10 suggestions, one warm-up request per grammar so the screen is built, uniform typo weights (keyboard weighting is the `SubstitutionPool` hook, #1058).

- `deadline`: the search stopped on the request timeout. `more behind`: it stopped incomplete for another reason, in practice a full suggestion list with more candidates behind it. A search that neither stopped is complete.
- `screen rejection` is screened-out over candidates reached before the search stopped, including case and diacritic candidates; on a search the deadline cut short it describes the cheap prefix of the candidate order.
- `budget p50` compares the p50 with the #919 budget (E1 0.3 s, E2 1 s); with the timeout above the budget, a deadline-bound search is distinguishable from a slow one.

| grammar | edits | accepted words (corpus/stem) | typos | top-1 | top-5 | p50 ms | p99 ms | deadline | more behind | skipped | screen used | screen unavailable | screen refused | screen rejection | budget p50 | load |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| ejg | 1 | 500 (500/0) | 500 | 47.8% | 70.8% | 36 | 214 | 0.0% | 53.2% | 0 | 500/500 | 0 | 0 | 97.9% | pass (<= 300) | 48.62 to 43.10 |
| ejg | 2 | 500 (500/0) | 500 | 12.8% | 24.6% | 106 | 10028 | 4.6% | 95.4% | 0 | 500/500 | 0 | 0 | 99.8% | pass (<= 1000) | 48.62 to 43.10 |
| swh | 1 | 500 (500/0) | 500 | 63.0% | 88.8% | 125 | 1076 | 0.0% | 11.0% | 0 | 500/500 | 0 | 0 | 81.5% | pass (<= 300) | 47.11 to 60.50 |
| swh | 2 | 500 (500/0) | 500 | 27.4% | 54.2% | 1536 | 10065 | 16.0% | 66.0% | 0 | 500/500 | 0 | 0 | 98.2% | miss (<= 1000) | 47.11 to 60.50 |
| tam | 1 | 496 (40/456) | 496 | 69.8% | 88.7% | 606 | 3419 | 0.0% | 1.8% | 0 | 496/496 | 0 | 0 | 70.0% | miss (<= 300) | 52.47 to 46.57 |
| tam | 2 | 496 (40/456) | 496 | 38.9% | 57.5% | 10001 | 10551 | 65.9% | 34.1% | 0 | 496/496 | 0 | 0 | 88.9% | miss (<= 1000) | 52.47 to 46.57 |
| sme | 1 | 500 (500/0) | 500 | 64.6% | 74.0% | 634 | 10012 | 5.6% | 0.0% | 0 | 500/500 | 0 | 0 | 97.8% | miss (<= 300) | 43.46 to 52.33 |
| sme | 2 | 500 (500/0) | 500 | 36.4% | 48.4% | 10002 | 10770 | 91.4% | 8.2% | 0 | 500/500 | 0 | 0 | 99.7% | miss (<= 1000) | 43.46 to 52.33 |
