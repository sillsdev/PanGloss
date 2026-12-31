use super::affixed_non_head::{self, rule_takes_affixed_non_head};
use super::analysis_affix::{build_analysis_lhs, AnalysisLhs};
use super::analysis_non_head::{
    active_non_head_strata, first_member_span, non_head_is_left_edge_copy, non_head_prefix_walk,
    resolve_found_non_head_roots, NonHeadPrefix,
};
use super::analysis_syntactic::ana_syn_fs;
use super::duplicates::{covers, push_unless_covered};
use super::lanes::{group_name, group_name_into};
use super::transfer::{compile_parts, freeze_out, generate_shape, segs_of};
use super::{
    record_analysis_reach, record_analysis_segs_of, record_mrule_invocation_end,
    record_mrule_none_residual,
};
use crate::bridge::BridgeError;
use crate::observations::{Decision, Recorder};
use crate::stats::MRuleStatsCtx;
use crate::stratum::{CompoundMemos, NonHeadRootFilter};
use crate::trace::{FailureReason, TraceHandle, TraceSink};
use crate::word::Word;
use pg_featstruct::FeatureStruct;
use pg_fst::{CompileInput, Direction, Fst, Segment, Transduce};
use pg_grammar_model::model::{
    CompoundingRuleDef, CompoundingSubruleDef, Grammar, MRuleId, Pattern, PatternNode, TableId,
};
use pg_shape::Shape;

#[allow(clippy::too_many_arguments)]
pub(super) fn ana_compound_cached_traced<const COLLECT_STATS: bool>(
    g: &Grammar,
    word: &Word,
    rule: &CompoundingRuleDef,
    mrid: MRuleId,
    cache: &crate::cache::RuleCache,
    root_filter: Option<NonHeadRootFilter>,
    mstats: Option<MRuleStatsCtx>,
    trace: &dyn TraceSink,
    parent: TraceHandle,
    compound_memos: Option<&CompoundMemos>,
) -> Vec<Word> {
    let mstats = if COLLECT_STATS { mstats } else { None };
    let new_syn = ana_syn_fs(g, rule.head_required_syn_fs, rule.out_syn_fs, word, mstats);
    let Some(new_syn) = new_syn else {
        trace.compounding_rule_not_unapplied(
            parent,
            mrid,
            -1,
            word,
            FailureReason::HeadRequiredSyntacticFeatureStruct,
        );
        record_mrule_none_residual(mstats, word.shape.len() as u64);
        return Vec::new();
    };
    let table = crate::cache::owning_table_for_mrule(g, mrid).unwrap_or(TableId(0));
    let (segs, node_of) = segs_of(g, table, &word.shape, false);
    record_analysis_segs_of(mstats);
    let affixed_ctx = affixed_non_head::Ctx {
        cache,
        mrid,
        memo: compound_memos.and_then(CompoundMemos::affixed),
    };
    let walk = non_head_prefix_walk(
        g,
        table,
        word,
        rule,
        &node_of,
        root_filter,
        true,
        false,
        Some(affixed_ctx),
        None,
        None,
    );
    let cc = cache.compound(mrid);
    let mut output = Vec::new();
    let mut reached: u32 = 0;
    for (i, sr) in rule.subrules.iter().enumerate() {
        if !pg_fst::work::consume() {
            return Vec::new();
        }
        let Some((fst, lhs)) = cc.subrules[i].ana.as_ref() else {
            continue;
        };
        let before = output.len();
        let mut prod_rejected = Vec::new();
        let matches = {
            let _allo_time = mstats.map(|m| m.time_allomorph(i));
            ana_compound_subrule(
                g,
                table,
                word,
                rule,
                sr,
                lhs,
                fst,
                &segs,
                &node_of,
                &new_syn,
                root_filter,
                walk.as_ref(),
                mstats,
                Some(&mut prod_rejected),
                None,
                Some(affixed_ctx),
            )
        };
        // C# `AnalysisCompoundingRule.cs` emits these while it searches the non-head roots, before this subrule's own outcome; `-1` is the rule-level index.
        for rejected in &prod_rejected {
            trace.compounding_rule_not_unapplied(
                parent,
                mrid,
                -1,
                rejected,
                FailureReason::NonHeadProdRestrictMprFeatures,
            );
        }
        for mut w in matches {
            w.trace = Some(trace.compounding_rule_unapplied(parent, mrid, i as i32, &w));
            output.push(w);
        }
        let n = (output.len() - before) as u64;
        record_analysis_reach(mstats, i as u32, segs.len() as u64, n, &mut reached);
        if output.len() == before {
            trace.compounding_rule_not_unapplied(
                parent,
                mrid,
                i as i32,
                word,
                FailureReason::Pattern,
            );
        }
    }
    record_mrule_invocation_end(mstats, reached, output.len() as u64, segs.len() as u64);
    output
}

