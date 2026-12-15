# Sweep commands for land-an-optimization

Reached from step 3 and step 4 of `SKILL.md`. Paths below are from this machine; `<scratch>` is the session scratchpad, never the repo.

## Scratch hygiene

Keep your scripts, lists and logs in your own subdirectory of `<scratch>` (or the lane directory), for example `<scratch>/<lane>/`, never at
the root of a shared session scratchpad: a shared `build.sh` was clobbered by another worker on 2026-11-27. Every `<scratch>/...` path below means that subdirectory.

## Corpus and the sweep tool

Grammars and word lists come from the shared corpus root (`PANGLOSS_CORPUS_ROOT`, else `~/.cache/pangloss/corpus`), never from the worktree;
`rust/tools/sweep.ps1 -Before <bin> -After <bin>` runs every manifest grammar and fails on a non-exact word or more work. Populate and layout:
`docs/design/shared-corpus.md`. The manual commands below are for runs the tool does not cover (Cebuano, capped-word settling, raised caps).

## One core, one run (default)

The sweep takes one core. One grammar at a time, `--threads=1`, one process, never beside another sweep run:

```
nice -n 19 ionice -c3 /usr/bin/time -v <bin> batch --threads=1 --work-columns --analyses=<abs>/out.analyses \
  --word-timeout-ms 20000 --out <abs>/out.tsv <grammar> <words> 2> <abs>/time.txt
```

Since v0.36.0 the TSV path is `--out <abs>/out.tsv`; a positional third argument is refused. Stdout carries nothing the sweep keeps.
Defaults when the flags are omitted: `--work-cap` 5,000,000,000 per word, `--word-mem-cap-mib` 100. Both are real bounds
(Mbugwe `maanja` hits the work cap under them), so "default caps" in `SKILL.md` means these two.
Before any tree or build, `df -h /home`: each tree's release target is large and the sweep data adds more. Below 30 GB free, run
the `cleaning-up-worktrees` skill first; the v0.35.0 sweep started at 96% full.

Every build is `pg.ps1 ... -Class background`, which re-runs itself under `stile run`; release build with `-Jobs 1` (see Build). Batch runs are one process by construction, so they need no admit.
`stile run` waits until the box has room; let it wait (about 10 minutes under load in the v0.35.0 sweep). A slow walk is the same loop over grammars, sequential,
smallest first, Before then After per grammar, reps interleaved. `stile reap` refuses PIDs not started from the caller's shell unless
given `--pid-file` inside the lane root; start sweep jobs with a pid file there.

## Build

Make both trees with `stile worktree new`, which takes a SHA (verified here; detached worktrees work):

```
cd /home/johnm/work/PanGloss
git fetch origin main refs/pull/<N>/head          # FETCH_HEAD is the PR head
stile worktree new PanGloss --detach <origin/main sha> --path /home/johnm/work/PanGloss.worktrees/sweep-before-<N>
stile worktree new PanGloss --detach <PR head sha>     --path /home/johnm/work/PanGloss.worktrees/sweep-after-<N>
```

For each tree, one at a time: `cd <tree> && pwsh -NoProfile -File rust/tools/pg.ps1 -Mode build -Package pg-cli -Class background -Jobs 1`: 18 to 19 minutes on Linux, the lint
gate first, plus the `stile run` wait. Copy `<tree>/rust/target/release/pangloss` (the target directory is in the tree unless `CARGO_TARGET_DIR`, `PANGLOSS_SSD_CACHE_ROOT`, `PANGLOSS_TARGET_ROOT` or `PANGLOSS_CARGO_CACHE_ROOT` is set; then the build output names it) to
`<scratch>/bin/pangloss-before` and `-after`, and run those copies.
Run `parse_compare.py` from the stable checkout (`/home/johnm/work/PanGloss`) or a copy in `<scratch>`: the sweep trees can be removed
mid-run by an external cleanup, and the script's path goes with them.
Remove both trees with `stile worktree remove <path>` after the sweep.

## Run and measure

- Under `pwsh -File`, `pg.ps1 -Mode run` rejects `--` (pass args bare, in `--threads=1` and `--analyses=path` form), refuses outside a git
  checkout, and needs absolute paths. Its pwsh wrapper adds 1.3 to 6 s user CPU and 130 to 155 MiB RSS.
