//! The stratum analysis walk: `StratumAnalyzer` and the stored analysis it builds.

use super::alt_index::{dedup_alternative, AltKeys};
use super::slot_trie::{fired_of, SlotTrie, TrieWalk};
use crate::analysis_state_key::AnalysisStateKey;
use crate::cache::{owning_table_for_morpheme, RuleCache};
use crate::canonical::Canonicals;
use crate::cascade::Cascade;
use crate::morph::dispatch_shape::{DispatchShape, Dispatched};
use crate::observations::Decision;
use crate::required_slots::{RequiredSlotLookahead, RequiredSlotTables};
use crate::shared_values::SharedValues;
use crate::stats::{PRuleStatsCtx, StatsCollector};
use crate::stratum::{admitted_mrule_flags, frontier_profile, slot_optional};
use crate::stratum::{
    AnalyzerConfig, CompoundMemos, FinalTemplateAnalysisPolicy, NonHeadRootFilter, RootGate,
    RuleFilter, RuleInvocationRole, RuleRef, StoredStratumAnalysis, WordBudget,
};
use crate::trace::{TraceHandle, TraceSink};
use crate::word::bytes::estimate_word_bytes;
use crate::word::Word;
use crate::word_set::{fold_hash, PositionIndex};
use crate::{metathesis, morph, rewrite};
use pg_grammar_model::model::{
    AffixProcessRuleDef, Grammar, MRuleId, MorphRuleDef, MorphRuleOrder, SlotDef, StratumId,
    TableId, TemplateId,
};
use rustc_hash::FxHashMap as HashMap;
use std::cell::Cell;
use std::rc::Rc;

mod final_template_policy;
mod required_slots;
#[cfg(test)]
mod shape_graph_tests;
mod templates;
pub mod twins;
#[cfg(test)]
mod twins_tests;

use final_template_policy::analysis_state_after_mrule;

/// The most `HCLoader` lets an affix rule apply in one word.
const FIELDWORKS_MAX_APPLICATIONS: u32 = 10;

/// How one rule dispatch goes on.
enum Attempt<'d> {
    /// The general entry point decides everything.
    Full,
    /// An affix the syntactic gates turned down: charged as an attempt, with no output.
    NotAdmitted,
    /// An affix through the gates with some allomorph that fits the shape's edges.
    Admitted {
        affix: &'d AffixProcessRuleDef,
        cache: &'d RuleCache,
        new_syn: pg_featstruct::FeatureStruct,
        dispatched: Dispatched<'d>,
    },
}

/// Where `apply_mrules`/`apply_templates` push each produced word instead of returning an owned `Vec<Word>` for the caller to concatenate -- the fix for the multiplicative re-flattening `docs/research/live-frontier-memory-bound.md` measured (`push` is the stratum's own dedup fold; `remaining`, when set, is `AnalyzerConfig::max_unapplications`'s live budget).
struct WordSink<'x> {
    push: &'x mut dyn FnMut(Word),
    remaining: Option<&'x Cell<usize>>,
}

impl WordSink<'_> {
    /// Once the output cap is reached, further pushes are refused; the descent keeps recursing but stops growing the output.
    fn done(&self) -> bool {
        self.remaining.is_some_and(|r| r.get() == 0)
    }

    fn push(&mut self, w: Word) {
        if !self.done() {
            (self.push)(w);
        }
    }
}

/// Ascending rule positions visited by a cascade: either all `0..n` or a filtered slice.
enum LivePositions<'a> {
    All(std::ops::Range<usize>),
    Filtered(std::iter::Copied<std::slice::Iter<'a, usize>>),
}

impl Iterator for LivePositions<'_> {
    type Item = usize;

    #[inline]
    fn next(&mut self) -> Option<usize> {
        match self {
            LivePositions::All(range) => range.next(),
            LivePositions::Filtered(iter) => iter.next(),
        }
    }
}

/// The stratum orchestrator. Borrows the caller's `WordBudget` rather than owning its own work counter.
pub(super) struct StratumAnalyzer<'g, 'f, 'r, 'c, 'b, 't> {
    g: &'g Grammar,
    stratum_id: StratumId,
    stratum: &'g pg_grammar_model::model::StratumDef,
    order: MorphRuleOrder,
    /// The stratum's morphological rules reversed; the cascade indexes this list, so the closure maps `i -> reversed[i]` to record the correct `MRuleId`.
    reversed_mrules: Vec<MRuleId>,
    cfg: AnalyzerConfig,
    budget: &'b WordBudget,
    /// The parse's shared shapes and syntactic feature structures; every word this stratum produces points into it.
    values: &'b SharedValues,
    /// Per-parse compounding memos (`AffixedMemo` and `SplitMemo`), or `None` to disable both.
    compound_memos: Option<&'b CompoundMemos>,
    /// The non-head lexicon filter, or `None` for unfiltered. See `NonHeadRootFilter`.
    non_head_root_filter: Option<NonHeadRootFilter<'f>>,
    /// The mrule/template selector, or `None` to admit every rule. See `RuleFilter`.
    rule_filter: Option<RuleFilter<'r>>,
    /// Per `MRuleId`, whether the selector admits it, decided once at construction; `None` when no selector restricts the parse.
    admitted_mrules: Option<Vec<bool>>,
    /// The compile-once FST cache; `None` recompiles per call. See `analyze_last_stratum` for why the fallback is still needed.
    cache: Option<&'c RuleCache>,
    /// The gated `--stats` collector, or `None` when stats collection is off; see `crate::stats`.
    stats: Option<&'b StatsCollector>,
    /// Caller-decided final-template prune policy for this stratum.
    policy: FinalTemplateAnalysisPolicy,
    /// The analysis-side trace sink; the analysis entry point passes whatever sink its caller holds.
    trace: &'t dyn TraceSink,
    trace_mode: crate::trace::TraceMode<'t>,
    /// The ambient trace cursor; call sites resolve `word.trace.unwrap_or(parent)` so successful (un)applications nest under the deepest event on that branch.
    parent: TraceHandle,
    /// The reversed template slot trie when there is no `RuleCache` to hold it.
    fallback_slot_trie: std::cell::OnceCell<SlotTrie>,
    /// The look-ahead tables when there is no `RuleCache` to hold them.
    fallback_material: std::cell::OnceCell<RequiredSlotTables>,
    /// The partial-rule look-ahead when there is no `RuleCache` to hold it.
    fallback_partial_lookahead: std::cell::OnceCell<crate::partial_lookahead::PartialRuleLookAhead>,
    /// `NonHeadLookup::required_root_rules` of this stratum.
    required_root_rules: Option<
        &'f std::collections::HashMap<
            MRuleId,
            crate::morph::required_root_gate::RequiredRootGateRule,
        >,
    >,
    /// The word as this stratum's phonology left it, kept only when some pre-unapply rule is gated on it.
    unapplied_phonology: std::cell::OnceCell<pg_shape::Shape>,
    required_roots: std::cell::OnceCell<u64>,
    /// Trail length on entry to this stratum so trail scans cover only rules undone in this stratum.
    entry_trail_len: Cell<usize>,
    /// Rules proven dead on this stratum's post-phonology input shape.
    dead_rules: std::cell::OnceCell<crate::morph::rule_reachability::DeadRules>,
    /// Ascending indices into `reversed_mrules` that are not dead, set only when some rule is dead.
    live_mrule_positions: std::cell::OnceCell<Vec<usize>>,
}

