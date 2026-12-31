//! Morphological-rule application: affix-process, realizational, and compounding rules, in both
//! directions (**synthesis** = apply, **analysis** = unapply). Ports
//! `SIL.Machine.Morphology.HermitCrab/MorphologicalRules/` at the rule level; the strata/template
//! cascade around it is `crate::stratum`.
//!
//! Synthesis matches an allomorph's LHS parts against the word's shape (anchored, one capture group
//! per part) and builds a new shape by executing the RHS output actions. Analysis builds the
//! *analysis LHS* by inverting those actions — a copy becomes a capture, an insert becomes
//! match-and-consume, a modify captures the modified form and remembers to underspecify it — matches
//! nondeterministically with all submatches, then re-emits the captured parts while dropping the
//! inserted material. That is how an affix's material is "removed" on unapply.
//!
//! Two scope limits a caller has to know, both consequences of this module deliberately having no
//! lexicon dependency and no per-candidate history:
//!
//! - **Compounding analysis here prunes nothing.** It produces the head/non-head split but never
//!   runs C#'s root-allomorph search over the non-head, so every `Compounding` output still needs
//!   the caller's `crate::stratum::NonHeadRootFilter` applied. A bare `analyze` call discards
//!   nothing at all.
//! - **`max_apps` is not enforced here** either; `crate::stratum::StratumAnalyzer::apply_one_mrule`
//!   owns that gate, since it is the layer holding the word's unapplication counts.
//!
//! `ModifyFromInput` inversion widens the changed feature lanes back to `full_mask` and no further:
//! the general nested/variable anti-feature-structure cases are not ported.

use pg_featstruct::FeatureStruct;
use pg_grammar_model::model::{
    AffixProcessRuleDef, AllomorphId, AllomorphOwner, Grammar, LexEntryId, MRuleId, MorphRuleDef,
    TableId,
};

use self::analysis_affix::{
    admit_affix_cached, ana_affix, ana_affix_cached, ana_affix_cached_traced, match_affix_cached,
};
use self::analysis_compound::{ana_compound, ana_compound_cached, ana_compound_cached_traced};
use self::analysis_realizational::{
    ana_realizational, ana_realizational_cached, ana_realizational_cached_traced,
};
use self::dispatch_shape::{DispatchShape, Dispatched};
use self::synthesis_affix::{synth_affix, synth_affix_cached};
use self::synthesis_compound::{synth_compound, synth_compound_cached};
use self::synthesis_realizational::{synth_realizational, synth_realizational_cached};
use crate::observations::{Decision, MprGateOwner, Recorder};
use crate::shape_graph::ShapeGraph;
use crate::stats::{MRuleStatsCtx, ObjectKind};
use crate::stratum::{
    CompoundMemos, FinalTemplateSynthesisPolicy, NonHeadRootFilter, RuleInvocationRole,
};
use crate::trace::{FailureReason, TraceHandle, TraceMode, TraceSink};
use crate::word::{MorphRecord, Word};

mod affixed_filter;
pub(crate) mod affixed_memo;
pub mod affixed_non_head;
pub mod analysis_affix;
pub(crate) mod analysis_compound;
mod analysis_non_head;
mod analysis_realizational;
pub(crate) mod analysis_syntactic;
pub mod compound_head_gate;
pub(crate) mod dispatch_shape;
mod duplicates;
pub(crate) mod edge_index;
mod edge_prefilter;
#[cfg(test)]
mod gate_tests;
pub mod lanes;
pub(crate) mod merge_captures;
mod optional_runs;
#[cfg(test)]
mod recorded_skip_tests;
pub mod required_root_gate;
pub(crate) mod rule_reachability;
#[cfg(test)]
mod shape_mark_tests;
pub mod split_memo;
pub mod synthesis_affix;
pub(crate) mod synthesis_compound;
mod synthesis_kernel;
mod synthesis_process;
mod synthesis_realizational;
pub(crate) mod transfer;
#[cfg(test)]
mod walk_equivalence_tests;

/// The edge precheck needs admission, without constructing and discarding the inverse result.
#[inline]
pub(crate) fn ana_syn_gate(
    g: &Grammar,
    req: pg_featstruct::FsId,
    out: pg_featstruct::FsId,
    word: &Word,
    mstats: Option<MRuleStatsCtx>,
) -> bool {
    let req_fs = g.fs_interner.get(req);
    let out_fs = g.fs_interner.get(out);
    if let Some(ctx) = mstats {
        ana_syn_gate_observed(req_fs, out_fs, word, |passed| {
            record_inverse_syn_gate(g, req, out, ctx, passed);
        })
    } else {
        ana_syn_gate_observed(req_fs, out_fs, word, |_| {})
    }
}

