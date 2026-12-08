//! The end-to-end parse pipeline: segment → analyze (unapply) → lexical lookup → synthesize
//! (confirm) → validity/surface filter → dedup → signature. Analysis chains strata
//! surface→deepest; synthesis chains them deepest→surface. Ports C# `Morpher.ParseWord`.

use pg_rules::observations::{Decision, ObservationTrace, Recorder};
use std::cell::Cell;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use pg_featstruct::{FeatId, FeatureStruct, FeatureValue, FsId};
use pg_grammar_model::model::{
    AllomorphId, AllomorphOwner, Grammar, LexEntryId, MRuleId, MorphRuleDef, MorphemeId, MprSet,
    PatternNode, PhonRuleDef, StratumId,
};
use pg_rules::cache::RuleCache;
use pg_rules::canonical::Canonicals;
use pg_rules::required_slots::RequiredSlotLookahead;
use pg_rules::shape_feat::segment_with_features;
use pg_rules::stats::{Direction, OverlayPhase, ParserWork, StatsCollector};
use pg_rules::stratum::{AnalyzerConfig, NonHeadRootFilter};
use pg_rules::stratum::{FinalTemplateAnalysisPolicy, FinalTemplateSynthesisPolicy};
use pg_rules::trace::{
    FailureReason, NoopSink, TraceHandle, TraceNode, TraceSink, TraceSource, TraceType,
    TreeTraceSink,
};
use pg_rules::word::{MorphRecord, ResolvedRoot, RuntimeRoot, Word};
use pg_rules::word_set::WordSet;

use crate::alt_yield;
use crate::guess;
use crate::identity::AnalysisIdentity;
use crate::root_trie::{collect_lexical_patterns, EligibleNodes, RootAllomorphIndex};
use crate::{result_signature, surface, AnalysisProvenance, SuppliedRootOverlay, WordAnalysis};

fn consume_parser_work(
    stats: Option<&StatsCollector>,
    category: ParserWork,
    stratum: StratumId,
    direction: Direction,
) -> bool {
    stats.map_or_else(pg_fst::work::consume, |stats| {
        stats.consume_parser(category, stratum, direction)
    })
}

/// Record `w` as abandoned by the ceiling that stopped the search, so the path is never silently dropped.
fn record_cut(
    recorder: Option<&dyn pg_rules::observations::Recorder>,
    budget: &pg_rules::stratum::WordBudget,
    w: &Word,
) {
    if let (Some(recorder), Some(cause)) = (recorder, budget.cut_cause()) {
        recorder.record_terminal(
            w,
            Decision::Cut {
                cause,
                stratum: w.stratum,
            },
        );
    }
}

/// Record that the ceiling stopped the search before the stratum's next word was chosen, so no path holds the cut.
fn record_stratum_cut(
    recorder: Option<&dyn pg_rules::observations::Recorder>,
    budget: &pg_rules::stratum::WordBudget,
    stratum: StratumId,
) {
    if let (Some(recorder), Some(cause)) = (recorder, budget.cut_cause()) {
        recorder.record(Decision::Cut { cause, stratum });
    }
}

/// A last-analysed stratum with fewer output words than this is too small for its folded alternatives to matter, and is not asked the early root check.
const EARLY_ROOT_CHECK_WORDS: usize = 1024;

/// Default counted per-word parser-state allowance, in bytes.
pub const DEFAULT_WORD_MEM_CAP_BYTES: usize = 100 * 1024 * 1024;

/// The compiled parser for one grammar: the immutable grammar plus its per-stratum root-allomorph
/// tries (C# `Morpher`, built once, parses many words).
pub struct Morpher {
    g: Arc<Grammar>,
    final_template_facts: pg_grammar_model::model::FinalTemplatePruneFacts,
    always_enforce_final_templates: bool,
    prune_final_templates: bool,
    /// The output size from which the last-analysed stratum drops the alternatives of a word no root matches; `None` never does.
    early_root_check_from: Option<usize>,
    root_index: RootAllomorphIndex,
    /// Per (stratum, compounding rule's non-head syntactic requirement and productivity restriction): the trie nodes where a root the rule could keep ends, at or below. Built with the tries; read only by the compound prefix walk.
    non_head_eligible: std::collections::HashMap<(StratumId, FsId, MprSet), EligibleNodes>,
    overlay: Option<Arc<SuppliedRootOverlay>>,
    /// Every `IsPattern` root allomorph across every stratum, in document order; read only by guess.
    lexical_patterns: Vec<(AllomorphId, LexEntryId)>,
    /// Per-word work cap; `usize::MAX` means uncapped.
    work_cap: usize,
    /// Limit on one bounded generation run, work steps and seed choices alike; parsing never reads it.
    generation_cap: usize,
    /// `--word-timeout-ms`: independent wall-clock deadline alongside `work_cap`, needed because per-unit cost is not uniform.
    word_timeout: Option<Duration>,
    /// Ceiling on matcher capture state per word, in estimated bytes; `None` is unbounded.
    capture_cap: Option<usize>,
    word_mem_cap: Option<usize>,
    /// Every matcher this grammar's rules need, compiled once and shared read-only across `--threads=N` workers.
    cache: RuleCache,
    /// Drops lexical-lookup alternatives whose trail cannot pass a stem-name or MPR gate; `None` runs every alternative through synthesis.
    lookup_replay: Option<crate::lookup_replay::LookupReplay>,
    /// C#'s settable `Morpher.MaxStemCount`, starting from `Grammar::max_stem_count`; raising it stays bounded by the shared work cap and timeout.
    max_stem_count: u32,
    /// C# `Morpher.PruneDisagreeingCopies`; on by default, as in C#.
    prune_disagreeing_copies: bool,
    /// Machine `Morpher.RemoveRedundantDeletionUnapplications`; on by default, as in Machine's constructors.
    remove_redundant_deletion_unapplications: bool,
    /// C# `Morpher.RequiredSlotLookahead`; on by default, as in C#. `HC_RSL=off|shadow|on` overrides it for diagnostics.
    required_slot_lookahead: RequiredSlotLookahead,
    /// C# `Morpher.MergeEquivalentAnalyses`, starting from `Grammar::merge_equivalent_analyses`; tracing turns merging off regardless, as C# does.
    merge_equivalent_analyses: bool,
    /// The host's `guessRoot` argument, starting from `Grammar::guess_roots`; read only by `Self::project_parse_options`.
    guess_roots: bool,
}

/// Eligibility bits for each (stratum, requirement) pair a compounding rule of that stratum asks about; empty without compounding.
fn build_non_head_eligible(
    g: &Grammar,
    index: &RootAllomorphIndex,
) -> std::collections::HashMap<(StratumId, FsId, MprSet), EligibleNodes> {
    let mut out = std::collections::HashMap::new();
    for (si, sd) in g.strata.iter().enumerate() {
        let stratum = StratumId(si as u8);
        for &mrid in &sd.mrules {
            let pg_grammar_model::model::MorphRuleDef::Compounding(rule) =
                &g.mrules[mrid.0 as usize]
            else {
                continue;
            };
            let required = rule.non_head_required_syn_fs;
            let required_fs = g.fs_interner.get(required);
            // The rule's own restriction, and none: the second is what a recorded parse asks for to name the splits the first drops.
            let restrictions = [rule.non_head_prod_restrictions_mpr.clone(), MprSet::EMPTY];
            for prod in restrictions {
                if out.contains_key(&(stratum, required, prod.clone())) {
                    continue;
                }
                let mut verdict: std::collections::HashMap<LexEntryId, bool> =
                    std::collections::HashMap::new();
                let nodes = index.trie(stratum).eligible_nodes(&mut |le| {
                    *verdict.entry(le).or_insert_with(|| {
                        let entry = &g.entries[le.0 as usize];
                        pg_featstruct::is_unifiable(required_fs, g.fs_interner.get(entry.syn_fs))
                            && prod.compound_match(&entry.mpr)
                    })
                });
                out.insert((stratum, required, prod.clone()), nodes);
            }
        }
    }
    out
}

/// The lexicon as a compounding rule's non-head lookup: the root search with its per-word cache, and the prefix walk over the eligibility bits.
struct MorpherLookup<'m> {
    morpher: &'m Morpher,
    search_cache: &'m Mutex<crate::root_search_cache::RootSearchCache>,
}

impl pg_rules::stratum::NonHeadLookup for MorpherLookup<'_> {
    fn search(
        &self,
        st: StratumId,
        shape: &pg_shape::Shape,
        stats: Option<&pg_rules::stats::StatsCollector>,
    ) -> Vec<ResolvedRoot> {
        if let Some(stats) = stats {
            stats.record_root_index_attempt(st, shape.len() as u64);
        }
        pg_rules::branch_census::record_non_head_lookup(st, shape);
        self.morpher
            .search_roots(st, shape, stats, self.search_cache)
    }

    fn eligible_prefix_ends(
        &self,
        st: StratumId,
        non_head_required: FsId,
        non_head_prod: &MprSet,
        shape: &pg_shape::Shape,
    ) -> Option<Vec<bool>> {
        // Roots the grammar does not own, and the census that counts every lookup, need the search itself.
        if self.morpher.overlay.is_some() || pg_rules::branch_census::enabled() {
            return None;
        }
        let eligible =
            self.morpher
                .non_head_eligible
                .get(&(st, non_head_required, non_head_prod.clone()))?;
        self.morpher
            .root_index
            .eligible_prefix_ends(&self.morpher.g, st, shape, eligible)
    }

    fn prefix_roots(
        &self,
        st: StratumId,
        shape: pg_shape::Shape,
    ) -> Option<Box<dyn pg_rules::stratum::PrefixRoots + '_>> {
        // As `eligible_prefix_ends`: supplied roots and the census need the search itself.
        if self.morpher.overlay.is_some() || pg_rules::branch_census::enabled() {
            return None;
        }
        Some(Box::new(CachedPrefixRoots {
            morpher: self.morpher,
            shape,
            walks: None,
            stratum: st,
            search_cache: self.search_cache,
        }))
    }
}

/// One rule application's first-member walks behind the word's root search cache: each split is looked up and filled exactly as `search_roots` would, and only a miss steps a walk, which is made, with its one encoding of the shape, on the first miss.
struct CachedPrefixRoots<'m> {
    morpher: &'m Morpher,
    shape: pg_shape::Shape,
    walks: Option<crate::root_trie::PrefixRootWalks<'m>>,
    stratum: StratumId,
    search_cache: &'m Mutex<crate::root_search_cache::RootSearchCache>,
}

impl pg_rules::stratum::PrefixRoots for CachedPrefixRoots<'_> {
    fn roots_at(
        &mut self,
        start: usize,
        end: usize,
        key: &pg_shape::Shape,
    ) -> Option<Vec<ResolvedRoot>> {
        let cached = self
            .search_cache
            .lock()
            .expect("root cache poisoned")
            .get(self.stratum, key);
        let raw = match cached {
            Some(raw) => raw,
            None => {
                // The walk's roots and work at `end` are the search's on `key`, so the cache weighs and keeps the entry as it would have.
                let walks = self.walks.get_or_insert_with(|| {
                    self.morpher.root_index.prefix_root_walks(
                        &self.morpher.g,
                        self.stratum,
                        &self.shape,
                    )
                });
                let (roots, work) = walks.roots_and_work_at(start, end)?;
                let raw = roots.to_vec();
                self.search_cache
                    .lock()
                    .expect("root cache poisoned")
                    .insert(self.stratum, key, &raw, work);
                raw
            }
        };
        Some(
            raw.into_iter()
                .map(|(allo, entry)| ResolvedRoot::Grammar(allo, entry))
                .collect(),
        )
    }
}

type ParseSelection<'a> = (
    Option<&'a dyn Fn(LexEntryId) -> bool>,
    Option<pg_rules::stratum::RuleFilter<'a>>,
);

/// Shared instrumentation and hard limits for bounded synthesis across multiple derivations.
pub struct SynthesisBudget {
    work: pg_rules::stratum::WordBudget,
    candidate_cap: usize,
    candidates: Cell<usize>,
    candidates_capped: Cell<bool>,
}

impl SynthesisBudget {
    pub fn new(work_cap: usize, candidate_cap: usize, timeout: Duration) -> Self {
        Self {
            work: pg_rules::stratum::WordBudget::without_reserve(work_cap)
                .with_timeout(Some(timeout)),
            candidate_cap,
            candidates: Cell::new(0),
            candidates_capped: Cell::new(false),
        }
    }
    fn admit_candidate(&self) -> bool {
        if self.candidates.get() >= self.candidate_cap {
            self.candidates_capped.set(true);
            return false;
        }
        self.candidates.set(self.candidates.get() + 1);
        true
    }
    pub fn work_steps(&self) -> usize {
        self.work.work_steps()
    }
    pub fn candidates(&self) -> usize {
        self.candidates.get()
    }
    pub fn work_capped(&self) -> bool {
        self.work.capped()
    }
    pub fn candidate_capped(&self) -> bool {
        self.candidates_capped.get()
    }
    pub fn timed_out(&self) -> bool {
        self.work.timed_out()
    }
}

/// Why `Morpher::generate_words_bounded` stopped before visiting every seed chain.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GenerateWordsStopReason {
    /// The exact root/allomorph seed product is larger than the owner's finite allowance.
    SeedProductExceedsBudget { limit: usize },
    /// Lazy traversal or synthesis exhausted the shared generation allowance.
    WorkLimitReached { limit: usize },
    /// The configured per-word generation deadline expired.
    TimedOut,
}

/// Generated surfaces together with whether every authored seed chain was examined.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GenerateWordsOutcome {
    pub surfaces: Vec<String>,
    pub stop_reason: Option<GenerateWordsStopReason>,
    /// Seed choices admitted before synthesis, including root and non-head allomorph selections.
    pub seed_choices: usize,
    /// Work charged to the one generation allowance across seed selection and synthesis.
    pub work_units: usize,
}

impl std::fmt::Display for GenerateWordsStopReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::SeedProductExceedsBudget { limit } => write!(
                f,
                "allomorph seed product exceeds the finite {limit}-unit generation allowance"
            ),
            Self::WorkLimitReached { limit } => {
                write!(f, "generation reached its {limit}-unit work allowance")
            }
            Self::TimedOut => write!(f, "generation reached its configured deadline"),
        }
    }
}

/// Why a parse stopped before exhausting its search; each flag mirrors the `ParseOutcome` field of the same name.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StopReasons {
    pub capped: bool,
    pub capture_capped: bool,
    pub word_mem_capped: bool,
    pub invalid_shape: bool,
    pub timed_out: bool,
}

impl StopReasons {
    pub const fn any(self) -> bool {
        self.capped
            || self.capture_capped
            || self.word_mem_capped
            || self.invalid_shape
            || self.timed_out
    }

    pub const fn union(self, other: Self) -> Self {
        Self {
            capped: self.capped || other.capped,
            capture_capped: self.capture_capped || other.capture_capped,
            word_mem_capped: self.word_mem_capped || other.word_mem_capped,
            invalid_shape: self.invalid_shape || other.invalid_shape,
            timed_out: self.timed_out || other.timed_out,
        }
    }
}

impl ParseOutcome {
    pub const fn stop_reasons(&self) -> StopReasons {
        StopReasons {
            capped: self.capped,
            capture_capped: self.capture_capped,
            word_mem_capped: self.word_mem_capped,
            invalid_shape: self.invalid_shape,
            timed_out: self.timed_out,
        }
    }
}

