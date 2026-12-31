//! Per-stratum analysis/synthesis orchestration and the affix-template battery.
//!
//! Composes `crate::rewrite`, `crate::morph`, and `crate::cascade` into the per-stratum drivers,
//! porting C#'s `AnalysisStratumRule` (prules, then interleaved templates and the mrule cascade,
//! then shape-merge dedup), `SynthesisStratumRule`, the affix-template rules, and `RuleBatch` (a
//! union of rule outputs; disjunctive = early exit).
//!
//! A `WordBudget` owns one allowance across analysis, lookup and confirmation. Scoped
//! matcher calls consume that same allowance inside traversal and candidate expansion.
//! Exhaustion unwinds the descent and marks the result incomplete.

use crate::cache::RuleCache;
use crate::canonical::Canonicals;
use crate::observations::{CutCause, Decision};
use crate::required_slots::RequiredSlotLookahead;
use crate::shared_values::SharedValues;
use crate::stats::StatsCollector;
use crate::trace::{FailureReason, TraceHandle, TraceSink};
use crate::word::Word;
use crate::word_set::WordSet;
use pg_grammar_model::model::{Grammar, MRuleId, MorphRuleDef, SlotDef, StratumId, TemplateId};
use pg_shape::Shape;
use std::cell::Cell;
use std::collections::HashMap;
use web_time::Duration;

mod alt_index;
pub(crate) mod analyzer;
pub mod frontier_profile;
pub mod phonological_stratum;
mod slot_trie;
pub(crate) use slot_trie::SlotTrie;
mod synthesis;
pub mod synthesis_slots;

#[cfg(test)]
mod word_budget_tests;

pub use analyzer::twins::TwinLog;
use analyzer::StratumAnalyzer;
use phonological_stratum::synthesize_phonological_stratum_traced;
use synthesis::{has_remaining_rules_from_stratum, synth_apply_mrules, synth_apply_templates};
use synthesis_slots::{cut_synthesis, insert_synthesis_word};

/// Root-existence and root-lookup queries over a lexicon and any overlay roots.
pub trait RootOracle {
    /// Every root allomorph in `stratum` matching `shape`.
    fn search(
        &self,
        stratum: StratumId,
        shape: &Shape,
        stats: Option<&StatsCollector>,
    ) -> Vec<crate::word::ResolvedRoot>;

    /// Whether some root that `rule`, met in `stratum`, could accept as its head can start `shape`, the head a split leaves. `Some(false)` is a promise that no analysis of that head reaches a word; `None` means no answer, and the split is kept (`compound_head_gate`).
    fn head_root_at_edge(
        &self,
        _stratum: StratumId,
        _rule: pg_grammar_model::model::MRuleId,
        _shape: &dyn Fn() -> Shape,
    ) -> Option<bool> {
        None
    }

    /// Whether roots outside `Grammar::strata[stratum].entries` (supplied overlay roots) live in `stratum`.
    fn has_extra_roots_in(&self, _stratum: StratumId) -> bool {
        false
    }

    /// Whether supplied overlay roots or root guessing may introduce categories outside `Grammar::entries`; defaults to `true` (fail-closed).
    fn has_external_roots(&self) -> bool {
        true
    }
}

/// The lexicon as a compounding rule's non-head lookup: `RootOracle` queries plus prefix-walk and rule-gate hooks.
///
/// Lexicon access injected so compounding analysis can prune non-heads against the lexicon without
/// `pg-rules` depending on `pg-parse` (the dependency runs the other way). `search` matches
/// `RootAllomorphIndex::search`'s return shape, so `pg-parse` hands its own method straight in.
///
/// Only the lexicon *search* crosses the boundary — do not widen this beyond a raw shape search.
/// The syntactic-FS and MPR-productivity checks that follow each matched root, the per-allomorph
/// resolution, and the per-subrule dedup all stay on this side (`morph::resolve_non_head_roots`),
/// because `Grammar` already carries everything they need. One lookup serves one parse on one thread,
/// so it may keep that parse's answers.
///
/// A plain closure `Fn(StratumId, &Shape, Option<&StatsCollector>) -> Vec<ResolvedRoot>` is a lookup with no prefix answer.
pub trait NonHeadLookup: RootOracle {
    /// For a compounding rule whose non-head must unify with `non_head_required` and share a feature with `non_head_prod` (or any root, when it is empty): element `k` says whether some root of `stratum`'s lexicon that does both can match the first `k` segments of `shape`.
    /// `None` means no answer, and the caller must search every split as it always did (also when the work budget ran out, or roots the grammar does not own are in play).
    /// A `false` is a promise: `search` on any verbatim copy of that prefix returns no root the rule would keep.
    fn eligible_prefix_ends(
        &self,
        _stratum: StratumId,
        _non_head_required: pg_featstruct::FsId,
        _non_head_prod: &pg_grammar_model::model::MprSet,
        _shape: &Shape,
    ) -> Option<Vec<bool>> {
        None
    }

