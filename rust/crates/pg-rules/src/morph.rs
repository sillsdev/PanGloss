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

use pg_featstruct::{flat_unifiable, is_unifiable, priority_union, unify, FeatureStruct};
use pg_fst::{CompileInput, CompileNode, Direction, Fst, FstResult, Segment, Transduce};
use pg_grammar_model::chardef::CharDefId;
use pg_grammar_model::featsys::FlatIndex;
use pg_grammar_model::model::{
    AffixAllomorphDef, AffixProcessRuleDef, AllomorphId, AllomorphOwner, CompoundingRuleDef,
    CompoundingSubruleDef, Grammar, LexEntryDef, LexEntryId, MRuleId, MorphRuleDef, MorphemeId,
    NaturalClassKind, OutputAction, PartRef, Pattern, PatternNode, RealizationalRuleDef,
    ReduplicationHint, RootAllomorphDef, SimpleContext, StratumId, TableId,
};
use pg_shape::{CdSet, EffectiveCdSet, NodeKind, Shape, ShapeBuilder, NO_CHAR_DEF};

use crate::bridge::{BridgeError, PatternBridge, StrRepMatcher};
use crate::observations::{CompoundMember, Decision, MprGateOwner, Recorder};
use crate::shape_graph::{consult, Consult, ShapeGraph};
use crate::stats::{MRuleStatsCtx, ObjectKind, OverlayPhase};
use crate::stratum::{FinalTemplateSynthesisPolicy, NonHeadRootFilter, RuleInvocationRole};
use crate::trace::{FailureReason, TraceHandle, TraceMode, TraceSink};
use crate::word::{MorphGroup, MorphLayout, MorphRecord, MorphStatus, Word};
use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};

pub mod affixed_non_head;
pub(crate) mod edge_index;
mod edge_prefilter;
#[cfg(test)]
mod gate_tests;
mod merge_captures;
mod optional_runs;
#[cfg(test)]
mod shape_mark_tests;

// Analysis-side allomorph/subrule stats attribution; see `crate::stats::MRuleStatsCtx`.

/// Ticks the rule's own `attempts` once on the invocation's first-reached allomorph/subrule (`index`, 0-based) and always records that allomorph's own work/outputs; shifts by one so index 0 never collides with `ALLOMORPH_NONE`.
fn record_mrule_reach(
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
fn record_interrupted_mrule_attempt(mstats: Option<MRuleStatsCtx>, reached: u32) {
    if reached == 0 {
        if let Some(ctx) = mstats {
            ctx.stats
                .record_mrule_reach_attempt(ctx.stratum, ctx.id, ctx.direction);
        }
    }
}

/// `record_mrule_reach` for an analysis allomorph or subrule, whose match ran one FST traversal.
fn record_analysis_reach(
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
fn record_analysis_segs_of(mstats: Option<MRuleStatsCtx>) {
    if let Some(ctx) = mstats {
        ctx.record_segs_of_build();
    }
}

/// Attributes a whole rule invocation (gated before the loop, or zero allomorphs reached) to `ALLOMORPH_NONE`.
fn record_mrule_none_residual(mstats: Option<MRuleStatsCtx>, segments: u64) {
    let Some(ctx) = mstats else { return };
    ctx.stats
        .record_mrule_attempt(ctx.stratum, ctx.id, ctx.direction, segments);
    ctx.stats
        .record_mrule_outcome(ctx.stratum, ctx.id, ctx.direction, 0);
}

/// Post-loop dispatch: zero-reached takes the full `record_mrule_none_residual` residual, reached-but-empty ticks one rule-level "not applied" instead.
fn record_mrule_invocation_end(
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
    synthesize_with_policy(g, word, rule, FinalTemplateSynthesisPolicy::default())
}

/// Policy-aware sibling of `synthesize`; the compatibility wrapper above keeps the historical
/// rescue behavior unless the parse owner opts into the result-changing override.
pub fn synthesize_with_policy(
    g: &Grammar,
    word: &Word,
    rule: &MorphRuleDef,
    policy: FinalTemplateSynthesisPolicy,
) -> Vec<Word> {
    synthesize_stats_with_policy(g, word, rule, None, policy)
}

#[inline]
fn legacy_invocation_role(rule: &MorphRuleDef) -> RuleInvocationRole {
    match rule {
        MorphRuleDef::AffixProcess(def) if def.is_template_rule => RuleInvocationRole::TemplateSlot,
        _ => RuleInvocationRole::Ordinary,
    }
}

/// `synthesize`'s `--stats`-carrying sibling; `pub(crate)` since only `crate::stratum` needs the ctx.
#[allow(dead_code)]
pub(crate) fn synthesize_stats(
    g: &Grammar,
    word: &Word,
    rule: &MorphRuleDef,
    mstats: Option<MRuleStatsCtx>,
) -> Vec<Word> {
    synthesize_stats_with_policy(
        g,
        word,
        rule,
        mstats,
        FinalTemplateSynthesisPolicy::default(),
    )
}

pub(crate) fn synthesize_stats_with_policy(
    g: &Grammar,
    word: &Word,
    rule: &MorphRuleDef,
    mstats: Option<MRuleStatsCtx>,
    policy: FinalTemplateSynthesisPolicy,
) -> Vec<Word> {
    // Callers without a call-site role retain the affix metadata interpretation.
    let role = legacy_invocation_role(rule);
    synthesize_stats_with_policy_and_role(g, word, rule, mstats, policy, role)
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
pub(crate) fn synthesize_cached_traced(
    g: &Grammar,
    mrid: MRuleId,
    word: &Word,
    rule: &MorphRuleDef,
    cache: &crate::cache::RuleCache,
    mstats: Option<MRuleStatsCtx>,
    trace: &dyn TraceSink,
    parent: TraceHandle,
) -> Vec<Word> {
    synthesize_cached_traced_with_policy(
        g,
        mrid,
        word,
        rule,
        cache,
        mstats,
        trace,
        parent,
        FinalTemplateSynthesisPolicy::default(),
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn synthesize_cached_traced_with_policy(
    g: &Grammar,
    mrid: MRuleId,
    word: &Word,
    rule: &MorphRuleDef,
    cache: &crate::cache::RuleCache,
    mstats: Option<MRuleStatsCtx>,
    trace: &dyn TraceSink,
    parent: TraceHandle,
    policy: FinalTemplateSynthesisPolicy,
) -> Vec<Word> {
    // Callers without a role retain metadata semantics; guided synthesis passes one.
    let role = legacy_invocation_role(rule);
    synthesize_cached_traced_with_policy_and_role(
        g, mrid, word, rule, cache, mstats, trace, parent, policy, role,
    )
}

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

/// Untraced sibling of `synthesize_cached_traced`, for callers outside this crate that hold a
/// `&RuleCache` but no trace sink. Returns exactly what `synthesize` returns for the same inputs,
/// provided `mrid` identifies `rule`; only where the LHS FST comes from differs.
pub fn synthesize_cached(
    g: &Grammar,
    mrid: MRuleId,
    word: &Word,
    rule: &MorphRuleDef,
    cache: &crate::cache::RuleCache,
) -> Vec<Word> {
    synthesize_cached_traced(
        g,
        mrid,
        word,
        rule,
        cache,
        None,
        &crate::trace::NoopSink,
        crate::trace::TraceHandle::DUMMY,
    )
}

/// Reports which of `g.mpr_group_ok`'s required/excluded MPR gates actually failed, checked required-then-excluded.
fn mpr_gate_reason(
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

fn mpr_gate_reason_traced(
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

fn capture_mpr_failure(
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
                    graph
                )
            )
        }
        MorphRuleDef::Compounding(def) => {
            with_mrule_stats!(
                mstats,
                ana_compound_cached(g, word, def, mrid, cache, None, mstats, None)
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
                    graph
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
                    graph
                )
            )
        }
        MorphRuleDef::Compounding(def) => {
            with_mrule_stats!(
                mstats,
                ana_compound_cached(g, word, def, mrid, cache, Some(root_filter), mstats, None)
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
                    graph
                )
            )
        }
    }
}

/// Uncached sibling of `analyze_cached_with_root_filter` (the `cache: None` production fallback —
/// see `analyze`'s doc for why that path still exists).
pub fn analyze_with_root_filter(
    g: &Grammar,
    word: &Word,
    rule: &MorphRuleDef,
    root_filter: NonHeadRootFilter,
) -> Vec<Word> {
    analyze_with_root_filter_stats(g, word, rule, root_filter, None, false)
}

/// `analyze_with_root_filter`'s `--stats`-carrying sibling; `pub(crate)` since only `crate::stratum` needs the ctx.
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

/// `analyze_cached`'s traced sibling, sharing this section's fast-path and reason-mapping contract.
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
) -> Vec<Word> {
    let mode = trace.mode();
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
                graph
            )
        );
    }
    if !mode.is_tree() {
        return analyze_cached(
            g,
            mrid,
            word,
            rule,
            cache,
            mstats,
            prune_disagreeing_copies,
            graph,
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
                ana_compound_cached_traced(g, word, def, mrid, cache, None, mstats, trace, parent)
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
                Some(recorder)
            )
        );
    }
    if !trace.is_tracing() {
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
            )
        ),
    }
}

#[allow(clippy::too_many_arguments)]
fn ana_affix_cached_traced<const COLLECT_STATS: bool>(
    g: &Grammar,
    word: &Word,
    rule: &AffixProcessRuleDef,
    mrid: MRuleId,
    cache: &crate::cache::RuleCache,
    mstats: Option<MRuleStatsCtx>,
    trace: &dyn TraceSink,
    parent: TraceHandle,
    prune_disagreeing_copies: bool,
    graph: Option<&ShapeGraph>,
) -> Vec<Word> {
    let mstats = if COLLECT_STATS { mstats } else { None };
    let new_syn = ana_syn_fs(g, rule.required_syn_fs, rule.out_syn_fs, word, mstats);
    let Some(new_syn) = new_syn else {
        trace.morphological_rule_not_unapplied(
            parent,
            mrid,
            -1,
            word,
            FailureReason::RequiredSyntacticFeatureStruct,
        );
        record_mrule_none_residual(mstats, word.shape.len() as u64);
        return Vec::new();
    };
    // A trace reads every allomorph's events, so a stored row only sets the charge here.
    let run = match consult(graph, mrid, prune_disagreeing_copies, &word.shape, true) {
        Consult::Run(run) => run,
        Consult::Stopped => {
            record_interrupted_mrule_attempt(mstats, 0);
            return Vec::new();
        }
        Consult::Replay(_) => unreachable!("an observed application re-runs the match"),
    };
    let table = crate::cache::owning_table_for_morpheme(g, rule.morpheme).unwrap_or(TableId(0));
    let (segs, node_of) = segs_of(g, table, &word.shape, false);
    record_analysis_segs_of(mstats);
    let mut output = Vec::new();
    let mut reached: u32 = 0;
    for (i, allo) in rule.allomorphs.iter().enumerate() {
        if !pg_fst::work::consume() {
            record_interrupted_mrule_attempt(mstats, reached);
            return Vec::new();
        }
        let Some((fst, lhs)) = cache.allomorph(allo.id).ana_lhs.as_deref() else {
            continue;
        };
        if cache.edge_prefilter() && lhs.edge_rejects(&segs) {
            record_mrule_reach(mstats, i as u32, 0, 0, &mut reached);
            trace.morphological_rule_not_unapplied(
                parent,
                mrid,
                i as i32,
                word,
                FailureReason::Pattern,
            );
            continue;
        }
        let before = output.len();
        let matches = {
            let _allo_time = mstats.map(|m| m.time_allomorph(i));
            ana_affix_allomorph(
                g,
                table,
                word,
                allo,
                lhs,
                fst,
                &segs,
                &node_of,
                &new_syn,
                prune_disagreeing_copies,
                None,
            )
        };
        for mut w in matches {
            w.trace = Some(trace.morphological_rule_unapplied(parent, mrid, i as i32, &w));
            output.push(w);
        }
        let n = (output.len() - before) as u64;
        record_analysis_reach(mstats, i as u32, segs.len() as u64, n, &mut reached);
        if output.len() == before {
            trace.morphological_rule_not_unapplied(
                parent,
                mrid,
                i as i32,
                word,
                FailureReason::Pattern,
            );
        }
    }
    record_mrule_invocation_end(mstats, reached, output.len() as u64, segs.len() as u64);
    run.finish(&mut output);
    output
}

#[allow(clippy::too_many_arguments)]
fn ana_realizational_cached_traced<const COLLECT_STATS: bool>(
    g: &Grammar,
    word: &Word,
    rule: &RealizationalRuleDef,
    mrid: MRuleId,
    cache: &crate::cache::RuleCache,
    mstats: Option<MRuleStatsCtx>,
    trace: &dyn TraceSink,
    parent: TraceHandle,
    prune_disagreeing_copies: bool,
    graph: Option<&ShapeGraph>,
) -> Vec<Word> {
    let mstats = if COLLECT_STATS { mstats } else { None };
    let Some(real_fs) = ana_real_fs(g, rule.real_fs, word, mstats) else {
        trace.morphological_rule_not_unapplied(
            parent,
            mrid,
            -1,
            word,
            FailureReason::RequiredSyntacticFeatureStruct,
        );
        record_mrule_none_residual(mstats, word.shape.len() as u64);
        return Vec::new();
    };
    let run = match consult(graph, mrid, prune_disagreeing_copies, &word.shape, true) {
        Consult::Run(run) => run,
        Consult::Stopped => return Vec::new(),
        Consult::Replay(_) => unreachable!("an observed application re-runs the match"),
    };
    let table = crate::cache::owning_table_for_morpheme(g, rule.morpheme).unwrap_or(TableId(0));
    let (segs, node_of) = segs_of(g, table, &word.shape, false);
    record_analysis_segs_of(mstats);
    let mut output = Vec::new();
    let mut reached: u32 = 0;
    for (i, allo) in rule.allomorphs.iter().enumerate() {
        if !pg_fst::work::consume() {
            return Vec::new();
        }
        let Some((fst, lhs)) = cache.allomorph(allo.id).ana_lhs.as_deref() else {
            continue;
        };
        let before = output.len();
        let matches = {
            let _allo_time = mstats.map(|m| m.time_allomorph(i));
            ana_realizational_allomorph(
                g,
                table,
                word,
                allo,
                lhs,
                fst,
                &segs,
                &node_of,
                &real_fs,
                prune_disagreeing_copies,
            )
        };
        for mut w in matches {
            w.trace = Some(trace.morphological_rule_unapplied(parent, mrid, i as i32, &w));
            output.push(w);
        }
        let n = (output.len() - before) as u64;
        record_analysis_reach(mstats, i as u32, segs.len() as u64, n, &mut reached);
        if output.len() == before {
            trace.morphological_rule_not_unapplied(
                parent,
                mrid,
                i as i32,
                word,
                FailureReason::Pattern,
            );
        }
    }
    record_mrule_invocation_end(mstats, reached, output.len() as u64, segs.len() as u64);
    run.finish(&mut output);
    output
}

#[allow(clippy::too_many_arguments)]
fn ana_compound_cached_traced<const COLLECT_STATS: bool>(
    g: &Grammar,
    word: &Word,
    rule: &CompoundingRuleDef,
    mrid: MRuleId,
    cache: &crate::cache::RuleCache,
    root_filter: Option<NonHeadRootFilter>,
    mstats: Option<MRuleStatsCtx>,
    trace: &dyn TraceSink,
    parent: TraceHandle,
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
    let walk = non_head_prefix_walk(g, word, rule, &node_of, root_filter, true);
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
                Some(affixed_non_head::Ctx { cache, mrid }),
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

// Feature / lane helpers.

fn feat_width(g: &Grammar) -> usize {
    pg_grammar_model::membership::width(&g.phon_features)
}

fn full_mask(g: &Grammar, f: usize) -> u64 {
    pg_grammar_model::membership::mask(&g.phon_features, f)
}

/// Driver full-mask lane vector (width `W`, unconstrained everywhere).
fn full_lanes(g: &Grammar) -> Vec<u64> {
    (0..feat_width(g)).map(|f| full_mask(g, f)).collect()
}

/// Fit a lane row to width `W`: truncate extra, pad missing with `full_mask` (unconstrained).
fn fit(g: &Grammar, lanes: &[u64]) -> Vec<u64> {
    let mut out = Vec::new();
    fit_into(g, lanes, &mut out);
    out
}

/// `fit` written over `out`, so a caller fitting one row after another keeps one buffer.
fn fit_into(g: &Grammar, lanes: &[u64], out: &mut Vec<u64>) {
    out.clear();
    out.extend(
        (0..feat_width(g)).map(|f| lanes.get(f).copied().unwrap_or_else(|| full_mask(g, f))),
    );
}

/// Driver lanes for a char-def, `full_mask` for unmentioned/boundary lanes; `table` is the rule's own owning table, never an implicit default.
fn cd_lanes(g: &Grammar, table: TableId, cd_raw: u32) -> Vec<u64> {
    if cd_raw == NO_CHAR_DEF {
        return full_lanes(g);
    }
    let t = &g.char_tables[table.0 as usize];
    fit(g, &t.get(CharDefId(cd_raw)).matching_lanes())
}

/// The `(feature, symbol-bits)` a `SimpleContext` pins; alpha-variable features are left unconstrained.
pub fn ctx_pins(g: &Grammar, table: TableId, ctx: &SimpleContext) -> Vec<(usize, u64)> {
    let w = feat_width(g);
    let t = &g.char_tables[table.0 as usize];
    let nc = &g.natural_classes[ctx.nat_class.0 as usize];
    let alpha: HashSet<usize> = ctx.vars.iter().map(|v| v.feature.0 as usize).collect();
    let mut pins: Vec<(usize, u64)> = match &nc.kind {
        NaturalClassKind::Feature(pairs) => pairs
            .iter()
            .filter(|(f, _)| !alpha.contains(&(f.0 as usize)))
            .map(|(f, b)| (f.0 as usize, b.0))
            .collect(),
        NaturalClassKind::Segments(segs) => (0..w)
            .filter_map(|f| {
                let bits = segs.iter().fold(0u64, |acc, cd| {
                    acc | fit(g, &t.get(*cd).matching_lanes())[f]
                });
                (bits != full_mask(g, f)).then_some((f, bits))
            })
            .collect(),
    };
    pins.retain(|(f, _)| *f < g.phon_features.len());
    pins.push((
        g.phon_features.len(),
        pg_grammar_model::membership::class_bits(nc, g.phon_features.type_flat()),
    ));
    pins
}

/// Driver lanes for a `SimpleContext` (width `W`).
fn ctx_lanes(g: &Grammar, table: TableId, ctx: &SimpleContext) -> Vec<u64> {
    let mut lanes = full_lanes(g);
    for (f, bits) in ctx_pins(g, table, ctx) {
        lanes[f] = bits;
    }
    lanes
}

/// The char-def-set a `SimpleContext`'s natural class carries; `Unrestricted` rather than a full-table bitset when the class means "any segment".
fn ctx_cd_set(g: &Grammar, table: TableId, ctx: &SimpleContext) -> CdSet {
    let nc = &g.natural_classes[ctx.nat_class.0 as usize];
    let pins: Vec<_> = ctx_pins(g, table, ctx)
        .into_iter()
        .map(|(lane, bits)| (FlatIndex(lane as u32), pg_featstruct::SymbolBits(bits)))
        .collect();
    pg_grammar_model::segment::nat_class_cd_set_with_constraints(
        &g.char_tables[table.0 as usize],
        nc,
        &pins,
    )
}

/// The char-defs a `SimpleContext` node is spelled from: `None` when the class means any segment.
pub fn ctx_cd_members(g: &Grammar, table: TableId, ctx: &SimpleContext) -> Option<Vec<CharDefId>> {
    match ctx_cd_set(g, table, ctx) {
        CdSet::Unrestricted => None,
        CdSet::Members(bits) => Some(
            g.char_tables[table.0 as usize]
                .iter()
                .filter(|(id, _)| bits.contains(id.0))
                .map(|(id, _)| id)
                .collect(),
        ),
    }
}

/// The owned `CdSet` for a copied `OutNode`: harmlessly `Unrestricted` for a concrete source (its `char_def` already carries identity), real propagation only when the source was itself `NO_CHAR_DEF`.
fn cd_set_of(shape: &Shape, p: usize) -> CdSet {
    match shape.node_cd_set(p) {
        EffectiveCdSet::Singleton(_) | EffectiveCdSet::Unrestricted => CdSet::Unrestricted,
        EffectiveCdSet::Members(b) => CdSet::Members(b.clone()),
    }
}

/// Converts driver full-mask lanes to FST-facing lanes (`full_mask` -> `u64::MAX`) so constraints canonicalize identically to `bridge`/`rewrite`.
fn to_fst(g: &Grammar, lanes: &[u64]) -> Vec<u64> {
    lanes
        .iter()
        .enumerate()
        .map(|(f, &l)| if l == full_mask(g, f) { u64::MAX } else { l })
        .collect()
}

// Segment sequences + shape freezing.

/// Build the FST segment sequence for a shape under the matcher filter, plus a `seg-pos → shape
/// node index` map. Synthesis includes boundaries as optional segments; analysis is `Segment`-only.
///
/// A `Segment`-kind node carrying its own Optional flag must also be passed through as optional,
/// not just boundaries. Phonological analysis marks re-inserted deleted material and unapplied
/// epenthesis Optional precisely so a later morphological analysis LHS can explore both "present"
/// and "skipped"; passing such a node as mandatory silently discards that signal and makes any
/// affix rule sitting above such a phonological rule unable to skip it.
pub(crate) fn segs_of(
    g: &Grammar,
    table: TableId,
    shape: &Shape,
    include_boundaries: bool,
) -> (Vec<Segment>, Vec<usize>) {
    // The `StrRep` identity lane: an `Unrestricted` node or a too-wide table omits it, and absent means all-ones (matches any identity), matching a C# node with no `StrRep`.
    let id_width = crate::bridge::id_lane_width(g, table);
    let id_bits = |i: usize| -> Option<u64> {
        match shape.node_cd_set(i) {
            pg_shape::EffectiveCdSet::Singleton(cd) => Some(1u64 << cd),
            pg_shape::EffectiveCdSet::Members(b) => b.as_u64(),
            pg_shape::EffectiveCdSet::Unrestricted => None,
        }
    };
    // A table too wide for the id lane carries identity in the chunked `StrRep` lanes instead, featured or not, so a literal or class constraint still discriminates segments.
    let wide_strrep = id_width
        .is_none()
        .then(|| StrRepMatcher::identity(g, &g.char_tables[table.0 as usize]));
    // The lane row's final length, so the identity lanes appended below never regrow the vector.
    let row_capacity = match (id_width, wide_strrep) {
        (Some(w), _) => w + 1,
        (None, Some(strrep)) => strrep.lane_count(),
        (None, None) => 0,
    }
    .max(shape.feat_width() as usize);
    let row = |i: usize| -> Vec<u64> {
        let mut lanes = Vec::with_capacity(row_capacity);
        lanes.extend_from_slice(shape.node_lanes(i));
        lanes
    };
    let with_id = |i: usize, mut lanes: Vec<u64>| -> Vec<u64> {
        if let Some(w) = id_width {
            // Only reached on ≤64-def tables, so a `Singleton` shift can never overflow.
            if let Some(bits) = id_bits(i) {
                crate::bridge::push_id_lane(&mut lanes, w, bits);
            }
        } else if let Some(strrep) = wide_strrep {
            match shape.node_cd_set(i) {
                pg_shape::EffectiveCdSet::Singleton(cd) => {
                    strrep.input(&mut lanes, cd, &pg_shape::CdSet::Unrestricted);
                }
                pg_shape::EffectiveCdSet::Members(bits) => strrep.input(
                    &mut lanes,
                    pg_shape::NO_CHAR_DEF,
                    &pg_shape::CdSet::Members(bits.clone()),
                ),
                pg_shape::EffectiveCdSet::Unrestricted => strrep.input(
                    &mut lanes,
                    pg_shape::NO_CHAR_DEF,
                    &pg_shape::CdSet::Unrestricted,
                ),
            }
        }
        lanes
    };
    let mut segs = Vec::with_capacity(shape.len());
    let mut node_of = Vec::with_capacity(shape.len());
    for i in 0..shape.len() {
        match shape.kind(i) {
            NodeKind::Segment => {
                let lanes = with_id(i, row(i));
                // A star is matched at most once here, like any optional node (machine#670): affix, realizational and compounding analysis never share one star between the stem and the affix.
                segs.push(if shape.flags(i).is_optional() {
                    Segment::optional(lanes)
                } else {
                    Segment::new(lanes)
                });
                node_of.push(i);
            }
            NodeKind::Boundary if include_boundaries => {
                segs.push(Segment::optional(with_id(i, row(i))));
                node_of.push(i);
            }
            _ => {}
        }
    }
    (segs, node_of)
}

/// Provenance of an output node, used for morph attribution and span remapping.
#[derive(Copy, Clone, PartialEq, Eq, Debug)]
enum Origin {
    /// Copied from the head/input word's interior node `idx` (0-based interior index).
    Head(usize),
    /// Copied from the non-head word's interior node `idx`.
    NonHead(usize),
    /// New affix material (InsertSegments/InsertContext/ModifyFromInput on an affix rule).
    Affix,
    /// Inserted linker material carrying no morpheme (e.g. a compounding "+" boundary).
    Insert,
}

#[derive(Clone, Debug)]
struct OutNode<'a> {
    kind: NodeKind,
    char_def: u32,
    /// Width-`W` lane row: borrowed from the source shape when it already has that width, so a copied node costs no allocation.
    lanes: std::borrow::Cow<'a, [u64]>,
    optional: bool,
    origin: Origin,
    /// Char-def-set identity, consulted only when `char_def == NO_CHAR_DEF`; a real `char_def` leaves this `Unrestricted` and unread.
    cd_set: CdSet,
    generated_full: Vec<u32>,
    unresolved_variables: Vec<u32>,
}