/// The outcome of parsing one word.
pub struct ParseOutcome {
    /// Best observed rejection summaries, only for words without any analysis.
    pub partials: Vec<crate::PartialAnalysis>,
    /// The `(morpheme-id-join, surface)` pairs, one per surviving analysis, ready for
    /// `result_signature`. Empty = no analyses (signature `-`).
    pub analyses: Vec<(String, String)>,
    /// The numeric-id mirror of `analyses`: same length, same index correspondence, built from the
    /// same `Morpher::allomorphs_in_morph_order` traversal, so the two views of the morpheme
    /// sequence cannot drift. `pg-ffi` re-sorts both views together before encoding.
    pub structured: Vec<WordAnalysis>,
    /// Whether any search phase exhausted the shared work budget (partial results possible).
    pub capped: bool,
    /// Whether the capture-state ceiling (not the step cap) stopped the search; `capped` is also true then.
    pub capture_capped: bool,
    /// The per-word parser-state memory ceiling stopped the search.
    pub word_mem_capped: bool,
    /// The surface word did not segment (C# `InvalidShapeException` → batch status `SKIPPED`).
    pub invalid_shape: bool,
    /// Total work steps consumed by all search phases under the one work cap.
    pub work_steps: usize,
    /// Whether the independent `--word-timeout-ms` deadline fired for this word.
    pub timed_out: bool,
    /// True iff the guesser found these analyses: false whenever there are none, even if the guess
    /// branch ran. That branch runs only on a total normal-lexicon miss, so one flag describes
    /// every returned analysis and each `structured[i].guessed` mirrors it.
    pub guessed: bool,
    /// Diagnostic only, not part of any C# contract: synthesis candidates yielded before the
    /// validity/match gate, across both the normal loop and the guess branch. `structured.len()`
    /// is the accepted counterpart; 0 on both early returns, which synthesize nothing.
    pub candidates_generated: usize,
    /// This parse's cost counts, or `None` when the host did not turn cost measurement on.
    pub cost: Option<pg_cost::Counts>,
}

/// Forward surfaces produced for one stored analysis, with an explicit signal when tracing could
/// not finish every synthesis step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TracedSynthesisOutcome {
    pub surfaces: Vec<String>,
    pub incomplete_reason: Option<&'static str>,
    /// Explains when normal rendering lost spelling identity or remained ambiguous.
    pub renderer_notes: Vec<String>,
}

impl ParseOutcome {
    /// The batch signature (`BatchCommand.BuildSignature`): sorted, `;`-joined, `-` when empty.
    pub fn signature(&self) -> String {
        result_signature(&self.analyses)
    }
}

/// The no-analyses outcome: every counter/flag except `invalid_shape` is zero/false.
fn empty_outcome(invalid_shape: bool) -> ParseOutcome {
    ParseOutcome {
        partials: Vec::new(),
        analyses: Vec::new(),
        structured: Vec::new(),
        capped: false,
        capture_capped: false,
        word_mem_capped: false,
        invalid_shape,
        work_steps: 0,
        timed_out: false,
        guessed: false,
        candidates_generated: 0,
        cost: None,
    }
}

fn diagnostic_surface(
    grammar: &Grammar,
    word: &Word,
    trace: &TreeTraceSink,
) -> (String, Vec<String>) {
    let Some(stratum) = grammar.strata.get(word.stratum.0 as usize) else {
        return (
            String::new(),
            vec!["surface display limit: output stratum has no character table".to_string()],
        );
    };
    let Some(table) = grammar.char_tables.get(stratum.table.0 as usize) else {
        return (
            String::new(),
            vec![
                "surface display limit: output stratum character table is unavailable".to_string(),
            ],
        );
    };
    let ordinary = surface::to_plain_string(table, &word.shape, false);
    let mut notes = Vec::new();
    let mut spellings = std::collections::BTreeMap::new();
    for index in 0..word.shape.len() {
        if word.shape.kind(index) != pg_shape::NodeKind::Segment {
            continue;
        }
        let char_def = word.shape.char_def(index);
        if char_def == pg_shape::NO_CHAR_DEF || char_def as usize >= table.len() {
            continue;
        }
        if let Some(representation) = table
            .get(pg_grammar_model::chardef::CharDefId(char_def))
            .representations()
            .first()
        {
            spellings.insert(index, representation.clone());
        }
    }
    let Some(root) = trace.root() else {
        return (
            ordinary,
            vec!["surface display limit: the synthesis trace has no root".to_string()],
        );
    };
    let mut trace_nodes = Vec::new();
    collect_trace_nodes(trace, root, &mut trace_nodes);
    let mut found_output = false;
    let mut conflicting_spellings = std::collections::BTreeSet::new();
    for node in trace_nodes {
        if node.type_ != TraceType::PhonologicalRuleSynthesis {
            continue;
        }
        let TraceSource::PhonRule(rule_id) = node.source else {
            continue;
        };
        let (Some(input), Some(output)) = (node.input.as_ref(), node.output.as_ref()) else {
            continue;
        };
        if output.shape != word.shape {
            continue;
        }
        found_output = true;
        if input.shape.len() != output.shape.len() {
            notes.push(
                "surface display limit: an applied rule changed shape length and its output spellings could not be aligned".to_string(),
            );
            spellings.clear();
            continue;
        }
        let changed: Vec<_> = (0..output.shape.len())
            .filter(|&index| {
                input.shape.kind(index) == pg_shape::NodeKind::Segment
                    && output.shape.kind(index) == pg_shape::NodeKind::Segment
                    && output.shape.char_def(index) == pg_shape::NO_CHAR_DEF
                    && (input.shape.char_def(index) != output.shape.char_def(index)
                        || input.shape.node_lanes(index) != output.shape.node_lanes(index))
            })
            .collect();
        if changed.is_empty() {
            continue;
        }
        let Some((rule_table, rhs)) = exact_rewrite_rhs(grammar, rule_id, node.subrule_index)
        else {
            notes.push(
                "surface display limit: an applied rule changed an underspecified segment without a literal output spelling".to_string(),
            );
            continue;
        };
        if rule_table != stratum.table {
            notes.push(
                "surface display limit: the rule and output use different character tables, so the literal output spelling cannot be carried forward".to_string(),
            );
            continue;
        }
        if rhs.is_empty() || (rhs.len() != 1 && rhs.len() != changed.len()) {
            notes.push(
                "surface display limit: the applied rule's literal output cannot be aligned to every changed segment".to_string(),
            );
            continue;
        }
        for (index, target_id) in changed.iter().zip(rhs.iter().cycle()) {
            let representation = table
                .get(pg_grammar_model::chardef::CharDefId(*target_id))
                .representations()
                .first();
            let Some(representation) = representation else {
                notes.push(
                    "surface display limit: an applied rule's output phoneme has no representation"
                        .to_string(),
                );
                continue;
            };
            if conflicting_spellings.contains(index) {
                continue;
            }
            if spellings
                .get(index)
                .is_some_and(|existing| existing != representation)
            {
                spellings.remove(index);
                conflicting_spellings.insert(*index);
            } else {
                spellings.insert(*index, representation.clone());
            }
        }
    }
    if !conflicting_spellings.is_empty() {
        notes.push(
            "surface display limit: matching trace paths assign different literal spellings to the same output segment".to_string(),
        );
    }

    let (rendered, unresolved) = surface::to_diagnostic_string(table, &word.shape, &spellings);
    if !found_output && unresolved {
        notes.push(
            "surface display limit: the synthesis trace has no applied-rule snapshot for this final shape".to_string(),
        );
    }
    if rendered != ordinary {
        notes.push(format!(
            "the ordinary surface renderer displays {ordinary:?}; the finding uses the exact applied-rule spelling {rendered:?}"
        ));
    }
    if unresolved {
        notes.push(format!(
            "surface display limit: the rule trace leaves an ambiguous segment; its ordinary first-match rendering is {ordinary:?}"
        ));
    }
    (rendered, notes)
}

fn collect_trace_nodes(trace: &TreeTraceSink, current: TraceHandle, nodes: &mut Vec<TraceNode>) {
    let node = trace.node(current);
    nodes.push(node.clone());
    for child in node.children {
        collect_trace_nodes(trace, child, nodes);
    }
}

fn exact_rewrite_rhs(
    grammar: &Grammar,
    rule_id: pg_grammar_model::model::PRuleId,
    subrule_index: Option<i32>,
) -> Option<(pg_grammar_model::model::TableId, Vec<u32>)> {
    let subrule = match grammar.prules.get(rule_id.0 as usize)? {
        PhonRuleDef::Rewrite(rule) => rule.subrules.get(subrule_index? as usize)?,
        PhonRuleDef::Metathesis(_) => return None,
    };
    let table_id = grammar
        .strata
        .iter()
        .find(|stratum| stratum.prules.contains(&rule_id))?
        .table;
    let mut char_defs = Vec::new();
    for node in &subrule.rhs.nodes {
        match node {
            PatternNode::CharDef(id) => char_defs.push(id.0),
            PatternNode::Segments { shape, .. } => {
                for (_, kind, char_def, _) in shape.shape.interior() {
                    if kind == pg_shape::NodeKind::Segment {
                        if char_def == pg_shape::NO_CHAR_DEF {
                            return None;
                        }
                        char_defs.push(char_def);
                    }
                }
            }
            _ => return None,
        }
    }
    Some((table_id, char_defs))
}

/// Per-call parse knobs — C#'s per-call `guessRoot` parameter rather than a construction-time
/// flag, because callers toggle it per word. `#[non_exhaustive]`: future per-call knobs land here
/// instead of more `parse_word_*` method variants.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ParseOptions {
    /// C#'s `guessRoot`: when true AND the normal (real-lexicon) synthesis pass returns zero
    /// results, retry via the lexical-pattern guesser.
    pub guess_root: bool,
    /// Run the lexical guesser without consulting real or supplied root lookup. Intended for
    /// orchestration after an independently confirmed total lexical miss.
    pub guess_only: bool,
    /// Maximum rejection summaries, zero (disabled) through three.
    pub partials: u8,
    /// Track morph spans through synthesis so `Morpher::parse_word_morph_spans` can place each morph on the surface.
    pub morph_spans: bool,
    /// Record each rule synthesis applies so `Morpher::parse_word_reports` can name them per reading, in firing order.
    pub rules_fired: bool,
}

/// The opt-in per-reading reports of `Morpher::parse_word_reports`; a report not asked for is an empty vector, and one asked for is parallel to `ParseOutcome::structured`.
#[derive(Clone, Debug, Default)]
pub struct ReadingReports {
    /// Each reading's morph spans (`None` where no sound span answer exists), under `ParseOptions::morph_spans`.
    pub spans: Vec<Option<ParseSpans>>,
    /// The rules that fired in each reading's derivation, in firing order, under `ParseOptions::rules_fired`.
    pub rules_fired: Vec<Vec<FiredRule>>,
}

impl ParseOptions {
    pub fn with_partials(mut self, limit: u8) -> Self {
        assert!(limit <= 3, "partials must be between zero and three");
        self.partials = limit;
        self
    }

    /// Builder-style setter for `Self::guess_root` — `#[non_exhaustive]` blocks callers outside
    /// this crate from using struct-literal syntax (even with `..Default::default()`), so this is
    /// the public construction path.
    pub fn with_guess_root(mut self, guess_root: bool) -> Self {
        self.guess_root = guess_root;
        self
    }

    pub fn with_morph_spans(mut self, morph_spans: bool) -> Self {
        self.morph_spans = morph_spans;
        self
    }

    pub fn with_rules_fired(mut self, rules_fired: bool) -> Self {
        self.rules_fired = rules_fired;
        self
    }

    pub fn with_guess_only(mut self, guess_only: bool) -> Self {
        self.guess_only = guess_only;
        if guess_only {
            self.guess_root = true;
        }
        self
    }
}

impl Morpher {
    /// Build the parser: one root-allomorph trie per stratum (C# `Morpher` ctor, Morpher.cs:35-48).
    pub fn new(grammar: Arc<Grammar>, work_cap: usize) -> Self {
        let g: &Grammar = &grammar;
        let final_template_facts = g
            .final_template_prune_facts()
            .unwrap_or_else(|err| panic!("invalid Grammar for Morpher::new: {err}"));
        let root_index = RootAllomorphIndex::build(g);
        let non_head_eligible = build_non_head_eligible(g, &root_index);
        Morpher {
            g: Arc::clone(&grammar),
            final_template_facts,
            always_enforce_final_templates: g.always_enforce_final_templates,
            prune_final_templates: true,
            early_root_check_from: Some(EARLY_ROOT_CHECK_WORDS),
            root_index,
            non_head_eligible,
            overlay: None,
            lexical_patterns: collect_lexical_patterns(g),
            work_cap,
            generation_cap: work_cap,
            word_timeout: None,
            capture_cap: Some(pg_fst::work::DEFAULT_RETAINED_CAP_BYTES),
            word_mem_cap: Some(DEFAULT_WORD_MEM_CAP_BYTES),
            cache: RuleCache::build(g),
            lookup_replay: Some(crate::lookup_replay::LookupReplay::build(g)),
            max_stem_count: g.max_stem_count,
            prune_disagreeing_copies: true,
            remove_redundant_deletion_unapplications: true,
            required_slot_lookahead: match std::env::var("HC_RSL").as_deref() {
                Ok("off") => RequiredSlotLookahead::Off,
                Ok("shadow") => RequiredSlotLookahead::Shadow,
                _ => RequiredSlotLookahead::On,
            },
            merge_equivalent_analyses: g.merge_equivalent_analyses,
            guess_roots: g.guess_roots,
        }
    }

    pub(crate) fn grammar(&self) -> &Grammar {
        &self.g
    }

    pub(crate) fn rule_cache(&self) -> &RuleCache {
        &self.cache
    }

    pub fn new_with_overlay(
        g: Arc<Grammar>,
        work_cap: usize,
        overlay: Arc<SuppliedRootOverlay>,
    ) -> Self {
        let mut morpher = Self::new(g, work_cap);
        morpher.overlay = Some(overlay);
        morpher
    }

    /// Whether the parse sees roots the grammar does not own: a supplied-root overlay that adds or hides one.
    pub fn has_supplied_roots(&self) -> bool {
        self.overlay
            .as_ref()
            .is_some_and(|overlay| !overlay.is_empty())
    }

    fn search_roots(
        &self,
        stratum: StratumId,
        shape: &pg_shape::Shape,
        stats: Option<&pg_rules::stats::StatsCollector>,
        search_cache: &Mutex<crate::root_search_cache::RootSearchCache>,
    ) -> Vec<ResolvedRoot> {
        let mut roots = Vec::new();
        {
            let _root_index_time = stats.map(|stats| {
                stats.time_enter(
                    pg_rules::stats::ObjectKind::RootIndex,
                    stratum,
                    0,
                    pg_rules::stats::ALLOMORPH_NONE,
                    pg_rules::stats::Direction::Analysis,
                )
            });
            let cached = search_cache
                .lock()
                .expect("root cache poisoned")
                .get(stratum, shape);
            let raw = if let Some(cached) = cached {
                cached
            } else {
                let budget = pg_fst::work::active_budget();
                let before = budget.as_ref().map_or(0, |b| b.used());
                let raw = self.root_index.search(&self.g, stratum, shape);
                let search_work = budget.as_ref().map_or(0, |b| b.used() - before);
                search_cache.lock().expect("root cache poisoned").insert(
                    stratum,
                    shape,
                    &raw,
                    search_work,
                );
                raw
            };
            for (allo, entry) in raw {
                let authored_id = &self.g.entries[entry.0 as usize].authored_id;
                if !self
                    .overlay
                    .as_ref()
                    .is_some_and(|overlay| overlay.suppresses(authored_id))
                {
                    roots.push(ResolvedRoot::Grammar(allo, entry));
                }
            }
        }
        if let Some(overlay) = &self.overlay {
            if let Some(stats) = stats {
                stats.record_overlay_attempt(stratum, OverlayPhase::Search, shape.len() as u64);
            }
            let _overlay_time =
                stats.map(|stats| stats.time_overlay(stratum, OverlayPhase::Search));
            roots.extend(
                overlay
                    .search(&self.g, stratum, shape)
                    .into_iter()
                    .map(ResolvedRoot::Supplied),
            );
        }
        roots
    }

    /// Override whether final-template ordering is enforced even in strata with partial-rule
    /// rescue paths (C# `Morpher.AlwaysEnforceFinalTemplates`). Without this call the policy is
    /// the grammar's own `Grammar::always_enforce_final_templates`: FieldWorks
    /// `<HC><MakePartialsFinal>`, or `false`.
    pub fn with_always_enforce_final_templates(mut self, enforce: bool) -> Self {
        self.always_enforce_final_templates = enforce;
        self
    }