// Lexical-family blocking — `Word.CheckBlocking` / the `ChooseInflectionalStem` seed helper.

/// The combined head+non-head part list an `ana_compound` subrule matches against (`h{i}`/`n{i}` names, concatenated).
fn ana_compound_parts(sr: &CompoundingSubruleDef) -> Vec<(String, &Pattern)> {
    let mut parts: Vec<(String, &Pattern)> = Vec::new();
    for (i, p) in sr.head_lhs.iter().enumerate() {
        parts.push((format!("h{i}"), p));
    }
    for (i, p) in sr.non_head_lhs.iter().enumerate() {
        parts.push((format!("n{i}"), p));
    }
    parts
}

/// Build the analysis LHS and its compiled FST for one compounding subrule — `build_ana_affix_lhs`'s counterpart, cached per (rule, subrule) pair for the same reason.
pub(super) fn build_ana_compound_lhs(
    g: &Grammar,
    table: TableId,
    sr: &CompoundingSubruleDef,
) -> Result<(Fst, AnalysisLhs), BridgeError> {
    let parts = ana_compound_parts(sr);
    let lhs = build_analysis_lhs(g, table, &parts, &sr.rhs, false)?;
    let fst = CompileInput::new(lhs.nodes.clone())
        .deterministic(false)
        .compile_with_direction(Direction::LeftToRight);
    Ok((fst, lhs))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn ana_compound<const COLLECT_STATS: bool>(
    g: &Grammar,
    word: &Word,
    rule: &CompoundingRuleDef,
    root_filter: Option<NonHeadRootFilter>,
    mstats: Option<MRuleStatsCtx>,
) -> Vec<Word> {
    let mstats = if COLLECT_STATS { mstats } else { None };
    // Same guard and adjust as `ana_affix`; the head-required/out pair plays the affix rule's required/out role exactly.
    let new_syn = ana_syn_fs(g, rule.head_required_syn_fs, rule.out_syn_fs, word, mstats);
    let Some(new_syn) = new_syn else {
        record_mrule_none_residual(mstats, word.shape.len() as u64);
        return Vec::new();
    };
    let table = crate::cache::owning_table_for_compounding_rule(g, rule).unwrap_or(TableId(0));
    let (segs, node_of) = segs_of(g, table, &word.shape, false);
    record_analysis_segs_of(mstats);
    let walk = non_head_prefix_walk(
        g,
        table,
        word,
        rule,
        &node_of,
        root_filter,
        false,
        false,
        None,
        None,
        None,
    );
    let mut output = Vec::new();
    let mut reached: u32 = 0;
    for (i, sr) in rule.subrules.iter().enumerate() {
        if !pg_fst::work::consume() {
            return Vec::new();
        }
        let Ok((fst, lhs)) = build_ana_compound_lhs(g, table, sr) else {
            continue;
        };
        let before = output.len();
        output.extend(ana_compound_subrule(
            g,
            table,
            word,
            rule,
            sr,
            &lhs,
            &fst,
            &segs,
            &node_of,
            &new_syn,
            root_filter,
            walk.as_ref(),
            mstats,
            None,
            None,
            None,
        ));
        let n = (output.len() - before) as u64;
        record_analysis_reach(mstats, i as u32, segs.len() as u64, n, &mut reached);
    }
    record_mrule_invocation_end(mstats, reached, output.len() as u64, segs.len() as u64);
    output
}

/// `crate::cache::RuleCache`-aware sibling of `ana_compound`.
#[allow(clippy::too_many_arguments)]
pub(super) fn ana_compound_cached<const COLLECT_STATS: bool>(
    g: &Grammar,
    word: &Word,
    rule: &CompoundingRuleDef,
    mrid: MRuleId,
    cache: &crate::cache::RuleCache,
    root_filter: Option<NonHeadRootFilter>,
    mstats: Option<MRuleStatsCtx>,
    recorder: Option<&dyn Recorder>,
    compound_memos: Option<&CompoundMemos>,
    dispatch: Option<&super::dispatch_shape::DispatchShape<'_>>,
    admitted_mrules: Option<&[bool]>,
) -> Vec<Word> {
    let mstats = if COLLECT_STATS { mstats } else { None };
    let saturated = recorder.is_some_and(Recorder::is_saturated);
    let active_recorder = recorder.filter(|_| !saturated);
    let new_syn = ana_syn_fs(g, rule.head_required_syn_fs, rule.out_syn_fs, word, mstats);
    let Some(new_syn) = new_syn else {
        record_mrule_none_residual(mstats, word.shape.len() as u64);
        return Vec::new();
    };
    // Without a subrule a search costs nothing, so there is nothing to keep.
    let mut memo = root_filter
        .filter(|_| !rule.subrules.is_empty())
        .and_then(|_| compound_memos.and_then(CompoundMemos::splits));
    let mut _repeat = None;
    if let Some(row) = memo.and_then(|memo| memo.get(mrid, word)) {
        let Some(row) = row else {
            return Vec::new();
        };
        let observed = active_recorder.is_some() || mstats.is_some() || word.collect_partials();
        // A row whose payment reached the cap is returned as it is: no search can run past the cap.
        if !observed || pg_fst::work::stopped() {
            if saturated {
                if let Some(r) = recorder {
                    r.note_skipped_replay();
                }
            }
            return row
                .iter()
                .map(|(shape, member)| {
                    let mut w = word.clone();
                    w.shape = shape.clone();
                    w.syn_fs = new_syn.clone();
                    w.non_head_unapplied(member.clone());
                    w
                })
                .collect();
        }
        // An observer must see the search itself, which the row has already paid for.
        _repeat = pg_fst::work::active_budget().map(|budget| {
            if active_recorder.is_some() {
                budget.suspend_counted()
            } else {
                budget.suspend()
            }
        });
        memo = None;
    }
    let table = crate::cache::owning_table_for_mrule(g, mrid).unwrap_or(TableId(0));
    let owned_segs;
    let shared_segs;
    let (segs, node_of) = match dispatch {
        Some(d) => {
            let (cow, built) = d.segments(g, table, &word.shape);
            if built {
                record_analysis_segs_of(mstats);
            }
            shared_segs = cow;
            (shared_segs.0.as_slice(), shared_segs.1.as_slice())
        }
        None => {
            owned_segs = segs_of(g, table, &word.shape, false);
            record_analysis_segs_of(mstats);
            (owned_segs.0.as_slice(), owned_segs.1.as_slice())
        }
    };
    let affixed_ctx = affixed_non_head::Ctx {
        cache,
        mrid,
        memo: compound_memos.and_then(CompoundMemos::affixed),
    };
    let wants_compound_stops = active_recorder.is_some_and(|r| r.wants_compound_stops());
    if saturated && !rule.subrules.is_empty() {
        if let Some(r) = recorder {
            r.note_skipped_replay();
        }
    }
    let walk = non_head_prefix_walk(
        g,
        table,
        word,
        rule,
        node_of,
        root_filter,
        wants_compound_stops,
        wants_compound_stops,
        Some(affixed_ctx),
        dispatch,
        admitted_mrules,
    );
    let cc = cache.compound(mrid);
    let mut output = Vec::new();
    let mut reached: u32 = 0;
    for (i, sr) in rule.subrules.iter().enumerate() {
        if !pg_fst::work::consume() {
            return Vec::new();
        }
        let Some((fst, lhs)) = cc.subrules[i].ana.as_ref() else {
            continue;
        };
        let before = output.len();
        // Tier-1: this subrule's own self time, keyed apart from the rule's `ALLOMORPH_NONE` row (+1 matches `record_mrule_reach`'s convention). Nesting-aware: excludes whatever a non-head lexicon lookup inside `ana_compound_subrule` already claimed for itself when `root_filter` is `Some` and that filter also calls `StatsCollector::time_enter`.
        let _sr_time = mstats.map(|m| m.time_allomorph(i));
        let observer = active_recorder
            .filter(|recorder| recorder.wants_compound_stops())
            .map(|recorder| CompoundObserver::new(recorder, mrid, i));
        let mut prod_rejected = Vec::new();
        output.extend(ana_compound_subrule(
            g,
            table,
            word,
            rule,
            sr,
            lhs,
            fst,
            segs,
            node_of,
            &new_syn,
            root_filter,
            walk.as_ref(),
            mstats,
            observer.is_some().then_some(&mut prod_rejected),
            observer.as_ref(),
            Some(affixed_ctx),
        ));
        if let Some(observer) = &observer {
            if let Some(refused) = prod_rejected.first().and_then(|w| w.non_heads().last()) {
                observer.prod_refused(&refused.mpr);
            }
            observer.finish(word, table, rule);
        }
        drop(_sr_time);
        let n = (output.len() - before) as u64;
        record_analysis_reach(mstats, i as u32, segs.len() as u64, n, &mut reached);
    }
    record_mrule_invocation_end(mstats, reached, output.len() as u64, segs.len() as u64);
    if let Some(memo) = memo {
        memo.keep(mrid, word, &output);
    }
    output
}

/// How many distinct first members a subrule's one stop names.
const COMPOUND_EXAMPLES: usize = 3;

/// Where a recorder hears that a compounding analysis dropped splits because their first member is no root. A subrule gathers its drops and names them in one stop, so a long word's many cut positions cost the capture one path, not one each.
pub(super) struct CompoundObserver<'a> {
    pub(super) recorder: &'a dyn Recorder,
    pub(super) rule: MRuleId,
    pub(super) subrule: usize,
    pub(super) dropped: std::cell::RefCell<(usize, Vec<Shape>)>,
    /// The first root allomorph this subrule's first members matched that the rule's non-head productivity restriction refused.
    pub(super) prod_refused: std::cell::RefCell<Option<pg_grammar_model::model::MprSet>>,
}

