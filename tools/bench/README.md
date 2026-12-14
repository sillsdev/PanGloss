# Overnight benchmark: PanGloss against HermitCrab or XAmple

`compare-hermitcrab.ps1` times a published comparator against a published PanGloss release on a list of grammars, in wall-clock time. The comparator is SIL.Machine's HermitCrab from NuGet (run by `hc-runner`, a small net8 console) or the real XAmple, one per grammar, never both. Issue: sillsdev/PanGloss#1255.

## Run it

```
pwsh tools/bench/compare-hermitcrab.ps1 -Grammars tools/bench/samples/grammars.example.json `
  -PanGlossVersion v0.39.32 -TimeLimit 20m -Cpus 8 -MemoryCapGB 4 -OutDir bench-out
```

It first prints the predicted maximum total time (every grammar hitting its limit, comparator and PanGloss), waits until the machine is unloaded, then runs. Output: `results.csv`, `results.md` (table, speed-up lines, notes), and per grammar the raw files (`words.txt`, engine stdout/stderr, PanGloss TSV, HermitCrab per-word counts).

| Input | Meaning |
|---|---|
| `-Grammars` | CSV or JSON list with `name`, `project`, `words`, `comparator` (`auto`, `hermitcrab`, `xample`; default `auto` = the project's selected parser; XAmple when `ActiveParser` is absent or the parameters are malformed, as FieldWorks does: liblcm `src/SIL.LCModel/DomainImpl/OverridesLing_MoClasses.cs:4198-4217` (`MoMorphData.ActiveParser` returns "XAmple" by default), read by FieldWorks `Src/LexText/ParserCore/ParserWorker.cs:63`). `project` is a `.fwdata` or HermitCrab XML (`.xml`). Relative paths resolve against the list. |
| `-MachineVersion` | NuGet `SIL.Machine.Morphology.HermitCrab`, default `3.9.8`, the newest that `hc-runner` compiles against (`latest` takes the newest stable). 3.8.x also builds: it has no per-word parallelism cap, so there `-Cpus` limits the word workers and the CPU affinity, and HermitCrab chooses its own per-word parallelism. Versions before 3.8 are untested. Every row prints the version it used. |
| `-PanGlossVersion` | Release tag; the asset for this OS and CPU is downloaded and its sha256 checked. |
| `-TimeLimit` | Per engine run, whole process including grammar load. Default 20m. |
| `-Cpus` | Default all. HermitCrab gets it as `maxDegreeOfParallelism` and as the number of word workers; PanGloss as `batch --threads`. |
| `-MemoryCapGB` | Default 4. |
| `-MaxWords` | Use the first N words of each file (a smoke run). |
| `-HcProjectDll` | Linux: `HcProject.dll` built from fieldworks-parser-conformance `tools/hc-project` (needs SIL's ICU 70, see its README). Projects a `.fwdata` to HermitCrab XML with FieldWorks' own loader. |
| `-XampleProjector` | Windows: `XampleProjector.exe` from `tools/xample-projector` (needs FieldWorks 9). Projects a `.fwdata` and runs the real XAmple (`parse`). |
| `-MaxLoad`, `-MaxForeignCores`, `-ContestedCores`, `-WaitMinutes` | Load gate and contested threshold below. |

A `.fwdata` listed as HermitCrab needs `-HcProjectDll` or `-XampleProjector`; there is no loader of our own, and PanGloss's own `export-hc-xml` is not used because it would test PanGloss's import, not FieldWorks'. A grammar listed as `.xml` needs neither. PanGloss reads the same HermitCrab XML as HermitCrab does; for an XAmple row it reads the `.fwdata`.

## What a run does

1. Takes one `stile admit --lease` for the whole run when `stile` exists (`stile admit` has no `--exclusive`; the lease asks for `-Cpus` jobs).
2. Per run, waits until the 1-minute load average (Linux, first run only) and the cores other processes keep busy are below the thresholds; records the busy cores before and after as `load_before` and `load_after`. A row is **contested** when other processes' busy cores rose by more than `-ContestedCores` over the run's mean or any 5 s window.
3. Runs the comparator under `taskset` (Linux) or processor affinity (Windows) and the memory cap (`systemd-run --user --scope -p MemoryMax -p MemorySwapMax=0`; a Windows Job Object commit limit). Working set is sampled every 250 ms for average and peak. A run killed by the cap is `hit_memory_cap`.
4. HermitCrab has no time limit of its own: `hc-runner` stops taking words at the limit, reports words attempted (always a prefix of the list), words finished and the runner's `GC.GetTotalPauseDuration` and collection counts, and exits.
   Counting rule: a word is finished only if its parse returned before the deadline (limit minus grammar load). A word still running at the deadline, or returning after it, is attempted but not finished; a word that throws `OutOfMemoryException` is neither finished nor retried. Attempted is always a prefix of the list. Any comparator whose wall time exceeds the limit counts as stopped at the limit, and gets a matched row.
5. PanGloss runs on all words (`batch --threads`, per-word timeout above the limit) and is stopped at the same limit.
6. If the comparator stopped at the limit: a **matched** row, PanGloss on exactly the words the comparator attempted. Only that row feeds "at least N x" (floored to 0.1). If the comparator hit the memory cap, the matched row still runs, on the words it attempted, and is labelled "cap hit: no speed claim": it shows what PanGloss did on the same words within the cap.
7. Each row has `wall_ms`, `load_ms` and `parse_ms` (wall minus grammar/project load; for XAmple the load includes opening the FieldWorks project): speed-ups use `parse_ms`, the time limit applies to total wall.
`parse_ms` is wall minus load, so for every engine it includes process start, output writing and teardown. A XAmple claim needs a `XampleProjector` built from this checkout (an older one reports no load time).

Each row is written to `results.csv` and `results.md` as it completes, so a run killed overnight keeps the finished grammars. A grammar that throws gets an `error` row and the run goes on; the script exits 1 at the end if any grammar errored or a Windows Job Object or affinity call failed (these are also row notes).

## When a speed-up is printed

`claim.ps1` (`Get-SpeedClaim`) is the only place a figure is decided. A pair gives a figure only when all of these hold; otherwise `results.md` says "no claim" and why.
- Both rows ran the same word set: all words for an exact figure (comparator finished every word), or the matched set for "at least".
- Both exited 0 with the runner's final flag set (`final` in the HermitCrab result; for PanGloss, exit 0 and not stopped by the limit).
- PanGloss finished every word it attempted.
- PanGloss hit no cap, and the comparator hit none and errored on no word.
- Both rows have a `parse_ms` of at least 100; below that, use more words.

Self-test: `pwsh -NoProfile -File tools/bench/claim.tests.ps1` (a good pair, a failed load, a crash, errored words, PanGloss killed, a PanGloss cap hit, a comparator cap hit, a mismatched word set, parse time against wall time, a missing or under-100 ms parse time). `pg.ps1 -Mode check` is cargo clippy and does not run tool tests, so run it by hand after changing `claim.ps1`.

Row fields: grammar, engine, version, row (comparator, all-words, matched), comparator, cpus, words total, words attempted, words finished, words errored (the parse threw; never finished), wall ms, load ms, parse ms, exit code, final, stopped at limit, avg MB, peak MB, hit memory cap, GC ms (HermitCrab), parses, load before, load after, contested, note. Parses are readings found (PanGloss: `;`-separated readings of `ok` rows; HermitCrab: analyses).

## Memory-cap detection

A run `hit_memory_cap` when any of these holds, and the row's note says which: (Linux) the kernel OOM-killed it (exit 137, or `oom_kill` above 0 in the scope's cgroup `memory.events`, sampled every 250 ms), or the HermitCrab runner reports `OutOfMemoryException` (exit 3; .NET sets its GC heap limit from the cgroup cap, so a cap often shows up as that exception before any kill). A cap hit during grammar load is recorded the same way, with words finished = 0, never as a generic exit 2. (Windows) the Job Object commit limit: a failing exit with a peak working set within 15% of the cap, or the runner's `OutOfMemoryException` report. The row is marked and the speed-up section prints "hit the cap" instead of a claim.

## Publishing numbers

A published table states the machine (CPU, cores, RAM, OS; `results.md` prints it), both versions, the limit and cap, and whether any row was contested.

## Known limits

- On XAmple projects PanGloss can find more parses than XAmple where words need the grammar's authored phonological rules, which XAmple never runs ([divergence 078](../../docs/divergences/078-xample-minimum-authored-phonology.md), ADR 0008): for example tam அவருடைய and உங்களுடைய (genitive after the R10 pulli-loss rule), so a parse-count gap there is expected.
- XAmple runs only on Windows, is single-threaded and writes results only at the end, so at the limit its words attempted are unknown and there is no matched row.
- `pangloss batch --threads N` with N above 1 writes its TSV once, when every word is done (`main.rs`, "`--threads` and the two TSV-writing modes"). Only `--threads 1` writes and flushes per word. A PanGloss run stopped at the limit therefore shows words attempted, finished and parses as 0 (the row says so), and a matched row is only claimable when PanGloss completes. Per-word streaming for batch: sillsdev/PanGloss#1263.
- A Windows Job Object limit is on commit, so a capped .NET process may throw out-of-memory or crash (access violation, stack overflow) instead of being killed; `hit_memory_cap` comes from the runner's report, or from a failing exit with a peak near the cap.
- HermitCrab runs workstation GC with TieredPGO on; `DOTNET_gcServer` is a one-line change in the script.