/// Freezes interior `OutNode`s into a bracketed `Shape`; optional segments use a delete-then-reinsert workaround since `ShapeBuilder` has no set-flags-in-place.
fn freeze_out(g: &Grammar, nodes: &[OutNode<'_>]) -> Shape {
    let w = feat_width(g) as u32;
    let mut b = ShapeBuilder::with_features_capacity(w, nodes.len());
    // One row buffer for every node: a row is copied into the shape, never kept.
    let mut lanes = Vec::with_capacity(w as usize);
    for (i, n) in nodes.iter().enumerate() {
        fit_into(g, &n.lanes, &mut lanes);
        match n.kind {
            // Class insertions carry their real cd_set; a concrete segment's own char_def is already the identity, so `n.cd_set` goes unread there.
            NodeKind::Segment if n.char_def == NO_CHAR_DEF => {
                b.push_segment_with_lanes_and_set(&lanes, n.cd_set.clone())
            }
            NodeKind::Segment => b.push_segment_with_lanes(n.char_def, &lanes),
            NodeKind::Boundary => b.push_boundary_with_lanes(n.char_def, &lanes),
            _ => {}
        }
        b.set_generated_full(i + 1, &n.generated_full);
        b.set_unresolved_variables(i + 1, &n.unresolved_variables);
    }
    let mut shape = b.finish();
    let optional_positions: Vec<usize> = nodes
        .iter()
        .enumerate()
        .filter(|(_, n)| n.optional && n.kind == NodeKind::Segment)
        .map(|(i, _)| i + 1) // +1 for the left anchor
        .collect();
    if !optional_positions.is_empty() {
        let mut m = ShapeBuilder::from_shape(&shape);
        for idx in optional_positions {
            let n = &nodes[idx - 1];
            fit_into(g, &n.lanes, &mut lanes);
            m.delete(idx);
            if n.char_def == NO_CHAR_DEF {
                m.insert_with_set(
                    idx,
                    pg_shape::NodeFlags(pg_shape::NodeFlags::OPTIONAL),
                    &lanes,
                    n.cd_set.clone(),
                );
            } else {
                m.insert(
                    idx,
                    NodeKind::Segment,
                    n.char_def,
                    pg_shape::NodeFlags(pg_shape::NodeFlags::OPTIONAL),
                    &lanes,
                );
            }
            m.set_generated_full(idx, &n.generated_full);
            m.set_unresolved_variables(idx, &n.unresolved_variables);
        }
        shape = m.freeze();
    }
    shape
}

// Part-group matching (synthesis + compounding head/non-head).

/// Compile a list of LHS `parts` into one FST whose parts are wrapped in named capture groups
/// (`{prefix}{i}`), returning the FST and the group names in order. `pub(crate)` so
/// `crate::cache::RuleCache::build` can call it once per allomorph/subrule instead of recompiling.
pub(crate) fn compile_parts(
    g: &Grammar,
    table: TableId,
    parts: &[Pattern],
    prefix: &str,
    deterministic: bool,
) -> Result<(Fst, Vec<String>), BridgeError> {
    // Morphological-LHS FSTs carry the `StrRep` identity lane, matching what `segs_of` emits.
    let bridge = PatternBridge::new(g)
        .with_table(table)
        .deterministic(deterministic)
        .id_lane(true)
        // Safe on a featured grammar: the identity lanes follow the feature lanes and a node whose identity is unknown inputs all-ones there, so they only ever remove a wrong match.
        .identity_lanes(crate::bridge::id_lane_width(g, table).is_none());
    let mut nodes = Vec::new();
    let mut names = Vec::new();
    for (i, part) in parts.iter().enumerate() {
        let compiled = bridge.compile_pattern(part)?;
        let name = format!("{prefix}{i}");
        nodes.push(CompileNode::Group {
            name: name.clone(),
            children: compiled.input.nodes,
        });
        names.push(name);
    }
    let fst = CompileInput::new(nodes)
        .deterministic(deterministic)
        .compile_with_direction(Direction::LeftToRight);
    Ok((fst, names))
}

/// Per-part captured `(start, end)` seg-position ranges (`None` = not captured / zero segments).
fn part_ranges(fst: &Fst, names: &[String], result: &FstResult) -> Vec<Option<(usize, usize)>> {
    names
        .iter()
        .map(|name| {
            fst.get_offsets(name, &result.registers)
                .map(|(a, b)| (a as usize, b as usize))
        })
        .collect()
}

// Morph attribution.

#[derive(Clone)]
struct PendingMorphGroup {
    record: MorphRecord,
    children: Vec<MorphRecord>,
    range: (u32, u32),
    slot: usize,
    claims_singleton: bool,
}

fn add_pending_group(
    groups: &mut Vec<PendingMorphGroup>,
    record: MorphRecord,
    range: (u32, u32),
    children: Vec<MorphRecord>,
    claims_singleton: bool,
) -> usize {
    let id = groups.len();
    groups.push(PendingMorphGroup {
        record,
        children,
        range,
        slot: id,
        claims_singleton,
    });
    id
}

fn morph_runs(positions: &[u32]) -> Vec<(u32, u32)> {
    let mut runs = Vec::new();
    let mut start = 0;
    for index in 0..positions.len() {
        if index + 1 == positions.len() || positions[index + 1] != positions[index] + 1 {
            runs.push((positions[start], (index - start + 1) as u32));
            start = index + 1;
        }
    }
    runs
}

fn copied_group_positions(
    out: &[OutNode<'_>],
    layout: &MorphLayout,
    group_index: usize,
    head_source: bool,
) -> Vec<u32> {
    out.iter()
        .enumerate()
        .filter_map(|(position, node)| {
            let source = match (head_source, node.origin) {
                (true, Origin::Head(source)) | (false, Origin::NonHead(source)) => source,
                _ => return None,
            };
            (layout.node_owners.get(source).copied().flatten() == Some(group_index))
                .then_some(position as u32)
        })
        .collect()
}

fn transfer_children(source: &Word, group: &MorphGroup, host_order: u32) -> Vec<MorphRecord> {
    source.morphs[group.children.clone()]
        .iter()
        .cloned()
        .map(|mut child| {
            child.order = host_order;
            child.status = MorphStatus::SubsumedChild;
            child
        })
        .collect()
}

struct SourceMorphs<'a> {
    word: &'a Word,
    layout: &'a MorphLayout,
    head_source: bool,
    first_fallback: bool,
    transfer_descendants: bool,
    occurrence_offset: u16,
    application_offset: u8,
}

fn append_source_groups(
    out: &[OutNode<'_>],
    source: SourceMorphs<'_>,
    new_host: Option<usize>,
    pending: &mut Vec<PendingMorphGroup>,
    output_owners: &mut [Option<usize>],
) {
    let mut marked_allomorphs: HashSet<pg_grammar_model::model::AllomorphId> = HashSet::default();
    for (group_index, group) in source.layout.groups.iter().enumerate() {
        marked_allomorphs.extend(
            source.word.morphs[group.children.clone()]
                .iter()
                .map(|child| child.allomorph),
        );
        let input = &source.word.morphs[group.host];
        let positions = copied_group_positions(out, source.layout, group_index, source.head_source);
        let runs = morph_runs(&positions);
        if !runs.is_empty() {
            let mut primary = 0;
            for index in 1..runs.len() {
                if runs[index].1 > runs[primary].1 {
                    primary = index;
                }
            }
            for (run_index, &(start, len)) in runs.iter().enumerate() {
                let mut record = input.clone();
                record.order = start;
                record.observation_occurrence = record
                    .observation_occurrence
                    .saturating_add(source.occurrence_offset);
                record.application = record.application.saturating_add(source.application_offset);
                record.status = MorphStatus::Real;
                let children = if run_index == primary && source.transfer_descendants {
                    transfer_children(source.word, group, start)
                } else {
                    Vec::new()
                };
                let id =
                    add_pending_group(pending, record, (start, start + len - 1), children, false);
                for position in start..start + len {
                    output_owners[position as usize] = Some(id);
                }
            }
        } else if source.head_source && !marked_allomorphs.contains(&input.allomorph) {
            if let Some(host) = new_host {
                let host_order = pending[host].range.0;
                let mut children = if source.transfer_descendants {
                    transfer_children(source.word, group, host_order)
                } else {
                    Vec::new()
                };
                let mut record = input.clone();
                record.order = host_order;
                record.status = MorphStatus::SubsumedChild;
                children.push(record);
                pending[host].children.extend(children);
            } else if source.first_fallback && !out.is_empty() {
                let mut record = input.clone();
                record.order = 0;
                record.status = MorphStatus::SubsumedFirst;
                let id = add_pending_group(pending, record, (0, 0), Vec::new(), true);
                output_owners[0] = Some(id);
            }
        }
        marked_allomorphs.insert(input.allomorph);
    }
}

/// Replays MarkMorph claims and transfers groups, then serializes range/slot order in postorder.
fn attribute_morphs(
    out: &[OutNode<'_>],
    head: &Word,
    non_head: Option<&Word>,
    affix: Option<(
        pg_grammar_model::model::AllomorphId,
        pg_grammar_model::model::MorphemeId,
        &[u16],
    )>,
) -> Vec<MorphRecord> {
    let head_layout = MorphLayout::decode(&head.morphs, head.shape.len(), &head.extras);
    let non_head_layout =
        non_head.map(|word| MorphLayout::decode(&word.morphs, word.shape.len(), &word.extras));
    let mut pending = Vec::new();
    let mut output_owners = vec![None; out.len()];

    let next_occurrence = if head.trace.is_some_and(TraceHandle::is_observation) {
        head.morphs
            .iter()
            .map(|record| record.observation_occurrence)
            .max()
            .unwrap_or(0)
            .saturating_add(1)
    } else {
        0
    };
    let next_application = MorphRecord::next_application(&head.morphs);
    let affix_positions: Vec<u32> = out
        .iter()
        .enumerate()
        .filter_map(|(position, node)| (node.origin == Origin::Affix).then_some(position as u32))
        .collect();
    let affix_runs = morph_runs(&affix_positions);
    let mut affix_primary = None;
    if let Some((allomorph, morpheme, passed)) = affix {
        let mut primary = 0;
        for index in 1..affix_runs.len() {
            if affix_runs[index].1 > affix_runs[primary].1 {
                primary = index;
            }
        }
        for (run_index, &(start, len)) in affix_runs.iter().enumerate() {
            let id = add_pending_group(
                &mut pending,
                MorphRecord {
                    allomorph,
                    morpheme,
                    order: start,
                    observation_occurrence: next_occurrence,
                    application: next_application,
                    passed_over: Some(passed.into()),
                    status: MorphStatus::Real,
                    runtime_root: None,
                },
                (start, start + len - 1),
                Vec::new(),
                false,
            );
            if run_index == primary {
                affix_primary = Some(id);
            }
            for position in start..start + len {
                output_owners[position as usize] = Some(id);
            }
        }
    }

    append_source_groups(
        out,
        SourceMorphs {
            word: head,
            layout: &head_layout,
            head_source: true,
            first_fallback: affix.is_some() && affix_primary.is_none(),
            transfer_descendants: affix.is_some(),
            occurrence_offset: 0,
            application_offset: 0,
        },
        affix_primary,
        &mut pending,
        &mut output_owners,
    );
    if let (Some(non_head), Some(layout)) = (non_head, non_head_layout.as_ref()) {
        append_source_groups(
            out,
            SourceMorphs {
                word: non_head,
                layout,
                head_source: false,
                first_fallback: false,
                transfer_descendants: false,
                occurrence_offset: next_occurrence,
                application_offset: next_application,
            },
            None,
            &mut pending,
            &mut output_owners,
        );
    }

    // C# ApplyRhs adds the no-new-morph last-node mark after input morph transfers (#500).
    if let Some((allomorph, morpheme, passed)) = affix {
        if affix_runs.is_empty() && !out.is_empty() {
            let order = (out.len() - 1) as u32;
            let id = add_pending_group(
                &mut pending,
                MorphRecord {
                    allomorph,
                    morpheme,
                    order,
                    observation_occurrence: next_occurrence,
                    application: next_application,
                    passed_over: Some(passed.into()),
                    status: MorphStatus::Floating,
                    runtime_root: None,
                },
                (order, order),
                Vec::new(),
                true,
            );
            output_owners[order as usize] = Some(id);
        }
    }

    for (index, group) in pending.iter_mut().enumerate() {
        if group.claims_singleton {
            group.record.status = if output_owners
                .get(group.range.0 as usize)
                .is_some_and(|owner| *owner == Some(index))
            {
                MorphStatus::SubsumedFirst
            } else {
                MorphStatus::Floating
            };
        }
    }
    pending.sort_by(|left, right| {
        left.range
            .0
            .cmp(&right.range.0)
            .then_with(|| right.range.1.cmp(&left.range.1))
            .then_with(|| left.slot.cmp(&right.slot))
    });

    let mut records = Vec::new();
    for group in pending {
        records.extend(group.children);
        records.push(group.record);
    }
    records
}

// RHS execution (synthesis) — shared by affix and compounding.

/// Resolve a `PartRef` to the matched source (segments + node map + captured range + origin tag).
struct PartSource<'a> {
    node_of: &'a [usize],
    shape: &'a Shape,
    range: Option<(usize, usize)>,
    head: bool, // true = Origin::Head, false = Origin::NonHead
    /// The source word's `Extras::deleted_gaps`.
    deleted_gaps: &'a [u32],
}

/// Copies `src`'s captured nodes into `out`, tagging origin; `force_origin` overrides the default Copy/Modify-based choice, which is how `classify_redup` marks a repeated copy as new rather than existing.
fn copy_part(
    g: &Grammar,
    table: TableId,
    out: &mut Vec<OutNode<'_>>,
    src: &PartSource,
    modify: Option<&SimpleContext>,
    force_origin: Option<bool>,
) {
    let Some((s, e)) = src.range else { return };
    let pins = modify.map(|c| ctx_pins(g, table, c)).unwrap_or_default();
    // C# `GetSkippedOptionalNodes`: a run of Optional nodes immediately left of the capture, reaching back to the left anchor, folds into the copy — hence the two-pronged boundary-or-optional predicate.
    let mut positions: Vec<usize> = Vec::with_capacity(e.saturating_sub(s));
    if s < e {
        let first_node = src.node_of[s];
        let skippable =
            |i: usize| src.shape.kind(i) == NodeKind::Boundary || src.shape.flags(i).is_optional();
        // C# CopyFromInput.cs:28-48 and MorphologicalOutputAction.cs:45-58 walk over a deleted node only if it was Optional, so a deleted node left of the capture stops the fold.
        let blocked = src
            .deleted_gaps
            .iter()
            .any(|&gap| (gap as usize) < first_node);
        let mut i = first_node;
        while i > 0 && skippable(i - 1) {
            i -= 1;
        }
        // The walk must stop AT the left anchor for the fold to apply; stopping at any non-optional interior node folds nothing.
        if i == 1 && !blocked {
            positions.extend(1..first_node);
        }
    }
    positions.extend(src.node_of[s..e].iter().copied());
    out.reserve(positions.len());
    for &p in &positions {
        let mut lanes: std::borrow::Cow<'_, [u64]> = fit(g, src.shape.node_lanes(p)).into();
        let kind = src.shape.kind(p);
        let mut char_def = src.shape.char_def(p);
        let mut cd_set = cd_set_of(src.shape, p);
        if kind == NodeKind::Segment {
            for &(f, bits) in &pins {
                lanes.to_mut()[f] = bits; // priority-union: the ctx value wins
            }
            if let Some(ctx) = modify {
                // A modified node must not keep the source's literal char_def, or a modified "p" would still render/match only as "p"; clearing to `NO_CHAR_DEF` plus `ctx_cd_set` cannot under-restrict.
                char_def = NO_CHAR_DEF;
                cd_set = ctx_cd_set(g, table, ctx);
            }
        }
        let interior = p - 1; // anchor at index 0
        let existing_origin = if src.head {
            Origin::Head(interior)
        } else {
            Origin::NonHead(interior)
        };
        let origin = match force_origin {
            Some(true) => existing_origin,
            Some(false) => Origin::Affix,
            None if modify.is_some() => {
                // ModifyFromInput material is "new" (affix) for an affix rule but stays with its source morph for compounding, since compounding callers always pass modify=None.
                Origin::Affix
            }
            None => existing_origin,
        };
        out.push(OutNode {
            kind,
            char_def,
            lanes,
            optional: src.shape.flags(p).is_optional(),
            origin,
            cd_set,
            unresolved_variables: src
                .shape
                .unresolved_variable_features(p)
                .filter(|f| !pins.iter().any(|(pinned, _)| *pinned == *f as usize))
                .collect(),
            generated_full: src
                .shape
                .generated_full_features(p)
                .filter(|f| !pins.iter().any(|(pinned, _)| *pinned == *f as usize))
                .collect(),
        });
    }
}

/// Appends an `InsertSegments` shape's interior nodes to `out`; these always carry a concrete `char_def`, so `cd_set` stays `Unrestricted` and unread.
fn insert_segments(
    g: &Grammar,
    table: TableId,
    out: &mut Vec<OutNode<'_>>,
    seg_shape: &Shape,
    origin: Origin,
) {
    out.reserve(seg_shape.len().saturating_sub(2)); // interior: all but the two anchors
    for (idx, kind, char_def, _flags) in seg_shape.interior() {
        let _ = idx;
        out.push(OutNode {
            kind,
            char_def,
            lanes: cd_lanes(g, table, char_def).into(),
            optional: false,
            origin,
            cd_set: CdSet::Unrestricted,
            unresolved_variables: Vec::new(),
            generated_full: Vec::new(),
        });
    }
}

// Syntactic-FS gating.

/// C# synthesis gate: unify `required` with the word's syn FS, then priority-union `out`; `None` if the unify fails.
fn synth_syn_fs(
    g: &Grammar,
    req: pg_featstruct::FsId,
    out: pg_featstruct::FsId,
    word: &Word,
) -> Option<FeatureStruct> {
    let req_fs = g.fs_interner.get(req);
    if !is_unifiable(req_fs, &word.syn_fs) {
        return None;
    }
    let unified = unify(req_fs, &word.syn_fs)?;
    Some(priority_union(&unified, g.fs_interner.get(out)))
}

/// C# "Exact" analysis mode (`AnalysisSyntacticFeatureMerge.CanUnapply`/`MergeRequired`): the true inverse of `synth_syn_fs`, shared by affix-process and compounding analysis.
#[inline]
pub(crate) fn ana_syn_fs(
    g: &Grammar,
    req: pg_featstruct::FsId,
    out: pg_featstruct::FsId,
    word: &Word,
    mstats: Option<MRuleStatsCtx>,
) -> Option<FeatureStruct> {
    if let Some(ctx) = mstats {
        ana_syn_fs_observed(g, req, out, word, |passed| {
            record_inverse_syn_gate(g, req, out, ctx, passed);
        })
    } else {
        ana_syn_fs_observed(g, req, out, word, |_| {})
    }
}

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
fn ana_syn_gate_observed(
    req: &FeatureStruct,
    out: &FeatureStruct,
    word: &Word,
    observe: impl FnOnce(bool),
) -> bool {
    let passed = pg_featstruct::is_unifiable_with_priority_union(req, out, &word.syn_fs);
    observe(passed);
    passed
}

fn record_inverse_syn_gate(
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

// Keep the no-op specialization free of collector branches after inlining its caller.
#[inline(never)]
fn ana_syn_fs_observed(
    g: &Grammar,
    req: pg_featstruct::FsId,
    out: pg_featstruct::FsId,
    word: &Word,
    observe: impl FnOnce(bool),
) -> Option<FeatureStruct> {
    let req_fs = g.fs_interner.get(req);
    let out_fs = g.fs_interner.get(out);
    if !ana_syn_gate_observed(req_fs, out_fs, word, observe) {
        return None;
    }
    let stem = pg_featstruct::remove_paths(&word.syn_fs, out_fs);
    if req_fs.is_empty() {
        Some(stem)
    } else {
        // Cannot fail after the check-FS gate above passed; fall back to priority_union like C# does.
        Some(unify(&stem, req_fs).unwrap_or_else(|| priority_union(&stem, req_fs)))
    }
}

// MPR-group-aware gating lives on `Grammar` only: a flat overlap check here would invert C#'s AND semantics for 2+ ungrouped `required` members. The compounding prod-restriction gates are the deliberate exception, via `MprSet::compound_match`.

/// C# `HashSet<AllomorphEnvironment>.SetEquals` — environment lists compared as sets (shared by
/// `constraints_equal` and `crate::validity`'s root-allomorph `ConstraintsEqual` port).
pub(crate) fn env_set_equal(
    a: &[pg_grammar_model::model::EnvironmentDef],
    b: &[pg_grammar_model::model::EnvironmentDef],
) -> bool {
    // `SetEquals`: structurally equal duplicates collapse, so compare membership both ways, not counts.
    a.iter().all(|x| b.contains(x)) && b.iter().all(|y| a.contains(y))
}

/// `Allomorph.ConstraintsEqual` as `AffixProcessAllomorph` overrides it: same environments as a
/// set, same required/excluded MPR sets, structurally identical LHS pattern list (order matters),
/// and a value-equal required syntactic FS.
pub fn constraints_equal(g: &Grammar, a: &AffixAllomorphDef, b: &AffixAllomorphDef) -> bool {
    env_set_equal(&a.environments, &b.environments)
        && a.required_mpr == b.required_mpr
        && a.excluded_mpr == b.excluded_mpr
        && a.lhs == b.lhs
        && g.fs_interner.get(a.required_syn_fs) == g.fs_interner.get(b.required_syn_fs)
}

/// `Allomorph.FreeFluctuatesWith`: callers always pass adjacent allomorphs, so C#'s index-range walk collapses to one `constraints_equal` check.
fn free_fluctuates_with(g: &Grammar, cur: &AffixAllomorphDef, next: &AffixAllomorphDef) -> bool {
    constraints_equal(g, cur, next)
}

#[inline]
fn ordinary_invocation(role: RuleInvocationRole) -> bool {
    role == RuleInvocationRole::Ordinary
}

#[inline]
fn final_template_prohibits(
    template_gated: bool,
    word: &Word,
    rule_partial: bool,
    policy: FinalTemplateSynthesisPolicy,
) -> bool {
    template_gated
        && matches!(word.flags.is_last_applied_rule_final, Some(true))
        && (policy.always_enforce || (!word.flags.is_partial() && !rule_partial))
}

// Affix process — synthesis.

/// Resolves `word`'s root allomorph to its stem name; `None` for a missing root, no stem name, or a guessed root (conservative — this synthesis-time gate does not consult the guess's pattern).
fn root_stem_name(g: &Grammar, word: &Word) -> Option<pg_grammar_model::model::StemNameId> {
    let root_id = word.root_allomorph?;
    if root_id == AllomorphId::GUESSED {
        return None;
    }
    let AllomorphOwner::Root(le, idx) = g.allomorph_owners[root_id.0 as usize] else {
        return None;
    };
    g.entries[le.0 as usize].allomorphs[idx as usize].stem_name
}

fn synth_affix<const COLLECT_STATS: bool>(
    g: &Grammar,
    word: &Word,
    rule: &AffixProcessRuleDef,
    mstats: Option<MRuleStatsCtx>,
    policy: FinalTemplateSynthesisPolicy,
    role: RuleInvocationRole,
) -> Vec<Word> {
    let mstats = if COLLECT_STATS { mstats } else { None };
    // Gate order matches C#: template prohibitions, then `RequiredStemName`, then the syn-FS unify; independent gates, so order only picks which `FailureReason` is reported first. Both template checks are guarded on `!is_template_rule`, since a template's own slot rules are never subject to them.

    // PORT-CORRESPONDENCE: both gates carry `!IsTemplateRule && !GetIsCliticRule()` in `SynthesisAffixProcessRule`.
    let clitic = g.affix_rule_is_clitic(rule);
    let template_gated = ordinary_invocation(role) && !clitic;

    // After a *final* template, prohibit a non-partial rule.
    if final_template_prohibits(template_gated, word, rule.is_partial(), policy) {
        record_mrule_none_residual(mstats, word.shape.len() as u64);
        return Vec::new();
    }
    // (b) After a *non-final* template, prohibit a partial rule unless the input is itself partial.
    if template_gated
        && matches!(word.flags.is_last_applied_rule_final, Some(false))
        && !word.flags.is_partial()
        && rule.is_partial()
    {
        record_mrule_none_residual(mstats, word.shape.len() as u64);
        return Vec::new();
    }

    // `requiredStemName` is a reference-equality gate on the WORD's root stem name, not the rule's allomorphs'; `None` on both sides passes.
    if rule.required_stem_name.is_some_and(|sn| {
        !crate::gates::observe(
            mstats.map(|c| c.stats),
            ObjectKind::MorphRule,
            mstats.map_or(0, |c| c.id.0),
            crate::stats::GateFeature::StemName(sn.0, false),
            Some(sn) == root_stem_name(g, word),
        )
    }) {
        record_mrule_none_residual(mstats, word.shape.len() as u64);
        return Vec::new();
    }

    let new_syn = synth_syn_fs(g, rule.required_syn_fs, rule.out_syn_fs, word);
    record_syn_gate(g, mstats, rule.required_syn_fs, new_syn.is_some());
    let Some(new_syn) = new_syn else {
        record_mrule_none_residual(mstats, word.shape.len() as u64);
        return Vec::new();
    };

    // Resolved once per call against the rule's own owning stratum; the `TableId(0)` fallback fires only for a non-grammar-resident fixture.
    let table = crate::cache::owning_table_for_morpheme(g, rule.morpheme).unwrap_or(TableId(0));
    let (segs, node_of) = segs_of(g, table, &word.shape, true);
    let mut output = Vec::new();
    // Indices already applied in this loop, recorded on each output morph before the producing index is added.
    let mut applied: Vec<u16> = Vec::new();
    let mut reached: u32 = 0;
    let recorded = word.current_recorded_allomorph();
    let last = recorded.and_then(|id| rule.allomorphs.iter().position(|a| a.id == id));
    for (i, allo) in rule.allomorphs.iter().enumerate() {
        if last.is_some_and(|last| i > last) {
            break;
        }
        if !pg_fst::work::consume() {
            return Vec::new();
        }
        if mpr_gate_reason(g, &allo.required_mpr, &allo.excluded_mpr, &word.mpr, mstats).is_some() {
            continue;
        }
        // Recompiled per call, deliberately: see `synthesize`'s doc.
        let Ok((fst, names)) = compile_parts(g, table, &allo.lhs, "p", true) else {
            continue;
        };
        let matched = synth_process_allomorph(
            g,
            table,
            word,
            rule.morpheme,
            &rule.obligatory_features,
            (!clitic).then_some(rule.is_partial()),
            true,
            allo,
            &segs,
            &node_of,
            &new_syn,
            &fst,
            &names,
            &applied,
        );
        let is_match = matched.is_some();
        record_mrule_reach(
            mstats,
            i as u32,
            segs.len() as u64,
            u64::from(is_match),
            &mut reached,
        );
        if let Some(w) = matched {
            if recorded.is_none_or(|id| id == allo.id) {
                output.push(w);
            }
            applied.push(i as u16);
            // Disjunctive-allomorph break: stop after the first match unless this allomorph is environment/syn-constrained or free-fluctuates with the next one.
            let next_free_fluctuates = rule
                .allomorphs
                .get(i + 1)
                .is_some_and(|next| free_fluctuates_with(g, allo, next));
            if !next_free_fluctuates
                && allo.environments.is_empty()
                && g.fs_interner.get(allo.required_syn_fs).is_empty()
            {
                break;
            }
        }
    }
    record_mrule_invocation_end(mstats, reached, output.len() as u64, segs.len() as u64);
    output
}

/// `RuleCache`-aware sibling of `synth_affix`: every early return reports its own `FailureReason` at index `-1`, matching C#'s rule-level gates.
#[allow(clippy::too_many_arguments)]
fn synth_affix_cached<const COLLECT_STATS: bool>(
    g: &Grammar,
    word: &Word,
    rule: &AffixProcessRuleDef,
    mrid: MRuleId,
    cache: &crate::cache::RuleCache,
    mstats: Option<MRuleStatsCtx>,
    trace: &dyn TraceSink,
    parent: TraceHandle,
    policy: FinalTemplateSynthesisPolicy,
    role: RuleInvocationRole,
) -> Vec<Word> {
    let mode = trace.mode();
    let mstats = if COLLECT_STATS { mstats } else { None };
    macro_rules! not_applied {
        ($reason:expr) => {{
            if word.collect_partials() {
                crate::partials::record(
                    crate::partials::FailureKind::AffixGate,
                    crate::partials::RejectingObject::Rule(mrid),
                );
            }
            let reason = $reason;
            match mode {
                TraceMode::Tree => {
                    trace.morphological_rule_not_applied(parent, mrid, -1, word, reason);
                }
                TraceMode::Observe(recorder) => {
                    let after_final = match reason {
                        FailureReason::NonPartialRuleProhibitedAfterFinalTemplate => Some(true),
                        FailureReason::NonPartialRuleRequiredAfterNonFinalTemplate => Some(false),
                        _ => None,
                    };
                    if let Some(after_final) = after_final {
                        recorder.record_at(
                            word,
                            Decision::FinalTemplatePolicy {
                                rule: mrid,
                                after_final,
                            },
                        );
                    }
                }
                TraceMode::Off => {}
            }
            record_mrule_none_residual(mstats, word.shape.len() as u64);
            return Vec::new();
        }};
    }
    // Gate order and `!is_template_rule` guards mirror `synth_affix`; order matters only because the first failing gate is the reported reason.

    let clitic = g.affix_rule_is_clitic(rule);
    let template_gated = ordinary_invocation(role) && !clitic;

    // Final-template prohibition.
    if final_template_prohibits(template_gated, word, rule.is_partial(), policy) {
        not_applied!(FailureReason::NonPartialRuleProhibitedAfterFinalTemplate);
    }
    // (b) Non-final-template prohibition.
    if template_gated
        && matches!(word.flags.is_last_applied_rule_final, Some(false))
        && !word.flags.is_partial()
        && rule.is_partial()
    {
        not_applied!(FailureReason::NonPartialRuleRequiredAfterNonFinalTemplate);
    }

    if rule.required_stem_name.is_some_and(|sn| {
        !crate::gates::observe(
            mstats.map(|c| c.stats),
            ObjectKind::MorphRule,
            mstats.map_or(0, |c| c.id.0),
            crate::stats::GateFeature::StemName(sn.0, false),
            Some(sn) == root_stem_name(g, word),
        )
    }) {
        not_applied!(FailureReason::RequiredStemName);
    }

    let new_syn = synth_syn_fs(g, rule.required_syn_fs, rule.out_syn_fs, word);
    record_syn_gate(g, mstats, rule.required_syn_fs, new_syn.is_some());
    let Some(new_syn) = new_syn else {
        not_applied!(FailureReason::RequiredSyntacticFeatureStruct);
    };

    let table = crate::cache::owning_table_for_morpheme(g, rule.morpheme).unwrap_or(TableId(0));
    let (segs, node_of) = segs_of(g, table, &word.shape, true);
    let mut output = Vec::new();
    let mut applied: Vec<u16> = Vec::new();
    let mut reached: u32 = 0;
    let recorded = word.current_recorded_allomorph();
    let last = recorded.and_then(|id| rule.allomorphs.iter().position(|a| a.id == id));
    for (i, allo) in rule.allomorphs.iter().enumerate() {
        if last.is_some_and(|last| i > last) {
            break;
        }
        if !pg_fst::work::consume() {
            return Vec::new();
        }
        if let Some(reason) = mpr_gate_reason_traced(
            g,
            &allo.required_mpr,
            &allo.excluded_mpr,
            word,
            mstats,
            mode,
            MprGateOwner::Allomorph(allo.id),
        ) {
            if word.collect_partials() {
                crate::partials::record(
                    crate::partials::FailureKind::AffixGate,
                    crate::partials::RejectingObject::Allomorph(allo.id),
                );
            }
            if mode.is_tree() {
                let event =
                    trace.morphological_rule_not_applied(parent, mrid, i as i32, word, reason);
                capture_mpr_failure(
                    trace,
                    event,
                    crate::trace::TraceObject::Allomorph(allo.id),
                    &allo.required_mpr,
                    &allo.excluded_mpr,
                    &word.mpr,
                );
            }
            continue;
        }
        let Some((fst, names)) = cache.allomorph(allo.id).synth_lhs.as_deref() else {
            continue;
        };
        let _allo_time = mstats.map(|m| m.time_allomorph(i));
        let matched = synth_process_allomorph(
            g,
            table,
            word,
            rule.morpheme,
            &rule.obligatory_features,
            (!clitic).then_some(rule.is_partial()),
            true,
            allo,
            &segs,
            &node_of,
            &new_syn,
            fst,
            names,
            &applied,
        );
        drop(_allo_time);
        record_mrule_reach(
            mstats,
            i as u32,
            segs.len() as u64,
            u64::from(matched.is_some()),
            &mut reached,
        );
        match matched {
            Some(mut w) => {
                if recorded.is_none_or(|id| id == allo.id) {
                    if mode.is_tree() {
                        w.trace =
                            Some(trace.morphological_rule_applied(parent, mrid, i as i32, &w));
                    }
                    output.push(w);
                } else if mode.is_tree() {
                    trace.morphological_rule_not_applied(
                        parent,
                        mrid,
                        i as i32,
                        word,
                        FailureReason::AllomorphNotApplicable,
                    );
                }
                applied.push(i as u16);
                // Disjunctive-allomorph break — see `synth_affix`'s twin site.
                let next_free_fluctuates = rule
                    .allomorphs
                    .get(i + 1)
                    .is_some_and(|next| free_fluctuates_with(g, allo, next));
                if !next_free_fluctuates
                    && allo.environments.is_empty()
                    && g.fs_interner.get(allo.required_syn_fs).is_empty()
                {
                    if let Some(blocked) = recorded.filter(|_| last.is_some_and(|k| k > i)) {
                        record_synthesis_allomorph_blocked(trace, parent, word, blocked, allo.id);
                    }
                    break;
                }
            }
            None => {
                if mode.is_tree() {
                    trace.morphological_rule_not_applied(
                        parent,
                        mrid,
                        i as i32,
                        word,
                        FailureReason::Pattern,
                    );
                } else if let Some(recorder) = mode.recorder() {
                    crate::observations::record_or_cut(
                        recorder,
                        word,
                        Decision::MorphPatternNoMatch {
                            allomorph: allo.id,
                            table,
                            analysis: false,
                        },
                    );
                }
            }
        }
    }
    record_mrule_invocation_end(mstats, reached, output.len() as u64, segs.len() as u64);
    output
}

/// Name the stop where the disjunctive break skipped the analysed allomorph `blocked` in favour of the earlier `blocker`.
fn record_synthesis_allomorph_blocked(
    trace: &dyn TraceSink,
    parent: TraceHandle,
    word: &Word,
    blocked: AllomorphId,
    blocker: AllomorphId,
) {
    match trace.mode() {
        TraceMode::Tree => {
            let event = trace.failed(parent, word, FailureReason::DisjunctiveAllomorph);
            if trace.captures_failure_context() {
                trace.set_failed_allomorph(event, blocked);
                trace.set_failure_context(
                    event,
                    crate::trace::FailureContext {
                        required: None,
                        actual: None,
                        environment: None,
                        evidence: Some(crate::trace::RejectionEvidence::AllomorphBlocked {
                            blocked,
                            blocker,
                        }),
                    },
                );
            }
        }
        TraceMode::Observe(recorder) => recorder.record_at(
            word,
            Decision::AllomorphBlockedAtSynthesis { blocked, blocker },
        ),
        TraceMode::Off => {}
    }
}

// Realizational affix process — synthesis.

/// C# `IsBlocked`: blocked iff every feature key `real_fs` declares is also present in `syn_fs` (recursing into complex values); no cycle guard needed since this FS model is a tree, never a DAG.
fn realizational_is_blocked(real_fs: &FeatureStruct, syn_fs: &FeatureStruct) -> bool {
    for (feat, rval) in real_fs.entries() {
        let Some(sval) = syn_fs.get(*feat) else {
            return false;
        };
        if let (
            pg_featstruct::FeatureValue::Complex(rfs),
            pg_featstruct::FeatureValue::Complex(sfs),
        ) = (rval, sval)
        {
            if !realizational_is_blocked(rfs, sfs) {
                return false;
            }
        }
    }
    true
}

/// C# `Apply`: cap this rule at one application, then check realizational features, blocking and required syntactic features.
fn synth_realizational<const COLLECT_STATS: bool>(
    g: &Grammar,
    word: &Word,
    rule: &RealizationalRuleDef,
    mstats: Option<MRuleStatsCtx>,
) -> Vec<Word> {
    let mstats = if COLLECT_STATS { mstats } else { None };
    if word.applied_realizational_rules().contains(&rule.morpheme) {
        record_mrule_none_residual(mstats, word.shape.len() as u64);
        return Vec::new();
    }
    let real_fs = g.fs_interner.get(rule.real_fs);
    let realizational_ok = pg_featstruct::subsumes(real_fs, &word.real_fs);
    record_real_subsumption_gate(g, mstats, rule.real_fs, realizational_ok);
    if !realizational_ok {
        record_mrule_none_residual(mstats, word.shape.len() as u64);
        return Vec::new();
    }
    if !real_fs.is_empty() && realizational_is_blocked(real_fs, &word.syn_fs) {
        record_mrule_none_residual(mstats, word.shape.len() as u64);
        return Vec::new();
    }
    let new_syn = synth_syn_fs(g, rule.required_syn_fs, rule.real_fs, word);
    record_syn_gate(g, mstats, rule.required_syn_fs, new_syn.is_some());
    let Some(new_syn) = new_syn else {
        record_mrule_none_residual(mstats, word.shape.len() as u64);
        return Vec::new();
    };

    // Resolved once per call — see `synth_affix`'s twin site.
    let table = crate::cache::owning_table_for_morpheme(g, rule.morpheme).unwrap_or(TableId(0));
    let (segs, node_of) = segs_of(g, table, &word.shape, true);
    let mut output = Vec::new();
    let mut applied: Vec<u16> = Vec::new();
    let mut reached: u32 = 0;
    for (i, allo) in rule.allomorphs.iter().enumerate() {
        if !pg_fst::work::consume() {
            return Vec::new();
        }
        if mpr_gate_reason(g, &allo.required_mpr, &allo.excluded_mpr, &word.mpr, mstats).is_some() {
            continue;
        }
        let Ok((fst, names)) = compile_parts(g, table, &allo.lhs, "p", true) else {
            continue;
        };
        let matched = synth_process_allomorph(
            g,
            table,
            word,
            rule.morpheme,
            &[],
            None,
            false,
            allo,
            &segs,
            &node_of,
            &new_syn,
            &fst,
            &names,
            &applied,
        );
        record_mrule_reach(
            mstats,
            i as u32,
            segs.len() as u64,
            u64::from(matched.is_some()),
            &mut reached,
        );
        if let Some(mut w) = matched {
            w.applied_realizational_rules_mut().push(rule.morpheme);
            output.push(w);
            applied.push(i as u16);
            let next_free_fluctuates = rule
                .allomorphs
                .get(i + 1)
                .is_some_and(|next| free_fluctuates_with(g, allo, next));
            if !next_free_fluctuates
                && allo.environments.is_empty()
                && g.fs_interner.get(allo.required_syn_fs).is_empty()
            {
                break;
            }
        }
    }
    record_mrule_invocation_end(mstats, reached, output.len() as u64, segs.len() as u64);
    output
}

/// `RuleCache`-aware sibling of `synth_realizational`.
#[allow(clippy::too_many_arguments)]
fn synth_realizational_cached<const COLLECT_STATS: bool>(
    g: &Grammar,
    word: &Word,
    rule: &RealizationalRuleDef,
    mrid: MRuleId,
    cache: &crate::cache::RuleCache,
    mstats: Option<MRuleStatsCtx>,
    trace: &dyn TraceSink,
    parent: TraceHandle,
) -> Vec<Word> {
    let mode = trace.mode();
    let mstats = if COLLECT_STATS { mstats } else { None };
    if word.applied_realizational_rules().contains(&rule.morpheme) {
        if mode.is_tree() {
            trace.morphological_rule_not_applied(
                parent,
                mrid,
                -1,
                word,
                FailureReason::MaxApplicationCount,
            );
        }
        if word.collect_partials() {
            crate::partials::record(
                crate::partials::FailureKind::AffixGate,
                crate::partials::RejectingObject::Rule(mrid),
            );
        }
        record_mrule_none_residual(mstats, word.shape.len() as u64);
        return Vec::new();
    }
    let real_fs = g.fs_interner.get(rule.real_fs);
    let realizational_ok = pg_featstruct::subsumes(real_fs, &word.real_fs);
    record_real_subsumption_gate(g, mstats, rule.real_fs, realizational_ok);
    if !realizational_ok {
        if word.collect_partials() {
            crate::partials::record(
                crate::partials::FailureKind::AffixGate,
                crate::partials::RejectingObject::Rule(mrid),
            );
        }
        record_mrule_none_residual(mstats, word.shape.len() as u64);
        return Vec::new();
    }
    if !real_fs.is_empty() && realizational_is_blocked(real_fs, &word.syn_fs) {
        if word.collect_partials() {
            crate::partials::record(
                crate::partials::FailureKind::AffixGate,
                crate::partials::RejectingObject::Rule(mrid),
            );
        }
        record_mrule_none_residual(mstats, word.shape.len() as u64);
        return Vec::new();
    }
    let new_syn = synth_syn_fs(g, rule.required_syn_fs, rule.real_fs, word);
    record_syn_gate(g, mstats, rule.required_syn_fs, new_syn.is_some());
    let Some(new_syn) = new_syn else {
        if mode.is_tree() {
            trace.morphological_rule_not_applied(
                parent,
                mrid,
                -1,
                word,
                FailureReason::RequiredSyntacticFeatureStruct,
            );
        }
        if word.collect_partials() {
            crate::partials::record(
                crate::partials::FailureKind::AffixGate,
                crate::partials::RejectingObject::Rule(mrid),
            );
        }
        record_mrule_none_residual(mstats, word.shape.len() as u64);
        return Vec::new();
    };

    let table = crate::cache::owning_table_for_morpheme(g, rule.morpheme).unwrap_or(TableId(0));
    let (segs, node_of) = segs_of(g, table, &word.shape, true);
    let mut output = Vec::new();
    let mut applied: Vec<u16> = Vec::new();
    let mut reached: u32 = 0;
    for (i, allo) in rule.allomorphs.iter().enumerate() {
        if !pg_fst::work::consume() {
            return Vec::new();
        }
        if let Some(reason) = mpr_gate_reason_traced(
            g,
            &allo.required_mpr,
            &allo.excluded_mpr,
            word,
            mstats,
            mode,
            MprGateOwner::Allomorph(allo.id),
        ) {
            if word.collect_partials() {
                crate::partials::record(
                    crate::partials::FailureKind::AffixGate,
                    crate::partials::RejectingObject::Rule(mrid),
                );
            }
            if mode.is_tree() {
                let event =
                    trace.morphological_rule_not_applied(parent, mrid, i as i32, word, reason);
                capture_mpr_failure(
                    trace,
                    event,
                    crate::trace::TraceObject::Allomorph(allo.id),
                    &allo.required_mpr,
                    &allo.excluded_mpr,
                    &word.mpr,
                );
            }
            continue;
        }
        let Some((fst, names)) = cache.allomorph(allo.id).synth_lhs.as_deref() else {
            continue;
        };
        let _allo_time = mstats.map(|m| m.time_allomorph(i));
        let matched = synth_process_allomorph(
            g,
            table,
            word,
            rule.morpheme,
            &[],
            None,
            false,
            allo,
            &segs,
            &node_of,
            &new_syn,
            fst,
            names,
            &applied,
        );
        drop(_allo_time);
        record_mrule_reach(
            mstats,
            i as u32,
            segs.len() as u64,
            u64::from(matched.is_some()),
            &mut reached,
        );
        match matched {
            Some(mut w) => {
                w.applied_realizational_rules_mut().push(rule.morpheme);
                if mode.is_tree() {
                    w.trace = Some(trace.morphological_rule_applied(parent, mrid, i as i32, &w));
                }
                output.push(w);
                applied.push(i as u16);
                let next_free_fluctuates = rule
                    .allomorphs
                    .get(i + 1)
                    .is_some_and(|next| free_fluctuates_with(g, allo, next));
                if !next_free_fluctuates
                    && allo.environments.is_empty()
                    && g.fs_interner.get(allo.required_syn_fs).is_empty()
                {
                    break;
                }
            }
            None => {
                if mode.is_tree() {
                    trace.morphological_rule_not_applied(
                        parent,
                        mrid,
                        i as i32,
                        word,
                        FailureReason::Pattern,
                    );
                } else if let Some(recorder) = mode.recorder() {
                    crate::observations::record_or_cut(
                        recorder,
                        word,
                        Decision::MorphPatternNoMatch {
                            allomorph: allo.id,
                            table,
                            analysis: false,
                        },
                    );
                }
            }
        }
    }
    record_mrule_invocation_end(mstats, reached, output.len() as u64, segs.len() as u64);
    output
}

/// The `PartRef::Input` index an RHS action references (copy/modify only); equivalent to C#'s grouping by part name since `Input(i)` corresponds to `lhs[i].Name`.
fn redup_part_ref(action: &OutputAction) -> Option<u16> {
    match action {
        OutputAction::Copy(PartRef::Input(i)) | OutputAction::Modify(PartRef::Input(i), _) => {
            Some(*i)
        }
        _ => None,
    }
}

/// RHS indices of each `Input` part copied or modified two or more times.
fn repeated_part_action_groups(rhs: &[OutputAction]) -> HashMap<u16, Vec<usize>> {
    let mut groups: HashMap<u16, Vec<usize>> = HashMap::default();
    for (i, action) in rhs.iter().enumerate() {
        if let Some(part) = redup_part_ref(action) {
            groups.entry(part).or_default().push(i);
        }
    }
    groups.retain(|_, actions| actions.len() > 1);
    groups
}

fn has_repeated_part_action_group(rhs: &[OutputAction]) -> bool {
    rhs.iter().enumerate().any(|(i, action)| {
        let Some(part) = redup_part_ref(action) else {
            return false;
        };
        rhs[..i]
            .iter()
            .any(|previous| redup_part_ref(previous) == Some(part))
    })
}

/// Whether an `Implicit` reduplication gives the engine no way to tell which copy is the base: no single whole-input echo run.
fn redup_copy_is_ambiguous(lhs_len: u16, rhs: &[OutputAction], hint: ReduplicationHint) -> bool {
    if hint != ReduplicationHint::Implicit || !has_repeated_part_action_group(rhs) {
        return false;
    }
    let width = lhs_len as usize;
    let echoes = rhs
        .windows(width.max(1))
        .filter(|window| {
            window
                .iter()
                .enumerate()
                .all(|(part, action)| redup_part_ref(action) == Some(part as u16))
        })
        .count();
    echoes != 1
}

/// For every RHS index inside a reduplication group (an `Input` part referenced 2+ times), reports whether that occurrence is the existing echo or new affix material; indices outside any group are absent, keeping default attribution.
fn classify_redup(
    lhs_len: u16,
    rhs: &[OutputAction],
    hint: ReduplicationHint,
) -> HashMap<usize, bool> {
    let groups = repeated_part_action_groups(rhs);
    let mut redup_parts: Vec<&Vec<usize>> = groups.values().collect();
    if redup_parts.is_empty() {
        return HashMap::default();
    }
    // Deterministic order below only for readability; each group is classified independently, so order cannot change the result.
    redup_parts.sort_by_key(|v| v[0]);

    // `start`: the RHS index where a `lhs_len`-long run echoes every LHS part once in order (the non-reduplicating whole-input repeat); widened to `i64` so C#'s subtractions cannot underflow.
    let mut start: Option<i64> = None;
    match hint {
        ReduplicationHint::Prefix => {
            let mut prefix_part_index: i64 = lhs_len as i64 - 1;
            for i in (0..rhs.len()).rev() {
                let pr = redup_part_ref(&rhs[i]).map(i64::from);
                if pr == Some(prefix_part_index) || pr == Some(lhs_len as i64 - 1) {
                    if pr == Some(0) {
                        start = Some(i as i64);
                        break;
                    }
                    if pr != Some(prefix_part_index) {
                        prefix_part_index = lhs_len as i64 - 1;
                    }
                    prefix_part_index -= 1;
                } else {
                    prefix_part_index = lhs_len as i64 - 1;
                }
            }
        }
        ReduplicationHint::Suffix | ReduplicationHint::Implicit => {
            // Suffix and Implicit share one branch in C# too.
            let mut suffix_part_index: i64 = 0;
            for (i, action) in rhs.iter().enumerate() {
                let pr = redup_part_ref(action).map(i64::from);
                if pr == Some(suffix_part_index) || pr == Some(0) {
                    if pr == Some(lhs_len as i64 - 1) {
                        start = Some(i as i64 - (lhs_len as i64 - 1));
                        break;
                    }
                    if pr != Some(suffix_part_index) {
                        suffix_part_index = 0;
                    }
                    suffix_part_index += 1;
                } else {
                    suffix_part_index = 0;
                }
            }
        }
    }

    // Classify each occurrence of each redup group.
    let mut existing: HashMap<usize, bool> = HashMap::default();
    for part_actions in &redup_parts {
        for (j, &rhs_idx) in part_actions.iter().enumerate() {
            let is_existing = match start {
                None => {
                    j == if hint == ReduplicationHint::Prefix {
                        part_actions.len() - 1
                    } else {
                        0
                    }
                }
                Some(s) => {
                    let idx = rhs_idx as i64;
                    idx >= s && idx < s + lhs_len as i64
                }
            };
            existing.insert(rhs_idx, is_existing);
        }
    }
    existing
}

/// One allomorph's synthesis (LHS match + RHS build), shared by affix-process and realizational paths; the realizational caller passes `obligatory: &[]`, `partial: None` (leave flags as cloned, not "non-partial"), `apply_out_mpr: false`.
#[allow(clippy::too_many_arguments)]
fn synth_process_allomorph(
    g: &Grammar,
    table: TableId,
    word: &Word,
    morpheme: MorphemeId,
    obligatory: &[pg_featstruct::FeatId],
    partial: Option<bool>,
    apply_out_mpr: bool,
    allo: &AffixAllomorphDef,
    segs: &[Segment],
    node_of: &[usize],
    new_syn: &FeatureStruct,
    fst: &Fst,
    names: &[String],
    passed: &[u16],
) -> Option<Word> {
    let result = Transduce::new(fst, segs)
        .anchored(true, true)
        .first_match()?;
    let ranges = part_ranges(fst, names, &result);

    // Empty unless the RHS actually repeats an `Input` part, so a non-reduplicating allomorph pays only for an empty map.
    let redup = classify_redup(allo.lhs.len() as u16, &allo.rhs, allo.redup_hint);

    let mut out: Vec<OutNode<'_>> = Vec::new();
    for (rhs_idx, action) in allo.rhs.iter().enumerate() {
        match action {
            OutputAction::Copy(PartRef::Input(i)) => {
                let src = PartSource {
                    node_of,
                    shape: &word.shape,
                    range: ranges[*i as usize],
                    head: true,
                    deleted_gaps: word.extras.deleted_gaps(),
                };
                copy_part(g, table, &mut out, &src, None, redup.get(&rhs_idx).copied());
            }
            OutputAction::Modify(PartRef::Input(i), ctx) => {
                let src = PartSource {
                    node_of,
                    shape: &word.shape,
                    range: ranges[*i as usize],
                    head: true,
                    deleted_gaps: word.extras.deleted_gaps(),
                };
                copy_part(
                    g,
                    table,
                    &mut out,
                    &src,
                    Some(ctx),
                    redup.get(&rhs_idx).copied(),
                );
            }
            OutputAction::InsertSegments { shape, .. } => {
                insert_segments(g, table, &mut out, &shape.shape, Origin::Affix);
            }
            OutputAction::InsertContext(ctx) => {
                out.push(OutNode {
                    kind: NodeKind::Segment,
                    char_def: NO_CHAR_DEF,
                    lanes: ctx_lanes(g, table, ctx).into(),
                    optional: false,
                    origin: Origin::Affix,
                    cd_set: ctx_cd_set(g, table, ctx),
                    unresolved_variables: Vec::new(),
                    generated_full: Vec::new(),
                });
            }
            // Cross-list part refs never appear on an affix rule (loader invariant).
            OutputAction::Copy(_) | OutputAction::Modify(_, _) => {}
        }
    }

    let morphs = attribute_morphs(&out, word, None, Some((allo.id, morpheme, passed)));
    let mut w = word.clone();
    w.shape = freeze_out(g, &out);
    w.syn_fs = new_syn.clone();
    if apply_out_mpr {
        w.mpr = g.mpr_add_output(&word.mpr, &allo.out_mpr);
    }
    // A copied node that was bare stays outside every morph, as C# keeps its annotation off every morph's range.
    let bare: Vec<u32> = out
        .iter()
        .enumerate()
        .filter(|(_, node)| {
            matches!(node.origin, Origin::Head(old) if word.extras.bare_nodes().contains(&(old as u32)))
        })
        .map(|(index, _)| index as u32)
        .collect();
    w.extras.clear_shape_marks();
    w.extras.set_shape_marks(Vec::new(), bare);
    if w.track_spans() {
        let origins: Vec<Option<u32>> = out
            .iter()
            .map(|node| match node.origin {
                Origin::Head(old) => Some(old as u32),
                _ => None,
            })
            .collect();
        w.extras.span_marks_mut().follow(&origins);
        if redup_copy_is_ambiguous(allo.lhs.len() as u16, &allo.rhs, allo.redup_hint) {
            let latest = morphs
                .iter()
                .filter(|r| r.allomorph == allo.id)
                .map(|r| r.observation_occurrence)
                .max();
            if let Some(occurrence) = latest {
                let marks = w.extras.span_marks_mut();
                if !marks.ambiguous_copy.contains(&(allo.id, occurrence)) {
                    marks.ambiguous_copy.push((allo.id, occurrence));
                }
            }
        }
        // A singleton claim is a position, not a span, so the morph is remembered by identity.
        for record in morphs
            .iter()
            .filter(|r| r.status == MorphStatus::SubsumedFirst)
        {
            let key = (record.allomorph, record.observation_occurrence);
            let marks = w.extras.span_marks_mut();
            if !marks.positional.contains(&key) {
                marks.positional.push(key);
            }
        }
    }
    w.morphs = morphs;
    w.obligatory.extend_from_slice(obligatory);
    if let Some(is_partial_rule) = partial {
        if !is_partial_rule {
            w.flags.is_last_applied_rule_final = None;
        } else {
            w.flags.set_is_partial(true);
        }
    }
    Some(w)
}

// Affix process — analysis.

/// The analysis LHS built from RHS actions, plus capture bookkeeping. `pub(crate)` so
/// `crate::cache::RuleCache` can store the compiled `(Fst, AnalysisLhs)` pair per allomorph/subrule.
pub(crate) struct AnalysisLhs {
    nodes: Vec<CompileNode>,
    /// part name → number of capture groups generated for it.
    captured: HashMap<String, usize>,
    /// part name -> (capture-group index, ctx) for a `ModifyFromInput`, underspecified on `GenerateShape`.
    modify: HashMap<String, (usize, SimpleContext)>,
    /// Runs of adjacent plain copies folded into one capture group, keyed by their first part's name; see `merge_captures`.
    merged: HashMap<String, MergedRun>,
}

/// Consecutive input parts captured by one group: `generate_shape` emits the group's nodes where the first part would go and nothing for the others.
pub(crate) struct MergedRun {
    group: String,
    parts: Vec<String>,
}

/// The material an affix inserts, as the analysis LHS requires it, with its position among the copied parts.
pub(crate) struct InsertedMaterial {
    /// One constraint's lanes per inserted segment, in right-hand-side order.
    pub(crate) sequence: Vec<Vec<u64>>,
    /// How many of them come before the first copied part, and how many after the last.
    pub(crate) pre: usize,
    pub(crate) post: usize,
    /// Some insertion lies between copied parts, or there is no copied part at all.
    pub(crate) infix: bool,
}

impl AnalysisLhs {
    /// The inserted segments' constraints: the only top-level constraints, since copied and modified parts are capture groups.
    pub(crate) fn inserted_material(&self) -> InsertedMaterial {
        let is_part = |n: &CompileNode| !matches!(n, CompileNode::Constraint(_));
        let first = self.nodes.iter().position(is_part);
        let last = self.nodes.iter().rposition(is_part);
        let mut material = InsertedMaterial {
            sequence: Vec::new(),
            pre: 0,
            post: 0,
            infix: false,
        };
        for (i, node) in self.nodes.iter().enumerate() {
            let CompileNode::Constraint(lanes) = node else {
                continue;
            };
            material.sequence.push(lanes.clone());
            match (first, last) {
                (Some(f), _) if i < f => material.pre += 1,
                (_, Some(l)) if i > l => material.post += 1,
                _ => material.infix = true,
            }
        }
        material
    }
}

/// The analysis LHS of one affix allomorph without compiling its FST (the required-slot look-ahead reads only the inserted constraints).
pub(crate) fn build_analysis_lhs_for(
    g: &Grammar,
    table: TableId,
    allo: &AffixAllomorphDef,
) -> Result<AnalysisLhs, BridgeError> {
    let parts: Vec<(String, &Pattern)> = allo
        .lhs
        .iter()
        .enumerate()
        .map(|(i, p)| (format!("p{i}"), p))
        .collect();
    build_analysis_lhs(g, table, &parts, &allo.rhs, false)
}

/// Strips boundary char-defs from a pattern (C# `DeepCloneExceptBoundaries`); a quantifier whose children all vanish is dropped too.
fn strip_boundaries(g: &Grammar, table: TableId, part: &Pattern) -> Pattern {
    fn is_boundary(g: &Grammar, table: TableId, cd: CharDefId) -> bool {
        let t = &g.char_tables[table.0 as usize];
        (cd.0 as usize) < t.len()
            && t.get(cd).kind() == pg_grammar_model::chardef::CharDefKind::Boundary
    }
    fn strip(g: &Grammar, table: TableId, nodes: &[PatternNode]) -> Vec<PatternNode> {
        let mut out = Vec::new();
        for n in nodes {
            match n {
                PatternNode::CharDef(cd) if is_boundary(g, table, *cd) => {}
                PatternNode::Quantifier { min, max, children } => {
                    let kids = strip(g, table, children);
                    if !kids.is_empty() {
                        out.push(PatternNode::Quantifier {
                            min: *min,
                            max: *max,
                            children: kids,
                        });
                    }
                }
                other => out.push(other.clone()),
            }
        }
        out
    }
    Pattern {
        nodes: strip(g, table, &part.nodes),
    }
}

/// Applies ctx pins recursively to every `Constraint` node, so the analysis-side `ModifyFromInput` matches the modified surface.
fn apply_ctx_to_nodes(nodes: &mut [CompileNode], pins: &[(usize, u64)]) {
    for n in nodes {
        match n {
            CompileNode::Constraint(lanes) => {
                for &(f, bits) in pins {
                    if f < lanes.len() {
                        lanes[f] = bits;
                    }
                }
            }
            CompileNode::Group { children, .. } | CompileNode::UnnamedGroup { children } => {
                apply_ctx_to_nodes(children, pins)
            }
            CompileNode::Quantifier { children, .. } => apply_ctx_to_nodes(children, pins),
            CompileNode::Alternation(alts) => {
                for alt in alts {
                    apply_ctx_to_nodes(alt, pins);
                }
            }
        }
    }
}

fn build_analysis_lhs(
    g: &Grammar,
    table: TableId,
    lhs_parts: &[(String, &Pattern)],
    rhs: &[OutputAction],
    merge_adjacent_copies: bool,
) -> Result<AnalysisLhs, BridgeError> {
    // Same `StrRep` identity lane as `compile_parts`; inputs come from `segs_of` either way.
    let bridge = PatternBridge::new(g)
        .with_table(table)
        .deterministic(false)
        .id_lane(true);
    let id_width = crate::bridge::id_lane_width(g, table);
    // Featureless only: C# gives a segment a `StrRep` only when it has no features, and a featured node lacking one unifies with any literal.
    let wide_strrep = id_width
        .is_none()
        .then(|| StrRepMatcher::new(g, &g.char_tables[table.0 as usize]))
        .flatten();
    let lookup: HashMap<&str, &Pattern> = lhs_parts.iter().map(|(n, p)| (n.as_str(), *p)).collect();
    let mut lhs = AnalysisLhs {
        nodes: Vec::new(),
        captured: HashMap::default(),
        modify: HashMap::default(),
        merged: HashMap::default(),
    };
    let runs = if merge_adjacent_copies {
        merge_captures::runs(g, table, lhs_parts, rhs)
    } else {
        Vec::new()
    };
    let mut action_index = 0;
    while action_index < rhs.len() {
        let action = &rhs[action_index];
        if let Some(run) = runs.iter().find(|r| r.start == action_index) {
            let mut children = Vec::new();
            let mut parts = Vec::new();
            for action in &rhs[run.start..run.start + run.len] {
                let OutputAction::Copy(pr) = action else {
                    unreachable!("a merged run holds only plain copies")
                };
                let name = part_name(pr);
                let part = strip_boundaries(g, table, lookup[name.as_str()]);
                children.extend(bridge.compile_pattern(&part)?.input.nodes);
                parts.push(name);
            }
            let group = group_name(&parts[0], 0);
            lhs.nodes.push(CompileNode::Group {
                name: group.clone(),
                children,
            });
            lhs.captured.insert(parts[0].clone(), 1);
            lhs.merged
                .insert(parts[0].clone(), MergedRun { group, parts });
            action_index += run.len;
            continue;
        }
        action_index += 1;
        match action {
            OutputAction::Copy(pr) => {
                let name = part_name(pr);
                let part = strip_boundaries(g, table, lookup[name.as_str()]);
                let children = bridge.compile_pattern(&part)?.input.nodes;
                let count = *lhs.captured.get(&name).unwrap_or(&0);
                lhs.nodes.push(CompileNode::Group {
                    name: group_name(&name, count),
                    children,
                });
                lhs.captured.insert(name, count + 1);
            }
            OutputAction::Modify(pr, ctx) => {
                let name = part_name(pr);
                let part = strip_boundaries(g, table, lookup[name.as_str()]);
                let mut children = bridge.compile_pattern(&part)?.input.nodes;
                let pins: Vec<(usize, u64)> = ctx_pins(g, table, ctx)
                    .into_iter()
                    .map(|(f, b)| (f, to_fst_lane(g, f, b)))
                    .collect();
                apply_ctx_to_nodes(&mut children, &pins);
                let count = *lhs.captured.get(&name).unwrap_or(&0);
                lhs.nodes.push(CompileNode::Group {
                    name: group_name(&name, count),
                    children,
                });
                lhs.modify.insert(name.clone(), (count, ctx.clone()));
                lhs.captured.insert(name, count + 1);
            }
            OutputAction::InsertSegments {
                table: shape_table,
                shape,
            } => {
                // Identity bits index the inserted shape's own table, so they constrain only when it is the matched one.
                let wide_strrep = wide_strrep.filter(|_| *shape_table == table);
                for (_, kind, char_def, _) in shape.shape.interior() {
                    if kind == NodeKind::Segment {
                        let mut lanes = to_fst(g, &cd_lanes(g, table, char_def));
                        if char_def != NO_CHAR_DEF
                            && StrRepMatcher::new(g, &g.char_tables[table.0 as usize]).is_some()
                        {
                            if let Some(w) = id_width {
                                crate::bridge::push_id_lane(&mut lanes, w, 1u64 << char_def);
                            } else if let Some(strrep) = wide_strrep {
                                strrep.constrain(&mut lanes, char_def);
                            }
                        }
                        lhs.nodes.push(CompileNode::Constraint(lanes));
                    }
                }
            }
            OutputAction::InsertContext(ctx) => {
                // Known residual: this is an FST match constraint, not an output node, so there is no shape for a `cd_set`; the id lane below closes it for narrow tables, but wider tables still over-match on lane-union alone.
                let mut lanes = to_fst(g, &ctx_lanes(g, table, ctx));
                if let Some(w) = id_width {
                    if let NaturalClassKind::Segments(segs) =
                        &g.natural_classes[ctx.nat_class.0 as usize].kind
                    {
                        let bits = segs.iter().fold(0u64, |acc, cd| acc | (1u64 << cd.0));
                        crate::bridge::push_id_lane(&mut lanes, w, bits);
                    }
                }
                lhs.nodes.push(CompileNode::Constraint(lanes));
            }
        }
    }
    Ok(lhs)
}

fn to_fst_lane(g: &Grammar, f: usize, bits: u64) -> u64 {
    if bits == full_mask(g, f) {
        u64::MAX
    } else {
        bits
    }
}

fn part_name(pr: &PartRef) -> String {
    match pr {
        PartRef::Input(i) => format!("p{i}"),
        PartRef::Head(i) => format!("h{i}"),
        PartRef::NonHead(i) => format!("n{i}"),
    }
}

fn group_name(part: &str, idx: usize) -> String {
    format!("{part}_{idx}")
}

/// The name of input part `idx` (`p0`, `p1`, ...): the first 16 are static strings, so naming a part allocates nothing.
fn input_part_name(prefix: char, idx: usize) -> std::borrow::Cow<'static, str> {
    const P: [&str; 16] = [
        "p0", "p1", "p2", "p3", "p4", "p5", "p6", "p7", "p8", "p9", "p10", "p11", "p12", "p13",
        "p14", "p15",
    ];
    match (prefix, P.get(idx)) {
        ('p', Some(name)) => std::borrow::Cow::Borrowed(name),
        _ => std::borrow::Cow::Owned(format!("{prefix}{idx}")),
    }
}

/// `group_name` written into `buf`, so a loop over capture indexes keeps one string.
fn group_name_into<'a>(buf: &'a mut String, part: &str, idx: usize) -> &'a str {
    use std::fmt::Write;
    buf.clear();
    let _ = write!(buf, "{part}_{idx}");
    buf
}

