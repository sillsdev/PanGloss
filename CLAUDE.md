# Repo instructions

## What this repo is

PanGloss is a Rust reimplementation of HermitCrab, the morphological parser in
`sillsdev/machine`'s `SIL.Machine.Morphology.HermitCrab` (C#). Almost everything below follows from
that one fact. The C# checkout lives at `C:\Users\johnm\Documents\repos\machine`.

Shell commands go through the PowerShell tool, never Bash. Read/Write/Edit/Glob/Grep are not shells
and are fine.

## The oracle hierarchy — the rule with the widest blast radius

C# `hc.dll` is the **founding oracle**. Observed fixture expectations come from it;
a fixture may instead record independently justified forward-synthesis expectations, explicitly
marked and reported upstream, even when C# currently fails them. `pg_parse::Morpher` (HC-Rust)
is a **port under test**.

**Exception: confirmed reference defects (owner decision 2026-12-02, #725).** `hc.dll` stays the oracle except on a confirmed reference-defect row: a `sillsdev/machine` issue plus a `reference-defect` row in the conformance suite's `status.yaml`. There PanGloss gives the answer a fixed Machine will give and never reproduces the defect. Each such row is a temporary divergence entry that names the machine issue and is removed when Machine is fixed and the pin moves; a fixture that pins the intended answer must exist before the analysis changes. The conformance gate grades every such word against the row's `intended` answer (`no parse` included, bracketed classes compared as sets of whole members; PROTOCOL.md section 12, fpc ADR 0011), not against `hc.dll`'s rows, and lists each graded row; a `docs/divergences/` entry names the row's test case on a `Reference-defect rows:` line.

**Otherwise HC-Rust must never produce a different parse than C#.** It may be faster or leaner; every such
efficiency needs an argument for why it cannot change a parse. If you believe the algorithm itself
should change, open or reuse a Machine issue with the evidence, then propose a fix PR when ready —
never keep a behavioural improvement unreported in Rust alone. A difference planned to stay gets an entry under
`docs/divergences/`; a fix or speedup still to be done is a GitHub issue, not an entry.

**Landing an optimization** (a memo, cache, prefilter, search reorganisation or any change that makes analysis or synthesis cheaper
without meaning to change results) takes four steps beyond identity on samples; put all four in the brief and load
`.claude/skills/land-an-optimization/SKILL.md`: (1) open a `sillsdev/machine` issue labelled `Hermit Crab` + `performance` and port the fix
after validation, with the `conformance` lead; (2) write the breakage analysis and add edge-case fixtures where conformance lacks coverage;
(3) run every grammar we have plus conformance, checking for lost, gained or reordered analyses and words newly capped or newly finishing;
(4) run instruction-compare (on Windows via `herdr-x run win` when you are in WSL), then `retune-parser-work`. A memo or cache beyond the root-trie exception needs owner approval first.

Scope: the hierarchy governs only constructs a real FieldWorks project can create (`HCLoader.cs` emits them from FLEx data, or `HCParser.cs` reads them from FieldWorks' parser settings); hand-written-XML-only constructs are out of scope (`docs/adr/0014-fieldworks-producible-scope.md`).
A semantically bad grammar degrades like FieldWorks HCLoader (drop the smallest unit, keep loading, one structured warning per drop); a load never fails on bad data (`docs/adr/0018-bad-grammars-degrade-and-warn.md`).

The one escape hatch: an independently justified divergence documented in the ledger, pinned by a
fixture, and reported upstream. An issue is not a fix PR and neither alone proves correctness.

The standing instance: an **underdefined project** (`CONTEXT.md`) runs on provisional definitions
that C# lacks, by design (`docs/adr/0008-provisional-definitions.md`). That is not a parity bug,
but each behaviour it introduces is still its own ledger entry and gated fixture. A fully defined
project gets exact parity.

The owner-approved memoization exception is limited to root-trie searches: a per-word cache keyed
by exact stratum and shape, capped at 1 MiB of conservatively accounted allocations, may retain
only immutable index results. Overlay suppression, filtering, deduplication and materialization
still run on every lookup. The cache is discarded at the end of each word.

A second memoisation covers analysis-side matching of affix and realizational rules only (compounding is excluded: its match also reads the non-head root filter): the per-word **shape graph**, a bounded per-word table keyed by shape. A node is an interned `Shape`; a row, keyed by rule id, node and `prune_disagreeing_copies`, holds the ordered `(allomorph, output node)` edges one rule's patterns give on that shape, an empty row meaning no match. The first application of a rule to a shape matches and stores its row, and every later arrival reads it; nothing is admitted on a heuristic and nothing is evicted. Its bound is rows <= distinct shapes x rules, and, under a word memory cap, it is charged in real heap bytes (`Shape::heap_bytes` per interned shape, hash tables by capacity with the resize transient, edge arrays by their chunk) to the word memory meter as optional state: at most an eighth of `--word-mem-cap-mib`, and at most what the search's own retained state leaves free, so it never changes whether a word is `MEMCAP`; without a word memory cap (`--word-mem-cap-mib unbounded`) there is no byte charge and the graph is bounded only by rows <= distinct shapes x rules and the work cap. When a charge is refused the whole graph is dropped and the word carries on without it. The gates, rule counts, trail, template state and cascade recursion around the match still run on every arrival. A row read is charged `1 + edges` work units, never more than the search that computed the row cost, so `--work-cap` still bounds work, and the charge is the same under a trace recorder or stats collector (an observed application pays the row, then re-runs the match with its own reservations suspended). A row is never stored from a search the work cap stopped. The graph is discarded at the end of each word. The accounting model (glibc's 8-byte header and 16-byte steps) is checked against the allocator on glibc only and assumed elsewhere, such as Windows x64 with its 16-byte header. Owner-approved 2026-11-25 (#481); it replaces #480's capped, evicting match memo.

A third memoisation is in the FST cascade product, not the parser: the per-expansion **ways-down table** of `Walk::below` in `rust/crates/pg-cascade/src/product.rs`. Below a layer, a chain depends only on that layer, the token it reads, the tuple and the word position, so within one expansion the ways down from each `(layer, token)` are walked once and kept. Two ways with the same states, weight, edits and word read are merged into one carrying the union of their tags, as product arcs union their tags anyway (C39). The table is keyed by `(layer, token)`, lives for one expansion (it is cleared at the start of every `all_moves`), and has at most layers x tokens keys. The ways per key are bounded by the word's byte limit (the pre-pass's in the pre-pass). Its bytes are held on the `WordMeter` against the same limit as charged bytes and released after each expansion, and the reported bytes are the peak of the two. A refused hold ends the word with `ProductBytes`; there is no fallback. Nothing carries over across expansions or words. It is the structural removal of a re-walk that cost the product of the layers' fan-outs (#765). Owner-approved 2026-12-04 (#854).

A fourth memoisation is in the analysis template battery: the **twin replay log** of `rust/crates/pg-rules/src/stratum/analyzer/twins.rs`. A battery holds one word per way its templates unapply; words that differ only in the allomorph ids of their trail's slots (same shape, syntactic features, rule position, template state and rule in every trail step, compared exactly, hash only to find candidates) are twins, because nothing in the analysis search reads a trail's allomorph ids (only the dedup keys do, and C# `Word.ValueEquals` keeps those words apart too). The first twin of a class searches as always while a log keeps each word it pushes, as the trail steps added past its own trail and the word without a trail; every later twin pushes the logged words in the same order with its own trail and the logged steps, so the output, its order and every dedup key are what the search would have produced. A replay is charged `1 + words` work units, never more than the first twin's search cost, so `--work-cap` still bounds the word and the charge is the same at any thread count. The log is held in real heap bytes (the entry buffer by capacity with the growth transient, each word by `estimate_word_bytes`, each step list by its chunk), at most 256 KiB per word (20 threads hold at most 5 MiB, under the owner's 10 MB; the three #890 words peak at 133, 257 and 144 KB, so the same steps are saved as at 1 MiB) and, under a word memory cap, charged to the word meter as optional state: at most an eighth of `--word-mem-cap-mib` and at most what the search's own retained state leaves free. It lives only while its battery's loop runs, so nothing carries across batteries or words, and it is discarded, never stored, when the first twin's run was stopped by a cap, a deadline or the output limit; a refused charge drops the class and its twins search as before. Under a stats collector, a tree trace or a recorder every event of the real search must be seen, so a twin is not replayed: it pays the same charge and then searches with its reservations suspended, bounded per word: its work spent plus the work done free may not pass twice the word's work cap (the step limit and its confirmation reserve), after which the word stops as capped exactly as at the limit, and cancel and deadline still stop it. On that path steps fall and time does not. Owner-approved 2026-12-15 (#890), memory under 10 MB worst case and ideally under 1 MB.

A fixture authored against HC-Rust instead of the oracle records HC-Rust's behaviour, not
correctness, and must say so in its `STAGING.md` (an `Oracle:` line) — silence reads as
"verified against hc.dll" and is the bug. *Scar: HC-Rust once accepted `xpitz`/`muat`, which the
oracle rejects; only an oracle-diffed fixture caught it.*

Before changing analysis/synthesis semantics, porting optimizations, auditing the ledger, or reporting
shared correctness issues, load `.claude/skills/oracle-alignment/SKILL.md`.

### Every bug gets a C# verdict and a conformance case

This always happens, for every parse bug or suspected bug, whoever finds it:

1. **Confirm the behaviour on C# HermitCrab** (`hc.dll` at the `machine` pin) whenever possible.
   Replay a grammar and word on it; reading the C# source is not a confirmation.
2. **Name the source of the bug** and record it: a misunderstanding (of the grammar, of HC
   semantics, or of the test), the HC algorithm itself (C# is wrong or limited — also file a
   `sillsdev/machine` issue), the Rust port (PanGloss differs from C#), or the fixture or data.
3. **Add a conformance case** to `sillsdev/fieldworks-parser-conformance`, the suite checked out at
   `conformance/`: a new grammar, or a word plus the smallest part of a grammar that shows the
   behaviour. A behaviour fix is not READY or landable until an upstream PR for that fixture exists
   and is linked in the fix PR. Its expected rows come from a fresh pinned-C# replay, and it has been
   replayed on PanGloss. `conformance-staging/` is the waiting room for the upstream review, never
   the destination. The one exception is a shape FieldWorks cannot produce: it stays staged, with the
   reason in its STAGING.md `upstream:` line.
4. **Write the C# verdict, the source, the upstream fixture PR link and the two-engine result** in
   the issue and in the PR that fixes it. See `.claude/skills/conformance-grammars/SKILL.md`,
   "Test a fix on both engines, and arbitrate".

## Rules with teeth

Each is enforced. The enforcement explains itself when it fires, so this is a table, not an essay.

| Rule | Enforced by |
|---|---|
| Bare `cargo build`, `cargo test`, `cargo check`, `cargo clippy`, `cargo run` and `cargo nextest run` are PROHIBITED — use `rust/tools/pg.ps1` | `.claude/hooks/block-bare-cargo.py` |
| Every compile mode refuses a tree CI would refuse, before tests or a build start: rustfmt is applied, comment hygiene is fatal, clippy runs with `-D warnings` | `pg.ps1`: exit 41 (hygiene), exit 40 (clippy); `rust/tools/tests/lint-gate.tests.ps1` |
| No release from a commit whose `Rust CI` run is not green | `release preflight` waits for the exact tagged source commit in `.github/workflows/rust-gates.yml` |
| Heavy modes re-run themselves under `stile run --class <class>` before any slot or cargo; stile absent or `PANGLOSS_SKIP_ADMIT=1` skips visibly | `pg.ps1` `Invoke-PgUnderStileRun`; `rust/tools/tests/admit-gate.tests.ps1` |
| A managed build runs in the foreground, never `run_in_background` | `.claude/hooks/block-backgrounded-build.py` |
| Never scan from a filesystem root | `.claude/hooks/block-root-find.py` |
| A `Write` never overwrites an existing file over 500 lines; use `Edit` or split the file (#975) | `.claude/hooks/block-large-write.py` (escape hatch `PANGLOSS_ALLOW_LARGE_WRITE=1`); `rust/tools/tests/block-large-write.tests.ps1` |
| Product Rust source over 1,500 lines and test Rust files over 3,000 may not grow, and the list of them only shrinks (#975) | `pg.ps1` exit 45 and the CI lint job (`ci-doc-gate.sh`): `rust/tools/oversized-gate.ps1`, allowlist `rust/tools/oversized-files.txt`; `rust/tools/tests/oversized-gate.tests.ps1` |
| `-Mode conformance-test` must claim `-Scope local\|all`; no default | exit 20, and `pg_conformance_fixtures::discover` panics on an unset `PANGLOSS_CONFORMANCE_SCOPE` |
| Divergence entry ids are unique and indexed | `pg-cli --test divergence_catalogue_gate` |
| Skills never instruct a command the hooks refuse | `pg-cli --test skills_never_instruct_bare_cargo` |
| Every repo path named in CLAUDE.md and the skills resolves on disk | `pg-cli --test agent_docs_resolve_gate` |

Each hook has a deliberate env-var escape hatch, named in its own refusal message. Needing one means
the managed path is broken and should be fixed, not routed around.

*Scars: bare Cargo once took this machine from 46GB to 7GB free with 26 stray compiler processes. An
orphaned root `find` burned 2110 CPU-seconds writing to a pipe whose reader had exited. Four agents
in one session backgrounded a build, waited on it, and reported "waiting for the background run to
finish" as their result — the last of them on a prompt that said "do not be the fourth".*

## Rules without teeth

Nothing enforces these. They are here because they change what a careful agent does.

- **Assume agents self-verify badly.** Re-run their gates with the fix reverted before believing any
  of it. *Scar: two agents shipped regression gates that passed with their own fix removed; one
  reported a feature implemented while its guard sat behind `if false &&`.*
- **Reap on report.** Kill verified orphan `cargo`/`rustc`/linker/`pangloss` processes when an
  agent finishes. `pg.ps1 -Mode gc` does it; Linux ownership checks live in `rust/tools/_linux_gc.ps1`.
- **Probe pathological grammars single-threaded.** `pangloss batch --threads 1` plus
  `--word-timeout-ms`. *Scar: one probe reached 30+GB RSS and never finished; the same work took ~2
  minutes single-threaded.*
- **Cap build-heavy agents at 2-3 concurrent.** `Enter-ResourceSlot -Pool build` caps *builds* at 2 machine-wide,
  but nothing caps agents; extras just queue and then exit 15.
- **A long command that is NOT a managed build should be a background job**, so the harness notifies
  on completion. *Scar: a 7,121-word corpus batch run in the foreground truncated silently at ~1,663
  words and was read as "the corpus".*
- **Every algorithm improvement gets a before/after instruction comparison** (step 4 of
  `.claude/skills/land-an-optimization/SKILL.md`), per grammar:
  `pwsh -NoProfile -File rust/tools/instruction-compare.ps1`. Its verdict comes from a 95% interval
  and a 0.5% minimum effect; INCONCLUSIVE (exit 11) means rerun with more `-Repeats`, not GO. Run the
  instrument check, a binary against itself that must read neither GO nor regression, once per
  machine session and whenever a verdict looks odd; it is not a threshold. Wall time and
  `work_steps` do not decide it. A new Windows machine needs `rust/tools/pmc-setup.ps1` first
  (`docs/design/parse-cost.md`). Terms: `GLOSSARY.md`.
- **Release notes are fragments, never `CHANGELOG.md`.** A user-visible change adds one
  `changes/unreleased/<issue>-<slug>.md` bullet (`changes/unreleased/README.md`); `release.ps1 -Prepare`
  folds them. Editing `CHANGELOG.md` directly brings back the conflict on every open pull request.
  **A change to compounding, stem names, allomorph validity, or the analysis or synthesis paths sets
  `semantics: true` in its fragment's front matter** (even when tests and conformance pass: #888 lost 60
  sme types that way); release notes then list it under "Parse results may change", and the release
  prepare step's lane-corpus check (`docs/development/releasing.md`) compares lane parses.
  **A wire, flag, op, export, ABI or schema change a client must act on sets `breaking: true`** and the
  bullet names what the client changes; Prepare lists it first under "Breaking and format changes".
- **Conformance grammars use synthetic data only** — invented lexemes, never real-language data, and
  no language named outside a comment.

## Managed builds, in one place

`rust/tools/pg.ps1` (or `build.ps1`/`test.ps1`). Reach for `check` first, `test` last: the cost of a
round trip is compiling and linking test binaries (a crate can have
many integration targets, plus examples), not running tests.

`-Mode check` is `cargo clippy --all-targets -- -D warnings` with CI's exact flags: it type-checks
everything including test code and lints it as CI does. `-Mode quick` adds unit tests.
`-Mode test` / `-Mode conformance-test` are authoritative — a green `quick` is not a green suite.

**Fail up front, not at release.** Every compile mode applies rustfmt, then refuses on a comment
hygiene violation (exit 41) or an unlisted root-level test file (exit 44; `-Mode preland` uses 42 and 43), then runs the same clippy (exit 40) before any test or build starts. So
a tree that passes a managed run passes CI's fmt, clippy and hygiene gates. Fix what they report;
never route around them with bare cargo or an `#[allow]` you cannot justify. Run `-Mode check`
before every commit, and commit the rustfmt reflow with the change. *Scar: v0.5.0 needed three
release runs — a clippy error that had kept `Rust CI` red since the commit that introduced it, then
a rustfmt failure in the fix, which was verified with bare `cargo clippy` instead of `pg.ps1`.*
Also: `corpus-test` (refuses before Cargo if a declared corpus is missing), `release`, `doc` (the
only thing enforcing `broken_intra_doc_links`), `doctor`, `gc`, `run`, `new-worktree`.

**`-Mode preland` is required before landing on main.** The default is light: default PR CI runs `lint`,
containment, WASM, and path-filtered Windows while `build + test`, `FST`, and `conformance` run in `merge_group`
(opt in on a PR with `[full-ci]` in the title or the `full-ci` label). Add `-Full` for changes to analyses or work
counters (parser, rules, grammar crates, `pg-cost`) or the FST crates; steps, CI map and timings are in `docs/preland.md`.

Preland discovers the C# driver in a pin-keyed cache outside worktree `bin/obj`:
`$XDG_CACHE_HOME/pangloss/hc-conformance/<pin>` (default `~/.cache/pangloss/hc-conformance/<pin>`)
or `%LOCALAPPDATA%/PanGloss/hc-conformance/<pin>` on Windows. Override the root with
`PANGLOSS_CONFORMANCE_DRIVER_CACHE`. Cache metadata must match the Machine pin, Git source-tree
hash, and host runtime. Legacy clean, pin-matched worktree binaries remain accepted, including
the local `machine` submodule. On a miss, a clean Machine repository containing the pin supplies
a temporary `git archive` export; `dotnet publish` builds there under a shared build slot and
publishes the complete driver into the cache. No registered Machine checkout is written.
The .NET SDK and restored package access are required on a cold miss. `-Jobs` flows through
preland to its child checks and the driver publish (four jobs by default for the driver).

`-Package`/`-TestTarget` narrow compilation; `-Filter` narrows execution only and still links
everything. `--no-fail-fast` is the default. *Scar: one trailing-newline mismatch once stopped 838
tests from running, and a ledger recorded that run's failure count as fact — wrong by 18x.*

`conformance/` is the suite (`sillsdev/fieldworks-parser-conformance`), a gitignored filtered clone at the
commit `conformance.commit` names; it is not a submodule. `pg.ps1` fetches it and moves it to the pin
itself, so do not clone, fetch or check out in `conformance/` by hand, and do not edit files in it (one
with local changes is never moved, and the run stops). `pwsh rust/tools/conformance.ps1` does the same
fetch on its own. `HC_CONFORMANCE_SUITE=<path>` points every consumer at a local copy and skips the pin
check. `pg.ps1` never initializes `machine`; only `rust/tools/run-conformance.sh` needs it (CI checks it
out). Move the suite pin by editing `conformance.commit` to a full SHA that is on the suite's `main`,
then running `pwsh rust/tools/conformance.ps1`.
If the new pin has a `reference-defect` row PanGloss does not yet answer as intended, add it to `PENDING_REFERENCE_DEFECT_ROWS` in `rust/crates/pg-parse/tests/conformance_fixtures_gate.rs`, naming its PanGloss issue; the entry pins PanGloss's exact current wrong answer, so a different wrong answer also fails, and the gate fails on a listed row once PanGloss answers it. The fixing PR removes the entry, adds the fixture ID to `rust/tools/known-conformance-divergences.txt` (PanGloss then differs from `words.yaml`, which the C# driver still grades), and adds the row's case to a divergence entry's `Reference-defect rows:` line. Never add a `pangloss_expectations` row for a word that has a row.

## Releases

Follow `docs/development/releasing.md` (procedure, CI gates, rehearsal); nothing commits to local `main`.

1. `pwsh -NoProfile -File rust/tools/release.ps1 -Prepare -Version x.y.z` opens the release PR.
2. Squash-merge the PR once Rust CI is green.
3. `pwsh -NoProfile -File rust/tools/release.ps1 -Tag -Version x.y.z -Push` tags the merged release commit and starts the Release workflow.

**The contract gate is `conformance`** -- engine-agnostic, all-synthetic, diffed against
committed ground truth, and available to CI through the `conformance` clone at the pinned commit. The real-language corpora (Sena,
Amharic, Aweti, Indonesian) are gitignored local files: they exist for speed work and for harvesting
issues that then become conformance fixtures. They are the sampling tool, not the contract, and
their absence from a release gate is deliberate rather than a gap.

## Merging into main

Land every change as one squash commit on `main`: merge the PR with `gh pr merge <n> --squash`
(the repository allows only squash merges). Never create merge commits on `main`, and never merge
`main` into a branch to update it; rebase the branch onto current `main` instead. Write the PR
title as the commit subject, because the squash commit takes it. If a rebase turns out to involve
real conflicts rather than staleness, prefer re-running the change fresh against `main`.

After the rebase and before the squash merge, run `pwsh -NoProfile -File rust/tools/pg.ps1 -Mode preland`
in the branch's worktree and land only on a zero exit. A failing check is a CI failure found early;
fix it on the branch.

When `pg.ps1` prints `rustfmt: applied`, commit that reflow with your change. Never revert it:
reverting leaves `main` unformatted, so every later build in every worktree redoes the same
reflow, and a build that follows a revert recompiles everything. *Scar: one release run rebuilt all
~105 test targets twice for this reason, 50 minutes instead of 11.* `release.ps1` refuses an
unformatted tree before it commits: its managed check runs after the stamp, and the script refuses
to commit if rustfmt or another check leaves changes outside `rust/Cargo.toml` and `rust/Cargo.lock`.

## Where to look

**Skills** (load by task, not by subsystem):
`oracle-alignment` — changing parse semantics, porting an upstream change, any C# divergence.
`conformance-grammars` — authoring, staging or graduating a fixture.
`fst-limits` — changing an FST threshold, refusal, retry or budget.
`module-seams` — adding a check another module already makes; building the measurement first.
`fix-a-grammar` — a slow, refused, oversized or incomplete grammar.
`code-comments` — comment and doc-comment policy.
`land-an-optimization` — a memo, cache, speedup or work reduction: Machine issue, breakage analysis, every grammar, recalibrate.
`pangloss-api-design` — adding or changing a command, flag, serve op, output field, format version, env var or error code, or reviewing such a PR: principles, placement, versioning, "Surface" checklist, Motif contract.
`optimization-research` — finding and researching a speedup (blowup, smoking gun, why is this word slow): ledger in `docs/research/optimization/`, prior work, issues, hand-off.
`retune-parser-work` — after a parser change gets a GO from `instruction-compare`: do the parser-work weights still fit.

**Design docs** (`docs/design/`), for changing the mechanism rather than obeying it:
`build-resource-governance.md` — thread/memory budgets, direct process launches, slot pools, what is
scoped per-machine versus per-worktree.
`conformance-suite.md` — how `conformance/` (a pinned clone) and `machine` (a submodule) arrive, what `pg.ps1` does with them, and the oracle pin's field-name hazard.
`controls-that-cannot-act.md` — four incidents behind the one rule below.
`agent-doc-gates.md` — what the three gates on this file and the skills check, and why they skip
what they skip.
`fixture-pins.md` — when a test may name a conformance fixture rather than let `discover()` sweep
it, and why a named pin fails instead of skipping when its fixture is gone.

**`docs/divergences/`** — the C#/Rust differences planned to stay, with kind, status and pinning test. Planned fixes are GitHub issues; retired entries are in the README's table and git history.

## The one rule behind most of the scars here

**A control that cannot act must say so.** Refuse, panic, or error, naming what you could not do.
`None`, `false`, "skipped", and an unused parameter all read as success to every caller and every
log. And **verify a mechanism by its effect, never by its message** — check the count deleted, the
bytes freed, the fire-count of the branch you think you took. *Scars in
`docs/design/controls-that-cannot-act.md`; the most recent is `gc -Apply`, which abstained whenever
any build was alive anywhere and so reclaimed nothing on a machine that always has one.*
