//! The end-to-end parse pipeline: segment → analyze (unapply) → lexical lookup → synthesize
//! (confirm) → validity/surface filter → dedup → signature. Analysis chains strata
//! surface→deepest; synthesis chains them deepest→surface. Ports C# `Morpher.ParseWord`.

use pg_rules::observations::{Decision, ObservationTrace};
use std::cell::Cell;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use pg_featstruct::{FeatId, FeatureStruct, FeatureValue};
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
use crate::root_trie::{collect_lexical_patterns, RootAllomorphIndex};
use crate::{result_signature, surface, AnalysisProvenance, SuppliedRootOverlay, WordAnalysis};
use non_head_lookup::MorpherLookup;
use outcome::TracedSynthesisOutcome;
use trace::{consume_parser_work, diagnostic_surface, record_cut};

/// A last-analysed stratum with fewer output words than this is too small for its folded alternatives to matter, and is not asked the early root check.
pub(crate) const EARLY_ROOT_CHECK_WORDS: usize = 1024;

/// Default counted per-word parser-state allowance, in bytes.
pub const DEFAULT_WORD_MEM_CAP_BYTES: usize = 100 * 1024 * 1024;

/// Shared grammar-derived tables reused without rebuilding when a parser adds an overlay.
#[derive(Clone)]
struct SharedGrammarData {
    cache: Arc<RuleCache>,
    root_annotations: Arc<root_annotations::RootAnnotations>,
    final_template_facts: Arc<pg_grammar_model::model::partial_facts::FinalTemplatePruneFacts>,
    partial_aware_reach: Arc<[Option<u64>]>,
    root_index: Arc<RootAllomorphIndex>,
    lexical_patterns: Arc<[(AllomorphId, LexEntryId)]>,
    can_owe_partial: bool,
}

/// The compiled parser for one grammar: the immutable grammar plus its per-stratum root-allomorph
/// tries (C# `Morpher`, built once, parses many words).
pub struct Morpher {
    g: Arc<Grammar>,
    final_template_facts: Arc<pg_grammar_model::model::partial_facts::FinalTemplatePruneFacts>,
    always_enforce_final_templates: bool,
    prune_final_templates: bool,
    /// Per stratum: the part-of-speech reach of its partial rules (`pg_rules::stratum::partial_rule_pos_reach`) when the partial-aware final-template refusal applies there, else `None`. Built once with the parser and read only under `prune_final_templates`.
    partial_aware_reach: Arc<[Option<u64>]>,
    /// True when the grammar has a final template, a partial rule, and disjoint slot/ordinary rule sets.
    can_owe_partial: bool,
    /// The output size from which the last-analysed stratum drops the alternatives of a word no root matches; `None` never does.
    early_root_check_from: Option<usize>,
    root_index: Arc<RootAllomorphIndex>,
    /// All four root-trie annotation tables built once under one shared byte budget.
    root_annotations: Arc<root_annotations::RootAnnotations>,
    overlay: Option<Arc<SuppliedRootOverlay>>,
    /// Every `IsPattern` root allomorph across every stratum, in document order; read only by guess.
    lexical_patterns: Arc<[(AllomorphId, LexEntryId)]>,
    /// Per-word work cap; `usize::MAX` means uncapped.
    pub(crate) work_cap: usize,
    /// Limit on one bounded generation run, work steps and seed choices alike; parsing never reads it.
    generation_cap: usize,
    /// `--word-timeout-ms`: independent wall-clock deadline alongside `work_cap`, needed because per-unit cost is not uniform.
    pub(crate) word_timeout: Option<Duration>,
    /// Ceiling on matcher capture state per word, in estimated bytes; `None` is unbounded.
    pub(crate) capture_cap: Option<usize>,
    pub(crate) word_mem_cap: Option<usize>,
    pub(crate) memo_cap_bytes: Option<usize>,
    /// Every matcher this grammar's rules need, compiled once and shared read-only across `--threads=N` workers.
    cache: Arc<RuleCache>,
    /// Drops lexical-lookup alternatives whose trail cannot pass a stem-name or MPR gate; `None` runs every alternative through synthesis.
    lookup_replay: Option<crate::lookup_replay::LookupReplay>,
    /// C#'s settable `Morpher.MaxStemCount`, starting from `Grammar::max_stem_count`; raising it stays bounded by the shared work cap and timeout.
    max_stem_count: u32,
    /// C# `Morpher.PruneDisagreeingCopies`; on by default, as in C#.
    prune_disagreeing_copies: bool,
    /// `SearchSwitches::compound_head_gate`.
    head_gate_enabled: bool,
    /// `SearchSwitches::required_root_gate`.
    required_root_gate_enabled: bool,
    /// `SearchSwitches::compound_rows`.
    compound_rows: bool,
    /// The switch `SearchSwitches::deletion_tails`; see [`deletion_tails_hold`](Self::deletion_tails_hold).
    deletion_tails: bool,
    /// No root of the overlay breaks what the rule cache took from the grammar about where a deleted segment can stand.
    overlay_keeps_tails: bool,
    /// Machine `Morpher.RemoveRedundantDeletionUnapplications`; on by default, as in Machine's constructors.
    remove_redundant_deletion_unapplications: bool,
    /// C# `Morpher.RequiredSlotLookahead`; on by default, as in C#. `HC_RSL=off|shadow|on` overrides it for diagnostics.
    required_slot_lookahead: RequiredSlotLookahead,
    /// C# `Morpher.MergeEquivalentAnalyses`, starting from `Grammar::merge_equivalent_analyses`; tracing turns merging off regardless, as C# does.
    merge_equivalent_analyses: bool,
    /// The host's `guessRoot` argument, starting from `Grammar::guess_roots`; read only by `Self::project_parse_options`.
    guess_roots: bool,
}

