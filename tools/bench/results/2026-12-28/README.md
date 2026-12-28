# Parsing only, 28 December 2026

`parse-only.json` holds the tables in the main [README](../../../../README.md#performance): PanGloss v0.56.1 (released Linux binary) against the stored HermitCrab results in [`tools/bench/baseline`](../../baseline).

- `hc_core_s`: C# processor seconds. When C# stopped at a limit with words left, 8 cores times its parse time, since every core was busy; when it reached the end of the list, the sum of its per-word (elapsed) times; a word that ended in an error counts as 0.
- `pg_core_s`: PanGloss processor seconds (user and system, one thread) for the words C# attempted, less the time to load the grammar. The words were repeated `repeats` times and the time divided; best of three, except for the runs that take longer than 6 seconds.
- `hc_finished`, `pg_finished`: words finished. `load_s`: PanGloss load time.
- The machine was busy (load average about 60), so this run does not meet the harness's quiet gate. A quiet run replaces it.

C#'s time is never estimated from PanGloss's counted work: tried on seven stored lists, the first tenth of the words missed the measured total by up to 4.4 times.
