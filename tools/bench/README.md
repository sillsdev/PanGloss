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
| `-PanGlossOnly` | Run only PanGloss and take Machine's result from the stored baseline (below). |
| `-Baseline` | The baseline folder; default `tools/bench/baseline`. |
| `-MaxLoad`, `-MaxForeignCores`, `-ContestedCores`, `-WaitMinutes` | Load gate and contested threshold below. |

A `.fwdata` listed as HermitCrab needs `-HcProjectDll` or `-XampleProjector`; there is no loader of our own, and PanGloss's own `export-hc-xml` is not used because it would test PanGloss's import, not FieldWorks'. A grammar listed as `.xml` needs neither. PanGloss reads the same HermitCrab XML as HermitCrab does; for an XAmple row it reads the `.fwdata`.

## What a run does

1. On Linux, start the run as `stile run --class normal --memory-max 4096M -- pwsh -NoProfile -File tools/bench/compare-hermitcrab.ps1 ...` (matching `-MemoryCapGB 4`, or `--memory-max $((MemoryCapGB * 1024))M`): stile admits the run once and caps its cgroup (`outer cgroup (MemoryMax + MemorySwapMax=0)`). When already inside a matching outer cgroup (`memory.max <= cap` and `memory.swap.max == 0`), each child runs directly under `taskset` inside the stopwatch so `stile` startup/admission time and Python RSS never enter the measurement; otherwise each child is wrapped with `stile run --class background --memory-max`.
2. Per run, waits until the 1-minute load average (Linux, first run only) and the cores other processes keep busy are below the thresholds; records the busy cores before and after as `load_before` and `load_after`. A row is **contested** when other processes' busy cores rose by more than `-ContestedCores` over the run's mean or any 5 s window.
3. Runs the comparator under `taskset` (Linux) or processor affinity (Windows) and the memory cap (outer cgroup or `stile run --class background --memory-max` on Linux; a Windows Job Object commit limit). Process exit is polled in 25 ms increments while working set / RSS and cgroup `memory.events` are sampled every ~250 ms for average and peak. A run killed by the cap is `hit_memory_cap`.
4. HermitCrab has no time limit of its own: `hc-runner` stops taking words at the limit, reports words attempted (always a prefix of the list), words finished and the runner's `GC.GetTotalPauseDuration` and collection counts, and exits.
   Counting rule: a word is finished only if its parse returned before the deadline (limit minus grammar load). A word still running at the deadline, or returning after it, is attempted but not finished; a word that throws `OutOfMemoryException` is neither finished nor retried. Attempted is always a prefix of the list. Any comparator whose wall time exceeds the limit counts as stopped at the limit, and gets a matched row.