/// Per stratum, the part-of-speech reach of its partial rules where the partial-aware final-template refusal applies, else `None`. It applies to the first stratum with a partial rule when default pruning is off only for that reason: the stratum's rules are unordered, no slot rule is an ordinary rule, and no lexical entry is partial.
fn partial_aware_reach(
    g: &Grammar,
    facts: &pg_grammar_model::model::partial_facts::FinalTemplatePruneFacts,
) -> Vec<Option<u64>> {
    let partial_below = facts.partial_rule_at_or_below();
    let eligible =
        facts.slot_rules_disjoint_from_mrules() && !g.entries.iter().any(|e| e.is_partial());
    (0..g.strata.len())
        .map(|s| {
            let applies = eligible
                && !facts.default_prune_enabled()[s]
                && partial_below[s]
                && (s == 0 || !partial_below[s - 1])
                && matches!(
                    g.strata[s].mrule_order,
                    pg_grammar_model::model::MorphRuleOrder::Unordered
                );
            applies.then(|| pg_rules::stratum::partial_rule_pos_reach(g, StratumId(s as u8)))
        })
        .collect()
}

impl Morpher {
    /// Build the parser: one root-allomorph trie per stratum (C# `Morpher` ctor, Morpher.cs:35-48).
    pub fn new(grammar: Arc<Grammar>, work_cap: usize) -> Self {
        let g: &Grammar = &grammar;
        let cache = Arc::new(RuleCache::build(g));
        let final_template_facts = Arc::new(
            g.final_template_prune_facts()
                .unwrap_or_else(|err| panic!("invalid Grammar for Morpher::new: {err}")),
        );
        let partial_aware_reach = Arc::from(partial_aware_reach(g, &final_template_facts));
        let can_owe_partial = final_template_facts.slot_rules_disjoint_from_mrules()
            && final_template_facts.partial_rule_count() > 0
            && g.templates.iter().any(|t| t.is_final);
        let root_index = Arc::new(RootAllomorphIndex::build(g));
        let root_annotations = Arc::new(root_annotations::RootAnnotations::build(
            g,
            &cache,
            &root_index,
        ));
        let lexical_patterns = Arc::from(collect_lexical_patterns(g));
        let shared = SharedGrammarData {
            cache,
            root_annotations,
            final_template_facts,
            partial_aware_reach,
            root_index,
            lexical_patterns,
            can_owe_partial,
        };
        Self::from_shared(grammar, work_cap, shared)
    }