impl<'g, 'f, 'r, 'c, 'b, 't> StratumAnalyzer<'g, 'f, 'r, 'c, 'b, 't> {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn new(
        g: &'g Grammar,
        stratum_id: StratumId,
        cfg: AnalyzerConfig,
        non_head_root_filter: Option<NonHeadRootFilter<'f>>,
        rule_filter: Option<RuleFilter<'r>>,
        cache: Option<&'c RuleCache>,
        budget: &'b WordBudget,
        values: &'b SharedValues,
        compound_memos: Option<&'b CompoundMemos>,
        policy: FinalTemplateAnalysisPolicy,
        stats: Option<&'b StatsCollector>,
        trace: &'t dyn TraceSink,
        parent: TraceHandle,
    ) -> Self {
        let stratum = &g.strata[stratum_id.0 as usize];
        let admitted_mrules = admitted_mrule_flags(g, rule_filter);
        // A selector-excluded rule is neither attempted nor charged by the cascade.
        let reversed_mrules: Vec<MRuleId> = stratum
            .mrules
            .iter()
            .rev()
            .copied()
            .filter(|id| admitted_mrules.as_ref().is_none_or(|a| a[id.0 as usize]))
            .collect();
        StratumAnalyzer {
            g,
            stratum_id,
            stratum,
            order: stratum.mrule_order,
            reversed_mrules,
            cfg,
            budget,
            values,
            compound_memos,
            non_head_root_filter,
            rule_filter,
            admitted_mrules,
            cache,
            stats,
            policy,
            trace,
            trace_mode: trace.mode(),
            parent,
            fallback_slot_trie: std::cell::OnceCell::new(),
            fallback_material: std::cell::OnceCell::new(),
            fallback_partial_lookahead: std::cell::OnceCell::new(),
            required_root_rules: non_head_root_filter
                .and_then(|lookup| lookup.required_root_rules(stratum_id)),
            unapplied_phonology: std::cell::OnceCell::new(),
            required_roots: std::cell::OnceCell::new(),
            entry_trail_len: Cell::new(0),
            dead_rules: std::cell::OnceCell::new(),
            live_mrule_positions: std::cell::OnceCell::new(),
        }
    }

    /// Rule admission — `true` when no filter was supplied, matching C#'s `rule => true` default.
    #[inline]
    fn rule_admitted(&self, r: RuleRef) -> bool {
        match (r, &self.admitted_mrules) {
            (RuleRef::MRule(id), Some(admitted)) => admitted[id.0 as usize],
            _ => self.rule_filter.is_none_or(|f| f(r)),
        }
    }

    /// True when the selector excludes every rule of a non-empty `slot`, so its batch can produce nothing.
    fn slot_fully_excluded(&self, slot: &SlotDef) -> bool {
        !slot.rules.is_empty()
            && self
                .admitted_mrules
                .as_ref()
                .is_some_and(|a| !slot.rules.iter().any(|id| a[id.0 as usize]))
    }

    #[inline]
    fn is_rule_dead(&self, id: MRuleId) -> bool {
        self.dead_rules.get().is_some_and(|d| d.is_dead(id))
    }

    /// True when every rule of a non-empty `slot` is excluded or proven dead for this word.
    fn slot_fully_dead(&self, slot: &SlotDef) -> bool {
        !slot.rules.is_empty()
            && !slot
                .rules
                .iter()
                .any(|&id| self.rule_admitted(RuleRef::MRule(id)) && !self.is_rule_dead(id))
    }

    fn cooc_allomorph_index(&self) -> Option<&crate::exclude_anywhere::ExcludeAnywhereIndex> {
        self.cache
            .and_then(|c| c.facts().exclude_anywhere())
            .filter(|ex| ex.has_allomorph_rules())
    }

    /// The order-independent state key for `w` (`AnalyzerConfig::merge_equivalent`'s fold key), with each rule's count saturated at its `max_apps` -- readers compare `count >= max_apps` (and, for affix rules, `count >= FIELDWORKS_MAX_APPLICATIONS` when `max_apps` exceeds it), so counts above `max_apps` are behaviorally identical (C# does not saturate, `AnalysisStateKey.cs:14-34` -- deliberate divergence).
    fn state_key(&self, w: &Word) -> AnalysisStateKey {
        crate::analysis_state_key::key_of_with_cooc(
            w,
            &|id| self.max_apps(id),
            self.cooc_allomorph_index(),
        )
    }

    fn max_apps(&self, id: MRuleId) -> u32 {
        u32::from(self.g.mrules[id.0 as usize].max_apps())
    }

    /// True once the shared budget is exhausted; delegates to the shared `WordBudget`.
    fn over_budget(&self) -> bool {
        self.budget.over_budget()
    }

    /// Record `w` as abandoned by the ceiling that stopped the search, so a cut path is never silent.
    fn cut(&self, w: &Word) {
        if let (Some(recorder), Some(cause)) = (self.trace_mode.recorder(), self.budget.cut_cause())
        {
            recorder.record_terminal(
                w,
                Decision::Cut {
                    cause,
                    stratum: w.stratum,
                },
            );
        }
    }

