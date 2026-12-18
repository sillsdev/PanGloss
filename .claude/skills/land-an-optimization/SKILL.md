---
name: land-an-optimization
description: >-
  Use before briefing, writing or landing any change that makes analysis or synthesis cheaper without meaning to change
  results: optimize, faster, perf, speedup, performance, hot path, memo, cache, dedupe, prefilter, pruning, short-circuit,
  early exit, search reorganisation, work reduction, allocation cut. Holds the four-step checklist (Machine issue,
  breakage analysis, every grammar, recalibrate) that identity on a few samples does not replace.
---

# Land an optimization

A change that makes the parser cheaper must still produce the same parses as C# HermitCrab. Identity on a few samples plus
the conformance suite does not show that: PRs #480 (match memo) and #481 (per-word shape graph) landed on exactly that, with
steps 1, 2, 3 (beyond samples) and 4 unchecked. Put all four steps in the brief. Done means each step has a recorded result in the PR.

Finding and researching the idea comes first: `.claude/skills/optimization-research/SKILL.md` and its ledger, `docs/research/optimization/README.md`.
Start from the idea's ledger entry, and update its status here as the PR lands.

Two mechanical checks apply. The PR description needs a `Ledger: <row name>` line naming the idea's ledger row (or `Ledger: n/a (<reason>)`)
whenever the PR changes parser code: `.github/workflows/ledger-line.yml`, pull requests only. The ledger lint
(`rust/tools/ledger-check.ps1`, in `pg.ps1 -Mode preland`) fails if the row you update has an unknown status, a `rejected` row without a killing
number and source, a broken entry link or a duplicate name.

## Timing truth

WSL and Linux measurements of a filter's cost (wall time and callgrind instruction counts) can be off by an order of magnitude in either
direction. Only the Windows counters decide a speed claim (`docs/design/parse-cost.md`, "Where instructions are measured").
- Every speed claim that lands has a Windows measurement on at least a subset of words (sample size: `.claude/skills/optimization-research/references/sampling.md`).
- Linux numbers screen ideas. Label each one provisional wherever it is written (PR, issue, ledger, Machine comment).

## 0. Is it allowed at all?

`AGENTS.md` and `docs/development/memoization-exceptions.md` allow only four owner-approved memo/cache exceptions (root-trie cache, analysis shape graph `#481`, FST cascade ways-down table `#854`, and template-battery twin replay log `#890`). Any other memo, cache or retained state needs owner approval and an `AGENTS.md` / `docs/development/memoization-exceptions.md` wording change first. Passing this checklist
does not approve it.

## 1. Upstream

C# HermitCrab usually shares the inefficiency.
- Open a `sillsdev/machine` issue early, labelled `Hermit Crab` and `performance`: the cost, where it arises, the measured PanGloss gain
  once known. Search for an existing issue first. The port waits for validation (steps 2 to 4), not the issue.
- The `conformance` lead owns Machine PRs. The PanGloss side writes the hand-off design file for them, as a comment on the Machine issue
  (synthetic data only), linked from the PR. It holds: the design; the invariant that makes skipping safe; the C# call sites, replayed at
  the `machine` pin; before/after counts; the step 2 breakage analysis; the PanGloss SHA.
- The oracle hierarchy still applies: a speedup is not a divergence entry (`docs/divergences/README.md`).

## 2. Breakage analysis

Before landing, write in the PR which grammars could break and why. Walk this list and say, for each, "cannot apply" or what
tests it:
- state the optimization treats as irrelevant (a cache key, a memo, a visited set that omits something a rule reads);
- ordering: rule order, stratum order, the order analyses come out;
- caps and cut-offs: `work_steps`, per-word limits, deadlines; fewer steps can finish words that were capped, and the reverse;
- features carried on shapes and on partial analyses, variables and alpha variables, MPR features;
- reduplication and copied segments, optional segments, deletion and reinsertion, metathesis;
- compounding, recursive compounding, multiple application of one rule, realizational rules and templates.

Then check coverage. Review the conformance grammars (`conformance/edge-cases`, `conformance/languages`, `conformance-staging`) for
each risk you named. Where none exercises it, add an edge-case fixture: synthetic data, expected rows from a fresh pinned-C#
replay, as `.claude/skills/conformance-grammars/SKILL.md` says. A risk without a fixture is written in the PR as an open gap.

## 3. All grammars

Run every grammar we have, not one sample, and the conformance suite (`pg.ps1 -Mode conformance-test -Scope all`).
- Where they are, and the exact commands for sweep runs, timings and the Windows steps: `.claude/skills/land-an-optimization/sweep.md`.
  The five corpus grammars are in `rust/tools/corpus-manifest.json`; the calibration sets come from the conformance suite; every other
  grammar (CEB, Swahili, Tamil, lane projects) goes in a local manifest in scratch, never committed. Include the Tamil `base`, `p145` and `p147` grammars (`sweep.md`, "Calibration grammars"). The PR names any grammar not run,
  with the reason. Never commit an absolute home path or real-language data.
- One core, one run (owner rule): the sweep runs one grammar at a time, `--threads=1`, one process, under `nice -n 19 ionice -c3`,
  never beside another sweep run. Build with `pg.ps1 ... -Class background -Jobs 1` (pg.ps1 re-runs itself under `stile run`; never wrap it again). Parallel runs spoil the CPU
  column and the box.