/// A lane row of width `W`: `lanes` itself when it already has that width (the usual case), else a fitted copy.
fn fit_cow<'a>(g: &Grammar, lanes: &'a [u64]) -> std::borrow::Cow<'a, [u64]> {
    if lanes.len() == feat_width(g) {
        std::borrow::Cow::Borrowed(lanes)
    } else {
        std::borrow::Cow::Owned(fit(g, lanes))
    }
}

/// `GenerateShape`: re-emits captured original LHS parts as output nodes, dropping inserted material; modify parts get their changed features underspecified.
#[allow(clippy::too_many_arguments)]
fn generate_shape<'a, N: AsRef<str>>(
    g: &Grammar,
    table: TableId,
    lhs_parts: &[(N, &Pattern)],
    lhs: &AnalysisLhs,
    fst: &Fst,
    result: &FstResult,
    node_of: &[usize],
    shape: &'a Shape,
) -> Vec<OutNode<'a>> {
    let mut out = Vec::new();
    let mut group = String::new();
    for (name, part) in lhs_parts {
        let name = name.as_ref();
        if lhs
            .merged
            .values()
            .any(|r| r.parts[1..].iter().any(|p| p == name))
        {
            continue; // emitted with the first part of its run
        }
        if let Some(run) = lhs.merged.get(name) {
            if let Some((s, e)) = fst.get_offsets(&run.group, &result.registers) {
                for &p in &node_of[s as usize..e as usize] {
                    out.push(OutNode {
                        kind: shape.kind(p),
                        char_def: shape.char_def(p),
                        lanes: fit_cow(g, shape.node_lanes(p)),
                        optional: shape.flags(p).is_optional(),
                        origin: Origin::Head(p - 1),
                        cd_set: cd_set_of(shape, p),
                        unresolved_variables: shape.unresolved_variable_features(p).collect(),
                        generated_full: shape.generated_full_features(p).collect(),
                    });
                }
            } else {
                for part in run
                    .parts
                    .iter()
                    .filter_map(|n| lhs_parts.iter().find(|(m, _)| m.as_ref() == n.as_str()))
                {
                    untruncate(g, table, &mut out, part.1);
                }
            }
            continue;
        }
        let Some(&count) = lhs.captured.get(name) else {
            // Not captured: untruncate the part, materializing its segment constraints as optional beyond a quantifier's min.
            untruncate(g, table, &mut out, part);
            continue;
        };
        // ModifyFromInput: the underspecify set = the features the ctx pinned.
        let modify_pins: Option<Vec<usize>> = lhs.modify.get(name).map(|(_, ctx)| {
            ctx_pins(g, table, ctx)
                .into_iter()
                .map(|(f, _)| f)
                .collect()
        });
        let mut emitted = false;
        for idx in 0..count {
            if let Some((s, e)) =
                fst.get_offsets(group_name_into(&mut group, name, idx), &result.registers)
            {
                for &p in &node_of[s as usize..e as usize] {
                    let mut lanes = fit_cow(g, shape.node_lanes(p));
                    let mut char_def = shape.char_def(p);
                    if shape.kind(p) == NodeKind::Segment {
                        if let Some(feats) = &modify_pins {
                            for &f in feats {
                                lanes.to_mut()[f] = full_mask(g, f); // underspecify (undo the change)
                            }
                            // The analysis-side counterpart of `copy_part`'s modify handling: clearing char_def makes lookup fall back to lane unification, since a pre-modification lexical root can't be found while this node still claims to be the post-modification one. Divergence 128 (partial-feature grammars): in a featureless grammar this recovers every root the lanes admit, where hc.dll keeps the node's own StrRep united with the class's.
                            char_def = NO_CHAR_DEF;
                        }
                    }
                    out.push(OutNode {
                        kind: shape.kind(p),
                        char_def,
                        lanes,
                        optional: shape.flags(p).is_optional(),
                        origin: Origin::Head(p - 1),
                        cd_set: cd_set_of(shape, p),
                        unresolved_variables: shape
                            .unresolved_variable_features(p)
                            .filter(|f| {
                                !modify_pins
                                    .as_ref()
                                    .is_some_and(|pins| pins.contains(&(*f as usize)))
                            })
                            .collect(),
                        generated_full: shape
                            .generated_full_features(p)
                            .filter(|f| {
                                !modify_pins
                                    .as_ref()
                                    .is_some_and(|pins| pins.contains(&(*f as usize)))
                            })
                            .collect(),
                    });
                }
                emitted = true;
                break;
            }
        }
        if !emitted {
            untruncate(g, table, &mut out, part);
        }
    }
    out
}

