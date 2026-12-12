//! The per-construct capability predicates, one per characteristic a plan node can touch.

use super::*;

/// The capability predicate for `MultiTable`: a `Grammar` with more than one
/// `CharacterDefinitionTable` is faithfully compilable by `pg_foma::replace` now that every
/// rewrite rule resolves its own natural classes/alpha variables against ITS OWNING stratum's
/// table (`owning_table`, never an implicit `char_tables[0]` default), and a SHARED representation
/// across two tables is now ALSO faithful, via render-time cross-table representation aliasing
/// (`crate::replace::RepresentationAliasMap`, `crate::replace::SegAlphabet::render_tokens`,
/// consumed by `crate::lower::render_slots`'s `Slot::Fixed`/`Slot::Union` arms), never `Refuse`.
///
/// # Why representation-disjointness is the proof obligation — the FALSE-NEGATIVE direction, not
/// the false-positive one
/// `pg_foma::replace::SegAlphabet::token` is a PURE function of a `CharDefId`'s raw per-table
/// index (`PUA_BASE + cd.0`), not of which table that index came from. Two tables sharing a
/// representation `s` at DIFFERENT raw indices produce DIFFERENT tokens for the SAME spelling, so
/// table B's rule — rendered using only table B's own token for `s` — simply produces no match on
/// table-A-originated material spelled `s`. That is a FALSE NEGATIVE: under the
/// propose-and-confirm invariant, the one error class that can never be recovered downstream (a
/// proposer may over-approximate freely; an omission is final). A coincidental raw-index
/// COLLISION (two DIFFERENT spellings landing on the same raw index across tables) is the SAFE
/// direction instead — `pg_rules::rewrite` (the oracle, resolving every rule via an explicit
/// `TableId` with no PUA collapsing at all) already prunes it, which is precisely why this
/// predicate lands at `ConfirmOnly` rather than `Admit` in every case, not only the
/// shared-representation one.
///
/// The fix (`RepresentationAliasMap`) keeps tokens keyed by `(table, char-def)` exactly as before,
/// and only ADDS alternatives at render time: when a normalized representation appears in more than
/// one table, every atom for it renders as a union over every table's own token for that same
/// spelling (`SegAlphabet::render_tokens`). Table B's rule now renders `[τ_B(s) | τ_A(s)]`, fires on
/// A-originated material too, over-approximates, and confirm prunes the extra firings exactly like
/// it already prunes the coincidental-collision case — recall-safe by construction, since aliasing
/// only ever adds candidate tokens to an atom, never removes the atom's own.
///
/// **Metathesis needs a different mechanism than rewrite rules.** `crate::replace::
/// compile_metathesis_swap_net` renders tokens via a direct `alphabet.token(cd)` call, not
/// through `crate::lower::render_slots`, so text-level render-time unioning (the rewrite-rule fix
/// above) is UNSAFE for a `PhonRuleDef::Metathesis` rule sharing a representation across tables
/// (see `crate::replace`'s own module doc, "Cross-table representation aliasing" section under
/// "Metathesis", for the full argument: independently unioning a matched LHS position and its
/// swapped RHS position would let the compiled transducer pair a matched alias with a DIFFERENT
/// alias's token — a new correctness bug, not merely a missed optimization). Instead,
/// `crate::replace::slot_candidates` alias-expands each switch position's own candidate
/// `CharDefId` SET (every `(table, cd)` pair sharing a member's normalized representation, via the
/// SAME `RepresentationAliasMap`), and the pre-existing per-branch cross-product construction (built
/// for exactly this "reproduce the SAME matched value at its swapped position" reason,
/// `resolve_alpha_tuples`'s own identity-preservation precedent) does the rest unmodified: each
/// branch fixes ONE concrete candidate per position and the swap only permutes that literal
/// assignment, so switch-position identity holds by the SAME argument that already covers ordinary
/// (non-aliased) multi-member natural classes — extended one level, not weakened.
/// `MultiTable`'s own `ModelLocation`/`multi_table_detail` are grammar-wide, not rule-kind-specific
/// (this predicate's own "Node applicability" section below), so this predicate could never
/// distinguish "the risky rule is a Rewrite" from "the risky rule is a Metathesis" anyway — moot now
/// that both kinds are covered by the same recall argument. In practice this was advisory-only
/// exposure even before the fix, never a live compile-blocking gap: `CompileDecision` is check-only
/// (`crate::backend_selection::best_case_across_backends`'s own doc — nothing here alters what
/// `emit.rs`/`gate.rs`/`replace.rs`/`preexpand.rs` actually compile), so
/// `crate::replace::compile_metathesis_rule` already compiles whatever it can either way; only the
/// ADVISORY verdict this predicate reports is what's affected.
///
/// # Disposition
/// - **Zero or one table observed at all:** vacuously `Admit` (this predicate has nothing to say —
///   `Disposition::Proven` already covers the ordinary single-table case, the resting
///   disposition for every characteristic the grammar never exercises).
/// - **Two or more tables, ANY relationship between their representations (disjoint OR shared):**
///   `PredicateVerdict::ConfirmOnly` — per-rule table-correct resolution (`owning_table`) plus,
///   for a shared representation, render-time aliasing (`RepresentationAliasMap`) together rule out
///   the false-negative risk for rewrite rules; the residual false-positive risk (raw-index
///   collision, disjoint OR shared) is exactly what the oracle (`pg_rules::rewrite`) already prunes
///   downstream. No PROVEN no-false-positive admission-filter argument exists, so this stays
///   confirm-only-by-default in every case — never `Refuse` for a shared representation.
///
/// # Provenance
/// `EvidenceProvenance::Structural`: `multi_table_detail`'s pairwise-representation check reads
/// directly-inspectable `CharDefTable`/`CharDef` data, no oracle witnesses needed to derive it (the
/// oracle IS still what discharges the `ConfirmOnly` verdict's own recall obligation, per the
/// module doc above, but the PREDICATE's own verdict is a structural fact about the tables
/// themselves).
///
/// # Node applicability
/// Grammar-wide, not node-specific (the same "no corresponding `PlanNodeKind`" shape this module's
/// own `compose_envelope` doc names — `MultiTable`'s own
/// `ModelLocation` is attributed to a representative stratum, but the DETAIL this predicate reads
/// is grammar-wide): `evaluate` ignores `plan_node` entirely and returns the SAME verdict at every
/// node the walk visits, which is safe (`node_decision`'s own doc: a predicate whose construct is
/// absent is a no-op everywhere; here the construct, when present, gates the WHOLE grammar
/// identically at every node, so calling it repeatedly is idempotent under `meet`).
pub struct MultiTableFaithfulThreadingPredicate;