    /// Turns off the grammar-derived final-template pruning of analysis (on by default), for measuring what it saves; `with_always_enforce_final_templates(true)` still forces it.
    pub fn with_final_template_pruning(mut self, prune: bool) -> Self {
        self.prune_final_templates = prune;
        self
    }

    /// Turns off the early root check of the last-analysed stratum (on by default), so every folded alternative is kept until root lookup. The analyses, their order and the work are the same either way; the check holds less memory.
    pub fn with_early_root_lookup(mut self, early: bool) -> Self {
        self.early_root_check_from = early.then_some(EARLY_ROOT_CHECK_WORDS);
        self
    }

    /// Sets the output size from which the early root check is asked; without this call it waits until a word's search is large enough for the memory to matter.
    pub fn with_early_root_check_from(mut self, words: usize) -> Self {
        self.early_root_check_from = Some(words);
        self
    }

    /// Set the limit on one bounded generation run; without this call it equals the work cap given to `Self::new`.
    pub fn with_generation_cap(mut self, generation_cap: usize) -> Self {
        self.generation_cap = generation_cap;
        self
    }

    /// Bound the capture state one word's affix matching may hold at once (estimated bytes; `None` = unbounded). A word that reaches it stops with `ParseOutcome::capture_capped`.
    pub fn with_capture_cap(mut self, cap: Option<usize>) -> Self {
        self.capture_cap = cap;
        self
    }

    /// Bound retained per-word parser state in counted bytes; `None` disables this ceiling.
    pub fn with_word_mem_cap(mut self, cap: Option<usize>) -> Self {
        self.word_mem_cap = cap;
        self
    }

    /// Arm the independent per-word deadline, or leave it unarmed with `None`.
    pub fn with_word_timeout(mut self, timeout: Option<Duration>) -> Self {
        self.word_timeout = timeout;
        self
    }

    /// Override the compound stem cap (C#'s settable `Morpher.MaxStemCount`). Without this call the
    /// cap is the grammar's own `Grammar::max_stem_count`: FieldWorks `<HC><MaxRoots>`, or C#'s
    /// constructor default 2. Raising it cannot turn into an unbounded search — see
    /// `Self::max_stem_count`.
    pub fn with_max_stem_count(mut self, max_stem_count: u32) -> Self {
        self.max_stem_count = max_stem_count;
        self
    }

    /// The `MaxStemCount` this parser applies (the grammar's, or a `Self::with_max_stem_count` override).
    pub fn max_stem_count(&self) -> u32 {
        self.max_stem_count
    }

    /// The `AlwaysEnforceFinalTemplates` policy this parser applies.
    pub fn always_enforce_final_templates(&self) -> bool {
        self.always_enforce_final_templates
    }

    /// The `MergeEquivalentAnalyses` policy this parser applies to an untraced parse.
    pub fn merge_equivalent_analyses(&self) -> bool {
        self.merge_equivalent_analyses
    }

    /// The `DeletionReapplications` this parser applies, which only the grammar carries.
    pub fn deletion_reapplications(&self) -> u32 {
        self.g.deletion_reapplications
    }

    /// Override C# `Morpher.MergeEquivalentAnalyses`: fold analyses equivalent for every
    /// analysis-side rule into one canonical whose alternatives are expanded at lexical lookup.
    /// Without this call the policy is the grammar's own `Grammar::merge_equivalent_analyses`:
    /// FieldWorks `<HC><MergeAnalyses>`, or `true`. A traced parse never merges either way.
    pub fn with_merge_equivalent_analyses(mut self, merge: bool) -> Self {
        self.merge_equivalent_analyses = merge;
        self
    }

    /// Override whether the project's host guesses roots. Without this call it is the grammar's
    /// own `Grammar::guess_roots`: FieldWorks `<HC><GuessRoots>` (default `true`), or `false` for
    /// `<HermitCrabInput>` XML. Only `Self::project_parse_options` reads it; `Self::parse_word`
    /// never guesses, as C# `Morpher.ParseWord(word)` does not.
    pub fn with_guess_roots(mut self, guess: bool) -> Self {
        self.guess_roots = guess;
        self
    }

    /// Whether the project's host guesses roots (the grammar's setting, or a `Self::with_guess_roots` override).
    pub fn guess_roots(&self) -> bool {
        self.guess_roots
    }

    /// The per-call options the project's own host passes, as FieldWorks `HCParser` passes
    /// `guessRoot` to `Morpher.ParseWord`: `ParseOptions::guess_root` is `Self::guess_roots`.
    pub fn project_parse_options(&self) -> ParseOptions {
        ParseOptions::default().with_guess_root(self.guess_roots)
    }

    /// Machine `Morpher.RemoveRedundantDeletionUnapplications` (default `true`): a one-subrule rule that deletes one segment skips the analysis re-insertions another gap already builds, which drops the readings that exist only because an unrelated optional node added a position (`docs/divergences/140-redundant-deletion-unapplications.md`). `false` is exact Machine-before-#655 behaviour.
    pub fn with_remove_redundant_deletion_unapplications(mut self, on: bool) -> Self {
        self.remove_redundant_deletion_unapplications = on;
        self
    }

    /// Whether this parser prunes redundant deletion unapplications.
    pub fn remove_redundant_deletion_unapplications(&self) -> bool {
        self.remove_redundant_deletion_unapplications
    }

    /// Enable C# `Morpher.PruneDisagreeingCopies` behavior for repeated affix-process copies.
    pub fn with_prune_disagreeing_copies(mut self, prune: bool) -> Self {
        self.prune_disagreeing_copies = prune;
        self
    }

    /// Set C# `Morpher.RequiredSlotLookahead`: `Off`, `Shadow` (count only; see `pg_rules::required_slots::take_shadow`) or `On`.
    pub fn with_required_slot_lookahead(mut self, mode: RequiredSlotLookahead) -> Self {
        self.required_slot_lookahead = mode;
        self
    }

    /// Turns the analysis edge-segment prefilter on (the default) or off; it never changes an analysis, only matcher work.
    pub fn with_edge_prefilter(mut self, on: bool) -> Self {
        self.cache = self.cache.with_edge_prefilter(on);
        self
    }

    /// Turns the adjacent-rule MPR pair gate on (the default) or off; it never changes an analysis, only search work.
    pub fn with_mpr_pair_gate(mut self, on: bool) -> Self {
        self.cache = self.cache.with_mpr_pair_gate(on);
        self
    }

    /// Turns the rule-level edge index on or off independently of the allomorph prefilter.
    pub fn with_edge_index(mut self, on: bool) -> Self {
        self.cache = self.cache.with_edge_index(on);
        self
    }

    /// Turns the lookup-time stem-name and MPR replay on or off; it never changes an analysis.
    pub fn with_lookup_replay(mut self, on: bool) -> Self {
        self.lookup_replay = on.then(|| crate::lookup_replay::LookupReplay::build(&self.g));
        self
    }

    /// Feature-set operations the lookup replay has spent so far; 0 when it is off.
    pub fn lookup_replay_work(&self) -> u64 {
        self.lookup_replay.as_ref().map_or(0, |r| r.work())
    }

    /// Introspection: the lexical-pattern root allomorphs partitioned out of the trie
    /// (mirrors C#'s `_lexicalPatterns`), flat across all strata, document order. Read by the
    /// guess subsystem; also exposed so a gate test can pin the partition directly.
    #[inline]
    pub fn lexical_patterns(&self) -> &[(AllomorphId, LexEntryId)] {
        &self.lexical_patterns
    }

    /// Parse one surface word (C# `Morpher.ParseWord`, guessRoot = false). A thin wrapper over
    /// `Self::parse_word_opts`.
    pub fn parse_word(&self, word: &str) -> ParseOutcome {
        self.parse_word_opts(word, &ParseOptions::default())
    }

    /// `Morpher.ParseWord`'s full per-call surface, including the `guessRoot` parameter. A thin
    /// wrapper over `Self::parse_word_core` with a `NoopSink`.
    pub fn parse_word_opts(&self, word: &str, opts: &ParseOptions) -> ParseOutcome {
        let sink = NoopSink;
        self.parse_word_core(word, opts, &sink)
    }

    /// Run the ordinary evaluator with an observer and report the independent work stop.
    pub fn parse_word_observed(
        &self,
        word: &str,
        opts: &ParseOptions,
        recorder: &dyn Recorder,
    ) -> (ParseOutcome, bool) {
        let budget = self.word_budget();
        let outcome = self.parse_word_core_budgeted(
            word,
            opts,
            &ObservationTrace(recorder),
            (None, None),
            None,
            Some(&budget),
        );
        (outcome, budget.work_limit_reached())
    }

    /// The legacy tree trace emits the root and the rule cascade's descendant nodes.
    pub fn parse_word_traced(
        &self,
        word: &str,
        opts: &ParseOptions,
        trace: &dyn TraceSink,
    ) -> ParseOutcome {
        self.parse_word_core(word, opts, trace)
    }

    /// The single-word diagnostic entry point used by rich trace output. It runs the existing
    /// trace sink and stats collector in the same unmerged parse, so the tree, counters, and
    /// timings all describe one search rather than two independent replays. Pinned by
    /// `traced_stats_run_matches_separate_trace_and_stats_runs`.
    pub fn parse_word_traced_with_stats(
        &self,
        word: &str,
        opts: &ParseOptions,
        trace: &dyn TraceSink,
    ) -> (ParseOutcome, Vec<pg_rules::stats::StatsRow>) {
        let stats = pg_rules::stats::StatsCollector::new(&self.g);
        let outcome = self.parse_word_core_selected(word, opts, trace, None, None, Some(&stats));
        (outcome, stats.rows())
    }

    /// The restricted-analysis entry point: C#'s `LexEntrySelector`/`RuleSelector`, taken as
    /// per-call parameters rather than mutable instance state, so it is thread-safe by
    /// construction. `None` for either reproduces `Self::parse_word_opts`.
    pub fn parse_word_selected(
        &self,
        word: &str,
        opts: &ParseOptions,
        lex_entry_filter: Option<&dyn Fn(LexEntryId) -> bool>,
        rule_filter: Option<pg_rules::stratum::RuleFilter>,
    ) -> ParseOutcome {
        let sink = NoopSink;
        self.parse_word_core_selected(word, opts, &sink, lex_entry_filter, rule_filter, None)
    }

    /// A fresh word allowance using this parser's work, time and retained-memory limits.
    pub fn word_budget(&self) -> pg_rules::stratum::WordBudget {
        pg_rules::stratum::WordBudget::new(self.work_cap)
            .with_timeout(self.word_timeout)
            .with_retained_cap(self.capture_cap)
            .with_word_cap(self.word_mem_cap)
    }

    /// The configured per-word work cap (`usize::MAX` when unbounded).
    pub fn work_cap(&self) -> usize {
        self.work_cap
    }

    /// The configured per-word wall-clock allowance, if any.
    pub fn word_timeout(&self) -> Option<Duration> {
        self.word_timeout
    }

    /// Restricted searches sharing one word's allowance across confirmation groups.
    /// The outcome's work count is cumulative within `budget`.
    pub fn parse_word_selected_with_budget(
        &self,
        word: &str,
        opts: &ParseOptions,
        lex_entry_filter: Option<&dyn Fn(LexEntryId) -> bool>,
        rule_filter: Option<pg_rules::stratum::RuleFilter>,
        budget: &pg_rules::stratum::WordBudget,
    ) -> ParseOutcome {
        self.parse_word_core_budgeted(
            word,
            opts,
            &NoopSink,
            (lex_entry_filter, rule_filter),
            None,
            Some(budget),
        )
    }

    /// `Self::parse_word_selected`'s traced sibling, on exactly the selector-restricted path
    /// `pg_foma::confirm` uses: it lets a caller classify WHY a restricted reparse produced no
    /// match — a validity-gate `FailureReason` versus no derivation at all.
    pub fn parse_word_selected_traced(
        &self,
        word: &str,
        opts: &ParseOptions,
        trace: &dyn TraceSink,
        lex_entry_filter: Option<&dyn Fn(LexEntryId) -> bool>,
        rule_filter: Option<pg_rules::stratum::RuleFilter>,
    ) -> ParseOutcome {
        self.parse_word_core_selected(word, opts, trace, lex_entry_filter, rule_filter, None)
    }

    /// `Self::parse_word_opts` plus a per-word `--stats` collector: gated collection, opt-in via
    /// this separate entry point so every other caller pays nothing. Returns the ordinary outcome
    /// alongside the collector's drained rows for a later task to persist.
    pub fn parse_word_with_stats(
        &self,
        word: &str,
        opts: &ParseOptions,
    ) -> (ParseOutcome, Vec<pg_rules::stats::StatsRow>) {
        let (outcome, rows, _prunes) = self.parse_word_with_stats_and_prunes(word, opts);
        (outcome, rows)
    }

    /// Stats-enabled parse returning both ordinary rows and actual final-template prune effects.
    pub fn parse_word_with_stats_and_prunes(
        &self,
        word: &str,
        opts: &ParseOptions,
    ) -> (
        ParseOutcome,
        Vec<pg_rules::stats::StatsRow>,
        Vec<pg_rules::stats::PruneRow>,
    ) {
        let (outcome, rows, prunes, _) = self.parse_word_with_gate_stats(word, opts);
        (outcome, rows, prunes)
    }

    /// Stats-enabled parse with the feature predicates actually evaluated by this search.
    pub fn parse_word_with_gate_stats(
        &self,
        word: &str,
        opts: &ParseOptions,
    ) -> (
        ParseOutcome,
        Vec<pg_rules::stats::StatsRow>,
        Vec<pg_rules::stats::PruneRow>,
        Vec<pg_rules::stats::GateRow>,
    ) {
        let (outcome, _, rows, prunes, gates) = self.parse_word_with_gate_stats_reports(word, opts);
        (outcome, rows, prunes, gates)
    }

    /// `Self::parse_word_with_gate_stats` plus the per-reading reports the options ask for.
    #[allow(clippy::type_complexity)]
    pub fn parse_word_with_gate_stats_reports(
        &self,
        word: &str,
        opts: &ParseOptions,
    ) -> (
        ParseOutcome,
        ReadingReports,
        Vec<pg_rules::stats::StatsRow>,
        Vec<pg_rules::stats::PruneRow>,
        Vec<pg_rules::stats::GateRow>,
    ) {
        let stats = pg_rules::stats::StatsCollector::new(&self.g);
        let (outcome, reports) =
            self.parse_word_core_spans(word, opts, &NoopSink, (None, None), Some(&stats), None);
        (
            outcome,
            reports,
            stats.rows(),
            stats.prune_rows(),
            stats.gate_rows(),
        )
    }

    /// Shared body behind `Self::parse_word_opts`/`Self::parse_word_traced`; every trace call here must be guarded by `trace.is_tracing()`, since `NoopSink` panics otherwise.
    fn parse_word_core(
        &self,
        word: &str,
        opts: &ParseOptions,
        trace: &dyn TraceSink,
    ) -> ParseOutcome {
        self.parse_word_core_selected(word, opts, trace, None, None, None)
    }

    /// `Self::parse_word_unmetered` plus this parse's cost counts; every entry point passes through here.
    fn parse_word_core_selected(
        &self,
        word: &str,
        opts: &ParseOptions,
        trace: &dyn TraceSink,
        lex_entry_filter: Option<&dyn Fn(LexEntryId) -> bool>,
        rule_filter: Option<pg_rules::stratum::RuleFilter>,
        stats: Option<&pg_rules::stats::StatsCollector>,
    ) -> ParseOutcome {
        self.parse_word_core_budgeted(
            word,
            opts,
            trace,
            (lex_entry_filter, rule_filter),
            stats,
            None,
        )
    }

    /// `Self::parse_word_opts` plus the opt-in per-reading reports `opts` asks for (`ReadingReports`), each parallel to `structured`.
    pub fn parse_word_reports(
        &self,
        word: &str,
        opts: &ParseOptions,
    ) -> (ParseOutcome, ReadingReports) {
        self.parse_word_core_spans(word, opts, &NoopSink, (None, None), None, None)
    }

