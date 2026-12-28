# Parsing only, 28 December 2026

`parse-only.json` holds the tables in the main [README](../../../../README.md#performance): PanGloss v0.56.1 (released Linux binary) against the stored HermitCrab results in [`tools/bench/baseline`](../../baseline).

- `hc_elapsed_s`: elapsed time of the C# parse phase on 8 cores (`parse_ms` of the baseline). `hc_gc_pause_s`: the part of it in which .NET's memory clean-up held all threads.
- `pg_core_s`: PanGloss processor seconds (user and system, one thread) for the words C# attempted, less the time to load the grammar. The words were repeated `repeats` times and the time divided; best of three, except for the runs that take longer than 6 seconds.
- `ratio`: `hc_elapsed_s / pg_core_s`, 8 cores against one.
- `hc_finished`, `pg_finished`: words finished. The words PanGloss did not finish were all skipped for a letter that the grammar does not define; none reached a limit. `load_s`: PanGloss load time.
- The machine was busy (load average about 60), so this run does not meet the harness's quiet gate. A quiet run replaces it.

**Not used:** C# processor time as "8 cores times parse time". The baseline did not record processor time, and the clean-up pauses show that the cores were idle for much of it, so that product is several times too high. An estimate of C#'s time from PanGloss's counted work also failed: on seven stored lists, the first tenth of the words missed the measured total by up to 4.4 times.