- Build Before and After release binaries from separate worktrees (`sweep.md`, "Build"), then run the bare binaries over the same word lists.
- Compare with `python rust/tools/parse_compare.py before.tsv after.tsv --multiset --show 20`. It reports CAP words as CAPPED without comparing their partial signatures; compare those by hand (`sweep.md`, "Capped words and per-grammar summaries"). Pass means every word IDENTICAL, and
  the table counts SKIPPED words per grammar (they compare nothing).
  - MULTISET_EQUAL is a reorder: a failure. SET_EQUAL and DIFFERENT fail.
  - STATUS_DIFF: rerun each such word on both sides at a long timeout and raised caps until the statuses settle (`sweep.md`, "Settling a
    status difference"). TIMEOUT is wall clock, so load and the speedup alone create TIMEOUT to ok or MEMCAP rows. Treat MEMCAP as CAP.
    A word that stays different after the raised rerun, other than the expected CAP-versus-MEMCAP race, is a finding.
  - Default caps (`--work-cap` 5,000,000,000, `--word-mem-cap-mib` 100) rarely fire on small words, so also rerun a lowered `--work-cap` pass on a grammar with heavy words and list newly finishing words.
    A cap order change (Before CAP at the work cap, After MEMCAP at the memory ceiling, fewer steps) is the expected form; say so.
  - A drop on any grammar blocks landing until explained.
- Report the speedup per grammar, as instructions (step 4), not wall time.
- A new check or filter is also measured where it cannot help, not only where it does (step 4, "Filter cost").

## 4. Recalibrate

1. Run `rust/tools/instruction-compare.ps1` on every grammar and read the verdict (GO needs the interval below zero and 0.5% or more).
2. If it reaches the parser (the path rule in `.claude/skills/retune-parser-work/SKILL.md`), run that skill so the parser-work
   weights still fit; recalibrate if it says so.

Constraints: instruction-compare takes `.fwdata` and XML grammars as they are, but refuses a word list with any SKIPPED row, and refuses
a grammar where any word's status or signature differs between the binaries. Give it ok-both words (status ok on both sides, work at
least 1000), strided to about 100M work, with the exclusion counted; that subset is acceptable only when step 3 already explained every
difference; say so in the PR. Reading verdicts:
- Mixed verdicts are normal: a grammar whose words the change never reaches reads NO-GO (no change); report it, do not retry.
- NO-GO (regression) on such a grammar: a regression inside its own control's noise floor is recorded as noise; above it, the PR blocks until the sweep record explains cause and size and the lead signs off (`sweep.md`, "Verdicts").
- INCONCLUSIVE: rerun that list with `-Repeats 15`.
- The control (Before against Before) must not read GO or NO-GO (regression); NO-GO (no change) is expected, and INCONCLUSIVE on a tiny control is fine.
- retune-parser-work takes over an hour and repeats its own callgrind compare; pass `-PairResult` and `-ControlResult` only from runs on retune's own manifest and samples (it binds them by grammar file name and count alone); how to make them: `sweep.md`, "Retune on Windows runs".

### Filter cost

Every new check or filter is measured where it does NOT help, as well as where it does: grammars where it rarely rejects (for the
affix-acceptance prefilter, #585: Mbugwe and Swahili). Use the chosen-words sample for "where it cannot help" and the random sample for the
corpus (`optimization-research/references/sampling.md`). A filter that adds time there needs a deterministic way to cost nothing: a static
per-grammar or per-allomorph gate, sharing work with the full search, or a cheaper check. No adaptive per-run state (hit counters, learned
skips) whose results depend on word order or thread count.

### When instruction-compare cannot run on this machine

The verdict needs the Windows counters (see "Timing truth"). Do not skip the step and do not report WSL callgrind as the verdict. From WSL, place the run on Windows with `herdr-x run win` and the steps in
`sweep.md` ("Windows"). One Windows run at a time: the lock is machine-wide.
- Known limit: instruction-compare's phase-mark reader refuses very small parses (indonesian, 70 words). That grammar gets a provisional WSL callgrind verdict, labelled so; details in `sweep.md`, "Windows".
- If Windows is unreachable, say so in the PR, give the WSL callgrind result labelled provisional, and leave the PR draft.
- `retune-parser-work` runs on Linux and WSL as is.

## Upstream and combined speedups

Reviewing someone else's C# change, or choosing between it and ours: `.claude/skills/optimization-research/references/upstream-optimizations.md`.

## Completion check

- [ ] Not a new memo or cache outside the `AGENTS.md` / `docs/development/memoization-exceptions.md` exceptions, or the owner approved it and those files say so.
- [ ] `sillsdev/machine` issue labelled `Hermit Crab` and `performance`, linked; hand-off design file posted for the `conformance` lead.
- [ ] Breakage list answered per item, with fixtures added or gaps named.
- [ ] Every grammar compared: every word IDENTICAL under `--multiset`; STATUS_DIFF and CAP words rerun at raised caps; SKIPPED counted; grammars not run named with reasons; speedup per grammar.
- [ ] instruction-compare verdict from the Windows counters on a sample sized per `sampling.md`, Linux numbers labelled provisional; a new filter also measured where it cannot help; retune-parser-work run or skipped by its path rule.
- [ ] `pg.ps1 -Mode preland -Full` exits 0 in the rebased branch's worktree (an optimization moves analyses or work counters; the light default runs conformance for the analysis crates but leaves the FST test set and scoreboard to the queue).