impl CapabilityPredicate for MultiTableFaithfulThreadingPredicate {
    fn variants(&self) -> &'static [ConstructVariant] {
        &[
            ConstructVariant::MultiTableDisjoint,
            ConstructVariant::MultiTableShared,
        ]
    }

    fn variant_for(
        &self,
        _grammar: &Grammar,
        observation: &CharacteristicObservation,
        _verdict: &PredicateVerdict,
    ) -> ConstructVariant {
        let ObservationDetail::MultiTable(detail) = &observation.detail else {
            panic!("multi-table variant needs its observation")
        };
        if detail.representations_pairwise_disjoint {
            ConstructVariant::MultiTableDisjoint
        } else {
            ConstructVariant::MultiTableShared
        }
    }

    fn id(&self) -> PredicateId {
        "multi-table.faithful-table-threading"
    }

    fn discharges(&self) -> &[CharacteristicKind] {
        &[CharacteristicKind::MultiTable]
    }

    fn provenance(&self) -> EvidenceProvenance {
        EvidenceProvenance::Structural
    }

    fn evaluate(
        &self,
        _grammar: &Grammar,
        profile: &CharacteristicsProfile,
        _plan_node: &PlanNodeKind,
    ) -> PredicateVerdict {
        let Some(_detail) = profile.multi_table_detail() else {
            // Not observed at all (<= 1 table) -- nothing for this predicate to say (module doc).
            return PredicateVerdict::Admit;
        };
        // A shared representation's false-negative risk is closed at render time; metathesis is the one still-open case, so `ConfirmOnly` covers every multi-table grammar either way.
        PredicateVerdict::ConfirmOnly
    }
}

/// The capability predicate for `CircumfixOutputAction`: an
/// `AffixAllomorphDef` whose RHS drops real LHS material — a circumfix wrapping the stem, a
/// null-role subtractive input (an LHS part matched for context but never copied to the output),
/// or an ordered multi-`InsertSegments` output-action sequence built on top of either shape — is
/// now faithfully COMPILABLE whenever its owning rule reaches [`crate::emit::
/// build_structural_composites`] (`crate::emit::is_structural_rule`'s own admission test): that
/// mechanism resynthesizes every candidate surface via the REAL morphological engine
/// (`pg_rules::morph::synthesize`) rather than splicing literal text, so it is faithful for
/// whatever concrete `OutputAction` sequence a covered rule's allomorphs actually carry — including
/// an ordered-multi-insert fix (`crate::emit::insert_action_texts`, "never silently reduced to the
/// first inserted segment") for the allomorphs that stay on the ordinary (non-structural) emission
/// path.
///
/// A rule stays OUTSIDE `is_structural_rule`'s admitted set only when NONE of its allomorphs
/// classifies `Role::CircumfixPrefix`, NONE drops LHS material while ITSELF classifying
/// `Role::None`/`Prefix`/`Suffix`/`Infix` (checked per allomorph, never gated by what some OTHER
/// allomorph of the same rule classifies as — census C5, below), and the rule carries no
/// `OutputAction::Modify`/`InsertContext` action anywhere — e.g. a rule whose RHS uses
/// `OutputAction::Modify`/`InsertContext` (ablaut/simulfix-style "process morphs", never compilable
/// as literal strings) is never routed there, and the ordinary emission path already honestly
/// reports it `uncovered` (`crate::emit::emit_rule_allomorphs`'s `has_unemittable_action` check)
/// rather than silently mis-compiling it. `is_structural_rule` scans every allomorph for
/// `CircumfixPrefix` and for a dropping `None`/`Prefix`/`Suffix`/`Infix` shape independently (a
/// rule whose allomorph 0 is some OTHER role but a later allomorph is circumfix-shaped, or drops
/// LHS material under one of those four roles, is still admitted), so the exclusion above is
/// exhaustive.
///
/// An RHS that is simultaneously circumfixing (insert before the first `Copy`, insert after the
/// last) AND infixing (a non-`Copy` action strictly between two `Copy`s) classifies
/// `CircumfixPrefix` rather than `Infix`, so it is admitted here instead of being routed to
/// `crate::preexpand`.
///
/// This is NOT primarily a raw-recall fix — checked empirically, not merely reasoned about:
/// `crate::preexpand::extend` (its own module doc) ALSO calls `pg_rules::morph::synthesize_cached`,
/// the SAME real engine `build_structural_composites` uses, so an `Infix`-misclassified rule with
/// this exact shape is ALREADY correctly resynthesized by `crate::preexpand` regardless (confirmed
/// by temporarily reverting `classify_affix`'s reordering and re-running
/// `rust/crates/pg-foma/tests/circumfix_candidate_selection.rs`'s
/// `circumfix_infix_interior_action_recall_parity` — it passes either way). What actually changes
/// is OWNERSHIP, not recall (the same test file's `circumfix_infix_ownership_handoff_is_clean` DOES
/// fail without the reordering): `crate::preexpand` relinquishes the rule and
/// `build_structural_composites` claims it instead. That matters here specifically because THIS
/// predicate reads `is_structural_rule` as its own ground truth for
/// `structural_composite_attempted`: a rule misclassified `Infix` here would make this predicate
/// `Refuse` a grammar `crate::preexpand` was already covering correctly — an over-refusal (never a
/// silent overclaim), consistent with every one of these gaps failing in the honest, fail-closed
/// direction. `build_structural_composites` remains the architecturally correct home regardless:
/// its `CircumfixPrefix` admission is unconditional (`is_structural_rule`'s own comment), where
/// `crate::preexpand`'s Infix coverage of this shape is real but incidental to a module whose own
/// doc scopes it to interdigitation/boundary-fusion, never to circumfix.
///
/// A genuinely `Infix`-classified allomorph — never circumfixing on any allomorph of its own rule —
/// that drops LHS material is a 4th case, closing the census
/// (`docs/research/circumfix-composite-precedence-census.md`, C4): `is_structural_rule` admits it
/// directly via its own drop-aware match arm, never via a `classify_affix` reclassification (unlike
/// C3 above, `rule_role` genuinely stays `Role::Infix`). This one has real recall consequences, not
/// merely a relabeling of an outcome `crate::preexpand` already reached: that module's own
/// resynthesis of this shape is real but incidental (bounded by its own enumeration budget/pruning,
/// not a proven exact-containment argument for every grammar), so `preexpand.rs`'s own
/// `candidate_rules` now excludes any `Infix` rule `is_structural_rule` claims, making
/// `build_structural_composites`'s oracle-backed construction — not `crate::preexpand`'s probe —
/// the mechanism `structural_composite_attempted` reports here, pinned by
/// `pg-foma-backend/tests/circumfix_cross_product_and_infix_drop_candidate_selection.rs`'s own
/// candidate-set-membership assertions.
///
/// A 5th case, closing the census further (`docs/research/circumfix-composite-precedence-census.md`,
/// C5): a rule whose FIRST allomorph classifies `Role::Reduplication` (so `crate::emit::rule_role`,
/// which reads only that first allomorph, calls the whole rule `Reduplication`) but which carries a
/// LATER allomorph that drops LHS material while ITSELF classifying `None`/`Prefix`/`Suffix`/
/// `Infix` used to be categorically excluded, exactly as the C1 non-first-allomorph bug excluded a
/// circumfix declared second — the real-world grammar that surfaced this had such an allomorph
/// sitting in its own uncovered list ("mrule 189 allomorph #4"). `is_structural_rule` now checks
/// every allomorph's OWN classification against the drop test, never gated by any other allomorph's
/// role, so this later allomorph is admitted regardless of what allomorph 0 classifies as.
///
/// An RHS that is simultaneously circumfixing AND reduplicating (some `Copy`d part echoed >= 2
/// times) ALSO classifies `CircumfixPrefix` rather than `Reduplication`, so
/// `structural_composite_attempted` is `true` for it too. Unlike the infixing case above, this one
/// is NOT merely an ownership relabeling of an already-correct outcome:
/// `crate::peel::ReduplicationPeeler`'s four scan kinds (that module's own doc) are each a
/// one-sided surface-string match and have no shape that recalls a genuine
/// wrap-both-sides-plus-reduplication surface, so such a rule (when `AffixProcess`-kind, i.e.
/// peel-eligible per `ReduplicationPeelSupportedPredicate`) would otherwise risk a REAL recall
/// gap dressed up as a `ConfirmOnly` verdict — the peel would claim it but could not actually
/// recall it. `build_structural_composites` resynthesizes it correctly instead (same
/// shape-agnostic replay of `pg_rules::morph::synthesize` this predicate's other paragraphs already
/// make), proven non-vacuous by `tests/circumfix_candidate_selection.rs`'s dedicated section (full
/// proposer-to-confirm containment against `pg_parse::Morpher` for a real
/// circumfix-plus-reduplication surface, plus a check that
/// `crate::peel::ReduplicationPeeler::new(&g).has_redup_rules()` is `false` for that same grammar —
/// the peel relinquishes the rule cleanly). See `ReduplicationPeelSupportedPredicate`'s own doc
/// for why its `peel_eligible_rule_kind` field can still read `true` for an `AffixProcess` rule
/// with this exact combined shape without that being a stale or false claim.
///
/// # Disposition
/// - **Not observed at all** (no allomorph drops LHS material anywhere in the grammar): vacuously
///   `Admit` — nothing for this predicate to say (mirrors `RightToLeftRewriteFaithfulReversalPredicate`'s
///   own "not applicable here" convention).
/// - **Every observed occurrence reaches `build_structural_composites`**
///   (`structural_composite_attempted == true` for every `CircumfixOutputActionDetail`):
///   `PredicateVerdict::ConfirmOnly` — the structural-composite construction is a proven faithful,
///   oracle-backed compile for the SUPPORTED case (this change's own containment fixture proves
///   oracle-exact equality against `pg_parse::Morpher` for a covered circumfix/null-role rule,
///   mirroring `MetathesisFaithfulSwapPredicate`'s own "exact containment, not merely a safe
///   superset" precedent), but no PROVEN no-false-negative admission-filter argument exists —
///   confirm-only-by-default, the same landing spot every other `ConfigPredicate` characteristic in
///   this registry already uses.
/// - **At least one observed occurrence does NOT reach `build_structural_composites`**
///   (`structural_composite_attempted == false`): `PredicateVerdict::Refuse` — the real compiler
///   already honestly skips this exact allomorph everywhere (module doc above), never a silent wrong
///   compile, but a grammar depending on it must be refused rather than silently missing recall;
///   overridable via the capability override. Since census C4-C5 (above), this is no longer every
///   `Role::Infix` drop, nor every drop hidden behind a non-safe allomorph 0 — only a rule whose
///   dropping allomorph(s), checked individually, classify `Role::Reduplication`/
///   `Role::CircumfixSuffix` themselves still lands here, regardless of what any OTHER allomorph of
///   the same rule classifies as.
///
/// # Permanent FieldWorks carve-out
/// `CircumfixUnrouted` is permanently refused because FieldWorks authors ordinary circumfixes as
/// a prefix insertion, a complete stem copy, and a suffix insertion (`HCLoader.cs:1273-1311`);
/// its general affix-process loader maps the available input/output mappings
/// (`HCLoader.cs:1334-1420`) but does not author the HC-XML-only shape represented by this
/// refusal. The stable refusal reason is carried by `ConstructVariant::permanent_refusal_reason`.
///
/// # Provenance
/// `EvidenceProvenance::Structural`: `structural_composite_attempted` reads directly-inspectable
/// `model.rs` data via `crate::emit::is_structural_rule` (the SAME structural fact the real compile
/// path itself branches on to decide whether to build a structural composite for this rule at all),
/// no oracle witnesses needed to derive the VERDICT itself — the SUPPORTED case's own safe-recall
/// argument (exact containment, not merely a safe superset) was separately, empirically verified
/// against `pg_parse::Morpher` (this crate's own containment fixture), the same "oracle verified the
/// construction, the predicate reads structure" split every other `*FaithfulPredicate` in this
/// module already draws.
///
/// # Node applicability
/// Grammar-wide, not node-specific — same shape `MultiTableFaithfulThreadingPredicate`'s own doc
/// describes: `CircumfixOutputAction` has no corresponding `crate::plan::PlanNodeKind` in today's
/// `enumerate_default` shape at all (this module's own `compose_envelope` doc, "Judgment call:
/// constructs with no distinct plan node"), so `evaluate` ignores `plan_node` entirely and returns
/// the SAME verdict at every node the walk visits — safe under `meet` for the identical reason that
/// doc gives.
pub struct CircumfixStructuralCompositePredicate;

