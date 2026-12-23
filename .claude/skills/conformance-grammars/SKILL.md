---
name: conformance-grammars
description: >-
  Use when writing, adding, updating, staging, or graduating a conformance grammar/fixture/test
  for this repo's morphological-parser conformance suite (the `conformance/` suite clone
  plus this repo's own `conformance-staging/`). Covers the full fixture lifecycle: author a new
  `grammar.xml`+`words.yaml` pair, stage it in `conformance-staging/` so it runs in the default
  test suite immediately, update an existing staged or upstream fixture, and graduate a staged
  fixture into a `sillsdev/fieldworks-parser-conformance` PR. Trigger on "write/add/update a conformance
  grammar/fixture/test", "pin this bug with a fixture", or "stage a pathology-mimic grammar".
---

# Conformance grammars: author, stage, update, graduate

## Write the fixture that FAILS first

A conformance grammar is a test-driven-development artifact, not a certificate. The order is:

1. Write a realistic synthetic grammar that our system gets **wrong** — no analysis, a missing
   analysis, a wrong multiplicity, an explosion, a refusal it should not make.
2. Watch it fail. A fixture added green has proven nothing except that it exercised no gap.
3. Improve the system until it passes.

That order is what makes the fixture evidence. It also decides what a *good* fixture is: not one that
covers a construct, but one that would have caught a defect the system actually had. If you cannot
say what it fails against today, you are writing documentation, not a test.

"Realistic" is load-bearing and does not conflict with synthetic-only. The shapes must be ones a real
language plausibly has — a real morphological pattern, invented lexemes. A synthetic grammar
contrived only to trip a specific code path tests the code path; a synthetic grammar shaped like a
language tests the system.

## The one thing to understand first

Every conformance fixture is **exactly two committed files**: `grammar.xml` (a `HermitCrabInput`
XML document) and `words.yaml` (front matter + one entry per word, each carrying its expected
`parses`/`expect_fail`/`expect_skip`). Nothing else is checked in per fixture except an optional
`STAGING.md` for fixtures living in this repo rather than upstream. The full protocol —
grammar/word-list/output-format contract, the signature algorithm, capability profiles, per-engine
grammar representations — is specified in `conformance/PROTOCOL.md`; read it in full before
authoring anything non-trivial. This skill is the lifecycle wrapper around that protocol, not a
replacement for it.

Two roots exist, discovered identically by this repo's own tests:

- `conformance/{edge-cases,languages}/<name>/` — the `sillsdev/fieldworks-parser-conformance`
  suite, a gitignored clone at the commit `conformance.commit` pins (not a submodule), the eventual
  PERMANENT home for every fixture. It also holds
  `conformance/stress/` (stress grammars) and `conformance/PROTOCOL.md`.
- `conformance-staging/{edge-cases,languages}/<name>/` — THIS repo, committed (never gitignored),
  for fixtures that need to land with a bug fix immediately, ahead of upstream review. See
  `docs/conformance-staging-plan.md` for the full design rationale.

**If `conformance/` looks empty or missing, don't run a raw `git clone` or `git submodule` command.**
`pg.ps1 -Mode test`/`-Mode corpus-test`/`-Mode new-worktree` all fetch the suite at the commit
`conformance.commit` names (a blob-filtered clone, a few MB) before doing anything else, so a fresh
worktree from `pg.ps1 -Mode new-worktree` is born with it. If you're outside all of those (e.g.
probing a fixture with a standalone `cargo` invocation you're about to hand to `pg.ps1` anyway, or
recovering after a network outage), run `rust\tools\conformance.ps1` directly — same fetch,
standalone, no Cargo involved. A suite with local edits is never moved. `HC_CONFORMANCE_SUITE=<path>`
points everything at another copy and skips the pin check. See `AGENTS.md`'s `conformance/` pin rule,
`docs/design/conformance-suite.md` and `Sync-ConformanceSuite` in `rust/tools/_common.ps1`.

`rust/crates/pg-conformance-fixtures` is the ONE shared Rust helper both roots' discovery, parsing,
and oracle-replay logic goes through (`discover()`, `WordsYaml`/`WordEntry`/`ParseEntry`,
`assert_matches_oracle`, `graduation_guard_violations`). Never hand-roll a second fixture-path-walker
or a second `words.yaml` parser — extend that crate instead.