#[inline]
pub(super) fn ana_syn_gate_observed(
    req: &FeatureStruct,
    out: &FeatureStruct,
    word: &Word,
    observe: impl FnOnce(bool),
) -> bool {
    let passed = pg_featstruct::is_unifiable_with_priority_union(req, out, &word.syn_fs);
    observe(passed);
    passed
}

pub(super) fn record_inverse_syn_gate(
    g: &Grammar,
    req: pg_featstruct::FsId,
    out: pg_featstruct::FsId,
    ctx: MRuleStatsCtx,
    passed: bool,
) {
    if !g.fs_interner.get(req).is_empty() || !g.fs_interner.get(out).is_empty() {
        ctx.stats.record_gate(
            ObjectKind::MorphRule,
            ctx.id.0,
            crate::stats::GateFeature::InverseSyntactic(req.0, out.0),
            passed,
        );
    }
}

// Analysis-side allomorph/subrule stats attribution; see `crate::stats::MRuleStatsCtx`.

/// Ticks the rule's own `attempts` once on the invocation's first-reached allomorph/subrule (`index`, 0-based) and always records that allomorph's own work/outputs; shifts by one so index 0 never collides with `ALLOMORPH_NONE`.
pub(super) fn record_mrule_reach(
    mstats: Option<MRuleStatsCtx>,
    index: u32,
    segments: u64,
    outputs: u64,
    reached: &mut u32,
) {
    let Some(ctx) = mstats else { return };
    let allomorph = index + 1;
    if *reached == 0 {
        ctx.stats
            .record_mrule_reach_attempt(ctx.stratum, ctx.id, ctx.direction);
    }
    *reached += 1;
    ctx.stats.record_mrule_allomorph_try(
        ctx.stratum,
        ctx.id,
        allomorph,
        ctx.direction,
        segments,
        outputs,
    );
}

/// Keep rule-attempt statistics aligned with the already-consumed tick when the work cap stops the first allomorph.
pub(super) fn record_interrupted_mrule_attempt(mstats: Option<MRuleStatsCtx>, reached: u32) {
    if reached == 0 {
        if let Some(ctx) = mstats {
            ctx.stats
                .record_mrule_reach_attempt(ctx.stratum, ctx.id, ctx.direction);
        }
    }
}

/// `record_mrule_reach` for an analysis allomorph or subrule, whose match ran one FST traversal.
pub(super) fn record_analysis_reach(
    mstats: Option<MRuleStatsCtx>,
    index: u32,
    segments: u64,
    outputs: u64,
    reached: &mut u32,
) {
    if let Some(ctx) = mstats {
        ctx.record_transduce_run();
    }
    record_mrule_reach(mstats, index, segments, outputs, reached);
}

/// Counts one analysis-side `segs_of` construction on the rule's stratum.
pub(super) fn record_analysis_segs_of(mstats: Option<MRuleStatsCtx>) {
    if let Some(ctx) = mstats {
        ctx.record_segs_of_build();
    }
}

/// Attributes a whole rule invocation (gated before the loop, or zero allomorphs reached) to `ALLOMORPH_NONE`.
pub(super) fn record_mrule_none_residual(mstats: Option<MRuleStatsCtx>, segments: u64) {
    let Some(ctx) = mstats else { return };
    ctx.stats
        .record_mrule_attempt(ctx.stratum, ctx.id, ctx.direction, segments);
    ctx.stats
        .record_mrule_outcome(ctx.stratum, ctx.id, ctx.direction, 0);
}

/// Post-loop dispatch: zero-reached takes the full `record_mrule_none_residual` residual, reached-but-empty ticks one rule-level "not applied" instead.
pub(super) fn record_mrule_invocation_end(
    mstats: Option<MRuleStatsCtx>,
    reached: u32,
    total_outputs: u64,
    segments: u64,
) {
    let Some(ctx) = mstats else { return };
    if reached == 0 {
        record_mrule_none_residual(Some(ctx), segments);
    } else if total_outputs == 0 {
        ctx.stats
            .record_mrule_invocation_not_applied(ctx.stratum, ctx.id, ctx.direction);
    }
}

