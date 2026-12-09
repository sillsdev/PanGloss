//! Decides what a compiler strategy may honestly claim to represent for a given grammar.
//!
//! Holds the `CharacteristicsProfile` projection, the `CapabilityPredicate` trait and
//! `PredicateVerdict`, the exhaustive default-deny `characterize`, and the
//! `simultaneous.subrule-overlap` predicate.
//!
//! This gates SELECTION, not COMPILATION: `compose_envelope_for_strategy` decides what
//! `crate::selection` may offer, while `emit`/`gate`/`replace`/`preexpand` compile exactly as
//! they would otherwise. A refusal is reported rather than silently degraded, so an unrepresentable
//! construct never turns into a quietly wrong parse.
//!
//! # The characteristics projection
//! `characterize` walks a `Grammar` and matches **every** variant of **every** frozen
//! `model.rs` enum, with **no catch-all arm** — the discipline that would have caught the
//! `Compounding` silent-recall hole. Adding a new `model.rs`
//! variant to any of those enums breaks THIS file's build until `characterize` (or one of its
//! private per-construct helpers) is updated to give it an explicit `Disposition` — see this
//! module's tests for a from-scratch check of that property against
//! `pg_grammar::model::ReduplicationHint`/`pg_grammar::model::OutputAction`/etc.
//!
//! # The predicate trait + verdict
//! `CapabilityPredicate` is an oracle-verified proof-obligation trait: conservative by
//! construction (`evaluate` may return `PredicateVerdict::Refuse` too eagerly, never
//! `PredicateVerdict::Admit` too eagerly). `PredicateRegistry`/`undischarged_kinds` give the
//! "no silent vacuous pass" coverage check: every
//! `ConfigPredicate` `CharacteristicKind` must be named by at least one registered predicate's
//! `CapabilityPredicate::discharges`.
//!
//! # A worked example
//! `SimultaneousSubruleOverlapPredicate` implements the `simultaneous.subrule-overlap` predicate
//! via the REAL automaton intersection `crate::lower` provides — see that module's own
//! doc for how the intersection runs. Lowering happens inside `evaluate`, on demand, for the
//! subrule pairs that survive the gate early-outs.
//!
//! # `PlanNode` vs. `PlanNodeKind`
//! This module's trait takes `&PlanNodeKind`, not `&PlanNode`: `crate::plan` has no type literally
//! named `PlanNode` — its closed node-kind enum is `crate::plan::PlanNodeKind`, while a node's
//! *identity* is its separately-interned `crate::plan::NodeId`. Flagged here as a deliberate
//! naming divergence, not silently reconciled.
//!
//! # Bottom-up envelope composition + the CHECK-ONLY `CompileDecision`
//! `compose_envelope` runs `characterize` to get the profile, walks
//! `crate::enumerate::enumerate_default`'s reified `crate::plan::Plan` bottom-up (a node's
//! verdict is the meet of its children's verdicts and its own node-level predicate), and folds in
//! every observed non-`Proven` characteristic that has no plan-node-addressable predicate at all.
//! `meet` makes the lattice explicit (`Refuse` dominates `ConfirmOnly` dominates `Admit`);
//! `CompileDecision` widens `PredicateVerdict`'s single-diagnostic `Refuse` into a deduplicated
//! `Vec` so a caller sees every refusing construct in one pass. `compose_envelope` only computes
//! a decision — nothing here blocks or alters a compile path on it, and no interaction predicate
//! for `Union`/`Compose` nodes (via parallel-independence) exists in `default_registry`, so such
//! a node's "own predicate verdicts" are simply empty; see `compose_envelope`'s own doc for the
//! per-construct plan-node-mapping judgment calls.

use std::collections::{HashMap, HashSet};

use pg_grammar::model::{
    AffixAllomorphDef, AllomorphId, Dir, Grammar, MRuleId, MorphRuleDef, MorphRuleOrder,
    MprGroupMatchType, MprGroupOutput, NatClassId, NaturalClassKind, OutputAction, PRuleId,
    PartRef, PhonRuleDef, ReduplicationHint, RewriteMode, StratumId,
};
use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::enumerate::EmissionStrategy;
use crate::grammar_semantics::GrammarSemantics;
use crate::plan::{FragmentSpec, NodeId, Plan, PlanNodeKind};
pub use crate::simultaneous_admission::SubruleGateInfo;
use crate::strategy_coverage::ALL_STRATEGIES;

mod variants;
pub use variants::{observed_variants, ConstructVariant, VariantDisposition};

pub mod characterizer;
pub mod construct_predicates;
pub mod envelope;
mod wire_names;

use self::construct_predicates::{
    CircumfixStructuralCompositePredicate, CompoundingRecursionSafePredicate,
    EpenthesisStructuralRoutePredicate, MprGroupAppendNonNarrowingPredicate,
    MprGroupOverwritePredicate, MultiTableFaithfulThreadingPredicate,
    ReduplicationPeelSupportedPredicate, UnorderedOrderingUnionPredicate,
};

// ---- Disposition + CharacteristicKind + the profile types ----

/// A characteristic's capability disposition. Ordered here from "most trusted" to
/// "least" purely for reading convenience — no code relies on `Disposition`'s ordinal value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Disposition {
    /// Proven faithful; no predicate needed, admission-filtering allowed unconditionally.
    Proven,
    /// Compiles conditionally: `ConfirmOnly` unless/until a registered predicate proves `Admit`
    /// for the specific configuration observed.
    ConfigPredicate,
    /// Recall-preserving only if the proposer proposes the superset (no proven no-false-negative
    /// admission filter) — a first-class, non-failure verdict.
    ConfirmOnly,
}