5. PanGloss runs on all words (`batch --threads`, per-word timeout above the limit) and is stopped at the same limit.
6. If the comparator stopped at the limit or hit the memory cap: a **matched** row, PanGloss on exactly the words the comparator attempted.
7. After HermitCrab, a **parse-only** row: one pass over exactly the words it tried (all of them when it finished), with as many threads and cores as the comparator row had. `parse_ms` is the median of the parse-phase times PanGloss reports (`PARSEELAPSED`, loading left out) over five runs, or one run when the first takes over 60 s; `parse_spread` is their range over the median. Nothing is repeated within a run, because a slow word that holds up the end is part of HermitCrab's time too. `cpu_ms` (both engines, process total, loading included) is kept as extra data and is in no figure.
8. Each row has `wall_ms`, `load_ms` and `parse_ms` (wall minus grammar/project load; for XAmple the load includes opening the FieldWorks project) and `cpu_ms` (the process's user plus system time); the time limit applies to total wall.
`parse_ms` is HermitCrab's own parse clock on its rows and wall minus load elsewhere (which includes process start, output writing and teardown). The stored Machine rows were written before this and are wall minus load, about half a second more. An XAmple row gets no speed figure: no parse-only row is run for it. The parse-only row's `parse_ms` is PanGloss's own parse-phase time (step 7).

Each row is written to `results.csv` and `results.md` as it completes, so a run killed overnight keeps the finished grammars. A grammar that throws gets an `error` row and the run goes on; the script exits 1 at the end if any grammar errored or a Windows Job Object or affinity call failed (these are also row notes). Tests: `pwsh -NoProfile -File tools/bench/compare-hermitcrab.tests.ps1`.

## When a speed-up is printed

`claim.ps1` (`Get-SpeedFigure`) is the only place a figure is decided: HermitCrab's `parse_ms` over PanGloss's parse-only `parse_ms`, rounded down to two figures, "at least" where HermitCrab stopped with words left. It needs all of these; otherwise `results.md` and the table say "no claim" and why.
- HermitCrab ended cleanly, or stopped at the time limit or the memory cap.
- The parse-only row ran the words HermitCrab tried on as many cores, exited 0 within the limit and cap, and finished every word except those with letters the grammar does not define.
- It was measured five times (once over 60 s) and the times differ by at most 30% of the median.

`update-numbers.ps1` also refuses, before writing, a run of another PanGloss or HermitCrab version or core count, a list shorter than `headline.json`'s `words` says, a column with no figure, and any cell without one (`-AllowMissing` publishes those as "no claim"). A column marked `optional` in `headline.json` leaves such grammars out and names them.

`-MatchBaseline` measures Machine again for a list it finished, and refuses the figure unless it gets the stored row's per-word parse counts.

Self-test: `pwsh -NoProfile -File tools/bench/claim.tests.ps1`. `pg.ps1 -Mode check` is cargo clippy and does not run tool tests, so run it by hand after changing `claim.ps1`.

Row fields: grammar, engine, version, row (comparator, all-words, matched, parse-only), comparator, cpus, words total, words attempted, words finished, words errored (the parse threw; never finished), wall ms, load ms, parse ms, exit code, final, stopped at limit, avg MB, peak MB, hit memory cap, GC ms (HermitCrab), parses, load before, load after, contested, cpu ms (processor time, user plus system, loading included), words gave up (PanGloss: TIMEOUT, CAP, MEMCAP), runs and parse spread (parse-only), note. Parses are readings found (PanGloss: `;`-separated readings of `ok` rows; HermitCrab: analyses).

## Memory-cap detection

A run `hit_memory_cap` when any of these holds, and the row's note says which: (Linux) the kernel OOM-killed it (exit 137, or an `oom_kill` increase in the cgroup's `memory.events` during the run, sampled every ~250 ms and checked on exit), or the HermitCrab runner reports `OutOfMemoryException` (exit 3; .NET sets its GC heap limit from the cgroup cap, so a cap often shows up as that exception before any kill). A cap hit during grammar load is recorded the same way, with words finished = 0, never as a generic exit 2. (Windows) the Job Object commit limit: a failing exit with a peak working set within 15% of the cap, or the runner's `OutOfMemoryException` report. The row is marked. A comparator that hit the cap gives an "at least" figure like one stopped at the limit; a PanGloss row that hit it makes no claim.

## The stored Machine baseline

Machine's per-word result from the 2026-12-14 run (harness tag `bench-baseline-2026-12-14`) is the Machine baseline. It is kept in `tools/bench/baseline`: `baseline.json` has one entry per Machine version and grammar (Machine 3.8.1 and 3.9.8, the grammars of the 2026-12-14 headline), and `<version>/<grammar>.tsv` has `index`, `parses`, `ms` and `status` (`ok`, `errored` or `unfinished`; `parses` is `-` when not `ok`) for each word Machine attempted, in word-list order. Legacy 3-column files without `status` are still read as `ok`. No word text is stored; an index is a position in the word list, and the list is identified by its sha256. The grammar is identified by the sha256 of the project file as listed. The one exception to per-word rows is swh on 3.8.1: that Machine process was killed at the memory cap before it wrote its per-word file, so its entry holds the result row only. etu is not in the baseline.

```
pwsh tools/bench/compare-hermitcrab.ps1 -Grammars grammars.json -PanGlossOnly -MachineVersion 3.9.8 -PanGlossVersion v0.41.0 -TimeLimit 10m -Cpus 8 -OutDir bench-out
```