    fn parse_word_core_budgeted(
        &self,
        word: &str,
        opts: &ParseOptions,
        trace: &dyn TraceSink,
        selection: ParseSelection<'_>,
        stats: Option<&pg_rules::stats::StatsCollector>,
        budget: Option<&pg_rules::stratum::WordBudget>,
    ) -> ParseOutcome {
        self.parse_word_core_spans(word, opts, trace, selection, stats, budget)
            .0
    }

    fn parse_word_core_spans(
        &self,
        word: &str,
        opts: &ParseOptions,
        trace: &dyn TraceSink,
        selection: ParseSelection<'_>,
        stats: Option<&pg_rules::stats::StatsCollector>,
        budget: Option<&pg_rules::stratum::WordBudget>,
    ) -> (ParseOutcome, ReadingReports) {
        let meter = pg_cost::Meter::start();
        let fresh_budget = budget.is_none().then(|| self.word_budget());
        let budget = budget.or(fresh_budget.as_ref()).expect("word budget");
        let work_before = budget.work_steps();
        let partials = (opts.partials != 0).then(|| pg_rules::partials::enter(opts.partials));
        let (mut outcome, reports) =
            self.parse_word_unmetered(word, opts, trace, selection, stats, budget);
        outcome.cost =
            meter.map(|meter| meter.finish(outcome.work_steps.saturating_sub(work_before)));
        if let Some(scope) = partials {
            let rejections = scope.finish();
            if outcome.analyses.is_empty() {
                outcome.partials = rejections
                    .into_iter()
                    .map(crate::PartialAnalysis::from_rejection)
                    .collect();
            }
        }
        (outcome, reports)
    }

    /// The shared implementation, run without the cost meter; `Self::parse_word_core_selected` wraps it with one.
    fn parse_word_unmetered(
        &self,
        word: &str,
        opts: &ParseOptions,
        trace: &dyn TraceSink,
        selection: ParseSelection<'_>,
        stats: Option<&pg_rules::stats::StatsCollector>,
        budget: &pg_rules::stratum::WordBudget,
    ) -> (ParseOutcome, ReadingReports) {
        let (lex_entry_filter, rule_filter) = selection;
        let g = self.g.as_ref();
        let n = g.strata.len();
        if n == 0 {
            return (empty_outcome(false), ReadingReports::default());
        }
        let surface_stratum = StratumId((n - 1) as u8);
        let surface_table = &g.char_tables[g.strata[surface_stratum.0 as usize].table.0 as usize];

        let values = pg_rules::shared_values::SharedValues::default();
        let _work_scope = budget.enter();
        for _ in word.chars() {
            if !budget.analysis_unit() {
                // The word is not yet segmented, so no path exists to hang the cut on; the row itself is cut.
                if let (Some(recorder), Some(cause)) = (trace.mode().recorder(), budget.cut_cause())
                {
                    recorder.record(Decision::Cut {
                        cause,
                        stratum: surface_stratum,
                    });
                }
                let mut outcome = empty_outcome(false);
                outcome.capped = budget.capped();
                outcome.capture_capped = budget.capture_capped();
                outcome.word_mem_capped = budget.word_capped();
                outcome.timed_out = budget.timed_out();
                outcome.work_steps = budget.work_steps();
                return (outcome, ReadingReports::default());
            }
        }

        let trace_mode = trace.mode();
        let tree_tracing = trace_mode.is_tree();
        let recorder = trace_mode.recorder();
        // 1. Segment the surface word against the surface stratum's table (Morpher.cs:115).
        let shape = match segment_with_features(g, surface_table, word) {
            Ok(s) => s,
            Err(_) => {
                if let Some(recorder) = recorder {
                    recorder.record(Decision::InvalidShape {
                        table: g.strata[surface_stratum.0 as usize].table,
                        spelling: word,
                    });
                }
                let mut outcome = empty_outcome(true);
                outcome.capped = budget.capped();
                outcome.capture_capped = budget.capture_capped();
                outcome.word_mem_capped = budget.word_capped();
                outcome.timed_out = budget.timed_out();
                outcome.work_steps = budget.work_steps();
                return (outcome, ReadingReports::default());
            }
        };
        let mut input = Word::new(shape, surface_stratum);
        input.set_collect_partials(opts.partials != 0);
        input.set_track_spans(opts.morph_spans);
        input.set_track_rules(opts.rules_fired);
        let search_cache = Mutex::new(crate::root_search_cache::RootSearchCache::new(n));

        // `input.trace` carries the handle through every clone, so gates below find their ancestor via `w.trace`.
        let root = if tree_tracing {
            let h = trace.analyze_word(&input);
            input.trace = Some(h);
            h
        } else {
            if let Some(recorder) = recorder {
                input.trace = recorder.advance(None);
            }
            TraceHandle::DUMMY
        };

        // PORT-CORRESPONDENCE: `AnalysisStratumRule.Apply` merges only when `MergeEquivalentAnalyses && !IsTracing`.
        let cfg = AnalyzerConfig {
            merge_equivalent: self.merge_equivalent_analyses && !tree_tracing,
            max_unapplications: 0,
            max_stem_count: self.max_stem_count,
            prune_disagreeing_copies: self.prune_disagreeing_copies,
            remove_redundant_deletion_unapplications: self.remove_redundant_deletion_unapplications,
            required_slot_lookahead: self.required_slot_lookahead,
        };
        // Closure lives here because `pg-parse` owns `RootAllomorphIndex` and `pg-rules` cannot depend on `pg-parse`.
        let lookup = MorpherLookup {
            morpher: self,
            search_cache: &search_cache,
        };
        let filter: NonHeadRootFilter = &lookup;
        // One set per analysed stratum, in the order the strata ran.
        let mut results: Vec<Canonicals> = Vec::new();
        // Stratum 0 is analysed last and its outputs feed no other stratum, so a word of it that no root matches is never read again. Not where something does read such a word: a trace, the root guesser, and the census and alternative-yield diagnostics.
        let early_lookup = self.early_root_check_from.is_some()
            && !tree_tracing
            && !opts.guess_only
            && !(opts.guess_root && !self.lexical_patterns.is_empty())
            && !pg_rules::branch_census::enabled()
            && !alt_yield::enabled();
        // Within this call the check depends only on shape and stratum, and many states of a word share a shape.
        let root_answers = std::cell::RefCell::new(crate::root_answers::RootAnswers::new(
            StratumId(0),
            pg_fst::work::active_budget(),
        ));
        let has_root = |created: &Word| self.has_root(created, lex_entry_filter, &root_answers);
        // The stratum's candidates: the surface word first, then the previous admitted stratum's outputs, which are the last set of `results`. A word's key holds its stratum and every output of a stratum carries that stratum, so a stratum's outputs never meet an earlier stratum's and each stratum's set dedups on its own.
        let census = pg_rules::branch_census::enabled();
        let census_t0 =
            census.then(|| (pg_rules::branch_census::Timer::start(), budget.work_steps()));
        for s in (0..n).rev() {
            // A rejected stratum must not reassign `inputs`: the next stratum still gets the same candidates, and the rejected one contributes nothing to `results`.
            let stratum_ref = pg_rules::stratum::RuleRef::Stratum(StratumId(s as u8));
            if rule_filter.is_some_and(|f| !f(stratum_ref)) {
                continue;
            }
            if budget.analysis_exhausted() {
                record_stratum_cut(recorder, budget, StratumId(s as u8));
                break;
            }
            let inputs = results.last();
            let mut outputs = Canonicals::default();
            for at in 0..inputs.map_or(1, Canonicals::len) {
                if budget.analysis_exhausted() {
                    record_stratum_cut(recorder, budget, StratumId(s as u8));
                    break;
                }
                if !consume_parser_work(
                    stats,
                    ParserWork::StratumTransition,
                    StratumId(s as u8),
                    Direction::Analysis,
                ) {
                    record_stratum_cut(recorder, budget, StratumId(s as u8));
                    break;
                }
                let w = match inputs {
                    Some(inputs) => inputs.word(at),
                    None => input.clone(),
                };
                // `w.trace.unwrap_or(root)` is the resolved-cursor idiom used throughout; an untraced parse pays nothing since `tree_tracing` is false.
                let node_parent = w.trace.unwrap_or(root);
                let enforce = self.always_enforce_final_templates
                    || (self.prune_final_templates
                        && self.final_template_facts.default_prune_enabled()[s]);
                let policy = FinalTemplateAnalysisPolicy {
                    enforce,
                    all_templates_final: self.final_template_facts.all_templates_final()[s],
                };
                let res = pg_rules::stratum::analyze_last_stratum(
                    g,
                    StratumId(s as u8),
                    w,
                    &cfg,
                    Some(filter),
                    rule_filter,
                    Some(&self.cache),
                    budget,
                    &values,
                    policy,
                    stats,
                    trace,
                    node_parent,
                    self.early_root_check_from
                        .filter(|_| early_lookup && s == 0)
                        .map(|from_words| pg_rules::stratum::RootGate {
                            has_root: &has_root,
                            from_words,
                        }),
                );
                assert!(
                    res.words
                        .strata()
                        .all(|stratum| stratum == StratumId(s as u8)),
                    "a stratum's output carries that stratum"
                );
                if outputs.is_empty() {
                    // The first candidate's outputs are already a deduped set in output order, so they are taken as they stand, buffer and index.
                    outputs = res.words;
                    continue;
                }
                // With stats, a word another candidate already gave adds its applied phonological rules to the held word's.
                if let Some(recorder) = recorder {
                    outputs.absorb_observed(res.words, stats.is_some(), recorder);
                } else {
                    outputs.absorb(res.words, stats.is_some());
                }
            }
            if outputs.is_empty() {
                break;
            }
            let prior_capacity = results.capacity();
            results.push(outputs);
            if results.capacity() != prior_capacity {
                pg_cost::discount_bytes(
                    results.capacity() * std::mem::size_of::<pg_fst::work::WordMemory>(),
                );
            }
        }
        if let Some((t0, work0)) = census_t0 {
            pg_rules::branch_census::record_analysis_phase(
                (budget.work_steps() - work0) as u64,
                t0.ns(),
            );
        }

        // Per analysis candidate: lexical lookup → synthesis pipeline → filter (C# `Morpher.Synthesize`).
        let mut candidates_generated: usize = 0;
        let mut matches: WordSet = WordSet::default();
        if !opts.guess_only {
            for aw in results.iter().flat_map(Canonicals::words) {
                let aw = &aw;
                if opts.partials != 0 {
                    self.prepare_partial_seed(aw, &aw.trail);
                }
                let dispatch_ok = {
                    let _owner = stats.map(|stats| {
                        stats.time_enter(
                            pg_rules::stats::ObjectKind::RootIndex,
                            aw.stratum,
                            0,
                            pg_rules::stats::ALLOMORPH_NONE,
                            pg_rules::stats::Direction::Analysis,
                        )
                    });
                    pg_fst::work::consume()
                };
                if !dispatch_ok {
                    record_cut(recorder, budget, aw);
                    break;
                }
                // `HC_ALT_YIELD=1`: this canonical's stashed alternatives count (docs/research/alt-yield.md).
                alt_yield::record_canonical(aw.alternatives.len());
                let census_node = census.then(|| {
                    (
                        pg_rules::branch_census::node(aw),
                        pg_rules::branch_census::Timer::start(),
                        budget.work_steps(),
                    )
                });
                let looked_up = self.lexical_lookup_filtered(
                    aw,
                    lex_entry_filter,
                    trace,
                    trace_mode,
                    root,
                    stats,
                    &search_cache,
                    budget,
                );
                if looked_up.is_empty() {
                    self.record_no_root(stats, aw);
                }
                let census_syn = census_node.map(|(node, t0, work0)| {
                    pg_rules::branch_census::charge_lookup(
                        node,
                        aw.stratum,
                        &aw.shape,
                        !looked_up.is_empty(),
                        (budget.work_steps() - work0) as u64,
                        t0.ns(),
                    );
                    (
                        node,
                        pg_rules::branch_census::Timer::start(),
                        budget.work_steps(),
                    )
                });
                let mut aw_matched = false;
                for syn_word in looked_up {
                    if !consume_parser_work(
                        stats,
                        ParserWork::CandidateExpansion,
                        syn_word.stratum,
                        Direction::Synthesis,
                    ) {
                        record_cut(recorder, budget, &syn_word);
                        break;
                    }
                    // Recovers the shape-equivalent candidates `merge_equivalent` folded away; skipping this loses real analyses whenever merging is on (the default).
                    let expanded = recorder.map_or_else(
                        || syn_word.expand_alternatives(),
                        |recorder| syn_word.expand_alternatives_observed(recorder),
                    );
                    alt_yield::record_expansion(expanded.len());
                    for alt in expanded {
                        if opts.partials != 0 {
                            self.prepare_partial_seed(aw, &alt.trail);
                        }
                        if !consume_parser_work(
                            stats,
                            ParserWork::CandidateExpansion,
                            alt.stratum,
                            Direction::Synthesis,
                        ) {
                            record_cut(recorder, budget, &alt);
                            break;
                        }
                        if !tree_tracing
                            && self
                                .lookup_replay
                                .as_ref()
                                .is_some_and(|replay| !replay.is_feasible(g, &alt, stats, recorder))
                        {
                            if budget.search_stopped() {
                                record_cut(recorder, budget, &alt);
                            } else if let Some(recorder) = recorder {
                                recorder.unobserved_terminal(&alt);
                            }
                            continue;
                        }
                        let seed = recorder.map(|_| alt.clone());
                        let produced = self.synthesis_pipeline_selected_with_policy(
                            alt,
                            trace,
                            root,
                            rule_filter,
                            budget,
                            stats,
                            FinalTemplateSynthesisPolicy {
                                always_enforce: self.always_enforce_final_templates,
                            },
                            None,
                        );
                        if let Some(seed) = seed.filter(|_| produced.is_empty()) {
                            if budget.search_stopped() {
                                record_cut(recorder, budget, &seed);
                            }
                        }
                        for vw in produced {
                            if pg_fst::work::stopped() {
                                record_cut(recorder, budget, &vw);
                                break;
                            }
                            candidates_generated += 1;
                            if !self.is_word_valid_traced_with_stats(&vw, trace, root, stats) {
                                if pg_fst::work::stopped() {
                                    record_cut(recorder, budget, &vw);
                                }
                                continue;
                            }
                            if !self.is_match_traced(&vw, word, trace, root, stats) {
                                self.record_surface_mismatch(stats, &vw);
                                continue;
                            }
                            if pg_fst::work::stopped() {
                                record_cut(recorder, budget, &vw);
                                break;
                            }
                            self.commit_uses(stats, &vw);
                            if alt_yield::enabled() {
                                if let Ok(id) = AnalysisIdentity::project(
                                    &self.structured_analysis(&vw, false),
                                    g,
                                ) {
                                    alt_yield::record_identity(id);
                                }
                            }
                            aw_matched = true;
                            insert_candidate(&mut matches, vw, stats.is_some(), recorder);
                        }
                    }
                }
                if let Some((node, t0, work0)) = census_syn {
                    pg_rules::branch_census::charge_synthesis(
                        node,
                        (budget.work_steps() - work0) as u64,
                        t0.ns(),
                        aw_matched,
                    );
                }
            }
        }

        // Guess branch: only on a total miss of the normal path, only when the caller opted in, and only when a lexical pattern exists to guess from (without one C#'s `LexicalGuess` yields nothing); reuses `results.values()` with no re-analysis.
        let (ordered_matches, guessed): (Vec<Word>, bool) =
            if opts.guess_root && matches.is_empty() && !self.lexical_patterns.is_empty() {
                let mut guess_matches: Vec<Word> = Vec::new();
                for aw in results.iter().flat_map(Canonicals::words) {
                    let aw = &aw;
                    if opts.partials != 0 {
                        self.prepare_partial_seed(aw, &aw.trail);
                    }
                    if !consume_parser_work(
                        stats,
                        ParserWork::CandidateExpansion,
                        aw.stratum,
                        Direction::Analysis,
                    ) {
                        record_cut(recorder, budget, aw);
                        break;
                    }
                    if let Some(stats) = stats {
                        stats.record_guesser_attempt(aw.stratum, aw.shape.len() as u64);
                    }
                    // `HC_ALT_YIELD=1`: this canonical's stashed alternatives count (docs/research/alt-yield.md).
                    alt_yield::record_canonical(aw.alternatives.len());
                    // C#'s `.Distinct()` here is a documented no-op (fresh clones, no `Equals` override), so consuming `guess::lexical_guess`'s output directly is faithful.
                    let guessed_words = {
                        let _guesser_time = stats.map(|stats| {
                            stats.time_enter(
                                pg_rules::stats::ObjectKind::Guesser,
                                aw.stratum,
                                0,
                                pg_rules::stats::ALLOMORPH_NONE,
                                pg_rules::stats::Direction::Analysis,
                            )
                        });
                        guess::lexical_guess(g, &self.lexical_patterns, aw, trace, root)
                    };
                    for synthesis_word in guessed_words {
                        if !consume_parser_work(
                            stats,
                            ParserWork::CandidateExpansion,
                            synthesis_word.stratum,
                            Direction::Synthesis,
                        ) {
                            record_cut(recorder, budget, &synthesis_word);
                            break;
                        }
                        let expanded = recorder.map_or_else(
                            || synthesis_word.expand_alternatives(),
                            |recorder| synthesis_word.expand_alternatives_observed(recorder),
                        );
                        alt_yield::record_expansion(expanded.len());
                        for alt in expanded {
                            if opts.partials != 0 {
                                self.prepare_partial_seed(aw, &alt.trail);
                            }
                            if !consume_parser_work(
                                stats,
                                ParserWork::CandidateExpansion,
                                alt.stratum,
                                Direction::Synthesis,
                            ) {
                                record_cut(recorder, budget, &alt);
                                break;
                            }
                            let seed = recorder.map(|_| alt.clone());
                            let produced = self.synthesis_pipeline_traced(
                                alt,
                                trace,
                                root,
                                budget,
                                stats,
                                FinalTemplateSynthesisPolicy {
                                    always_enforce: self.always_enforce_final_templates,
                                },
                            );
                            if let Some(seed) = seed.filter(|_| produced.is_empty()) {
                                if budget.search_stopped() {
                                    record_cut(recorder, budget, &seed);
                                }
                            }
                            for vw in produced {
                                if pg_fst::work::stopped() {
                                    record_cut(recorder, budget, &vw);
                                    break;
                                }
                                candidates_generated += 1;
                                if self.is_word_valid_traced_with_stats(&vw, trace, root, stats)
                                    && self.is_match_traced(&vw, word, trace, root, stats)
                                {
                                    if alt_yield::enabled() {
                                        if let Ok(id) = AnalysisIdentity::project(
                                            &self.structured_analysis(&vw, true),
                                            g,
                                        ) {
                                            alt_yield::record_identity(id);
                                        }
                                    }
                                    if pg_fst::work::stopped() {
                                        record_cut(recorder, budget, &vw);
                                        break;
                                    }
                                    // No dedup here, unlike the normal path: a plain `Vec`, not a `WordKey`-deduped `WordSet`.
                                    guess_matches.push(vw);
                                } else if pg_fst::work::stopped() {
                                    record_cut(recorder, budget, &vw);
                                }
                            }
                        }
                    }
                }
                // Descending by morph count; a stable sort deliberately strengthens C#'s unstable `List.Sort` into deterministic tie order.
                guess_matches.sort_by_key(|w| std::cmp::Reverse(w.morphs.len()));
                let guessed = !guess_matches.is_empty();
                (guess_matches, guessed)
            } else {
                (matches.into_vec(), false)
            };

        // Both `analyses` and `structured` follow `ordered_matches`: deterministic first-seen order (C# `HashSet<Word>` semantics at MaxDegreeOfParallelism 1; its parallel path has no defined order), or descending morph count for guesses (#64).
        let mut analyses: Vec<(String, String)> = Vec::with_capacity(ordered_matches.len());
        let mut structured: Vec<WordAnalysis> = Vec::with_capacity(ordered_matches.len());
        for (output, w) in ordered_matches.iter().enumerate() {
            let analysis = (self.morpheme_join(w), self.surface_of(w));
            if let Some(recorder) = recorder {
                recorder.accepted(w, output, &analysis.1);
            }
            analyses.push(analysis);
            structured.push(self.structured_analysis(w, guessed));
        }
        let spans: Vec<Option<ParseSpans>> = if opts.morph_spans {
            ordered_matches
                .iter()
                .zip(&structured)
                .map(|(w, analysis)| self.parse_spans(w, analysis))
                .collect()
        } else {
            Vec::new()
        };
        let rules_fired: Vec<Vec<FiredRule>> = if opts.rules_fired {
            ordered_matches
                .iter()
                .map(|w| w.fired_rules().to_vec())
                .collect()
        } else {
            Vec::new()
        };
        let reports = ReadingReports { spans, rules_fired };

        search_cache.lock().expect("root cache poisoned").finish();
        let outcome = ParseOutcome {
            partials: Vec::new(),
            analyses,
            structured,
            capped: budget.capped(),
            capture_capped: budget.capture_capped(),
            word_mem_capped: budget.word_capped(),
            invalid_shape: false,
            work_steps: budget.work_steps(),
            timed_out: budget.timed_out(),
            guessed,
            candidates_generated,
            cost: None,
        };
        (outcome, reports)
    }