- So for CPU and peak RSS run the bare `pangloss` under `/usr/bin/time -v` (command above): "User time" and "Maximum resident set size".
  Copy each binary out of its target directory first. Load is noisy (swahili After 221 s against 370 s on one box); work counts are the reliable column.
- Report the SKIPPED count per grammar from the TSV; SKIPPED words are IDENTICAL trivially and compare nothing.

## Settling a status difference

TIMEOUT is wall clock. For every STATUS_DIFF word, write them to a list and rerun both sides at `--word-timeout-ms 300000`
(then 600000 for what remains), keeping the default caps. Treat MEMCAP like CAP. For a CAP word, rerun at `--work-cap` raised
(50000000 settled aweti). Mbugwe `maanja` is settled for v0.35.0: Before CAPs at the default 5.26G work; given `--work-cap 200000000000` and
`--word-timeout-ms 14400000` (4 h) it ends MEMCAP at 16.39G work after 66 minutes (30G is not enough); After ends MEMCAP at 0.93G work, 17.6x fewer steps.
So the Before and After statuses agree once the cap order is set aside; rerun it only for a change that moves memory accounting. Compare again with `parse_compare.py --multiset`.
Expected residue: Before CAP at the work cap, After MEMCAP at the 100 MiB word-memory ceiling (fewer steps reach it first). Raised reruns on
heavy words take 10 to 25 minutes a side per set.

Lowered caps exercise CAP, which default caps never do: aweti `--work-cap 1000000`, cal-work-cap `--work-cap 60000`; list newly finishing words.

## Calibration grammars

They are not in PanGloss: `rust/tools/calibration/manifest.json` holds expected counts only. Grammars live in the conformance suite's
`calibration/<set>/` (`grammar.xml`, `words.txt`), which exists in `conformance/` only after `pg.ps1 -Mode conformance-test -Scope all`
has cloned it at `rust/tools/calibration/conformance.commit`. This machine also has a clone at `/home/johnm/work/fieldworks-parser-conformance`.
`cal-lexsize-50k` ships `grammar.sha256` and no `grammar.xml`; regenerate (checked, hash matches):

```
cd <conformance clone> && python3 -I -c "import sys; sys.path.insert(0,'scripts'); import calib_a_gen as g; \
open('<scratch>/cal-lexsize-50k.xml','w',encoding='utf-8',newline='\n').write(g.fam_lexsize(50000)['xml'])"
sha256sum <scratch>/cal-lexsize-50k.xml   # equals calibration/cal-lexsize-50k/grammar.sha256
```

Other grammars and word lists: `/home/johnm/work/fst-production-20261103/lanes/motif/optimization-workflow/grammar-inventory.md`;
the five main grammars are under `/home/johnm/work/fst-production-20261103/inputs/main5/`. Copy data to scratch.