    /// Batched `eligible_prefix_ends` for up to 64 `(non_head_required, non_head_prod)` specs: bit `i` of element `k` matches `specs[i]` at prefix length `k`.
    fn eligible_prefix_ends_batch(
        &self,
        _stratum: StratumId,
        _specs: &[(pg_featstruct::FsId, &pg_grammar_model::model::MprSet)],
        _shape: &Shape,
    ) -> Option<Vec<u64>> {
        None
    }

    /// Where the roots of `stratum`'s own lexicon that start at segment `start` of `shape` can end, by the kinds of root (`RootKinds`) compounding rule `rule` asks about: bit `b` of element `k` says whether a root of kind `b` is among what `search` returns on a verbatim copy of segments `start..k`. Only the `wanted` kinds are answered for.
    /// Unlike `eligible_prefix_ends` it answers when roots the grammar does not own are in play, and says so.
    /// `None` means no answer, and the caller must search as it always did.
    fn root_ends(
        &self,
        _stratum: StratumId,
        _rule: pg_grammar_model::model::MRuleId,
        _shape: &Shape,
        _start: usize,
        _wanted: u64,
    ) -> Option<RootEnds> {
        None
    }

    /// The affix rules of `stratum` that `required_root_gate` checks, each with its compiled gate entry, or `None` for none.
    fn required_root_rules(
        &self,
        _stratum: StratumId,
    ) -> Option<&HashMap<MRuleId, crate::morph::required_root_gate::RequiredRootGateRule>> {
        None
    }

    /// The bits of `required_root_rules(stratum)` whose roots can be somewhere in `shape`, the word as `stratum`'s phonology leaves it. A missing bit is a promise that no analysis of a part of `shape` reaches such a root.
    fn required_roots_present(&self, _stratum: StratumId, _shape: &Shape) -> u64 {
        u64::MAX
    }

    /// Like `required_roots_present`, stopping as soon as all bits in `wanted` are resolved.
    fn required_roots_present_for(&self, stratum: StratumId, shape: &Shape, _wanted: u64) -> u64 {
        self.required_roots_present(stratum, shape)
    }

    /// True when `id` is an opaque rule in `stratum` that can modify a stem beyond slicing.
    fn is_opaque_rule_in_stratum(&self, _stratum: StratumId, _id: MRuleId) -> bool {
        false
    }

    /// Told of a split of `word` dropped on `head_root_at_edge`'s answer, when the parse collects partial summaries.
    fn head_split_dropped(
        &self,
        _word: &crate::word::Word,
        _rule: pg_grammar_model::model::MRuleId,
        _head: &Shape,
    ) {
    }

    /// The lazy first-member walks of `shape`, taken over by the answer: its `roots_at(start, k, key)` is exactly what `search(stratum, key)` returns when `key` is a verbatim copy of segments `start..k`, and costs no more.
    /// `None` means no answer, and the caller must search as it always did.
    fn prefix_roots(
        &self,
        _stratum: StratumId,
        _shape: Shape,
    ) -> Option<Box<dyn PrefixRoots + '_>> {
        None
    }

    /// Whether this parse's rule selector admits `rule`; the pass over an affixed non-head asks, since it unapplies rules itself (#905).
    fn admits_rule(&self, _rule: RuleRef) -> bool {
        true
    }
}

/// `inner`'s answers with the parse's rule selector attached.
pub(crate) struct SelectedLookup<'a> {
    pub(crate) inner: NonHeadRootFilter<'a>,
    pub(crate) rule_filter: RuleFilter<'a>,
}

impl RootOracle for SelectedLookup<'_> {
    fn search(
        &self,
        stratum: StratumId,
        shape: &Shape,
        stats: Option<&StatsCollector>,
    ) -> Vec<crate::word::ResolvedRoot> {
        self.inner.search(stratum, shape, stats)
    }

    fn head_root_at_edge(
        &self,
        stratum: StratumId,
        rule: pg_grammar_model::model::MRuleId,
        shape: &dyn Fn() -> Shape,
    ) -> Option<bool> {
        self.inner.head_root_at_edge(stratum, rule, shape)
    }

    fn has_extra_roots_in(&self, stratum: StratumId) -> bool {
        self.inner.has_extra_roots_in(stratum)
    }

    fn has_external_roots(&self) -> bool {
        self.inner.has_external_roots()
    }
}