impl CapabilityPredicate for CircumfixStructuralCompositePredicate {
    fn variants(&self) -> &'static [ConstructVariant] {
        &[
            ConstructVariant::CircumfixStructural,
            ConstructVariant::CircumfixUnrouted,
        ]
    }

    fn id(&self) -> PredicateId {
        "circumfix-output-action.faithful-structural-composite"
    }

    fn discharges(&self) -> &[CharacteristicKind] {
        &[CharacteristicKind::CircumfixOutputAction]
    }

    fn provenance(&self) -> EvidenceProvenance {
        EvidenceProvenance::Structural
    }

    fn evaluate(
        &self,
        _grammar: &Grammar,
        profile: &CharacteristicsProfile,
        _plan_node: &PlanNodeKind,
    ) -> PredicateVerdict {
        let mut any_observed = false;
        for detail in profile.circumfix_output_action_details() {
            any_observed = true;
            if !detail.structural_composite_attempted {
                return PredicateVerdict::Refuse(CapabilityDiagnostic {
                    refusal: CapabilityRefusal::CircumfixNoRoute {
                        rule: Some(detail.rule.0),
                    },
                    predicate: self.id(),
                    construct: format!(
                        "mrule {} allomorph #{} (LHS-material-dropping output action)",
                        detail.rule.0, detail.allomorph_index
                    ),
                    witness:
                        "no allomorph of this allomorph's own rule classifies as crate::emit::\
                              Role::CircumfixPrefix (crate::emit::classify_affix, scanned over \
                              every allomorph), no allomorph -- scanned individually, not just \
                              the first -- classifies as crate::emit::Role::None/Prefix/Suffix/\
                              Infix with LHS-material-dropping content of its own either, and the \
                              rule does not use OutputAction::Modify/InsertContext, so crate::emit\
                              ::is_structural_rule never routes it through the faithful \
                              build_structural_composites construction -- the real compiler \
                              already honestly skips (reports uncovered) this exact allomorph \
                              rather than silently mis-compiling it"
                            .to_string(),
                });
            }
        }
        if any_observed {
            PredicateVerdict::ConfirmOnly
        } else {
            PredicateVerdict::Admit
        }
    }
}

