# STAGING: filter-passes/structural-transition

**Target pass:** `structural.transition.v1` -- **status:** `producer-blocked` -- **min_fire_count:** 3 (declared; measures 0 today)
**blocked_reasons:** `adapter-defers-a-fact-the-pass-reads-first`, `producer-emits-only-hc-confirmed-analyses`
(`filter-expectation.json` is the machine-readable form of those lines)

## Why this fixture exists

Pins **affix sidedness** as a morphotactic-automaton fact. One prefix and one suffix over a
single category: every legal word puts prefix material strictly left of the root and suffix material
strictly right of it, so a morpheme sequence placing a prefix-rule morpheme after the root, or a
suffix-rule morpheme before it, is unreachable however it is otherwise ordered, categorised, or
conditioned.

It exists ahead of the pass it targets on purpose. A fixture pins this engine's own analyses for a construct, which is exactly the reference a filter pass must not perturb, and that reference is authorable before any pass is.

## What it pins

- `kolurta`, `rekata` (prefix material right of the root) and `mukolur` (suffix material left of
  it) have no valid analysis -- `expect_fail: true`. Both directions are covered, so a pass that
  knew only one side of the automaton would still fail here.
- `takolur`, `tareka`, `kolurmu`, `rekamu`, `takolurmu` parse -- the positive controls, including
  the both-affixes row the pass must never disturb.

## Isolation

No `AffixTemplate` at all, which is the deliberate separation from the sibling
`slot-order` fixture: there are no slots here to order, and no sidedness violation there. One part
of speech, no co-occurrence rules, no rule features, no phonological rules, one unconstrained
allomorph per entry, fixed-shape affixes tiling exactly.

The Stratum is `morphologicalRuleOrder="unordered"`, the only order HCLoader emits. The prefix and
suffix rules commute, so `takolurmu` carries the identical signature twice -- oracle-attested on 2026-09-16,
and what a FieldWorks user sees, since HCParser does not dedupe. The pass judges each analysis on its own, so
the duplicate changes nothing it can discriminate.

Residual overlap: a `MorphotacticIndex` rich enough to model template slots would also call
`slot-order`'s reversed row a forbidden transition. The two fixtures are separated by construct
rather than by outcome -- sidedness/reachability here, intra-template slot sequence there -- which
is the sharpest separation the grammar model supports.

## How min_fire_count was arrived at

**3, declared and held; it measures 0 today**, which is what `producer-blocked` records. The
declared number is not lowered to match the measurement, because the measurement is a fact about
this harness's producer and adapter rather than about the pass or the grammar.

Measured over this fixture's words with the pass built and enforced: 7 witnesses evaluated, 2 kept,
5 deferred, 0 rejected -- a 71% defer rate. The two keeps are the single-morpheme rows, which have
no adjacent pair to judge and so are kept without a grammar fact being read. The other five defer on a missing
slot fact. That is not a property of this grammar: `StructuralTransitionPass` reads slot and then
stratum before consulting the index at all, the harness adapter marks both `Deferred`, and so the
pass cannot reach a rejection through this adapter over *any* grammar. It is blocked twice over --
the three provoking rows are `expect_fail` and yield no candidate to judge either.

**The floor, as authored: 3.** One verified rejection each for `kolurta`, `rekata`, and `mukolur`, the three
words with no valid analysis. Each has exactly one plausible morpheme sequence, so one rejection per
row is both the floor and the expected count.

That number is the floor to enforce for the run *after* a producer supplies both the candidates and
the slot and stratum facts the pass reads. Until then the harness holds this fixture to the opposite
claim -- that it still reaches **zero** -- so the first rejection it ever reaches fails the suite and
forces promotion to `wired`. This fixture is blocked twice over, so it names both
`blocked_reasons`: `adapter-defers-a-fact-the-pass-reads-first` and
`producer-emits-only-hc-confirmed-analyses`.

## Oracle discipline

**Oracle: `pangloss` (this repo's own Rust engine), NOT the C# founding oracle.** Every signature in
`words.yaml` was captured by driving `pg_parse::Morpher::parse_word` directly over every word in the
list (a throwaway in-repo test, deleted once transcription was done) and transcribed verbatim.
Nothing was hand-derived. Per `docs/conformance-staging-plan.md`'s oracle-discipline note this is an
accepted staging-time substitute; **machine acceptance must re-verify against
`SIL.Machine.Morphology.HermitCrab.Tool`**, and any divergence found there is itself a finding.

`grammar.xml` is well-formed XML (verified with a strict parser), so unlike most of the fixtures
under `conformance-staging/edge-cases/` it can actually be loaded by the C# oracle and is
graduation-ready on that axis.

## Oracle provenance (reconciled 2026-09-02)

`rust/tools/oracle-conformance.ps1` ran `hc-conformance.exe` self-check (C# founding oracle, machine
commit `caa4ddde8782557c6fb58cac57e4761ffcafc2a6`) against this fixture's `grammar.xml` + `words.yaml`,
materialized under a throwaway `edge-cases/<name>` mirror since `Fixture.DiscoverAll` only scans
`languages`/`edge-cases` (the real files here were never moved): PASS -- every word's signature and
traced `rules:` list matched. `words.yaml` now carries `# oracle-provenance: founding-oracle`. The
"Oracle discipline" section above describes how this fixture was originally authored, not its current
verification status.

## Verification

Replayed in `rust/crates/pg-foma/tests/candidate_filter_fixture_weight.rs`, which walks
`conformance-staging/filter-passes/**`, replays every word against `pg_parse::Morpher` through
`pg_conformance_fixtures::assert_matches_oracle`, and compares `FilterMode::Off` against
`FilterMode::Enforce` over proposals adapted from the resulting analyses. Note that
`pg_conformance_fixtures::discover` walks only the `edge-cases` and `languages` categories, so this
fixture is NOT picked up by `pg-conformance-fixtures`' `conformance_fixtures_gate`; the harness named above is the
one that runs it.

## Graduation

Not yet proposed upstream (no `sillsdev/machine` PR opened). This fixture's directory carries a
third file (`filter-expectation.json`) that the upstream fixture contract does not define, so
graduation means contributing `grammar.xml` + `words.yaml` under
`conformance/edge-cases/<name>/` and leaving the expectation file behind here.

Oracle: founding-oracle machine-commit=f150e2a005ce639f7d68ef17fb0db25b2f6aaa3c verified-date=2026-09-16