impl NonHeadLookup for SelectedLookup<'_> {
    fn eligible_prefix_ends(
        &self,
        stratum: StratumId,
        non_head_required: pg_featstruct::FsId,
        non_head_prod: &pg_grammar_model::model::MprSet,
        shape: &Shape,
    ) -> Option<Vec<bool>> {
        self.inner
            .eligible_prefix_ends(stratum, non_head_required, non_head_prod, shape)
    }

    fn eligible_prefix_ends_batch(
        &self,
        stratum: StratumId,
        specs: &[(pg_featstruct::FsId, &pg_grammar_model::model::MprSet)],
        shape: &Shape,
    ) -> Option<Vec<u64>> {
        self.inner.eligible_prefix_ends_batch(stratum, specs, shape)
    }

    fn root_ends(
        &self,
        stratum: StratumId,
        rule: pg_grammar_model::model::MRuleId,
        shape: &Shape,
        start: usize,
        wanted: u64,
    ) -> Option<RootEnds> {
        self.inner.root_ends(stratum, rule, shape, start, wanted)
    }

    fn required_root_rules(
        &self,
        stratum: StratumId,
    ) -> Option<&HashMap<MRuleId, crate::morph::required_root_gate::RequiredRootGateRule>> {
        self.inner.required_root_rules(stratum)
    }

    fn required_roots_present(&self, stratum: StratumId, shape: &Shape) -> u64 {
        self.inner.required_roots_present(stratum, shape)
    }

    fn required_roots_present_for(&self, stratum: StratumId, shape: &Shape, wanted: u64) -> u64 {
        self.inner
            .required_roots_present_for(stratum, shape, wanted)
    }

    fn is_opaque_rule_in_stratum(&self, stratum: StratumId, id: MRuleId) -> bool {
        self.inner.is_opaque_rule_in_stratum(stratum, id)
    }

    fn head_split_dropped(
        &self,
        word: &crate::word::Word,
        rule: pg_grammar_model::model::MRuleId,
        head: &Shape,
    ) {
        self.inner.head_split_dropped(word, rule, head)
    }

    fn prefix_roots(&self, stratum: StratumId, shape: Shape) -> Option<Box<dyn PrefixRoots + '_>> {
        self.inner.prefix_roots(stratum, shape)
    }

    fn admits_rule(&self, rule: RuleRef) -> bool {
        (self.rule_filter)(rule)
    }
}

pub use crate::morph::split_memo::reuses as split_reuses;

/// Per-parse memos for compounding analysis (`AffixedMemo` and `SplitMemo`), scoped to one parse
/// so consecutive parses sharing a `WordBudget` never leak rows.
pub struct CompoundMemos {
    affixed: crate::morph::affixed_memo::AffixedMemo,
    splits: crate::morph::split_memo::SplitMemo,
    compound_rows: bool,
}

impl CompoundMemos {
    /// Creates a fresh pair of per-parse compounding memos attached to the active budget; `compound_rows` gates `SplitMemo`.
    pub fn new(compound_rows: bool) -> Self {
        Self::with_budget(compound_rows, pg_fst::work::active_budget())
    }

    /// Creates a fresh pair of per-parse compounding memos attached to `memory`; `compound_rows` gates `SplitMemo`.
    pub fn with_budget(compound_rows: bool, memory: Option<pg_fst::work::WorkBudget>) -> Self {
        Self {
            affixed: crate::morph::affixed_memo::AffixedMemo::new(memory.clone()),
            splits: crate::morph::split_memo::SplitMemo::new(memory),
            compound_rows,
        }
    }

    /// The affixed-non-head memo, kept active during branch census runs so totals match production.
    pub(crate) fn affixed(&self) -> Option<&crate::morph::affixed_memo::AffixedMemo> {
        Some(&self.affixed)
    }

    /// The compound-row memo, disabled only when `compound_rows` is off.
    pub(crate) fn splits(&self) -> Option<&crate::morph::split_memo::SplitMemo> {
        self.compound_rows.then_some(&self.splits)
    }
}

impl Default for CompoundMemos {
    fn default() -> Self {
        Self::new(true)
    }
}

/// The answer of `NonHeadLookup::root_ends`; a `false` is a promise.
pub struct RootEnds {
    /// Element `k`: the kinds of the roots that end after segment `k`.
    pub ends: Vec<u64>,
    /// Whether these are all the roots `search` can return. Not so when supplied roots are in play.
    pub all_roots: bool,
}

/// The first-member walks of one shape that `NonHeadLookup::prefix_roots` hands out, one per start.
pub trait PrefixRoots {
    /// What `search` returns on `key`, a verbatim copy of the walked shape's segments from `start` to `end`; `None` when the work budget ran out, and the caller must search instead.
    fn roots_at(
        &mut self,
        start: usize,
        end: usize,
        key: &Shape,
    ) -> Option<Vec<crate::word::ResolvedRoot>>;
}

impl<F> RootOracle for F
where
    F: Fn(StratumId, &Shape, Option<&StatsCollector>) -> Vec<crate::word::ResolvedRoot> + Sync,
{
    fn search(
        &self,
        stratum: StratumId,
        shape: &Shape,
        stats: Option<&StatsCollector>,
    ) -> Vec<crate::word::ResolvedRoot> {
        self(stratum, shape, stats)
    }
}

impl<F> NonHeadLookup for F where
    F: Fn(StratumId, &Shape, Option<&StatsCollector>) -> Vec<crate::word::ResolvedRoot> + Sync
{
}

pub type NonHeadRootFilter<'a> = &'a dyn NonHeadLookup;