impl<'a> CompoundObserver<'a> {
    pub(super) fn new(recorder: &'a dyn Recorder, rule: MRuleId, subrule: usize) -> Self {
        Self {
            recorder,
            rule,
            subrule,
            dropped: Default::default(),
            prod_refused: Default::default(),
        }
    }

    pub(super) fn prod_refused(&self, actual: &pg_grammar_model::model::MprSet) {
        self.prod_refused
            .borrow_mut()
            .get_or_insert_with(|| actual.clone());
    }

    pub(super) fn not_root(&self, non_head: &Shape) {
        let mut dropped = self.dropped.borrow_mut();
        dropped.0 += 1;
        if dropped.1.len() < COMPOUND_EXAMPLES && !dropped.1.contains(non_head) {
            dropped.1.push(non_head.clone());
        }
    }

    pub(super) fn finish(&self, word: &Word, table: TableId, rule: &CompoundingRuleDef) {
        if let Some(actual) = self.prod_refused.borrow().as_ref() {
            crate::observations::record_or_cut(
                self.recorder,
                word,
                Decision::CompoundNonHeadProductivity {
                    rule: self.rule,
                    subrule: self.subrule,
                    required: &rule.non_head_prod_restrictions_mpr,
                    actual,
                },
            );
        }
        let dropped = self.dropped.borrow();
        if dropped.0 == 0 {
            return;
        }
        crate::observations::record_or_cut(
            self.recorder,
            word,
            Decision::CompoundNonHeadNotRoot {
                rule: self.rule,
                subrule: self.subrule,
                table,
                count: dropped.0,
                examples: &dropped.1,
            },
        );
    }
}