    /// C# `Morpher.LexicalLookup` (machine#627): one clone per root allomorph the search matched, never its siblings; `lex_entry_filter` and the entry's syntactic-feature unification run per matched allomorph, in search order.
    #[allow(clippy::too_many_arguments)]
    fn lexical_lookup_filtered(
        &self,
        aw: &Word,
        lex_entry_filter: Option<&dyn Fn(LexEntryId) -> bool>,
        trace: &dyn TraceSink,
        trace_mode: pg_rules::trace::TraceMode<'_>,
        parent: TraceHandle,
        stats: Option<&pg_rules::stats::StatsCollector>,
        search_cache: &Mutex<crate::root_search_cache::RootSearchCache>,
        budget: &pg_rules::stratum::WordBudget,
    ) -> Vec<Word> {
        let node_parent = aw.trace.unwrap_or(parent);
        let (lookup, recorder) = match trace_mode {
            pg_rules::trace::TraceMode::Tree => (
                Some(trace.lexical_lookup(node_parent, aw.stratum, aw)),
                None,
            ),
            pg_rules::trace::TraceMode::Observe(recorder) => (None, Some(recorder)),
            pg_rules::trace::TraceMode::Off => (None, None),
        };
        let g = self.g.as_ref();
        if let Some(stats) = stats {
            stats.record_root_index_attempt(aw.stratum, aw.shape.len() as u64);
        }
        let matched = self.search_roots(aw.stratum, &aw.shape, stats, search_cache);
        let no_matches = matched.is_empty();
        if aw.collect_partials() && no_matches {
            pg_rules::partials::record(
                pg_rules::partials::FailureKind::NoRoot,
                pg_rules::partials::RejectingObject::Stratum(aw.stratum),
            );
        }
        let mut out = Vec::new();
        // C# `SearchRootAllomorphs(..).Distinct()`: a matched allomorph is proposed once.
        let mut seen: Vec<(LexEntryId, pg_grammar_model::model::AllomorphId)> = Vec::new();
        for root in &matched {
            let _owner = stats.map(|stats| {
                stats.time_enter(
                    pg_rules::stats::ObjectKind::RootIndex,
                    aw.stratum,
                    0,
                    pg_rules::stats::ALLOMORPH_NONE,
                    pg_rules::stats::Direction::Analysis,
                )
            });
            if !pg_fst::work::consume() {
                break;
            }
            let ResolvedRoot::Grammar(matched_allo, le) = root else {
                continue;
            };
            let le = *le;
            if lex_entry_filter.is_some_and(|f| !f(le)) {
                continue;
            }
            if seen.contains(&(le, *matched_allo)) {
                continue;
            }
            seen.push((le, *matched_allo));
            let entry = &g.entries[le.0 as usize];
            let Some((allo_idx, allo)) = entry
                .allomorphs
                .iter()
                .enumerate()
                .find(|(_, a)| a.id == *matched_allo)
            else {
                continue;
            };
            let _entry_owner = stats.map(|stats| {
                stats.time_enter(
                    pg_rules::stats::ObjectKind::LexEntry,
                    aw.stratum,
                    le.0,
                    pg_rules::stats::ALLOMORPH_NONE,
                    pg_rules::stats::Direction::Analysis,
                )
            });
            if !pg_fst::work::consume() {
                break;
            }
            let _time_lex = stats.map(|stats| {
                stats.time_enter(
                    pg_rules::stats::ObjectKind::LexEntry,
                    aw.stratum,
                    le.0,
                    allo_idx as u32 + 1,
                    pg_rules::stats::Direction::Analysis,
                )
            });
            if !pg_fst::work::consume() {
                break;
            }
            // Lookup fails when the entry's syntactic features do not unify with the input's: no synthesis is attempted.
            if !pg_featstruct::is_unifiable(g.fs_interner.get(entry.syn_fs), &aw.syn_fs) {
                if aw.collect_partials() {
                    pg_rules::partials::record(
                        pg_rules::partials::FailureKind::RootGate,
                        pg_rules::partials::RejectingObject::Root(le),
                    );
                }
                if lookup.is_some() {
                    let mut trace_word = aw.clone_without_alternatives();
                    self.set_root_allomorph(&mut trace_word, le, allo.id, &allo.shape.text);
                    // The Failed trace follows a SynthesizeWord trace, as in C#.
                    let synthesis = trace.synthesize_word(node_parent, &trace_word);
                    trace.failed(synthesis, &trace_word, FailureReason::LexicalLookupFeatures);
                } else if let Some(recorder) = recorder {
                    recorder.record_at(
                        aw,
                        Decision::LookupFeatures {
                            entry: le,
                            candidate: allo.id,
                            required: g.fs_interner.get(entry.syn_fs),
                            actual: &aw.syn_fs,
                        },
                    );
                }
                continue;
            }
            if let Some(stats) = stats {
                // +1: index 0 must not collide with the `ALLOMORPH_NONE` sentinel.
                stats.record_lex_entry_attempt(aw.stratum, le, allo_idx as u32 + 1);
            }
            // The clone drops alternatives and records `aw` as its source — the boundary `expand_alternatives` walks back from.
            let mut nw = aw.clone_without_alternatives();
            nw.source = Some(Rc::new(aw.clone()));
            self.set_root_allomorph(&mut nw, le, allo.id, &allo.shape.text);
            if let Some(recorder) = recorder {
                nw.trace = recorder.advance(aw.trace);
            }
            out.push(nw);
        }
        for root in matched {
            let _owner = stats.map(|stats| match &root {
                ResolvedRoot::Supplied(_) => {
                    stats.time_overlay(aw.stratum, OverlayPhase::Materialize)
                }
                ResolvedRoot::Grammar(..) => stats.time_enter(
                    pg_rules::stats::ObjectKind::RootIndex,
                    aw.stratum,
                    0,
                    pg_rules::stats::ALLOMORPH_NONE,
                    pg_rules::stats::Direction::Analysis,
                ),
            });
            if !pg_fst::work::consume() {
                break;
            }
            let ResolvedRoot::Supplied(root) = root else {
                continue;
            };
            let mut nw = aw.clone_without_alternatives();
            nw.source = Some(Rc::new(aw.clone()));
            let table = &g.char_tables[g.strata[root.stratum.0 as usize].table.0 as usize];
            let Ok(shape) = segment_with_features(g, table, &root.lexical_spelling) else {
                continue;
            };
            if let Some(stats) = stats {
                stats.record_overlay_attempt(
                    aw.stratum,
                    OverlayPhase::Materialize,
                    shape.len() as u64,
                );
            }
            nw.shape = shape;
            nw.stratum = root.stratum;
            nw.syn_fs = root.syn_fs.clone();
            nw.mpr = root.mpr.clone();
            nw.flags.set_is_partial(false);
            nw.root_allomorph = Some(AllomorphId::GUESSED);
            nw.set_root_runtime_id(Some(root.realization_id.clone()));
            nw.morphs = vec![
                MorphRecord::new(AllomorphId::GUESSED, MorphemeId::GUESSED, 0)
                    .with_runtime_root(RuntimeRoot::Supplied(root)),
            ];
            out.push(nw);
        }
        if let Some(lookup) = lookup.filter(|_| trace.captures_details()) {
            trace.complete_lexical_lookup(
                lookup,
                pg_rules::trace::LookupResult {
                    mode: pg_rules::trace::LookupMode::Lexicon,
                    match_count: out.len(),
                },
            );
        }
        if let Some(recorder) = recorder {
            if !budget.search_stopped() {
                recorder.record_at(
                    aw,
                    Decision::LookupCompleted {
                        stratum: aw.stratum,
                        materialized: out.len(),
                        root: if out.len() == 1 {
                            out[0].root_allomorph
                        } else {
                            None
                        },
                        no_matches,
                    },
                );
            } else {
                record_cut(Some(recorder), budget, aw);
            }
        }
        out
    }

    /// `Word.SetRootAllomorph`: shape is re-segmented with phonological features because `RootAllomorphDef.shape` is feature-less.
    fn set_root_allomorph(
        &self,
        w: &mut Word,
        le: LexEntryId,
        allo: pg_grammar_model::model::AllomorphId,
        text: &str,
    ) {
        let g = self.g.as_ref();
        let entry = &g.entries[le.0 as usize];
        let root_stratum = g.morphemes[entry.morpheme.0 as usize].stratum;
        let table = &g.char_tables[g.strata[root_stratum.0 as usize].table.0 as usize];
        let root_shape = segment_with_features(g, table, text).unwrap_or_else(|_| {
            entry
                .allomorphs
                .iter()
                .find(|a| a.id == allo)
                .map(|a| a.shape.shape.clone())
                .unwrap()
        });
        w.shape = root_shape;
        w.stratum = root_stratum;
        w.syn_fs = g.fs_interner.get(entry.syn_fs).clone();
        w.mpr = entry.mpr.clone();
        w.flags.set_is_partial(entry.is_partial());
        w.root_allomorph = Some(allo);
        // MarkMorph(shape, rootAllomorph, RootMorphID): the root is the base morph at order 0.
        w.set_root_runtime_id(None);
        w.morphs = vec![MorphRecord::new(allo, entry.morpheme, 0)];
    }

    /// Whether root lookup can find anything for `aw`, asked without spending the word's work, touching its root search cache or recording a statistic. It may answer true for a word lookup then finds nothing for, never false for one it finds a root for. Its steps are outside the work measure but bounded by the word's deadline and an allowance of their own: one root search per shape of the last stratum that something folds into once the search is large, while `answers` has room.
    fn has_root(
        &self,
        aw: &Word,
        lex_entry_filter: Option<&dyn Fn(LexEntryId) -> bool>,
        answers: &std::cell::RefCell<crate::root_answers::RootAnswers>,
    ) -> bool {
        if self.overlay.is_some() {
            return true;
        }
        if let Some(known) = answers.borrow().get(aw.stratum, &aw.shape) {
            return known;
        }
        // Bounded by the deadline and an allowance of its own; a bound hit answers yes and keeps nothing.
        let left = answers.borrow().steps_left();
        if left == 0 {
            return true;
        }
        let deadline = pg_fst::work::active_budget().and_then(|b| b.deadline());
        let check = pg_fst::work::WorkBudget::new(left).with_deadline(deadline);
        let found = {
            let _scope = check.enter();
            self.root_index
                .search(&self.g, aw.stratum, &aw.shape)
                .into_iter()
                .any(|(_, entry)| lex_entry_filter.is_none_or(|passes| passes(entry)))
        };
        answers.borrow_mut().spend_steps(check.used());
        if check.stopped() {
            return true;
        }
        answers.borrow_mut().insert(aw.stratum, &aw.shape, found);
        found
    }