/// The closed set of observed grammar characteristics, one variant per characteristic family.
/// Deliberately **not** one variant per individual `model.rs` enum *variant* in every case —
/// where several variants of one enum collapse into a single named characteristic (e.g.
/// `OutputAction`'s four variants all feed "output-action kind"), this enum mirrors that
/// collapse; `characterize`'s per-variant `match` arms still stay individually written (no
/// catch-all), so the exhaustiveness discipline holds at the `model.rs` level even where several
/// arms produce the same `CharacteristicKind`.
/// `Ord` is additive and carries no behavior: it is derived declaration order (the same order
/// `CharacteristicKind::ALL` lists), so a `BTreeSet<CharacteristicKind>` -- which is what
/// `crate::backend_mechanism::MechanismNode::construct_requirements` is -- iterates
/// deterministically. Nothing in the capability gate itself reads it.
///
/// Serde is hand-written over stable snake_case wire names, preserving the coverage-ledger format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum CharacteristicKind {
    /// `MorphRuleDef::AffixProcess` (model.rs:543).
    Affixation,
    /// `MorphRuleDef::Realizational` (model.rs:546).
    RealizationalMorphology,
    /// `MorphRuleDef::Compounding` (model.rs:544).
    Compounding,
    /// `MorphRuleOrder::Linear` (model.rs:1058).
    OrderedMorphRuleApplication,
    /// `MorphRuleOrder::Unordered` (model.rs:1059).
    UnorderedMorphRuleApplication,
    /// `MprGroupOutput::Append` (model.rs:833).
    MprGroupAppend,
    /// `MprGroupOutput::Overwrite` (model.rs:832).
    MprGroupOverwrite,
    /// `RewriteMode::Iterative` (model.rs:386).
    IterativeRewrite,
    /// `RewriteMode::Simultaneous` (model.rs:387). Discharged by
    /// `SimultaneousSubruleOverlapPredicate`.
    SimultaneousRewrite,
    /// `Dir::LeftToRight` (model.rs:392).
    LeftToRightRewrite,
    /// `Dir::RightToLeft` (model.rs:393).
    RightToLeftRewrite,
    /// `PhonRuleDef::Metathesis` (model.rs:405).
    Metathesis,
    /// A `RewriteRuleDef` whose `lhs` pattern is empty (model.rs:417's own doc: "empty pattern if
    /// absent (epenthesis rules)") — an insertion-only rule.
    Epenthesis,
    /// A `RewriteSubruleDef` declaring a nontrivial `required_pos`/`required_mpr`/`excluded_mpr`
    /// (model.rs:423-427) — drives `gate.rs`'s partition, already Proven by that mechanism.
    SubruleGating,
    /// A "circumfix-shaped" `AffixAllomorphDef`: a multi-part LHS where the RHS's
    /// `OutputAction`s (model.rs:687) never `Copy` at least one LHS part — i.e. real subtracted/
    /// discontinuous material. NOT raised for every `OutputAction` occurrence (see
    /// `allomorph_drops_lhs_material`'s doc for why that would be unsound-by-over-triggering).
    CircumfixOutputAction,
    /// An `AffixAllomorphDef` whose RHS truly reduplicates: some `Input` part is echoed by
    /// `Copy`/`Modify` actions >= 2 times (model.rs:679's `ReduplicationHint`). NOT raised for
    /// every allomorph carrying a `ReduplicationHint` value (see `rhs_has_true_reduplication`'s
    /// doc — `Implicit` is the DTD default for every non-reduplicating affix too). Discharged by
    /// `ReduplicationPeelSupportedPredicate`: statically proven prefix-copy, suffix-copy, and
    /// one-separator layouts are peeled; every other true-reduplication shape uses structural
    /// synthesis instead.
    Reduplication,
    /// A `MorphemeCoOccurrenceRuleDef`/`AllomorphCoOccurrenceRuleDef` occurrence (model.rs:508's
    /// `CoOccurrenceAdjacency`, each variant folded into this one characteristic).
    CoOccurrenceConstraint,
    /// A `NaturalClassKind` variant (model.rs:361) — representational only, no capability
    /// implication either way; still matched exhaustively for the discipline.
    NaturalClassDefinition,
    /// `Grammar::char_tables.len() > 1` (model.rs:1100): more than one
    /// `CharacterDefinitionTable`, each stratum's own `StratumDef::table` (model.rs:1066)
    /// potentially disagreeing about what a raw segment index means. NOT one variant of an
    /// existing enum — a grammar-level configuration fact, discharged by
    /// `MultiTableFaithfulThreadingPredicate`. See that predicate's own doc for the
    /// admit/confirm-only/refuse split.
    MultiTable,
    /// A root allomorph entered on a non-final stratum whose bundles the final table spells
    /// differently than its own text does, before any rule runs
    /// (`crate::emit::allomorph_text::cross_table_respelling`, the emitter's own computation): a segment is its
    /// feature bundle and a table only spells it for one stratum, so the root surfaces spelled by
    /// whichever final-table segment carries the same bundle (hc.dll
    /// `CharacterDefinitionTable.GetMatchingStrReps`). Distinct from `MultiTable`, which every
    /// two-table grammar raises, and from a shared representation, where both tables spell the
    /// root alike and only a later rule can change it.
    CrossTableRespelling,
    /// A `PatternNode::Quantifier` (`<OptionalSegmentSequence min max>`) occurrence anywhere in a
    /// `RewriteRuleDef`'s own LHS, or any of its subrules' RHS/left-env/right-env patterns. NOT
    /// one variant of `RewriteMode`/`Dir` (those already have their own characteristics) — a
    /// grammar-level structural fact about WHICH pattern nodes a rule's own patterns use,
    /// discharged by `QuantifierBoundedExpansionPredicate`. See that predicate's own doc for the
    /// compile-attempted split (bounded and unbounded both compile now; `all_bounded` is
    /// informational only, see `QuantifierPatternDetail`'s own doc).
    QuantifierPattern,
    /// `RootAllomorphDef::stem_name` (model.rs:798, `Option<StemNameId>`; `StemNameDef` at
    /// model.rs:816): a root allomorph restricted to a `<StemName>` region, checked only by
    /// `pg_rules::validity`'s `stem_name_gate_reason`/`stem_name_required_match` (C#
    /// `StemName.IsRequiredMatch`/`IsExcludedMatch`) at confirm time against the word's
    /// accumulated syntactic FS. Not represented by any `CharacteristicKind` until this one was
    /// added — a taxonomy gap one level more basic than an unbuilt filter (the compiler's
    /// construct ledger did not even record that stem names exist). `crate::emit` has no
    /// stem-name-aware admission filter anywhere (grep confirms zero references outside
    /// `precision.rs`'s own `ConstraintFamily::StemName` "Not populated" note); every
    /// stem-restricted root allomorph is proposed unconditionally, discharged only by confirm —
    /// hence `ConfirmOnly`, never anything stronger, until a real predicate is built.
    StemName,
    /// The disjunctive-allomorph re-check (`pg_rules::validity::allomorphs_valid_impl`,
    /// `free_fluctuates`/`disjunctive_candidates`/`root_constraints_equal`; C#
    /// `Allomorph.cs:127-152`): engaged whenever a `LexEntryDef` (model.rs:768) carries more than
    /// one `RootAllomorphDef` (model.rs:777, `allomorphs: Vec<RootAllomorphDef>`) — confirm then
    /// enforces "first-listed matching allomorph wins" for any two allomorphs whose own
    /// `environments`/`is_bound` (model.rs:791-792) do NOT compare equal (`root_constraints_equal`;
    /// when they DO compare equal, the allomorphs "free-fluctuate" and either is accepted). Not a
    /// distinct `model.rs` enum variant — a derived cross-allomorph relation, so, like `StemName`,
    /// missing from this ledger until now. `crate::emit` builds no ordering/preference machinery
    /// for this at all (every allomorph of a multi-allomorph entry is proposed uniformly, in every
    /// position); the emitter's own bare-root discharge (`RootRec::never_valid_bare`) deliberately
    /// restricts itself to the entry-has-exactly-one-allomorph case specifically to avoid needing
    /// to reason about this mechanism at all — so this characteristic remains wholly
    /// `ConfirmOnly`, undischarged by anything this crate compiles.
    FreeFluctuation,
    /// A `Modify`-only allomorph: the input is mutated in place rather than affixed to (ablaut,
    /// mutation, simulfix). Distinct from `CircumfixOutputAction`, which cannot fire here at all --
    /// its `allomorph_drops_lhs_material` trigger returns early on a single-part input, and a
    /// single-part input is exactly the ablaut shape.
    ProcessMorphology,
}