    fn shared_grammar_data(&self) -> SharedGrammarData {
        SharedGrammarData {
            cache: Arc::clone(&self.cache),
            root_annotations: Arc::clone(&self.root_annotations),
            final_template_facts: Arc::clone(&self.final_template_facts),
            partial_aware_reach: Arc::clone(&self.partial_aware_reach),
            root_index: Arc::clone(&self.root_index),
            lexical_patterns: Arc::clone(&self.lexical_patterns),
            can_owe_partial: self.can_owe_partial,
        }
    }

    fn from_shared(grammar: Arc<Grammar>, work_cap: usize, shared: SharedGrammarData) -> Self {
        let always_enforce_final_templates = grammar.always_enforce_final_templates;
        let max_stem_count = grammar.max_stem_count;
        let merge_equivalent_analyses = grammar.merge_equivalent_analyses;
        let guess_roots = grammar.guess_roots;
        Morpher {
            g: grammar,
            final_template_facts: shared.final_template_facts,
            always_enforce_final_templates,
            prune_final_templates: true,
            partial_aware_reach: shared.partial_aware_reach,
            can_owe_partial: shared.can_owe_partial,
            early_root_check_from: Some(EARLY_ROOT_CHECK_WORDS),
            root_index: shared.root_index,
            root_annotations: shared.root_annotations,
            head_gate_enabled: true,
            required_root_gate_enabled: true,
            overlay: None,
            lexical_patterns: shared.lexical_patterns,
            work_cap,
            generation_cap: work_cap,
            word_timeout: None,
            capture_cap: Some(pg_fst::work::DEFAULT_RETAINED_CAP_BYTES),
            word_mem_cap: Some(DEFAULT_WORD_MEM_CAP_BYTES),
            memo_cap_bytes: Some(pg_fst::work::DEFAULT_MEMO_CAP_BYTES),
            cache: shared.cache,
            lookup_replay: Some(crate::lookup_replay::LookupReplay::new()),
            max_stem_count,
            prune_disagreeing_copies: true,
            compound_rows: true,
            deletion_tails: true,
            overlay_keeps_tails: true,
            remove_redundant_deletion_unapplications: true,
            required_slot_lookahead: match std::env::var("HC_RSL").as_deref() {
                Ok("off") => RequiredSlotLookahead::Off,
                Ok("shadow") => RequiredSlotLookahead::Shadow,
                _ => RequiredSlotLookahead::On,
            },
            merge_equivalent_analyses,
            guess_roots,
        }
    }

    pub fn grammar(&self) -> &Grammar {
        &self.g
    }