/// Materializes a part's constraints as output nodes (C# `Untruncate`); an **unbounded** quantifier emits NOTHING (infinity is encoded as -1), never a fabricated `max(min, 1)` phantom wildcard.
fn untruncate(g: &Grammar, table: TableId, out: &mut Vec<OutNode<'_>>, part: &Pattern) {
    fn emit(
        g: &Grammar,
        table: TableId,
        out: &mut Vec<OutNode<'_>>,
        nodes: &[PatternNode],
        optional: bool,
    ) {
        for n in nodes {
            if !pg_fst::work::consume() {
                return;
            }
            match n {
                PatternNode::Context(sc) => out.push(OutNode {
                    kind: NodeKind::Segment,
                    char_def: NO_CHAR_DEF,
                    lanes: ctx_lanes(g, table, sc).into(),
                    optional,
                    origin: Origin::Affix,
                    cd_set: ctx_cd_set(g, table, sc),
                    unresolved_variables: Vec::new(),
                    generated_full: Vec::new(),
                }),
                PatternNode::CharDef(cd) => {
                    let t = &g.char_tables[table.0 as usize];
                    if (cd.0 as usize) < t.len()
                        && t.get(*cd).kind() == pg_grammar_model::chardef::CharDefKind::Segment
                    {
                        out.push(OutNode {
                            kind: NodeKind::Segment,
                            char_def: cd.0,
                            lanes: cd_lanes(g, table, cd.0).into(),
                            optional,
                            origin: Origin::Affix,
                            cd_set: CdSet::Unrestricted,
                            unresolved_variables: Vec::new(),
                            generated_full: Vec::new(),
                        });
                    }
                }
                PatternNode::Quantifier { min, max, children } => {
                    // An unbounded quantifier emits nothing — see this function's doc.
                    if let Some(max) = max {
                        for r in 0..*max {
                            if !pg_fst::work::consume() {
                                return;
                            }
                            emit(g, table, out, children, optional || r >= *min);
                        }
                    }
                }
                PatternNode::Segments { .. } | PatternNode::Anchor(_) => {}
            }
        }
    }
    emit(g, table, out, &part.nodes, false);
}