/// Pins a closure to the lookup signature, so its parameter types are inferred; a convenience for callers that have no prefix answer to give.
pub fn lookup_fn<F>(f: F) -> impl NonHeadLookup
where
    F: Fn(StratumId, &Shape, Option<&StatsCollector>) -> Vec<crate::word::ResolvedRoot> + Sync,
{
    f
}

/// The admission unit C#'s `Morpher.RuleSelector` gates: one variant per rule kind with its own
/// selector read site. Rust has no shared `IHCRule` object to hand back, so the caller's closure
/// switches on the variant instead of doing a type test — a deviation in mechanism only, since the
/// SET of admissible rules a predicate computes is what parity requires, not its shape.
///
/// Phonological-rule-level gating has no variant here, deliberately: C#'s own predicate keeps every
/// phonological rule permanently open, so nothing is blocked by the absence.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum RuleRef {
    /// Mirrors C#'s stratum-level gate (`AnalysisLanguageRule`/`SynthesisStratumRule`).
    Stratum(StratumId),
    /// Mirrors C#'s template-level gate (`AnalysisAffixTemplateRule`).
    Template(TemplateId),
    /// The morphological-rule-level gate; one `MRuleId` covers affix-process, compounding, and realizational rules alike.
    MRule(MRuleId),
}

/// The Rust mirror of `Morpher.RuleSelector` (`Func<IHCRule, bool>`) — see `RuleRef`'s doc for
/// exactly which gates this predicate reaches. `None` (every pre-existing caller) means
/// "every rule admitted", byte-identical to C#'s default `rule => true`.
pub type RuleFilter<'a> = &'a (dyn Fn(RuleRef) -> bool + Sync);

/// Decided per stratum by the parse owner from grammar facts. The analyzer receives this decision
/// rather than inspecting grammar-wide partiality or template ownership itself.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FinalTemplateAnalysisPolicy {
    pub enforce: bool,
    pub all_templates_final: bool,
    /// With `enforce` off only because this unordered stratum has partial rules (none in a stratum synthesis applies earlier, no partial lexical entry), a final template is still refused right after a rule synthesis would refuse after it (a non-partial, non-clitic ordinary affix rule or a compounding rule) when no partial rule of the stratum can still be undone, so the word cannot be partial when that rule runs (`partial_rule_pos_reach`).
    pub refine: bool,
    /// The part-of-speech symbols from which a partial rule of this stratum can still be undone (`partial_rule_pos_reach`); read only under `refine`.
    pub partial_pos_reach: u64,
    /// The stratum above refines, so a template state it left behind is cleared on entry; without the refinement it would never have been set.
    pub clear_entry_state: bool,
    /// Track `needs_partial` when a final template follows a non-template rule in a partial-rule grammar and prune states that owe an impossible partial rule.
    pub owe_partial: bool,
}

/// The part-of-speech symbols (bits of `SynFeatureSystem::pos`, all bits for "any") from which analysis can still undo a partial rule of stratum `s`: a partial rule's gate is `priority_union(required, out)`, and only a rule whose output names a part of speech changes the word's (to its required one, or to none), so the closure over those moves bounds every path. Other syntactic features, MPR gates and narrowing are ignored, which only widens the set.
pub fn partial_rule_pos_reach(g: &Grammar, s: StratumId) -> u64 {
    use pg_featstruct::FeatureValue;
    let sd = &g.strata[s.0 as usize];
    let pos = g.syn_features.pos;
    let pos_of = |id: pg_featstruct::FsId| match g.fs_interner.get(id).get(pos) {
        Some(FeatureValue::Symbolic(bits)) => Some(bits.0),
        _ => None,
    };
    let slot_rules = sd.templates.iter().flat_map(|t| {
        g.templates[t.0 as usize]
            .slots
            .iter()
            .flat_map(|slot| slot.rules.iter())
    });
    let mut reach = 0u64;
    let mut moves = Vec::new();
    for &id in sd.mrules.iter().chain(slot_rules) {
        let (req, out, partial) = match &g.mrules[id.0 as usize] {
            MorphRuleDef::AffixProcess(r) => (r.required_syn_fs, r.out_syn_fs, r.is_partial()),
            MorphRuleDef::Compounding(r) => (r.head_required_syn_fs, r.out_syn_fs, false),
            // A realizational rule's features sit under the head feature, so it never sets the part of speech.
            MorphRuleDef::Realizational(_) => continue,
        };
        let (req, out) = (pos_of(req), pos_of(out));
        if partial {
            reach |= out.or(req).unwrap_or(u64::MAX);
        }
        if let Some(out) = out {
            moves.push((out, req.unwrap_or(u64::MAX)));
        }
    }
    loop {
        let before = reach;
        for &(out, after) in &moves {
            if after & reach != 0 {
                reach |= out;
            }
        }
        if reach == before {
            return reach;
        }
    }
}

/// Synthesis-side override for the final-template rescue gate. Kept separate from analysis policy
/// because synthesis decides against each candidate's own partiality and rule metadata.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FinalTemplateSynthesisPolicy {
    pub always_enforce: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum RuleInvocationRole {
    Ordinary,
    TemplateSlot,
}

