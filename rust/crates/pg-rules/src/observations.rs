//! Diagnostic observations at decisions in the ordinary HC evaluator.

use pg_grammar_model::model::{
    AllomorphId, LexEntryId, MRuleId, MprSet, PRuleId, StemNameId, StratumId, TableId, TemplateId,
};

use crate::trace::{EnvironmentResult, TraceHandle, TraceMode, TraceSink};
use crate::word::Word;

pub trait Recorder {
    fn record(&self, decision: Decision<'_>);

    fn advance(&self, parent: Option<TraceHandle>) -> Option<TraceHandle> {
        parent
    }

    /// Whether a compounding subrule should still gather the splits it drops; a recorder that keeps no more of them says no, so the gathering is skipped.
    fn wants_compound_stops(&self) -> bool {
        true
    }

    fn record_at(&self, _word: &Word, decision: Decision<'_>) {
        self.record(decision);
    }

    fn record_terminal(&self, word: &Word, decision: Decision<'_>) {
        self.record_at(word, decision);
    }

    fn merged(&self, _discarded: &Word, _retained: Option<TraceHandle>, _analysis: bool) {}

    fn accepted(&self, _word: &Word, _output: usize, _surface: &str) {}

    fn unobserved_terminal(&self, _word: &Word) {}
}

/// The clause that kept a path out of a template.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TemplateClause {
    /// The template needs a part of speech or features the word does not unify with.
    Syntactic,
    /// The word's root is partial.
    PartialRoot,
    /// The stratum enforces final-template ordering and the template is final but the word is not yet templated.
    FinalPolicy,
}

/// Why a path was abandoned without the grammar rejecting it: a resource ceiling stopped the search.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CutCause {
    /// The count or size of retained words or captures reached its ceiling.
    PathCap,
    /// The work-step allowance or the deadline was spent.
    Budget,
    /// A ceiling stopped the row and no site recorded which path it cut. Only the row writer produces it; it marks a missing site.
    Unattributed,
}

impl CutCause {
    /// The cause the stopped `budget` reports, or `None` while it still has allowance.
    pub fn of(budget: &pg_fst::work::WorkBudget) -> Option<Self> {
        if budget.word_capped() || budget.retained_capped() {
            Some(Self::PathCap)
        } else if budget.capped() || budget.timed_out() {
            Some(Self::Budget)
        } else {
            None
        }
    }

    /// The cause the active diagnostic budget reports, or `None` while it has allowance.
    pub fn active() -> Option<Self> {
        pg_fst::work::active_budget().and_then(|budget| Self::of(&budget))
    }
}

/// Record `decision` at `word` while the search still has allowance. Once a ceiling has stopped it, a
/// missing result can come from the ceiling rather than the grammar, so the path is recorded as cut instead.
pub fn record_or_cut(recorder: &dyn Recorder, word: &Word, decision: Decision<'_>) {
    match CutCause::active() {
        None => recorder.record_at(word, decision),
        Some(cause) => recorder.record_terminal(
            word,
            Decision::Cut {
                cause,
                stratum: word.stratum,
            },
        ),
    }
}

/// As `record_or_cut` for a decision that ends the word's path.
pub fn record_terminal_or_cut(recorder: &dyn Recorder, word: &Word, decision: Decision<'_>) {
    match CutCause::active() {
        None => recorder.record_terminal(word, decision),
        Some(cause) => recorder.record_terminal(
            word,
            Decision::Cut {
                cause,
                stratum: word.stratum,
            },
        ),
    }
}

pub struct ObservationTrace<'a>(pub &'a dyn Recorder);

impl TraceSink for ObservationTrace<'_> {
    fn is_tracing(&self) -> bool {
        false
    }

    fn mode(&self) -> TraceMode<'_> {
        TraceMode::Observe(self.0)
    }
}

#[derive(Clone, Copy)]
pub enum MprGateOwner {
    Allomorph(AllomorphId),
    CompoundSubrule { rule: MRuleId, subrule: usize },
    RewriteSubrule { rule: PRuleId, subrule: usize },
}