/// `ana_compound_subrule_pass`, and for a recorded parse (a trace sink or an observer) the replay without the productivity restriction that gives the recorder the splits and refused roots the restricted walk skipped. The replay's work is suspended and its analyses dropped.
#[allow(clippy::too_many_arguments)]
pub(super) fn ana_compound_subrule(
    g: &Grammar,
    table: TableId,
    word: &Word,
    rule: &CompoundingRuleDef,
    sr: &CompoundingSubruleDef,
    lhs: &AnalysisLhs,
    fst: &Fst,
    segs: &[Segment],
    node_of: &[usize],
    new_syn: &FeatureStruct,
    root_filter: Option<NonHeadRootFilter>,
    prefix: Option<&NonHeadPrefix>,
    mstats: Option<MRuleStatsCtx>,
    prod_rejected_sink: Option<&mut Vec<Word>>,
    observe: Option<&CompoundObserver<'_>>,
    affixed_ctx: Option<affixed_non_head::Ctx<'_>>,
) -> Vec<Word> {
    let mut plain = Vec::new();
    let segs = super::analysis_affix::star_segs(segs, lhs, &mut plain);
    let replay = prefix.and_then(NonHeadPrefix::report_view);
    let recorded = prod_rejected_sink.is_some() || observe.is_some();
    let Some(replay) = replay.filter(|_| recorded) else {
        return ana_compound_subrule_pass(
            g,
            table,
            word,
            rule,
            sr,
            lhs,
            fst,
            segs,
            node_of,
            new_syn,
            root_filter,
            prefix,
            mstats,
            prod_rejected_sink,
            observe,
            affixed_ctx,
        );
    };
    let out = ana_compound_subrule_pass(
        g,
        table,
        word,
        rule,
        sr,
        lhs,
        fst,
        segs,
        node_of,
        new_syn,
        root_filter,
        prefix,
        mstats,
        None,
        None,
        affixed_ctx,
    );
    {
        let _free = pg_fst::work::active_budget().map(|budget| {
            if observe.is_some() {
                budget.suspend_counted()
            } else {
                budget.suspend()
            }
        });
        let _ = ana_compound_subrule_pass(
            g,
            table,
            word,
            rule,
            sr,
            lhs,
            fst,
            segs,
            node_of,
            new_syn,
            root_filter,
            Some(&replay),
            None,
            prod_rejected_sink,
            observe,
            affixed_ctx,
        );
    }
    out
}