## Author: writing a new fixture

1. **Decide edge-cases vs. languages.** `languages/` fixtures are dense, typologically-themed demo
   grammars where ordinary words exercise several constructs at once (see the 8 existing ones —
   `conformance/README.md`'s table). `edge-cases/` fixtures are narrow, single-purpose probes for a
   specific construct or bug a naturalistic grammar wouldn't host cleanly (a crash pin, a loader
   quirk, one rule shape). Most bug-fix-driven and pathology-mimic fixtures are `edge-cases/`.
2. **Pick the smallest grammar that pins the behavior.** Reuse an existing fixture as a starting
   template when its shape is close (e.g. `languages/templatic-semitic` for interdigitation,
   `languages/austronesian-phase` for infix/circumfix/truncation, `languages/bantu-verbal` for MPR
   groups/AffixTemplates) — copy its `CharacterDefinitionTable`/`NaturalClasses` boilerplate rather
   than re-deriving feature systems from scratch. Full schema notes:
   - `requires: []` (pure morphotactics, no `PhonologicalRule`/`MetathesisRule` element) needs NO
     `PhonologicalFeatureSystem` at all — bare `SegmentDefinition`s + one empty `ncAny`
     `FeatureNaturalClass` suffice (see `languages/prefixal-athabaskan`/`suffixing-quechua`).
   - `requires: [phonology]` needs a FULLY-SPECIFIED `PhonologicalFeatureSystem` — every segment
     needs an explicit value for every declared feature, or a `SegmentNaturalClass`/`FeatureNaturalClass`
     bracket becomes ambiguous. This is the single most common authoring mistake (see any fixture's
     own "G2a finding" comment).
   - `AffixTemplate`s are optional; many fixtures apply `MorphologicalRule`s directly at the
     `Stratum` level (`morphologicalRules="..."`) with no template at all (e.g.
     `austronesian-phase`). Slots default to MANDATORY; add `optional="true"` explicitly for an
     optional slot.
   - **`AffixTemplate` `Slot` membership alone does NOT make a rule template-exclusive** — this is
     the single easiest wrong assumption to make, and it will pass a naive review because the
     grammar still loads and the intra-template combinations still work. A rule ALSO listed in the
     Stratum's own `morphologicalRules=` attribute stays freely combinable with any other such rule
     regardless of which template(s) it also belongs to — this repo's own engine (a faithful port of
     real HermitCrab: `SynthesisStratumRule.cs`/`AnalysisStratumRule.cs`'s
     `ApplyMorphologicalRules(input).Concat(ApplyTemplates(input))`, the two halves RECURSIVELY
     interleaved) will happily combine template A's prefix with template B's suffix if BOTH rules
     are also stratum-listed, even though no single template contains both. If you need genuine
     cross-template exclusivity (e.g. pinning that a mix is impossible), the fix is to OMIT the
     Stratum's `morphologicalRules=` attribute for any rule that should be reachable ONLY through
     its own template's `Slot` — templates still resolve those rules by id independently (see
     `template-category-sharing`/`optional-template-composite`'s own `Stratum` comments for the
     empirical confirmation and the exact mechanism). On an `Unordered` stratum this interleaving
     can also produce several textually-identical duplicate signatures for one word (genuinely
     distinct internal derivation orders that happen to serialize the same) if templates are left
     cross-composable — another symptom pointing at the same fix.
   - A `SegmentDefinition` may carry MULTIPLE `<Representation>` strings (a many-spellings-to-one-
     segment merge) — legal, and under-used in the existing suite; useful for exactly this kind of
     orthographic-variant pin.
   - Deletion in a `PhonologicalRule` subrule is `<PhoneticOutput />` (empty).