/// Owners pass established facts. Surface rendering is deferred until capture can use it.
#[derive(Clone, Copy)]
pub enum Decision<'a> {
    InvalidShape {
        table: TableId,
        spelling: &'a str,
    },
    LookupCompleted {
        stratum: StratumId,
        materialized: usize,
        root: Option<AllomorphId>,
        no_matches: bool,
    },
    LookupFeatures {
        entry: LexEntryId,
        candidate: AllomorphId,
        required: &'a pg_featstruct::FeatureStruct,
        actual: &'a pg_featstruct::FeatureStruct,
    },
    LookupMpr {
        candidate: AllomorphId,
        allomorph: AllomorphId,
        tested: &'a MprSet,
        actual: &'a MprSet,
        excluded: bool,
        group: Option<usize>,
    },
    LookupStemName {
        candidate: AllomorphId,
        rule: MRuleId,
        required: StemNameId,
        actual: Option<StemNameId>,
    },
    RootNotViable {
        stratum: StratumId,
    },
    RequiredSlotUnfilled {
        template: TemplateId,
        slot: usize,
        analysis: bool,
    },
    ApplicableTemplatesNotApplied {
        stratum: StratumId,
        template: Option<TemplateId>,
    },
    NonfinalTemplateLast {
        stratum: StratumId,
    },
    RemainingRulesInStratum {
        stratum: StratumId,
    },
    RemainingAnalyzedRules {
        stratum: StratumId,
        remaining: usize,
    },
    TemplateIneligible {
        template: TemplateId,
        clause: TemplateClause,
        analysis: bool,
    },
    OptionalSlotSkipped {
        template: TemplateId,
        slot: usize,
        analysis: bool,
    },
    FinalTemplatePolicy {
        rule: MRuleId,
        after_final: bool,
    },
    Environment {
        constraint_owner: AllomorphId,
        allomorph: AllomorphId,
        span: (u32, u32),
        alternatives: &'a [EnvironmentResult],
    },
    RewriteNoOutput {
        rule: PRuleId,
        analysis: bool,
    },
    MorphPatternNoMatch {
        allomorph: AllomorphId,
        table: TableId,
        analysis: bool,
    },
    /// A compounding subrule's analysis split first members off the word, and no root allomorph of the stratum matches `count` of them, so HermitCrab (`AnalysisCompoundingRule.cs:66`) drops those splits unseen; `examples` are the first few distinct first members.
    CompoundNonHeadNotRoot {
        rule: MRuleId,
        subrule: usize,
        table: TableId,
        count: usize,
        examples: &'a [pg_shape::Shape],
    },
    MprGate {
        owner: MprGateOwner,
        tested: &'a MprSet,
        actual: &'a MprSet,
        excluded: bool,
        group: Option<usize>,
    },
    BoundRoot {
        allomorph: AllomorphId,
    },
    /// An earlier-indexed allomorph of the same morpheme was eligible at the used allomorph's span, so the used one may not stand.
    AllomorphBlocked {
        blocked: AllomorphId,
        blocker: AllomorphId,
    },
    /// Synthesis stopped at an earlier allomorph whose input pattern matched, so the analysed allomorph was never tried.
    AllomorphBlockedAtSynthesis {
        blocked: AllomorphId,
        blocker: AllomorphId,
    },
    /// A resource ceiling abandoned the path; the grammar did not reject it.
    Cut {
        cause: CutCause,
        stratum: StratumId,
    },
    /// A validity gate with no dedicated reason rejected the word. `allomorph` owns the failed gate; a gate of the word itself has none and names its stratum.
    ValidityRejected {
        stratum: StratumId,
        allomorph: Option<AllomorphId>,
    },
    SurfaceMismatch {
        table: TableId,
        requested: &'a str,
        morphs: &'a [crate::word::MorphRecord],
        built: &'a dyn Fn(usize) -> Option<String>,
    },
}