/// One subrule's analysis-side match, `GenerateShape`, and dedup (scope resets per subrule); with `root_filter` `Some`, each raw split multiplies into one candidate per surviving root allomorph, and a split matching no root is discarded entirely.
#[allow(clippy::too_many_arguments)]
fn ana_compound_subrule_pass(
    g: &Grammar,
    table: TableId,
    word: &Word,
    rule: &CompoundingRuleDef,
    sr: &CompoundingSubruleDef,
    lhs: &AnalysisLhs,
    fst: &Fst,
    segs: &[Segment],
    node_of: &[usize],
    new_syn: &FeatureStruct,
    root_filter: Option<NonHeadRootFilter>,
    prefix: Option<&NonHeadPrefix>,
    mstats: Option<MRuleStatsCtx>,
    prod_rejected_sink: Option<&mut Vec<Word>>,
    observe: Option<&CompoundObserver<'_>>,
    affixed_ctx: Option<affixed_non_head::Ctx<'_>>,
) -> Vec<Word> {
    // The prefix answer applies only to a subrule whose non-head is a verbatim copy of a left-edge prefix of the input.
    let prefix = prefix.filter(|_| non_head_is_left_edge_copy(sr, lhs, g, table));
    let whole_skippable = prefix.is_some_and(|p| p.ends.none_eligible());
    if whole_skippable {
        // No prefix of the input can be a first member the rule would keep, so every split would come back empty from the root search.
        if let (Some(observe), Some(prefix)) = (observe, prefix) {
            let ends = prefix.ends.as_bools();
            let parts = ana_compound_parts(sr);
            let nh_parts: Vec<(String, &Pattern)> = parts
                .iter()
                .filter(|(n, _)| n.starts_with('n'))
                .map(|(n, p)| (n.clone(), *p))
                .collect();
            record_masked_splits(
                g, table, word, lhs, fst, segs, node_of, &nh_parts, &ends, observe,
            );
        }
        return Vec::new();
    }
    let prefix_bools = prefix.map(|p| p.ends.as_bools());
    let prefix_ends = prefix_bools.as_deref();
    let mut prod_rejected: Option<&mut Vec<Word>> = prod_rejected_sink;
    let parts = ana_compound_parts(sr);
    let head_parts: Vec<(String, &Pattern)> = parts
        .iter()
        .filter(|(n, _)| n.starts_with('h'))
        .map(|(n, p)| (n.clone(), *p))
        .collect();
    let nh_parts: Vec<(String, &Pattern)> = parts
        .iter()
        .filter(|(n, _)| n.starts_with('n'))
        .map(|(n, p)| (n.clone(), *p))
        .collect();
    let mut sr_out: Vec<Word> = Vec::new();
    let mut group = String::new();
    let mut transduce = Transduce::new(fst, segs).anchored(true, true);
    if let Some(ends) = prefix_ends {
        transduce = transduce.group_end_mask(&group_name("n0", 0), ends);
    }
    let fallback_strata;
    let active_strata = match root_filter {
        Some(filter) => Some(match prefix {
            Some(p) => p.active_strata.as_slice(),
            None => {
                fallback_strata = active_non_head_strata(g, word.stratum, filter);
                fallback_strata.as_slice()
            }
        }),
        None => None,
    };
    for result in transduce.all_matches() {
        if !pg_fst::work::consume() {
            return Vec::new();
        }
        // Acceptable only if at least one head part was captured.
        let head_captured = head_parts.iter().any(|(name, _)| {
            (0..*lhs.captured.get(name).unwrap_or(&0)).any(|idx| {
                let group = group_name_into(&mut group, name, idx);
                lhs.read_span(fst, group, &result).is_some()
            })
        });
        if !head_captured {
            continue;
        }
        let first_member = prefix_ends.and_then(|ends| {
            first_member_span(lhs, fst, &result, segs, &word.shape, node_of, ends.len())
        });
        if prefix_ends
            .zip(first_member)
            .is_some_and(|(ends, (_, end))| !ends[end])
        {
            if crate::branch_census::enabled() {
                crate::branch_census::record_gate_eligible_prefix_refusal();
            }
            // The first member is a verbatim copy of input segments ending at `e` (after optional ones it skipped), and no root the rule would keep matches those, so the root search below would come back empty.
            continue;
        }
        let head_out = generate_shape(
            g,
            table,
            &head_parts,
            lhs,
            fst,
            &result,
            segs,
            node_of,
            &word.shape,
        );
        // No root the rule accepts as head can start what is left, so the split leads to no word.
        if let Some((filter, ctx)) = root_filter.zip(affixed_ctx) {
            let head = || freeze_out(g, &head_out);
            if filter.head_root_at_edge(word.stratum, ctx.mrid, &head) == Some(false) {
                if word.collect_partials() {
                    let _free = pg_fst::work::active_budget().map(|budget| budget.suspend());
                    filter.head_split_dropped(word, ctx.mrid, &head());
                }
                continue;
            }
        }
        let nh_out = generate_shape(
            g,
            table,
            &nh_parts,
            lhs,
            fst,
            &result,
            segs,
            node_of,
            &word.shape,
        );
        let nh_shape = freeze_out(g, &nh_out);
        match root_filter {
            None => {
                let mut w = word.clone();
                w.shape = freeze_out(g, &head_out);
                w.syn_fs = new_syn.clone();
                // Must push the split-off non-head AND advance the index in lock-step, or `current_non_head()`'s index-based lookup leaves the just-split non-head invisible to `synth_compound`'s gate.
                w.non_head_unapplied(Word::new(nh_shape, word.stratum));
                push_remove_duplicates_compound(&mut sr_out, w);
            }
            Some(filter) => {
                let active_strata = active_strata.expect("built with root_filter");
                let multi = active_strata.len() > 1;
                let mut seen_grammar = Vec::new();
                let mut found_by_stratum = Vec::new();
                for &s in active_strata {
                    // The first member's roots, read off the walk from where it starts when that answers them; otherwise the search.
                    let walked = prefix.zip(first_member).and_then(|(p, (start, end))| {
                        p.roots_of_split_in(start, end, s, &nh_shape)
                    });
                    let mut found = walked
                        .unwrap_or_else(|| filter.search(s, &nh_shape, mstats.map(|m| m.stats)));
                    if multi && !found.is_empty() {
                        found.retain(|root| match root {
                            crate::word::ResolvedRoot::Grammar(allo, entry) => {
                                let pair = (*allo, *entry);
                                if seen_grammar.contains(&pair) {
                                    false
                                } else {
                                    seen_grammar.push(pair);
                                    true
                                }
                            }
                            crate::word::ResolvedRoot::Supplied(_) => true,
                        });
                    }
                    if !found.is_empty() {
                        found_by_stratum.push((s, found));
                    }
                }
                // A rule that sets `inflectBeforeCompounding` or `deriveBeforeCompounding` also gives the split one bounded pass for an affixed non-head (#905, divergence 143), whether or not a bare root has the same shape: the two readings are different analyses.
                let affixed = rule_takes_affixed_non_head(rule).then(|| {
                    affixed_non_head::resolve_affixed_non_head(
                        g,
                        rule,
                        affixed_ctx,
                        word.stratum,
                        active_strata,
                        &nh_shape,
                        filter,
                        prefix
                            .and_then(|p| p.affixed.as_deref())
                            .zip(first_member)
                            .map(|(affixed, (_, end))| &affixed.outermost[end]),
                    )
                });
                let affixed: &[Word] = affixed.as_deref().unwrap_or_default();
                if let Some(observe) =
                    observe.filter(|_| found_by_stratum.is_empty() && affixed.is_empty())
                {
                    observe.not_root(&nh_shape);
                }
                let mut rejected_nh = Vec::new();
                let mut resolved = Vec::new();
                for (s, found) in found_by_stratum {
                    let resolved_s = resolve_found_non_head_roots(
                        g,
                        rule,
                        found,
                        s,
                        mstats,
                        prod_rejected.is_some().then_some(&mut rejected_nh),
                    );
                    resolved.extend(resolved_s);
                    if pg_fst::work::stopped() {
                        break;
                    }
                }
                // A split whose roots all failed discards its head shape unused, so freeze it only once something needs it. `freeze_out` charges no work, so deferring it moves no step.
                if resolved.is_empty() && rejected_nh.is_empty() && affixed.is_empty() {
                    continue;
                }
                let head_shape = freeze_out(g, &head_out);
                if let Some(sink) = prod_rejected.as_deref_mut() {
                    // The same candidate C# hands the trace: this split's head shape with the rejected root as the current non-head.
                    for nh in rejected_nh {
                        let mut w = word.clone();
                        w.shape = head_shape.clone();
                        w.syn_fs = new_syn.clone();
                        w.non_head_unapplied(nh);
                        sink.push(w);
                    }
                }
                for resolved_nh in resolved {
                    let mut w = word.clone();
                    w.shape = head_shape.clone();
                    w.syn_fs = new_syn.clone();
                    w.non_head_unapplied(resolved_nh);
                    push_remove_duplicates_compound_pinned(&mut sr_out, w);
                }
                for affixed_nh in affixed.iter().cloned() {
                    let mut w = word.clone();
                    w.shape = head_shape.clone();
                    w.syn_fs = new_syn.clone();
                    w.non_head_unapplied(affixed_nh);
                    push_remove_duplicates_compound_pinned(&mut sr_out, w);
                }
            }
        }
    }
    if let (Some(observe), Some(ends)) = (observe, prefix_ends) {
        record_masked_splits(
            g, table, word, lhs, fst, segs, node_of, &nh_parts, ends, observe,
        );
    }
    sr_out
}

