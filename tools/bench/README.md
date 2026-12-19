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
6. If the comparator stopped at the limit: a **matched** row, PanGloss on exactly the words the comparator attempted. Only that row feeds "at least N x" (floored to 0.1). If the comparator hit the memory cap, the matched row still runs, on the words it attempted, and is labelled "cap hit: no speed claim": it shows what PanGloss did on the same words within the cap.
7. Each row has `wall_ms`, `load_ms` and `parse_ms` (wall minus grammar/project load; for XAmple the load includes opening the FieldWorks project): speed-ups use `parse_ms`, the time limit applies to total wall.
`parse_ms` is wall minus load, so for every engine it includes process start, output writing and teardown. A XAmple claim needs a `XampleProjector` built from this checkout (an older one reports no load time).

Each row is written to `results.csv` and `results.md` as it completes, so a run killed overnight keeps the finished grammars. A grammar that throws gets an `error` row and the run goes on; the script exits 1 at the end if any grammar errored or a Windows Job Object or affinity call failed (these are also row notes). Tests: `pwsh -NoProfile -File tools/bench/compare-hermitcrab.tests.ps1`.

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

A run `hit_memory_cap` when any of these holds, and the row's note says which: (Linux) the kernel OOM-killed it (exit 137, or an `oom_kill` increase in the cgroup's `memory.events` during the run, sampled every ~250 ms and checked on exit), or the HermitCrab runner reports `OutOfMemoryException` (exit 3; .NET sets its GC heap limit from the cgroup cap, so a cap often shows up as that exception before any kill). A cap hit during grammar load is recorded the same way, with words finished = 0, never as a generic exit 2. (Windows) the Job Object commit limit: a failing exit with a peak working set within 15% of the cap, or the runner's `OutOfMemoryException` report. The row is marked and the speed-up section prints "hit the cap" instead of a claim.

## The stored Machine baseline

Machine's per-word result from the 2026-12-14 run (harness tag `bench-baseline-2026-12-14`) is the Machine baseline. It is kept in `tools/bench/baseline`: `baseline.json` has one entry per Machine version and grammar (Machine 3.8.1 and 3.9.8, the grammars of the 2026-12-14 headline), and `<version>/<grammar>.tsv` has `index`, `parses` and `ms` for each word Machine attempted, in word-list order. No word text is stored; an index is a position in the word list, and the list is identified by its sha256. The grammar is identified by the sha256 of the project file as listed. The one exception to per-word rows is swh on 3.8.1: that Machine process was killed at the memory cap before it wrote its per-word file, so its entry holds the result row only. etu is not in the baseline.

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

`-Results` is a committed folder with each run's `results.csv` in a subfolder and a `headline.json` manifest: the date, harness tag, machine, limits, the caveat notes, and for each Machine version (column) which run folder supplies each grammar. The script reads the manifest and the CSVs, decides every "faster by at least" figure in `claim.ps1` (`Get-HeadlineRow`: total wall time with loading included, PanGloss on exactly the words Machine attempted and finishing at least as many, rounded down to two significant figures), and rewrites the block between the `bench:begin` and `bench:end` marker comments in this file and the root `README.md`, plus `headline.md` and `headline-data.json` in the folder and the pitch deck's `docs/pitch/bench-data.json` when `docs/pitch` exists. `-Check` fails instead of writing when anything is stale. A row with no valid pair prints "no claim" and the reason; rows where Machine errored on words or other load rose are marked.

To add a run: copy its `results.csv` into a new subfolder, point `headline.json` at it, run the script, commit.

To refresh only the PanGloss side (a new PanGloss release against the stored Machine baseline): run `compare-hermitcrab.ps1 -PanGlossOnly` once per Machine version (3.8.1 and 3.9.8) on the same grammar lists, copy each `results.csv` into a new folder under a new dated results folder, point that folder's `headline.json` at them (new `date` and `pangloss`; keep `harness` naming the Machine baseline), and run `update-numbers.ps1` on it. The Machine columns of the table are then the stored 2026-12-14 values and only the PanGloss times and ratios change. Tests: `pwsh -NoProfile -File tools/bench/headline.tests.ps1`.

### Numbers from 2026-12-19

<!-- bench:begin -->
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
<!-- bench:end -->

A published table states the machine (CPU, cores, RAM, OS; `results.md` prints it), both versions, the limit and cap, and whether any row was contested.

## Known limits

- On XAmple projects PanGloss can find more parses than XAmple where words need the grammar's authored phonological rules, which XAmple never runs ([divergence 078](../../docs/divergences/078-xample-minimum-authored-phonology.md), ADR 0008): for example tam அவருடைய and உங்களுடைய (genitive after the R10 pulli-loss rule), so a parse-count gap there is expected.
- XAmple runs only on Windows, is single-threaded and writes results only at the end, so at the limit its words attempted are unknown and there is no matched row.
- `pangloss batch --threads N` with N above 1 writes each row as soon as every earlier row is written (input order, no `STARTED` lines). A run stopped at the limit shows the words finished before the first word still running; one slow early word holds back the rows after it. With `--stats` the TSV is still written after the last word.
- A Windows Job Object limit is on commit, so a capped .NET process may throw out-of-memory or crash (access violation, stack overflow) instead of being killed; `hit_memory_cap` comes from the runner's report, or from a failing exit with a peak near the cap.
- HermitCrab runs workstation GC with TieredPGO on; `DOTNET_gcServer` is a one-line change in the script.