// Table is resolved once per rule application and threaded down explicitly; a word's shape may carry frozen material from an earlier different-table stratum, but nothing here re-derives an identity for it.

// Public API.

// Select the collector policy before entering a rule's allomorph loops.
macro_rules! with_mrule_stats {
    ($stats:expr, $apply:ident($($arg:expr),* $(,)?)) => {{
        if $stats.is_some() {
            $apply::<true>($($arg),*)
        } else {
            $apply::<false>($($arg),*)
        }
    }};
}

/// Apply `rule` forward to `word` (synthesis). Empty if the rule does not apply — gating failed, or
/// no allomorph matched.
///
/// Recompiles every allomorph/subrule LHS FST on every call, deliberately: this entry point is also
/// called on standalone, non-grammar-resident rule fixtures that have no stable index into a
/// `crate::cache::RuleCache`. The real per-word pipeline calls `synthesize_cached` instead.
pub fn synthesize(g: &Grammar, word: &Word, rule: &MorphRuleDef) -> Vec<Word> {
    synthesize_stats_with_policy_and_role(
        g,
        word,
        rule,
        None,
        FinalTemplateSynthesisPolicy::default(),
        legacy_invocation_role(rule),
    )
}

#[inline]
fn legacy_invocation_role(rule: &MorphRuleDef) -> RuleInvocationRole {
    match rule {
        MorphRuleDef::AffixProcess(def) if def.is_template_rule => RuleInvocationRole::TemplateSlot,
        _ => RuleInvocationRole::Ordinary,
    }
}

pub(crate) fn synthesize_with_policy_and_role(
    g: &Grammar,
    word: &Word,
    rule: &MorphRuleDef,
    policy: FinalTemplateSynthesisPolicy,
    role: RuleInvocationRole,
) -> Vec<Word> {
    synthesize_stats_with_policy_and_role(g, word, rule, None, policy, role)
}

fn synthesize_stats_with_policy_and_role(
    g: &Grammar,
    word: &Word,
    rule: &MorphRuleDef,
    mstats: Option<MRuleStatsCtx>,
    policy: FinalTemplateSynthesisPolicy,
    role: RuleInvocationRole,
) -> Vec<Word> {
    let out = match rule {
        MorphRuleDef::AffixProcess(def) => {
            with_mrule_stats!(mstats, synth_affix(g, word, def, mstats, policy, role))
        }
        MorphRuleDef::Compounding(def) => {
            with_mrule_stats!(mstats, synth_compound(g, word, def, mstats, policy, role))
        }
        MorphRuleDef::Realizational(def) => {
            with_mrule_stats!(mstats, synth_realizational(g, word, def, mstats))
        }
    };
    apply_blocking(g, out, rule.blockable())
}

/// The `crate::cache::RuleCache`-aware sibling of `synthesize`, used by the real per-word pipeline.
/// `mrid` must identify `rule` — every production call site already holds both. Pass
/// `&NoopSink`/`TraceHandle::DUMMY` for an untraced call.
#[allow(clippy::too_many_arguments)]
pub(crate) fn synthesize_cached_traced_with_policy_and_role(
    g: &Grammar,
    mrid: MRuleId,
    word: &Word,
    rule: &MorphRuleDef,
    cache: &crate::cache::RuleCache,
    mstats: Option<MRuleStatsCtx>,
    trace: &dyn TraceSink,
    parent: TraceHandle,
    policy: FinalTemplateSynthesisPolicy,
    role: RuleInvocationRole,
) -> Vec<Word> {
    let out = match rule {
        MorphRuleDef::AffixProcess(def) => with_mrule_stats!(
            mstats,
            synth_affix_cached(g, word, def, mrid, cache, mstats, trace, parent, policy, role,)
        ),
        MorphRuleDef::Compounding(def) => with_mrule_stats!(
            mstats,
            synth_compound_cached(g, word, def, mrid, cache, mstats, trace, parent, policy, role,)
        ),
        MorphRuleDef::Realizational(def) => {
            with_mrule_stats!(
                mstats,
                synth_realizational_cached(g, word, def, mrid, cache, mstats, trace, parent)
            )
        }
    };
    apply_blocking_traced(g, out, rule.blockable(), mrid, trace, parent)
}