/// The capability predicate for `Reduplication`: every truly reduplicating allomorph must have an
/// actual proposal route. Statically proven prefix-copy, suffix-copy, and one-separator shapes use
/// `crate::peel::ReduplicationPeeler`; other layouts use the structural composite route, which
/// replays `pg_rules::morph::synthesize`. Both remain
/// confirm-only proposers whose candidates are checked by the full morphological engine.
///
/// # Disposition
/// - **Not observed at all** (no allomorph truly reduplicates anywhere in the grammar): vacuously
///   `Admit` — nothing for this predicate to say (mirrors every other `*Predicate` in this
///   registry's own "not applicable here" convention).
/// - **Every observed occurrence has either a peel or structural route**:
///   `PredicateVerdict::ConfirmOnly` — the selected construction is a faithful proposer
///   (`tests/f6_reduplication_peel_chain_depth.rs`'s own containment fixture proves oracle-exact
///   CONTAINMENT against `pg_parse::Morpher` for a real, previously-zero-coverage full-stem
///   reduplication construct — `conformance/languages/
///   suffixing-extension-slot-ordering`'s `mrRedup`, "kimbiakimbia"), but no PROVEN
///   no-false-negative admission-filter argument exists — confirm-only-by-default, the same
///   landing spot every other `ConfigPredicate` characteristic in this registry already uses.
/// - **At least one observed occurrence has neither route**: `PredicateVerdict::Refuse`. A simple
///   true-reduplicating `RealizationalRule` is the principal example: the peeler intentionally only
///   owns `AffixProcessRule`, while this shape does not trigger structural synthesis. The grammar
///   must be refused rather than silently missing recall.
///
/// # Permanent FieldWorks carve-out
/// `ReduplicationUnrouted` is permanently refused because the FieldWorks inflectional loader emits
/// `AffixProcessRule` and leaves realizational affix-process rules as a TODO
/// (`HCLoader.cs:976-979`). The stable refusal reason is carried by
/// `ConstructVariant::permanent_refusal_reason`.
///
/// # Route ownership
/// `peel_attempted` is computed from the same shared rule-wide predicate the runtime peeler uses.
/// `structural_composite_attempted` is computed from `crate::emit::is_structural_rule`, the same
/// predicate the compiler uses. A mixed rule is therefore owned as a unit: if one reduplicating
/// alternative needs structural synthesis, the peeler relinquishes all of the rule's alternatives.
///
/// # Deep/nested reduplication chains stay a SEPARATE, cost (not capability), concern
/// `crate::peel::ReduplicationPeeler`'s nested-reduplication recursion (its own module doc, "Chain
/// depth and nested reduplication") is bounded by the
/// configured `chain_depth_cap` dimension, not by this predicate: a
/// deep chain that exceeds a CONFIGURED cap is a per-word, cost-uncertain runtime refusal
/// (`crate::compose_budget::ComposeError::ChainDepthExceeded`), never a compile-time
/// supported/unsupported capability verdict — capability is proven a-priori and hard-fails; cost is
/// cost-uncertain and only warns/refuses at apply-time under the runtime counter. This predicate's
/// own verdict is therefore identical regardless of how deep any given grammar's reduplication
/// chains happen to run.
///
/// # Provenance
/// `EvidenceProvenance::Structural`: both route facts read the same structural predicates used by
/// the real proposal paths, with no inferred surface heuristic in this evaluator. The SUPPORTED
/// case's own safe-recall argument (oracle-exact containment, not merely a safe superset) was
/// separately, empirically verified against `pg_parse::Morpher`
/// (`tests/f6_reduplication_peel_chain_depth.rs`), the same "oracle verified the construction, the
/// predicate reads structure" split every other `*Predicate` in this module already draws.
///
/// # Node applicability
/// Grammar-wide, not node-specific, like `CircumfixStructuralCompositePredicate`'s own doc
/// describes: `Reduplication` has no corresponding `PlanNodeKind` in today's `enumerate_default`
/// shape (peeling happens entirely OUTSIDE the compiled FST, so there is no plan node to address it
/// by at all) — `evaluate` ignores `plan_node` entirely and returns the SAME verdict at every node
/// the walk visits, safe under `meet` for the identical reason that doc gives.
pub struct ReduplicationPeelSupportedPredicate;

impl CapabilityPredicate for ReduplicationPeelSupportedPredicate {
    fn variants(&self) -> &'static [ConstructVariant] {
        &[
            ConstructVariant::ReduplicationPeel,
            ConstructVariant::ReduplicationStructural,
            ConstructVariant::ReduplicationUnrouted,
        ]
    }

    fn variant_for(
        &self,
        _grammar: &Grammar,
        observation: &CharacteristicObservation,
        verdict: &PredicateVerdict,
    ) -> ConstructVariant {
        if matches!(verdict, PredicateVerdict::Refuse(_)) {
            return ConstructVariant::ReduplicationUnrouted;
        }
        let ObservationDetail::Reduplication(detail) = &observation.detail else {
            panic!("reduplication variant needs its observation")
        };
        if detail.peel_attempted {
            ConstructVariant::ReduplicationPeel
        } else {
            ConstructVariant::ReduplicationStructural
        }
    }

    fn id(&self) -> PredicateId {
        "reduplication.peel-eligible-rule-kind"
    }

    fn discharges(&self) -> &[CharacteristicKind] {
        &[CharacteristicKind::Reduplication]
    }

    fn provenance(&self) -> EvidenceProvenance {
        EvidenceProvenance::Structural
    }

    fn evaluate(
        &self,
        _grammar: &Grammar,
        profile: &CharacteristicsProfile,
        _plan_node: &PlanNodeKind,
    ) -> PredicateVerdict {
        let mut any_observed = false;
        for detail in profile.reduplication_details() {
            any_observed = true;
            if !detail.peel_attempted && !detail.structural_composite_attempted {
                return PredicateVerdict::Refuse(CapabilityDiagnostic {
                    refusal: CapabilityRefusal::ReduplicationNoRoute {
                        rule: detail.rule.0,
                    },
                    predicate: self.id(),
                    construct: format!(
                        "mrule {} allomorph #{} (true reduplication has no proposal route)",
                        detail.rule.0, detail.allomorph_index
                    ),
                    witness: "the shared rule-wide peel predicate declined this rule and \
                              emit::is_structural_rule did not route it through full-engine \
                              structural synthesis; accepting it would silently lose analyses"
                        .to_string(),
                });
            }
        }
        if any_observed {
            PredicateVerdict::ConfirmOnly
        } else {
            PredicateVerdict::Admit
        }
    }
}