3. **Do not hand-derive signatures.** Write the grammar and word list, then run the actual engine
   and transcribe its output — this repo's own engine is fast enough that guessing is both slower
   and riskier than measuring:
   ```powershell
   & .\rust\tools\pg.ps1 -Mode run -Bin pangloss -- batch <grammar.xml> <words.txt> --out out.tsv --threads 1
   ```
   `out.tsv`'s 5th column (`signature`) is what `words.yaml`'s `parses[].signature` values must
   equal, per fixture word. `words.yaml`'s `expected_signature()` (sorted, `;`-joined,
   `guess: true` parses excluded) is what `pg-conformance-fixtures::assert_matches_oracle` compares
   against — see `PROTOCOL.md` §2–3 for the exact algorithm if you need to reason about it by hand
   (multi-character segment representations render individually parenthesized; guess-only parses
   never appear in adapter/batch output at all). If a from-scratch `pg-cli` release build isn't
   practical (it depends on `pg-foma`, which drags in the vendored `foma` C library — slow to build
   from cold, and slower still under concurrent load from other agents on a shared machine), a
   throwaway `pg-parse` test driving `pg_parse::Morpher::parse_word` directly over every word and
   printing `word`/`invalid_shape`/`outcome.signature()` is equivalent and needs only a debug build
   of a much smaller dependency chain (no `pg-foma`, no wasm, no `foma` C library) — delete the
   throwaway test once transcription is done.
   - **A duplicated identical signature string in the raw dump is not a typo to collapse.**
     `expected_signature()` sorts but does NOT dedup; if the engine's own `signature()` output
     repeats a string (distinct derivation orders serializing to the same text — common on an
     `Unordered` stratum with cross-composable templates, see the `AffixTemplate` note above), the
     `parses:` list needs that same repeat count, or treat the repeat as a signal to make templates
     self-contained instead (probably the better fix — a fixture whose own words.yaml is full of
     triplicated identical entries is hard for a future reader to trust).