    /// True when an opaque rule of this stratum was undone after stratum entry on `w`'s trail.
    fn has_opaque_rule_on_trail(&self, w: &Word) -> bool {
        let Some(lookup) = self.non_head_root_filter else {
            return false;
        };
        let entry = self.entry_trail_len.get();
        let len = w.trail.len();
        if len < entry {
            return true;
        }
        w.trail
            .slots_rev()
            .take(len - entry)
            .any(|(id, _)| id.is_some_and(|m| lookup.is_opaque_rule_in_stratum(self.stratum_id, m)))
    }

    /// Queries `required_roots_present_for` while recording branch-census work and refusals.
    fn query_required_roots(&self, shape: &pg_shape::Shape, wanted: u64) -> u64 {
        let Some(lookup) = self.non_head_root_filter else {
            return u64::MAX;
        };
        let census = crate::branch_census::enabled();
        let start = census.then(|| (self.budget.work_steps(), web_time::Instant::now()));
        let bits = lookup.required_roots_present_for(self.stratum_id, shape, wanted);
        if let Some((work0, t0)) = start {
            crate::branch_census::record_gate_required_root_work(
                (self.budget.work_steps() - work0) as u64,
                t0.elapsed().as_nanos() as u64,
            );
        }
        bits
    }

    /// Whether `id` requires something no root in this word can give (pre-unapplication mode only).
    fn lacks_required_root(&self, id: MRuleId, w: &Word) -> bool {
        let Some(&gate_rule) = self.required_root_rules.and_then(|rules| rules.get(&id)) else {
            return false;
        };
        if gate_rule.mode != crate::morph::required_root_gate::RequiredRootMode::PreUnapply {
            return false;
        }
        let census = crate::branch_census::enabled();
        let present = if gate_rule.check_trail_shape && self.has_opaque_rule_on_trail(w) {
            self.query_required_roots(&w.shape, gate_rule.wanted)
        } else if let Some(&bits) = self.required_roots.get() {
            bits
        } else {
            let (Some(lookup), Some(shape)) =
                (self.non_head_root_filter, self.unapplied_phonology.get())
            else {
                return false;
            };
            let pre_wanted = self.required_root_rules.map_or(0, |rules| {
                rules
                    .values()
                    .filter(|r| {
                        r.mode == crate::morph::required_root_gate::RequiredRootMode::PreUnapply
                    })
                    .fold(0u64, |acc, r| acc | r.wanted)
            });
            let start = census.then(|| (self.budget.work_steps(), web_time::Instant::now()));
            let bits = lookup.required_roots_present_for(self.stratum_id, shape, pre_wanted);
            if let Some((work0, t0)) = start {
                crate::branch_census::record_gate_required_root_work(
                    (self.budget.work_steps() - work0) as u64,
                    t0.elapsed().as_nanos() as u64,
                );
            }
            // A scan run while work is suspended (e.g. dead-rule observer replay) must not cache a free answer for later live rules.
            if !pg_fst::work::suspended() && !pg_fst::work::stopped() {
                let _ = self.required_roots.set(bits);
            }
            bits
        };
        let refused = present & gate_rule.wanted == 0;
        if census && refused {
            crate::branch_census::record_gate_required_root_refusal();
        }
        refused
    }

    /// Drops `PostUnapply` outputs whose unapplied shape contains no root satisfying `id`'s predicate.
    fn filter_post_unapply_roots(&self, id: MRuleId, prior_apps: u32, outs: &mut Vec<Word>) {
        if outs.is_empty() {
            return;
        }
        let Some(&gate_rule) = self.required_root_rules.and_then(|rules| rules.get(&id)) else {
            return;
        };
        if gate_rule.mode != crate::morph::required_root_gate::RequiredRootMode::PostUnapply
            || prior_apps + 1 < gate_rule.gate_at_app
        {
            return;
        }
        let census = crate::branch_census::enabled();
        outs.retain(|o| {
            if pg_fst::work::stopped() {
                return true;
            }
            let keep =
                self.query_required_roots(&o.shape, gate_rule.wanted) & gate_rule.wanted != 0;
            if census && !keep {
                crate::branch_census::record_gate_required_root_refusal();
            }
            keep
        });
    }

    fn tick(&self) -> bool {
        self.budget.tick()
    }

