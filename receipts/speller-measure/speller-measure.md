# Speller measurement (#1059)

Counts and timings only; no word forms. Four grammars measured in parallel on a loaded host; load average (1/5/15 min) at each write: tam 52.33 55.78 55.42, swh 86.03 64.80 57.35, sme 47.40 57.90 57.02, ejg 53.19 53.19 53.43, on 20 cores. Absolute ms are inflated by contention. Seed 1059, suggest timeout 1000 ms (so the E2 search is cut short by the deadline on most words and "incomplete" is near 100%), `pangloss serve` default settings, one warm-up `suggest` per grammar first so the screen is built, uniform typo weights (keyboard weighting is the `SubstitutionPool` hook, #1058). "screen used a/b" counts answers with `screen: "used"`.

| grammar | edits | accepted words (corpus/stem) | typos | top-1 | top-5 | p50 ms | p99 ms | incomplete | screen used | screen unavailable | screen refused | screen rejection | budget p50 |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| tam | 1 | 496 (40/456) | 496 | 64.9% | 80.4% | 983 | 1025 | 50.4% | 496/496 | 0 | 0 | 71.8% | miss (<= 300) |
| tam | 2 | 496 (40/456) | 496 | 2.8% | 5.8% | 1002 | 1037 | 100.0% | 496/496 | 0 | 0 | 79.7% | miss (<= 1000) |
| swh | 1 | 500 (500/0) | 500 | 62.8% | 88.6% | 179 | 1010 | 15.6% | 500/500 | 0 | 0 | 81.7% | pass (<= 300) |
| swh | 2 | 500 (500/0) | 500 | 18.6% | 33.0% | 1001 | 1028 | 100.0% | 500/500 | 0 | 0 | 95.7% | miss (<= 1000) |
| sme | 1 | 500 (500/0) | 500 | 24.0% | 26.4% | 1002 | 1032 | 90.8% | 500/500 | 0 | 0 | 99.0% | miss (<= 300) |
| sme | 2 | 500 (500/0) | 500 | 0.2% | 0.6% | 1002 | 1041 | 100.0% | 500/500 | 0 | 0 | 99.3% | miss (<= 1000) |
| ejg | 1 | 500 (500/0) | 500 | 47.8% | 70.8% | 48 | 302 | 53.2% | 500/500 | 0 | 0 | 97.9% | pass (<= 300) |
| ejg | 2 | 500 (500/0) | 500 | 12.2% | 23.2% | 126 | 1014 | 100.0% | 500/500 | 0 | 0 | 99.4% | pass (<= 1000) |