/// One word's work allowance across analysis, lookup and confirmation, with one shared deadline.
///
/// Analysis may spend the whole work cap. Lookup and confirmation may spend up to the cap plus one sixteenth of it
/// (the reserve; none under 16), so a word whose total work is within the cap never stops, and a word's total never
/// exceeds `cap + cap / 16`. Once analysis reaches the cap it stops for good and `capped()` reports it.
pub struct WordBudget {
    pub(crate) work: pg_fst::work::WorkBudget,
    work_cap: usize,
    analysis_capped: Cell<bool>,
    /// This word's unapplication graph over shapes; see `crate::shape_graph`.
    shape_graph: crate::shape_graph::ShapeGraph,
    /// Bytes the template batteries' replay logs hold now and at most; see `analyzer::twins`.
    twin_bytes: Cell<usize>,
    twin_peak: Cell<usize>,
    /// Replay-log reservations refused (the 256 KiB cap, the word-cap share or the search's headroom): each is a class that searched as before.
    twin_refused: Cell<usize>,
}

/// The replay logs of one word's template batteries hold at most this many accounted bytes together.
pub(crate) const TWIN_MAX_BYTES: usize = 1 << 18;

/// The reserve is this fraction of the work cap; it sits on top of the cap, for confirming candidates analysis had already found.
const CONFIRMATION_RESERVE_DIVISOR: usize = 16;

impl WordBudget {
    /// A parse allowance: the cap plus its confirmation reserve.
    pub fn new(work_cap: usize) -> Self {
        let reserve = if work_cap >= CONFIRMATION_RESERVE_DIVISOR {
            work_cap / CONFIRMATION_RESERVE_DIVISOR
        } else {
            0
        };
        Self::with_reserve(work_cap, reserve)
    }

    /// An exact allowance for synthesis and generation, which have no analysis phase to protect a reserve for.
    pub fn without_reserve(work_cap: usize) -> Self {
        Self::with_reserve(work_cap, 0)
    }

    fn with_reserve(work_cap: usize, reserve: usize) -> Self {
        let work = pg_fst::work::WorkBudget::new(work_cap.saturating_add(reserve));
        Self {
            shape_graph: crate::shape_graph::ShapeGraph::new(work.clone()),
            work,
            work_cap,
            analysis_capped: Cell::new(false),
            twin_bytes: Cell::new(0),
            twin_peak: Cell::new(0),
            twin_refused: Cell::new(0),
        }
    }

    /// The most bytes template-battery replay logs ever held at once for this word.
    pub fn twin_refused(&self) -> usize {
        self.twin_refused.get()
    }

    pub fn twin_peak_bytes(&self) -> usize {
        self.twin_peak.get()
    }

    /// Reserve `bytes` for a replay log: at most `TWIN_MAX_BYTES` together, and under a word memory cap as optional state, at most an eighth of the allowance and what the search's own retained state leaves free, so a log never changes whether a word is `MEMCAP`.
    pub(crate) fn twin_reserve(&self, bytes: usize) -> bool {
        let held = self.twin_bytes.get().saturating_add(bytes);
        let room = match (self.work.word_cap(), self.work.word_headroom()) {
            (Some(allowance), Some(headroom)) => TWIN_MAX_BYTES.min(allowance / 8).min(headroom),
            _ => TWIN_MAX_BYTES,
        };
        if held > room || (self.work.word_cap().is_some() && !self.work.try_charge_optional(bytes))
        {
            self.twin_refused.set(self.twin_refused.get() + 1);
            return false;
        }
        self.twin_bytes.set(held);
        self.twin_peak.set(self.twin_peak.get().max(held));
        true
    }

    /// Return bytes taken with `twin_reserve`.
    pub(crate) fn twin_release(&self, bytes: usize) {
        self.twin_bytes.set(self.twin_bytes.get() - bytes);
        if self.work.word_cap().is_some() {
            self.work.release_optional(bytes);
        }
    }

    pub fn with_timeout(mut self, timeout: Option<Duration>) -> Self {
        self.work = self.work.with_timeout(timeout);
        self
    }

    /// Ceiling on capture state held at once while matching (`None` = unbounded); see `pg_fst::work::DEFAULT_RETAINED_CAP_BYTES`.
    pub fn with_retained_cap(mut self, cap: Option<usize>) -> Self {
        self.work = self.work.with_retained_cap(cap);
        self
    }

    /// Ceiling for the parser's counted per-word retained state (`None` means unbounded).
    pub fn with_word_cap(mut self, cap: Option<usize>) -> Self {
        self.work = self.work.with_word_cap(cap);
        self
    }

    /// Aggregate byte ceiling for optional two-generation memo caches.
    pub fn with_memo_cap(mut self, cap: Option<usize>) -> Self {
        self.work = self.work.with_memo_cap(cap);
        self
    }

    /// The configured aggregate byte ceiling for optional memo caches.
    pub fn memo_cap(&self) -> Option<usize> {
        self.work.memo_cap()
    }