/// The splits the prefix mask kept out of the match, which a recorder names: each has a first member that no root the rule would keep matches. They are found by matching again without the mask, with the word's work suspended, so a recorded parse spends what an unrecorded one does.
#[allow(clippy::too_many_arguments)]
fn record_masked_splits(
    g: &Grammar,
    table: TableId,
    word: &Word,
    lhs: &AnalysisLhs,
    fst: &Fst,
    segs: &[Segment],
    node_of: &[usize],
    nh_parts: &[(String, &Pattern)],
    ends: &[bool],
    observe: &CompoundObserver<'_>,
) {
    let _free = pg_fst::work::active_budget().map(|budget| budget.suspend_counted());
    let mut group = String::new();
    for result in Transduce::new(fst, segs).anchored(true, true).all_matches() {
        let Some((_, end)) =
            first_member_span(lhs, fst, &result, segs, &word.shape, node_of, ends.len())
        else {
            continue;
        };
        if ends[end] {
            continue;
        }
        let head_captured = lhs
            .captured
            .iter()
            .filter(|(name, _)| name.starts_with('h'))
            .any(|(name, count)| {
                (0..*count).any(|idx| {
                    let group = group_name_into(&mut group, name, idx);
                    lhs.read_span(fst, group, &result).is_some()
                })
            });
        if !head_captured {
            continue;
        }
        let nh_out = generate_shape(
            g,
            table,
            nh_parts,
            lhs,
            fst,
            &result,
            segs,
            node_of,
            &word.shape,
        );
        observe.not_root(&freeze_out(g, &nh_out));
    }
}

