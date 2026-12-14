---
status: accepted
---

# `pangloss screen` never loses an HermitCrab reading, and the conformance grammars are its gate

Owner decision, 2026-12-01. Refs #635 (Motif's consumer contract for `pangloss screen`) and #200.
`pangloss screen` shipped in v0.37.0 and `screen --query` in v0.39.0; this is the contract they follow.

## Context

Motif uses `screen` to estimate, per Baseline, the share of a corpus that may parse, and in a Trial to
turn wordforms that switch from possible to impossible into test wordforms (#635). Each wordform gets
one outcome: `yes` (with candidate morpheme sets), `no`, or `undecided`, whose `reason` field holds a
stable code.

The backend is the fst-2 cascade backbone, run as the edit-0 probe with no confirm. ADR 0013 makes the
FST a conservative proposer and sends a wordform whose budget is spent to HC-Rust; `screen` has no HC
confirm to fall back to, so it reports `undecided` instead. ADR 0001 says PanGloss either models a
construct faithfully or declares that it cannot.

## Decision

### The only defect is a lost HermitCrab reading

`screen` is lossless with respect to HermitCrab. Two things count as a defect, and nothing else does:

- a `no` on a wordform HC analyses;
- a complete `yes` whose candidate morpheme sets omit one of the sets HC returns for that wordform. Sets are
  judged before any per-wordform cap, on the true total, and in `--morphemes sets` mode only; in
  `--morphemes none` mode a row is judged on its outcome alone.

Extra accepts are not defects: a `yes` on a wordform HC rejects, or candidate sets HC does not return.
They cost precision, which is measured (below), not correctness.

`undecided(reason)` is always allowed and is never folded into `no`. Every consumer counts it
separately: not covered, not impossible. The reason is a stable code naming the budget or construct, for
example `budget.states` or `construct.stack-loop`.

### A grammar the backbone cannot model answers `undecided`

A grammar, or a wordform in it, that uses a construct the cascade has no layer for answers
`undecided(construct.<name>)`. It never answers `no`, and it never answers `yes` from a partial model.
This is ADR 0001's fail-closed boundary applied per wordform: the capability envelope decides, and a
grammar the cascade cannot model answers `undecided` with a typed reason. A grammar refused wholesale still
emits one `undecided(construct.*)` row per wordform; an absent row is not an `undecided` and counts as a loss. Constructs move from `undecided` to decided one at a time, each with its conformance coverage. A `no` holds with `GuessRoots` on or off: HermitCrab guesses a root only through a lexical-pattern allomorph, and the cascade build refuses a grammar that has one, so a cascade that builds gains no reading from guessing.

### The conformance grammars are the contract and the completeness gate

The contract is pinned to `sillsdev/fieldworks-parser-conformance` at the commit in `conformance.commit`,
the same pin the rest of PanGloss uses (`docs/design/conformance-suite.md`). For every conformance
grammar and every wordform with expected HC analyses, `screen` must return either:

- `yes` whose candidate sets contain each expected morpheme set, or
- `undecided` with a named reason.

Sets are compared as sets of #471 signatures, order-free. The gate runs with `--morphemes sets` and no
segmentation cap, or a cap large enough that nothing truncates. A row reporting `segmentationsTruncated`
is outside the gate: the run is invalid, not a defect. Any other result is a loss and fails the gate.
The gate runs in CI against the pinned suite; moving the pin re-runs it. No job runs it yet. The required
`build + test` job in `.github/workflows/rust-gates.yml` (which already fetches the suite) will carry it
once the backend exists. A `screen` backend does not ship, and a construct does not leave `undecided`, while the
gate fails.

### Accuracy is reported, not gated

Over the conformance grammars, where PanGloss owns the HC oracle, `screen` reports:

- the over-report rate: `yes` where HC has no analysis, and candidate sets beyond HC's;
- the undecided rate, per reason.

The undecided counts per reason also appear in each run's summary. Together they are the measure of how useful `screen` is.
They never fail a build, because precision is bought with construct coverage, and coverage work is
exactly what the numbers steer.

### Motif's check stays in place

Motif measures real-corpus over-report and `screen-miss` (a measured wordform that HC parses but `screen`
said `no`) from Trial parses, and files each miss on #635 with the wordform and grammar identity. PanGloss
keeps no rows and no corpus HC verdicts. A `screen-miss` is a PanGloss bug, fixed with a conformance case (CLAUDE.md, "Every bug
gets a C# verdict and a conformance case").

## Consequences

- `screen` needs no confirm pass and no sampled HC check; the conformance gate and Motif's per-Trial
  `screen-miss` check supply the evidence.
- A first `screen` can be mostly `undecided` and still pass the gate, but that is not a useful `screen`: the
  undecided rate is reported, not gated. Value grows as constructs are modelled; the undecided rate per reason says which to model next.
- Deletion rules can lose HC readings in a cascade that does not model them (the fst-2 W6 layer). Until
  that layer lands, grammars that use them answer `undecided`.
- The row format, cache and `--morphemes` options in #635 are separate slices; this ADR fixes only the
  soundness contract they serve.

### Morpheme queries keep the same one-sidedness

`screen --query` answers `no`, `maybe` or `undecided` per wordform and named query, where `no` means
HermitCrab has no analysis that uses any member of the query (`docs/formats/screen.md`). It rests on the
same premise as the screen: every root and rule of every HermitCrab derivation is tagged on some
accepting path, so a word with no accepting path through a marked arc has no such derivation. The
engine is the screen over a layer copied twice, with the arcs that carry a queried tag, or in a
phonological layer a non-identity pair, moving from copy 0 to copy 1 and only copy 1 final. Anything it
cannot prove is `undecided`, and a refused grammar is `undecided` for every query.

A query names objects by FieldWorks GUID and each GUID marks every object it names (a root also marks the variant
copies built from its MSAs; an inflection-type GUID marks the null affix). A kind the engine cannot follow soundly
is refused, never marked as an empty set: an object that changes parses without owning an arc (a constraint, an
obligatory flag, a template's optionality) would otherwise answer `no` for words it changes. One refused object
refuses its whole query, since a followed subset would lose derivations. An object absent from the grammar marks
nothing only when the caller says it may be absent. A refused query is `undecided` for every word, not a failed run.

A phonological query marks a word when its rule's layer could have fired on some accepting path, fired or not
(the layer's pairs with a change, plus the identity read of every input that has one). A rule edit or deletion changes
the derivations that fired the old rule and those the new rule fires on, so the Baseline and the after run together
cover every changed word; marking only the derivations that fired the rule would miss a word that gains a parse when an
obligatory rule is deleted. The premise is that each phonological layer contains HermitCrab's single-rule synthesis at
HermitCrab's own intermediate forms (so the rest of a derivation survives when one rule is skipped or removed), that the
joint closure only grows with the rule set, and that HermitCrab's parse set changes only through synthesis, not through the
analysis side of a rule. The W6 whole-rule gate (`cascade_w6_fuzz.rs`, `w6_nets_contain_single_rule_synthesis_*`) carries the
containment on closure-row strings, so a change that narrows a layer below it also breaks #728. The deletion-with-partial-rules
guard covers the one known break outside it; the conformance and fuzz gates plus a Baseline/after mutation case carry the
rest (#728).

## Considered and rejected

- **Gate on precision too** (no `yes` on a wordform HC rejects). It would force the cascade to model every
  construct before shipping anything, and an over-report costs Motif only a wasted full parse.
- **Fall back to HC on budget exhaustion**, as ADR 0013 does for the parser. `screen` exists to avoid
  running HC across a million wordforms, so it reports `undecided`.
- **Fold `undecided` into `no`** to raise the apparent decided rate. That turns a capability gap into a
  silent loss, the failure ADR 0001 exists to prevent.