4. **Oracle discipline** (`docs/conformance-staging-plan.md`; see `AGENTS.md`'s "Oracle hierarchy and conformance"
   for why this is a hard rule, not a preference): the C# founding oracle
   (`SIL.Machine.Morphology.HermitCrab.Tool`) is the only source of ground truth. `pangloss`
   (`pg_parse::Morpher`, HC-Rust) is a port under test and a stand-in only when the founding oracle
   is unavailable — never a source of truth in its own right. Ground truth SHOULD come from the C#
   oracle when available. When you author against `pangloss` instead, **say so explicitly** in the
   fixture's `STAGING.md` (staged fixtures) or PR description (direct upstream contributions) —
   `pangloss` IS the fixture's oracle of record until re-verified, and that fixture proves nothing
   about correctness until it is. Never claim C#-oracle provenance you didn't actually run.

   **The one case where a fixture may DISAGREE with the oracle: when you can prove the oracle is
   wrong.** Ground truth normally comes from running hc.dll, because hc.dll defines the answer. It
   does not define the answer when the answer is checkable independently, and for a parse it is:
   apply the morpheme chain FORWARD, checking each rule's `RequiredHeadFeatures` against the previous
   rule's `OutputHeadFeatures`, and see whether it builds the surface form. An engine that cannot
   invert a derivation it can itself perform is wrong, whichever engine it is. When a hand-traced
   forward synthesis and the oracle disagree, you may record the traced answer and let the fixture go
   RED against hc.dll. That is the TDD order this skill opens with, applied across the repo boundary:
   pin the right answer first, fix the engine second, and the fixture flipping to green is the proof
   the fix worked.

   Four obligations come with doing that, and skipping any of them turns evidence into noise:
   - **Say it in `STAGING.md` and a `words.yaml` comment.** State that the fixture fails against the oracle today, on
     purpose, and that red is the expected state. Otherwise the next person reads a red fixture as a
     broken fixture and "fixes" it back.
   - **State the oracle in `STAGING.md` honestly.** Name exactly which words are oracle-recorded and which are
     hand-derived. Mixed is fine and usually right: record the oracle everywhere it agrees, so the
     fixture still pins real behaviour, and hand-derive only the disputed words.
   - **Show the derivation.** Write the forward-synthesis trace into the comment — root, each rule,
     each feature check, the surface. A bare assertion that the oracle is wrong is worthless.
   - **Open the upstream issue or PR.** A fixture that disagrees with the oracle and is not backed by
     a proposal to fix the oracle is an unexplained failure with an expiry date. See
     `.claude/skills/oracle-alignment/SKILL.md` for the divergence entry and the PR shape.

   Worked example: `conformance/edge-cases/chained-output-feature-override-loss`, where hc.dll loses
   a four-morph word because a rule's own `OutputHeadFeatures` is left on the stem during
   un-application and read back as a constraint on that rule's input. Five of its six words are
   oracle-recorded; one is hand-derived and red.

   Authoring against `pangloss` is still the common case, but the reason has changed and the old one
   is worth un-learning: it is a CHECKOUT question now, not a toolchain question. This skill used to
   say no `dotnet`/C# toolchain was set up here. One is (see below), so "I couldn't run the oracle"
   needs a better reason than that.

   **"When available" means the `machine` submodule's SOURCE is checked out, and a default worktree
   does not have it.** This is the step people miss, because ordinary conformance work never needs it.
   `Sync-ConformanceSuite` fetches `conformance` ONLY; `machine` (the oracle) is left empty, and the oracle lives in
   `machine/src/SIL.Machine.Morphology.HermitCrab.Tool/`. A worktree can run the whole conformance
   suite green and still have no oracle in it. "Not available" is the DEFAULT state, not a sign
   anything is broken.

   **Before any of the manual recipes below, try `rust/tools/oracle-conformance.ps1`.** It finds the
   oracle binary, replays every discovered fixture against it, and reports exit 25 when the oracle
   could not be run at all versus exit 26 when it ran and a signature genuinely differs — the
   distinction this whole step exists to protect. Only fall through to the checkout surgery below
   when you need something that script does not do.

   **To get the oracle's source, initialize `machine` explicitly:**
   ```
   git submodule update --init machine
   ```
   That is a full checkout of `sillsdev/machine` at the pin (it is not the same thing as the
   `conformance` auto-init, and `pg.ps1` never does it for you). It is large because it is the whole
   C# repository, so do it only for a session that needs the oracle; most worktrees borrow a
   prebuilt pin-matched driver instead (`Find-PinMatchedConformanceDriver`).

   **Run it through the upstream adapter, not a hand-rolled command.** (The adapter is `machine`-owned,
   not part of the suite, which is why its path still starts `machine/conformance/`: it is there at
   the recorded Machine pin.)
   `machine/conformance/adapters/hc-dotnet-wrapper.sh` already implements the 3-argument `batch`
   contract that `pangloss` implements (`conformance/PROTOCOL.md` § 1), resolves paths
   relative to itself rather than your cwd, and takes an optional 5th argument pointing at a
   prebuilt `hc.dll` (otherwise it looks for the Debug then Release build):
   ```
   dotnet build machine/src/SIL.Machine.Morphology.HermitCrab.Tool
   machine/conformance/adapters/hc-dotnet-wrapper.sh batch <grammar.xml> <words.txt> <out.tsv>
   ```
   A `dotnet` toolchain IS installed on this machine (verified: 10.0.302), so a missing oracle here
   is a checkout question, not a toolchain one.

   **But a reachable oracle does NOT mean your fixture can run against it.** Measured by running the
   whole procedure: of 25 staged fixtures, **18 are not well-formed XML** and no strict parser will
   load them -- not the C# oracle, not FieldWorks, not Python's expat. Zero upstream fixtures have
   the problem. Two independent causes, both places where THIS repo's loader is more permissive than
   the XML spec and than real HermitCrab:

   - **`--` inside an XML comment is illegal** (XML 1.0 section 2.5) and it is pervasive here,
     because `--` is the house style for an em-dash in prose. `pangloss` accepts it; everything else
     refuses the whole file. Such a fixture cannot be graduated upstream and cannot be oracle-checked.
   - **A grammar with no `PartsOfSpeech` element** (pure-phonology probes) loads in `pangloss` and is
     rejected by C#'s schema, which requires the element.

   Check before assuming the oracle is at fault:
   ```
   python -c "import xml.etree.ElementTree as ET; ET.parse('<fixture>/grammar.xml')"
   ```
   A failure there is a defect in the FIXTURE, not in the oracle, and worth fixing on sight: these
   files are meant to graduate upstream, where a strict parser is the entry condition.

   **If the oracle run reveals HC-Rust finding a different parse than C#**, stop authoring the
   fixture against HC-Rust's output and switch to `.claude/skills/oracle-alignment/SKILL.md`: it
   covers classifying the difference (behavior vs. efficiency), recording it under
   `docs/divergences/`, and proposing a fix upstream. That skill is this one's peer for the
   two-implementation side of conformance work, not a replacement for the authoring steps here.

   **Path translation, on this machine specifically.** `hc-dotnet-wrapper.sh` writes its
   `words.txt`/`out.tsv` arguments into a temp script's CONTENT, and git-bash path-translates argv
   but not file content. A POSIX path therefore reaches .NET verbatim and resolves to a bogus
   drive-relative path, failing with `DirectoryNotFoundException`. Convert those two arguments with
   `cygpath -w` first; `grammar.xml` needs no conversion because it is passed straight through as
   argv.