/// The capability predicate for `Compounding`: splits
/// `CharacteristicKind::Compounding` at CONFIGURATION-PREDICATE granularity (never a blanket
/// variant claim). Originally split `compounding.non-recursive`/`compounding.recursive`
/// into two DIFFERENT verdicts, keyed by `CompoundingDetail::recursive` (`compounding_recursive`'s
/// rule-graph reachability pass — the first predicate here whose input is a GRAPH property of
/// `Grammar.mrules`, not a per-rule/per-subrule check).
///
/// # The recursive split is now closed too — no split remains
/// Closing the recursive split required three things: (1) bound the self-feeding depth; (2) a
/// depth-budgeted faithful cross-product construction; (3) a no-false-negative containment proof.
/// (1) closed first (`CompoundingDetail::max_depth`/`compounding_max_depth` — always finite,
/// no "genuinely unboundable" shape exists for `Compounding`, unlike
/// `CharacteristicKind::QuantifierPattern`'s real Kleene case). (2)/(3) close via `crate::emit`'s
/// "bounded compound loop" (module doc), which now unrolls `max_depth - 1` extra (non-head) root
/// LEVELS — not hardcoded to exactly one — reusing the SAME license-gated non-head root set at
/// every level (`crate::emit::compound_license`, no new precision, only depth), and consumes THIS
/// predicate's own precomputed `max_depth` bound directly (one source of truth: the construction
/// never re-derives it). Containment (propose ⊇ confirm, non-vacuously) is checked against
/// a `pg_parse::Morpher` whose grammar's `max_stem_count` is raised past its default
/// (`tests/cover_compounding_recursive_depth_bound.rs`'s own containment test). The over-counting
/// direction `compounding_max_depth`'s own doc already establishes ("this over-counts, never
/// under-counts") means the construction's unrolled depth is always AT LEAST the grammar's real
/// achievable depth — the safe direction for an over-approximating proposer.
///
/// # Disposition
/// - **Not observed at all** (no `Compounding` rule in the grammar): vacuously `Admit` — nothing
///   for this predicate to say (mirrors `ReduplicationPeelSupportedPredicate`'s own convention).
/// - **At least one `Compounding` rule observed, recursive or not**: `PredicateVerdict::ConfirmOnly`
///   UNCONDITIONALLY — no further split. `crate::emit::compound_license`'s license-gated head/
///   non-head cross product, now depth-budgeted (`crate::emit`'s "bounded compound
///   loop"/`build_compound_chain`), is a genuinely faithful, over-approximating proposal for EVERY
///   observed configuration, recursive or not (a `Gate`/`Compose`/`Union` shape authored directly
///   against this crate's lexc emitter rather than a real `crate::plan::PlanNodeKind::Gate` node,
///   since this crate does not wire its emitters to the reified `Plan` yet). No proven
///   no-false-negative admission-filter argument exists either way, so `ConfirmOnly` is the
///   correct, permanent landing spot — the same shape `MprGroupAppendNonNarrowingPredicate`'s own
///   doc draws for a kind with no further split ("every observation reaches the SAME verdict").
///   Not `Admit`: promoting an already-`ConfirmOnly` construction further is out of scope here —
///   only `SimultaneousRewrite`'s non-overlap split has reached `Admit` today.
///
/// # Cost stays a SEPARATE, per-grammar concern — never this predicate's own verdict
/// `max_depth` is always finite but never guaranteed SMALL: `CompoundingRuleDef::max_apps` is a bare
/// `u16` with no clamp enforced anywhere in this crate's own loader, so a grammar author could set
/// `multipleApplication` far beyond the DTD's practical ceiling (9). A pathologically deep grammar
/// is a COST/resource-ceiling concern owned by `crate::emit` (see its compound-chain depth budget's
/// own doc for the compile-time refusal it makes), never a capability-layer one — exactly mirroring
/// how `UnorderedOrderingUnionPredicate` stays `ConfirmOnly`. Unlike a capability predicate that
/// closes a construction gap,
/// `Compounding` was provable precisely because its classifying signal (`detail.recursive`) was a
/// CONSTRUCTION gap, not a cost one — so once the construction exists, nothing about `Compounding`
/// licenses a capability-layer cost carve-out. The
/// capability override remains available for any grammar this predicate's own `ConfirmOnly` verdict
/// does not by itself unblock (e.g. a grammar tripping `crate::emit`'s own compile-time budget).
///
/// # Node applicability
/// Like `ReduplicationPeelSupportedPredicate`/`CircumfixStructuralCompositePredicate`:
/// `Compounding` has no corresponding `crate::plan::PlanNodeKind` in today's `enumerate_default`
/// shape (the license-gated cross product is built directly into `crate::emit`'s lexc sections, not
/// a reified `Plan` node) — `evaluate` ignores `plan_node` entirely and scans
/// `CharacteristicsProfile::compounding_details` instead, safe under `meet` for the identical
/// reason those two predicates' own docs give (every node the walk visits gets the SAME verdict).
///
/// # Provenance
/// `EvidenceProvenance::Structural`: both the recursion reachability pass and the
/// license-gate (un)group-awareness contract read directly-inspectable `model.rs`/`Grammar`
/// structure — no oracle witness is needed to derive the verdict itself (the oracle witnesses this
/// change ships separately prove the license-gated PROPOSAL is a correct over-approximation, which
/// is a different claim from what this predicate decides).
pub struct CompoundingRecursionSafePredicate;

impl CapabilityPredicate for CompoundingRecursionSafePredicate {
    fn variants(&self) -> &'static [ConstructVariant] {
        &[
            ConstructVariant::CompoundingNonRecursive,
            ConstructVariant::CompoundingRecursive,
        ]
    }

    fn variant_for(
        &self,
        _grammar: &Grammar,
        observation: &CharacteristicObservation,
        _verdict: &PredicateVerdict,
    ) -> ConstructVariant {
        let ObservationDetail::Compounding(detail) = &observation.detail else {
            panic!("compounding variant needs its observation")
        };
        if detail.recursive {
            ConstructVariant::CompoundingRecursive
        } else {
            ConstructVariant::CompoundingNonRecursive
        }
    }

    fn id(&self) -> PredicateId {
        "compounding.non-recursive"
    }

    fn discharges(&self) -> &[CharacteristicKind] {
        &[CharacteristicKind::Compounding]
    }

    fn provenance(&self) -> EvidenceProvenance {
        EvidenceProvenance::Structural
    }

    fn evaluate(
        &self,
        _grammar: &Grammar,
        profile: &CharacteristicsProfile,
        _plan_node: &PlanNodeKind,
    ) -> PredicateVerdict {
        // Every observed `Compounding` rule gets the same faithful proposal; cost is refused separately at compile time by `DEFAULT_COMPOUND_CHAIN_DEPTH_BUDGET`.
        profile
            .compounding_details()
            .next()
            .map_or(PredicateVerdict::Admit, |_| PredicateVerdict::ConfirmOnly)
    }
}