    /// Overflow telemetry across optional memo tables for this word.
    pub fn memo_overflow(&self) -> pg_fst::work::MemoOverflow {
        self.work.memo_overflow()
    }

    /// Whether any optional memo table rolled over or refused a charge for this word.
    pub fn memo_capped(&self) -> bool {
        self.work.memo_capped()
    }

    /// Whether the parser-state ceiling stopped this word.
    pub fn word_capped(&self) -> bool {
        self.work.word_capped()
    }

    /// Whether the retained-capture ceiling, rather than the step cap, stopped the search. `capped()` is also true then.
    pub fn capture_capped(&self) -> bool {
        self.work.retained_capped()
    }

    /// The word's shape graph.
    pub(crate) fn shape_graph(&self) -> &crate::shape_graph::ShapeGraph {
        &self.shape_graph
    }

    pub fn enter(&self) -> pg_fst::work::WorkScope {
        self.work.enter()
    }

    /// Whether analysis may not start another unit of work: it has spent the whole cap. Latches, and is checked only where a unit follows, so a word that needs no more than the cap never trips it.
    pub fn analysis_exhausted(&self) -> bool {
        if self.work.used() >= self.work_cap {
            self.analysis_capped.set(true);
        }
        self.analysis_capped.get()
    }

    pub(crate) fn over_budget(&self) -> bool {
        if self.work.used() > self.work_cap {
            self.analysis_capped.set(true);
        }
        self.analysis_capped.get() || self.work.stopped()
    }

    fn synthesis_over_budget(&self) -> bool {
        !self.work.consume()
    }

    /// One analysis unit: refused once analysis holds the whole cap.
    pub fn analysis_unit(&self) -> bool {
        !self.analysis_exhausted() && self.work.consume()
    }

    #[inline]
    fn tick(&self) -> bool {
        if self.work.used() >= self.work_cap {
            self.analysis_capped.set(true);
            return false;
        }
        !(self.analysis_capped.get() || self.work.stopped()) && self.work.consume()
    }

    /// A bounded sub-search stopped at its fixed depth (the affixed non-head of a compound rule that sets an option, #905): the word is capped though its search ran on.
    pub fn depth_capped(&self) -> bool {
        self.work.depth_capped()
    }

    pub fn capped(&self) -> bool {
        self.analysis_capped.get() || self.work.capped()
    }

    pub fn search_stopped(&self) -> bool {
        self.capped() || self.capture_capped() || self.word_capped() || self.timed_out()
    }

    pub fn work_limit_reached(&self) -> bool {
        self.analysis_capped.get()
            || (self.work.capped() && !self.work.retained_capped() && !self.work.word_capped())
    }

    pub fn timed_out(&self) -> bool {
        self.work.timed_out()
    }

    /// The ceiling that stopped this word's search, or `None` while it has allowance.
    pub fn cut_cause(&self) -> Option<CutCause> {
        if self.word_capped() || self.capture_capped() {
            Some(CutCause::PathCap)
        } else if self.capped() || self.timed_out() {
            Some(CutCause::Budget)
        } else {
            None
        }
    }

    /// Total work reserved, never exceeding the cap plus its reserve.
    pub fn work_steps(&self) -> usize {
        self.work.used()
    }

    /// Free work of repeated searches (twins rerun under an observer), which with `work_steps` is the word's real work on that path.
    pub fn counted_free_units(&self) -> usize {
        self.work.counted_free()
    }
}

/// Configuration for a stratum (un)application run. C# reads these off the `Morpher`; here they are
/// explicit so callers/tests can pin them.
#[derive(Clone, Copy, Debug)]
pub struct AnalyzerConfig {
    /// Mirrors C# `Morpher.MergeEquivalentAnalyses` (default `true`): collapse this stratum's
    /// candidates that share an analysis state (or an equal `WordKey` differing only in
    /// syntactic FS) into one canonical word, folding the repeats into its `Word::alternatives`. A
    /// de-duplication, not a pruning — synthesis re-expands them.
    pub merge_equivalent: bool,
    /// Mirrors C# `Morpher.MaxUnapplications`: stop once the analysis output reaches this many
    /// candidates (`0` = unlimited).
    pub max_unapplications: usize,
    /// Mirrors C# `Morpher.MaxStemCount` (default `2`): refuse to unapply a compounding rule once
    /// `non_heads.len() + 1 >= max_stem_count`. Without it, a compounding subrule whose patterns
    /// are "1+ of any segment" matches every split of every substring at every depth — a
    /// Catalan-scale blowup that burns the whole work cap.
    pub max_stem_count: u32,
    /// When enabled, reject an allomorph analysis match if repeated copies of an input part
    /// disagree in segment count or feature unifiability. Indeterminate captures are retained.
    pub prune_disagreeing_copies: bool,
    /// Mirrors Machine `Morpher.RemoveRedundantDeletionUnapplications` (default `true`): a one-subrule, one-node pure-deletion rule skips re-insertions that only repeat the candidate another gap builds.
    pub remove_redundant_deletion_unapplications: bool,
    /// A restored segment that only suffixes hold is put back only where the rest of the word can follow it (`rewrite::deletion_tail`). Off when a root from outside the grammar holds one.
    pub deletion_tails: bool,
    /// Mirrors C# `Morpher.RequiredSlotLookahead` (default `On`): drop template partials whose required slot can no longer find the segments its affix inserts.
    pub required_slot_lookahead: RequiredSlotLookahead,
}