5. **Write a red-on-revert case, not just a passing signature.** A fixture that only pins "the
   correct signature" is vacuous if the grammar doesn't actually exercise the pathology it claims —
   e.g. don't just assert a word parses; also assert a STRUCTURALLY-invalid neighbor word does
   `expect_fail`, or that a specific rule/analysis-count shows up (see `template-category-sharing`'s
   cross-template-mix negative controls, or `optional-template-composite`'s two-distinct-analyses
   pin for a vacuous mandatory slot). If you can't articulate what observably breaks when the
   pathology-causing construct is removed from the grammar, the fixture isn't pinning anything yet.

## Test a fix on both engines, and arbitrate

A behaviour fix needs the same fixture green on C# HermitCrab and on PanGloss, with its upstream PR open.

```powershell
& .\rust\tools\oracle-conformance.ps1                 # C# at the machine pin; exit 25 = oracle not run, 26 = new divergence
& .\rust\tools\pg.ps1 -Mode conformance-test -Scope local   # PanGloss replay of conformance-staging/ (-Scope all adds conformance/)
```

Take `words.yaml` rows from the C# run, never from PanGloss output, then open the upstream PR.

**When they disagree, C# at the machine pin wins** and the fix goes in PanGloss. The one exception is
a confirmed HC-algorithm bug (forward synthesis proves C# wrong, per Oracle discipline above). Then:
file a `sillsdev/machine` issue, add a `docs/divergences/` ledger entry (see its README), and add the
exact entry to `rust/tools/oracle-conformance-known-divergences.json`. Never edit expected rows to
match PanGloss.

The fix PR states: the C# verdict, the source of the bug, the upstream fixture PR link, and the
result on each engine. A fixture FieldWorks cannot produce is the only one allowed to stay staged.

## The suite's file format

A test case is `grammar.xml` + `words.yaml`; `words.yaml` carries no `upstream:` block, no
`fieldworks_producible` and no `# oracle-provenance:` header (the suite's `PROVENANCE.md` is gone too).
Every tracked exception, whole-case `pending-upstream` or per-word `reference-defect`, is a row of the
suite's `status.yaml` (PROTOCOL.md section 12); the one build record is `reference.commit`. PanGloss
runs every test case regardless of `status.yaml` and does not read it. A test case may declare
`generated_no_parse` (PROTOCOL.md section 13): `pg_conformance_fixtures` expands it when it parses
`words.yaml`, so `WordsYaml::words` is the full list. Manifests, `coverage.csv` and `rules.csv` are not
committed; `python3 scripts/suite.py generate` writes them, and PanGloss reads none.

At every pin bump, read `conformance/docs/renames.tsv` (ids resolve transitively) and move each
PanGloss-side reference to a merged test case to its survivor; a `retired` id has no survivor, so
delete the reference. There are no aliases.

## Stage: adding it to `conformance-staging/`

1. Create `conformance-staging/<edge-cases|languages>/<name>/` with `grammar.xml` + `words.yaml`,
   laid out EXACTLY like a `conformance` fixture (same two files, same front-matter schema, so no
   `fieldworks_producible` and no `# oracle-provenance:` header) — staging must be a zero-reshaping
   copy away from graduation.
2. Add `STAGING.md` in the same directory: why it exists, exactly what bug/pathology it pins, which
   oracle generated `words.yaml`'s signatures (§ "Oracle discipline" above), and a required
   `upstream:` line: a suite PR URL (open it before the fix is READY) or
   `not-producible: row <N> <reason>`, N a row of `conformance/docs/fieldworks-cannot-say.md`.
   Use an existing staged fixture's `STAGING.md` as the template for structure.
3. Verify it runs in the default suite: `& .\rust\tools\pg.ps1 -Mode test -Package pg-conformance-fixtures -TestTarget conformance_fixtures_gate`
   should discover it, replay every word, and report it in the `total_checked` count (run with
   `-- --nocapture` to see the per-fixture skip/count lines). No `#[ignore]`, no self-skip guard
   needed — staged fixtures are small and committed, so they run unconditionally.
4. Confirm the graduation guard still passes (it will, until the fixture's name also appears
   upstream — see Graduate below) and that `& .\rust\tools\pg.ps1 -Mode test` timing hasn't
   meaningfully regressed (staged fixtures should be well under a second each).

## Update: editing an existing fixture

- **Staged fixtures** (`conformance-staging/`): edit `grammar.xml`/`words.yaml` in place, re-run
  `pangloss batch` if the grammar changed, update `STAGING.md` if the rationale changed. Straightforward
  — this repo owns the file.
- **Upstream fixtures** (`conformance/`, i.e. inside the suite clone): NEVER hand-edit the
  clone directly. Changes to an already-graduated fixture go through a
  `sillsdev/fieldworks-parser-conformance` PR (against `main`) like any other upstream contribution,
  then land here via a `conformance.commit` bump.

## Graduate: landing a staged fixture upstream

1. Open a PR against `sillsdev/fieldworks-parser-conformance` (`main`) that adds
   `<edge-cases|languages>/<name>/{grammar.xml,words.yaml}` — a direct copy of the staged
   files (re-verify signatures against the C# founding oracle if the staged version was authored
   against `pangloss` only; note any divergence found as its own finding, don't silently paper over it).
2. Record the PR link in the staged fixture's `STAGING.md`.
3. On acceptance: bump `conformance.commit` AND delete the staged copy
   (`conformance-staging/<category>/<name>/`) in the **same commit**. The bump is
   editing `conformance.commit` to the full SHA of the accepting commit on the suite's `main` (CI
   fails a pin that is not an ancestor of the suite's `origin/main`). Any worktree moves its clone to
   the new pin on its next `pg.ps1` or `conformance.ps1` run, unless the clone has local edits, in
   which case the run stops and says so. This is not optional — the
   graduation guard (`graduation_guard_no_duplicate_fixture_names` in
   `rust/crates/pg-conformance-fixtures/tests/conformance_fixtures_gate.rs`) FAILS the default test suite the moment
   the same `(category, name)` exists under both roots, with the message "accepted upstream — delete
   the staged copy". If you see that failure after a routine pin bump, this is why: find the
   newly-dual-homed fixture name in the failure output and delete its `conformance-staging/` copy.

## Validated by

This skill's Author→Stage flow was followed end-to-end while writing it, for four staged
pathology-mimic fixtures (`conformance-staging/edge-cases/{template-category-sharing,
infix-interdigitation, mpr-gated-exception, optional-template-composite}/`) — each authored per
step 1–5 above, staged per the Stage section, and confirmed to run in
`& .\rust\tools\pg.ps1 -Mode test -Package pg-conformance-fixtures -TestTarget conformance_fixtures_gate`. See each fixture's own `STAGING.md` for
what it pins.
## Shared correctness tracking

For a fixture addressing shared HC semantics or a C# oracle dependency, open or reuse a Machine
issue and link it from the fixture evidence and the GitHub issue (or the `docs/divergences/` entry if the difference is planned to stay). A Rust-only bug does not
require a Machine issue without shared evidence. State whether the report is a reproduced defect,
a hypothesis, or a coverage gap; link related PRs instead of recreating their work.

Distinguish a fixture's presence from a run, a grammar mutation from an engine fix-removed test,
and a posted issue/comment from a fix PR. Require complete parse-identity multisets and statuses;
a timeout, cap, missing row, or skipped fixture is not a parity pass. Record the actual oracle commit.
Keep staged copies until the upstream contribution is accepted and the PanGloss pin is advanced.
