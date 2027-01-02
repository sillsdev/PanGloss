//! Immutable compiled-grammar runtime state held per grammar slot inside a [`crate::Session`].

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use pg_grammar::model::{Grammar, MRuleId};
use pg_grammar::stats_identity::StatsIdentityCatalog;
use pg_grammar::trace_identity::TraceRuleIdentities;
use pg_parse::{EngineConfig, Morpher, ParseOptions};
use serde_json::Value;

use crate::cost_table::{CostTable, CostTableWire, CostTables};
use crate::envelope::Limits;
use crate::feature_abbr::FeatureAbbreviations;
use crate::rich_trace::TraceMetadata;
use crate::session::{
    Engine, GrammarEntry, GrammarIdParts, GrammarInput, LoadReport, WritingSystems,
};
use crate::session_slot::{
    compute_bound_languages, compute_slot_inputs_stamp, compute_static_inputs_hash, hash_config,
    ConfigIdentity, Segmentation,
};

/// Lazily built morphological-rule trace identities and `ruleId` lookup map for one loaded grammar.
pub(crate) struct RuleIdentities {
    pub(crate) identities: TraceRuleIdentities,
    pub(crate) key_to_rule: HashMap<String, MRuleId>,
}

impl RuleIdentities {
    pub(crate) fn build(grammar: &Grammar) -> Self {
        let identities = TraceRuleIdentities::build(grammar);
        let key_to_rule = (0..grammar.mrules.len())
            .map(|i| {
                let mrid = MRuleId(i as u32);
                (identities.morph_rule(mrid).key.clone(), mrid)
            })
            .collect();
        Self {
            identities,
            key_to_rule,
        }
    }
}

/// Immutable (plus lazily compiled) runtime artifacts for one loaded grammar; mutable state lives in [`crate::workspace_overlay::WorkspaceOverlay`].
pub(crate) struct GrammarRuntime {
    pub(crate) grammar: Arc<Grammar>,
    pub(crate) morpher: OnceLock<Arc<Morpher>>,
    cost_tables: Mutex<CostTables>,
    pub(crate) tier0: OnceLock<Arc<pg_pack::Tier0AcceptedList>>,
    pub(crate) speller_weights: OnceLock<Arc<crate::suggest_weights::SuggestWeights>>,
    pub(crate) morphlm_report: OnceLock<crate::ranking::MorphLmReport>,
    #[cfg(feature = "morphlm")]
    pub(crate) morphlm: OnceLock<Arc<crate::ranking::MorphLmRuntime>>,
    pub(crate) lexicon_source: String,
    pub(crate) config: EngineConfig,
    pub(crate) opts: ParseOptions,
    pub(crate) report: LoadReport,
    pub(crate) script_inventory: OnceLock<crate::script::Inventory>,
    /// Static grammar lexicon trigrams (root allomorphs + affix shapes, never SuppliedRoots).
    pub(crate) static_ngrams: OnceLock<pg_analyzer::NgramProfile>,
    /// Static root/stem character n-gram fallback index keyed by casing (`None` vs `"tr"`).
    pub(crate) root_ngrams: crate::ops::suggest::root_ngram::BaseRootNgrams,
    pub(crate) alphabet: OnceLock<crate::candidates::Alphabet>,
    pub(crate) identities: OnceLock<StatsIdentityCatalog>,
    pub(crate) rule_identities: OnceLock<RuleIdentities>,
    pub(crate) translator:
        OnceLock<Result<crate::translation::Translator, pg_translate::Unavailable>>,
    pub(crate) feature_abbreviations: FeatureAbbreviations,
    pub(crate) lexicon_search_rows: OnceLock<Vec<crate::ops::lexicon_search::IndexedRow>>,
    pub(crate) lexicon_entry_index: OnceLock<crate::ops::lexicon_entry::LexiconEntryIndex>,
    pub(crate) predict_prefix_index: OnceLock<crate::ops::predict::EdgePrefixIndex>,
    pub(crate) constrain_cache: OnceLock<crate::ops::constrain::ConstrainGrammarCache>,
    pub(crate) parsable_class_catalog: OnceLock<Result<pg_lexicon::ClassCatalog, String>>,
    pub(crate) grammar_id_parts: GrammarIdParts,
    pub(crate) grammar_id: String,
    pub(crate) config_hash: String,
    pub(crate) static_inputs_hash: String,
    pub(crate) segmentation: Segmentation,
    pub(crate) bound_languages: Vec<String>,
    pub(crate) screens: Arc<crate::screen::builds::ScreenBuilds>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) project_path: Option<std::path::PathBuf>,
}

impl GrammarRuntime {
    /// What word translation reads of this grammar, built on first use.
    pub(crate) fn translator(
        &self,
    ) -> Result<&crate::translation::Translator, pg_translate::Unavailable> {
        self.translator
            .get_or_init(|| crate::translation::Translator::of(&self.grammar))
            .as_ref()
            .map_err(|why| *why)
    }