impl CharacteristicKind {
    /// Every `CharacteristicKind` variant — hand-maintained (Rust has no enum reflection), so
    /// adding a variant above and forgetting to add it here is a real gap `undischarged_kinds`
    /// cannot see. `crate::capability::tests::all_kinds_have_a_default_disposition` is the
    /// closest available backstop (it re-derives disposition via `Self::default_disposition`,
    /// which itself IS exhaustively matched — a variant missing from `ALL` would simply never be
    /// checked, not panic, so this is a documented gap, not a proven-closed one).
    pub const ALL: &'static [CharacteristicKind] = &[
        CharacteristicKind::Affixation,
        CharacteristicKind::RealizationalMorphology,
        CharacteristicKind::Compounding,
        CharacteristicKind::OrderedMorphRuleApplication,
        CharacteristicKind::UnorderedMorphRuleApplication,
        CharacteristicKind::MprGroupAppend,
        CharacteristicKind::MprGroupOverwrite,
        CharacteristicKind::IterativeRewrite,
        CharacteristicKind::SimultaneousRewrite,
        CharacteristicKind::LeftToRightRewrite,
        CharacteristicKind::RightToLeftRewrite,
        CharacteristicKind::Metathesis,
        CharacteristicKind::Epenthesis,
        CharacteristicKind::SubruleGating,
        CharacteristicKind::CircumfixOutputAction,
        CharacteristicKind::Reduplication,
        CharacteristicKind::CoOccurrenceConstraint,
        CharacteristicKind::NaturalClassDefinition,
        CharacteristicKind::MultiTable,
        CharacteristicKind::CrossTableRespelling,
        CharacteristicKind::QuantifierPattern,
        CharacteristicKind::StemName,
        CharacteristicKind::FreeFluctuation,
        CharacteristicKind::ProcessMorphology,
    ];

    /// The characteristic's disposition BEFORE any predicate runs. Exhaustively matched (no
    /// catch-all) — adding a `CharacteristicKind` variant breaks this build too, same discipline
    /// as `characterize`'s own `model.rs` matches.
    pub fn default_disposition(self) -> Disposition {
        match self {
            CharacteristicKind::Affixation => Disposition::Proven,
            // Grammar-global, so it stays ConfirmOnly regardless of any one strategy's structural refusal; the two answer different questions and both hold at once.
            CharacteristicKind::RealizationalMorphology => Disposition::ConfirmOnly,
            // Faithful, depth-budgeted proposal exists but no admission-filter proof; see `CompoundingRecursionSafePredicate`'s own doc.
            CharacteristicKind::Compounding => Disposition::ConfigPredicate,
            CharacteristicKind::OrderedMorphRuleApplication => Disposition::Proven,
            // Already an ordering-union proposal but unproven; see `UnorderedOrderingUnionPredicate`'s own doc.
            CharacteristicKind::UnorderedMorphRuleApplication => Disposition::ConfigPredicate,
            CharacteristicKind::MprGroupAppend => Disposition::ConfirmOnly,
            CharacteristicKind::MprGroupOverwrite => Disposition::ConfigPredicate,
            CharacteristicKind::IterativeRewrite => Disposition::Proven,
            // The one shipping backend replays real synthesis for rewrite rules, so no predicate gates it; confirm prunes. The cascade-composing backends' predicates for this kind were removed with them.
            CharacteristicKind::SimultaneousRewrite => Disposition::ConfirmOnly,
            CharacteristicKind::LeftToRightRewrite => Disposition::Proven,
            // Replayed by real synthesis in the shipping backend; no admission-filter proof.
            CharacteristicKind::RightToLeftRewrite => Disposition::ConfirmOnly,
            // Replayed by real synthesis in the shipping backend; no admission-filter proof.
            CharacteristicKind::Metathesis => Disposition::ConfirmOnly,
            CharacteristicKind::Epenthesis => Disposition::ConfigPredicate,
            CharacteristicKind::SubruleGating => Disposition::Proven,
            CharacteristicKind::CircumfixOutputAction => Disposition::ConfigPredicate,
            // Faithfully proposed by either the shared peeler or structural synthesis, but unproven; see `ReduplicationPeelSupportedPredicate`.
            CharacteristicKind::Reduplication => Disposition::ConfigPredicate,
            CharacteristicKind::CoOccurrenceConstraint => Disposition::ConfirmOnly,
            CharacteristicKind::NaturalClassDefinition => Disposition::Proven,
            // Threads each rule's own owning table faithfully but unproven; see `MultiTableFaithfulThreadingPredicate`'s own doc.
            CharacteristicKind::MultiTable => Disposition::ConfigPredicate,
            // The mainline proposes the respelled surface as one more variant and confirm keeps or prunes it; no admission-filter proof exists.
            CharacteristicKind::CrossTableRespelling => Disposition::ConfirmOnly,
            // Replayed by real synthesis in the shipping backend; no admission-filter proof.
            CharacteristicKind::QuantifierPattern => Disposition::ConfirmOnly,
            // `crate::emit` has no stem-name-aware admission filter; `pg_rules::validity::stem_name_gate_reason` discharges it only at confirm time.
            CharacteristicKind::StemName => Disposition::ConfirmOnly,
            // Same shape: `crate::emit` proposes every allomorph uniformly; confirm enforces "first-listed wins".
            CharacteristicKind::FreeFluctuation => Disposition::ConfirmOnly,
            // Correct via replayed real synthesis, unproven as an admission filter; cost is health's.
            CharacteristicKind::ProcessMorphology => Disposition::ConfirmOnly,
        }
    }
}

/// Which `model.rs` construct occurrence induced a `CharacteristicObservation` — each
/// observation is tagged with the model location(s) that induced it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelLocation {
    MorphRule(MRuleId),
    /// One allomorph of an `AffixProcess`/`Realizational` rule (`MorphRuleDef::affix_allomorphs`).
    AffixAllomorph {
        rule: MRuleId,
        allomorph_index: usize,
    },
    Stratum(StratumId),
    /// Index into `Grammar::mpr_groups`.
    MprGroup(usize),
    PhonRule(PRuleId),
    RewriteSubrule {
        rule: PRuleId,
        subrule_index: usize,
    },
    NaturalClass(NatClassId),
    /// Index into `Grammar::morphemes` whose `co_occurrence` list this observation came from.
    MorphemeCoOccurrence(usize),
    AllomorphCoOccurrence(AllomorphId),
    /// A `RootAllomorphDef` (`pg_grammar::model::LexEntryDef::allomorphs`) whose own fields
    /// induced the observation directly -- `StemName` (its `stem_name` is `Some`),
    /// `FreeFluctuation` (it compares `root_constraints_equal` to a sibling allomorph of the same
    /// entry), or `CrossTableRespelling` (the final table spells it differently than its own).
    /// Distinct from `AllomorphCoOccurrence`: that variant is keyed by a co-occurrence
    /// *rule* attached to the allomorph, not a property of the allomorph itself.
    RootAllomorph(AllomorphId),
}

/// `ObservationDetail::SimultaneousRewrite`'s payload: one rule's full subrule-gate table.
#[derive(Debug, Clone)]
pub struct SimultaneousRewriteDetail {
    pub rule: PRuleId,
    pub subrules: Vec<SubruleGateInfo>,
}

/// `ObservationDetail::MultiTable`'s payload: the structural fact
/// `MultiTableFaithfulThreadingPredicate` needs, computed once here rather than re-derived at
/// `evaluate` time: this profile is a self-contained projection of grammar FACTS
/// (`CONTEXT.md`, Lowering — a lowered span is an artifact and does not belong here).
#[derive(Debug, Clone)]
pub struct MultiTableDetail {
    /// `g.char_tables.len()`.
    pub table_count: usize,
    /// `true` iff NO two distinct tables share a normalized representation (spelling) — the
    /// structural condition `MultiTableFaithfulThreadingPredicate`'s own doc explains: per-rule
    /// table-correct resolution (this change's `pg_foma::replace::owning_table` fix) is faithful
    /// with no residual cross-table token-collision risk exactly when every table's own character
    /// inventory is disjoint from every other's.
    pub representations_pairwise_disjoint: bool,
    /// The first shared representation found (any two tables, document order), if
    /// `representations_pairwise_disjoint` is `false` — a concrete witness for the diagnostic,
    /// never just "some tables overlap somewhere".
    pub shared_representation_witness: Option<String>,
}

/// `ObservationDetail::RightToLeftRewrite`'s payload: whether
/// `crate::replace::compile_rtl_branch_net`'s reversal construction can even be
/// ATTEMPTED for this specific `Dir::RightToLeft` rule — computed once here, a grammar fact in a
/// self-contained projection, by re-running the SAME structural
/// pattern-shape check `crate::replace::compile_rewrite_rule_subset` itself gates on: every
/// LHS/RHS/environment pattern must avoid a malformed `Quantifier`
/// (non-inverted and non-empty, alpha-free in its own children; a genuinely UNBOUNDED quantifier,
/// `max=-1`, is no longer by itself
/// disqualifying), and `Segments`/`Anchor` no longer disqualify EITHER, provided any `Segments`
/// node shares the rule's own owning table (`crate::lower::PatternLowerScope::RewriteRuleCompile`'s
/// own doc has the full, current exclusion list) — via `crate::replace::pattern_slots`/
/// `crate::replace::owning_table` directly, WITHOUT compiling any foma automaton (cheap, purely
/// structural, no `FomaOptions`/`SegAlphabet` needed). `Simultaneous` mode is handled by its own
/// `CharacteristicKind::SimultaneousRewrite` observation, whose own admitted set this detail
/// computation leaves untouched, so this
/// detail is only ever computed for `Dir::RightToLeft` rules (`characterize`'s
/// own `Dir::RightToLeft` arm) — a rule that is BOTH `Simultaneous` and `RightToLeft` gets both
/// observations, and `RightToLeftRewriteFaithfulReversalPredicate`'s own verdict is irrelevant
/// there since `SimultaneousRewrite`'s own predicate verdict already dominates under `meet`.
#[derive(Debug, Clone, Copy)]
pub struct RightToLeftRewriteDetail {
    pub rule: PRuleId,
    /// `true` iff every LHS/RHS/environment pattern in this rule's subrules is a shape
    /// `crate::replace::pattern_slots` accepts under `PatternLowerScope::RewriteRuleCompile` (no
    /// malformed `Quantifier`, no cross-table `Segments` -- see this
    /// struct's own top doc for exactly which shapes that excludes) AND the rule resolves to a real
    /// owning `pg_grammar::chardef::CharDefTable` — i.e. exactly the construct-shape floor
    /// `compile_rewrite_rule_subset` itself requires before it ever calls [`fsm_reverse`
    /// ](foma::reverse::fsm_reverse). `false` means the rule is STILL honestly skipped
    /// (`None`) by the real compiler, same as any other unsupported pattern construct.
    pub reversal_construction_attempted: bool,
    /// The SPECIFIC reason `reversal_construction_attempted` is `false`, if it IS `false` and the
    /// reason is a pattern-shape one — `None` when `reversal_construction_attempted` is `true`
    /// (nothing to diagnose), or when the rule has no resolvable owning table at all (a
    /// non-pattern-shape reason `crate::lower::UnsupportedPatternNode` has no variant for).
    /// Names the specific shape rather than a generic "unsupported pattern" —
    /// `RightToLeftRewriteFaithfulReversalPredicate::evaluate` reads this to build a precise
    /// `Refuse` witness instead of a laundry-list "could be any of these" message.
    pub unsupported_reason: Option<crate::lower::UnsupportedPatternNode>,
}