/// Fewest input segments a pattern can match; unknown or boundary-only nodes count as zero, so the answer never exceeds the truth.
pub(super) fn pattern_min_segments(g: &Grammar, table: TableId, nodes: &[PatternNode]) -> u64 {
    nodes
        .iter()
        .map(|n| match n {
            PatternNode::Context(_) => 1,
            PatternNode::CharDef(cd) => {
                let t = &g.char_tables[table.0 as usize];
                u64::from(
                    (cd.0 as usize) < t.len()
                        && t.get(*cd).kind() == pg_grammar_model::chardef::CharDefKind::Segment,
                )
            }
            PatternNode::Quantifier { min, children, .. } => {
                u64::from(*min).saturating_mul(pattern_min_segments(g, table, children))
            }
            PatternNode::Segments { .. } | PatternNode::Anchor(_) => 0,
        })
        .sum()
}

/// `push_remove_duplicates` for the (head, non-head) shape pair, for the lexicon-free path: a split is dropped only when one that stays covers both members.
fn push_remove_duplicates_compound(out: &mut Vec<Word>, w: Word) {
    push_unless_covered(out, w, |kept, dropped| {
        covers(&kept.shape, &dropped.shape)
            && covers(
                &kept.non_heads().last().unwrap().shape,
                &dropped.non_heads().last().unwrap().shape,
            )
    });
}

