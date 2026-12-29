//! Shortcuts for the gates: the analysis and synthesis entry points with the filters, cache, policy and trace left at their defaults unless a gate names one.

#![allow(dead_code)]

use pg_grammar_model::model::{Grammar, StratumId};
use pg_rules::cache::RuleCache;
use pg_rules::shared_values::SharedValues;
use pg_rules::stats::StatsCollector;
use pg_rules::stratum::{
    analyze_last_stratum, synthesize_stratum_traced_with_policy, AnalyzerConfig,
    FinalTemplateAnalysisPolicy, FinalTemplateSynthesisPolicy, NonHeadRootFilter, RuleFilter,
    StratumAnalysis, WordBudget,
};
use pg_rules::trace::{NoopSink, TraceHandle, TraceSink};
use pg_rules::Word;

/// What a gate overrides on `analysis_with`; everything left out is the entry point's default (no filters, no cache, default policy, no stats, no trace).
#[derive(Default)]
pub struct AnalysisOpts<'a> {
    pub non_head_root_filter: Option<NonHeadRootFilter<'a>>,
    pub rule_filter: Option<RuleFilter<'a>>,
    pub cache: Option<&'a RuleCache>,
    pub values: Option<&'a SharedValues>,
    pub policy: FinalTemplateAnalysisPolicy,
    pub stats: Option<&'a StatsCollector>,
    pub trace: Option<&'a dyn TraceSink>,
    pub parent: Option<TraceHandle>,
}

/// `input` analysed through `stratum` with every option at its default.
pub fn analysis_of(
    g: &Grammar,
    stratum: StratumId,
    input: Word,
    cfg: &AnalyzerConfig,
    budget: &WordBudget,
) -> StratumAnalysis {
    analysis_with(g, stratum, input, cfg, budget, AnalysisOpts::default())
}

/// `input` analysed through `stratum` with the given overrides, its candidate set built into words.
pub fn analysis_with(
    g: &Grammar,
    stratum: StratumId,
    input: Word,
    cfg: &AnalyzerConfig,
    budget: &WordBudget,
    opts: AnalysisOpts,
) -> StratumAnalysis {
    let default_values = SharedValues::default();
    analyze_last_stratum(
        g,
        stratum,
        input,
        cfg,
        opts.non_head_root_filter,
        opts.rule_filter,
        opts.cache,
        budget,
        opts.values.unwrap_or(&default_values),
        None,
        opts.policy,
        opts.stats,
        opts.trace.unwrap_or(&NoopSink),
        opts.parent.unwrap_or(TraceHandle::DUMMY),
        None,
    )
    .into_analysis()
}

/// `input` synthesized through `stratum` on an exact work allowance of `cap`, with no stats, trace or rule selector.
pub fn synthesis_of(
    g: &Grammar,
    stratum: StratumId,
    input: Word,
    cap: usize,
    cache: &RuleCache,
) -> Vec<Word> {
    synthesize_stratum_traced_with_policy(
        g,
        stratum,
        input,
        cache,
        &WordBudget::without_reserve(cap),
        FinalTemplateSynthesisPolicy::default(),
        None,
        None,
        &NoopSink,
        TraceHandle::DUMMY,
    )
}