/// Build the analysis LHS and its compiled FST for one affix allomorph — C#'s
/// `AnalysisMorphologicalTransform` applied to `allo.rhs`. A pure function of grammar-static data,
/// so `crate::cache::RuleCache::build` calls it once per allomorph; the uncached `ana_affix` calls
/// it per application for standalone fixtures that have no grammar-resident index.
pub(crate) fn build_ana_affix_lhs(
    g: &Grammar,
    table: TableId,
    allo: &AffixAllomorphDef,
) -> Result<(Fst, AnalysisLhs), BridgeError> {
    let parts: Vec<(String, &Pattern)> = allo
        .lhs
        .iter()
        .enumerate()
        .map(|(i, p)| (format!("p{i}"), p))
        .collect();
    let lhs = build_analysis_lhs(g, table, &parts, &allo.rhs, true)?;
    let fst = CompileInput::new(lhs.nodes.clone())
        .deterministic(false)
        .compile_with_direction(Direction::LeftToRight);
    Ok((fst, lhs))
}

fn ana_affix<const COLLECT_STATS: bool>(
    g: &Grammar,
    word: &Word,
    rule: &AffixProcessRuleDef,
    mstats: Option<MRuleStatsCtx>,
    prune_disagreeing_copies: bool,
) -> Vec<Word> {
    let mstats = if COLLECT_STATS { mstats } else { None };
    let new_syn = ana_syn_fs(g, rule.required_syn_fs, rule.out_syn_fs, word, mstats);
    let Some(new_syn) = new_syn else {
        record_mrule_none_residual(mstats, word.shape.len() as u64);
        return Vec::new();
    };
    // Resolved once per call — see `synth_affix`'s twin site.
    let table = crate::cache::owning_table_for_morpheme(g, rule.morpheme).unwrap_or(TableId(0));
    let (segs, node_of) = segs_of(g, table, &word.shape, false);
    record_analysis_segs_of(mstats);
    let mut output = Vec::new();
    let mut reached: u32 = 0;
    for (i, allo) in rule.allomorphs.iter().enumerate() {
        if !pg_fst::work::consume() {
            return Vec::new();
        }
        let Ok((fst, lhs)) = build_ana_affix_lhs(g, table, allo) else {
            continue;
        };
        let before = output.len();
        output.extend(ana_affix_allomorph(
            g,
            table,
            word,
            allo,
            &lhs,
            &fst,
            &segs,
            &node_of,
            &new_syn,
            prune_disagreeing_copies,
            None,
        ));
        let n = (output.len() - before) as u64;
        record_analysis_reach(mstats, i as u32, segs.len() as u64, n, &mut reached);
    }
    record_mrule_invocation_end(mstats, reached, output.len() as u64, segs.len() as u64);
    output
}

/// `crate::cache::RuleCache`-aware sibling of `ana_affix`.
#[allow(clippy::too_many_arguments)]
fn ana_affix_cached<const COLLECT_STATS: bool>(
    g: &Grammar,
    mrid: MRuleId,
    word: &Word,
    rule: &AffixProcessRuleDef,
    cache: &crate::cache::RuleCache,
    mstats: Option<MRuleStatsCtx>,
    prune_disagreeing_copies: bool,
    recorder: Option<&dyn Recorder>,
    graph: Option<&ShapeGraph>,
) -> Vec<Word> {
    let mstats = if COLLECT_STATS { mstats } else { None };
    let new_syn = ana_syn_fs(g, rule.required_syn_fs, rule.out_syn_fs, word, mstats);
    let Some(new_syn) = new_syn else {
        record_mrule_none_residual(mstats, word.shape.len() as u64);
        return Vec::new();
    };
    let observed = recorder.is_some() || mstats.is_some();
    let run = match consult(graph, mrid, prune_disagreeing_copies, &word.shape, observed) {
        Consult::Replay(row) => {
            return row.words(word, |w, allomorph| {
                w.syn_fs = new_syn.clone();
                w.analysis_allomorph = allomorph;
            });
        }
        Consult::Stopped => {
            record_interrupted_mrule_attempt(mstats, 0);
            return Vec::new();
        }
        Consult::Run(run) => run,
    };
    let table = crate::cache::owning_table_for_morpheme(g, rule.morpheme).unwrap_or(TableId(0));
    let (segs, node_of) = segs_of(g, table, &word.shape, false);
    record_analysis_segs_of(mstats);
    let mut output = Vec::new();
    let mut reached: u32 = 0;
    for (i, allo) in rule.allomorphs.iter().enumerate() {
        if !pg_fst::work::consume() {
            record_interrupted_mrule_attempt(mstats, reached);
            return Vec::new();
        }
        let Some((fst, lhs)) = cache.allomorph(allo.id).ana_lhs.as_deref() else {
            continue;
        };
        if cache.edge_prefilter() && lhs.edge_rejects(&segs) {
            record_mrule_reach(mstats, i as u32, 0, 0, &mut reached);
            if let Some(recorder) = recorder {
                recorder.record_at(
                    word,
                    Decision::MorphPatternNoMatch {
                        allomorph: allo.id,
                        table,
                        analysis: true,
                    },
                );
            }
            continue;
        }
        let before = output.len();
        // Tier-1: this allomorph's own self time, keyed apart from the rule's `ALLOMORPH_NONE` row (+1 matches `record_mrule_reach`'s convention).
        let _allo_time = mstats.map(|m| m.time_allomorph(i));
        output.extend(ana_affix_allomorph(
            g,
            table,
            word,
            allo,
            lhs,
            fst,
            &segs,
            &node_of,
            &new_syn,
            prune_disagreeing_copies,
            recorder,
        ));
        drop(_allo_time);
        let n = (output.len() - before) as u64;
        record_analysis_reach(mstats, i as u32, segs.len() as u64, n, &mut reached);
    }
    record_mrule_invocation_end(mstats, reached, output.len() as u64, segs.len() as u64);
    run.finish(&mut output);
    output
}

/// Can two segment nodes stand for the same character? A concrete node is one character definition; a class-derived node is the set it was born with, or any character when unrestricted. Mirrors `StrRep` unification, which is a non-empty intersection of spelling sets.
fn identities_may_agree(left: EffectiveCdSet<'_>, right: EffectiveCdSet<'_>) -> bool {
    match (left, right) {
        (EffectiveCdSet::Singleton(id), other) | (other, EffectiveCdSet::Singleton(id)) => {
            other.contains(id)
        }
        (EffectiveCdSet::Unrestricted, _) | (_, EffectiveCdSet::Unrestricted) => true,
        (EffectiveCdSet::Members(a), EffectiveCdSet::Members(b)) => a.intersect(b).count() > 0,
    }
}