/// The root-allomorph-pinned sibling, used once the non-head is resolved: C#'s duplicate key is the head shape plus the same pinned allomorph id, not the non-head shape (which is already shared by construction), and one root under different unapplied rules (none for a bare root) is a different reading.
fn push_remove_duplicates_compound_pinned(out: &mut Vec<Word>, w: Word) {
    push_unless_covered(out, w, |kept, dropped| {
        covers(&kept.shape, &dropped.shape)
            && match (kept.current_non_head(), dropped.current_non_head()) {
                (Some(x), Some(y)) => {
                    x.root_allomorph == y.root_allomorph && x.trail.same_slots(&y.trail)
                }
                (x, y) => x.is_none() && y.is_none(),
            }
    });
}

// Compile-once cache — `crate::cache::RuleCache`'s allomorph/compounding slices.

/// One compounding subrule's precompiled matchers; a `None` field is a pattern that failed to compile.
pub(crate) struct CompoundSubruleCache {
    pub(crate) synth_head: Option<(Fst, Vec<String>)>,
    pub(crate) synth_non_head: Option<(Fst, Vec<String>)>,
    pub(crate) ana: Option<(Fst, AnalysisLhs)>,
}

/// One compounding rule's precompiled matchers, one `CompoundSubruleCache` per subrule.
pub(crate) struct CompoundCache {
    pub(crate) subrules: Vec<CompoundSubruleCache>,
    /// For a rule that sets `inflectBeforeCompounding` or `deriveBeforeCompounding`: the rules its affixed non-head may take, per stratum (#905).
    pub(crate) affixed: Option<Vec<affixed_non_head::Allowed>>,
}

/// Build the compile-once cache for one compounding rule, `table` being its resolved owning table.
pub(crate) fn build_compound_cache(
    g: &Grammar,
    table: TableId,
    rule: &CompoundingRuleDef,
    facts: &crate::grammar_facts::GrammarFacts,
) -> CompoundCache {
    let subrules = rule
        .subrules
        .iter()
        .map(|sr| CompoundSubruleCache {
            synth_head: compile_parts(g, table, &sr.head_lhs, "h", true).ok(),
            synth_non_head: compile_parts(g, table, &sr.non_head_lhs, "n", true).ok(),
            ana: build_ana_compound_lhs(g, table, sr).ok(),
        })
        .collect();
    CompoundCache {
        subrules,
        affixed: affixed_non_head::build_plans(g, facts, rule),
    }
}

#[cfg(test)]
mod pinned_key_tests {
    use pg_grammar_model::model::{AllomorphId, MRuleId, StratumId};
    use pg_shape::Shape;

    use super::push_remove_duplicates_compound_pinned;
    use crate::word::Word;

    /// A split whose non-head is root allomorph 7, with `affix` unapplied from it.
    fn split(affix: Option<MRuleId>) -> Word {
        let mut non_head = Word::new(Shape::default(), StratumId(0));
        non_head.root_allomorph = Some(AllomorphId(7));
        if let Some(rule) = affix {
            non_head.trail.push(Some(rule), None);
        }
        let mut word = Word::new(Shape::default(), StratumId(0));
        word.non_head_unapplied(non_head);
        word
    }

    fn kept(pushed: [Option<MRuleId>; 2]) -> usize {
        let mut out = Vec::new();
        for affix in pushed {
            push_remove_duplicates_compound_pinned(&mut out, split(affix));
        }
        out.len()
    }

    #[test]
    fn an_affixed_and_a_bare_member_of_one_root_are_both_kept_in_either_order() {
        let affix = Some(MRuleId(1));
        assert_eq!(kept([affix, None]), 2);
        assert_eq!(kept([None, affix]), 2);
        // Bare members, the only kind with the options off, still merge.
        assert_eq!(kept([None, None]), 1);
        assert_eq!(kept([affix, affix]), 1);
    }
}