With `-PanGlossOnly` the script runs no comparator. For each grammar it writes the stored Machine row (its note says it is stored, not re-measured), runs PanGloss on exactly the words Machine attempted (a `matched` row when Machine stopped at the limit or hit the cap, else an `all-words` row), and joins the two word by word into `<grammar>/join.tsv` (parse counts and times; the PanGloss row's note counts the words with the same, fewer or more parses). A `results.csv` from such a run feeds `update-numbers.ps1` like any other.

It refuses, before downloading or running anything, with a message that names both values, when:
- the grammar file's sha256 is not the one stored (the grammar changed: re-measure Machine on it),
- the word list's sha256 or length is not the stored one,
- `-MachineVersion` is not a version the baseline holds for that grammar (the message lists the versions it holds),
- the comparator is XAmple, or `-MaxWords` is given.

A refusal for any one grammar in the list stops the whole run; nothing is written.

To replace the baseline after a new Machine run: `pwsh tools/bench/export-baseline.ps1 -RunDir <OutDir of the run> -Grammars <its grammar list> -Date <date> -Harness <tag> [-Only a,b]`; entries for the same Machine version and grammar are replaced, the others are kept. Tests: `pwsh -NoProfile -File tools/bench/baseline.tests.ps1`.

## Publishing numbers

### Update the published numbers

```
pwsh tools/bench/update-numbers.ps1 -Results tools/bench/results/<date>
```

`-Results` is a committed folder with each run's `results.csv` in a subfolder and a `headline.json` manifest: the date, harness tag, machine, limits, the caveat notes, `erroredNote` (the sentence after "Words that C# did not finish"), `notes` (the "What to keep in mind" text), `words` (each list's length), optional per-column `grammars` and `words`, optional `names` (grammar to display name), and for each Machine version (column) which run folder supplies each grammar. The script reads the manifest and the CSVs, decides every speed figure in `claim.ps1` (`Get-SpeedFigure`, from the parse-only rows: processor time spent parsing, one table per Machine version), and rewrites the block between the `bench:begin` and `bench:end` marker comments in [`docs/benchmarks/README.md`](../../docs/benchmarks/README.md) (in this file, a pointer to it), plus `headline.md` and `headline-data.json` in the folder and `-PitchData` when passed (the pitch deck's `pitch/bench-data.json` now lives in [PanGloss Publications](https://github.com/sillsdev/PanGloss-Publications/tree/main/pitch)). `-Check` fails instead of writing when anything is stale. A grammar without a valid pair, such as one from a run older than the parse-only row, prints "no claim" and the reason; rows where Machine errored on words or other load rose are marked.

To add a run: copy its `results.csv` into a new subfolder, point `headline.json` at it, run the script, commit.

To refresh only the PanGloss side (a new PanGloss release against the stored Machine baseline): run `compare-hermitcrab.ps1 -PanGlossOnly` once per Machine version (3.8.1 and 3.9.8) on the same grammar lists, copy each `results.csv` into a new folder under a new dated results folder, point that folder's `headline.json` at them (new `date` and `pangloss`; keep `harness` naming the Machine baseline), and run `update-numbers.ps1` on it. The Machine columns of the table are then the stored 2026-12-14 values and only the PanGloss times and ratios change. Tests: `pwsh -NoProfile -File tools/bench/headline.tests.ps1`.

### Current numbers

<!-- bench:begin -->
The current figures are in [`docs/benchmarks/README.md`](../../docs/benchmarks/README.md#current-results), and their data in [`results/2026-12-28`](results/2026-12-28).
<!-- bench:end -->

A published table states the machine (CPU, cores, RAM, OS; `results.md` prints it), both versions, the limit and cap, and whether any row was contested.

## Known limits

- On XAmple projects PanGloss can find more parses than XAmple where words need the grammar's authored phonological rules, which XAmple never runs ([divergence 078](../../docs/divergences/078-xample-minimum-authored-phonology.md), ADR 0008): for example tam அவருடைய and உங்களுடைய (genitive after the R10 pulli-loss rule), so a parse-count gap there is expected.
- XAmple runs only on Windows, is single-threaded and writes results only at the end, so at the limit its words attempted are unknown and there is no matched row.
- `pangloss batch --threads N` with N above 1 writes each row as soon as every earlier row is written (input order, no `STARTED` lines). A run stopped at the limit shows the words finished before the first word still running; one slow early word holds back the rows after it. With `--stats` the TSV is still written after the last word.
- A Windows Job Object limit is on commit, so a capped .NET process may throw out-of-memory or crash (access violation, stack overflow) instead of being killed; `hit_memory_cap` comes from the runner's report, or from a failing exit with a peak near the cap.
- HermitCrab runs workstation GC with TieredPGO on; `DOTNET_gcServer` is a one-line change in the script.
