# STAGING: right-to-left-segments-environment-segments-node

This is the staged fixture `right-to-left-segments-environment` under a distinct name. The suite now has a
fixture of that name, but reshaped: its right environment is a plain character definition, not the inline
`<Segments>` node this copy pins. See `conformance/docs/engine-only-fixture-retirement.md`. It is a
`local_regression`, not proposed upstream, and must not graduate. The graduation guard forbids one name in
both roots, which is why it has its own name.

## Why this fixture exists

`openspec/changes/plan-construct-coverage-completion` task 4.2 extends
`crate::replace::compile_rtl_branch_net`'s reversal-plus-safety-net-union construction to pattern
shapes `crate::replace::pattern_slots` used to refuse unconditionally, for EVERY rewrite-rule
compile (RTL or not): `PatternNode::Segments` and `PatternNode::Anchor`. This fixture pins the
`Segments` shape specifically — a `Dir::RightToLeft` rewrite rule whose subrule's own right
environment is authored as an INLINE pre-segmented literal
(`<Segments><PhoneticShape>y</PhoneticShape></Segments>`) instead of an ordinary
`<SimpleContext>`/`<Segment>` reference, with NO `characterDefinitionTable` attribute (so it
defaults to the pattern's own table — the SAME-table case task 4.2 accepts; a `Segments` node
referencing a DIFFERENT table stays refused, `rust/crates/pg-foma/src/capability.rs`'s own
`right_to_left_predicate_refuses_cross_table_segments_shaped_rule` unit test pins that residual
case).