/// Untraced sibling of `synthesize_cached_traced_with_policy_and_role`, for callers outside this crate that hold a
/// `&RuleCache` but no trace sink. Returns exactly what `synthesize` returns for the same inputs,
/// provided `mrid` identifies `rule`; only where the LHS FST comes from differs.
pub fn synthesize_cached(
    g: &Grammar,
    mrid: MRuleId,
    word: &Word,
    rule: &MorphRuleDef,
    cache: &crate::cache::RuleCache,
) -> Vec<Word> {
    synthesize_cached_traced_with_policy_and_role(
        g,
        mrid,
        word,
        rule,
        cache,
        None,
        &crate::trace::NoopSink,
        crate::trace::TraceHandle::DUMMY,
        FinalTemplateSynthesisPolicy::default(),
        legacy_invocation_role(rule),
    )
}

/// Reports which of `g.mpr_group_ok`'s required/excluded MPR gates actually failed, checked required-then-excluded.
pub(super) fn mpr_gate_reason(
    g: &Grammar,
    required: &pg_grammar_model::model::MprSet,
    excluded: &pg_grammar_model::model::MprSet,
    have: &pg_grammar_model::model::MprSet,
    mstats: Option<MRuleStatsCtx>,
) -> Option<FailureReason> {
    crate::gates::mpr_reason(
        g,
        required,
        excluded,
        have,
        mstats.map(|c| (c.stats, ObjectKind::MorphRule, c.id.0)),
    )
}

pub(super) fn mpr_gate_reason_traced(
    g: &Grammar,
    required: &pg_grammar_model::model::MprSet,
    excluded: &pg_grammar_model::model::MprSet,
    word: &Word,
    mstats: Option<MRuleStatsCtx>,
    mode: TraceMode<'_>,
    owner: MprGateOwner,
) -> Option<FailureReason> {
    if let Some(recorder) = mode.recorder() {
        crate::gates::mpr_reason_recorded(
            g,
            required,
            excluded,
            word,
            mstats.map(|c| (c.stats, ObjectKind::MorphRule, c.id.0)),
            recorder,
            owner,
        )
    } else {
        mpr_gate_reason(g, required, excluded, &word.mpr, mstats)
    }
}

pub(super) fn capture_mpr_failure(
    trace: &dyn TraceSink,
    event: TraceHandle,
    object: crate::trace::TraceObject,
    required: &pg_grammar_model::model::MprSet,
    excluded: &pg_grammar_model::model::MprSet,
    actual: &pg_grammar_model::model::MprSet,
) {
    if trace.captures_failure_context() {
        trace.set_failure_context(
            event,
            crate::trace::FailureContext {
                required: Some(format!("{required:?}")),
                actual: Some(format!("{actual:?}")),
                evidence: Some(crate::trace::RejectionEvidence::MprFeatures {
                    object,
                    required: required.clone(),
                    excluded: excluded.clone(),
                    actual: actual.clone(),
                }),
                ..Default::default()
            },
        );
    }
}

/// Un-apply `rule` to `word` (analysis); empty if it cannot be un-applied. Recompiles on every
/// call — see `synthesize`'s doc for why. The real pipeline calls `analyze_cached`.
pub fn analyze(g: &Grammar, word: &Word, rule: &MorphRuleDef) -> Vec<Word> {
    analyze_stats(g, word, rule, None, false)
}

/// `analyze`'s `--stats`-carrying sibling; `pub(crate)` since only `crate::stratum` needs the ctx.
pub(crate) fn analyze_stats(
    g: &Grammar,
    word: &Word,
    rule: &MorphRuleDef,
    mstats: Option<MRuleStatsCtx>,
    prune_disagreeing_copies: bool,
) -> Vec<Word> {
    match rule {
        MorphRuleDef::AffixProcess(def) => {
            with_mrule_stats!(
                mstats,
                ana_affix(g, word, def, mstats, prune_disagreeing_copies)
            )
        }
        MorphRuleDef::Compounding(def) => {
            with_mrule_stats!(mstats, ana_compound(g, word, def, None, mstats))
        }
        MorphRuleDef::Realizational(def) => {
            with_mrule_stats!(
                mstats,
                ana_realizational(g, word, def, mstats, prune_disagreeing_copies)
            )
        }
    }
}

/// The `crate::cache::RuleCache`-aware sibling of `analyze`. See `synthesize_cached`'s doc
/// for the `mrid`/`rule` correspondence contract.
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(crate) fn analyze_cached(
    g: &Grammar,
    mrid: MRuleId,
    word: &Word,
    rule: &MorphRuleDef,
    cache: &crate::cache::RuleCache,
    mstats: Option<MRuleStatsCtx>,
    prune_disagreeing_copies: bool,
    graph: Option<&ShapeGraph>,
) -> Vec<Word> {
    analyze_cached_mode(
        g,
        mrid,
        word,
        rule,
        cache,
        mstats,
        prune_disagreeing_copies,
        graph,
        false,
        None,
    )
}