/// The capability predicate for `UnorderedMorphRuleApplication`: an observed unordered stratum
/// uses the existing order-union proposal and remains `ConfirmOnly`; no rule-count threshold
/// changes that semantic verdict.
///
/// # Disposition
/// - **Not observed at all** (no `Unordered` stratum in the grammar): vacuously `Admit` — nothing
///   for this predicate to say (mirrors `CompoundingRecursionSafePredicate`'s own convention).
/// - **`unordered-application.chain-depth-bounded`** (an observed `Unordered` stratum):
///   `PredicateVerdict::ConfirmOnly` — `crate::emit::
///   build_deriv_chain`'s existing derivation-layer construction (`crate::unordered`'s own module
///   doc: "the ordering-union proposal IS an existing mechanism") is a
///   genuinely faithful, over-approximating FST proposal for this case, oracle-contained against
///   `pg_parse::Morpher` (`tests/cover_unordered_morph_rules.rs`) — but no proven
///   no-false-negative admission-filter argument exists, so the
///   resting disposition is the same `ConfigPredicate` landing spot every other construct
///   in this file uses.
///
/// # Node applicability
/// Like `ReduplicationPeelSupportedPredicate`/`CompoundingRecursionSafePredicate`:
/// `UnorderedMorphRuleApplication` has no corresponding `crate::plan::PlanNodeKind` in today's
/// `enumerate_default` shape (`build_deriv_chain` is authored directly against this crate's lexc
/// emitter, same as the compounding license-gate — `crate::unordered`'s own module doc) —
/// `evaluate` ignores `plan_node` entirely and scans
/// `CharacteristicsProfile::unordered_stratum_details` instead, safe under `meet` for the
/// identical reason those two predicates' own docs give (every node the walk visits gets the SAME
/// verdict).
///
/// # Provenance
/// `EvidenceProvenance::Structural`: the predicate reads directly-inspectable `model.rs`/`Grammar`
/// structure; the oracle witnesses prove the ordering-union proposal is a correct
/// over-approximation, which is a different claim from what this predicate decides.
pub struct UnorderedOrderingUnionPredicate;

impl CapabilityPredicate for UnorderedOrderingUnionPredicate {
    fn variants(&self) -> &'static [ConstructVariant] {
        &[ConstructVariant::UnorderedOrderUnion]
    }

    fn id(&self) -> PredicateId {
        "unordered-application.chain-depth-bounded"
    }

    fn discharges(&self) -> &[CharacteristicKind] {
        &[CharacteristicKind::UnorderedMorphRuleApplication]
    }

    // The budget bounds `emit::build_deriv_chain`.
    fn constrains_strategies(&self) -> &[EmissionStrategy] {
        DERIVATION_LAYER_STRATEGIES
    }

    fn provenance(&self) -> EvidenceProvenance {
        EvidenceProvenance::Structural
    }

    fn evaluate(
        &self,
        _grammar: &Grammar,
        profile: &CharacteristicsProfile,
        _plan_node: &PlanNodeKind,
    ) -> PredicateVerdict {
        if profile.unordered_stratum_details().next().is_some() {
            PredicateVerdict::ConfirmOnly
        } else {
            PredicateVerdict::Admit
        }
    }
}

/// The capability predicate for `MprGroupAppend`: the
/// NON-TRACKING baseline for `MprGroupOutput::Append` groups. The split is drawn
/// on `MprGroupOutput`, not on `MprGroup` wholesale — this predicate discharges ONLY
/// `CharacteristicKind::MprGroupAppend`; `Overwrite` is `MprGroupOverwritePredicate`'s
/// own, separately-argued predicate, never inferred from this one.
///
/// # The baseline this predicate verifies
/// Checked here, not merely asserted: NEITHER of this crate's own MPR-consuming propose code paths
/// ever tracks accumulated MPR-group state to reject a candidate mid-derivation —
/// - `crate::gate`'s static root-entry partition (`entry_gate_key`) keys ONLY on
///   `LexEntryDef::mpr` — a candidate's OWN declared MPR set, fixed at grammar-load time, never an
///   accumulated derivation-chain value (that module's own doc, "root-only" caveat: `out_mpr` "is
///   not threaded into the partition key — every group's affix chains are shared, unfiltered",
///   named there as the exact gap this predicate answers);
/// - the ordinary morphological affix-allomorph emitter (`crate::emit::emit_rule_allomorphs`, called
///   from `crate::emit::build_deriv_chain` — the SAME derivation-layer construction
///   `UnorderedOrderingUnionPredicate`'s own doc cites) never reads `AffixAllomorphDef::
///   required_mpr`/`excluded_mpr`/`out_mpr` at all: every allomorph is offered unconditionally,
///   gated only by RHS emittability and `Role` classification (confirmed by inspection of that
///   function's own body, not merely by absence of a grep hit).
///
/// Both propose exactly the license-free superset every `required_mpr`/`excluded_mpr` gate
/// downstream of an `out_mpr`-bearing allomorph would otherwise need dynamic state for, and leave
/// the exact `mpr_group_ok`/`mpr_add_output` fold entirely to confirm (`pg_rules::morph.rs:
/// 1596,1822,2842,2162,3073-3074`) — the same "unfiltered" fallback `crate::gate`'s own module doc
/// names for the one partial code path (root-only MPR/POS gating) that exists there. This is a
/// required verification, not a restatement of "`ConfirmOnly` is safe in principle" (trivially
/// true for ANY non-narrowing baseline): it is the positive proof that THIS
/// crate's actual propose code never accidentally crosses from that baseline into a narrowing
/// filter. Oracle-contained (over-propose, exact-confirm) by
/// `tests/cover_mpr_groups.rs`.
///
/// # Disposition
/// - **Not observed at all**: vacuously `Admit` — nothing for this predicate to say (mirrors
///   `CompoundingRecursionSafePredicate`/`UnorderedOrderingUnionPredicate`'s own convention).
/// - **At least one `Append`-output `MprGroup` observed**: `PredicateVerdict::ConfirmOnly`,
///   UNCONDITIONALLY. Unlike `compounding.non-recursive`/`unordered-application.chain-depth-bounded`,
///   there is no FURTHER split within `Append`: the non-narrowing baseline is safe for every
///   `Append`-output group by construction (the "propose the superset, confirm applies the exact
///   fold" argument does not depend on any per-group structural fact the way recursion-reachability
///   or a stratum's own rule count does), so there is no "`mpr-group.append-output`-vs-something-
///   worse" case to discriminate — every observation reaches the SAME verdict.
///   `PredicateVerdict::Admit` (an accumulated-state ADMISSION FILTER, a materially harder
///   claim) is a separate, unproven step this predicate does NOT make — it only ever proves the
///   safe baseline, never promotes past it.
///
/// # Node applicability
/// Like `CompoundingRecursionSafePredicate`/`UnorderedOrderingUnionPredicate`: `MprGroupAppend`
/// has no corresponding `crate::plan::PlanNodeKind` in today's `enumerate_default` shape — a
/// derivation-state-dependent `Gate` *position*, distinct from today's
/// root-static one, does not exist in this crate at all yet;
/// today's only `Gate` shape (`crate::gate`'s root-static partition) is unconditionally safe and
/// needs no predicate to say so. `evaluate` ignores `plan_node` entirely and scans
/// `CharacteristicsProfile::observations` for an `MprGroupAppend` occurrence instead, safe under
/// `meet` for the identical reason those two predicates' own docs give (every node the walk visits
/// gets the SAME verdict).
///
/// # Big-O + runtime-feature declaration
/// Zero marginal cost: this predicate discharges an EXISTING code path verbatim (`crate::gate`'s
/// partition, `crate::emit::build_deriv_chain`/`emit_rule_allomorphs`) — no new FST states/arcs, no new compile-time pass, nothing to calibrate a resource
/// threshold against. `evaluate` itself is `O(#observations)`, a single linear scan, same as every
/// other profile-wide predicate in this file. The required-runtime-feature set is EMPTY: the
/// non-tracking baseline changes nothing about what propose already emits, so there is no query-time
/// operation to declare (unlike `crate::peel::RUNTIME_FEATURE_REDUPLICATION_PEEL`'s per-word peel
/// op) — confirmed, not assumed, since the whole baseline argument is that it adds no new mechanism.
///
/// # Provenance
/// `EvidenceProvenance::Structural`: the claim rests on directly-inspectable `crate::gate`/
/// `crate::emit` source (which fields those modules read, or don't), not a black-box
/// oracle witness — the oracle witnesses this change ships separately (`tests/cover_mpr_groups.rs`)
/// prove the resulting PROPOSAL is a correct over-approximation against `pg_parse::Morpher`, a
/// different, complementary claim from what this predicate decides.
pub struct MprGroupAppendNonNarrowingPredicate;

