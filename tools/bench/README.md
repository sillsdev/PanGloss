# Overnight benchmark: PanGloss against HermitCrab or XAmple

`compare-hermitcrab.ps1` times a published comparator against a published PanGloss release on a list of grammars, in wall-clock time. The comparator is SIL.Machine's HermitCrab from NuGet (run by `hc-runner`, a small net8 console) or the real XAmple, one per grammar, never both. Issue: sillsdev/PanGloss#1255.

## Run it

```
pwsh tools/bench/compare-hermitcrab.ps1 -Grammars tools/bench/samples/grammars.example.json `
  -PanGlossVersion v0.39.32 -MachineVersion latest -TimeLimit 20m -Cpus 8 -MemoryCapGB 4 -OutDir bench-out
```

It first prints the predicted maximum total time (every grammar hitting its limit, comparator and PanGloss), waits until the machine is unloaded, then runs. Output: `results.csv`, `results.md` (table, speed-up lines, notes), and per grammar the raw files (`words.txt`, engine stdout/stderr, PanGloss TSV, HermitCrab per-word counts).

| Input | Meaning |
|---|---|
| `-Grammars` | CSV or JSON list with `name`, `project`, `words`, `comparator` (`auto`, `hermitcrab`, `xample`; default `auto` = the project's selected parser; XAmple when `ActiveParser` is absent or the parameters are malformed, as FieldWorks does: liblcm `src/SIL.LCModel/DomainImpl/OverridesLing_MoClasses.cs:4198-4217` (`MoMorphData.ActiveParser` returns "XAmple" by default), read by FieldWorks `Src/LexText/ParserCore/ParserWorker.cs:63`). `project` is a `.fwdata` or HermitCrab XML (`.xml`). Relative paths resolve against the list. |
| `-MachineVersion` | NuGet `SIL.Machine.Morphology.HermitCrab`, default `latest` stable (3.9.8 at the time of writing; FieldWorks 9.3.10 ships 3.8.2). |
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
6. If the comparator stopped at the limit: a **matched** row, PanGloss on exactly the words the comparator attempted. Only that row feeds "at least N x" (floored to 0.1).

Row fields: grammar, engine, version, row (comparator, all-words, matched), comparator, cpus, words attempted, words finished, wall ms, stopped at limit, avg MB, peak MB, hit memory cap, GC ms (HermitCrab), parses, load before, load after, contested, note. Parses are readings found (PanGloss: `;`-separated readings of `ok` rows; HermitCrab: analyses).

## Memory-cap detection

A run `hit_memory_cap` when any of these holds, and the row's note says which: (Linux) the kernel OOM-killed it (exit 137, or `oom_kill` above 0 in the scope's cgroup `memory.events`, sampled every 250 ms), or the HermitCrab runner reports `OutOfMemoryException` (exit 3; .NET sets its GC heap limit from the cgroup cap, so a cap often shows up as that exception before any kill). A cap hit during grammar load is recorded the same way, with words finished = 0, never as a generic exit 2. (Windows, untested) the Job Object commit limit: a failing exit with a peak working set within 15% of the cap, or the runner's `OutOfMemoryException` report. The row is marked and the speed-up section prints "hit the cap" instead of a claim.

## Publishing numbers

A published table states the machine (CPU, cores, RAM, OS; `results.md` prints it), both versions, the limit and cap, and whether any row was contested.

## Known limits

- XAmple runs only on Windows, is single-threaded and writes results only at the end, so at the limit its words attempted are unknown and there is no matched row.
- The Windows paths (affinity, Job Object, CPU sampling, XampleProjector) are written but untested. A Job Object limit is on commit, so a .NET process may throw out-of-memory instead of dying; `hit_memory_cap` is then inferred from a failing exit and a peak near the cap.
- HermitCrab runs workstation GC with TieredPGO on; `DOTNET_gcServer` is a one-line change in the script.
