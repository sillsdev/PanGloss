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

## Other grammars and word lists

Other grammars and word lists: `/home/johnm/work/fst-production-20261103/lanes/motif/optimization-workflow/grammar-inventory.md`;
the five main grammars are under `/home/johnm/work/fst-production-20261103/inputs/main5/`. Copy data to scratch.

The inventory lists no Tamil `base`, `p145` or `p147` grammars. They are `base.fwdata`, `p145.fwdata` and `p147.fwdata` in
`/home/johnm/work/fst-production-20261103/lanes/motif/issue-477/`, and they are the largest movers (instructions -13% to -85% for #481),
so include them. The inventory's own `tam.fwdata` is light (54M work in total) and, for #481, read +0.78% [+0.70, +0.86], a small real regression.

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

## Instruction count

```
pwsh -NoProfile -File rust/tools/instruction-count.ps1 -Before <scratch>/bin/pangloss-before -After <scratch>/bin/pangloss-after \
  -Grammar <grammar> -Words <words.txt>
```

Callgrind is many times slower than a plain run: choose a few hundred words, not a corpus (`sampling.md`). The word list
holds one word per line; cut the word column out of a `word<TAB>count` list first. `docs/design/parse-cost.md` says what is
counted and when CPU time is also needed. `screen`, `suggest` and `stems` have no instruction count: time the release
binaries and label the figure CPU time.

## Expected wall per grammar (one side, 1 thread, loaded box)

| grammar | wall |
|---|---|
| indonesian, amharic | under 3 s |
| aweti, sena | 7 to 22 s |
| tamil cap24 (base, p145, p147) | 5 to 70 s |
| swahili full corpus (280,099 types) | 4 to 8 min |
| cebuano 44,801 words | 4 to 8 min (grammar load, 417 MiB RSS) |
| tamil core 23,682 words | 10 to 24 min |
| mbugwe, `--word-timeout-ms 20000` | 21 to 34 min |
| mbugwe reruns at 300 / 600 / 3600 s | 10 to 25 min per word set |
| release build (fat LTO) | 18 to 19 min each, plus the admit wait |

Default `--word-timeout-ms` is 20000 for Mbugwe and Tamil; leave the others unset. A one-core sweep of all grammars, both sides, is
about 4 to 5 hours: schedule it overnight.