/// `ObservationDetail::QuantifierPattern`'s payload: the two independent facts
/// `QuantifierBoundedExpansionPredicate` needs about a rule observed to use
/// `PatternNode::Quantifier` somewhere in its own LHS/RHS/environment patterns.
/// `ObservationDetail::Metathesis`'s payload: the
/// one structural fact `MetathesisFaithfulSwapPredicate` needs about a `PhonRuleDef::Metathesis`
/// rule, computed once here as a grammar fact in a self-contained projection rather than
/// re-derived at `evaluate` time.
#[derive(Debug, Clone, Copy)]
pub struct MetathesisDetail {
    pub rule: PRuleId,
    /// `true` iff `crate::replace::compile_metathesis_rule`'s own structural admission floor is
    /// met: a resolvable owning table (`crate::replace::owning_table_for_metathesis`),
    /// `left_switch != right_switch` both in bounds, and the WHOLE pattern is a shape
    /// `crate::replace::pattern_slots` accepts with no `crate::replace::Slot::Alpha`/
    /// `crate::replace::Slot::Repeat` occurrence anywhere.
    ///
    /// **Dir-agnostic**: this field no longer gates on
    /// `Dir::LeftToRight` at all -- `crate::replace::compile_metathesis_rule` now compiles
    /// `Dir::RightToLeft` too, via the SAME mirror-and-reverse construction
    /// `compile_rtl_branch_net` already uses for RTL rewrite rules (that function's own module
    /// doc, "`Dir::RightToLeft`" section), so the structural admission floor is identical for
    /// either direction -- mirrors `RightToLeftRewriteDetail::reversal_construction_attempted`'s
    /// own already-Dir-agnostic convention (that field characterizes pattern-shape support
    /// independent of `rule.dir` too).
    ///
    /// A `Slot::Alpha` occurrence is genuinely STRUCTURALLY IMPOSSIBLE for a `<MetathesisRule>`
    /// (not merely unattested): `pg_grammar::load::load_metathesis_rule` resolves every pattern
    /// node against an EMPTY `VarTable::default()` (no `<Variables>` scope exists for a
    /// `<MetathesisRule>` at all), so any `<AlphaVariable>` inside one errors the WHOLE grammar
    /// load before a `Slot::Alpha` could ever be produced -- see `crate::replace::
    /// compile_metathesis_rule`'s own module doc for the full citation. A `Slot::Repeat`
    /// occurrence, by contrast, IS structurally reachable (`OptionalSegmentSequence` is DTD-legal
    /// inside a `<MetathesisRule>`'s own `<PhoneticSequence>`, just never attested in any fixture
    /// this crate has authored) -- refused regardless of `Dir` by `crate::replace`'s own
    /// `slot_candidates`, so this stays an honest, reachable (not vacuous) scope line for either
    /// direction.
    pub swap_construction_attempted: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct QuantifierPatternDetail {
    pub rule: PRuleId,
    /// `true` iff EVERY `Quantifier` occurrence anywhere in this rule's patterns (LHS, every
    /// subrule's RHS/left-env/right-env, at ANY nesting depth) has a concrete `max` bound
    /// (`rule_has_unbounded_quantifier`'s own negation) — `false` means at least one is genuinely
    /// unbounded (`max == None`, the DTD's `max="-1"` Kleene sentinel).
    ///
    /// **Informational only**:
    /// `QuantifierBoundedExpansionPredicate` no longer branches on this field at all (a genuinely
    /// unbounded quantifier compiles via the SAME `crate::replace::Slot::Repeat` construction a
    /// bounded one does, `compile_attempted` below is the only fact that matters for disposition
    /// now) — `all_bounded` is retained purely as structural evidence for OTHER consumers,
    /// specifically `crate::characterization`'s own per-rule cost-uncertainty health finding (an unbounded
    /// quantifier's own FST-compile cost is not characterization-boundable ahead of time, a `LargeMultiplier`-level
    /// observation independent of whether the grammar's capability gate admits the rule).
    pub all_bounded: bool,
    /// `true` iff `rtl_reversal_construction_attempted` accepts this rule's WHOLE pattern shape
    /// (every LHS/RHS/environment pattern is `crate::replace::pattern_slots`-acceptable and the
    /// rule resolves to a real owning table) — reused verbatim from the RTL predicate's own
    /// structural probe (that function's own doc: it is Dir-agnostic, a generic "is this rule's
    /// pattern shape compilable at all" check), not re-derived, since it is EXACTLY the question
    /// this detail also needs: even a rule whose every quantifier is individually bounded can still
    /// be blocked from compiling by some OTHER unsupported construct in the SAME rule (an ambiguous
    /// disagree-polarity alpha var, a malformed `Quantifier` elsewhere in its patterns, or an
    /// unresolvable owning table) — `false` in that case, so the predicate never claims more than the real compiler
    /// actually attempts.
    pub compile_attempted: bool,
}

/// `ObservationDetail::CircumfixOutputAction`'s payload: the one structural fact
/// `CircumfixStructuralCompositePredicate` needs about an `AffixAllomorphDef` whose RHS drops
/// real LHS material (`allomorph_drops_lhs_material`'s own trigger — circumfix wrapping, a
/// null-role subtractive input, or any other "real subtracted/discontinuous material" shape that
/// function's own doc names), computed once here as a grammar fact in a self-contained
/// projection rather than re-derived at `evaluate` time.
#[derive(Debug, Clone, Copy)]
pub struct CircumfixOutputActionDetail {
    pub rule: MRuleId,
    pub allomorph_index: usize,
    /// `true` iff `crate::emit::is_structural_rule` routes THIS observation's owning rule through
    /// `crate::emit`'s `build_structural_composites` — the mechanism that resynthesizes every
    /// candidate surface via the REAL morphological engine (`pg_rules::morph::synthesize`) rather
    /// than splicing literal `InsertSegments` text, and so is faithful (never a silent wrong
    /// compile) for whatever shape a rule routed there actually has, `OutputAction` variant
    /// notwithstanding. `is_structural_rule` is per-RULE: it admits a rule whenever ANY
    /// of its allomorphs classifies `Role::CircumfixPrefix` (not only allomorph 0 — `rule_role`'s
    /// own first-allomorph contract is unchanged and unrelated; `is_structural_rule` asks its own
    /// allomorph-wise question via a dedicated helper), so a rule with a mix of plain and
    /// circumfix-shaped allomorphs is admitted as soon as ONE allomorph qualifies. Every allomorph of
    /// a covered rule still shares this same `true`/`false` value (computed once per allomorph
    /// anyway, not memoized across allomorphs of the same rule, to keep this detail self-contained
    /// per observation, mirroring `MetathesisDetail`/`RightToLeftRewriteDetail`'s own "cheap,
    /// recompute don't share" convention) — because `build_structural_composites` synthesizes the
    /// WHOLE rule's surface via `pg_rules::morph::synthesize`, which does not special-case by
    /// allomorph, once the rule is admitted every allomorph rides along.
    ///
    /// `false` means NO allomorph of this rule is `CircumfixPrefix`, none carries an
    /// `OutputAction::Modify`/`InsertContext`, and allomorph 0's role (per
    /// `crate::emit::classify_affix`) is `Role::Reduplication`/`Role::CircumfixSuffix` — since
    /// census C4, `None`/`Prefix`/`Suffix`/`Infix` all route through `is_structural_rule`'s
    /// drop-aware arm, and that arm scans EVERY allomorph of the rule
    /// (`.any(rhs_drops_lhs_material)`, not only allomorph 0), so it is covered whenever THIS
    /// observation's own dropping allomorph exists, regardless of which of those four roles
    /// allomorph 0 itself carries. E.g. a rule whose primary shape is genuine reduplication
    /// (`crate::peel::ReduplicationPeeler`'s own job) with a distinct dropping allomorph elsewhere.
    /// `Role::Process` is NOT such a case: `is_structural_rule` admits it unconditionally, because
    /// the structural composite replays `pg_rules::morph::synthesize` rather than emitting literal
    /// text. The real compiler already honestly skips a `false` allomorph everywhere (never silently
    /// mis-compiled): `crate::emit::emit_rule_allomorphs`'s own role/zone check reports it
    /// `uncovered`, and it never reaches `build_structural_composites` either.
    pub structural_composite_attempted: bool,
}

/// `ObservationDetail::Reduplication`'s payload: the actual proposal-route facts for an
/// `AffixAllomorphDef` whose RHS truly reduplicates. The informational rule-kind bit preserves the
/// original model distinction, while the two dispositive route bits are read from the same shared
/// predicates used by the runtime peeler and structural emitter.
#[derive(Debug, Clone, Copy)]
pub struct ReduplicationDetail {
    pub rule: MRuleId,
    pub allomorph_index: usize,
    /// `true` iff `rule`'s owning `MorphRuleDef` is `MorphRuleDef::AffixProcess` — the only rule
    /// kind `crate::peel::ReduplicationPeeler` ever peels. `false` means this true-reduplicating
    /// allomorph belongs to a `MorphRuleDef::Realizational` rule: the peeler will never propose it
    /// (a documented, intentional C#-faithful non-support, not a bug to fix — see this struct's
    /// own doc and `crate::peel::is_reduplication_rule`'s doc for the citation).
    pub peel_eligible_rule_kind: bool,
    /// `true` iff the runtime peeler actually owns the whole rule. This is stricter than the XML
    /// rule-kind check: one structurally routed reduplicating alternative makes the peeler
    /// relinquish every alternative in that mixed rule.
    pub peel_attempted: bool,
    /// `true` iff structural synthesis owns the whole rule and replays the full morphology engine.
    pub structural_composite_attempted: bool,
}

/// `ObservationDetail::Compounding`'s payload: the one structural fact
/// `CompoundingRecursionSafePredicate` needs about a
/// `MorphRuleDef::Compounding` occurrence — whether `compounding_recursive` (this module's own
/// grammar-rule-graph reachability pass — a kind of predicate input beyond the per-rule/per-subrule
/// checks other predicates in this file use) proved this
/// specific rule's head/non-head stem search can be reached by another `Compounding` application's
/// own output.
#[derive(Debug, Clone, Copy)]
pub struct CompoundingDetail {
    pub rule: MRuleId,
    /// `true` iff `rule` is `compounding.recursive` — self-feeding (`rule.max_apps() > 1`) or
    /// reachable from a
    /// DISTINCT `Compounding` rule sharing or preceding its stratum (`compounding_recursive`'s own
    /// doc for the exact, deliberately conservative reachability test). `false` means
    /// `compounding.non-recursive` — the license-gated propose shape (`crate::emit::
    /// compound_license`) applies and `CompoundingRecursionSafePredicate` returns `ConfirmOnly`.
    pub recursive: bool,
    /// Turning a boolean into a bound: `compounding_max_depth`'s own finite upper bound on the
    /// number of STEMS (lexical roots) any single compounding derivation chain ending in an
    /// application of `rule` could combine. `2` is the ordinary head+non-head shape `compounding.
    /// non-recursive` already covers faithfully; `recursive == (max_depth > 2)` always holds (see
    /// `compounding_max_depth`'s own doc for the equivalence argument) — this field is strictly
    /// MORE informative than `recursive`, never in tension with it. See `compounding_max_depth`'s
    /// own doc for the bound's derivation and for why it is ALWAYS finite for this construct (no
    /// "genuinely unboundable" shape exists, unlike `CharacteristicKind::QuantifierPattern`'s real
    /// `max == -1` Kleene case).
    pub max_depth: usize,
}

/// `ObservationDetail::UnorderedStratum`'s payload: the one cardinality fact
/// `UnorderedOrderingUnionPredicate` needs about a `StratumDef` declaring
/// `MorphRuleOrder::Unordered` — its own loose-rule count, computed in
/// `crate::unordered::stratum_metrics` rather than re-derived here.
#[derive(Debug, Clone, Copy)]
pub struct UnorderedStratumDetail {
    pub stratum: StratumId,
    /// This stratum's own `sd.mrules.len()` — the quantity `crate::emit::build_deriv_chain`'s own
    /// `depth` for a role zone equals (that function's own doc), and so the quantity whose growth
    /// predicts this construction's compiled-network cost (`crate::unordered`'s own module doc,
    /// "Big-O").
    pub rule_count: usize,
}

/// `ObservationDetail::CrossTableRespelling`'s payload: one inner-stratum root and the two spellings it has, its own and the final table's.
#[derive(Debug, Clone)]
pub struct CrossTableRespellingDetail {
    pub allomorph: AllomorphId,
    pub own_spelling: String,
    pub surface_spelling: String,
}

/// Extra structured data an observation needs beyond `kind`/`disposition`/`location`, for the
/// characteristics that a predicate must inspect at finer grain than "did this occur at all".
/// Most characteristics carry `None` — [`CharacteristicKind::
/// SimultaneousRewrite`] needs `Self::SimultaneousRewrite`,
/// `CharacteristicKind::MultiTable` needs `Self::MultiTable`,
/// `CharacteristicKind::RightToLeftRewrite` needs
/// `Self::RightToLeftRewrite`,
/// `CharacteristicKind::CircumfixOutputAction` needs `Self::CircumfixOutputAction`,
/// and `CharacteristicKind::Reduplication` needs
/// `Self::Reduplication`.
#[derive(Debug, Clone)]
pub enum ObservationDetail {
    None,
    SimultaneousRewrite(SimultaneousRewriteDetail),
    MultiTable(MultiTableDetail),
    CrossTableRespelling(CrossTableRespellingDetail),
    RightToLeftRewrite(RightToLeftRewriteDetail),
    QuantifierPattern(QuantifierPatternDetail),
    Metathesis(MetathesisDetail),
    CircumfixOutputAction(CircumfixOutputActionDetail),
    Reduplication(ReduplicationDetail),
    Compounding(CompoundingDetail),
    UnorderedStratum(UnorderedStratumDetail),
}

/// One occurrence of a characteristic in a `CharacteristicsProfile`.
#[derive(Debug, Clone)]
pub struct CharacteristicObservation {
    pub kind: CharacteristicKind,
    pub disposition: Disposition,
    pub location: ModelLocation,
    pub detail: ObservationDetail,
}

impl CharacteristicObservation {
    /// `disposition` is always derived from `kind`, enforced structurally rather than by convention at each call site.
    fn new(kind: CharacteristicKind, location: ModelLocation, detail: ObservationDetail) -> Self {
        CharacteristicObservation {
            disposition: kind.default_disposition(),
            kind,
            location,
            detail,
        }
    }
}

/// Cheap grammar-scale facts fed to cost/planning, not the correctness gate itself.
#[derive(Debug, Clone, Copy, Default)]
pub struct GrammarCardinality {
    pub entry_count: usize,
    pub morpheme_count: usize,
    pub mrule_count: usize,
    pub prule_count: usize,
    pub stratum_count: usize,
    /// Max reachable derivation chain depth (e.g. the Aweti 24-level chain), left `None` rather
    /// than guessed when not cheaply computable: computing it for real needs the morphotactic
    /// reachability automaton (`crate::morphotactics`/`pg_rules::stratum`), a genuine per-grammar
    /// graph analysis rather than a field lookup.
    pub max_derivation_chain_depth: Option<usize>,
}

/// Every observed characteristic plus the grammar's cardinality facts.
#[derive(Debug, Clone, Default)]
pub struct CharacteristicsProfile {
    observations: Vec<CharacteristicObservation>,
    pub cardinality: GrammarCardinality,
}

impl CharacteristicsProfile {
    pub fn observations(&self) -> &[CharacteristicObservation] {
        &self.observations
    }