impl CapabilityPredicate for MprGroupAppendNonNarrowingPredicate {
    fn id(&self) -> PredicateId {
        "mpr-group.append-output"
    }

    fn discharges(&self) -> &[CharacteristicKind] {
        &[CharacteristicKind::MprGroupAppend]
    }

    fn provenance(&self) -> EvidenceProvenance {
        EvidenceProvenance::Structural
    }

    fn evaluate(
        &self,
        _grammar: &Grammar,
        profile: &CharacteristicsProfile,
        _plan_node: &PlanNodeKind,
    ) -> PredicateVerdict {
        let observed = profile
            .observations()
            .iter()
            .any(|o| o.kind == CharacteristicKind::MprGroupAppend);
        if observed {
            PredicateVerdict::ConfirmOnly
        } else {
            PredicateVerdict::Admit
        }
    }
}

/// The capability predicate for `MprGroupOverwrite`: the non-narrowing superset baseline
/// `MprGroupAppendNonNarrowingPredicate` verifies for `Append` holds for `Overwrite` too, so an
/// observed `Overwrite` group rests at `PredicateVerdict::ConfirmOnly` and an absent one is
/// vacuously `PredicateVerdict::Admit`.
///
/// # Why this can never be promoted to `Admit`
/// A monotone-accumulation admission-filter argument — the basis for `mpr-group.append-output`'s
/// own eventual `Admit` candidacy — is UNSOUND BY CONSTRUCTION here.
/// `pg_grammar::model::mpr_group::mpr_add_output`'s own doc: a later rule application can retract exactly
/// the feature an earlier one added, so the accumulated set at any derivation point depends on the
/// SEQUENCE, not just the multiset, of prior outputs. An FST filter sees a single transition and
/// cannot reconstruct that history, so it would silently omit history-dependent analyses. Never add
/// an admission filter on this construct's behalf; confirm is the only sound place to enforce it.
///
/// # Node applicability
/// Same "no corresponding `crate::plan::PlanNodeKind`" shape
/// `MprGroupAppendNonNarrowingPredicate`'s own doc describes — `evaluate` ignores `plan_node` and
/// scans observations directly.
///
/// # Provenance
/// `EvidenceProvenance::Structural`: `MprGroupOutput::Overwrite` is directly-inspectable
/// `model.rs` structure (`characterize`'s own `MprGroupOutput::Overwrite` match arm).
pub struct MprGroupOverwritePredicate;

impl CapabilityPredicate for MprGroupOverwritePredicate {
    fn variants(&self) -> &'static [ConstructVariant] {
        &[ConstructVariant::MprOverwrite]
    }

    fn id(&self) -> PredicateId {
        "mpr-group.overwrite-output"
    }

    fn discharges(&self) -> &[CharacteristicKind] {
        &[CharacteristicKind::MprGroupOverwrite]
    }

    fn provenance(&self) -> EvidenceProvenance {
        EvidenceProvenance::Structural
    }

    fn evaluate(
        &self,
        _grammar: &Grammar,
        profile: &CharacteristicsProfile,
        _plan_node: &PlanNodeKind,
    ) -> PredicateVerdict {
        if profile
            .observations()
            .iter()
            .any(|obs| obs.kind == CharacteristicKind::MprGroupOverwrite)
        {
            PredicateVerdict::ConfirmOnly
        } else {
            PredicateVerdict::Admit
        }
    }
}

