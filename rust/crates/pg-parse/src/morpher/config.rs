//! Applying an [`EngineConfig`] to a built parser, and reading back what the parser applies.

use std::sync::Arc;
use std::time::Duration;

use pg_grammar_model::model::{AllomorphId, LexEntryId};

use super::Morpher;
use crate::engine_config::EngineConfig;
use crate::morpher::options::ParseOptions;

impl Morpher {
    /// Applies `config` over the grammar's own settings and the constructor's defaults. The one place a parser's caps and switches are set: [`EngineConfig::build`] is its only caller.
    pub(crate) fn configure(self, config: &EngineConfig) -> Self {
        let mut morpher = self.configure_without_cache(config);
        let switches = &config.switches;
        morpher.cache = Arc::new(
            Arc::try_unwrap(morpher.cache)
                .unwrap_or_else(|_| unreachable!("a freshly built parser owns its cache"))
                .with_edge_prefilter(switches.edge_prefilter)
                .with_edge_index(switches.edge_index)
                .with_mpr_pair_gate(switches.mpr_pair_gate)
                .with_allo_req_syn_prune(switches.allo_req_syn_prune)
                .with_affixed_non_head_filter(switches.affixed_non_head_filter)
                .with_rule_reachability(switches.rule_reachability)
                .with_site_filter(switches.site_filter),
        );
        morpher
    }

    /// [`configure`](Self::configure) for a parser whose rule cache is another parser's, already switched by the same `config`.
    pub(crate) fn configure_sharing_cache(self, config: &EngineConfig) -> Self {
        self.configure_without_cache(config)
    }

    fn configure_without_cache(mut self, config: &EngineConfig) -> Self {
        self.generation_cap = config.generation_cap;
        self.word_mem_cap = config.word_mem_cap;
        self.memo_cap_bytes = config.memo_cap_bytes;
        self.word_timeout = config.word_timeout;
        self.capture_cap = config.capture_cap;
        if let Some(enforce) = config.always_enforce_final_templates {
            self.always_enforce_final_templates = enforce;
        }
        if let Some(guess) = config.guess {
            self.guess_roots = guess;
        }
        if let Some(on) = config.redundant_deletions {
            self.remove_redundant_deletion_unapplications = on;
        }
        let switches = &config.switches;
        self.compound_rows = switches.compound_rows;
        self.head_gate_enabled = switches.compound_head_gate;
        self.required_root_gate_enabled = switches.required_root_gate;
        self.prune_final_templates = switches.final_template_pruning;
        self.early_root_check_from = switches.early_root_check_from;
        self.prune_disagreeing_copies = switches.prune_disagreeing_copies;
        self.deletion_tails = switches.deletion_tails;
        if let Some(mode) = switches.required_slot_lookahead {
            self.required_slot_lookahead = mode;
        }
        if !switches.lookup_replay {
            self.lookup_replay = None;
        }
        self
    }

    /// The `MaxStemCount` this parser applies (the grammar's).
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

    /// Whether the project's host guesses roots (the grammar's, or `EngineConfig::guess`).
    pub fn guess_roots(&self) -> bool {
        self.guess_roots
    }

    /// The per-call options the project's own host passes, as FieldWorks `HCParser` passes `guessRoot` to `Morpher.ParseWord`.
    pub fn project_parse_options(&self) -> ParseOptions {
        ParseOptions::default().with_guess_root(self.guess_roots)
    }

    /// Whether this parser prunes redundant deletion unapplications.
    pub fn remove_redundant_deletion_unapplications(&self) -> bool {
        self.remove_redundant_deletion_unapplications
    }

    /// Feature-set operations the lookup replay has spent so far; 0 when it is off.
    pub fn lookup_replay_work(&self) -> u64 {
        self.lookup_replay.as_ref().map_or(0, |r| r.work())
    }

    /// The lexical-pattern root allomorphs partitioned out of the trie (C#'s `_lexicalPatterns`), flat across all strata in document order; read by guess.
    #[inline]
    pub fn lexical_patterns(&self) -> &[(AllomorphId, LexEntryId)] {
        &self.lexical_patterns
    }

    /// The configured per-word work cap (`usize::MAX` when unbounded).
    pub fn work_cap(&self) -> usize {
        self.work_cap
    }

    /// The configured per-word wall-clock allowance, if any.
    pub fn word_timeout(&self) -> Option<Duration> {
        self.word_timeout
    }
}