    /// `true` iff at least one observation carries `disposition`.
    pub fn has_disposition(&self, disposition: Disposition) -> bool {
        self.observations
            .iter()
            .any(|o| o.disposition == disposition)
    }

    /// The `SimultaneousRewriteDetail` for phonological rule `rule`, if `rule` was observed as a
    /// `Simultaneous`-mode rewrite rule (`SimultaneousSubruleOverlapPredicate`'s own lookup).
    pub fn simultaneous_detail(&self, rule: PRuleId) -> Option<&SimultaneousRewriteDetail> {
        self.observations.iter().find_map(|o| match &o.detail {
            ObservationDetail::SimultaneousRewrite(d) if d.rule == rule => Some(d),
            _ => None,
        })
    }

    /// The grammar-wide `MultiTableDetail`, if `g.char_tables.len() > 1` was observed at all
    /// (`MultiTableFaithfulThreadingPredicate`'s own lookup).
    pub fn multi_table_detail(&self) -> Option<&MultiTableDetail> {
        self.observations.iter().find_map(|o| match &o.detail {
            ObservationDetail::MultiTable(d) => Some(d),
            _ => None,
        })
    }

    /// Every inner-stratum root the final table respells, one per `CrossTableRespelling` observation.
    pub fn cross_table_respelling_details(
        &self,
    ) -> impl Iterator<Item = &CrossTableRespellingDetail> {
        self.observations.iter().filter_map(|o| match &o.detail {
            ObservationDetail::CrossTableRespelling(d) => Some(d),
            _ => None,
        })
    }