impl Default for AnalyzerConfig {
    fn default() -> Self {
        AnalyzerConfig {
            merge_equivalent: true,
            max_unapplications: 0,
            max_stem_count: 2,
            prune_disagreeing_copies: true,
            remove_redundant_deletion_unapplications: true,
            deletion_tails: true,
            required_slot_lookahead: RequiredSlotLookahead::default(),
        }
    }
}

/// The result of running a stratum's analysis (unapplication) rule.
pub struct StratumAnalysis {
    /// The deduplicated candidate set (the post-prule input word is always the first element — the
    /// "nothing unapplied" candidate that C# seeds `output` with).
    pub words: Vec<Word>,
    /// Whether the work cap fired (partial results). See the module docs.
    pub capped: bool,
}

/// `StratumAnalysis` with the candidate set as the analysis built it, each word stored against the analysis' input.
pub struct StoredStratumAnalysis {
    /// The deduplicated candidate set, the post-prule input word first.
    pub words: Canonicals,
    /// Whether the work cap fired (partial results).
    pub capped: bool,
}

impl StoredStratumAnalysis {
    /// The analysis with every word built.
    pub fn into_analysis(self) -> StratumAnalysis {
        StratumAnalysis {
            words: self.words.into_words(),
            capped: self.capped,
        }
    }
}

/// The caller's root check for the last-analysed stratum's output words.
#[derive(Copy, Clone)]
pub struct RootGate<'a> {
    /// Whether any root matches a word. It must answer from the word's shape and stratum alone and spend none of the word's work.
    pub has_root: &'a dyn Fn(&Word) -> bool,
    /// The check is not asked while the stratum holds fewer output words than this, so an ordinary word never pays for it.
    pub from_words: usize,
}

// Analysis stratum rule.

/// Analyze (unapply) `input` through `stratum`, a faithful port of C#'s `AnalysisStratumRule`. Lexical lookup runs this per stratum, deepest first, and matches root allomorphs against each candidate's shape. The candidate set is left as the analysis built it.
///
/// `non_head_root_filter` is the compounding non-head root filter (C#'s `AnalysisCompoundingRule.Apply` root-allomorph-search gate). `rule_filter` is the morphological-rule and template selector (see `RuleFilter`); `None` admits every rule. Production callers pass `Some(cache)`, built once per `Morpher` and shared across every stratum, candidate and worker of a parse; `None` recompiles matchers per call, which hand-built fixtures need because they do not always register their `AffixAllomorphDef.id`s in `Grammar::allomorph_owners`, which the cache requires (see `crate::cache`'s module doc). `policy` is the final-template prune decision the parse owner made from grammar facts.
///
/// With a `root_gate`, once the output has grown to `RootGate::from_words` words, a word no root matches keeps its place in the output and in the visited set but none of the alternatives that fold into it: nothing can be synthesized from it, so they would never be read. The words, their order and the work are the same either way.
#[allow(clippy::too_many_arguments)]
pub fn analyze_last_stratum(
    g: &Grammar,
    stratum: StratumId,
    input: Word,
    cfg: &AnalyzerConfig,
    non_head_root_filter: Option<NonHeadRootFilter>,
    rule_filter: Option<RuleFilter>,
    cache: Option<&RuleCache>,
    budget: &WordBudget,
    values: &SharedValues,
    compound_memos: Option<&CompoundMemos>,
    policy: FinalTemplateAnalysisPolicy,
    stats: Option<&StatsCollector>,
    trace: &dyn TraceSink,
    parent: TraceHandle,
    root_gate: Option<RootGate>,
) -> StoredStratumAnalysis {
    let _work_scope = budget.enter();
    StratumAnalyzer::new(
        g,
        stratum,
        *cfg,
        non_head_root_filter,
        rule_filter,
        cache,
        budget,
        values,
        compound_memos,
        policy,
        stats,
        trace,
        parent,
    )
    .analyze(input, root_gate)
}

/// Per `MRuleId`, whether `rule_filter` admits it; `None` for no selector.
fn admitted_mrule_flags(g: &Grammar, rule_filter: Option<RuleFilter>) -> Option<Vec<bool>> {
    rule_filter.map(|f| {
        (0..g.mrules.len())
            .map(|i| f(RuleRef::MRule(MRuleId(i as u32))))
            .collect()
    })
}

/// A slot with no rules is always optional; otherwise its declared flag.
fn slot_optional(slot: &SlotDef) -> bool {
    slot.rules.is_empty() || slot.optional
}

