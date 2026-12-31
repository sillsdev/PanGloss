---
name: land-an-optimization
description: >-
  Use before briefing, writing or landing any change that makes analysis or synthesis cheaper without meaning to change
  results: optimize, faster, perf, speedup, performance, hot path, memo, cache, dedupe, prefilter, pruning, short-circuit,
  early exit, search reorganisation, work reduction, allocation cut. Holds the four-step checklist (Machine issue,
  breakage analysis, every grammar, measure) that identity on a few samples does not replace.
---

# Land an optimization

A change that makes the parser cheaper must still produce the same parses as C# HermitCrab. Identity on a few samples plus
the conformance suite does not show that: PRs #480 (match memo) and #481 (per-word shape graph) landed on exactly that, with
steps 1, 2, 3 (beyond samples) and 4 unchecked. Put all four steps in the brief. Done means each step has a recorded result in the PR.

Finding and researching the idea comes first: `.claude/skills/optimization-research/SKILL.md` and its ledger, `docs/research/optimization/README.md`.
Start from the idea's ledger entry, and update its status here as the PR lands.

Two mechanical checks apply. The PR description needs a `Ledger: <row name>` line naming the idea's ledger row (or `Ledger: n/a (<reason>)`)
whenever the PR changes parser code: `.github/workflows/ledger-line.yml`, pull requests only. The ledger lint
(`rust/tools/ledger-check.ps1`, in CI tool-tests) fails if the row you update has an unknown status, a `rejected` row without a killing
number and source, a broken entry link or a duplicate name.

## What judges speed

Counted steps (`batch --work-columns`, then `parse_compare.py`) and the callgrind instruction count
(`rust/tools/instruction-count.ps1`), ADR 0029. Linux instruction counts can misjudge a filter's cost by up to an order of
magnitude in either direction. A claim that is small, surprising or about a filter's own overhead also gets CPU time of the
release binaries on a few heavy words, and is labelled as such in every place it is written (PR, issue, ledger, Machine comment).
A doubtful filter change, or a change of compiler, allocator, processor or build profile, is also checked on Windows with
`rust/tools/instruction-count-windows.ps1` (a check only; callgrind decides).
Sample size: `.claude/skills/optimization-research/references/sampling.md`.

## 0. Is it allowed at all?

`AGENTS.md` and `docs/development/memoization-exceptions.md` list seven owner-approved memo/cache exceptions (root-trie cache, analysis shape graph `#481`, FST cascade ways-down table `#854`, template-battery twin replay log `#890`, free-rule cascade twin replay `#1344`, affixed first members of a compound `#934`, and compound rows `#1685`), plus standing-approval tables capped at 1 MiB. Any other memo, cache or retained state needs owner approval and an `AGENTS.md` / `docs/development/memoization-exceptions.md` wording change first. Passing this checklist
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
  The five corpus grammars are in `rust/tools/corpus-manifest.json`; every other
  grammar (CEB, Swahili, Tamil, lane projects) goes in a local manifest in scratch, never committed. Include the Tamil `base`, `p145` and `p147` grammars (`sweep.md`, "Other grammars and word lists"). The PR names any grammar not run,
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
- Report the speedup per grammar, as steps and instructions (step 4), not wall time.
- A new check or filter is also measured where it cannot help, not only where it does (step 4, "Filter cost").

## 4. Measure

Run `rust/tools/instruction-count.ps1 -Before <old> -After <new> -Grammar <g> -Words <w>` on every grammar (Linux or WSL,
release binaries; commands: `sweep.md`, "Instruction count"). It refuses a word whose status or signature differs and a
SKIPPED word: give it words that are ok on both sides, with the exclusion counted; that subset is acceptable only when step 3
already explained every difference; say so in the PR. Reading the figures:
- A grammar whose words the change never reaches reads about 0%: report it, do not retry.
- An increase blocks the PR until the record explains its cause and size and the lead signs off.
- A side whose two rounds differ by more than 0.5% is called out: that grammar's figure is not evidence until it repeats.
- Run a binary against itself once per session; it reads about 0%.

The parser-work weights are fixed (ADR 0029); nothing is refitted.

### Filter cost

Every new check or filter is measured where it does NOT help, as well as where it does: grammars where it rarely rejects (for the
affix-acceptance prefilter, #585: Mbugwe and Swahili). Use the chosen-words sample for "where it cannot help" and the random sample for the
corpus (`optimization-research/references/sampling.md`). A filter that adds time there needs a deterministic way to cost nothing: a static
per-grammar or per-allomorph gate, sharing work with the full search, or a cheaper check. No adaptive per-run state (hit counters, learned
skips) whose results depend on word order or thread count.

## Upstream and combined speedups

Reviewing someone else's C# change, or choosing between it and ours: `.claude/skills/optimization-research/references/upstream-optimizations.md`.

## Completion check

- [ ] Not a new memo or cache outside the `AGENTS.md` / `docs/development/memoization-exceptions.md` exceptions, or the owner approved it and those files say so.
- [ ] `sillsdev/machine` issue labelled `Hermit Crab` and `performance`, linked; hand-off design file posted for the `conformance` lead.
- [ ] Breakage list answered per item, with fixtures added or gaps named.
- [ ] Every grammar compared: every word IDENTICAL under `--multiset`; STATUS_DIFF and CAP words rerun at raised caps; SKIPPED counted; grammars not run named with reasons; speedup per grammar.
- [ ] instruction-count figure per grammar on a sample sized per `sampling.md`; CPU time added and labelled for a small, surprising or filter-overhead claim; a new filter also measured where it cannot help.
- [ ] The changed crates' tests pass, and the PR has the `full-ci` label, added before pushing (a label added after the last push starts no run), with its checks green (an optimization moves analyses or work counters).