    /// `rule`'s own `RightToLeftRewriteDetail`, if it was observed as a `Dir::RightToLeft` rule
    /// at all (`characterize`'s own `Dir::RightToLeft` arm).
    pub fn right_to_left_detail(&self, rule: PRuleId) -> Option<&RightToLeftRewriteDetail> {
        self.observations.iter().find_map(|o| match &o.detail {
            ObservationDetail::RightToLeftRewrite(d) if d.rule == rule => Some(d),
            _ => None,
        })
    }

    /// `rule`'s own `QuantifierPatternDetail`, if it was observed to use `PatternNode::Quantifier`
    /// anywhere in its own patterns at all (`characterize`'s own quantifier-scan block).
    pub fn quantifier_detail(&self, rule: PRuleId) -> Option<&QuantifierPatternDetail> {
        self.observations.iter().find_map(|o| match &o.detail {
            ObservationDetail::QuantifierPattern(d) if d.rule == rule => Some(d),
            _ => None,
        })
    }

    /// `rule`'s own `MetathesisDetail`, if it was observed as a `PhonRuleDef::Metathesis` rule at
    /// all (`characterize`'s own `PhonRuleDef::Metathesis` arm).
    pub fn metathesis_detail(&self, rule: PRuleId) -> Option<&MetathesisDetail> {
        self.observations.iter().find_map(|o| match &o.detail {
            ObservationDetail::Metathesis(d) if d.rule == rule => Some(d),
            _ => None,
        })
    }

    /// Every `CircumfixOutputActionDetail` observed at all (`characterize_allomorph`'s own
    /// `allomorph_drops_lhs_material` trigger) — plural, unlike the other `*_detail` lookups above:
    /// `CircumfixStructuralCompositePredicate` has no per-node address to key a single lookup on
    /// (this characteristic has no corresponding `crate::plan::PlanNodeKind` at all, same
    /// "grammar-wide, not node-specific" shape `MultiTableFaithfulThreadingPredicate`'s own doc
    /// describes), so it scans every observation itself rather than looking one up by id.
    pub fn circumfix_output_action_details(
        &self,
    ) -> impl Iterator<Item = &CircumfixOutputActionDetail> {
        self.observations.iter().filter_map(|o| match &o.detail {
            ObservationDetail::CircumfixOutputAction(d) => Some(d),
            _ => None,
        })
    }

    /// Every `ReduplicationDetail` observed at all (`characterize_allomorph`'s own
    /// `rhs_has_true_reduplication` trigger) — plural, like
    /// `Self::circumfix_output_action_details`: `Reduplication` has no corresponding
    /// `crate::plan::PlanNodeKind` either (peeling happens entirely outside the compiled FST, so
    /// there is no plan node to address it by), so `ReduplicationPeelSupportedPredicate` scans
    /// every observation itself rather than looking one up by id.
    pub fn reduplication_details(&self) -> impl Iterator<Item = &ReduplicationDetail> {
        self.observations.iter().filter_map(|o| match &o.detail {
            ObservationDetail::Reduplication(d) => Some(d),
            _ => None,
        })
    }

    /// Every `CompoundingDetail` observed at all — plural, same "no corresponding
    /// `crate::plan::PlanNodeKind`" shape
    /// `Self::reduplication_details`/`Self::circumfix_output_action_details` already use:
    /// `CompoundingRecursionSafePredicate` scans every observation itself rather than looking one
    /// up by a specific plan node.
    pub fn compounding_details(&self) -> impl Iterator<Item = &CompoundingDetail> {
        self.observations.iter().filter_map(|o| match &o.detail {
            ObservationDetail::Compounding(d) => Some(d),
            _ => None,
        })
    }

    /// Every `UnorderedStratumDetail` observed at all — plural, same "no corresponding
    /// `crate::plan::PlanNodeKind`" shape `Self::compounding_details`/
    /// `Self::reduplication_details` already use: `UnorderedOrderingUnionPredicate` scans every
    /// observation itself rather than looking one up by a specific plan node (`Unordered`'s
    /// ordering-union proposal is realized by `crate::emit::build_deriv_chain`'s existing
    /// derivation-layer construction, which has no reified `Plan` node of its own either).
    pub fn unordered_stratum_details(&self) -> impl Iterator<Item = &UnorderedStratumDetail> {
        self.observations.iter().filter_map(|o| match &o.detail {
            ObservationDetail::UnorderedStratum(d) => Some(d),
            _ => None,
        })
    }
}

// ---- Private per-construct characterization helpers ----

/// `PredicateId` and `CapabilityDiagnostic` are plain data the pack format also reads, so they
/// live in `pg-health`; re-exported here at their historical path.
pub use pg_health::capability::{
    CapabilityDiagnostic, CapabilityRefusal, PredicateId, ProposalRecallGap,
};

/// Where a predicate's evidence comes from.
///
/// ADR-0001's "Two-tier, migrating" names two: `structural` for the controllable composition path,
/// and `behavioral` — proven by oracle witnesses — for the black-box foma mainline, so "the two are
/// never conflated". Only `Structural` is representable here, and every predicate and
/// `GrammarWideCheck` in this crate carries it, because each reads model fields or lowered automata
/// directly. The missing tier is a KNOWN GAP, recorded rather than closed: a `Behavioral` variant
/// nothing constructs would be a control that cannot act. It becomes a variant when a predicate
/// actually constrains on an oracle witness.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EvidenceProvenance {
    /// Evidence comes from directly inspecting compositional structure (lowered automata, or —
    /// as `SimultaneousSubruleOverlapPredicate` does today — directly-readable model fields like
    /// `required_mpr`/`excluded_mpr`/`self_opaquing`).
    Structural,
}

/// A capability predicate's verdict for one plan node.
#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use = "a capability verdict that is computed and dropped decides nothing"]
pub enum PredicateVerdict {
    /// Proven faithful; admission-filtering allowed.
    Admit,
    /// Propose the superset; no no-false-negative proof. First-class, not a failure.
    ConfirmOnly,
    /// Hard compile-time fail (overridable via the capability override).
    Refuse(CapabilityDiagnostic),
}

