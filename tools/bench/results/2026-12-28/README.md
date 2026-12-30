# Parsing only, night of 28 December 2026

The data behind the tables in [`docs/benchmarks/README.md`](../../../../docs/benchmarks/README.md#current-results): PanGloss v0.57.0 (released Linux binary) against the C# HermitCrab 3.9.8 and 3.8.1, with 8 processor cores for each.

- `headline.json` names the folder behind every cell; `headline-data.json` and `headline.md` are made from it by [`update-numbers.ps1`](../../update-numbers.ps1).
- `stored-*`: C# from the stored baseline of 14 December 2026, PanGloss from this night. `fresh-*` and `public-*`: both from this night.
- In each `results.csv` the `comparator` row is C# and the `parse-only` row is the published PanGloss time: one pass over the words C# started, the median of five runs.
- Every PanGloss row was measured on a quiet machine (`contested` is `False`). Seven C# rows were contested: six of the stored ones, and `public-isl`.
- `fresh-381-indonesian` is a second run. In the first, PanGloss's five times differed by 41%, over the limit of 30%, so it gave no figure.
