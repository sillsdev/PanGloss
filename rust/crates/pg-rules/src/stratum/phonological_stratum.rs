//! The stratum's ordered phonological rules applied to one word.

use crate::cache::RuleCache;
use crate::stats::{PRuleStatsCtx, StatsCollector};
use crate::stratum::WordBudget;
use crate::trace::{TraceHandle, TraceSink};
use crate::word::Word;
use crate::{metathesis, rewrite};
use pg_grammar_model::model::{Grammar, PRuleId, StratumId};

/// The result of applying one stratum's ordered phonological rules to a single word.
///
/// A stopped fold has no output: its last shape is only an intermediate and must not be treated as
/// a completed surface. `work_steps` is the cumulative owner-budget measurement.
#[derive(Debug)]
pub struct PhonologyCascadeOutcome {
    pub output: Option<Word>,
    /// Rule identities whose budgeted invocation began, in authored order.
    pub visited_prule_ids: Vec<PRuleId>,
    /// Invoked rules that produced a shape; an empty result means the rule was visited but did not apply.
    pub applied_prule_ids: Vec<PRuleId>,
    pub capped: bool,
    pub timed_out: bool,
    pub work_steps: usize,
}

/// Apply only `stratum`'s authored phonological-rule order to `input`.
///
/// This is the shared owner fold used by ordinary stratum synthesis and by callers that already
/// have a resolved `Word` context. It intentionally does not run morphological rules, templates,
/// or final-template admission. Rule selection, first-result semantics, statistics, tracing, and
/// the shared work/deadline budget match the existing trailing phonological pass.
#[allow(clippy::too_many_arguments)]
pub fn synthesize_phonological_stratum_traced(
    g: &Grammar,
    stratum: StratumId,
    mut input: Word,
    cache: &RuleCache,
    budget: &WordBudget,
    stats: Option<&StatsCollector>,
    trace: &dyn TraceSink,
    parent: TraceHandle,
) -> PhonologyCascadeOutcome {
    let _work_scope = budget.enter();
    let sd = &g.strata[stratum.0 as usize];
    let rule_parent = input.trace.unwrap_or(parent);
    let mut visited_prule_ids = Vec::new();
    let mut applied_prule_ids = Vec::new();

    for &pid in &sd.prules {
        if budget.synthesis_over_budget() {
            break;
        }
        visited_prule_ids.push(pid);
        let prule_stats = stats.map(|stats| PRuleStatsCtx {
            stats,
            stratum,
            id: pid,
            direction: crate::stats::Direction::Synthesis,
        });
        let _phon_time = prule_stats.map(PRuleStatsCtx::time);
        if let Some(ctx) = prule_stats {
            ctx.record_attempt(input.shape.len() as u64);
        }
        let mut reordered_morphs = None;
        let mut anchor_keys = None;
        let mut span_keys = None;
        let result = match &g.prules[pid.0 as usize] {
            pg_grammar_model::model::PhonRuleDef::Rewrite(r) => {
                match rewrite::synthesis::synthesize_with_mpr_cached_traced_stats(
                    g,
                    pid,
                    r,
                    &input,
                    cache,
                    trace,
                    rule_parent,
                    prule_stats,
                ) {
                    Some(rewritten) => {
                        anchor_keys = rewritten.anchor_keys;
                        span_keys = rewritten.span_keys;
                        vec![rewritten.shape]
                    }
                    None => Vec::new(),
                }
            }
            pg_grammar_model::model::PhonRuleDef::Metathesis(r) => {
                match metathesis::synthesize_cached_traced(
                    g,
                    pid,
                    r,
                    &input,
                    cache.prule_metathesis(pid),
                    trace,
                    rule_parent,
                ) {
                    Some(applied) => {
                        reordered_morphs = Some((applied.morphs, applied.extras));
                        vec![applied.shape]
                    }
                    None => Vec::new(),
                }
            }
        };
        if let Some(ctx) = prule_stats {
            ctx.record_outcome(result.len() as u64);
        }
        if let Some(shape) = result.into_iter().next() {
            applied_prule_ids.push(pid);
            if input.track_rules() {
                input
                    .extras
                    .fired_rules_mut()
                    .push(crate::extras::FiredRule::Phonological { rule: pid });
            }
            if let Some(keys) = anchor_keys {
                if let Some(skeys) = span_keys {
                    input.note_rewrite_spans(&shape, &keys, &skeys, pid);
                }
                input.remap_morph_orders(input.shape.len(), &keys);
            }
            input.shape = shape;
            if let Some((morphs, extras)) = reordered_morphs {
                input.morphs = morphs;
                // Only the shape marks and stretched ends are carried, since the swap leaves pinned starts and the rest of the extras as they were.
                input
                    .extras
                    .set_shape_marks(extras.deleted_gaps().to_vec(), extras.bare_nodes().to_vec());
                input
                    .extras
                    .set_stretched_ends(extras.stretched_ends().to_vec());
                if let Some(marks) = extras.span_marks() {
                    *input.extras.span_marks_mut() = marks.clone();
                }
            }
            if let Some(recorder) = trace.mode().recorder() {
                input.trace = recorder.advance(input.trace);
            }
        }
    }

    let stopped = pg_fst::work::stopped();
    PhonologyCascadeOutcome {
        output: (!stopped).then_some(input),
        visited_prule_ids,
        applied_prule_ids,
        capped: budget.capped(),
        timed_out: budget.timed_out(),
        work_steps: budget.work_steps(),
    }
}