/// True when two copies of an unmodified part differ in length or fail to unify; unsure cases keep the match. `compare_characters` is true only for a grammar with no phonological features: C# then keeps the segment spelling (`StrRep`) on every segment node, so `FeatureStruct.IsUnifiable` in `CanAlign` compares characters, while with features only feature lanes are compared. C# decides per segment (HCLoader.cs:2723-2742 gives `StrRep` to featureless phonemes even when features are declared) and PanGloss per grammar, so a mixed grammar is not pruned on spelling: wasted work only, never a lost parse.
fn copy_agreement_refuses_match(
    compare_characters: bool,
    shape: &Shape,
    node_of: &[usize],
    fst: &Fst,
    result: &FstResult,
    rhs: &[OutputAction],
    repeated_parts: &HashMap<u16, Vec<usize>>,
) -> bool {
    for (&part, occurrences) in repeated_parts {
        // A modified copy can legitimately differ, so its part is undecidable.
        if occurrences.iter().any(|&rhs_idx| {
            !matches!(&rhs[rhs_idx], OutputAction::Copy(PartRef::Input(index)) if *index == part)
        }) {
            continue;
        }

        let name = format!("p{part}");
        let mut copies: Vec<Vec<usize>> = Vec::with_capacity(occurrences.len());
        let mut undecidable = false;
        let mut ranges: Vec<Option<(usize, usize)>> = Vec::with_capacity(occurrences.len());
        for capture_idx in 0..occurrences.len() {
            match copy_node_range(fst, &name, capture_idx, result, shape, node_of) {
                Ok(range) => ranges.push(range),
                Err(()) => {
                    undecidable = true;
                    break;
                }
            }
        }
        if !undecidable {
            // An empty group the matcher left unplaced sits against its neighbour in the output; the same is true of no optional node in the word, where nothing can be absorbed.
            for k in 0..ranges.len() {
                if ranges[k].is_some() {
                    continue;
                }
                let after_previous = k > 0 && occurrences[k - 1] + 1 == occurrences[k];
                let before_next = k + 1 < ranges.len() && occurrences[k] + 1 == occurrences[k + 1];
                ranges[k] = match (after_previous, before_next) {
                    (true, _) if ranges[k - 1].is_some() => ranges[k - 1].map(|(_, hi)| (hi, hi)),
                    (_, true) if ranges[k + 1].is_some() => ranges[k + 1].map(|(lo, _)| (lo, lo)),
                    _ if (0..shape.len()).all(|n| !shape.flags(n).is_optional()) => Some((0, 0)),
                    _ => {
                        undecidable = true;
                        break;
                    }
                };
            }
        }
        if !undecidable {
            for range in ranges.iter().flatten() {
                match copy_with_boundary_optionals(shape, *range) {
                    Some(nodes) => copies.push(nodes),
                    None => {
                        undecidable = true;
                        break;
                    }
                }
            }
        }
        if undecidable {
            continue;
        }

        // C# skips optional nodes at a group's edge, so a copy made only of optional nodes can be an empty capture there, and an empty capture keeps the match (`GroupCapture.Success` is false). Such a part is never refused here.
        if copies
            .iter()
            .any(|nodes| !nodes.is_empty() && nodes.iter().all(|&n| shape.flags(n).is_optional()))
        {
            continue;
        }

        let agree = |a: usize, b: usize| {
            flat_unifiable(shape.node_lanes(a), shape.node_lanes(b))
                && (!compare_characters
                    || identities_may_agree(shape.node_cd_set(a), shape.node_cd_set(b)))
        };
        for left in 0..copies.len() {
            for right in (left + 1)..copies.len() {
                if !copies_can_align(shape, &copies[left], &copies[right], &agree) {
                    return true;
                }
            }
        }
    }
    false
}

/// The shape nodes a capture covers, as the half-open node interval `[lo, hi)`; an empty capture is the empty interval at its position. `Ok(None)` is an empty capture the matcher left no position for; `Err` is a capture that cannot be read.
fn copy_node_range(
    fst: &Fst,
    name: &str,
    capture_idx: usize,
    result: &FstResult,
    shape: &Shape,
    node_of: &[usize],
) -> Result<Option<(usize, usize)>, ()> {
    let group = group_name(name, capture_idx);
    if let Some((start, end)) = fst.get_offsets(&group, &result.registers) {
        if start < 0 || end < 0 || end as usize > node_of.len() || start >= end {
            return Err(());
        }
        let first = node_of[start as usize];
        let last = node_of[end as usize - 1];
        if last >= shape.len() {
            return Err(());
        }
        return Ok(Some((first, last + 1)));
    }
    // An empty capture: both register halves hold the same offset when the group was entered.
    let Some(at) = fst.empty_capture_offset(&group, &result.registers) else {
        return Ok(None);
    };
    if at < 0 || at as usize > node_of.len() {
        return Err(());
    }
    let at = at as usize;
    let node = if at == node_of.len() {
        node_of.last().map_or(shape.len(), |&n| n + 1)
    } else {
        node_of[at]
    };
    Ok(Some((node, node)))
}

/// A copy as the segment nodes C# `TryGetSegmentCopies` would see under any partition of the optional nodes next to its boundaries: the nodes of `[lo, hi)` plus the unbroken runs of optional nodes just before `lo` and just after `hi`, since the capture enumeration may have given those to the neighbouring copy (divergence 049). `None` when an optional node that is not a segment lies in that span, which C# never reports as disagreeing.
fn copy_with_boundary_optionals(shape: &Shape, (lo, hi): (usize, usize)) -> Option<Vec<usize>> {
    let mut start = lo;
    while start > 1 && shape.flags(start - 1).is_optional() {
        start -= 1;
    }
    let mut end = hi;
    while end + 1 < shape.len() && shape.flags(end).is_optional() {
        end += 1;
    }
    let mut nodes = Vec::with_capacity(end - start);
    for node in start..end {
        if shape.kind(node) == NodeKind::Segment {
            nodes.push(node);
        } else if shape.flags(node).is_optional() {
            return None;
        }
    }
    Some(nodes)
}

/// C# `CanAlign`: without optional nodes the copies must have equal length and agree position by position; with them an optional node is passed over, or absorbs a node of the other copy and stays available.
fn copies_can_align(
    shape: &Shape,
    first: &[usize],
    second: &[usize],
    agree: &impl Fn(usize, usize) -> bool,
) -> bool {
    let optional = |n: usize| shape.flags(n).is_optional();
    if !first.iter().chain(second).any(|&n| optional(n)) {
        return first.len() == second.len() && first.iter().zip(second).all(|(&a, &b)| agree(a, b));
    }
    let mut reachable = vec![vec![false; second.len() + 1]; first.len() + 1];
    reachable[0][0] = true;
    for i in 0..=first.len() {
        for j in 0..=second.len() {
            if !reachable[i][j] {
                continue;
            }
            let first_optional = i < first.len() && optional(first[i]);
            let second_optional = j < second.len() && optional(second[j]);
            if first_optional {
                reachable[i + 1][j] = true;
            }
            if second_optional {
                reachable[i][j + 1] = true;
            }
            if i < first.len() && j < second.len() && agree(first[i], second[j]) {
                reachable[i + 1][j + 1] = true;
                if first_optional {
                    reachable[i][j + 1] = true;
                }
                if second_optional {
                    reachable[i + 1][j] = true;
                }
            }
        }
    }
    reachable[first.len()][second.len()]
}