    /// `no_root`: charged to the last rule applied on `aw`'s trail, or to the stratum's root lookup when none applied.
    fn record_no_root(&self, stats: Option<&pg_rules::stats::StatsCollector>, aw: &Word) {
        let Some(stats) = stats else { return };
        if let Some(Some(id)) = aw.trail.last_rule() {
            if let Some(stratum) = self.mrule_stratum(id) {
                stats.record_no_root_mrule(stratum, id);
                return;
            }
        }
        stats.record_no_root_root_index(aw.stratum);
    }

    /// `surface_mismatch`: `vw` passed validity but its rendered surface did not match the input word.
    fn record_surface_mismatch(&self, stats: Option<&pg_rules::stats::StatsCollector>, vw: &Word) {
        let Some(stats) = stats else { return };
        if let Some((le, allo_idx)) = self.root_lex_entry(vw) {
            stats.record_surface_mismatch(vw.stratum, le, allo_idx);
        }
    }

    /// Commit the carried rules and root lexical entry on a surviving analysis.
    fn commit_uses(&self, stats: Option<&pg_rules::stats::StatsCollector>, vw: &Word) {
        let Some(stats) = stats else { return };
        let mut seen: Vec<MRuleId> = Vec::new();
        for id in vw.trail.rules().iter().flatten() {
            if seen.contains(id) {
                continue;
            }
            seen.push(*id);
            if let Some(stratum) = self.mrule_stratum(*id) {
                stats.record_use_mrule(stratum, *id);
            }
        }
        let mut seen_prules = Vec::new();
        for &(stratum, id) in vw.applied_phonological_rules() {
            let applied_rule = (stratum, id);
            if seen_prules.contains(&applied_rule) {
                continue;
            }
            seen_prules.push(applied_rule);
            stats.record_use_prule(stratum, id);
        }
        if let Some((le, allo_idx)) = self.root_lex_entry(vw) {
            stats.record_use_lex_entry(vw.stratum, le, allo_idx);
        }
    }

    /// The grammar-resident `(LexEntryId, 1-based allomorph index)` behind `w.root_allomorph`, matching `Self::lexical_lookup_filtered`'s shift; `None` for a guessed or supplied root, which has no `LexEntry` row.
    fn root_lex_entry(&self, w: &Word) -> Option<(LexEntryId, u32)> {
        let id = w.root_allomorph?;
        if id == AllomorphId::GUESSED {
            return None;
        }
        match self.g.allomorph_owners[id.0 as usize] {
            AllomorphOwner::Root(le, idx) => Some((le, idx as u32 + 1)),
            AllomorphOwner::Affix(..) => None,
        }
    }

    /// The stratum owning `id`, by linear scan; stats-gated callers only, not the per-word hot path.
    fn mrule_stratum(&self, id: MRuleId) -> Option<StratumId> {
        let g = self.g.as_ref();
        for (si, sd) in g.strata.iter().enumerate() {
            if sd.mrules.contains(&id) {
                return Some(StratumId(si as u8));
            }
            for &tid in &sd.templates {
                for slot in &g.templates[tid.0 as usize].slots {
                    if slot.rules.contains(&id) {
                        return Some(StratumId(si as u8));
                    }
                }
            }
        }
        None
    }

    /// Folds the candidate through every stratum deepest→surface, deduping by `WordKey`; the budget here is timeout-less since generation has no per-word deadline.
    fn synthesis_pipeline(&self, syn_word: Word) -> Vec<Word> {
        let sink = NoopSink;
        let budget = pg_rules::stratum::WordBudget::without_reserve(self.generation_cap);
        self.synthesis_pipeline_selected_with_policy(
            syn_word,
            &sink,
            TraceHandle::DUMMY,
            None,
            &budget,
            None,
            FinalTemplateSynthesisPolicy {
                always_enforce: self.always_enforce_final_templates,
            },
            None,
        )
    }

    /// `Self::synthesis_pipeline`'s traced sibling; the callee reassigns each word's trace cursor per rule so a multi-rule synthesis renders as a followable sequence.
    fn synthesis_pipeline_traced(
        &self,
        syn_word: Word,
        trace: &dyn TraceSink,
        parent: TraceHandle,
        budget: &pg_rules::stratum::WordBudget,
        stats: Option<&pg_rules::stats::StatsCollector>,
        policy: FinalTemplateSynthesisPolicy,
    ) -> Vec<Word> {
        self.synthesis_pipeline_selected_with_policy(
            syn_word, trace, parent, None, budget, stats, policy, None,
        )
    }

    /// `Self::synthesis_pipeline_traced`'s selector-restricted sibling; a rejected stratum passes the word through unchanged, and confirmation consumes the independent work allowance.
    #[allow(clippy::too_many_arguments)]
    fn synthesis_pipeline_selected(
        &self,
        syn_word: Word,
        trace: &dyn TraceSink,
        parent: TraceHandle,
        rule_filter: Option<pg_rules::stratum::RuleFilter>,
        budget: &pg_rules::stratum::WordBudget,
        stats: Option<&pg_rules::stats::StatsCollector>,
        work_budget: Option<&SynthesisBudget>,
    ) -> Vec<Word> {
        self.synthesis_pipeline_selected_with_policy(
            syn_word,
            trace,
            parent,
            rule_filter,
            budget,
            stats,
            FinalTemplateSynthesisPolicy {
                always_enforce: self.always_enforce_final_templates,
            },
            work_budget,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn synthesis_pipeline_selected_with_policy(
        &self,
        syn_word: Word,
        trace: &dyn TraceSink,
        parent: TraceHandle,
        rule_filter: Option<pg_rules::stratum::RuleFilter>,
        budget: &pg_rules::stratum::WordBudget,
        stats: Option<&pg_rules::stats::StatsCollector>,
        policy: FinalTemplateSynthesisPolicy,
        work_budget: Option<&SynthesisBudget>,
    ) -> Vec<Word> {
        let _work_scope = budget.enter();
        let g = self.g.as_ref();
        let n = g.strata.len();
        let mut cur: WordSet = WordSet::default();
        cur.insert(syn_word);
        let recorder = trace.mode().recorder();
        for s in 0..n {
            if cur.is_empty() {
                break; // PipelineRuleCascade stops once the working set empties (cs:20).
            }
            let stratum_ref = pg_rules::stratum::RuleRef::Stratum(StratumId(s as u8));
            let admitted = rule_filter.is_none_or(|f| f(stratum_ref));
            let mut next: WordSet = WordSet::default();
            for w in cur.iter() {
                if !consume_parser_work(
                    stats,
                    ParserWork::StratumTransition,
                    StratumId(s as u8),
                    Direction::Synthesis,
                ) {
                    record_cut(recorder, budget, w);
                    break;
                }
                if !admitted {
                    // SynthesisStratumRule.cs:51: `return input.ToEnumerable();` — pass through.
                    next.insert_with(w.dedup_key(), || w.clone());
                    continue;
                }
                let node_parent = w.trace.unwrap_or(parent);
                for o in pg_rules::stratum::synthesize_stratum_traced_with_policy(
                    g,
                    StratumId(s as u8),
                    w.clone(),
                    &self.cache,
                    budget,
                    policy,
                    rule_filter,
                    stats,
                    trace,
                    node_parent,
                ) {
                    if work_budget.is_some_and(|budget| !budget.admit_candidate()) {
                        if let Some(recorder) = recorder {
                            recorder.record_terminal(
                                &o,
                                Decision::Cut {
                                    cause: pg_rules::observations::CutCause::PathCap,
                                    stratum: o.stratum,
                                },
                            );
                        }
                        return Vec::new();
                    }
                    if let Some(recorder) = recorder {
                        insert_candidate(&mut next, o, false, Some(recorder));
                    } else {
                        next.insert(o);
                    }
                }
            }
            cur = next;
        }
        cur.into_vec()
    }

    /// Mirrors C#'s `Morpher.IsWordValid`: every rule re-applied, every obligatory feature present, every allomorph passing its own gates.
    fn is_word_valid(&self, w: &Word) -> bool {
        let sink = NoopSink;
        self.is_word_valid_traced(w, &sink, TraceHandle::DUMMY)
    }

    /// The implementation `Self::is_word_valid` also uses; owns only the two morpher-level failure clauses.
    /// Pinned by `partial_parse_is_reported_when_an_unapplied_rule_never_confirms`.
    fn is_word_valid_traced(&self, w: &Word, trace: &dyn TraceSink, parent: TraceHandle) -> bool {
        self.is_word_valid_traced_with_stats(w, trace, parent, None)
    }

    fn is_word_valid_traced_with_stats(
        &self,
        w: &Word,
        trace: &dyn TraceSink,
        parent: TraceHandle,
        stats: Option<&pg_rules::stats::StatsCollector>,
    ) -> bool {
        let parent = w.trace.unwrap_or(parent);
        if w.mrule_app_index != -1 {
            if w.collect_partials() {
                pg_rules::partials::record_pending_rule(w.mrule_app_index as usize, w.stratum);
            }
            // partial parse — not every unapplied rule was confirmed
            let trace_mode = trace.mode();
            if trace_mode.is_tree() {
                if trace.captures_details() {
                    trace.failed_partial_parse(
                        parent,
                        w,
                        pg_rules::trace::PartialParseCause::RemainingAnalyzedRules,
                    );
                } else {
                    trace.failed(parent, w, FailureReason::PartialParse);
                }
            } else if let Some(recorder) = trace_mode.recorder() {
                recorder.record_at(
                    w,
                    Decision::RemainingAnalyzedRules {
                        stratum: w.stratum,
                        remaining: w.mrule_app_index as usize + 1,
                    },
                );
            }
            return false;
        }
        for &f in &w.obligatory {
            if !contains_feature(&w.syn_fs, f) {
                if w.collect_partials() {
                    pg_rules::partials::record(
                        pg_rules::partials::FailureKind::RootGate,
                        pg_rules::partials::RejectingObject::Stratum(w.stratum),
                    );
                }
                if let Some(recorder) = trace.mode().recorder() {
                    pg_rules::observations::record_terminal_or_cut(
                        recorder,
                        w,
                        Decision::ValidityRejected {
                            stratum: w.stratum,
                            allomorph: None,
                        },
                    );
                } else if trace.is_tracing() {
                    let event = trace.failed(parent, w, FailureReason::ObligatorySyntacticFeatures);
                    if trace.captures_failure_context() {
                        trace.set_failure_context(
                            event,
                            pg_rules::trace::FailureContext {
                                required: Some(format!("obligatory feature {f:?}")),
                                actual: Some(format!("{:?}", w.syn_fs)),
                                environment: None,
                                ..Default::default()
                            },
                        );
                    }
                }
                return false;
            }
        }
        pg_rules::validity::allomorphs_valid_cached_traced_with_stats(
            &self.g,
            w,
            &self.cache,
            trace,
            parent,
            stats,
        )
    }

    /// Mirrors C#'s `Morpher.IsMatch`; call sites `&&` this after `Self::is_word_valid_traced` in that order, which decides which `Failed` node fires.
    fn is_match_traced(
        &self,
        w: &Word,
        word: &str,
        trace: &dyn TraceSink,
        parent: TraceHandle,
        stats: Option<&StatsCollector>,
    ) -> bool {
        let parent = w.trace.unwrap_or(parent);
        let g = self.g.as_ref();
        let n = g.strata.len();
        let surface_table = &g.char_tables[g.strata[n - 1].table.0 as usize];
        let ok = {
            let _owner = stats.map(|stats| {
                stats.time_parser(
                    ParserWork::SurfaceMatch,
                    StratumId((n - 1) as u8),
                    Direction::Synthesis,
                )
            });
            surface::is_match(surface_table, &w.shape, word)
        };
        if w.collect_partials() && !ok {
            pg_rules::partials::record(
                pg_rules::partials::FailureKind::SurfaceMismatch,
                pg_rules::partials::RejectingObject::Stratum(w.stratum),
            );
        }
        let trace_mode = trace.mode();
        if trace_mode.is_tree() {
            if ok {
                trace.successful(parent, w);
            } else {
                let event = trace.failed(parent, w, FailureReason::SurfaceFormMismatch);
                if trace.captures_failure_context() {
                    trace.set_failure_context(
                        event,
                        pg_rules::trace::FailureContext {
                            required: Some(word.to_owned()),
                            actual: Some(surface::to_regex_display(surface_table, &w.shape)),
                            environment: None,
                            ..Default::default()
                        },
                    );
                }
            }
        } else if !ok {
            if let Some(recorder) = trace_mode.recorder() {
                pg_rules::observations::record_terminal_or_cut(
                    recorder,
                    w,
                    Decision::SurfaceMismatch {
                        table: g.strata[n - 1].table,
                        requested: word,
                        morphs: &w.morphs,
                        built: &|limit| {
                            surface::to_regex_display_bounded(surface_table, &w.shape, limit)
                        },
                    },
                );
            }
        }
        ok
    }

    fn prepare_partial_seed(&self, aw: &Word, trail: &pg_rules::trail::Trail) {
        let rules = trail.rules();
        let ids = rules
            .iter()
            .rev()
            .flatten()
            .filter_map(|id| self.g.mrules[id.0 as usize].morpheme())
            .map(|id| self.g.morphemes[id.0 as usize].xml_key.clone())
            .collect();
        pg_rules::partials::set_seed(
            pg_rules::partials::Seed::new(
                ids,
                surface::to_plain_string(
                    &self.g.char_tables[self.g.strata[aw.stratum.0 as usize].table.0 as usize],
                    &aw.shape,
                    false,
                ),
            )
            .with_rules(rules),
        );
    }

    /// The signature's surface half, rendered against `w.stratum`'s table (never reassigned during synthesis).
    fn surface_of(&self, w: &Word) -> String {
        let g = self.g.as_ref();
        let table = &g.char_tables[g.strata[w.stratum.0 as usize].table.0 as usize];
        surface::to_regex_display(table, &w.shape)
    }

    /// `Word.AllomorphsInMorphOrder`: distinct allomorphs in first-occurrence order; both the display string and the FFI ids project from this one traversal so they cannot disagree.
    pub(crate) fn allomorphs_in_morph_order(&self, w: &Word) -> Vec<MorphRecord> {
        let mut ms = w.morphs.clone();
        ms.sort_by_key(|m| m.order);
        let mut seen: Vec<(AllomorphId, Option<String>)> = Vec::new();
        ms.into_iter()
            .filter(|m| {
                let key = (
                    m.allomorph,
                    pg_rules::word::runtime_id(m.runtime_root.as_deref()).map(str::to_owned),
                );
                if seen.contains(&key) {
                    false
                } else {
                    seen.push(key);
                    true
                }
            })
            .collect()
    }

    /// The signature's morpheme half, `+`-joined; `MorphemeId::GUESSED` has no `Grammar::morphemes` row, so it resolves from the runtime root's own text instead.
    fn morpheme_join(&self, w: &Word) -> String {
        let g = self.g.as_ref();
        self.allomorphs_in_morph_order(w)
            .into_iter()
            .map(|m| {
                if m.morpheme == MorphemeId::GUESSED {
                    m.runtime_root
                        .as_deref()
                        .map(|root| match root {
                            RuntimeRoot::Guessed(gr) => gr.text.clone(),
                            RuntimeRoot::Supplied(root) => root.lexical_spelling.clone(),
                        })
                        .unwrap_or_default()
                } else {
                    g.morphemes[m.morpheme.0 as usize]
                        .morph_id
                        .clone()
                        .unwrap_or_default()
                }
            })
            .collect::<Vec<String>>()
            .join("+")
    }

    /// The FFI's numeric mirror: `Self::allomorphs_in_morph_order` projected to dense ordinals rather than the `<MorphemeId>` strings `morpheme_join` prints.
    fn structured_analysis(&self, w: &Word, guessed: bool) -> WordAnalysis {
        let seq = self.allomorphs_in_morph_order(w);
        let mut morph_occurrences: Vec<crate::MorphOccurrence> = w
            .morphs
            .iter()
            .map(|m| crate::MorphOccurrence {
                allomorph_id: m.allomorph.0,
                morpheme_id: m.morpheme.0,
                order: m.order,
            })
            .collect();
        morph_occurrences.sort_by_key(|m| m.order);
        let morpheme_ids: Vec<u32> = seq.iter().map(|m| m.morpheme.0).collect();
        let root_morpheme_index = seq
            .iter()
            .position(|m| {
                Some(m.allomorph) == w.root_allomorph
                    && pg_rules::word::runtime_id(m.runtime_root.as_deref()) == w.root_runtime_id()
            })
            .map(|i| i as i32)
            .unwrap_or(-1);
        let pos_id = match w.syn_fs.get(self.g.syn_features.pos) {
            Some(FeatureValue::Symbolic(bits)) => bits.first(),
            _ => None,
        };
        let supplied_root = w.root_runtime().and_then(|root| match root {
            RuntimeRoot::Supplied(root) => Some(crate::SuppliedRoot::from_data(root)),
            RuntimeRoot::Guessed(_) => None,
        });
        WordAnalysis {
            morpheme_ids,
            morph_occurrences,
            root_morpheme_index,
            pos_id,
            syn_fs: w.syn_fs.clone(),
            mpr: w.mpr.clone(),
            guessed,
            guessed_string: w
                .morphs
                .iter()
                .find_map(|m| {
                    (m.morpheme == MorphemeId::GUESSED).then(|| match m.runtime_root.as_deref() {
                        Some(RuntimeRoot::Guessed(root)) => root.text.clone(),
                        _ => String::new(),
                    })
                })
                .filter(|text| !text.is_empty()),
            guessed_pattern: w
                .morphs
                .iter()
                .find_map(|m| match m.runtime_root.as_deref() {
                    Some(RuntimeRoot::Guessed(root)) if m.morpheme == MorphemeId::GUESSED => {
                        Some(crate::GuessedPattern {
                            allomorph_id: root.pattern_allo.0,
                            morpheme_id: self.g.entries[root.pattern_entry.0 as usize].morpheme.0,
                        })
                    }
                    _ => None,
                }),
            provenance: match w.root_runtime() {
                Some(RuntimeRoot::Guessed(_)) => AnalysisProvenance::Guessed,
                Some(RuntimeRoot::Supplied(_)) => supplied_root
                    .as_ref()
                    .expect("supplied root was projected from the same runtime root")
                    .provenance(),
                None => AnalysisProvenance::Grammar,
            },
            supplied_root,
            morpheme_roots: seq
                .iter()
                .map(|m| match m.runtime_root.as_deref() {
                    Some(RuntimeRoot::Supplied(root)) => Some(crate::SuppliedRoot::from_data(root)),
                    _ => None,
                })
                .collect(),
        }
    }
}

// Generation: `Morpher.GenerateWords`, the synthesis-only counterpart to `parse_word`.

/// One "other morpheme" in `Morpher::generate_words`'s direct API. A bare `CompoundingRule` is
/// never a `Morpheme` in C# and so has no variant here; only entries and affix/realizational rules
/// can appear.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GenMorpheme {
    /// A known morphological rule to unapply (`AffixProcessRule`/`RealizationalAffixProcessRule`).
    Rule(MRuleId),
    /// A bare compounding non-head root entry; its owning `CompoundingRule` is discovered by the synthesis confirmation gate, not specified here (see `Word::trail`).
    NonHead(LexEntryId),
}

/// One resolved slot of a `permute_rules` permutation: a known rule, or a specific non-head root allomorph — every allomorph of a `NonHead` entry is tried.
#[derive(Clone, Copy, Debug)]
enum PermItem {
    Rule(MRuleId),
    NonHead(AllomorphId),
}

/// Visit `Morpher.PermuteRules`'s allomorph product lazily, preserving selector and allomorph order.
fn visit_permute_rules(
    g: &Grammar,
    morphemes: &[GenMorpheme],
    selected: &mut Vec<PermItem>,
    visit: &mut impl FnMut(&[PermItem]) -> bool,
) -> bool {
    let Some((&morpheme, rest)) = morphemes.split_first() else {
        return visit(selected);
    };
    match morpheme {
        GenMorpheme::Rule(id) => {
            selected.push(PermItem::Rule(id));
            let keep_going = visit_permute_rules(g, rest, selected, visit);
            selected.pop();
            keep_going
        }
        GenMorpheme::NonHead(le) => {
            for allomorph in &g.entries[le.0 as usize].allomorphs {
                selected.push(PermItem::NonHead(allomorph.id));
                let keep_going = visit_permute_rules(g, rest, selected, visit);
                selected.pop();
                if !keep_going {
                    return false;
                }
            }
            true
        }
    }
}

/// Which allomorphs a generation may use: the root's, and each requested morpheme's by position. `None` admits every allomorph, which is what `Morpher.GenerateWords` does. A filter only skips seeds; a seed it admits is synthesized exactly as the unfiltered run does.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AllomorphFilter {
    /// Admitted root allomorphs; `None` admits all.
    pub root: Option<Vec<AllomorphId>>,
    /// Aligned with the `others` slice; a missing or `None` slot admits all. Only a `NonHead` slot is consulted.
    pub others: Vec<Option<Vec<AllomorphId>>>,
}