/// Tells `recorder` that `allomorph` of an analysed affix matched nothing in `word`.
pub(crate) fn report_pattern_no_match(
    recorder: &dyn Recorder,
    word: &Word,
    allomorph: AllomorphId,
    table: TableId,
) {
    recorder.record_at(
        word,
        Decision::MorphPatternNoMatch {
            allomorph,
            table,
            analysis: true,
        },
    );
}

/// The syntactic gates of a cached affix analysis; see [`admit_affix_cached`].
pub(crate) fn admit_affix(
    g: &Grammar,
    mrid: MRuleId,
    word: &Word,
    rule: &AffixProcessRuleDef,
    cache: &crate::cache::RuleCache,
    mstats: Option<MRuleStatsCtx>,
) -> Option<FeatureStruct> {
    with_mrule_stats!(
        mstats,
        admit_affix_cached(g, mrid, word, rule, cache, mstats, false)
    )
}

/// The rest of [`analyze_cached`] for an affix rule [`admit_affix`] let through and the dispatcher tested at the edges.
#[allow(clippy::too_many_arguments)]
pub(crate) fn analyze_admitted_affix(
    g: &Grammar,
    mrid: MRuleId,
    word: &Word,
    rule: &AffixProcessRuleDef,
    cache: &crate::cache::RuleCache,
    mstats: Option<MRuleStatsCtx>,
    prune_disagreeing_copies: bool,
    recorder: Option<&dyn Recorder>,
    graph: Option<&ShapeGraph>,
    new_syn: FeatureStruct,
    dispatched: Dispatched<'_>,
) -> Vec<Word> {
    with_mrule_stats!(
        mstats,
        match_affix_cached(
            g,
            mrid,
            word,
            rule,
            cache,
            mstats,
            prune_disagreeing_copies,
            recorder,
            graph,
            new_syn,
            Some(dispatched)
        )
    )
}

/// `analyze_cached` for affixed compound non-heads, which must not apply head-scoped `allo.required_syn_fs` narrowing.
pub(crate) fn analyze_cached_non_head(
    g: &Grammar,
    mrid: MRuleId,
    word: &Word,
    rule: &MorphRuleDef,
    cache: &crate::cache::RuleCache,
) -> Vec<Word> {
    analyze_cached_mode(g, mrid, word, rule, cache, None, false, None, true, None)
}

#[allow(clippy::too_many_arguments)]
fn analyze_cached_mode(
    g: &Grammar,
    mrid: MRuleId,
    word: &Word,
    rule: &MorphRuleDef,
    cache: &crate::cache::RuleCache,
    mstats: Option<MRuleStatsCtx>,
    prune_disagreeing_copies: bool,
    graph: Option<&ShapeGraph>,
    is_non_head: bool,
    dispatch: Option<&DispatchShape<'_>>,
) -> Vec<Word> {
    match rule {
        MorphRuleDef::AffixProcess(def) => {
            with_mrule_stats!(
                mstats,
                ana_affix_cached(
                    g,
                    mrid,
                    word,
                    def,
                    cache,
                    mstats,
                    prune_disagreeing_copies,
                    None,
                    graph,
                    is_non_head,
                    false
                )
            )
        }
        MorphRuleDef::Compounding(def) => {
            with_mrule_stats!(
                mstats,
                ana_compound_cached(
                    g, word, def, mrid, cache, None, mstats, None, None, None, None
                )
            )
        }
        MorphRuleDef::Realizational(def) => {
            with_mrule_stats!(
                mstats,
                ana_realizational_cached(
                    g,
                    mrid,
                    word,
                    def,
                    cache,
                    mstats,
                    prune_disagreeing_copies,
                    graph,
                    dispatch,
                )
            )
        }
    }
}