/// The capability predicate for `Epenthesis`. `CharacteristicKind::Epenthesis`'s own trigger
/// (`RewriteRuleDef::lhs.nodes.is_empty()`, `characterize`'s own comment on model.rs:417's "empty
/// pattern if absent (epenthesis rules)" convention) is, on inspection, ALREADY handled faithfully
/// by mechanisms this crate ships for an unrelated reason — this predicate documents and verifies
/// that fact rather than fixing a narrowing bug, the same "was already at the safe baseline"
/// shape `MprGroupAppendNonNarrowingPredicate`'s own doc describes.
///
/// # The two-sided evidence
/// - **PROPOSE side** (`crate::emit`): `crate::emit::probe_would_refuse` is `true` the instant
///   ANY `PhonRuleDef::Rewrite` rule in the grammar has an empty LHS — EXACTLY
///   `CharacteristicKind::Epenthesis`'s own trigger, checked unconditionally over every rule in
///   `g.prules` regardless of whether the specific rule being asked about fires for any given
///   word (that function's own doc). Whenever this fires, [`crate::emit::structural_candidate_
///   rules`] widens to cover every ordinary `Role::Prefix`/`Role::Suffix`/`Role::Infix` morph rule
///   in the WHOLE grammar (not just ones that themselves drop LHS material,
///   `crate::emit::is_structural_rule`'s own narrower test) — `crate::preexpand`'s ordinary
///   fusion/interdigitation probe cannot represent them correctly either (its own probe,
///   `pg_rules::surface_probe::probe_synthesize`, refuses for every candidate in the affected
///   stratum), so `crate::emit`'s module doc names `crate::emit::build_structural_composites`
///   as "their only remaining path to a phonology-resolved surface." That mechanism resynthesizes
///   every candidate surface via the REAL morphological engine
///   (`pg_rules::morph::synthesize`/`crate::emit::probe_surface`/`Morpher::generate_words`),
///   never a literal-text splice or an FST regex approximation of the empty-LHS rule itself — so
///   it is faithful for whatever epenthesis environment/RHS shape the grammar actually declares,
///   `PatternNode` variety notwithstanding (unlike `RightToLeftRewriteFaithfulReversalPredicate`/
///   `MetathesisFaithfulSwapPredicate`, there is no narrower `crate::replace::pattern_slots`
///   admission floor to check here at all: this construct's own faithful path never asks that
///   question in the first place). This is unconditional on the rule's mere existence — there is
///   no narrower shape within "epenthesis" for propose to fall short on.
/// - **CONFIRM side** (`pg_rules::rewrite`): `syn_epenthesis`/`ana_epenthesis` (the oracle
///   `pg_parse::Morpher` itself calls through its own stratum cascade) were freshly re-investigated
///   for this predicate. `ana_epenthesis`'s own doc comment records that a previously-suspected
///   oracle gap ("Morpher finds no analysis for ANY word of an
///   epenthesis fixture") could NOT be reproduced against the code as it exists today, and
///   `pg-rules/tests/rewrite_gate.rs::epenthesis_natural_class_rhs_round_trips_with_environment`
///   (added alongside that investigation) pins the correct round-trip: an environment-gated,
///   natural-class-RHS epenthesis rule synthesizes the obligatory insertion AND recovers the
///   pre-insertion analysis (the inserted segment marked `Optional`, never deleted) in BOTH
///   `LeftToRight` and `RightToLeft` iteration order.
///
/// # Disposition
/// - **Not observed at all**: vacuously `PredicateVerdict::Admit` — mirrors every other predicate
///   in this file's own convention.
/// - **At least one `Epenthesis` occurrence observed**: `PredicateVerdict::ConfirmOnly`,
///   UNCONDITIONALLY — every observation reaches the SAME verdict, the same "no
///   `something`-vs-something-worse case to discriminate" shape
///   `MprGroupAppendNonNarrowingPredicate`'s own doc describes: `probe_would_refuse`'s trigger
///   IS this characteristic's own trigger (not a narrower sub-condition of it), so there is no
///   in-scope/out-of-scope pattern-shape split the way `RightToLeftRewriteFaithfulReversalPredicate`/
///   `MetathesisFaithfulSwapPredicate`/`QuantifierBoundedExpansionPredicate` each have — this
///   predicate's own containment test
///   (`tests/epenthesis_structural_route_containment.rs`) built a synthetic delanguaged grammar
///   exercising exactly this shape (a root + an ordinary `Role::Suffix` rule + an
///   environment-gated epenthesis rule between them) and found candidates ARE over-proposed
///   (`FomaOutcome::candidates_generated > 0` including the raw, un-inserted-into spelling) while
///   confirm prunes to EXACTLY the oracle's own `pg_parse::Morpher` analysis set — no shape was
///   found where containment fails, so no `Refuse` witness exists to carve out. [`PredicateVerdict::
///   Admit`] (an accumulated no-false-negative admission-filter proof) is a
///   separate, unproven step this predicate does NOT make — it only ever proves the safe baseline
///   ConfigPredicate landing spot every other characteristic in this file rests at absent such a
///   proof.
///
/// # Out of scope (documented, not silently ignored)
/// Like `MetathesisDetail::swap_construction_attempted`'s own disclaimer, this predicate does not
/// model a runtime-resource dimension: `crate::emit::build_structural_composites`'s closure-depth
/// resource envelope and the shared
/// runtime resource limits are calibrated separately and are not structural facts about any one
/// epenthesis rule.
///
/// # Node applicability
/// `CharacteristicKind::Epenthesis`'s own `ModelLocation` is a `PhonRuleDef::Rewrite` rule, which
/// (unlike `CircumfixOutputAction`/`Reduplication`/`Compounding`/`MprGroupAppend`/`MprGroupOverwrite`)
/// DOES get its own ordinary `crate::plan::PlanNodeKind::Leaf`
/// (`FragmentSpec::RewriteRule { rule }`, minted unconditionally for every `PRuleId` — the same
/// leaf `RightToLeftRewriteFaithfulReversalPredicate`/`MetathesisFaithfulSwapPredicate` key off
/// via `rewrite_rule_of`). But THIS predicate's own subject matter is not "is this rule's own
/// leaf faithfully compiled" (unlike those two) — it is the GRAMMAR-WIDE side effect the rule's
/// mere presence has on OTHER rules' own propose route entirely (module doc above), which no single
/// leaf address captures. `evaluate` therefore ignores `plan_node` and scans
/// `CharacteristicsProfile::observations` directly instead, the same "grammar-wide, not
/// node-specific" shape `MprGroupAppendNonNarrowingPredicate`/
/// `MprGroupOverwritePredicate`'s own docs describe, for a different underlying reason
/// (those two truly have no corresponding leaf at all; this one has a leaf whose address is simply
/// irrelevant to the question this predicate asks).
///
/// # Provenance
/// `EvidenceProvenance::Structural`: `probe_would_refuse`'s own check is directly-inspectable
/// `model.rs` structure (no oracle witness needed to derive the verdict itself) — the propose-side
/// recall argument (structural composites resynthesize via the real engine) and the confirm-side
/// correctness argument (the fresh `ana_epenthesis`/`syn_epenthesis` round-trip) were both
/// separately, empirically verified (this predicate's own containment test; `pg-rules/tests/
/// rewrite_gate.rs`), the same "oracle verified the construction, the predicate reads structure"
/// split every other `*Predicate` in this module already draws.
pub struct EpenthesisStructuralRoutePredicate;

impl CapabilityPredicate for EpenthesisStructuralRoutePredicate {
    fn variants(&self) -> &'static [ConstructVariant] {
        &[ConstructVariant::EpenthesisStructural]
    }

    fn id(&self) -> PredicateId {
        "epenthesis.structural-composite-route"
    }

    fn discharges(&self) -> &[CharacteristicKind] {
        &[CharacteristicKind::Epenthesis]
    }

    fn provenance(&self) -> EvidenceProvenance {
        EvidenceProvenance::Structural
    }

    fn evaluate(
        &self,
        _grammar: &Grammar,
        profile: &CharacteristicsProfile,
        _plan_node: &PlanNodeKind,
    ) -> PredicateVerdict {
        let observed = profile
            .observations()
            .iter()
            .any(|o| o.kind == CharacteristicKind::Epenthesis);
        if observed {
            PredicateVerdict::ConfirmOnly
        } else {
            PredicateVerdict::Admit
        }
    }
}