/// One allomorph's analysis-side match, `GenerateShape`, and dedup; `carry` writes whichever feature structure the rule kind propagates, and the dedup scope resets per allomorph, never shared across the rule.
#[allow(clippy::too_many_arguments)]
fn ana_allomorph_matches(
    g: &Grammar,
    table: TableId,
    word: &Word,
    allo: &AffixAllomorphDef,
    lhs: &AnalysisLhs,
    fst: &Fst,
    segs: &[Segment],
    node_of: &[usize],
    carry: impl Fn(&mut Word),
    prune_disagreeing_copies: bool,
    recorder: Option<&dyn Recorder>,
) -> Vec<Word> {
    // Named once, and only for an allomorph that matches at all: most never do.
    let mut parts: Option<Vec<(std::borrow::Cow<'static, str>, &Pattern)>> = None;
    let mut allo_out: Vec<Word> = Vec::new();
    let check_repeated_parts =
        prune_disagreeing_copies && has_repeated_part_action_group(&allo.rhs);
    // Grouped on the first match only: an allomorph whose FST never matches never needs them.
    let mut repeated_parts: Option<HashMap<u16, Vec<usize>>> = None;
    // Featureless grammar: no static unifiability closure (see `CharDefTable::unif_closure`), so character identity decides.
    let compare_characters = g.char_tables[table.0 as usize]
        .unif_closure_rows()
        .is_none();
    let mut transduce = Transduce::new(fst, segs).anchored(true, true);
    if let Some(plan) = optional_runs::plan(g, table, (&word.shape, segs, node_of), allo, lhs, fst)
    {
        transduce = transduce.interchangeable_runs(plan.run_end, plan.arc_ok);
    }
    // Register-free acceptance pass first, charged by its own work count: a rejection proves the traversal would find nothing, so it is skipped.
    let (accepts, pass_work) = transduce.may_accept();
    let mut paid = true;
    for _ in 0..pass_work {
        if !pg_fst::work::consume() {
            paid = false;
            break;
        }
    }
    let matches = if paid && accepts {
        transduce.all_matches()
    } else {
        Vec::new()
    };
    if let Some(recorder) = recorder {
        if matches.is_empty() {
            crate::observations::record_or_cut(
                recorder,
                word,
                Decision::MorphPatternNoMatch {
                    allomorph: allo.id,
                    table,
                    analysis: true,
                },
            );
        }
    }
    for result in matches {
        if !pg_fst::work::consume() {
            return Vec::new();
        }
        if check_repeated_parts {
            let groups =
                repeated_parts.get_or_insert_with(|| repeated_part_action_groups(&allo.rhs));
            if copy_agreement_refuses_match(
                compare_characters,
                &word.shape,
                node_of,
                fst,
                &result,
                &allo.rhs,
                groups,
            ) {
                continue;
            }
        }
        let parts = parts.get_or_insert_with(|| {
            allo.lhs
                .iter()
                .enumerate()
                .map(|(i, p)| (input_part_name('p', i), p))
                .collect()
        });
        let out = generate_shape(g, table, parts, lhs, fst, &result, node_of, &word.shape);
        let mut w = word.clone();
        w.shape = freeze_out(g, &out);
        carry(&mut w);
        push_remove_duplicates(&mut allo_out, w);
    }
    allo_out
}

#[allow(clippy::too_many_arguments)]
fn ana_affix_allomorph(
    g: &Grammar,
    table: TableId,
    word: &Word,
    allo: &AffixAllomorphDef,
    lhs: &AnalysisLhs,
    fst: &Fst,
    segs: &[Segment],
    node_of: &[usize],
    new_syn: &FeatureStruct,
    prune_disagreeing_copies: bool,
    recorder: Option<&dyn Recorder>,
) -> Vec<Word> {
    ana_allomorph_matches(
        g,
        table,
        word,
        allo,
        lhs,
        fst,
        segs,
        node_of,
        |w| {
            w.syn_fs = new_syn.clone();
            w.analysis_allomorph = Some(allo.id);
        },
        prune_disagreeing_copies,
        recorder,
    )
}

// Realizational affix process — analysis.

fn ana_real_fs(
    g: &Grammar,
    required: pg_featstruct::FsId,
    word: &Word,
    mstats: Option<MRuleStatsCtx>,
) -> Option<FeatureStruct> {
    let required_fs = g.fs_interner.get(required);
    let unified = unify(required_fs, &word.real_fs);
    if let Some(ctx) = mstats {
        if !required_fs.is_empty() {
            ctx.stats.record_gate(
                ObjectKind::MorphRule,
                ctx.id.0,
                crate::stats::GateFeature::RealizationalUnification(required.0),
                unified.is_some(),
            );
        }
    }
    unified
}

/// C# `Apply`: one rule-level gate (the realizational-FS unify), after which every allomorph's matches carry that same unified value; unlike `ana_affix`, no max-application or syn-FS gate exists here.
fn ana_realizational<const COLLECT_STATS: bool>(
    g: &Grammar,
    word: &Word,
    rule: &RealizationalRuleDef,
    mstats: Option<MRuleStatsCtx>,
    prune_disagreeing_copies: bool,
) -> Vec<Word> {
    let mstats = if COLLECT_STATS { mstats } else { None };
    let Some(real_fs) = ana_real_fs(g, rule.real_fs, word, mstats) else {
        record_mrule_none_residual(mstats, word.shape.len() as u64);
        return Vec::new();
    };
    // Resolved once per call — see `synth_affix`'s twin site.
    let table = crate::cache::owning_table_for_morpheme(g, rule.morpheme).unwrap_or(TableId(0));
    let (segs, node_of) = segs_of(g, table, &word.shape, false);
    record_analysis_segs_of(mstats);
    let mut output = Vec::new();
    let mut reached: u32 = 0;
    for (i, allo) in rule.allomorphs.iter().enumerate() {
        if !pg_fst::work::consume() {
            return Vec::new();
        }
        let Ok((fst, lhs)) = build_ana_affix_lhs(g, table, allo) else {
            continue;
        };
        let before = output.len();
        output.extend(ana_realizational_allomorph(
            g,
            table,
            word,
            allo,
            &lhs,
            &fst,
            &segs,
            &node_of,
            &real_fs,
            prune_disagreeing_copies,
        ));
        let n = (output.len() - before) as u64;
        record_analysis_reach(mstats, i as u32, segs.len() as u64, n, &mut reached);
    }
    record_mrule_invocation_end(mstats, reached, output.len() as u64, segs.len() as u64);
    output
}

/// `crate::cache::RuleCache`-aware sibling of `ana_realizational`.
#[allow(clippy::too_many_arguments)]
fn ana_realizational_cached<const COLLECT_STATS: bool>(
    g: &Grammar,
    mrid: MRuleId,
    word: &Word,
    rule: &RealizationalRuleDef,
    cache: &crate::cache::RuleCache,
    mstats: Option<MRuleStatsCtx>,
    prune_disagreeing_copies: bool,
    graph: Option<&ShapeGraph>,
) -> Vec<Word> {
    let mstats = if COLLECT_STATS { mstats } else { None };
    let Some(real_fs) = ana_real_fs(g, rule.real_fs, word, mstats) else {
        record_mrule_none_residual(mstats, word.shape.len() as u64);
        return Vec::new();
    };
    let run = match consult(
        graph,
        mrid,
        prune_disagreeing_copies,
        &word.shape,
        mstats.is_some(),
    ) {
        Consult::Replay(row) => {
            return row.words(word, |w, _| w.real_fs = real_fs.clone());
        }
        Consult::Stopped => return Vec::new(),
        Consult::Run(run) => run,
    };
    let table = crate::cache::owning_table_for_morpheme(g, rule.morpheme).unwrap_or(TableId(0));
    let (segs, node_of) = segs_of(g, table, &word.shape, false);
    record_analysis_segs_of(mstats);
    let mut output = Vec::new();
    let mut reached: u32 = 0;
    for (i, allo) in rule.allomorphs.iter().enumerate() {
        if !pg_fst::work::consume() {
            return Vec::new();
        }
        let Some((fst, lhs)) = cache.allomorph(allo.id).ana_lhs.as_deref() else {
            continue;
        };
        let before = output.len();
        // Tier-1: this allomorph's own self time, keyed apart from the rule's `ALLOMORPH_NONE` row (+1 matches `record_mrule_reach`'s convention).
        let _allo_time = mstats.map(|m| m.time_allomorph(i));
        output.extend(ana_realizational_allomorph(
            g,
            table,
            word,
            allo,
            lhs,
            fst,
            &segs,
            &node_of,
            &real_fs,
            prune_disagreeing_copies,
        ));
        drop(_allo_time);
        let n = (output.len() - before) as u64;
        record_analysis_reach(mstats, i as u32, segs.len() as u64, n, &mut reached);
    }
    record_mrule_invocation_end(mstats, reached, output.len() as u64, segs.len() as u64);
    run.finish(&mut output);
    output
}

/// Unlike `ana_affix_allomorph`, the syntactic FS is left untouched: C#'s realizational analysis never assigns it, only the realizational FS.
#[allow(clippy::too_many_arguments)]
fn ana_realizational_allomorph(
    g: &Grammar,
    table: TableId,
    word: &Word,
    allo: &AffixAllomorphDef,
    lhs: &AnalysisLhs,
    fst: &Fst,
    segs: &[Segment],
    node_of: &[usize],
    real_fs: &FeatureStruct,
    prune_disagreeing_copies: bool,
) -> Vec<Word> {
    ana_allomorph_matches(
        g,
        table,
        word,
        allo,
        lhs,
        fst,
        segs,
        node_of,
        |w| w.real_fs = real_fs.clone(),
        prune_disagreeing_copies,
        None,
    )
}

/// C# `RemoveDuplicates`: inserts `w` unless `out` holds a candidate with an identical **non-Optional** sequence, keeping the longer shape — not cosmetic, since Optional-segment proliferation is otherwise a combinatorial blow-up nothing downstream ever unifies away.
fn push_remove_duplicates(out: &mut Vec<Word>, w: Word) {
    // `web_time::Instant`, since std's `Instant` panics on wasm32-unknown-unknown, which this crate is built for.
    let start = web_time::Instant::now();
    let out_len = out.len();
    push_keep_longer(out, w, |a, b| shape_duplicates(&a.shape, &b.shape));
    dedup_profile::record(start.elapsed().as_nanos(), out_len);
}

/// The shared body of the three dedup passes: replace the first `dup`-matching candidate only when `w`'s shape is strictly longer, else append.
fn push_keep_longer(out: &mut Vec<Word>, w: Word, dup: impl Fn(&Word, &Word) -> bool) {
    for existing in out.iter_mut() {
        if !pg_fst::work::consume() {
            return;
        }
        if dup(&w, existing) {
            if w.shape.len() > existing.shape.len() {
                *existing = w;
            }
            return;
        }
    }
    out.push(w);
}

// Measures `push_remove_duplicates`'s own cost separately from pg-fst's `Transduce` dedup, since both are linear scans that can explode on Optional-flooded shapes and only a split measurement says which dominates.
pub mod dedup_profile {
    use std::cell::Cell;

    thread_local! {
        static CALLS: Cell<u64> = const { Cell::new(0) };
        static NANOS: Cell<u128> = const { Cell::new(0) };
        static MAX_OUT_LEN: Cell<usize> = const { Cell::new(0) };
        static TOTAL_OUT_LEN: Cell<u64> = const { Cell::new(0) };
    }

    pub(super) fn record(elapsed_nanos: u128, out_len_before: usize) {
        CALLS.with(|c| c.set(c.get() + 1));
        NANOS.with(|c| c.set(c.get() + elapsed_nanos));
        MAX_OUT_LEN.with(|c| c.set(c.get().max(out_len_before)));
        TOTAL_OUT_LEN.with(|c| c.set(c.get() + out_len_before as u64));
    }

    /// (calls, total_ns, max_out_len_seen, total_out_len_seen) -- snapshot only, never reset.
    pub fn snapshot() -> (u64, u128, usize, u64) {
        (
            CALLS.with(|c| c.get()),
            NANOS.with(|c| c.get()),
            MAX_OUT_LEN.with(|c| c.get()),
            TOTAL_OUT_LEN.with(|c| c.get()),
        )
    }

    /// Clear profiling counters on this thread before measuring another word.
    pub fn reset() {
        CALLS.with(|c| c.set(0));
        NANOS.with(|c| c.set(0));
        MAX_OUT_LEN.with(|c| c.set(0));
        TOTAL_OUT_LEN.with(|c| c.set(0));
    }
}

/// C# `Duplicates`: two shapes duplicate each other iff their **non-Optional** nodes carry an identical feature structure (lanes AND `StrRep`, load-bearing since it is a boundary's only identity); this port is deliberately finer than C# here, so err toward finer, never coarser, if you touch it.
fn shape_duplicates(a: &Shape, b: &Shape) -> bool {
    let idx = |s: &Shape| -> Vec<usize> {
        (0..s.len())
            .filter(|&i| !s.flags(i).is_optional())
            .collect()
    };
    let ia = idx(a);
    let ib = idx(b);
    ia.len() == ib.len()
        && ia.iter().zip(&ib).all(|(&x, &y)| {
            a.node_lanes(x) == b.node_lanes(y)
                && effective_cd_sets_eq(a.node_cd_set(x), b.node_cd_set(y))
        })
}

/// Set-equality over `EffectiveCdSet` — `shape_duplicates`'s `StrRep` dimension; `Unrestricted` equals only `Unrestricted`, since a node with `StrRep` and one without are different feature structures.
fn effective_cd_sets_eq(a: EffectiveCdSet, b: EffectiveCdSet) -> bool {
    match (a, b) {
        (EffectiveCdSet::Singleton(x), EffectiveCdSet::Singleton(y)) => x == y,
        (EffectiveCdSet::Unrestricted, EffectiveCdSet::Unrestricted) => true,
        (EffectiveCdSet::Members(x), EffectiveCdSet::Members(y)) => x == y,
        (EffectiveCdSet::Singleton(x), EffectiveCdSet::Members(m))
        | (EffectiveCdSet::Members(m), EffectiveCdSet::Singleton(x)) => {
            m.count() == 1 && m.contains(x)
        }
        _ => false,
    }
}

// Compounding — synthesis.

fn synth_compound<const COLLECT_STATS: bool>(
    g: &Grammar,
    word: &Word,
    rule: &CompoundingRuleDef,
    mstats: Option<MRuleStatsCtx>,
    policy: FinalTemplateSynthesisPolicy,
    role: RuleInvocationRole,
) -> Vec<Word> {
    let mstats = if COLLECT_STATS { mstats } else { None };
    let Some(nh) = word.current_non_head().cloned() else {
        record_mrule_none_residual(mstats, word.shape.len() as u64);
        return Vec::new();
    };
    // Gating.
    if !observed_syn_unifiable(g, mstats, rule.non_head_required_syn_fs, &nh.syn_fs) {
        record_mrule_none_residual(mstats, word.shape.len() as u64);
        return Vec::new();
    }
    let new_syn = synth_syn_fs(g, rule.head_required_syn_fs, rule.out_syn_fs, word);
    record_syn_gate(g, mstats, rule.head_required_syn_fs, new_syn.is_some());
    let Some(new_syn) = new_syn else {
        record_mrule_none_residual(mstats, word.shape.len() as u64);
        return Vec::new();
    };
    if final_template_prohibits(ordinary_invocation(role), word, false, policy) {
        record_mrule_none_residual(mstats, word.shape.len() as u64);
        return Vec::new();
    }
    if !compound_gate(mstats, &rule.head_prod_restrictions_mpr, &word.mpr) {
        record_mrule_none_residual(mstats, word.shape.len() as u64);
        return Vec::new();
    }

    // A compounding rule has no `MorphemeId` and this uncached entry point has no `MRuleId` in scope, so the table is resolved by the rule's own xml id.
    let table = crate::cache::owning_table_for_compounding_rule(g, rule).unwrap_or(TableId(0));
    let (head_segs, head_node_of) = segs_of(g, table, &word.shape, true);
    let (nh_segs, nh_node_of) = segs_of(g, table, &nh.shape, true);
    let mut output = Vec::new();
    let mut reached: u32 = 0;
    for (i, sr) in rule.subrules.iter().enumerate() {
        if !pg_fst::work::consume() {
            return Vec::new();
        }
        if mpr_gate_reason(g, &sr.required_mpr, &sr.excluded_mpr, &word.mpr, mstats).is_some() {
            continue;
        }
        // Recompiled per call for the same standalone-fixture reason as `synth_affix`.
        let Ok((head_fst, head_names)) = compile_parts(g, table, &sr.head_lhs, "h", true) else {
            continue;
        };
        let Ok((nh_fst, nh_names)) = compile_parts(g, table, &sr.non_head_lhs, "n", true) else {
            continue;
        };
        let matched = synth_compound_subrule(
            g,
            table,
            word,
            &nh,
            rule,
            sr,
            &head_segs,
            &head_node_of,
            &nh_segs,
            &nh_node_of,
            &new_syn,
            &head_fst,
            &head_names,
            &nh_fst,
            &nh_names,
        );
        record_mrule_reach(
            mstats,
            i as u32,
            (head_segs.len() + nh_segs.len()) as u64,
            u64::from(matched.is_ok()),
            &mut reached,
        );
        if let Ok(w) = matched {
            output.push(w);
            break; // C# breaks after the first matching subrule
        }
    }
    record_mrule_invocation_end(
        mstats,
        reached,
        output.len() as u64,
        (head_segs.len() + nh_segs.len()) as u64,
    );
    output
}

/// `RuleCache`-aware sibling of `synth_compound`: gate order differs harmlessly from C#'s (independent boolean gates), and only `HeadProdRestrictMprFeatures` routes through `compounding_rule_not_applied`, matching C#'s own one-site split.
#[allow(clippy::too_many_arguments)]
fn synth_compound_cached<const COLLECT_STATS: bool>(
    g: &Grammar,
    word: &Word,
    rule: &CompoundingRuleDef,
    mrid: MRuleId,
    cache: &crate::cache::RuleCache,
    mstats: Option<MRuleStatsCtx>,
    trace: &dyn TraceSink,
    parent: TraceHandle,
    policy: FinalTemplateSynthesisPolicy,
    role: RuleInvocationRole,
) -> Vec<Word> {
    let mode = trace.mode();
    let mstats = if COLLECT_STATS { mstats } else { None };
    let Some(nh) = word.current_non_head().cloned() else {
        if word.collect_partials() {
            crate::partials::record(
                crate::partials::FailureKind::AffixGate,
                crate::partials::RejectingObject::Rule(mrid),
            );
        }
        record_mrule_none_residual(mstats, word.shape.len() as u64);
        return Vec::new();
    };
    if !observed_syn_unifiable(g, mstats, rule.non_head_required_syn_fs, &nh.syn_fs) {
        if mode.is_tree() {
            trace.morphological_rule_not_applied(
                parent,
                mrid,
                -1,
                word,
                FailureReason::NonHeadRequiredSyntacticFeatureStruct,
            );
        } else if let Some(recorder) = mode.recorder() {
            crate::observations::record_or_cut(
                recorder,
                word,
                Decision::CompoundSyntactic {
                    rule: mrid,
                    member: CompoundMember::NonHead,
                    required: g.fs_interner.get(rule.non_head_required_syn_fs),
                    actual: &nh.syn_fs,
                },
            );
        }
        if word.collect_partials() {
            crate::partials::record(
                crate::partials::FailureKind::AffixGate,
                crate::partials::RejectingObject::Rule(mrid),
            );
        }
        record_mrule_none_residual(mstats, word.shape.len() as u64);
        return Vec::new();
    }
    let new_syn = synth_syn_fs(g, rule.head_required_syn_fs, rule.out_syn_fs, word);
    record_syn_gate(g, mstats, rule.head_required_syn_fs, new_syn.is_some());
    let Some(new_syn) = new_syn else {
        if mode.is_tree() {
            trace.morphological_rule_not_applied(
                parent,
                mrid,
                -1,
                word,
                FailureReason::HeadRequiredSyntacticFeatureStruct,
            );
        } else if let Some(recorder) = mode.recorder() {
            crate::observations::record_or_cut(
                recorder,
                word,
                Decision::CompoundSyntactic {
                    rule: mrid,
                    member: CompoundMember::Head,
                    required: g.fs_interner.get(rule.head_required_syn_fs),
                    actual: &word.syn_fs,
                },
            );
        }
        if word.collect_partials() {
            crate::partials::record(
                crate::partials::FailureKind::AffixGate,
                crate::partials::RejectingObject::Rule(mrid),
            );
        }
        record_mrule_none_residual(mstats, word.shape.len() as u64);
        return Vec::new();
    };
    if final_template_prohibits(ordinary_invocation(role), word, false, policy) {
        if mode.is_tree() {
            trace.morphological_rule_not_applied(
                parent,
                mrid,
                -1,
                word,
                FailureReason::NonPartialRuleProhibitedAfterFinalTemplate,
            );
        } else if let Some(recorder) = mode.recorder() {
            recorder.record_at(
                word,
                Decision::FinalTemplatePolicy {
                    rule: mrid,
                    after_final: true,
                },
            );
        }
        if word.collect_partials() {
            crate::partials::record(
                crate::partials::FailureKind::AffixGate,
                crate::partials::RejectingObject::Rule(mrid),
            );
        }
        record_mrule_none_residual(mstats, word.shape.len() as u64);
        return Vec::new();
    }
    if !compound_gate(mstats, &rule.head_prod_restrictions_mpr, &word.mpr) {
        if mode.is_tree() {
            let event = trace.compounding_rule_not_applied(
                parent,
                mrid,
                word,
                FailureReason::HeadProdRestrictMprFeatures,
            );
            capture_mpr_failure(
                trace,
                event,
                crate::trace::TraceObject::MorphRule(mrid),
                &rule.head_prod_restrictions_mpr,
                &pg_grammar_model::model::MprSet::EMPTY,
                &word.mpr,
            );
        } else if let Some(recorder) = mode.recorder() {
            crate::observations::record_or_cut(
                recorder,
                word,
                Decision::CompoundHeadProductivity {
                    rule: mrid,
                    required: &rule.head_prod_restrictions_mpr,
                    actual: &word.mpr,
                },
            );
        }
        if word.collect_partials() {
            crate::partials::record(
                crate::partials::FailureKind::AffixGate,
                crate::partials::RejectingObject::Rule(mrid),
            );
        }
        record_mrule_none_residual(mstats, word.shape.len() as u64);
        return Vec::new();
    }

    let cc = cache.compound(mrid);
    let table = crate::cache::owning_table_for_mrule(g, mrid).unwrap_or(TableId(0));
    let (head_segs, head_node_of) = segs_of(g, table, &word.shape, true);
    let (nh_segs, nh_node_of) = segs_of(g, table, &nh.shape, true);
    let mut output = Vec::new();
    let mut reached: u32 = 0;
    // The last subrule whose member pattern failed, which names the rule's stop when no subrule matches.
    let mut last_pattern_failure: Option<(usize, FailureReason)> = None;
    for (i, sr) in rule.subrules.iter().enumerate() {
        if !pg_fst::work::consume() {
            return Vec::new();
        }
        if let Some(reason) = mpr_gate_reason_traced(
            g,
            &sr.required_mpr,
            &sr.excluded_mpr,
            word,
            mstats,
            mode,
            MprGateOwner::CompoundSubrule {
                rule: mrid,
                subrule: i,
            },
        ) {
            if word.collect_partials() {
                crate::partials::record(
                    crate::partials::FailureKind::AffixGate,
                    crate::partials::RejectingObject::Rule(mrid),
                );
            }
            if mode.is_tree() {
                let event =
                    trace.morphological_rule_not_applied(parent, mrid, i as i32, word, reason);
                capture_mpr_failure(
                    trace,
                    event,
                    crate::trace::TraceObject::MorphRule(mrid),
                    &sr.required_mpr,
                    &sr.excluded_mpr,
                    &word.mpr,
                );
            }
            continue;
        }
        let src = &cc.subrules[i];
        let (Some((head_fst, head_names)), Some((nh_fst, nh_names))) =
            (src.synth_head.as_ref(), src.synth_non_head.as_ref())
        else {
            continue;
        };
        let _sr_time = mstats.map(|m| m.time_allomorph(i));
        let matched = synth_compound_subrule(
            g,
            table,
            word,
            &nh,
            rule,
            sr,
            &head_segs,
            &head_node_of,
            &nh_segs,
            &nh_node_of,
            &new_syn,
            head_fst,
            head_names,
            nh_fst,
            nh_names,
        );
        drop(_sr_time);
        record_mrule_reach(
            mstats,
            i as u32,
            (head_segs.len() + nh_segs.len()) as u64,
            u64::from(matched.is_ok()),
            &mut reached,
        );
        match matched {
            Ok(mut w) => {
                if mode.is_tree() {
                    w.trace = Some(trace.morphological_rule_applied(parent, mrid, i as i32, &w));
                }
                output.push(w);
                break;
            }
            Err(reason) => {
                if mode.is_tree() {
                    trace.morphological_rule_not_applied(parent, mrid, i as i32, word, reason);
                } else if let Some(recorder) = mode.recorder() {
                    last_pattern_failure = Some((i, reason));
                    if recorder.wants_compound_stops() {
                        record_compound_pattern(recorder, word, &nh, mrid, i, table, reason, false);
                    }
                }
            }
        }
    }
    if let (true, Some((i, reason)), Some(recorder)) =
        (output.is_empty(), last_pattern_failure, mode.recorder())
    {
        record_compound_pattern(recorder, word, &nh, mrid, i, table, reason, true);
    }
    record_mrule_invocation_end(
        mstats,
        reached,
        output.len() as u64,
        (head_segs.len() + nh_segs.len()) as u64,
    );
    output
}

/// Name a compounding subrule's failed member pattern to a recorder: an observe for the subrule, or the rule's reject once every subrule has failed.
#[allow(clippy::too_many_arguments)]
fn record_compound_pattern(
    recorder: &dyn Recorder,
    head: &Word,
    non_head: &Word,
    rule: MRuleId,
    subrule: usize,
    table: TableId,
    reason: FailureReason,
    reject: bool,
) {
    let (member, shape) = if reason == FailureReason::HeadPattern {
        (CompoundMember::Head, &head.shape)
    } else {
        (CompoundMember::NonHead, &non_head.shape)
    };
    crate::observations::record_or_cut(
        recorder,
        head,
        Decision::CompoundPattern {
            rule,
            subrule,
            table,
            member,
            shape,
            reject,
        },
    );
}

/// Returns which side's pattern failed rather than a bare `None`; the head is tried first, so `NonHeadPattern` is only reported once the head has matched.
#[allow(clippy::too_many_arguments)]
fn synth_compound_subrule(
    g: &Grammar,
    table: TableId,
    word: &Word,
    nh: &Word,
    rule: &CompoundingRuleDef,
    sr: &CompoundingSubruleDef,
    head_segs: &[Segment],
    head_node_of: &[usize],
    nh_segs: &[Segment],
    nh_node_of: &[usize],
    new_syn: &FeatureStruct,
    head_fst: &Fst,
    head_names: &[String],
    nh_fst: &Fst,
    nh_names: &[String],
) -> Result<Word, FailureReason> {
    let head_res = Transduce::new(head_fst, head_segs)
        .anchored(true, true)
        .first_match()
        .ok_or(FailureReason::HeadPattern)?;
    let nh_res = Transduce::new(nh_fst, nh_segs)
        .anchored(true, true)
        .first_match()
        .ok_or(FailureReason::NonHeadPattern)?;
    let head_ranges = part_ranges(head_fst, head_names, &head_res);
    let nh_ranges = part_ranges(nh_fst, nh_names, &nh_res);

    let mut out: Vec<OutNode<'_>> = Vec::new();
    for action in &sr.rhs {
        match action {
            OutputAction::Copy(PartRef::Head(i)) => {
                let src = PartSource {
                    node_of: head_node_of,
                    shape: &word.shape,
                    range: head_ranges[*i as usize],
                    head: true,
                    deleted_gaps: word.extras.deleted_gaps(),
                };
                copy_part(g, table, &mut out, &src, None, None);
            }
            OutputAction::Copy(PartRef::NonHead(i)) => {
                let src = PartSource {
                    node_of: nh_node_of,
                    shape: &nh.shape,
                    range: nh_ranges[*i as usize],
                    head: false,
                    deleted_gaps: nh.extras.deleted_gaps(),
                };
                copy_part(g, table, &mut out, &src, None, None);
            }
            OutputAction::InsertSegments { shape, .. } => {
                insert_segments(g, table, &mut out, &shape.shape, Origin::Insert);
            }
            OutputAction::InsertContext(ctx) => out.push(OutNode {
                kind: NodeKind::Segment,
                char_def: NO_CHAR_DEF,
                lanes: ctx_lanes(g, table, ctx).into(),
                optional: false,
                origin: Origin::Insert,
                cd_set: ctx_cd_set(g, table, ctx),
                unresolved_variables: Vec::new(),
                generated_full: Vec::new(),
            }),
            // Modify / Input refs are not used by the reference compounding rules.
            _ => {}
        }
    }

    let morphs = attribute_morphs(&out, word, Some(nh), None);
    let mut w = word.clone();
    w.shape = freeze_out(g, &out);
    w.syn_fs = new_syn.clone();
    w.mpr = g.mpr_add_output(
        &g.mpr_add_output(&word.mpr, &sr.out_mpr),
        &rule.output_prod_restrictions_mpr,
    );
    // A copied head node that was bare stays outside every morph; C# folds non-head nodes into one root morph, so a non-head carries no bare node.
    let bare: Vec<u32> = out
        .iter()
        .enumerate()
        .filter(|(_, node)| match node.origin {
            Origin::Head(old) => word.extras.bare_nodes().contains(&(old as u32)),
            _ => false,
        })
        .map(|(index, _)| index as u32)
        .collect();
    w.extras.clear_shape_marks();
    w.extras.set_shape_marks(Vec::new(), bare);
    w.morphs = morphs;
    w.obligatory.extend_from_slice(&rule.obligatory_features);
    // The consumed non-head stays in `w.non_heads()` as history (matching C#) since `WordKey` needs it to distinguish surface-homophone compounds; `current_non_head` is index-based, not `last()` — do not "simplify" it back, since generation seeds can push several non-heads at once.
    w.flags.is_last_applied_rule_final = None;
    Ok(w)
}

// Compounding — analysis.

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
fn build_ana_compound_lhs(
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
fn ana_compound<const COLLECT_STATS: bool>(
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
    let walk = non_head_prefix_walk(g, word, rule, &node_of, root_filter, false);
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
fn ana_compound_cached<const COLLECT_STATS: bool>(
    g: &Grammar,
    word: &Word,
    rule: &CompoundingRuleDef,
    mrid: MRuleId,
    cache: &crate::cache::RuleCache,
    root_filter: Option<NonHeadRootFilter>,
    mstats: Option<MRuleStatsCtx>,
    recorder: Option<&dyn Recorder>,
) -> Vec<Word> {
    let mstats = if COLLECT_STATS { mstats } else { None };
    let new_syn = ana_syn_fs(g, rule.head_required_syn_fs, rule.out_syn_fs, word, mstats);
    let Some(new_syn) = new_syn else {
        record_mrule_none_residual(mstats, word.shape.len() as u64);
        return Vec::new();
    };
    let table = crate::cache::owning_table_for_mrule(g, mrid).unwrap_or(TableId(0));
    let (segs, node_of) = segs_of(g, table, &word.shape, false);
    record_analysis_segs_of(mstats);
    let walk = non_head_prefix_walk(
        g,
        word,
        rule,
        &node_of,
        root_filter,
        recorder.is_some_and(|r| r.wants_compound_stops()),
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
        let observer = recorder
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
            &segs,
            &node_of,
            &new_syn,
            root_filter,
            walk.as_ref(),
            mstats,
            observer.is_some().then_some(&mut prod_rejected),
            observer.as_ref(),
            Some(affixed_non_head::Ctx { cache, mrid }),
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
    output
}

/// How many distinct first members a subrule's one stop names.
const COMPOUND_EXAMPLES: usize = 3;

/// Where a recorder hears that a compounding analysis dropped splits because their first member is no root. A subrule gathers its drops and names them in one stop, so a long word's many cut positions cost the capture one path, not one each.
struct CompoundObserver<'a> {
    recorder: &'a dyn Recorder,
    rule: MRuleId,
    subrule: usize,
    dropped: std::cell::RefCell<(usize, Vec<Shape>)>,
    /// The first root allomorph this subrule's first members matched that the rule's non-head productivity restriction refused.
    prod_refused: std::cell::RefCell<Option<pg_grammar_model::model::MprSet>>,
}

impl<'a> CompoundObserver<'a> {
    fn new(recorder: &'a dyn Recorder, rule: MRuleId, subrule: usize) -> Self {
        Self {
            recorder,
            rule,
            subrule,
            dropped: Default::default(),
            prod_refused: Default::default(),
        }
    }

    fn prod_refused(&self, actual: &pg_grammar_model::model::MprSet) {
        self.prod_refused
            .borrow_mut()
            .get_or_insert_with(|| actual.clone());
    }

    fn not_root(&self, non_head: &Shape) {
        let mut dropped = self.dropped.borrow_mut();
        dropped.0 += 1;
        if dropped.1.len() < COMPOUND_EXAMPLES && !dropped.1.contains(non_head) {
            dropped.1.push(non_head.clone());
        }
    }

    fn finish(&self, word: &Word, table: TableId, rule: &CompoundingRuleDef) {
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
fn ana_compound_subrule(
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
        let _free = pg_fst::work::active_budget().map(|budget| budget.suspend());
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
    let prefix_ends = prefix.map(|p| p.ends.as_slice());
    let whole_skippable = prefix_ends.is_some_and(|ends| !ends.iter().any(|&eligible| eligible));
    if whole_skippable {
        // No prefix of the input can be a first member the rule would keep, so every split would come back empty from the root search.
        if let (Some(observe), Some(ends)) = (observe, prefix_ends) {
            let parts = ana_compound_parts(sr);
            let nh_parts: Vec<(String, &Pattern)> = parts
                .iter()
                .filter(|(n, _)| n.starts_with('n'))
                .map(|(n, p)| (n.clone(), *p))
                .collect();
            record_masked_splits(
                g, table, word, lhs, fst, segs, node_of, &nh_parts, ends, observe,
            );
        }
        return Vec::new();
    }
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
    for result in transduce.all_matches() {
        if !pg_fst::work::consume() {
            return Vec::new();
        }
        // Acceptable only if at least one head part was captured.
        let head_captured = head_parts.iter().any(|(name, _)| {
            (0..*lhs.captured.get(name).unwrap_or(&0)).any(|idx| {
                fst.get_offsets(group_name_into(&mut group, name, idx), &result.registers)
                    .is_some()
            })
        });
        if !head_captured {
            continue;
        }
        let first_member =
            prefix_ends.and_then(|ends| first_member_span(fst, &result, segs, ends.len()));
        if prefix_ends
            .zip(first_member)
            .is_some_and(|(ends, (_, end))| !ends[end])
        {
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
            node_of,
            &word.shape,
        );
        let nh_out = generate_shape(g, table, &nh_parts, lhs, fst, &result, node_of, &word.shape);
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
                let mut rejected_nh = Vec::new();
                // The first member's roots, read off the walk from where it starts when that answers them; otherwise the search.
                let walked = prefix.zip(first_member).and_then(|(p, (start, end))| {
                    p.roots_of_split(start, end, word.stratum, &nh_shape)
                });
                let found = walked.unwrap_or_else(|| {
                    filter.search(word.stratum, &nh_shape, mstats.map(|m| m.stats))
                });
                // A rule that sets `inflectBeforeCompounding` or `deriveBeforeCompounding` also gives the split one bounded pass for an affixed non-head (#905, divergence 143), whether or not a bare root has the same shape: the two readings are different analyses.
                let affixed = if affixed_non_head::rule_takes_affixed_non_head(rule) {
                    affixed_non_head::resolve_affixed_non_head(
                        g,
                        rule,
                        affixed_ctx,
                        word.stratum,
                        &nh_shape,
                        filter,
                    )
                } else {
                    Vec::new()
                };
                if let Some(observe) = observe.filter(|_| found.is_empty() && affixed.is_empty()) {
                    observe.not_root(&nh_shape);
                }
                let resolved = resolve_found_non_head_roots(
                    g,
                    rule,
                    found,
                    word.stratum,
                    mstats,
                    prod_rejected.is_some().then_some(&mut rejected_nh),
                );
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
                for affixed_nh in affixed {
                    let mut w = word.clone();
                    w.shape = head_shape.clone();
                    w.syn_fs = new_syn.clone();
                    w.non_head_unapplied(affixed_nh);
                    push_remove_duplicates_compound_affixed(&mut sr_out, w);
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
    let _free = pg_fst::work::active_budget().map(|budget| budget.suspend());
    let mut group = String::new();
    for result in Transduce::new(fst, segs).anchored(true, true).all_matches() {
        let Some((_, end)) = first_member_span(fst, &result, segs, ends.len()) else {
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
                    fst.get_offsets(group_name_into(&mut group, name, idx), &result.registers)
                        .is_some()
                })
            });
        if !head_captured {
            continue;
        }
        let nh_out = generate_shape(g, table, nh_parts, lhs, fst, &result, node_of, &word.shape);
        observe.not_root(&freeze_out(g, &nh_out));
    }
}

/// Fewest input segments a pattern can match; unknown or boundary-only nodes count as zero, so the answer never exceeds the truth.
fn pattern_min_segments(g: &Grammar, table: TableId, nodes: &[PatternNode]) -> u64 {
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

/// A single non-head part, copied first and nowhere else, that cannot capture nothing: every match's non-head is then a verbatim left-edge copy of input segments.
fn non_head_is_left_edge_copy(
    sr: &CompoundingSubruleDef,
    lhs: &AnalysisLhs,
    g: &Grammar,
    table: TableId,
) -> bool {
    sr.non_head_lhs.len() == 1
        && matches!(
            sr.rhs.first(),
            Some(OutputAction::Copy(PartRef::NonHead(0)))
        )
        && sr.rhs.iter().skip(1).all(|a| {
            !matches!(
                a,
                OutputAction::Copy(PartRef::NonHead(_))
                    | OutputAction::Modify(PartRef::NonHead(_), _)
            )
        })
        && lhs.captured.get("n0") == Some(&1)
        && !lhs.modify.contains_key("n0")
        && lhs.merged.is_empty()
        && pattern_min_segments(g, table, &sr.non_head_lhs[0].nodes) >= 1
}

/// The input span `[start, end)` of this split's first member when it is a verbatim copy of input segments after only optional ones, within `len` prefix ends; computed once per split for the skip check and the walk.
fn first_member_span(
    fst: &Fst,
    result: &FstResult,
    segs: &[Segment],
    len: usize,
) -> Option<(usize, usize)> {
    let (start, end) = fst.get_offsets(&group_name("n0", 0), &result.registers)?;
    let (start, end) = (start as usize, end as usize);
    (start <= end && end < len && segs.get(..start)?.iter().all(|s| s.optional))
        .then_some((start, end))
}

/// What the left-anchored walk of one compounding rule application's input knows about its first members; discarded with the application.
struct NonHeadPrefix<'f> {
    /// Element `k`: some root the rule would keep can match a verbatim copy of the first `k` segments (after optional ones skipped).
    ends: Vec<bool>,
    /// Without the rule's non-head productivity restriction: the ends a recorded parse names its dropped splits from. `None` when the restriction is empty or the parse is not recorded.
    report_ends: Option<Vec<bool>>,
    filter: NonHeadRootFilter<'f>,
    first_members: std::cell::RefCell<FirstMembers<'f>>,
    /// The input's segments as the non-head search sees any prefix of them.
    probe: Shape,
}

/// The first-member walks of one application: the input's segments as the non-head search sees any copy of them, until a split first asks, then the lookup's answer (`None` when it gave none).
enum FirstMembers<'f> {
    Probe(Shape),
    Walks(Option<Box<dyn crate::stratum::PrefixRoots + 'f>>),
}

impl<'f> NonHeadPrefix<'f> {
    /// The same input answered without the productivity restriction, for the recorded replay.
    fn report_view(&self) -> Option<NonHeadPrefix<'f>> {
        Some(NonHeadPrefix {
            ends: self.report_ends.clone()?,
            report_ends: None,
            filter: self.filter,
            first_members: std::cell::RefCell::new(FirstMembers::Probe(self.probe.clone())),
            probe: self.probe.clone(),
        })
    }
}

impl NonHeadPrefix<'_> {
    /// The roots the search would return on this split's first member `nh_shape`, whose span `first_member_span` gave; `None` sends the split to the search.
    fn roots_of_split(
        &self,
        start: usize,
        end: usize,
        stratum: StratumId,
        nh_shape: &Shape,
    ) -> Option<Vec<crate::word::ResolvedRoot>> {
        let mut first_members = self.first_members.borrow_mut();
        if let FirstMembers::Probe(_) = &*first_members {
            let FirstMembers::Probe(probe) =
                std::mem::replace(&mut *first_members, FirstMembers::Walks(None))
            else {
                unreachable!("matched above")
            };
            *first_members = FirstMembers::Walks(self.filter.prefix_roots(stratum, probe));
        }
        let FirstMembers::Walks(walks) = &mut *first_members else {
            unreachable!("made above")
        };
        walks.as_mut()?.roots_at(start, end, nh_shape)
    }
}

/// Which input prefix lengths can end a first member the rule would keep; `None` leaves every subrule on the per-split search.
fn non_head_prefix_walk<'f>(
    g: &Grammar,
    word: &Word,
    rule: &CompoundingRuleDef,
    node_of: &[usize],
    root_filter: Option<NonHeadRootFilter<'f>>,
    recorded: bool,
) -> Option<NonHeadPrefix<'f>> {
    let filter = root_filter?;
    // The walk answers only "is a bare root here"; an affixed first member is no bare root, so the rule gets the per-split search.
    if affixed_non_head::rule_takes_affixed_non_head(rule) {
        return None;
    }
    if !rule.subrules.iter().any(|sr| {
        sr.non_head_lhs.len() == 1
            && matches!(
                sr.rhs.first(),
                Some(OutputAction::Copy(PartRef::NonHead(0)))
            )
    }) {
        return None;
    }
    // The input's segments as the non-head search will see any prefix of them: the same copy `generate_shape` makes of each, frozen once.
    let nodes: Vec<OutNode<'_>> = node_of
        .iter()
        .map(|&p| OutNode {
            kind: word.shape.kind(p),
            char_def: word.shape.char_def(p),
            lanes: fit_cow(g, word.shape.node_lanes(p)),
            optional: word.shape.flags(p).is_optional(),
            origin: Origin::Head(p - 1),
            cd_set: cd_set_of(&word.shape, p),
            unresolved_variables: Vec::new(),
            generated_full: Vec::new(),
        })
        .collect();
    let probe = freeze_out(g, &nodes);
    // A first member whose root fails the rule's productivity restriction is dropped after the search, so the walk drops it too.
    let ends = filter.eligible_prefix_ends(
        word.stratum,
        rule.non_head_required_syn_fs,
        &rule.non_head_prod_restrictions_mpr,
        &probe,
    )?;
    // A recorded parse names those drops, with its work suspended so it spends what an unrecorded one does.
    let report_ends = if recorded && !rule.non_head_prod_restrictions_mpr.is_empty() {
        let _free = pg_fst::work::active_budget().map(|budget| budget.suspend());
        filter.eligible_prefix_ends(
            word.stratum,
            rule.non_head_required_syn_fs,
            &pg_grammar_model::model::MprSet::EMPTY,
            &probe,
        )
    } else {
        None
    };
    Some(NonHeadPrefix {
        ends,
        report_ends,
        filter,
        first_members: std::cell::RefCell::new(FirstMembers::Probe(probe.clone())),
        probe,
    })
}