/// `analyze_cached`'s sibling for the one call site that also holds the non-head lexicon filter.
/// Only a `Compounding` rule consumes it. Threading the filter in here rather than post-filtering
/// the returned words is what lets root resolution join C#'s **per-subrule** dedup scope — see
/// `ana_compound_subrule`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn analyze_cached_with_root_filter(
    g: &Grammar,
    mrid: MRuleId,
    word: &Word,
    rule: &MorphRuleDef,
    cache: &crate::cache::RuleCache,
    root_filter: NonHeadRootFilter,
    mstats: Option<MRuleStatsCtx>,
    prune_disagreeing_copies: bool,
    graph: Option<&ShapeGraph>,
    compound_memos: Option<&CompoundMemos>,
    dispatch: Option<&DispatchShape<'_>>,
) -> Vec<Word> {
    match rule {
        MorphRuleDef::AffixProcess(def) => {
            with_mrule_stats!(
                mstats,
                ana_affix_cached(
                    g,
                    mrid,
                    word,
                    def,
                    cache,
                    mstats,
                    prune_disagreeing_copies,
                    None,
                    graph,
                    false,
                    false
                )
            )
        }
        MorphRuleDef::Compounding(def) => {
            with_mrule_stats!(
                mstats,
                ana_compound_cached(
                    g,
                    word,
                    def,
                    mrid,
                    cache,
                    Some(root_filter),
                    mstats,
                    None,
                    compound_memos,
                    None,
                    None,
                )
            )
        }
        MorphRuleDef::Realizational(def) => {
            with_mrule_stats!(
                mstats,
                ana_realizational_cached(
                    g,
                    mrid,
                    word,
                    def,
                    cache,
                    mstats,
                    prune_disagreeing_copies,
                    graph,
                    dispatch,
                )
            )
        }
    }
}

/// Uncached sibling of `analyze_cached_with_root_filter` (the `cache: None` production fallback -- see `analyze`'s doc for why that path still exists); `pub(crate)` since only `crate::stratum` needs the ctx.
pub(crate) fn analyze_with_root_filter_stats(
    g: &Grammar,
    word: &Word,
    rule: &MorphRuleDef,
    root_filter: NonHeadRootFilter,
    mstats: Option<MRuleStatsCtx>,
    prune_disagreeing_copies: bool,
) -> Vec<Word> {
    match rule {
        MorphRuleDef::AffixProcess(def) => {
            with_mrule_stats!(
                mstats,
                ana_affix(g, word, def, mstats, prune_disagreeing_copies)
            )
        }
        MorphRuleDef::Compounding(def) => with_mrule_stats!(
            mstats,
            ana_compound(g, word, def, Some(root_filter), mstats)
        ),
        MorphRuleDef::Realizational(def) => {
            with_mrule_stats!(
                mstats,
                ana_realizational(g, word, def, mstats, prune_disagreeing_copies)
            )
        }
    }
}

// Traced analysis: thin event-emitting shells around the untraced matchers, reimplementing no logic; for `Compounding`, the `Pattern` reason also covers "matched but `resolve_non_head_roots` found no lexicon entry", the closest existing bucket.

/// `analyze_cached`'s traced sibling, sharing this section's fast-path and reason-mapping contract. Non-tree `AffixProcess` callers must have already run `exclude_anywhere::reject_rule`.
// Bundling these would hide that the list is its untraced sibling's, plus a sink and a parent handle.
#[allow(clippy::too_many_arguments)]
pub(crate) fn analyze_cached_traced(
    g: &Grammar,
    mrid: MRuleId,
    word: &Word,
    rule: &MorphRuleDef,
    cache: &crate::cache::RuleCache,
    mstats: Option<MRuleStatsCtx>,
    trace: &dyn TraceSink,
    parent: TraceHandle,
    prune_disagreeing_copies: bool,
    graph: Option<&ShapeGraph>,
    dispatch: Option<&DispatchShape<'_>>,
) -> Vec<Word> {
    let mode = trace.mode();
    // `analyzer.rs` already ran `exclude_anywhere::reject_rule` for non-tree invocations before calling here.
    if let (Some(recorder), MorphRuleDef::AffixProcess(def)) = (mode.recorder(), rule) {
        return with_mrule_stats!(
            mstats,
            ana_affix_cached(
                g,
                mrid,
                word,
                def,
                cache,
                mstats,
                prune_disagreeing_copies,
                Some(recorder),
                graph,
                false,
                true
            )
        );
    }
    if !mode.is_tree() {
        if let MorphRuleDef::AffixProcess(def) = rule {
            return with_mrule_stats!(
                mstats,
                ana_affix_cached(
                    g,
                    mrid,
                    word,
                    def,
                    cache,
                    mstats,
                    prune_disagreeing_copies,
                    None,
                    graph,
                    false,
                    true
                )
            );
        }
        return analyze_cached_mode(
            g,
            mrid,
            word,
            rule,
            cache,
            mstats,
            prune_disagreeing_copies,
            graph,
            false,
            dispatch,
        );
    }
    match rule {
        MorphRuleDef::AffixProcess(def) => with_mrule_stats!(
            mstats,
            ana_affix_cached_traced(
                g,
                word,
                def,
                mrid,
                cache,
                mstats,
                trace,
                parent,
                prune_disagreeing_copies,
                graph,
            )
        ),
        MorphRuleDef::Compounding(def) => {
            with_mrule_stats!(
                mstats,
                ana_compound_cached_traced(
                    g, word, def, mrid, cache, None, mstats, trace, parent, None
                )
            )
        }
        MorphRuleDef::Realizational(def) => with_mrule_stats!(
            mstats,
            ana_realizational_cached_traced(
                g,
                word,
                def,
                mrid,
                cache,
                mstats,
                trace,
                parent,
                prune_disagreeing_copies,
                graph,
                dispatch,
            )
        ),
    }
}