impl AllomorphFilter {
    fn admits_root(&self, allomorph: AllomorphId) -> bool {
        self.root
            .as_ref()
            .is_none_or(|admitted| admitted.contains(&allomorph))
    }

    fn admits(&self, selection: &[PermItem]) -> bool {
        selection.iter().enumerate().all(|(index, item)| {
            match (item, self.others.get(index).and_then(Option::as_ref)) {
                (PermItem::NonHead(allomorph), Some(admitted)) => admitted.contains(allomorph),
                _ => true,
            }
        })
    }
}

/// Seed product size; rules add one choice, zero stays zero, and overflow returns `None`.
fn generation_seed_product(
    g: &Grammar,
    root: LexEntryId,
    morphemes: &[GenMorpheme],
) -> Option<usize> {
    let root_choices = g.entries[root.0 as usize].allomorphs.len();
    if root_choices == 0
        || morphemes.iter().any(|morpheme| {
            matches!(morpheme, GenMorpheme::NonHead(entry) if g.entries[entry.0 as usize].allomorphs.is_empty())
        })
    {
        return Some(0);
    }

    let mut product = root_choices;
    for morpheme in morphemes {
        let choices = match morpheme {
            GenMorpheme::Rule(_) => 1,
            GenMorpheme::NonHead(entry) => g.entries[entry.0 as usize].allomorphs.len(),
        };
        product = product.checked_mul(choices)?;
    }
    Some(product)
}

/// `mrule is RealizationalAffixProcessRule`: the one rule kind that never occupies a trail slot.
fn is_realizational_rule(g: &Grammar, id: MRuleId) -> bool {
    matches!(&g.mrules[id.0 as usize], MorphRuleDef::Realizational(_))
}

/// Which kind of `Morpheme` a grammar-tier `MorphemeId` names; `Compounding` rules are never `Morpheme`s in C#, so they don't resolve here.
enum MorphemeOwner {
    Root(LexEntryId),
    Rule(MRuleId),
}

/// Linear scan over `entries` + `mrules`; fine for generation, a rare caller-initiated call, not the per-word hot path.
fn resolve_morpheme(g: &Grammar, id: MorphemeId) -> Option<MorphemeOwner> {
    if let Some(idx) = g.entries.iter().position(|e| e.morpheme == id) {
        return Some(MorphemeOwner::Root(LexEntryId(idx as u32)));
    }
    for (idx, r) in g.mrules.iter().enumerate() {
        let m = match r {
            MorphRuleDef::AffixProcess(d) => Some(d.morpheme),
            MorphRuleDef::Realizational(d) => Some(d.morpheme),
            MorphRuleDef::Compounding(_) => None,
        };
        if m == Some(id) {
            return Some(MorphemeOwner::Rule(MRuleId(idx as u32)));
        }
    }
    None
}

/// `resolve_morpheme` projected to `GenMorpheme`; `None` if `id` cannot be resolved (malformed caller input).
fn resolve_other(g: &Grammar, id: MorphemeId) -> Option<GenMorpheme> {
    match resolve_morpheme(g, id)? {
        MorphemeOwner::Root(le) => Some(GenMorpheme::NonHead(le)),
        MorphemeOwner::Rule(r) => Some(GenMorpheme::Rule(r)),
    }
}

/// Every order-preserving merge of `left` and `right`; `left` must arrive root-outward (adjacent-to-root first) — callers reverse it before calling.
fn interleavings<T: Clone>(left: &[T], right: &[T]) -> Vec<Vec<T>> {
    fn go<T: Clone>(left: &[T], right: &[T], acc: &mut Vec<T>, out: &mut Vec<Vec<T>>) {
        if left.is_empty() && right.is_empty() {
            out.push(acc.clone());
            return;
        }
        if let Some((head, rest)) = left.split_first() {
            acc.push(head.clone());
            go(rest, right, acc, out);
            acc.pop();
        }
        if let Some((head, rest)) = right.split_first() {
            acc.push(head.clone());
            go(left, rest, acc, out);
            acc.pop();
        }
    }
    let mut out = Vec::new();
    go(left, right, &mut Vec::new(), &mut out);
    out
}

/// Visit merges lazily; `false` stops once synthesis cannot continue.
fn visit_interleavings<T: Clone>(
    left: &[T],
    right: &[T],
    acc: &mut Vec<T>,
    visit: &mut impl FnMut(&[T]) -> bool,
) -> bool {
    if left.is_empty() && right.is_empty() {
        return visit(acc);
    }
    if let Some((head, rest)) = left.split_first() {
        acc.push(head.clone());
        let keep_going = visit_interleavings(rest, right, acc, visit);
        acc.pop();
        if !keep_going {
            return false;
        }
    }
    if let Some((head, rest)) = right.split_first() {
        acc.push(head.clone());
        let keep_going = visit_interleavings(left, rest, acc, visit);
        acc.pop();
        if !keep_going {
            return false;
        }
    }
    true
}

impl Morpher {
    /// Compatibility projection of `Self::generate_words_bounded`; use that method when the caller
    /// must distinguish a complete result from a budget-stopped search. Surfaces are sorted rather
    /// than C#'s unordered set; only the set is guaranteed.
    pub fn generate_words(
        &self,
        root: LexEntryId,
        others: &[GenMorpheme],
        real_fs: FeatureStruct,
    ) -> Vec<String> {
        self.generate_words_bounded(root, others, real_fs).surfaces
    }

    /// Synthesize every selected seed chain under one finite allowance shared by root choices,
    /// non-head allomorph selection, and the ordinary synthesis pipeline. An oversized exact seed
    /// product is refused before traversal; a stopped result never carries a completion claim.
    pub fn generate_words_bounded(
        &self,
        root: LexEntryId,
        others: &[GenMorpheme],
        real_fs: FeatureStruct,
    ) -> GenerateWordsOutcome {
        self.generate_words_bounded_filtered(root, others, real_fs, &AllomorphFilter::default())
    }

    /// `Self::generate_words_bounded` over only the seeds `filter` admits; the seed product is still the unfiltered one, so the budget check is the same.
    pub fn generate_words_bounded_filtered(
        &self,
        root: LexEntryId,
        others: &[GenMorpheme],
        real_fs: FeatureStruct,
        filter: &AllomorphFilter,
    ) -> GenerateWordsOutcome {
        let g = self.g.as_ref();
        let n_allomorphs = g.entries[root.0 as usize].allomorphs.len();
        let limit = self.generation_cap;
        let seed_product = match generation_seed_product(g, root, others) {
            Some(seed_product) if seed_product <= limit => seed_product,
            Some(_) | None => {
                return GenerateWordsOutcome {
                    surfaces: Vec::new(),
                    stop_reason: Some(GenerateWordsStopReason::SeedProductExceedsBudget { limit }),
                    seed_choices: 0,
                    work_units: 0,
                };
            }
        };
        if seed_product == 0 {
            return GenerateWordsOutcome {
                surfaces: Vec::new(),
                stop_reason: None,
                seed_choices: 0,
                work_units: 0,
            };
        }

        let budget =
            pg_rules::stratum::WordBudget::without_reserve(limit).with_timeout(self.word_timeout);
        let _work_scope = budget.enter();
        let mut words: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
        let mut selected = Vec::with_capacity(others.len());
        let mut seed_choices = 0usize;
        for allo_idx in 0..n_allomorphs {
            if !filter.admits_root(g.entries[root.0 as usize].allomorphs[allo_idx].id) {
                continue;
            }
            let keep_going = visit_permute_rules(g, others, &mut selected, &mut |perm| {
                if !filter.admits(perm) {
                    return true;
                }
                if !pg_fst::work::consume() {
                    return false;
                }
                seed_choices = seed_choices.saturating_add(1);
                let seed = self.build_generation_seed(root, allo_idx, perm, real_fs.clone());
                let generated = self.synthesis_pipeline_selected_with_policy(
                    seed,
                    &NoopSink,
                    TraceHandle::DUMMY,
                    None,
                    &budget,
                    None,
                    FinalTemplateSynthesisPolicy {
                        always_enforce: self.always_enforce_final_templates,
                    },
                    None,
                );
                self.collect_valid_surfaces(generated, &mut words);
                !budget.capped() && !budget.timed_out()
            });
            if !keep_going {
                break;
            }
        }
        let stop_reason = if budget.timed_out() {
            Some(GenerateWordsStopReason::TimedOut)
        } else if budget.capped() {
            Some(GenerateWordsStopReason::WorkLimitReached { limit })
        } else {
            None
        };
        GenerateWordsOutcome {
            surfaces: words.into_iter().collect(),
            stop_reason,
            seed_choices,
            work_units: budget.work_steps(),
        }
    }

    /// C# `Morpher.GenerateWords(WordAnalysis)`: union `Self::generate_words` over every left/right
    /// interleaving — the word-order recovery the direct API does not attempt. A malformed or
    /// foreign `WordAnalysis` yields no words rather than panicking as C#'s `(LexEntry)` cast would.
    pub fn generate_words_from_analysis(&self, wa: &WordAnalysis) -> Vec<String> {
        if wa.morpheme_ids.is_empty() {
            return Vec::new();
        }
        let g = self.g.as_ref();
        if wa.root_morpheme_index < 0 || wa.root_morpheme_index as usize >= wa.morpheme_ids.len() {
            return Vec::new();
        }
        let root_idx = wa.root_morpheme_index as usize;
        if wa
            .morpheme_roots
            .iter()
            .enumerate()
            .any(|(i, root)| i != root_idx && root.is_some())
        {
            return self.generate_analysis_with_runtime_non_heads(wa, root_idx);
        }
        let resolve_side = |ids: &[u32]| -> Option<Vec<GenMorpheme>> {
            ids.iter()
                .map(|&id| resolve_other(g, MorphemeId(id)))
                .collect()
        };
        // `left` resolves outermost-prefix-first, but `interleavings` requires root-outward order — hence the reversal below.
        let Some(mut left) = resolve_side(&wa.morpheme_ids[..root_idx]) else {
            return Vec::new();
        };
        left.reverse();
        let Some(right) = resolve_side(&wa.morpheme_ids[root_idx + 1..]) else {
            return Vec::new();
        };

        let mut words: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
        for others in interleavings(&left, &right) {
            if let Some(root) = &wa.supplied_root {
                let Some(mut seed) = self.supplied_root_seed(root.to_data()) else {
                    continue;
                };
                for other in &others {
                    self.queue_other_morpheme(&mut seed, *other);
                }
                self.collect_valid_surfaces(self.synthesis_pipeline(seed), &mut words);
            } else {
                let Some(MorphemeOwner::Root(root_entry)) =
                    resolve_morpheme(g, MorphemeId(wa.morpheme_ids[root_idx]))
                else {
                    continue;
                };
                for w in self.generate_words(root_entry, &others, FeatureStruct::EMPTY) {
                    words.insert(w);
                }
            }
        }
        words.into_iter().collect()
    }