    pub(crate) fn new(input: GrammarInput, engine: &Engine, ceilings: &Limits) -> Self {
        let GrammarInput {
            grammar,
            source,
            config,
            report,
            language_override,
        } = input;
        let grammar_id_parts = GrammarIdParts::new(&source, engine);
        let guess_roots = config.guess.unwrap_or(grammar.guess_roots);
        let identity = ConfigIdentity {
            limits: ceilings,
            guess_roots,
            remove_redundant_deletion_unapplications: config.redundant_deletions.unwrap_or(true),
            engine_overrides: config.identity_overrides(),
            dictionaries: Vec::new(),
        };
        let segmentation = Segmentation::new(&report.metadata, language_override.as_deref());
        let bound_languages =
            compute_bound_languages(&report.metadata, language_override.as_deref());
        let config_hash = hash_config(&identity);
        let grammar_id = grammar_id_parts.id();
        let feature_abbreviations = FeatureAbbreviations::for_grammar(&grammar);
        let static_inputs_hash = compute_static_inputs_hash(
            &grammar_id,
            &config_hash,
            &segmentation,
            &report.metadata,
            &[],
        );
        let screens = crate::screen::builds::ScreenBuilds::new(
            Arc::clone(&grammar),
            crate::screen::BuildLimits::default().bytes,
        );
        screens.use_guess(config.guess);
        Self {
            opts: ParseOptions::default()
                .with_guess_root(guess_roots)
                .with_refuse_listed_stem_guesses(config.refuse_listed_stem_guesses),
            grammar,
            morpher: OnceLock::new(),
            cost_tables: Mutex::new(CostTables::new()),
            tier0: OnceLock::new(),
            speller_weights: OnceLock::new(),
            morphlm_report: OnceLock::new(),
            #[cfg(feature = "morphlm")]
            morphlm: OnceLock::new(),
            lexicon_source: source.semantic_hash,
            config,
            report,
            script_inventory: OnceLock::new(),
            static_ngrams: OnceLock::new(),
            root_ngrams: crate::ops::suggest::root_ngram::BaseRootNgrams::default(),
            alphabet: OnceLock::new(),
            identities: OnceLock::new(),
            rule_identities: OnceLock::new(),
            translator: OnceLock::new(),
            feature_abbreviations,
            lexicon_search_rows: OnceLock::new(),
            lexicon_entry_index: OnceLock::new(),
            predict_prefix_index: OnceLock::new(),
            constrain_cache: OnceLock::new(),
            parsable_class_catalog: OnceLock::new(),
            grammar_id,
            grammar_id_parts,
            config_hash,
            static_inputs_hash,
            segmentation,
            bound_languages,
            screens,
            #[cfg(not(target_arch = "wasm32"))]
            project_path: None,
        }
    }

    pub(crate) fn matches_language(&self, tag: &str) -> bool {
        self.bound_languages
            .iter()
            .any(|lang| lang.eq_ignore_ascii_case(tag))
    }

    pub(crate) fn matched_language(&self, tag: &str) -> Option<&str> {
        self.bound_languages
            .iter()
            .find(|lang| lang.eq_ignore_ascii_case(tag))
            .map(String::as_str)
    }

    pub(crate) fn grammar_morpher(&self) -> &Arc<Morpher> {
        self.morpher
            .get_or_init(|| Arc::new(self.config.build(Arc::clone(&self.grammar))))
    }

    pub(crate) fn constrain_cache(&self) -> &crate::ops::constrain::ConstrainGrammarCache {
        self.constrain_cache
            .get_or_init(|| crate::ops::constrain::ConstrainGrammarCache::build(&self.grammar))
    }

    /// Cached [`pg_lexicon::ClassCatalog::of_parsable_roots`] for this grammar, built on first use.
    pub(crate) fn parsable_class_catalog(&self) -> Result<&pg_lexicon::ClassCatalog, &str> {
        self.parsable_class_catalog
            .get_or_init(|| pg_lexicon::ClassCatalog::of_parsable_roots(&self.grammar))
            .as_ref()
            .map_err(String::as_str)
    }

    pub(crate) fn rule_identities(&self) -> &RuleIdentities {
        self.rule_identities
            .get_or_init(|| RuleIdentities::build(&self.grammar))
    }

    /// Returns the warm compiled [`CostTable`] for `wire`, compiling and caching it on first use.
    pub(crate) fn cost_table(&self, wire: &CostTableWire) -> Result<Arc<CostTable>, String> {
        self.cost_tables
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(wire)
    }

    pub(crate) fn trace_metadata(&self) -> &TraceMetadata {
        &self.report.metadata
    }

    pub(crate) fn diagnostics(&self) -> Value {
        if self.report.diagnostics.is_null() {
            Value::Array(Vec::new())
        } else {
            self.report.diagnostics.clone()
        }
    }

    pub(crate) fn entry(
        &self,
        default: bool,
        marks: &crate::SpellingMarks,
        lists: &crate::HeldWordLists,
        lexicon_hash: &str,
        has_script_inventory: bool,
        text_policy_sha256: Option<&str>,
    ) -> GrammarEntry {
        let inputs_stamp = compute_slot_inputs_stamp(
            &self.static_inputs_hash,
            &self.bound_languages,
            marks,
            lists,
            lexicon_hash,
            text_policy_sha256,
        );
        GrammarEntry {
            grammar_id: self.grammar_id.clone(),
            grammar_id_parts: self.grammar_id_parts.clone(),
            language_name: pg_lexicon::lexicon_grammar_name(&self.grammar),
            languages: self.bound_languages.clone(),
            default: default.then_some(true),
            config_hash: self.config_hash.clone(),
            inputs_stamp,
            writing_systems: WritingSystems::from_metadata(&self.report.metadata),
            has_script_inventory,
            diagnostics: self.diagnostics(),
            timing: self.report.timing,
            training_counts: None,
        }
    }
}