/// The compilers built on `crate::emit`'s derivation layers. See
/// docs/research/pg-foma-capability-design-notes.md.
///
/// A predicate that constrains only a subset of backends overrides
/// [`CapabilityPredicate::constrains_strategies`] with a list like this one. The two removed
/// backends composed `crate::replace`'s rewrite cascade; the predicates that constrained only them
/// went with them.
pub const DERIVATION_LAYER_STRATEGIES: &[EmissionStrategy] =
    &[EmissionStrategy::TunedSurfaceProbed];

/// An oracle-verified, conservative proof obligation. Implementors MUST over-refuse rather than
/// under-refuse — the discipline every predicate in this module follows.
pub trait CapabilityPredicate {
    /// e.g. `"simultaneous.subrule-overlap"`.
    fn id(&self) -> PredicateId;
    /// Which `CharacteristicKind`(s) this predicate claims to discharge.
    fn discharges(&self) -> &[CharacteristicKind];
    /// Reachable concrete forms discharged by this predicate, excluding vacuous absence.
    fn variants(&self) -> &'static [ConstructVariant] {
        &[]
    }
    /// Labels an occurrence using the verdict already computed by this predicate.
    /// Ambiguous labels must be resolved by the owner rather than guessed by a coverage caller.
    fn variant_for(
        &self,
        _grammar: &Grammar,
        _observation: &CharacteristicObservation,
        verdict: &PredicateVerdict,
    ) -> ConstructVariant {
        let disposition = VariantDisposition::from(verdict);
        let mut matches = self
            .variants()
            .iter()
            .copied()
            .filter(|v| v.disposition() == disposition);
        let variant = matches
            .next()
            .expect("predicate has no variant for its verdict");
        assert!(
            matches.next().is_none(),
            "predicate must resolve its ambiguous variant labels: {}",
            self.id()
        );
        variant
    }
    /// Which `crate::enumerate::EmissionStrategy`s this predicate's judgement actually constrains —
    /// the compilers whose proposer could exhibit the shape it refuses.
    ///
    /// Defaults to every strategy; narrowing is a behaviour change requiring per-compiler evidence,
    /// and the identity tests move with it. See docs/research/pg-foma-capability-design-notes.md.
    fn constrains_strategies(&self) -> &[EmissionStrategy] {
        ALL_STRATEGIES
    }
    /// This predicate's verdict for `plan_node`, given the grammar-wide `profile` (see this
    /// module's own top-doc for why `plan_node: &PlanNodeKind` rather than the literal
    /// `&PlanNode` — `crate::plan` has no type by that name).
    fn evaluate(
        &self,
        grammar: &Grammar,
        profile: &CharacteristicsProfile,
        plan_node: &PlanNodeKind,
    ) -> PredicateVerdict;
    /// What kind of evidence backs this predicate's verdict.
    fn provenance(&self) -> EvidenceProvenance;
}

// ---- MultiTable: the config-predicate `fix-multitable-fst-compilation` registers ----

/// A collection of `CapabilityPredicate`s, queryable for whether a `CharacteristicKind` is
/// discharged by at least one of them.
#[derive(Default)]
pub struct PredicateRegistry {
    predicates: Vec<Box<dyn CapabilityPredicate>>,
}

impl PredicateRegistry {
    pub fn new() -> Self {
        PredicateRegistry::default()
    }

    pub fn register(&mut self, predicate: Box<dyn CapabilityPredicate>) {
        self.predicates.push(predicate);
    }

    pub fn discharges(&self, kind: CharacteristicKind) -> bool {
        self.predicates
            .iter()
            .any(|p| p.discharges().contains(&kind))
    }

    pub fn predicates(&self) -> &[Box<dyn CapabilityPredicate>] {
        &self.predicates
    }
}

/// Publishes the same representability decision made by each compiler.
pub struct AlphaEnvironmentCheck(pub EmissionStrategy);

impl GrammarWideCheck for AlphaEnvironmentCheck {
    fn id(&self) -> PredicateId {
        match self.0 {
            EmissionStrategy::TunedSurfaceProbed => "alpha-environment.tuned",
        }
    }
    fn strategy(&self) -> EmissionStrategy {
        self.0
    }
    fn provenance(&self) -> EvidenceProvenance {
        EvidenceProvenance::Structural
    }
    fn evaluate(&self, semantics: &GrammarSemantics<'_>, _plan: &Plan) -> Option<CompileDecision> {
        crate::emit::alpha_environment::alpha_environment_refusal(semantics.grammar()).then(|| {
            CompileDecision::Refuse(vec![CapabilityDiagnostic {
                refusal: CapabilityRefusal::AlphaEnvironment,
                predicate: self.id(),
                construct: "alpha-variable environment".to_string(),
                witness: crate::emit::alpha_environment::ALPHA_ENVIRONMENT_REFUSAL.to_string(),
            }])
        })
    }
}

/// The registry this crate ships: eight REAL predicates
/// (`MultiTableFaithfulThreadingPredicate`, `CircumfixStructuralCompositePredicate`,
/// `ReduplicationPeelSupportedPredicate`, `CompoundingRecursionSafePredicate`,
/// `UnorderedOrderingUnionPredicate`, `MprGroupAppendNonNarrowingPredicate`,
/// `MprGroupOverwritePredicate`, `EpenthesisStructuralRoutePredicate`) — proving the coverage
/// contract holds with a real, evidenced proof for every `ConfigPredicate` characteristic this
/// crate's `model.rs` names. Every one of them reads `profile` for real; none is a stub that
/// refuses regardless of what the grammar contains.
pub fn default_registry() -> PredicateRegistry {
    let mut r = PredicateRegistry::new();
    r.register(Box::new(MultiTableFaithfulThreadingPredicate));
    r.register(Box::new(CircumfixStructuralCompositePredicate));
    r.register(Box::new(ReduplicationPeelSupportedPredicate));
    r.register(Box::new(CompoundingRecursionSafePredicate));
    r.register(Box::new(UnorderedOrderingUnionPredicate));
    r.register(Box::new(MprGroupAppendNonNarrowingPredicate));
    r.register(Box::new(MprGroupOverwritePredicate));
    r.register(Box::new(EpenthesisStructuralRoutePredicate));
    r
}

/// The "no silent vacuous pass" requirement: every `CharacteristicKind`
/// whose `CharacteristicKind::default_disposition` is `Disposition::ConfigPredicate` must be
/// named by at least one registered predicate's
/// `CapabilityPredicate::discharges`. Returns the undischarged kinds (empty iff `registry` is
/// complete) rather than a bool, so a failing check can report exactly what's missing.
pub fn undischarged_kinds(registry: &PredicateRegistry) -> Vec<CharacteristicKind> {
    CharacteristicKind::ALL
        .iter()
        .copied()
        .filter(|k| k.default_disposition() == Disposition::ConfigPredicate)
        .filter(|k| !registry.discharges(*k))
        .collect()
}

/// The converse of [`undischarged_kinds`]: registered predicates that can never be consulted.
///
/// `compose_envelope` only evaluates predicates for observations whose disposition is not
/// `Disposition::Proven`, so a predicate discharging Proven kinds alone is dead on arrival. That is
/// invisible without this check — such a registration compiles, runs, changes no test and no
/// behaviour, and the only symptom is that the verdict you expected never appears.
pub fn inert_predicates(registry: &PredicateRegistry) -> Vec<PredicateId> {
    registry
        .predicates
        .iter()
        .filter(|predicate| {
            predicate
                .discharges()
                .iter()
                .all(|kind| kind.default_disposition() == Disposition::Proven)
        })
        .map(|predicate| predicate.id())
        .collect()
}

// ---- GrammarWideCheck: whole-grammar, per-strategy facts (not per plan node) ----