    /// What the rules dispatched on `w`'s shape share, or `None` for a tree trace, which attempts every rule in full.
    fn dispatch_shape<'a>(&'a self, w: &Word) -> Option<DispatchShape<'a>> {
        if self.trace_mode.is_tree() || self.over_budget() {
            return None;
        }
        let rows = self
            .cache
            .and_then(|c| c.edge_candidates(self.g, self.stratum.table, &w.shape));
        Some(DispatchShape::new(rows))
    }

    /// Unapply a single morphological rule and record the bookkeeping on every output; `morph::analyze` stays semantics-pure.
    fn apply_one_mrule(
        &self,
        id: MRuleId,
        w: &Word,
        role: RuleInvocationRole,
        dispatch: Option<&DispatchShape<'_>>,
    ) -> Vec<Word> {
        if !crate::branch_census::enabled() {
            return self.apply_one_mrule_uncounted(id, w, role, dispatch, self.stats);
        }
        let parent = crate::branch_census::node(w);
        let may_compound = (w.non_heads().len() as u32 + 1) < self.cfg.max_stem_count
            && self.g.strata[..=self.stratum_id.0 as usize]
                .iter()
                .any(|st| {
                    st.mrules.iter().any(|m| {
                        matches!(self.g.mrules[m.0 as usize], MorphRuleDef::Compounding(_))
                    })
                });
        if may_compound {
            crate::branch_census::mark_may_compound(parent);
        }
        let work0 = self.budget.work_steps();
        let t0 = web_time::Instant::now();
        let outs = self.apply_one_mrule_uncounted(id, w, role, dispatch, self.stats);
        crate::branch_census::charge_analysis(
            parent,
            (self.budget.work_steps() - work0) as u64,
            t0.elapsed().as_nanos() as u64,
        );
        for o in &outs {
            crate::branch_census::edge(parent, crate::branch_census::node(o));
        }
        outs
    }

    /// Replays a dead rule solely for rejection-observer events, without charging work or polluting stats.
    pub(super) fn replay_dead_rule(
        &self,
        id: MRuleId,
        w: &Word,
        role: RuleInvocationRole,
        dispatch: Option<&DispatchShape<'_>>,
    ) {
        let _free = pg_fst::work::active_budget().map(|b| b.suspend());
        let _outs = self.apply_one_mrule_uncounted(id, w, role, dispatch, None);
    }

    fn apply_one_mrule_uncounted(
        &self,
        id: MRuleId,
        w: &Word,
        role: RuleInvocationRole,
        dispatch: Option<&DispatchShape<'_>>,
        stats: Option<&StatsCollector>,
    ) -> Vec<Word> {
        // Checked before the budget tick: a rejected-by-gate rule was never attempted.
        if !self.rule_admitted(RuleRef::MRule(id)) {
            return Vec::new();
        }
        if self.over_budget() {
            self.cut(w);
            return Vec::new();
        }
        let rule = &self.g.mrules[id.0 as usize];
        // Depth gate; see `AnalyzerConfig::max_stem_count`. Outside `tick()`, same reason as the gate above.
        if matches!(rule, MorphRuleDef::Compounding(_))
            && w.non_heads().len() as u32 + 1 >= self.cfg.max_stem_count
        {
            return Vec::new();
        }
        // Once unapplied on `w`'s trail `max_apps` times, skipped for this candidate; outside `tick()`.
        let prior_apps = w.trail.count_of(id);
        if prior_apps >= u32::from(rule.max_apps()) {
            return Vec::new();
        }
        // Synthesis rejects this pair at the outer rule's feature gate for every root (pair_gate.rs).
        if let (Some(cache), MorphRuleDef::AffixProcess(_)) = (self.cache, rule) {
            if let Some(dead) = cache.mpr_dead_pairs() {
                if let Some((Some(outer), _)) = w.trail.slots_rev().next() {
                    if dead.is_dead(outer, id) {
                        return Vec::new();
                    }
                }
            }
        }
        // Skip early co-occurrence pruning only under tree tracing so `why_not` reports the full validity failure.
        if !self.trace_mode.is_tree() {
            if let (Some(cache), MorphRuleDef::AffixProcess(affix)) = (self.cache, rule) {
                if crate::exclude_anywhere::reject_rule(
                    cache,
                    self.g,
                    w,
                    affix,
                    self.trace_mode.recorder(),
                ) {
                    return Vec::new();
                }
            }
        }
        let _obj_time = stats.map(|stats| {
            stats.time_enter(
                crate::stats::ObjectKind::MorphRule,
                self.stratum_id,
                id.0,
                crate::stats::ALLOMORPH_NONE,
                crate::stats::Direction::Analysis,
            )
        });
        // `morph`'s allomorph loops record attempts/work/outputs themselves now; see `crate::stats::MRuleStatsCtx`.
        let mstats = stats.map(|stats| crate::stats::MRuleStatsCtx {
            stats,
            stratum: self.stratum_id,
            id,
            direction: crate::stats::Direction::Analysis,
        });
        let attempt = match (dispatch, self.cache, rule) {
            (Some(shape), Some(cache), MorphRuleDef::AffixProcess(affix))
                if cache.edge_prefilter() && cache.edge_index_enabled() =>
            {
                match self.dispatch_affix(id, affix, w, shape, cache, mstats) {
                    Some(attempt) => attempt,
                    None => return Vec::new(),
                }
            }
            _ => Attempt::Full,
        };
        // Checked after cheap rule/edge guards and before the budget tick: never scan the root trie for a rule that cannot apply.
        if !matches!(attempt, Attempt::NotAdmitted) && self.lacks_required_root(id, w) {
            return Vec::new();
        }
        if !self.tick() {
            self.cut(w);
            return Vec::new();
        }
        // Threaded into `morph::ana_compound` rather than post-filtering: root-allomorph resolution must join `ana_compound_subrule`'s own per-subrule dedup scope.
        let node_parent = w.trace.unwrap_or(self.parent);
        let selected = self
            .non_head_root_filter
            .zip(self.rule_filter)
            .map(|(inner, rule_filter)| crate::stratum::SelectedLookup { inner, rule_filter });
        let root_filter: Option<NonHeadRootFilter> = match &selected {
            Some(selected) => Some(selected),
            None => self.non_head_root_filter,
        };
        let mut outs = match attempt {
            Attempt::NotAdmitted => Vec::new(),
            Attempt::Admitted {
                affix,
                cache,
                new_syn,
                dispatched,
            } => morph::analyze_admitted_affix(
                self.g,
                id,
                w,
                affix,
                cache,
                mstats,
                self.cfg.prune_disagreeing_copies,
                self.trace_mode.recorder(),
                Some(self.budget.shape_graph()),
                new_syn,
                dispatched,
            ),
            Attempt::Full => match (rule, root_filter) {
                (MorphRuleDef::Compounding(_), Some(filter)) => match self.cache {
                    Some(cache) => morph::analyze_cached_with_root_filter_traced(
                        self.g,
                        id,
                        w,
                        rule,
                        cache,
                        filter,
                        mstats,
                        self.trace,
                        node_parent,
                        self.cfg.prune_disagreeing_copies,
                        Some(self.budget.shape_graph()),
                        self.compound_memos,
                        dispatch,
                        self.admitted_mrules.as_deref(),
                    ),
                    None => morph::analyze_with_root_filter_stats(
                        self.g,
                        w,
                        rule,
                        filter,
                        mstats,
                        self.cfg.prune_disagreeing_copies,
                    ),
                },
                _ => match self.cache {
                    Some(cache) => morph::analyze_cached_traced(
                        self.g,
                        id,
                        w,
                        rule,
                        cache,
                        mstats,
                        self.trace,
                        node_parent,
                        self.cfg.prune_disagreeing_copies,
                        Some(self.budget.shape_graph()),
                    ),
                    None => morph::analyze_stats(
                        self.g,
                        w,
                        rule,
                        mstats,
                        self.cfg.prune_disagreeing_copies,
                    ),
                },
            },
        };
        drop(_obj_time);
        if pg_fst::work::stopped() {
            self.cut(w);
            return Vec::new();
        }
        // Past FieldWorks' own ceiling a no-op affix rule is not repeated, or a huge `multipleApplication` exhausts the stack.
        if matches!(rule, MorphRuleDef::AffixProcess(_))
            && prior_apps >= FIELDWORKS_MAX_APPLICATIONS
        {
            outs.retain(|o| o.shape != w.shape || o.syn_fs != w.syn_fs);
        }
        // Post-unapply gating runs outside `match_affix_cached` so `ShapeGraph` stays independent of root gates.
        self.filter_post_unapply_roots(id, prior_apps, &mut outs);
        if pg_fst::work::stopped() {
            self.cut(w);
            return Vec::new();
        }
        // PORT-CORRESPONDENCE: `AnalysisAffixProcessRule` leaves `FinalTemplateState` alone for a clitic rule, in a template slot or not.
        let keeps_template_state =
            matches!(rule, MorphRuleDef::AffixProcess(def) if self.g.affix_rule_is_clitic(def));
        for o in &mut outs {
            let selected = if matches!(rule, MorphRuleDef::AffixProcess(_)) {
                Some(
                    o.analysis_allomorph
                        .take()
                        .expect("affix analysis did not record its allomorph"),
                )
            } else {
                o.analysis_allomorph = None;
                None
            };
            self.values.share(o);
            // Analysis always records the known rule; the null case only arises from generation seeding a bare non-head directly.
            o.trail.push(Some(id), selected);
            o.mrule_app_index = o.trail.len() as i32 - 1;
            // `morph::ana_compound` already pushed the split-off non-head; this pairs that push with the index bump.
            o.non_head_app_index = o.non_heads().len() as i32 - 1;
            if self.policy.enforce && !keeps_template_state {
                o.flags.final_template_state = analysis_state_after_mrule(
                    role,
                    matches!(rule, MorphRuleDef::Realizational(_)),
                );
            } else if self.policy.owe_partial {
                // A synthesis-partial rule may follow a final template and pays an owed partial debt.
                if matches!(
                    rule,
                    MorphRuleDef::AffixProcess(def)
                        if def.is_partial() && !self.g.affix_rule_is_clitic(def)
                ) {
                    o.flags.set_needs_partial(false);
                    o.flags.final_template_state = crate::word::FinalTemplateState::None;
                } else if !keeps_template_state {
                    o.flags.final_template_state = analysis_state_after_mrule(
                        role,
                        matches!(rule, MorphRuleDef::Realizational(_)),
                    );
                }
            } else if self.policy.refine {
                // A partial rule may run after a final template in synthesis, so it never arms the refusal.
                if matches!(rule, MorphRuleDef::AffixProcess(def) if def.is_partial()) {
                    o.flags.final_template_state = crate::word::FinalTemplateState::None;
                } else if !keeps_template_state {
                    let state = analysis_state_after_mrule(
                        role,
                        matches!(rule, MorphRuleDef::Realizational(_)),
                    );
                    // Armed only where the check can act, so words it cannot prune merge as before.
                    o.flags.final_template_state = if self.refine_applies(o) {
                        state
                    } else {
                        crate::word::FinalTemplateState::None
                    };
                }
            }
            if let Some(recorder) = self.trace_mode.recorder() {
                o.trace = recorder.advance(w.trace);
            }
        }
        outs
    }

    /// Decides an affix rule for `w` before its attempt is charged: the edge index, then the syntactic gates, then the allomorph edges. `None` is a refusal, charged and reported here.
    fn dispatch_affix<'d>(
        &self,
        id: MRuleId,
        affix: &'d AffixProcessRuleDef,
        w: &Word,
        shape: &'d DispatchShape<'d>,
        cache: &'d RuleCache,
        mstats: Option<crate::stats::MRuleStatsCtx>,
    ) -> Option<Attempt<'d>> {
        let gate =
            |stats| morph::ana_syn_gate(self.g, affix.required_syn_fs, affix.out_syn_fs, w, stats);
        if shape.index_rejects(id) && gate(None) {
            // Recorded only for a refusal; `admit_affix` records the check of every other rule.
            if mstats.is_some() {
                gate(mstats);
            }
            self.charge_refusal(shape, w);
            return None;
        }
        let Some(new_syn) = morph::admit_affix(self.g, id, w, affix, cache, mstats) else {
            return Some(Attempt::NotAdmitted);
        };
        let (first_fit, built) = shape.first_fit(self.g, cache, affix, &w.shape);
        if let (true, Some(stats)) = (built, mstats) {
            stats.record_segs_of_build();
        }
        let Some(first_fit) = first_fit else {
            self.charge_refusal(shape, w);
            // What the full attempt would have reported for each allomorph.
            if let Some(recorder) = self.trace_mode.recorder() {
                let table = owning_table_for_morpheme(self.g, affix.morpheme).unwrap_or(TableId(0));
                for allo in &affix.allomorphs {
                    if cache.allomorph(allo.id).ana_lhs.is_some() {
                        morph::report_pattern_no_match(recorder, w, allo.id, table);
                    }
                }
            }
            return None;
        };
        Some(Attempt::Admitted {
            affix,
            cache,
            new_syn,
            dispatched: Dispatched { shape, first_fit },
        })
    }

    /// The refusals of one dispatch set share one charged step.
    fn charge_refusal(&self, shape: &DispatchShape<'_>, w: &Word) {
        if shape.charge_needed() && !pg_fst::work::consume() {
            self.cut(w);
        }
    }

    /// The mrule cascade over the reversed rule list: permutation for `Linear`, combination for `Unordered`, deduped by full word key.
    fn run_mrule_cascade(&self, input: &Word) -> crate::cascade::CascadeOutput<Word> {
        let dead = self.dead_rules.get().filter(|d| !d.is_empty());
        let live_pos = self.live_mrule_positions.get().map(Vec::as_slice);
        let prepare = |w: &Word, rule_index: usize, applied: Option<&[bool]>| {
            if let (Some(recorder), Some(dead)) = (self.trace_mode.recorder(), dead) {
                if !self.over_budget()
                    && self
                        .reversed_mrules
                        .iter()
                        .enumerate()
                        .skip(rule_index)
                        .any(|(i, &id)| dead.is_dead(id) && applied.is_none_or(|a| !a[i]))
                {
                    if recorder.is_saturated() {
                        recorder.note_skipped_replay();
                    } else {
                        let dead_dispatch = self.dispatch_shape(w);
                        for (i, &id) in self.reversed_mrules.iter().enumerate().skip(rule_index) {
                            if dead.is_dead(id) && applied.is_none_or(|a| !a[i]) {
                                self.replay_dead_rule(
                                    id,
                                    w,
                                    RuleInvocationRole::Ordinary,
                                    dead_dispatch.as_ref(),
                                );
                            }
                        }
                    }
                }
            }
            self.dispatch_shape(w)
        };
        let apply_rule = |i: usize, w: &Word, dispatch: &Option<DispatchShape<'_>>| {
            self.apply_one_mrule(
                self.reversed_mrules[i],
                w,
                RuleInvocationRole::Ordinary,
                dispatch.as_ref(),
            )
        };
        let key = |w: &Word| w.dedup_key();
        let casc = Cascade::new(true, usize::MAX)
            .with_rule_work_owner(
                self.stats,
                self.stratum_id,
                &self.reversed_mrules,
                crate::stats::Direction::Analysis,
            )
            .with_twins(twins::CascadeTwins {
                budget: self.budget,
                observed: self.observed(),
                cooc: self
                    .cache
                    .and_then(|c| c.facts().exclude_anywhere())
                    .filter(|ex| ex.has_allomorph_rules()),
            });
        let n = self.reversed_mrules.len();
        let positions = |_: &Word| match live_pos {
            Some(pos) => LivePositions::Filtered(pos.iter().copied()),
            None => LivePositions::All(0..n),
        };
        let out = match self.order {
            MorphRuleOrder::Linear => {
                casc.permutation_at(n, input.clone(), &positions, &prepare, &apply_rule, &key)
            }
            MorphRuleOrder::Unordered => {
                casc.combination_at(n, input.clone(), &positions, &prepare, &apply_rule, &key)
            }
        };
        if frontier_profile::enabled() {
            frontier_profile::record_raw_cascade(
                out.words.len(),
                crate::word::bytes::estimate_words_bytes(&out.words),
            );
        }
        out
    }

    /// Run the mrule cascade, then per stratum order interleave templates, streaming each output into `sink` (see `WordSink`) rather than returning an owned subtree.
    fn apply_mrules(&self, input: &Word, sink: &mut WordSink<'_>) {
        if self.over_budget() || self.owes_impossible_partial(input) {
            if self.over_budget() {
                self.cut(input);
            }
            return;
        }
        if sink.done() {
            return;
        }
        let _depth = frontier_profile::enabled().then(frontier_profile::DepthGuard::enter);
        // `.Distinct(...)` in C# is redundant here — the cascade already deduped by key.
        let cascade = self.run_mrule_cascade(input);
        let _memory = cascade.memory;
        for w in cascade.words {
            if self.budget.word_capped() {
                self.cut(&w);
                break;
            }
            if sink.done() {
                break;
            }
            match self.order {
                MorphRuleOrder::Linear => sink.push(w),
                MorphRuleOrder::Unordered => {
                    self.apply_templates(&w, &mut *sink);
                    sink.push(w);
                }
            }
        }
    }

    /// Port of `AnalysisStratumRule.Apply`.
    // map_entry: saving one hash here would restructure the dedup block this port mirrors statement for statement.
    #[allow(clippy::map_entry)]
    pub(super) fn analyze(
        &self,
        mut input: Word,
        root_gate: Option<RootGate>,
    ) -> StoredStratumAnalysis {
        let census = crate::branch_census::enabled();
        let received = census.then(|| crate::branch_census::node(&input));
        // Fires against the word exactly as received, before the clone below; the resolved parent is reused for the matching end-event calls.
        let node_parent = input.trace.unwrap_or(self.parent);
        if self.trace_mode.is_tree() {
            self.trace
                .begin_unapply_stratum(node_parent, self.stratum_id, &input);
        }

        // Records the incoming word as `Source` so `expand_alternatives` can later walk the per-stratum spine.
        let source = Rc::new(input.clone());
        input.stratum = self.stratum_id;
        // PORT-CORRESPONDENCE: `AnalysisStratumRule.Apply` clears the template state only on a blocking stratum; it crosses any other.
        if self
            .g
            .is_blocking_stratum(self.stratum_id, |s| self.rule_admitted(RuleRef::Stratum(s)))
        {
            input.flags.final_template_state = crate::word::FinalTemplateState::None;
        }
        if self.policy.clear_entry_state {
            input.flags.final_template_state = crate::word::FinalTemplateState::None;
        }
        input.source = Some(source.clone());
        input.alternatives.clear();

        // A pinned copy's spellings hold only in the stratum that restored it; an inner stratum's rules widen it as usual.
        input.shape = input.shape.unpinned();
        // A linear cascade over the prules reversed, applied in place with no per-prule cursor advance (a deliberately coarser trace depth).
        let prule_start = census.then(|| (self.budget.work_steps(), web_time::Instant::now()));
        for &pid in self.stratum.prules.iter().rev() {
            if !self.budget.analysis_unit() {
                self.cut(&input);
                break;
            }
            let prule_stats = self.stats.map(|stats| PRuleStatsCtx {
                stats,
                stratum: self.stratum_id,
                id: pid,
                direction: crate::stats::Direction::Analysis,
            });
            let _phon_time = prule_stats.map(PRuleStatsCtx::time);
            let result = match &self.g.prules[pid.0 as usize] {
                pg_grammar_model::model::PhonRuleDef::Rewrite(r) => {
                    let rewritten = match self.cache {
                        Some(cache) => rewrite::analysis::analyze_cached_traced(
                            self.g,
                            pid,
                            r,
                            &input.shape,
                            cache,
                            prule_stats,
                            self.trace,
                            self.parent,
                            self.cfg.remove_redundant_deletion_unapplications,
                            self.cfg.deletion_tails,
                        ),
                        None => rewrite::analysis::analyze_traced(
                            self.g,
                            pid,
                            r,
                            &input.shape,
                            prule_stats,
                            self.trace,
                            self.parent,
                            self.cfg.remove_redundant_deletion_unapplications,
                        ),
                    };
                    if let Some(recorder) = self.trace_mode.recorder() {
                        if rewritten.is_empty() {
                            if self.budget.search_stopped() {
                                self.cut(&input);
                            } else {
                                recorder.record_at(
                                    &input,
                                    Decision::RewriteNoOutput {
                                        rule: pid,
                                        analysis: true,
                                    },
                                );
                            }
                        }
                    }
                    rewritten
                }
                pg_grammar_model::model::PhonRuleDef::Metathesis(r) => {
                    // `rewrite` records its own counters; `metathesis` takes no stats context.
                    if let Some(ctx) = prule_stats {
                        ctx.record_attempt(input.shape.len() as u64);
                    }
                    let out = match self.cache {
                        Some(cache) => metathesis::analyze_cached_traced(
                            pid,
                            r,
                            &input.shape,
                            cache.prule_metathesis(pid),
                            self.trace,
                            self.parent,
                        ),
                        None => metathesis::analyze_traced(
                            self.g,
                            pid,
                            r,
                            &input.shape,
                            self.trace,
                            self.parent,
                        ),
                    };
                    if let Some(ctx) = prule_stats {
                        ctx.record_outcome(out.len() as u64);
                    }
                    out
                }
            };
            let applied = !result.is_empty();
            drop(_phon_time);
            if applied && self.stats.is_some() {
                input
                    .applied_phonological_rules_mut()
                    .push((self.stratum_id, pid));
            }
            if let Some(s) = result.into_iter().next() {
                input.shape = s;
                if let Some(recorder) = self.trace_mode.recorder() {
                    input.trace = recorder.advance(input.trace);
                }
            }
        }
        if let Some((work0, t0)) = prule_start {
            crate::branch_census::record_prule(
                (self.budget.work_steps() - work0) as u64,
                t0.elapsed().as_nanos() as u64,
            );
        }
        self.values.share(&mut input);
        self.entry_trail_len.set(input.trail.len());
        if self.required_root_rules.is_some_and(|rules| {
            rules
                .values()
                .any(|r| r.mode == crate::morph::required_root_gate::RequiredRootMode::PreUnapply)
        }) {
            let _ = self.unapplied_phonology.set(input.shape.clone());
        }
        if !self.trace_mode.is_tree() && !self.over_budget() {
            if let Some(cache) = self.cache {
                let allow_syn_mpr = self
                    .non_head_root_filter
                    .is_none_or(|lookup| !lookup.has_external_roots());
                let dead = cache.dead_rules(self.g, self.stratum_id, &input.shape, allow_syn_mpr);
                if !dead.is_empty() {
                    let live: Vec<usize> = self
                        .reversed_mrules
                        .iter()
                        .enumerate()
                        .filter_map(|(i, &id)| (!dead.is_dead(id)).then_some(i))
                        .collect();
                    if live.len() < self.reversed_mrules.len() {
                        let _ = self.live_mrule_positions.set(live);
                    }
                    let _ = self.dead_rules.set(dead);
                }
            }
        }

        // The first end-event, for `input` itself, placed before any nested template/mrule event since C#'s lazy evaluation reaches it first there and this port is eager.
        if self.trace_mode.is_tree() {
            self.trace
                .end_unapply_stratum(node_parent, self.stratum_id, &input);
        }

        // The visited set: analysis state -> canonical word index, held as positions in `words` and compared exactly against the canonical itself (`AnalysisStateKey::matches_word`), so no canonical's key is stored. The seed's state is deliberately not registered (AnalysisStratumRule.cs never seeds `wordCache` from `input`).
        let mut state_words = PositionIndex::default();
        // The output words, each stored as its difference from `input`, with the `WordKey` index an identity-fallback fold (below) finds its canonical by.
        let mut words = Canonicals::of_base(input.clone());
        // This call's own running byte total, the `record_live_bytes` companion to `words.len()`.
        let live_bytes = Cell::new(estimate_word_bytes(&input) as u64);
        // Per-canonical dedup state for `dedup_alternative`, below.
        let mut alt_keys: AltKeys = HashMap::default();
        if let Some(received) = received {
            crate::branch_census::edge(received, crate::branch_census::node(&input));
        }
        // Only the merge keeps alternatives, so without it there is nothing to drop.
        let root_gate = root_gate.filter(|_| self.cfg.merge_equivalent);
        // What the gate said of each word it was asked about, by the word's position; grown only when the gate is asked.
        let mut rooted: Vec<Option<bool>> = Vec::new();
        // An arrival that folds into canonical `idx` is kept as an alternative unless the gate, once the output is large enough to ask it, finds the canonical rootless.
        let early_root_delta = Cell::new(0u64);
        let keeps_alternatives =
            |rooted: &mut Vec<Option<bool>>, words: &Canonicals, idx: usize| {
                root_gate.is_none_or(|gate| {
                    if words.len() < gate.from_words {
                        return true;
                    }
                    if rooted.len() < words.len() {
                        rooted.resize(words.len(), None);
                    }
                    *rooted[idx].get_or_insert_with(|| {
                        if !census {
                            return (gate.has_root)(&words.word(idx));
                        }
                        let work0 = self.budget.work_steps();
                        let t0 = web_time::Instant::now();
                        let viable = (gate.has_root)(&words.word(idx));
                        let work = (self.budget.work_steps() - work0) as u64;
                        early_root_delta.set(early_root_delta.get() + work);
                        crate::branch_census::record_early_root_check(
                            work,
                            t0.elapsed().as_nanos() as u64,
                        );
                        viable
                    })
                })
            };
        words.push_new(&input.dedup_key(), input.clone());
        if self.budget.word_capped() {
            self.cut(&input);
            return StoredStratumAnalysis {
                words,
                capped: true,
            };
        }

        // A live count-down on candidates beyond the seed, unset by default -- a plain stop past the cap, no exception.
        let remaining =
            (self.cfg.max_unapplications > 0).then(|| Cell::new(self.cfg.max_unapplications));
        // The stratum's own dedup fold, now also the sink `apply_templates`/`apply_mrules` stream into directly -- the one durable accumulator this stratum call ever holds (`docs/research/live-frontier-memory-bound.md`).
        let mut fold = |mut w: Word| {
            if self.budget.word_capped() {
                self.cut(&w);
                return;
            }
            let fold_start = census.then(|| {
                (
                    self.budget.work_steps(),
                    web_time::Instant::now(),
                    early_root_delta.get(),
                )
            });
            let mut merged = false;
            let run = || {
                let pre_fold = census.then(|| crate::branch_census::node(&w));
                w.source = Some(source.clone());
                let dedup_key = w.dedup_key();
                if let Some(pre_fold) = pre_fold {
                    crate::branch_census::edge(pre_fold, crate::branch_census::node(&w));
                }
                let state_key = self.cfg.merge_equivalent.then(|| {
                    use std::hash::BuildHasher;
                    let key = self.state_key(&w);
                    let hash = fold_hash(rustc_hash::FxBuildHasher.hash_one(&key));
                    (key, hash)
                });
                if let Some((state_key, state_hash)) = &state_key {
                    let state_canonical = state_words.find(*state_hash, |at| {
                        // A canonical's own syntactic features are widened once alternatives arrive; the features its key was taken with are the ones `alt_keys` froze at the first arrival.
                        let keyed_syn_fs = alt_keys
                            .get(&at)
                            .map_or(words.syn_fs(at), |seen| &seen.canonical_syn_fs);
                        state_key.matches_fields_with_cooc(
                            &words.key_fields(at),
                            keyed_syn_fs,
                            &|id| self.max_apps(id),
                            self.cooc_allomorph_index(),
                        )
                    });
                    let canonical = state_canonical.or_else(|| words.position(&dedup_key));
                    if let (true, Some(idx)) = (census, canonical) {
                        crate::branch_census::alias(
                            crate::branch_census::node(&words.word(idx)),
                            crate::branch_census::node(&w),
                        );
                    }
                    if let Some(idx) = state_canonical {
                        if !keeps_alternatives(&mut rooted, &words, idx) {
                            if census {
                                crate::branch_census::record_early_root_refusal();
                            }
                            if let Some(recorder) = self.trace_mode.recorder() {
                                recorder
                                    .record_at(&w, Decision::RootNotViable { stratum: w.stratum });
                            }
                            return;
                        }
                        merged = true;
                        if let Some(w) = dedup_alternative(
                            &mut words,
                            &mut alt_keys,
                            idx,
                            &dedup_key,
                            w,
                            &|f| self.g.syn_features.mask(f),
                            self.trace_mode.recorder(),
                        ) {
                            words.fold_alternative(idx, w);
                            let stored = words.alternatives(idx).iter().next_back();
                            live_bytes.set(
                                live_bytes.get()
                                    + stored.map_or(0, |alt| alt.estimated_bytes()) as u64,
                            );
                        }
                        return;
                    }
                    // `WordKey` ignores syntactic FS, so a distinct state key can still collide here; fold rather than let output dedup drop it silently.
                    if let Some(idx) = words.position(&dedup_key) {
                        if !keeps_alternatives(&mut rooted, &words, idx) {
                            if census {
                                crate::branch_census::record_early_root_refusal();
                            }
                            if let Some(recorder) = self.trace_mode.recorder() {
                                recorder
                                    .record_at(&w, Decision::RootNotViable { stratum: w.stratum });
                            }
                            return;
                        }
                        merged = true;
                        if let Some(w) = dedup_alternative(
                            &mut words,
                            &mut alt_keys,
                            idx,
                            &dedup_key,
                            w,
                            &|f| self.g.syn_features.mask(f),
                            self.trace_mode.recorder(),
                        ) {
                            words.fold_alternative(idx, w);
                            let stored = words.alternatives(idx).iter().next_back();
                            live_bytes.set(
                                live_bytes.get()
                                    + stored.map_or(0, |alt| alt.estimated_bytes()) as u64,
                            );
                        }
                        return;
                    }
                }
                // The second end-event, once per surviving candidate; must NOT be gated on the `output_keys` insert below, since a key-duplicate still fires it.
                if self.trace_mode.is_tree() {
                    let w_parent = w.trace.unwrap_or(node_parent);
                    self.trace
                        .end_unapply_stratum(w_parent, self.stratum_id, &w);
                }
                if let Some(idx) = words.position(&dedup_key) {
                    merged = true;
                    if let Some(recorder) = self.trace_mode.recorder() {
                        recorder.merged(&w, words.trace_at(idx), true);
                    }
                } else {
                    // Registered only once the word is certain to reach the output, so a rejected word never becomes a canonical.
                    if let Some((_, state_hash)) = state_key {
                        state_words.insert(state_hash, words.len());
                    }
                    live_bytes.set(live_bytes.get() + estimate_word_bytes(&w) as u64);
                    words.push_new(&dedup_key, w);
                    if let Some(r) = &remaining {
                        r.set(r.get().saturating_sub(1));
                    }
                }
                // The durable accumulator's size plus the live recursion depth: everything this stratum call can hold at once, now that no level returns an owned subtree (`docs/research/live-frontier-memory-bound.md`).
                if frontier_profile::enabled() {
                    frontier_profile::record_live_words(
                        words.len() as u64 + frontier_profile::current_depth(),
                    );
                    frontier_profile::record_live_bytes(live_bytes.get());
                }
            };
            run();
            if let Some((work0, t0, early0)) = fold_start {
                let total_work = (self.budget.work_steps() - work0) as u64;
                let early_work = early_root_delta.get().saturating_sub(early0);
                crate::branch_census::record_dedup(
                    total_work.saturating_sub(early_work),
                    t0.elapsed().as_nanos() as u64,
                    merged,
                );
            }
        };
        let mut sink = WordSink {
            push: &mut fold,
            remaining: remaining.as_ref(),
        };
        if !self.owes_impossible_partial(&input) {
            self.apply_templates(&input, &mut sink);
            self.apply_mrules(&input, &mut sink);
        }

        // `HC_WORD_STATS=1`: attribute this stratum pass's `words` to their own fields (docs/research/word-memory-trace.md).
        if crate::word_stats::enabled() {
            crate::word_stats::record_live_words(&words.words().collect::<Vec<_>>());
        }

        StoredStratumAnalysis {
            words,
            capped: self.budget.capped(),
        }
    }
}