/// Synthesize `input` through `stratum`, mirroring C#'s `SynthesisStratumRule.Apply`. Gates, in order: pass the word through unchanged if its root's stratum is shallower than this one (lexical lookup has already set `input.stratum` from the root entry); keep only words whose last applied rule was final; drop words that still owe this stratum a rule; then apply the trailing in-place prules and clear the final flag. `cache` is required: this is the hot synthesis path the compile-once cache exists for (see `crate::cache`). `rule_filter` is the morpher-wide selector, consulted
/// only to find the last admitted stratum (`Grammar::is_blocking_stratum`); `None` admits every
/// stratum, so the grammar's last stratum blocks.
#[allow(clippy::too_many_arguments)]
pub fn synthesize_stratum_traced_with_policy(
    g: &Grammar,
    stratum: StratumId,
    mut input: Word,
    cache: &RuleCache,
    budget: &WordBudget,
    policy: FinalTemplateSynthesisPolicy,
    rule_filter: Option<RuleFilter>,
    stats: Option<&StatsCollector>,
    trace: &dyn TraceSink,
    parent: TraceHandle,
) -> Vec<Word> {
    let _work_scope = budget.enter();
    input.flags.final_template_state = crate::word::FinalTemplateState::None;
    // Entry gate. C# has no trace call here either, so this stays untraced to match.
    if (input.stratum.0 as usize) > (stratum.0 as usize) {
        return vec![input];
    }

    let sd = &g.strata[stratum.0 as usize];
    let node_parent = input.trace.unwrap_or(parent);
    let trace_mode = trace.mode();
    if trace_mode.is_tree() {
        trace.begin_apply_stratum(node_parent, stratum, &input);
    }

    let admitted = admitted_mrule_flags(g, rule_filter);
    let admitted = admitted.as_deref();
    let mut candidates = synth_apply_mrules(
        g,
        stratum,
        sd,
        admitted,
        &input,
        cache,
        stats,
        trace,
        node_parent,
        budget,
        policy,
    );
    candidates.extend(synth_apply_templates(
        g,
        stratum,
        sd,
        admitted,
        &input,
        cache,
        stats,
        trace,
        node_parent,
        budget,
        policy,
    ));

    let blocking = g.is_blocking_stratum(stratum, |s| {
        rule_filter.is_none_or(|f| f(RuleRef::Stratum(s)))
    });
    let mut out = WordSet::default();
    let mut remaining = candidates.into_iter();
    while let Some(w) = remaining.next() {
        if !pg_fst::work::consume() {
            cut_synthesis(trace, budget, &w);
            for abandoned in remaining {
                cut_synthesis(trace, budget, &abandoned);
            }
            return Vec::new();
        }
        let w_parent = w.trace.unwrap_or(node_parent);
        // PORT-CORRESPONDENCE: `SynthesisStratumRule.Apply` passes a non-blocking stratum's words on unchecked and still open.
        if !blocking {
            if trace_mode.is_tree() {
                trace.end_apply_stratum(w_parent, stratum, &w);
            }
            insert_synthesis_word(&mut out, w, trace_mode.recorder());
            continue;
        }
        // Only a word whose last applied template was non-final is refused; `None` (no template) proceeds.
        if w.flags.is_last_applied_rule_final == Some(false) {
            if trace_mode.is_tree() {
                trace.non_final_template_applied_last(w_parent, stratum, &w);
            } else if let Some(recorder) = trace_mode.recorder() {
                recorder.record_at(&w, Decision::NonfinalTemplateLast { stratum });
            }
            continue;
        }
        // Drop partial parses that still owe this stratum a rule.
        if has_remaining_rules_from_stratum(g, &w, stratum) {
            if trace_mode.is_tree() {
                if trace.captures_details() {
                    trace.failed_partial_parse(
                        w_parent,
                        &w,
                        crate::trace::PartialParseCause::RemainingRulesInStratum,
                    );
                } else {
                    trace.failed(w_parent, &w, FailureReason::PartialParse);
                }
            } else if let Some(recorder) = trace_mode.recorder() {
                recorder.record_at(&w, Decision::RemainingRulesInStratum { stratum });
            }
            continue;
        }
        // C# `SynthesisStratumRule.Apply` never reassigns `Word.Stratum`, unlike the analysis direction.
        let outcome = synthesize_phonological_stratum_traced(
            g,
            stratum,
            w.clone(),
            cache,
            budget,
            stats,
            trace,
            node_parent,
        );
        let Some(mut nw) = outcome.output else {
            cut_synthesis(trace, budget, &w);
            return Vec::new();
        };
        nw.flags.is_last_applied_rule_final = None;
        if trace_mode.is_tree() {
            trace.end_apply_stratum(w_parent, stratum, &nw);
        }
        insert_synthesis_word(&mut out, nw, trace_mode.recorder());
    }
    if trace_mode.is_tree() && out.is_empty() {
        trace.end_apply_stratum(node_parent, stratum, &input);
    }
    out.into_vec()
}