1. **The structural characterization.** `pg_foma::capability::rtl_reversal_diagnosis`
   (`RightToLeftRewriteDetail::reversal_construction_attempted`) now finds this shape SUPPORTED —
   `true`, where before task 4.2 it was `false` (ANY `Segments` node refused `pattern_slots`
   unconditionally, `crate::lower::UnsupportedPatternNode::Segments`'s own doc).
2. **The capability gate's own verdict.** `RightToLeftRewriteFaithfulReversalPredicate`
   (`right-to-left-rewrite.faithful-reversal-construction`) returns `ConfirmOnly` for this grammar
   — NOT `Refuse`.
3. **The oracle's own correct behavior.** `pg_parse::Morpher` correctly requires the literal "y"
   context for the obligatory rewrite to fire (see "What it pins" below).

## A design note: why `Segments` sits in the ENVIRONMENT, not the LHS

An earlier draft of this fixture authored the LHS itself as one inline literal
(`<Segments><PhoneticShape>aa</PhoneticShape></Segments>`, reusing the SAME two-adjacent-identical-
segment ambiguity `rust/crates/pg-foma/tests/phase_c_right_to_left.rs`'s own
`rtl_distinct_leftmost_rightmost_differs_from_ltr_and_is_recall_safe_against_the_current_oracle`
test proves genuinely direction-discriminating, to get BOTH "Segments now compiles" and "the RTL
construction genuinely differs from LeftToRight" out of one grammar). That draft's underlying root
("aaa") parsed successfully UNCHANGED through `pg_parse::Morpher`, and neither rewritten candidate
("ab"/"ba") parsed at all — i.e. the oracle never applies a rewrite rule whose LHS is a `Segments`
node at all. This is **not a new gap this task introduces or needs to fix**: it is the SAME
pre-existing `pg_rules::rewrite::width_matches` limitation
`rust/crates/pg-foma/src/replace.rs`'s own module doc already documents for a `Quantifier`-shaped
LHS/RHS focus ("Confirm-engine finding" section) — the analysis/synthesis engine's own width guard
compares the matched span's PHYSICAL width against the rule's raw `lhs.nodes.len()`, a plain NODE
count that is `1` for one `Segments` node regardless of how many physical segments (here, 2) it
actually spans. Entirely outside `replace.rs`'s single-owner boundary (this is `pg-rules`, a
different crate), and direction-independent (the same limitation would affect a `LeftToRight`-
declared rule with a `Segments`-shaped LHS identically).

This fixture instead places `Segments` in the ENVIRONMENT, where `pg_rules::rewrite`'s own
environment matching (`bridge.rs`'s `PatternBridge::compile_pattern`, `left_env_match`/
`right_env_match`) tests first-match EXISTENCE only, never a positional per-node width array — the
SAME reason `tests/phase_c_quantifier.rs`'s own bounded-quantifier fixture places ITS quantifier in
an environment rather than the LHS/RHS focus (`right-to-left-bounded-quantifier-rewrite`'s own
STAGING.md makes the parallel point for `Quantifier`). Verified empirically before committing to
this design (a throwaway probe, `ay`/`ey`/`a`/`e` against a Segments-environment-only grammar,
deleted after confirming the shape round-trips correctly).

The Segments-as-LHS ambiguity case (proving the RTL construction genuinely differs from a
`LeftToRight` compile, for THIS shape specifically) is pinned separately, at the FST/automaton
level with no oracle dependency at all, by `tests/phase_c_right_to_left.rs`'s own
`rtl_segments_lhs_differs_from_left_to_right_at_the_fst_level` — the same "FST-only, not a
`pg_parse::Morpher` containment check" style `rtl_epenthesis_construction_is_correct_at_the_fst_
level` already uses for a different, unrelated oracle gap.

## What it pins

- `ey`: ROOT1's own correctly-rewritten surface form ("ay" underlying, "a" rewritten to "e" because
  followed by the Segments-authored literal "y").
- `a`: ROOT2's own (unchanged) spelling — no "y" follows at all, so the environment correctly fails
  to match and the rule does not fire.
- `ay`: **`expect_fail: true`** — ROOT1's own RAW, un-rewritten underlying shape, queried directly.
  Since the rule is obligatory wherever its environment matches, this string is NOT a valid surface
  form for ROOT1 at all — proving the rule genuinely fires via the Segments-authored environment.
- `e`/`"y"`: **`expect_fail: true`** each — structurally-invalid strings (no root produces either).

## Oracle discipline

**Oracle: `pangloss` (this repo's own Rust engine), NOT the C# founding oracle.** Authored fresh for
this task; `words.yaml` signatures captured by driving `pg_parse::Morpher::parse_word` directly over
every word (a throwaway test, deleted after transcription — see "Verification").

## Verification

Signatures were captured via a throwaway test
(`rust/crates/pg-parse/tests/zz_throwaway_sig_dump.rs`, deleted after transcription) driving
`pg_parse::Morpher::parse_word` directly over every word in `words.yaml`, using the SAME grammar
this directory's `grammar.xml` ships. Cross-checked in-repo by
`rust/crates/pg-conformance-fixtures/tests/conformance_fixtures_gate.rs`'s `all_discovered_fixtures_match_oracle`
test (dual-root discovery, default `cargo test --workspace` suite) — that test is what actually
gates CI. The capability-gate `ConfirmOnly` verdict is additionally pinned directly by
`rust/crates/pg-foma/src/capability.rs`'s own
`right_to_left_predicate_confirm_only_for_same_table_segments_shaped_rule` unit test, and the
direction-divergence proof (Segments-as-LHS) by `rust/crates/pg-foma/tests/
phase_c_right_to_left.rs`'s `rtl_segments_lhs_differs_from_left_to_right_at_the_fst_level`.

## Founding-oracle verification (update)

hc.dll originally could not even LOAD this grammar: it crashed with a bare `NullReferenceException`.
Root cause, found by reading `XmlLanguageLoader.LoadRewriteSubrule`
(`src/SIL.Machine.Morphology.HermitCrab/XmlLanguageLoader.cs`): it calls `LoadPhoneticTemplate` for
an `Environment`'s `LeftEnvironment`/`RightEnvironment` with NO `defaultTable` argument (unlike the
main LHS/RHS load path), so `GetTable` resolves to `null` whenever the environment's own `<Segments>`
element omits `characterDefinitionTable` -- contrary to this fixture's original assumption that the
attribute would "default to the pattern's own table," there IS no such default for an
environment-embedded `Segments` node; omitting it crashes the loader. Fixed by setting
`characterDefinitionTable="t1"` explicitly (the grammar's own intent, now made explicit rather than
assumed), with no linguistic content change; the header comment was corrected to describe the actual
mechanism instead of the disproven assumption. Re-verified against the C# founding oracle (hc.dll,
via `hc-conformance.exe` self-check): the `ey` signature matches exactly, and its `rules: []` field
has been filled in from the oracle's own trace (`[prRtlSegEnv]`). `words.yaml`'s header now reads
`oracle-provenance: founding-oracle`.

## Graduation

Not proposed upstream: the suite already has a differently shaped `right-to-left-segments-environment`, and this
copy exists to keep the `<Segments>` right-environment shape pinned here.

## Why FieldWorks cannot produce this

PERMANENTLY KEEP-ENGINE-ONLY, not a temporary or deferred verdict (re-examined 2026-09-16): the
surface behaviour (a rewrite gated on one literal right-adjacent segment) is reachable through an
IPhSimpleContextSeg context, but that lowers to a Constraint node and never touches the Segments-
node lowering this fixture exists to pin; rewriting it that way would keep the words and lose the
coverage. Exercises Segments.characterDefinitionTable: an inline literal Segments node with an
explicit table reference sits inside a phonological rule's RightEnvironment PhoneticTemplate.
HCLoader builds exactly one CharacterDefinitionTable per grammar (HCLoader.cs:204,2669-2742), and
its generic LoadPatternNode (HCLoader.cs:2313-2391) -- the same function used for every RewriteRule
LHS/RHS/environment context (HCLoader.cs:2036,2063,2079-2094) -- only ever builds pattern nodes from
typed LibLCM contexts (IPhSimpleContextNC/Seg, IPhIterationContext, IPhSequenceContext), never from
a re-parsed literal PhoneticShape string needing characterDefinitionTable resolution. Same
underlying gap as Segments.characterDefinitionTable/InsertSegments.characterDefinitionTable (both No
in fieldworks-producibility.tsv): an explicit table reference on a Segments node -- same table or
not -- has no FieldWorks source.

Oracle: founding-oracle