/// A grammar-wide capability fact for exactly one `EmissionStrategy`, evaluated once against the
/// whole grammar and plan rather than per `PlanNodeKind`.
///
/// Deliberately a SEPARATE trait from [`CapabilityPredicate`] rather than one `evaluate` shared by
/// both shapes: a predicate answers "is this plan node faithful" and is checked at every node a
/// relevant characteristic touches, while a fact here answers "can this compiler represent this
/// grammar at all" and has no node to be checked at. A shared signature would leave one of
/// `plan_node`/nothing permanently unused by every implementor of one of the two kinds — the
/// "control that cannot act" shape `inert_predicates` exists to catch on the predicate side.
pub trait GrammarWideCheck {
    /// e.g. `"surface-probe.circumfix-zone-exclusive-allomorph"`.
    fn id(&self) -> PredicateId;
    /// The one `EmissionStrategy` this fact's proposer shape is about.
    fn strategy(&self) -> EmissionStrategy;
    /// Evidence supporting this published compiler fact.
    fn provenance(&self) -> EvidenceProvenance;
    /// `None` when the fact does not apply to `semantics`/`plan`; `Some(Refuse(..))` when it does.
    /// Never `Some(Admit)`/`Some(ConfirmOnly)` — a grammar-wide fact only ever narrows.
    fn evaluate(&self, semantics: &GrammarSemantics<'_>, plan: &Plan) -> Option<CompileDecision>;
}

/// `crate::emit::eager_route_refuses_mixed_circumfix_zone`, published for `TunedSurfaceProbed`.
pub struct TunedSurfaceMixedCircumfixZoneCheck;

impl GrammarWideCheck for TunedSurfaceMixedCircumfixZoneCheck {
    fn id(&self) -> PredicateId {
        "surface-probe.circumfix-zone-exclusive-allomorph"
    }
    fn strategy(&self) -> EmissionStrategy {
        EmissionStrategy::TunedSurfaceProbed
    }
    fn provenance(&self) -> EvidenceProvenance {
        EvidenceProvenance::Structural
    }
    fn evaluate(&self, semantics: &GrammarSemantics<'_>, _plan: &Plan) -> Option<CompileDecision> {
        crate::emit::eager_route_refuses_mixed_circumfix_zone(semantics.grammar()).then(|| {
            CompileDecision::Refuse(vec![CapabilityDiagnostic {
                refusal: CapabilityRefusal::CircumfixNoRoute { rule: None },
                predicate: self.id(),
                construct:
                    "rule mixing a circumfix allomorph with a non-circumfix, non-zero allomorph"
                        .to_string(),
                witness: "EmissionStrategy::TunedSurfaceProbed widens a circumfix-bearing rule \
                          into both derivational zones, but a \
                          Prefix/Suffix/Infix/Reduplication/Process-classified allomorph on that \
                          same rule is reported uncovered by the zone it does not own, and \
                          refuses the build"
                    .to_string(),
            }])
        })
    }
}

/// `crate::emit::eager_route_drops_root_spellings`, published for `TunedSurfaceProbed`.
///
/// Two live witnesses, distinguished by which `VariantLimit` fires. `VariantLimit::BytesExhausted`
/// is unconditional; the `VariantLimit::Unbounded` branch additionally requires a non-empty
/// `allo.environments`, since commit 620863f6 made `collect_roots` route an environment-free
/// unbounded shape to a compiled regex entry instead of dropping it -- retiring the historical
/// `Unbounded`-branch witnesses (`languages/polysynthetic-stratal-derivation-chain`,
/// `edge-cases/backend-strata-generic`, `edge-cases/guesser-pattern-root-fallback` all now compile
/// clean under `TunedSurfaceProbed`; see `tests/pattern_root_regex_route_gate.rs`). The current
/// `Unbounded`-branch witness is `machine:edge-cases/pattern-root-required-environment`, whose
/// pattern root carries a `<RequiredEnvironments>` the regex route cannot honour. Either way the
/// ARTIFACT the eager route would produce is not a faithful proposer for the affected entry —
/// confirmed by `FomaProposer::new` itself refusing to trust it
/// (`envelope_agrees_with_compiler_gate`'s own `the_published_root_spelling_fact_never_over_claims_a_drop`,
/// which asserts exactly that for every fixture this fact fires on). That is not "the fact fired"
/// alone -- it is the compiler's own emission report naming a real spelling it silently could not
/// represent, which is what separates a correct refusal from an over-refusal.
pub struct EagerRouteDropsRootSpellingsCheck;

impl GrammarWideCheck for EagerRouteDropsRootSpellingsCheck {
    fn id(&self) -> PredicateId {
        "surface-probe.root-spelling-cap"
    }
    fn strategy(&self) -> EmissionStrategy {
        EmissionStrategy::TunedSurfaceProbed
    }
    fn provenance(&self) -> EvidenceProvenance {
        EvidenceProvenance::Structural
    }
    fn evaluate(&self, semantics: &GrammarSemantics<'_>, _plan: &Plan) -> Option<CompileDecision> {
        let diagnostics: Vec<_> = crate::emit::eager_route_root_spelling_refusals(semantics.grammar())
            .into_iter().map(|refusal| CapabilityDiagnostic {
                refusal,
                predicate: self.id(),
                construct: "root allomorph whose pattern shape cannot be enumerated in full".to_string(),
                witness: "The root spelling set is incomplete: an unbounded shape with required environments has no regex route, or the representation byte budget was reached.".to_string(),
            }).collect();
        (!diagnostics.is_empty()).then_some(CompileDecision::Refuse(diagnostics))
    }
}

/// The registry this crate ships: every grammar-wide fact `crate::backend_selection::select_backends`
/// applies, named and strategy-scoped rather than threaded as a growing positional argument list.
pub fn default_grammar_wide_checks() -> Vec<Box<dyn GrammarWideCheck>> {
    vec![
        Box::new(ProposalRecallCheck),
        Box::new(AlphaEnvironmentCheck(EmissionStrategy::TunedSurfaceProbed)),
        Box::new(TunedSurfaceMixedCircumfixZoneCheck),
        Box::new(EagerRouteDropsRootSpellingsCheck),
    ]
}

/// Refuses grammar shapes whose surface proposal construction can lose analyses.
pub struct ProposalRecallCheck;

impl GrammarWideCheck for ProposalRecallCheck {
    fn id(&self) -> PredicateId {
        crate::proposal_recall::PREDICATE
    }
    fn strategy(&self) -> EmissionStrategy {
        EmissionStrategy::TunedSurfaceProbed
    }
    fn provenance(&self) -> EvidenceProvenance {
        EvidenceProvenance::Structural
    }
    fn evaluate(&self, semantics: &GrammarSemantics<'_>, _plan: &Plan) -> Option<CompileDecision> {
        let diagnostics = semantics.proposal_recall().diagnostics.clone();
        (!diagnostics.is_empty()).then_some(CompileDecision::Refuse(diagnostics))
    }
}

/// The grammar-wide checks every caller other than `crate::backend_selection` applies: none. The one check this held (the templated route's shape floor) went with that backend.
fn baseline_grammar_wide_checks() -> Vec<Box<dyn GrammarWideCheck>> {
    Vec::new()
}

/// Everything a compiler's own capability envelope composes from: per-plan-node
/// `CapabilityPredicate`s and per-strategy `GrammarWideCheck`s, bundled so
/// `compose_envelope_across_strategies` takes one argument rather than a growing positional list.
pub struct CapabilityContributions<'a> {
    pub predicates: &'a PredicateRegistry,
    pub grammar_wide: &'a [Box<dyn GrammarWideCheck>],
}

impl<'a> CapabilityContributions<'a> {
    pub fn new(
        predicates: &'a PredicateRegistry,
        grammar_wide: &'a [Box<dyn GrammarWideCheck>],
    ) -> Self {
        Self {
            predicates,
            grammar_wide,
        }
    }
}

// ---- Bottom-up envelope composition + the compile decision ----

/// `compose_envelope`'s overall, whole-plan verdict is plain data the pack format also reads, so
/// it lives in `pg-health`; re-exported here at its historical path. Distinct from
/// `PredicateVerdict` (a PER-PREDICATE, single-node verdict, carrying at most one
/// `CapabilityDiagnostic`): composing a whole plan can collect refusals from many different
/// nodes/observations, and `CompileDecision::Refuse` widens that to a deduplicated `Vec` at
/// exactly the point those per-node/per-observation verdicts get folded together.
pub use pg_health::capability::CompileDecision;

#[cfg(test)]
mod tests;