    /// The switches of the checks left off for this grammar although some rule is gated on them, because their tables would pass the memory bound. A host says so to its user.
    pub fn unbuilt_checks(&self) -> Vec<&'static str> {
        [
            (
                self.head_gate_enabled && self.root_annotations.head_gate.past_bound,
                "compound_head_gate",
            ),
            (
                self.required_root_gate_enabled
                    && self.root_annotations.required_root_gate.past_bound,
                "required_root_gate",
            ),
            (
                self.root_annotations.non_head_eligible_past_bound,
                "non_head_eligible",
            ),
            (
                self.root_annotations.affixed_non_head_kinds_past_bound,
                "affixed_non_head_kinds",
            ),
        ]
        .into_iter()
        .filter_map(|(past, name)| past.then_some(name))
        .collect()
    }

    pub(crate) fn grammar_arc_clone(&self) -> Arc<Grammar> {
        Arc::clone(&self.g)
    }

    /// Whether this parser's compiled rule cache matches `switches` on the cache-level flags.
    pub fn matches_rule_cache_switches(
        &self,
        switches: &crate::engine_config::EngineSwitches,
    ) -> bool {
        let cache = &switches.cache;
        self.cache.edge_prefilter_enabled() == cache.edge_prefilter
            && self.cache.edge_index_enabled() == cache.edge_index
            && self.cache.mpr_pair_gate_enabled() == cache.mpr_pair_gate
            && self.cache.allo_req_syn_prune_enabled() == cache.allo_req_syn_prune
            && self.cache.affixed_non_head_filter_enabled() == cache.affixed_non_head_filter
            && self.cache.rule_reachability_enabled() == cache.rule_reachability
            && self.cache.site_filter() == cache.site_filter
    }

    pub(crate) fn rule_cache(&self) -> &RuleCache {
        &self.cache
    }

    /// A parser over `base`'s grammar that sees `overlay` and shares `base`'s compiled rule cache. The cache reads only
    /// the grammar, so the share is exact; `base` fixes the cache's switches, so build the result with the same
    /// [`EngineConfig`] (see [`EngineConfig::build_with_overlay_sharing`]).
    pub(crate) fn new_with_overlay_sharing(
        base: &Morpher,
        work_cap: usize,
        overlay: Arc<SuppliedRootOverlay>,
    ) -> Self {
        let mut morpher =
            Self::from_shared(Arc::clone(&base.g), work_cap, base.shared_grammar_data());
        morpher.set_overlay(overlay);
        morpher
    }

    /// Whether both parsers read the very same compiled rule cache.
    pub fn shares_rule_cache_with(&self, other: &Morpher) -> bool {
        Arc::ptr_eq(&self.cache, &other.cache)
    }

    pub fn new_with_overlay(
        g: Arc<Grammar>,
        work_cap: usize,
        overlay: Arc<SuppliedRootOverlay>,
    ) -> Self {
        let mut morpher = Self::new(g, work_cap);
        morpher.set_overlay(overlay);
        morpher
    }

    fn set_overlay(&mut self, overlay: Arc<SuppliedRootOverlay>) {
        self.overlay_keeps_tails = overlay
            .segments()
            .is_some_and(|held| self.cache.deletion_tails_admit(&held));
        self.overlay = Some(overlay);
    }

    /// What the deletion-tail filter does for this grammar, as built; a supplied root can still switch it off for this morpher.
    pub fn deletion_tail_report(&self) -> &pg_rules::cache::DeletionTailReport {
        self.cache.deletion_tail_report()
    }

    /// Compounding rules with head productivity restrictions for which `compound_head_gate` stays off, and why.
    pub fn head_gate_refusals(
        &self,
    ) -> &[(
        StratumId,
        MRuleId,
        pg_rules::morph::compound_head_gate::HeadGateRefusal,
    )] {
        &self.root_annotations.head_gate.refusals
    }

    /// Whether undoing a deletion may rely on the grammar's own roots and affixes for where the segment can stand. The filter works on the stars that leaving out redundant undoings gives, so it needs that switch too.
    pub(crate) fn deletion_tails_hold(&self) -> bool {
        self.deletion_tails
            && self.overlay_keeps_tails
            && self.remove_redundant_deletion_unapplications
    }

    /// Whether a guessing parse has anything to guess from: an authored lexical pattern or a request's wildcard roots.
    #[inline]
    pub(crate) fn guess_sources_present(&self) -> bool {
        !self.lexical_patterns.is_empty()
            || self
                .overlay
                .as_deref()
                .is_some_and(SuppliedRootOverlay::has_wildcards)
    }

    /// Whether the parse sees roots the grammar does not own: a supplied-root overlay that adds or hides one.
    pub fn has_supplied_roots(&self) -> bool {
        self.overlay
            .as_deref()
            .is_some_and(|overlay| !overlay.is_empty())
    }

    /// The compiled per-stratum root-allomorph trie index.
    pub fn root_index(&self) -> &RootAllomorphIndex {
        &self.root_index
    }

    /// The active supplied-root overlay, if any.
    pub fn supplied_overlay(&self) -> Option<&SuppliedRootOverlay> {
        self.overlay.as_deref()
    }
}