    /// Synthesizes one structured analysis through the ordinary rule pipeline and records the
    /// input/output words for each applied phonological rule.
    pub fn generate_words_from_analysis_traced(
        &self,
        wa: &WordAnalysis,
        trace: &TreeTraceSink,
    ) -> Result<TracedSynthesisOutcome, String> {
        if wa.morpheme_ids.is_empty()
            || wa.root_morpheme_index < 0
            || wa.root_morpheme_index as usize >= wa.morpheme_ids.len()
        {
            return Err("stored analysis has no valid root morpheme".to_string());
        }
        let g = self.g.as_ref();
        let root_idx = wa.root_morpheme_index as usize;
        let root_morpheme = MorphemeId(wa.morpheme_ids[root_idx]);
        let root_allomorph = wa
            .morph_occurrences
            .iter()
            .find(|occurrence| occurrence.morpheme_id == root_morpheme.0)
            .map(|occurrence| AllomorphId(occurrence.allomorph_id));
        let Some(root_allomorph) = root_allomorph else {
            return Err("stored analysis has no root allomorph occurrence".to_string());
        };
        let Some(MorphemeOwner::Root(root_entry)) = resolve_morpheme(g, root_morpheme) else {
            return Err("stored analysis root does not resolve to a lexical entry".to_string());
        };
        let Some(AllomorphOwner::Root(owner_entry, _)) =
            g.allomorph_owners.get(root_allomorph.0 as usize).copied()
        else {
            return Err(
                "stored analysis root allomorph does not resolve to a lexical entry".to_string(),
            );
        };
        if owner_entry != root_entry {
            return Err(
                "stored analysis root allomorph belongs to a different lexical entry".to_string(),
            );
        }

        let exact_other = |index: usize| -> Option<PermItem> {
            let morpheme = MorphemeId(wa.morpheme_ids[index]);
            match resolve_morpheme(g, morpheme)? {
                MorphemeOwner::Rule(rule) => Some(PermItem::Rule(rule)),
                MorphemeOwner::Root(_) => {
                    let allomorph = wa
                        .morph_occurrences
                        .iter()
                        .find(|occurrence| occurrence.morpheme_id == morpheme.0)?
                        .allomorph_id;
                    let id = AllomorphId(allomorph);
                    matches!(
                        g.allomorph_owners.get(id.0 as usize),
                        Some(AllomorphOwner::Root(_, _))
                    )
                    .then_some(PermItem::NonHead(id))
                }
            }
        };
        let mut left = (0..root_idx).map(exact_other).collect::<Option<Vec<_>>>();
        let Some(mut left) = left.take() else {
            return Err(
                "stored analysis has a non-root morpheme without its exact allomorph".to_string(),
            );
        };
        left.reverse();
        let Some(right) = (root_idx + 1..wa.morpheme_ids.len())
            .map(exact_other)
            .collect::<Option<Vec<_>>>()
        else {
            return Err(
                "stored analysis has a non-root morpheme without its exact allomorph".to_string(),
            );
        };
        let root = if trace.is_tracing() {
            trace.generate_words()
        } else {
            TraceHandle::DUMMY
        };
        let mut words = std::collections::BTreeSet::new();
        let mut renderer_notes = std::collections::BTreeSet::new();
        let budget = pg_rules::stratum::WordBudget::without_reserve(self.work_cap)
            .with_timeout(self.word_timeout);
        let mut permutation_count = 0usize;
        let mut permutation_capped = false;
        visit_interleavings(&left, &right, &mut Vec::new(), &mut |permutation| {
            if budget.capped() || budget.timed_out() {
                return false;
            }
            if permutation_count >= self.work_cap {
                permutation_capped = true;
                return false;
            }
            permutation_count = permutation_count.saturating_add(1);
            let mut seed = self.build_allomorph_seed(root_allomorph, FeatureStruct::EMPTY);
            for item in permutation {
                match *item {
                    PermItem::Rule(id) => {
                        seed.morphological_rule_unapplied(is_realizational_rule(g, id), Some(id));
                    }
                    PermItem::NonHead(allomorph) => {
                        seed.morphological_rule_unapplied(false, None);
                        seed.non_head_unapplied(
                            self.build_allomorph_seed(allomorph, FeatureStruct::EMPTY),
                        );
                    }
                }
            }
            let generated = self.synthesis_pipeline_traced(
                seed,
                trace,
                root,
                &budget,
                None,
                FinalTemplateSynthesisPolicy {
                    always_enforce: self.always_enforce_final_templates,
                },
            );
            self.collect_valid_traced_surfaces(generated, trace, &mut words, &mut renderer_notes);
            !budget.capped() && !budget.timed_out()
        });
        let incomplete_reason = if budget.capped() || permutation_capped {
            Some("synthesis work cap reached")
        } else if budget.timed_out() {
            Some("synthesis timed out")
        } else {
            None
        };
        Ok(TracedSynthesisOutcome {
            surfaces: words.into_iter().collect(),
            incomplete_reason,
            renderer_notes: renderer_notes.into_iter().collect(),
        })
    }

    /// `Self::generate_words_from_analysis` for runtime-rooted non-root slots, which have no `LexEntryId` to permute; replays the single recorded derivation instead.
    fn generate_analysis_with_runtime_non_heads(
        &self,
        wa: &WordAnalysis,
        root_idx: usize,
    ) -> Vec<String> {
        let g = self.g.as_ref();
        let mut seed = if let Some(root) = wa.morpheme_roots.get(root_idx).and_then(Option::as_ref)
        {
            let Some(word) = self.supplied_root_seed(root.to_data()) else {
                return Vec::new();
            };
            word
        } else {
            let Some(MorphemeOwner::Root(entry)) =
                resolve_morpheme(g, MorphemeId(wa.morpheme_ids[root_idx]))
            else {
                return Vec::new();
            };
            self.build_root_seed(entry, 0, FeatureStruct::EMPTY)
        };

        let mut indices: Vec<usize> = (0..root_idx).rev().collect();
        indices.extend(root_idx + 1..wa.morpheme_ids.len());
        for i in indices {
            if let Some(root) = wa.morpheme_roots.get(i).and_then(Option::as_ref) {
                let Some(non_head) = self.supplied_root_seed(root.to_data()) else {
                    return Vec::new();
                };
                seed.morphological_rule_unapplied(false, None);
                seed.non_head_unapplied(non_head);
            } else {
                let Some(other) = resolve_other(g, MorphemeId(wa.morpheme_ids[i])) else {
                    return Vec::new();
                };
                self.queue_other_morpheme(&mut seed, other);
            }
        }
        let mut words = std::collections::BTreeSet::new();
        self.collect_valid_surfaces(self.synthesis_pipeline(seed), &mut words);
        words.into_iter().collect()
    }

    /// Seeds a `Word` on a runtime-supplied root (a `GUESSED` sentinel morph); `None` if segmentation fails, which callers treat as contributing nothing.
    fn supplied_root_seed(&self, data: pg_rules::word::SuppliedRootData) -> Option<Word> {
        let g = self.g.as_ref();
        let table = &g.char_tables[g.strata[data.stratum.0 as usize].table.0 as usize];
        let shape = segment_with_features(g, table, &data.lexical_spelling).ok()?;
        let mut w = Word::new(shape, data.stratum);
        w.syn_fs = data.syn_fs.clone();
        w.mpr = data.mpr.clone();
        w.root_allomorph = Some(AllomorphId::GUESSED);
        w.set_root_runtime_id(Some(data.realization_id.clone()));
        w.morphs = vec![
            MorphRecord::new(AllomorphId::GUESSED, MorphemeId::GUESSED, 0)
                .with_runtime_root(RuntimeRoot::Supplied(data)),
        ];
        Some(w)
    }

    /// Queues one resolved "other morpheme" onto a generation seed; a non-head takes a wildcard (`None`) trail slot so synthesis discovers its owning rule.
    fn queue_other_morpheme(&self, seed: &mut Word, other: GenMorpheme) {
        match other {
            GenMorpheme::Rule(id) => {
                seed.morphological_rule_unapplied(is_realizational_rule(&self.g, id), Some(id));
            }
            GenMorpheme::NonHead(le) => {
                seed.morphological_rule_unapplied(false, None);
                seed.non_head_unapplied(self.build_root_seed(le, 0, FeatureStruct::EMPTY));
            }
        }
    }

    /// Keeps every `Self::is_word_valid` survivor's rendered surface; generation has no surface-match gate.
    fn collect_valid_surfaces(
        &self,
        generated: Vec<Word>,
        out: &mut std::collections::BTreeSet<String>,
    ) {
        for w in generated {
            if self.is_word_valid(&w) {
                out.insert(self.generated_surface_of(&w));
            }
        }
    }

    fn collect_valid_traced_surfaces(
        &self,
        generated: Vec<Word>,
        trace: &TreeTraceSink,
        out: &mut std::collections::BTreeSet<String>,
        renderer_notes: &mut std::collections::BTreeSet<String>,
    ) {
        for word in generated {
            if !self.is_word_valid(&word) {
                continue;
            }
            let (surface, notes) = diagnostic_surface(&self.g, &word, trace);
            out.insert(surface);
            renderer_notes.extend(notes);
        }
    }

    /// The seed `Word` for one `visit_permute_rules` selection: the root at `allo_idx` with each selected rule or non-head allomorph queued, in selector order.
    fn build_generation_seed(
        &self,
        root: LexEntryId,
        allo_idx: usize,
        perm: &[PermItem],
        real_fs: FeatureStruct,
    ) -> Word {
        let g = self.g.as_ref();
        let mut seed = self.build_root_seed(root, allo_idx, real_fs);
        for item in perm {
            match *item {
                PermItem::Rule(id) => {
                    seed.morphological_rule_unapplied(is_realizational_rule(g, id), Some(id));
                }
                PermItem::NonHead(allo_id) => {
                    // The non-head gets a fresh empty realizational FS, never the outer `real_fs` this call was given.
                    seed.morphological_rule_unapplied(false, None);
                    let nh = self.build_allomorph_seed(allo_id, FeatureStruct::EMPTY);
                    seed.non_head_unapplied(nh);
                }
            }
        }
        seed
    }

    /// A fresh root-level seed `Word` at `allo_idx`; explicit (unlike `pg_rules::morph::seed_from_entry`'s always-primary allomorph) because generation tries every allomorph.
    pub(crate) fn build_root_seed(
        &self,
        le: LexEntryId,
        allo_idx: usize,
        real_fs: FeatureStruct,
    ) -> Word {
        let g = self.g.as_ref();
        let entry = &g.entries[le.0 as usize];
        let allo = &entry.allomorphs[allo_idx];
        let stratum = g.morphemes[entry.morpheme.0 as usize].stratum;
        let table = &g.char_tables[g.strata[stratum.0 as usize].table.0 as usize];
        let shape = segment_with_features(g, table, &allo.shape.text)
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

    /// `Self::build_root_seed` for an `AllomorphId` already known to be a root allomorph, resolved via `Grammar::allomorph_owners`.
    fn build_allomorph_seed(&self, allo_id: AllomorphId, real_fs: FeatureStruct) -> Word {
        let g = self.g.as_ref();
        let AllomorphOwner::Root(le, idx) = g.allomorph_owners[allo_id.0 as usize] else {
            unreachable!(
                "PermItem::NonHead is only ever built from a root allomorph (permute_rules)"
            )
        };
        self.build_root_seed(le, idx as usize, real_fs)
    }

    /// `Self::surface_of`'s sibling for generation output: the plain first-matching-representation renderer, not the bracket-alternation one.
    pub(crate) fn generated_surface_of(&self, w: &Word) -> String {
        let g = self.g.as_ref();
        let table = &g.char_tables[g.strata[w.stratum.0 as usize].table.0 as usize];
        surface::to_plain_string(table, &w.shape, false)
    }

    /// Synthesize a supplied root whose grammatical class is already resolved. It can replay a
    /// whole multi-rule derivation; bounded exploration is deliberately left to the caller.
    pub fn synthesize_resolved_stem(
        &self,
        shape_text: &str,
        syn_fs: FsId,
        mpr: &MprSet,
        stratum: StratumId,
        rules: &[MRuleId],
    ) -> Vec<String> {
        self.synthesize_resolved_stem_impl(shape_text, syn_fs, mpr, stratum, rules, None)
    }

    /// `Self::synthesize_resolved_stem` under a caller-owned `SynthesisBudget`, which caps
    /// candidates as well as work and reports which limit truncated the run.
    pub fn synthesize_resolved_stem_bounded(
        &self,
        shape_text: &str,
        syn_fs: FsId,
        mpr: &MprSet,
        stratum: StratumId,
        rules: &[MRuleId],
        budget: &SynthesisBudget,
    ) -> Vec<String> {
        self.synthesize_resolved_stem_impl(shape_text, syn_fs, mpr, stratum, rules, Some(budget))
    }

    fn synthesize_resolved_stem_impl(
        &self,
        shape_text: &str,
        syn_fs: FsId,
        mpr: &MprSet,
        stratum: StratumId,
        rules: &[MRuleId],
        work_budget: Option<&SynthesisBudget>,
    ) -> Vec<String> {
        let g = self.g.as_ref();
        if stratum.0 as usize >= g.strata.len() {
            return Vec::new();
        }
        let realization_id = format!("classification:{shape_text}");
        let supplied = pg_rules::word::SuppliedRootData {
            entry_id: realization_id.clone(),
            realization_id,
            authority: pg_rules::word::SuppliedAuthorityData::Supplied,
            lexical_spelling: shape_text.to_string(),
            gloss: String::new(),
            syn_fs: g.fs_interner.get(syn_fs).clone(),
            mpr: mpr.clone(),
            stratum,
        };
        let Some(mut word) = self.supplied_root_seed(supplied) else {
            return Vec::new();
        };
        for &rule in rules {
            if rule.0 as usize >= g.mrules.len() {
                return Vec::new();
            }
            word.morphological_rule_unapplied(is_realizational_rule(g, rule), Some(rule));
        }
        let generated = if let Some(work) = work_budget {
            let sink = NoopSink;
            self.synthesis_pipeline_selected(
                word,
                &sink,
                TraceHandle::DUMMY,
                None,
                &work.work,
                None,
                Some(work),
            )
        } else {
            self.synthesis_pipeline(word)
        };
        let mut out = std::collections::BTreeSet::new();
        self.collect_valid_surfaces(generated, &mut out);
        out.into_iter().collect()
    }
}

fn insert_candidate(
    candidates: &mut WordSet,
    candidate: Word,
    collect_stats: bool,
    recorder: Option<&dyn pg_rules::observations::Recorder>,
) {
    let key = candidate.dedup_key();
    if let Some(recorder) = recorder {
        let Some(at) = candidates.position(&key) else {
            candidates.insert_with(key, || candidate);
            return;
        };
        recorder.merged(&candidate, candidates.get(at).trace, false);
        if !collect_stats {
            return;
        }
    }
    let Some(at) = candidates.position(&key).filter(|_| collect_stats) else {
        candidates.insert_with(key, || candidate);
        return;
    };
    let stored = candidates.get_mut(at);
    for rule in candidate.applied_phonological_rules() {
        if !stored.applied_phonological_rules().contains(rule) {
            stored.applied_phonological_rules_mut().push(*rule);
        }
    }
}

/// C# `Morpher.ContainsFeature`: true if the feature is present at the top level or inside any nested feature value.
fn contains_feature(fs: &FeatureStruct, feat: FeatId) -> bool {
    if fs.get(feat).is_some() {
        return true;
    }
    fs.entries().iter().any(|(_, v)| match v {
        FeatureValue::Complex(inner) => contains_feature(inner, feat),
        FeatureValue::Symbolic(_) => false,
    })
}

mod generate_spans;
mod generate_trace;
pub use generate_spans::ParseSpans;
pub use generate_trace::*;
pub use pg_rules::extras::FiredRule;

#[cfg(test)]
mod trace_tests;

#[cfg(test)]
mod root_cache_tests;

#[cfg(test)]
mod partial_tests;