The inventory lists no Tamil `base`, `p145` or `p147` grammars. They are `base.fwdata`, `p145.fwdata` and `p147.fwdata` in
`/home/johnm/work/fst-production-20261103/lanes/motif/issue-477/`, and they are the largest movers (instructions -13% to -85% for #481),
so include them. The inventory's own `tam.fwdata` is light (54M work in total) and, for #481, read +0.78% [+0.70, +0.86], a small real regression: its control's
noise floor is about 0.45% (see "Verdicts").

The inventory leaves three choices open; the v0.35.0 sweep took these, and the PR names whichever it takes:
- Tamil: the 23,682-word `tam9/0220b-lexical-core.words.txt` list against each Tamil grammar, plus a 24-word `cap24` list (the words
  that hit the cap) against base, p145 and p147.
- Swahili: `inputs/swh/swh.fwdata` with the full 280,099-type corpus.
- Cebuano: the 44,801-word `ceb-rig-20261116/words.txt` list; of the three candidate `ceb.fwdata` copies, record the md5 of the one used.

## Capped words and per-grammar summaries

- `parse_compare.py` reports a word whose side is CAP as CAPPED and does not compare the partial signatures, so a change that alters what a
  capped word reached passes silently. For each CAPPED word, compare the two `signature` columns (the partial result at the cap) yourself, and
  say in the PR whether they agree. v0.35.0 used a scratch `capcheck.py` for this; `parse_compare.py` itself does not.
- No tool summarises work, CPU and RSS per grammar. Take work from the `--work-columns` TSV (sum per grammar), "User time" and "Maximum
  resident set size" from the `/usr/bin/time -v` file, and tabulate Before against After in the PR. v0.35.0 used a scratch `summarize.py`.
  A script that does this belongs in `rust/tools`; until then write it in `<scratch>` and say so.

## Verdicts

- NO-GO (regression) on a grammar the change does not reach (work identical or nearly so): compare it with its own Before-against-Before
  control, run at the same repeats. A regression inside the control's noise floor is noise: record both numbers in the PR; it does not block.
  A regression above the floor (tam at +0.78% against a floor of about 0.45%) blocks until the sweep record explains it in writing, naming the
  cause and the size (for example "fixed per-word table overhead on words with no repeated matches") and the lead signs off there.
- Calibration sets of 5 to 7 words and about 10k work are noise-dominated: report their verdicts, do not gate on them.
- A tiny control (retune's 60-word samples) reads INCONCLUSIVE on swh and ceb. That is the expected reading, not a failure.


## Windows (instruction-compare)

- Windows is where the verdict comes from; the Linux commands above only screen (`SKILL.md`, "Timing truth").
- `pg.ps1` on Windows does not wrap itself in `stile run` yet (Windows stile has no `run --class`), so Windows builds run unadmitted until it does. `herdr-x run win` runs PowerShell, not bash (no `tail`, `grep`).
- No push needed: in the Windows PanGloss clone run `git fetch origin main refs/pull/<N>/head`, then make both trees with
  `stile worktree new <windows clone> --detach <sha> --path H:\repos\PanGloss.worktrees\sweep-before-<N>` (origin/main sha) and
  `... sweep-after-<N>` (PR head sha); run through `herdr-x run win` (`~/.claude/skills/herdr/wsl/herdr-x`, not on PATH). `--detach` and `--path` are in `stile worktree new --help`.
- Build each: `herdr-x run win --cwd <worktree> --wait -- 'pwsh -NoProfile -File rust/tools/pg.ps1 -Mode build -Package pg-cli -Jobs 1'`.
  For `-Command screen` add `-ReleaseFeatures` (`... -Mode build -Package pg-cli -ReleaseFeatures -Jobs 1`): it passes `--features foma-tools`, as release.yml does. A default build has no `screen` command (16.8 MB against 19.1 MB) and the tool refuses it (#1184 base and head were built that way). Check each exe before measuring: `& <exe> --describe | Select-String '"screen"'` must print a line.
  The exe lands at `C:\cargo-targets\<worktree name>\release\pangloss.exe` (11 to 15 min each).
- Make every Windows tree with `stile worktree new`, as above; `git worktree add` skips the registration `stile` keeps and the cleanup it enables.
- `herdr-x run win` hands the command to PowerShell, so write arrays in PowerShell syntax (`-Grammars a.fwdata,b.fwdata` or `@(...)`), not
  as a bash list and not through a nested `pwsh -File`. `herdr-x run win` also consumes stdin, so never pipe it into or feed it from a loop; run one command per call.
- `rust/tools/instruction-compare.ps1 -Before <exe> -After <exe> -Grammars <g> -Words <w>` with Windows paths; data on a Windows drive
  (WSL `/mnt/h/...` paths work). Run the control (Before against Before) once per session.
- Pass batch flags with `-BatchArgsFile <file>` (one argument per line, no quoting), not `-BatchArgs @(...)`: through `herdr-x run win` the array
  was rewritten into `-Cpu 20000` on #631. Plain `-BatchArgs` is fine from a local shell.
- `-Command batch` word lists are plain, one word per line (screen lists are `word<TAB>count`): batch skips a line holding a TAB without parsing it, and the tool refuses such a list (use `cut -f1`) and any run whose stderr summary reports skipped words or a parsed count other than the list size. When the phase-mark reader does not find exactly two marker threads, the refusal names the candidate threads in the band.
- Known limit: the phase-mark reader finds the two marker threads by their instruction band (51M to 69M), so a very small parse (indonesian,
  70 words) is refused and that grammar gets no Windows verdict. Report it as `no Windows verdict: parse too small for phase marks`, give the
  WSL callgrind result for it labelled provisional (`SKILL.md`, "Timing truth"), and gate on the other grammars.
- The PMC lock is machine-wide: one grammar per run, one run at a time. Each takes 1 to 6 minutes at 5 repeats.

## Screen (`pangloss screen`, `screen --query`)

Owner ruling 2026-12-10: screen and cascade (FST creation) cost is judged only by Windows instruction counts, with the tool HC uses. "We are
not optimizing grammars, we are optimizing the FST creation." Every screen PR is judged Before against After on these figures.

- Command: `instruction-compare.ps1 -Command screen -Before <exe> -After <exe> -Set tam,sme -Root <private root>` (PMC only; `--threads 1`;
  no callgrind). Without `-Set`: `-Grammars`, `-Words` (`word<TAB>count` lines), optional `-Queries`. `pwsh -File` cannot pass an empty string
  inside an array, so `-Queries` cannot say "none for this grammar" in a mixed list: use `-Set` (which fills `''` itself), or one grammar per run.
- Worked command, from WSL, one run at a time (machine-wide PMC lock; Before/After are Windows paths because the Windows shell reads them):

  ```
  ~/.claude/skills/herdr/wsl/herdr-x run win --cwd 'H:\repos\PanGloss.worktrees\<your-tree>' --wait --timeout 3000 -- \
    'pwsh -NoProfile -File rust/tools/instruction-compare.ps1 -Command screen -Before H:\repos\_screen-compare\bin\pangloss-v0.39.27.exe -After H:\repos\_screen-compare\bin\pangloss-v0.39.28.exe -Set tam,sme -Root H:\repos\_screen-compare -WordRepeat 10 -BatchArgsFile H:\repos\_screen-compare\screen-args.txt *> H:\repos\_screen-compare\run.log; "exit $LASTEXITCODE"; Get-Content H:\repos\_screen-compare\run.log'
  ```

  Where things live: the Windows checkout is `H:\repos\PanGloss` and its trees `H:\repos\PanGloss.worktrees\<name>` (make one with
  `herdr-x run win --cwd H:\repos\PanGloss -- 'stile worktree new PanGloss --detach <sha> --path H:\repos\PanGloss.worktrees\<name>'`; the script is the one in that tree).
  The data root and release exes are `H:\repos\_screen-compare` (`<name>\...` per grammar, `bin\`, `screen-args.txt`); set `PANGLOSS_SCREEN_COMPARE_ROOT` instead of `-Root` if you prefer.
  The log file matters: the tool's output only reaches the pane when it ends, and a run takes 5 to 45 minutes.
- Extra screen arguments go through `-BatchArgsFile` (one per line), identical on both sides. A binary before #1146 needs `--guess=false`, or the lane
  grammars are refused at build (`construct.guess-roots`); from #1146 on the flag is gone and must not be passed.
- Exit codes: 0 overall GO; 10 NO-GO (amortised regression or no change); 11 INCONCLUSIVE; 3 a refusal; 2 the whole run refused (PMC tasks absent,
  trace lost, a run failed, bad arguments or a missing/mismatching pinned file, another run holds the lock, temp directory not deleted).
- The tool refuses, never measures, when:
  - any run's cascade build (the full runs and the one-word runs, both sides) is not `built`, or a `--query` query is `refused`: a refused build is
    never a measurement, there is no flag around it;
  - a pinned file differs: the manifest holds sha256 for grammar, word list and queries file plus the word count; a mismatch or missing pin is exit 2
    with how to re-pin (`Get-FileHash -Algorithm SHA256`, in the same PR);
  - per-word is under `-MinPerWordShare` (10) percent of the full run and `-WordRepeat` is not enough: the build's noise decides it;
  - a word's row differs between the sides or between repeats; the first rows are printed with the fields that differ (never the word).
- The grammar set is `rust/tools/instruction-compare/screen-grammars.json`: `gate` = tam, swh, sme, etu (the rig gate); then sena, aweti, indonesian,
  amharic, mbugwe, ceb. `-Set gate` or `-Set all` take groups; a missing gate grammar refuses, a missing optional one under `all` is skipped with a note.
  Names, file names, sha256 and word counts are checked in; the data is not. `-Set` takes a comma list (`-Set tam,sme`), not `@(...)`.
- Private data (etu, and the lane grammars): `<root>\<name>\{grammar.fwdata|grammar.xml, types.tsv, queries.json}`, outside every checkout.
  On this machine it is filled from the screen-scoreboard config (`scoreboard-grammars.json`, private, beside `rust/tools/screen-scoreboard.py`;
  its `out/<name>/types.tsv` samples; etu is the whole `ph1.words` list as `word<TAB>1`). Copy the files, never commit them. Cebuano: the rig's current
  grammar (Apply 2026-11-24), plain (no queries).
- A set with queries measures `screen --query` for the grammars that have one; `-NoQuery` measures the same grammars plain. Run both.
- Per grammar, three Welch verdicts (ADR 0015) on the same rounds, printed as information:
  - build+load: the one-word runs (screen refuses an empty list): grammar load + cascade build + one word;
  - per-word: full run minus the same round's one-word run (the load-ratio refusal is replaced by the per-word share check above);
  - total: the full run.
- The verdict that counts is the AMORTISED one: cost(N) = build+load + N x per-word per round, N = `-AmortiseWords` (default 1000), Welch on those
  per-round values. OVERALL is that verdict, and it sets the exit code; REFUSED (build status, differing rows, pins, per-word share) still comes first.
  When build+load and per-word move in opposite directions the tool prints the break-even word count. Owner ruling 2026-12-11: a screen speed change
  is judged by total cost amortised over at least 1000 words, not by "no component may regress"; the old worst-of-three rule gave a false NO-GO on #1163
  (build +0.86%, per-word -57%). Never pass `-AmortiseWords` under 1000 to land a change.
  The one-word to full ratio is printed. `-WordRepeat N` screens the list N times over in each full run; repeated rows have their own indices, so the row
  comparison still works, and a word's cost does not depend on the words before it. Use it: on a 2000-word lane list per-word is about 2% of the full run.
- There is no `--phase-marks` on screen, so no direct split of cascade build from grammar load: build+load is one figure. A direct split needs a switch on
  the command (a CLI surface; propose it to the lead before adding).
- Before = the release exe of the last release (`gh release download vX -p pangloss-win-x64.exe`), After = the PR build (or the next release); same grammar,
  same words, same arguments.
- Temporary (until stile gives each placement its own sccache port and pg.ps1 honours it): WSL and Windows share loopback, and both sccache servers default
  to port 4226, so a Windows build can hit the WSL server and fail (exit 41, "failed to fill whole buffer"). In every Windows build shell set
  `SCCACHE_SERVER_PORT=4326` and `SCCACHE_DIR=H:\cargo-build-cache\sccache`, run `sccache --show-stats`, and confirm the cache location is the H:\ path
  before building; `pg.ps1` currently ignores the port, so build with direct cargo under those variables or use release binaries. Never stop the WSL server.

## Suggest (`pangloss serve`, `suggest` requests)

The speller's edit-tier search, measured the way screen is: Windows PMC only, one-word runs subtracted, the three component verdicts as information and the amortised verdict as OVERALL.
`instruction-compare.ps1 -Command suggest -Before <exe> -After <exe> -Set tam,sme -Root <private root> -MaxEdits 1,2 -TypoCount 30`.

- Each run is one `serve --project <grammar>` fed suggest requests on stdin; the "one-word" run is the first request alone, so build+load is
  grammar load + screen build + one search. Each grammar x edit distance is a unit with its own verdicts.
- Typos are generated from the grammar's word list (seed 1059, the `speller_measure.rs` rules) and kept only if `check` on the Before binary
  rejects them; text goes to the temp directory only, never the output.
- Compared between sides and repeats: the whole answer minus the word, id, version hashes and times. A screen not `used`, a deadline stop, a
  non-result answer, or fewer than `-TypoCount` typos is a refusal. Both binaries need `serve` and `screen` in `--describe`.
- The amortised OVERALL counts requests: `-AmortiseWords N` (default 1000) judges cost(N) = build+load + N x per-request, per-request being the full run
  minus the first request alone over the list's other requests. 1000 requests is a long speller session; lower it to the session length that matters.
- `-WordRepeat` is refused for suggest: requests in one run share the session's verdict cache, so a repeated request is cheap and says nothing about the
  change. Raise `-TypoCount` to lift a per-word share under `-MinPerWordShare`. The shared cache is the same on both sides, so the comparison is valid,
  but per-request cost depends on the requests before it.
- The exit codes are as for screen. `candidatesTried`, `verified` and `screenedOut` are printed per side.

## Stems (`pangloss serve`, `stems` requests; #1271)

`instruction-compare.ps1 -Command stems -Before <exe> -After <exe> -Grammars <g> -Words <list> -RequestCount 30 -WordsPerRequest 1 [-StemsLimit 5]` (or `-Set`, as for suggest). Windows PMC only; the amortised OVERALL counts requests, as for suggest.

- The list is one word per line or `word<TAB>count` (first column); words are distinct, NFC, 1 to 64 characters. Requests are chunks of `-WordsPerRequest` words, `timeoutMs` 10000, `limit` only with `-StemsLimit`. Use `-WordsPerRequest 1` for the per-unknown-word cost and 40 for vern's chunk shape.
- `-UnknownOnly` keeps only the words the Before binary's `check` rejects. Measure sets (lead, 2026-12-14, final order): the L3 gate reports all three. PRIMARY = the #1269 corpus-like tam unknown words. SECONDARY = the tam Grammar Guide text of vern PR #295's sample (892 distinct words, 428 unknown with `-UnknownOnly`; 59% whole-word, grammar-guide fragments) and vern's synthetic 8,979-word list as a third set (not built yet). Run each at `-WordsPerRequest 1` and at `-WordsPerRequest 40 -StemsLimit 5` (vern's shape). Real tam prose from vern, if it arrives, becomes the primary.
- Refusal rule: a probe run on the Before binary, outside the trace, sets aside every request it cuts by a deadline, a work or memory cap or a timed-out parse (`max_choices` and `classes_capped` are deterministic and stay). It draws three times `-RequestCount` requests so the rest can still fill the unit. Any stop in a measured run on either side refuses the unit, naming the request and kind, never a word. The requests set aside that only After completes are counted as a completeness gain, apart from the verdict.
- Answers must be identical between sides and repeats (minus id, hashes, times); a difference is named by request and field with counts only. A binary whose `--describe` or answers carry `laneChecks` counts (a build with `pg-rules/lane-checks`) is refused: build both sides with `-p pg-cli` just before measuring.
- Per-request cost is the full run minus the first request alone. `-WordRepeat` is refused; raise `-RequestCount` to lift a per-word share under `-MinPerWordShare`.

## Expected wall per grammar (one side, 1 thread, loaded box)

| grammar | wall |
|---|---|
| indonesian, amharic, 16 calibration sets | under 3 s |
| aweti, sena | 7 to 22 s |
| tamil cap24 (base, p145, p147) | 5 to 70 s |
| swahili full corpus (280,099 types) | 4 to 8 min |
| cebuano 44,801 words | 4 to 8 min (grammar load, 417 MiB RSS) |
| tamil core 23,682 words | 10 to 24 min |
| mbugwe, `--word-timeout-ms 20000` | 21 to 34 min |
| mbugwe reruns at 300 / 600 / 3600 s | 10 to 25 min per word set |
| release build (fat LTO) | 18 to 19 min each, plus the admit wait |
| retune cost-calibration build | about 17 min each, two of them |
| retune (60 words, results reused) | about 26 min |
| retune callgrind verify | over 45 min |

Default `--word-timeout-ms` is 20000 for Mbugwe and Tamil; leave the others unset. A one-core sweep of all grammars, both sides, is
about 4 to 5 hours: schedule it overnight.

## Retune on Windows runs

- The retune pair and control (`-PairResult`, `-ControlResult`) need Windows instruction-compare runs on retune's own samples: 60 words per
  grammar, word `i` taken at index `floor(i*len/60)` of the grammar's ok-both list. A saved run log parses directly.
- Retune builds twice with `--features cost-calibration`, Before then After, about 17 minutes each. Copy the binary out of the target
  directory after the first build, or the second overwrites it.