/// C#'s root-allomorph gates and pin, past the search: builds a resolved non-head `Word` per surviving root allomorph so `attribute_morphs` and `synth_compound`'s non-head gate see real data; an empty result meaningfully discards the whole split. The gates, pin and resolved `Word` for each root found, in order.
fn resolve_found_non_head_roots(
    g: &Grammar,
    rule: &CompoundingRuleDef,
    found: Vec<crate::word::ResolvedRoot>,
    stratum: StratumId,
    mstats: Option<MRuleStatsCtx>,
    mut prod_rejected: Option<&mut Vec<Word>>,
) -> Vec<Word> {
    let mut out = Vec::new();
    for resolved in found {
        if !pg_fst::work::consume() {
            return Vec::new();
        }
        let crate::word::ResolvedRoot::Grammar(allo_id, le_id) = resolved else {
            let crate::word::ResolvedRoot::Supplied(root) = resolved else {
                unreachable!()
            };
            let admitted = {
                if let Some(m) = mstats {
                    m.stats
                        .record_overlay_attempt(stratum, OverlayPhase::Gate, 0);
                }
                let _gate_time = mstats.map(|m| m.stats.time_overlay(stratum, OverlayPhase::Gate));
                observed_syn_unifiable(g, mstats, rule.non_head_required_syn_fs, &root.syn_fs)
                    && compound_gate(mstats, &rule.non_head_prod_restrictions_mpr, &root.mpr)
            };
            if !admitted {
                continue;
            }
            let _materialize_time =
                mstats.map(|m| m.stats.time_overlay(stratum, OverlayPhase::Materialize));
            let table = &g.char_tables[g.strata[root.stratum.0 as usize].table.0 as usize];
            let Ok(shape) =
                crate::shape_feat::segment_with_features(g, table, &root.lexical_spelling)
            else {
                continue;
            };
            if let Some(m) = mstats {
                m.stats.record_overlay_attempt(
                    stratum,
                    OverlayPhase::Materialize,
                    shape.len() as u64,
                );
            }
            let mut nh = Word::new(shape, root.stratum);
            nh.syn_fs = root.syn_fs.clone();
            nh.mpr = root.mpr.clone();
            nh.root_allomorph = Some(AllomorphId::GUESSED);
            nh.set_root_runtime_id(Some(root.realization_id.clone()));
            nh.morphs = vec![
                MorphRecord::new(AllomorphId::GUESSED, MorphemeId::GUESSED, 0)
                    .with_runtime_root(crate::word::RuntimeRoot::Supplied(root)),
            ];
            out.push(nh);
            continue;
        };
        let entry = &g.entries[le_id.0 as usize];
        if !observed_syn_unifiable(
            g,
            mstats,
            rule.non_head_required_syn_fs,
            g.fs_interner.get(entry.syn_fs),
        ) {
            continue;
        }
        if !compound_gate(mstats, &rule.non_head_prod_restrictions_mpr, &entry.mpr) {
            // C# `AnalysisCompoundingRule` reports each such root allomorph (`NonHeadProdRestrictMprFeatures`); only a traced caller asks to see them.
            if let Some(rejected) = prod_rejected.as_deref_mut() {
                if let Some(allo) = entry.allomorphs.iter().find(|allo| allo.id == allo_id) {
                    rejected.push(lexicon_non_head_word(g, entry, allo_id, allo));
                }
            }
            continue;
        }
        let Some((allo_idx, allo)) = entry
            .allomorphs
            .iter()
            .enumerate()
            .find(|(_, allo)| allo.id == allo_id)
        else {
            continue;
        };
        if let Some(m) = mstats {
            m.stats
                .record_lex_entry_attempt(stratum, le_id, allo_idx as u32 + 1);
        }
        let _lex_time = mstats.map(|m| {
            m.stats.time_enter(
                ObjectKind::LexEntry,
                stratum,
                le_id.0,
                allo_idx as u32 + 1,
                crate::stats::Direction::Analysis,
            )
        });
        out.push(lexicon_non_head_word(g, entry, allo_id, allo));
    }
    out
}

/// The resolved non-head `Word` for one lexicon root allomorph.
fn lexicon_non_head_word(
    g: &Grammar,
    entry: &LexEntryDef,
    allo_id: AllomorphId,
    allo: &RootAllomorphDef,
) -> Word {
    let root_stratum = g.morphemes[entry.morpheme.0 as usize].stratum;
    let table = &g.char_tables[g.strata[root_stratum.0 as usize].table.0 as usize];
    let shape = crate::shape_feat::segment_with_features(g, table, &allo.shape.text)
        .unwrap_or_else(|_| allo.shape.shape.clone());
    let mut nh = Word::new(shape, root_stratum);
    nh.syn_fs = g.fs_interner.get(entry.syn_fs).clone();
    nh.mpr = entry.mpr.clone();
    nh.flags.set_is_partial(entry.is_partial());
    nh.root_allomorph = Some(allo_id);
    nh.morphs = vec![MorphRecord::new(allo_id, entry.morpheme, 0)];
    nh
}

/// `push_remove_duplicates` extended to the (head, non-head) shape pair, for the lexicon-free path; "longer" is judged on the head shape alone, mirroring C#.
fn push_remove_duplicates_compound(out: &mut Vec<Word>, w: Word) {
    push_keep_longer(out, w, |a, b| {
        shape_duplicates(&a.shape, &b.shape)
            && shape_duplicates(
                &a.non_heads().last().unwrap().shape,
                &b.non_heads().last().unwrap().shape,
            )
    });
}

/// The root-allomorph-pinned sibling, used once the non-head is resolved: C#'s duplicate key is the head shape plus the same pinned allomorph id, not the non-head shape (which is already shared by construction).
fn push_remove_duplicates_compound_pinned(out: &mut Vec<Word>, w: Word) {
    let allo = w.current_non_head().and_then(|nh| nh.root_allomorph);
    push_keep_longer(out, w, |a, b| {
        shape_duplicates(&a.shape, &b.shape)
            && b.current_non_head().and_then(|nh| nh.root_allomorph) == allo
    });
}

/// `push_remove_duplicates_compound_pinned` for an affixed non-head: the same root allomorph reached by different unapplied rules is a different reading.
fn push_remove_duplicates_compound_affixed(out: &mut Vec<Word>, w: Word) {
    push_keep_longer(out, w, |a, b| {
        shape_duplicates(&a.shape, &b.shape)
            && match (a.current_non_head(), b.current_non_head()) {
                (Some(x), Some(y)) => {
                    x.root_allomorph == y.root_allomorph && x.trail.same_slots(&y.trail)
                }
                _ => false,
            }
    });
}

// Compile-once cache — `crate::cache::RuleCache`'s allomorph/compounding slices.

/// One compounding subrule's precompiled matchers. A field is `None` iff its pattern failed to
/// compile; the runtime functions already treat a compile failure as "this subrule cannot apply",
/// so a cached `None` reproduces that exactly.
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

/// Build the compile-once cache for one compounding rule. `table` is the rule's own owning table,
/// already resolved once by the caller.
pub(crate) fn build_compound_cache(
    g: &Grammar,
    table: TableId,
    rule: &CompoundingRuleDef,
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
        affixed: affixed_non_head::build_plans(g, rule),
    }
}

/// One allomorph's precompiled matchers. Root allomorphs never populate these — only an
/// `AffixAllomorphDef` has an LHS and RHS to compile.
pub(crate) struct AllomorphLhsCache {
    pub(crate) synth_lhs: Option<(Fst, Vec<String>)>,
    pub(crate) ana_lhs: Option<(Fst, AnalysisLhs)>,
}

/// Build the LHS/RHS half of one affix allomorph's cache entry; the caller pairs it with the
/// environment-gate half. `table` must be the allomorph's own owning table — compiling against a
/// `TableId(0)` default here leaves the allomorph's pattern table-blind even when the environment
/// half is correct.
pub(crate) fn build_allomorph_lhs_cache(
    g: &Grammar,
    table: TableId,
    allo: &AffixAllomorphDef,
) -> AllomorphLhsCache {
    AllomorphLhsCache {
        synth_lhs: compile_parts(g, table, &allo.lhs, "p", true).ok(),
        ana_lhs: build_ana_affix_lhs(g, table, allo).ok(),
    }
}

pub(crate) fn record_syn_gate(
    g: &Grammar,
    ctx: Option<MRuleStatsCtx>,
    fs: pg_featstruct::FsId,
    passed: bool,
) {
    if let Some(ctx) = ctx {
        if !g.fs_interner.get(fs).is_empty() {
            ctx.stats.record_gate(
                ObjectKind::MorphRule,
                ctx.id.0,
                crate::stats::GateFeature::Syntactic(fs.0),
                passed,
            );
        }
    }
}

fn record_real_subsumption_gate(
    g: &Grammar,
    ctx: Option<MRuleStatsCtx>,
    fs: pg_featstruct::FsId,
    passed: bool,
) {
    if let Some(ctx) = ctx {
        if !g.fs_interner.get(fs).is_empty() {
            ctx.stats.record_gate(
                ObjectKind::MorphRule,
                ctx.id.0,
                crate::stats::GateFeature::RealizationalSubsumption(fs.0),
                passed,
            );
        }
    }
}

pub(crate) fn compound_gate(
    ctx: Option<MRuleStatsCtx>,
    test: &pg_grammar_model::model::MprSet,
    have: &pg_grammar_model::model::MprSet,
) -> bool {
    let passed = test.compound_match(have);
    if let Some(ctx) = ctx {
        for id in test.iter() {
            ctx.stats.record_gate(
                ObjectKind::MorphRule,
                ctx.id.0,
                crate::stats::GateFeature::CompoundMpr(id.0),
                passed,
            );
        }
    }
    passed
}

fn observed_syn_unifiable(
    g: &Grammar,
    ctx: Option<MRuleStatsCtx>,
    fs: pg_featstruct::FsId,
    have: &FeatureStruct,
) -> bool {
    let passed = is_unifiable(g.fs_interner.get(fs), have);
    record_syn_gate(g, ctx, fs, passed);
    passed
}

#[cfg(test)]
mod copy_prune_tests {
    use super::{has_repeated_part_action_group, OutputAction, PartRef, SimpleContext};

    #[test]
    fn repeated_part_scan_only_finds_duplicate_input_references() {
        assert!(!has_repeated_part_action_group(&[]));
        assert!(!has_repeated_part_action_group(&[
            OutputAction::Copy(PartRef::Input(0)),
            OutputAction::Copy(PartRef::Input(1)),
            OutputAction::Copy(PartRef::Head(0)),
            OutputAction::Copy(PartRef::Head(0)),
        ]));
        assert!(has_repeated_part_action_group(&[
            OutputAction::Copy(PartRef::Input(0)),
            OutputAction::Copy(PartRef::Input(0)),
        ]));
        let context = SimpleContext {
            nat_class: pg_grammar_model::model::NatClassId(0),
            vars: Vec::new(),
        };
        assert!(has_repeated_part_action_group(&[
            OutputAction::Copy(PartRef::Input(0)),
            OutputAction::Modify(PartRef::Input(0), context),
        ]));
    }
}

#[cfg(test)]
mod env_set_equal_tests {
    use super::env_set_equal;
    use pg_grammar_model::model::{
        EnvironmentDef, EnvironmentSource, NatClassId, Pattern, PatternNode, SimpleContext,
    };

    fn env(nat_class: u32, guid: &str) -> EnvironmentDef {
        let right = Pattern {
            nodes: vec![PatternNode::Context(SimpleContext {
                nat_class: NatClassId(nat_class),
                vars: Vec::new(),
            })],
        };
        let mut e = EnvironmentDef::new(true, None, Some(right));
        e.source = Some(EnvironmentSource {
            id: None,
            guid: Some(guid.to_string()),
            text: None,
        });
        e
    }

    /// C# `Allomorph._environments` is a `HashSet` compared with `SetEquals` (Allomorph.cs:14,102): a structurally equal duplicate under another guid collapses into one member.
    #[test]
    fn environment_lists_compare_as_sets_not_multisets() {
        let u = env(1, "u");
        let u_again = env(1, "u-prime");
        let q = env(2, "q");
        // Root allomorph A = {U, U', Q}, sibling S = {U}: not equal while Q is present.
        assert!(!env_set_equal(
            &[u.clone(), u_again.clone(), q.clone()],
            std::slice::from_ref(&u)
        ));
        // Deleting Q leaves A = {U, U'} against S = {U}: equal as sets.
        assert!(env_set_equal(
            &[u.clone(), u_again.clone()],
            std::slice::from_ref(&u)
        ));
        assert!(env_set_equal(
            std::slice::from_ref(&u),
            &[u.clone(), u_again.clone()]
        ));
        // Equal lengths but different multiplicities are still set-equal.
        assert!(env_set_equal(
            &[u.clone(), u_again.clone(), q.clone()],
            &[u.clone(), q.clone(), q.clone()]
        ));
        // A member missing on either side is unequal.
        assert!(!env_set_equal(
            &[u.clone(), u_again.clone()],
            &[u.clone(), q.clone()]
        ));
        assert!(env_set_equal(&[], &[]));
        assert!(!env_set_equal(&[], std::slice::from_ref(&u)));
    }
}