/// `analyze_cached_with_root_filter`'s traced sibling — see this section's header.
#[allow(clippy::too_many_arguments)]
pub(crate) fn analyze_cached_with_root_filter_traced(
    g: &Grammar,
    mrid: MRuleId,
    word: &Word,
    rule: &MorphRuleDef,
    cache: &crate::cache::RuleCache,
    root_filter: NonHeadRootFilter,
    mstats: Option<MRuleStatsCtx>,
    trace: &dyn TraceSink,
    parent: TraceHandle,
    prune_disagreeing_copies: bool,
    graph: Option<&ShapeGraph>,
    compound_memos: Option<&CompoundMemos>,
    dispatch: Option<&self::dispatch_shape::DispatchShape<'_>>,
    admitted_mrules: Option<&[bool]>,
) -> Vec<Word> {
    if let (Some(recorder), MorphRuleDef::Compounding(def)) = (trace.mode().recorder(), rule) {
        return with_mrule_stats!(
            mstats,
            ana_compound_cached(
                g,
                word,
                def,
                mrid,
                cache,
                Some(root_filter),
                mstats,
                Some(recorder),
                compound_memos,
                dispatch,
                admitted_mrules,
            )
        );
    }
    if !trace.is_tracing() {
        if let MorphRuleDef::Compounding(def) = rule {
            return with_mrule_stats!(
                mstats,
                ana_compound_cached(
                    g,
                    word,
                    def,
                    mrid,
                    cache,
                    Some(root_filter),
                    mstats,
                    None,
                    compound_memos,
                    dispatch,
                    admitted_mrules,
                )
            );
        }
        return analyze_cached_with_root_filter(
            g,
            mrid,
            word,
            rule,
            cache,
            root_filter,
            mstats,
            prune_disagreeing_copies,
            graph,
            compound_memos,
            dispatch,
        );
    }
    match rule {
        MorphRuleDef::AffixProcess(def) => with_mrule_stats!(
            mstats,
            ana_affix_cached_traced(
                g,
                word,
                def,
                mrid,
                cache,
                mstats,
                trace,
                parent,
                prune_disagreeing_copies,
                graph,
            )
        ),
        MorphRuleDef::Compounding(def) => with_mrule_stats!(
            mstats,
            ana_compound_cached_traced(
                g,
                word,
                def,
                mrid,
                cache,
                Some(root_filter),
                mstats,
                trace,
                parent,
                compound_memos,
            )
        ),
        MorphRuleDef::Realizational(def) => with_mrule_stats!(
            mstats,
            ana_realizational_cached_traced(
                g,
                word,
                def,
                mrid,
                cache,
                mstats,
                trace,
                parent,
                prune_disagreeing_copies,
                graph,
                dispatch,
            )
        ),
    }
}