mod config;
mod generate;
mod generate_compound;
mod generate_spans;
mod generate_trace;
mod lookup;
pub(crate) use lookup::{root_applies, supplied_word};
mod head_gate;
mod non_head_lookup;
pub mod options;
pub mod outcome;
mod parse;
mod required_root_gate;
mod root_annotations;
mod trace;
mod validity;
mod wildcard_order;
use generate::{contains_feature, insert_candidate};
pub use generate::{
    AllomorphFilter, GenMorpheme, GenerateWordsOutcome, GenerateWordsStopReason, SynthesisBudget,
};
pub use generate_compound::validate_compound_plan;
pub use generate_spans::ParseSpans;
pub use generate_trace::*;
pub use pg_rules::extras::FiredRule;

#[cfg(test)]
mod sharing_tests {
    use super::*;
    use crate::{EngineConfig, RootAuthority, SuppliedRoot};

    #[test]
    fn overlay_sharing_uses_same_rule_cache_arc_and_matches_unshared_parse() {
        let xml = r#"<HermitCrabInput><Language><Name>T</Name><PartsOfSpeech><PartOfSpeech id="n"><Name>n</Name></PartOfSpeech></PartsOfSpeech><CharacterDefinitionTable id="t"><Name>T</Name><SegmentDefinitions><SegmentDefinition id="a"><Representations><Representation>a</Representation></Representations></SegmentDefinition><SegmentDefinition id="b"><Representations><Representation>b</Representation></Representations></SegmentDefinition></SegmentDefinitions></CharacterDefinitionTable><Strata><Stratum characterDefinitionTable="t"><Name>S</Name><LexicalEntries><LexicalEntry id="official-a" partOfSpeech="n"><Gloss>official</Gloss><Allomorphs><Allomorph id="ao"><PhoneticShape>a</PhoneticShape></Allomorph></Allomorphs></LexicalEntry></LexicalEntries></Stratum></Strata></Language></HermitCrabInput>"#;
        let grammar = Arc::new(pg_grammar::load(xml).unwrap());
        let config = EngineConfig::cli();
        let base = config.build(Arc::clone(&grammar));
        let overlay = Arc::new(
            SuppliedRootOverlay::build(
                &grammar,
                vec![SuppliedRoot {
                    entry_id: "pgl_b".into(),
                    realization_id: "pgl_b:sig0".into(),
                    lexical_spelling: "b".into(),
                    gloss: "added".into(),
                    syn_fs: FeatureStruct::EMPTY,
                    mpr: MprSet::EMPTY,
                    stratum: StratumId(0),
                    authority: RootAuthority::Supplied,
                }],
            )
            .unwrap(),
        );
        let shared = config.build_with_overlay_sharing(&base, Arc::clone(&overlay));
        let unshared = config.build_with_overlay(Arc::clone(&grammar), overlay);
        assert!(Arc::ptr_eq(&shared.cache, &base.cache));
        assert!(Arc::ptr_eq(
            &shared.root_annotations,
            &base.root_annotations
        ));
        assert!(Arc::ptr_eq(
            &shared.final_template_facts,
            &base.final_template_facts
        ));
        assert!(Arc::ptr_eq(
            &shared.partial_aware_reach,
            &base.partial_aware_reach
        ));
        assert!(Arc::ptr_eq(&shared.root_index, &base.root_index));
        assert!(Arc::ptr_eq(
            &shared.lexical_patterns,
            &base.lexical_patterns
        ));
        assert!(!Arc::ptr_eq(&unshared.cache, &base.cache));
        assert!(!Arc::ptr_eq(&unshared.root_index, &base.root_index));
        for word in ["a", "b", "ab"] {
            let a = shared.parse_word(word);
            let b = unshared.parse_word(word);
            assert_eq!(a.analyses, b.analyses);
            assert_eq!(a.structured, b.structured);
            assert_eq!(
                (
                    a.capped,
                    a.capture_capped,
                    a.word_mem_capped,
                    a.invalid_shape,
                    a.timed_out,
                    a.guessed,
                    a.candidates_generated,
                    a.work_steps,
                ),
                (
                    b.capped,
                    b.capture_capped,
                    b.word_mem_capped,
                    b.invalid_shape,
                    b.timed_out,
                    b.guessed,
                    b.candidates_generated,
                    b.work_steps,
                )
            );
            assert_eq!(shared.deletion_tails_hold(), unshared.deletion_tails_hold());
        }
    }
}