/// `Word.CheckBlocking`: if the word's root morpheme belongs to a family, search the family's other
/// entries in document order for one in the SAME stratum whose lexical syntactic FS is subsumed by
/// this word's accumulated syntactic FS. The first match wins and the word is replaced by a fresh
/// root-level word seeded from that entry's primary allomorph, discarding every rule applied so
/// far. Returns the blocking entry with its seed, or `None` when not blocked. Compounding outputs carry the head's root allomorph forward, so no
/// rule-kind branch is needed.
///
/// The guessed-root arm is load-bearing, not defensive: blocking runs on the output of any
/// blockable rule, including one applied over a guessed root, and indexing `allomorph_owners` with
/// the sentinel panics. `None` is also the faithful answer — a guessed root has no family.
pub(crate) fn check_blocking(g: &Grammar, w: &Word) -> Option<(LexEntryId, Word)> {
    let root_id = w.root_allomorph?;
    if root_id == AllomorphId::GUESSED {
        return None;
    }
    let AllomorphOwner::Root(le, _) = g.allomorph_owners[root_id.0 as usize] else {
        return None;
    };
    let family = g.entries[le.0 as usize].family?;
    for &other in &g.families[family.0 as usize].entries {
        if other == le {
            continue;
        }
        let entry = &g.entries[other.0 as usize];
        if g.morphemes[entry.morpheme.0 as usize].stratum != w.stratum {
            continue;
        }
        if pg_featstruct::subsumes(&w.syn_fs, g.fs_interner.get(entry.syn_fs)) {
            let mut seed = seed_from_entry(g, other, w.real_fs.clone());
            seed.set_collect_partials(w.collect_partials());
            return Some((other, seed));
        }
    }
    None
}

/// Runs `check_blocking` once over the whole output rather than inline per C#'s three loops — observably equivalent, since blocking only substitutes one already-produced word and never affects loop continuation.
fn apply_blocking(g: &Grammar, words: Vec<Word>, blockable: bool) -> Vec<Word> {
    if !blockable {
        return words;
    }
    words
        .into_iter()
        .map(|w| check_blocking(g, &w).map_or(w, |(_, replacement)| replacement))
        .collect()
}

/// `apply_blocking`'s traced sibling: blocking runs as a post-pass, so `Applied` is emitted for the pre-block word — an accepted approximation of C#'s event ordering (counts and reasons still match).
fn apply_blocking_traced(
    g: &Grammar,
    words: Vec<Word>,
    blockable: bool,
    mrid: MRuleId,
    trace: &dyn TraceSink,
    parent: TraceHandle,
) -> Vec<Word> {
    if !blockable {
        return words;
    }
    words
        .into_iter()
        .map(|w| match check_blocking(g, &w) {
            Some((entry, mut new_word)) => {
                if trace.is_tracing() {
                    let event = trace.blocked(parent, mrid, &new_word, entry);
                    trace.blocked_original(event, &w);
                }
                new_word.trace = w.trace;
                new_word
            }
            None => w,
        })
        .collect()
}

/// Build a fresh root-level word from `le`'s primary allomorph — C#'s `Word(RootAllomorph,
/// FeatureStruct)` ctor. The primary allomorph is index 0; the loader never reorders them. Every
/// field starts fresh from the entry, with no rule-application history, EXCEPT the realizational
/// FS, which the caller supplies from the current word — a bare `LexEntry` has no such concept.
pub(crate) fn seed_from_entry(g: &Grammar, le: LexEntryId, real_fs: FeatureStruct) -> Word {
    let entry = &g.entries[le.0 as usize];
    let allo = &entry.allomorphs[0];
    let stratum = g.morphemes[entry.morpheme.0 as usize].stratum;
    let table = &g.char_tables[g.strata[stratum.0 as usize].table.0 as usize];
    let shape = crate::shape_feat::segment_with_features(g, table, &allo.shape.text)
        .unwrap_or_else(|_| allo.shape.shape.clone());
    let mut w = Word::new(shape, stratum);
    w.syn_fs = g.fs_interner.get(entry.syn_fs).clone();
    w.mpr = entry.mpr.clone();
    w.flags.set_is_partial(entry.is_partial());
    w.root_allomorph = Some(allo.id);
    w.real_fs = real_fs;
    w.morphs = vec![MorphRecord::new(allo.id, entry.morpheme, 0)];
    w
}

#[cfg(test)]
pub(crate) fn match_affix_for_test(
    g: &Grammar,
    mrid: MRuleId,
    word: &Word,
    rule: &AffixProcessRuleDef,
    cache: &crate::cache::RuleCache,
    recorder: Option<&dyn Recorder>,
) -> Vec<Word> {
    let Some(new_syn) = admit_affix_cached::<false>(g, mrid, word, rule, cache, None, false) else {
        return Vec::new();
    };
    match_affix_cached::<false>(
        g, mrid, word, rule, cache, None, true, recorder, None, new_syn, None,
    )
}

// Feature / lane helpers.
