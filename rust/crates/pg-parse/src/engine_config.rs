//! The named engine configurations: the one place a host's caps and parser switches are chosen.
//!
//! A host picks a constructor ([`EngineConfig::cli`], [`EngineConfig::native_abi`], [`EngineConfig::browser`]) and
//! overrides only what its own flags say; [`EngineConfig::build`] is then the one chain that makes a [`Morpher`].

use std::sync::Arc;
use std::time::Duration;

use pg_grammar_model::model::Grammar;

use pg_rules::required_slots::RequiredSlotLookahead;
use pg_rules::rewrite::site_filter::SiteFilterMode;

use crate::morpher::{Morpher, DEFAULT_WORD_MEM_CAP_BYTES, EARLY_ROOT_CHECK_WORDS};

/// Flags baked into the compiled rule cache.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CacheSwitches {
    /// The analysis edge-segment prefilter; it never changes an analysis, only matcher work.
    pub edge_prefilter: bool,
    /// The rule-level edge index and the refusal of an affix at dispatch, independent of the allomorph prefilter.
    pub edge_index: bool,
    /// The adjacent-rule MPR pair gate; it never changes an analysis, only search work.
    pub mpr_pair_gate: bool,
    /// Immutable `allo.required_syn_fs` narrowing/replay and right-edge required-segment pruning (#1691); it never changes an analysis.
    pub allo_req_syn_prune: bool,
    /// The lexicon filter of the bounded pass for an affixed compound non-head; it never changes an analysis, only which rules the pass unapplies.
    pub affixed_non_head_filter: bool,
    /// Per-word dead-rule reachability filter over required segments and compounding/affix syntactic and MPR reachability; it never changes an analysis, only work.
    pub rule_reachability: bool,
    /// The skip of a rewrite rule with no site on a shape; its own work is counted, so a word near the work cap can stop or finish differently.
    pub site_filter: SiteFilterMode,
}

impl CacheSwitches {
    /// Production: every cache-level optimisation on.
    pub const fn production() -> Self {
        Self {
            edge_prefilter: true,
            edge_index: true,
            mpr_pair_gate: true,
            allo_req_syn_prune: true,
            affixed_non_head_filter: true,
            rule_reachability: true,
            site_filter: SiteFilterMode::On,
        }
    }
}

impl Default for CacheSwitches {
    fn default() -> Self {
        Self::production()
    }
}

/// Flags applied directly to search behaviour on the parser.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SearchSwitches {
    /// Reuse of a compounding rule's splits of an equal shape within one word; it never changes an analysis, only work.
    pub compound_rows: bool,
    /// Dropping of a compounding split whose head no root can start; it never changes an analysis, only work. A trace, a recorder that asks for every split, supplied or guessed roots and the census see every split regardless.
    pub compound_head_gate: bool,
    /// Refusal of a null affix whose required features no root in the word can give; it never changes an analysis, only work. A trace, a recorder that asks for every split, partials, guessed roots and the census unapply every affix regardless.
    pub required_root_gate: bool,
    /// The lookup-time stem-name and MPR replay; it never changes an analysis.
    pub lookup_replay: bool,
    /// The grammar-derived final-template pruning of analysis, including the partial-aware refusal in a stratum with a partial rule that no word can reach; `always_enforce_final_templates` still forces the plain form.
    pub final_template_pruning: bool,
    /// The output size from which the last-analysed stratum drops the alternatives of a word no root matches; `None` never does.
    pub early_root_check_from: Option<usize>,
    /// C# `Morpher.PruneDisagreeingCopies` for repeated affix-process copies.
    pub prune_disagreeing_copies: bool,
    /// Undoing a deletion puts a segment only suffixes hold back only where the rest of the word can follow it. It is meant to lose no reading; it can find readings the grammar generates and the search without it misses (`docs/divergences/gh-1556-deletion-filter-finds-more.md`).
    pub deletion_tails: bool,
    /// C# `Morpher.RequiredSlotLookahead`; `None` keeps the parser's own (`On`, or what `HC_RSL=off|shadow|on` names).
    pub required_slot_lookahead: Option<RequiredSlotLookahead>,
}

impl SearchSwitches {
    /// Production: every search-level optimisation on.
    pub const fn production() -> Self {
        Self {
            compound_rows: true,
            compound_head_gate: true,
            required_root_gate: true,
            lookup_replay: true,
            final_template_pruning: true,
            early_root_check_from: Some(EARLY_ROOT_CHECK_WORDS),
            prune_disagreeing_copies: true,
            deletion_tails: true,
            required_slot_lookahead: None,
        }
    }
}

impl Default for SearchSwitches {
    fn default() -> Self {
        Self::production()
    }
}

/// The experiment switches: each turns one optimisation or one C# toggle off (or, for the lookahead, to another mode)
/// so a gate test can prove a finished search has the same analyses either way, but the filter's work is counted, so a word near the work cap can differ. `Default` is production.
///
/// These are for gate tests and measurements. No host request carries them: `serve`, the C ABI and WebAssembly take
/// their configuration from a named [`EngineConfig`] constructor, which holds the defaults. A configuration that
/// differs from the defaults changes `configHash`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EngineSwitches {
    /// Flags baked into the compiled rule cache.
    pub cache: CacheSwitches,
    /// Flags applied directly to search behaviour on the parser.
    pub search: SearchSwitches,
}

impl EngineSwitches {
    /// Production: every optimisation on.
    pub const fn production() -> Self {
        Self {
            cache: CacheSwitches::production(),
            search: SearchSwitches::production(),
        }
    }

    /// Whether these are the production values.
    pub fn is_production(&self) -> bool {
        *self == Self::production()
    }
}

impl Default for EngineSwitches {
    fn default() -> Self {
        Self::production()
    }
}

/// The per-word bounds and parser switches that change an answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EngineConfig {
    /// Work steps one word may spend; `usize::MAX` is unbounded.
    pub work_cap: usize,
    /// Limit on one bounded generation run, in work steps and seed choices.
    pub generation_cap: usize,
    /// Retained parser-state ceiling per word in bytes; `None` is unbounded.
    pub word_mem_cap: Option<usize>,
    /// Aggregate byte ceiling across optional two-generation memo caches (split equally per table); `None` uses the 1 MiB default.
    pub memo_cap_bytes: Option<usize>,
    /// Wall-clock ceiling per word; `None` is off.
    pub word_timeout: Option<Duration>,
    /// An explicit guess switch; `None` keeps the grammar's `GuessRoots`.
    pub guess: Option<bool>,
    /// Refuse guessed roots matching a listed stem case-sensitively in NFD.
    pub refuse_listed_stem_guesses: bool,
    /// An explicit redundant-deletion-unapplication switch; `None` keeps Machine's default, on.
    pub redundant_deletions: Option<bool>,
    /// Bound on the capture state one word's affix matching may hold at once, in estimated bytes; `None` is unbounded. A word that reaches it stops with `ParseOutcome::capture_capped`.
    pub capture_cap: Option<usize>,
    /// An explicit `AlwaysEnforceFinalTemplates` switch; `None` keeps the grammar's own (FieldWorks `<HC><MakePartialsFinal>`).
    pub always_enforce_final_templates: Option<bool>,
    /// The experiment switches; production values in every named constructor.
    pub switches: EngineSwitches,
}

impl EngineConfig {
    /// The command line and `serve`: a runaway guard of 5,000,000,000 work steps, the cap a 50,000,000-attempt limit implied at 100 work steps per attempt.
    pub const fn cli() -> Self {
        let work_cap = if usize::BITS >= 64 {
            5_000_000_000_u64 as usize
        } else {
            usize::MAX
        };
        Self {
            work_cap,
            generation_cap: work_cap,
            word_mem_cap: Some(DEFAULT_WORD_MEM_CAP_BYTES),
            memo_cap_bytes: Some(pg_fst::work::DEFAULT_MEMO_CAP_BYTES),
            word_timeout: None,
            guess: None,
            refuse_listed_stem_guesses: false,
            redundant_deletions: None,
            capture_cap: Some(pg_fst::work::DEFAULT_RETAINED_CAP_BYTES),
            always_enforce_final_templates: None,
            switches: EngineSwitches::production(),
        }
    }

    /// The C ABI v1: bounded so a native host cannot trigger an unbounded-memory runaway by loading a grammar and parsing; `hc_grammar_load` takes no cap, so another budget needs a new ABI version.
    pub const fn native_abi() -> Self {
        Self {
            work_cap: 50_000_000,
            generation_cap: 500_000,
            ..Self::cli()
        }
    }

    /// WebAssembly: a 32-bit `usize` and bounded linear memory.
    pub const fn browser() -> Self {
        Self {
            work_cap: 10_000_000,
            generation_cap: 100_000,
            ..Self::cli()
        }
    }

    /// No work, memory or generation limit: a pathological word runs until it finishes.
    pub const fn without_limits() -> Self {
        Self {
            work_cap: usize::MAX,
            generation_cap: usize::MAX,
            word_mem_cap: None,
            ..Self::cli()
        }
    }

    /// The configuration the generate op runs under: one bound, 50,000,000, for work and generation alike.
    pub const fn for_generation(self) -> Self {
        Self {
            work_cap: GENERATION_WORK_CAP,
            generation_cap: GENERATION_WORK_CAP,
            ..self
        }
    }

    pub const fn with_work_cap(mut self, work_cap: usize) -> Self {
        self.work_cap = work_cap;
        self.generation_cap = work_cap;
        self
    }

    /// Sets the limit on one bounded generation run on its own; [`with_work_cap`](Self::with_work_cap) sets both.
    pub const fn with_generation_cap(mut self, generation_cap: usize) -> Self {
        self.generation_cap = generation_cap;
        self
    }

    pub const fn with_capture_cap(mut self, cap: Option<usize>) -> Self {
        self.capture_cap = cap;
        self
    }

    pub const fn with_always_enforce_final_templates(mut self, enforce: Option<bool>) -> Self {
        self.always_enforce_final_templates = enforce;
        self
    }

    /// For gate tests and measurements; see [`EngineSwitches`].
    pub const fn with_switches(mut self, switches: EngineSwitches) -> Self {
        self.switches = switches;
        self
    }

    pub const fn with_word_mem_cap(mut self, cap: Option<usize>) -> Self {
        self.word_mem_cap = cap;
        self
    }

    pub const fn with_memo_cap_bytes(mut self, cap: Option<usize>) -> Self {
        self.memo_cap_bytes = cap;
        self
    }

    pub const fn with_word_timeout(mut self, timeout: Option<Duration>) -> Self {
        self.word_timeout = timeout;
        self
    }

    pub const fn with_guess(mut self, guess: Option<bool>) -> Self {
        self.guess = guess;
        self
    }

    pub const fn with_refuse_listed_stem_guesses(mut self, refuse: bool) -> Self {
        self.refuse_listed_stem_guesses = refuse;
        self
    }

    pub const fn with_redundant_deletions(mut self, on: Option<bool>) -> Self {
        self.redundant_deletions = on;
        self
    }

    /// What changes an answer beyond the limits, guess and deletion switches `configHash` already names: the capture cap, the final-template override, listed-stem guess refusal and the experiment switches. `None` for a named constructor, so only a configuration that sets one of them changes the hash.
    pub fn identity_overrides(&self) -> Option<String> {
        let named = Self::cli();
        (self.capture_cap != named.capture_cap
            || self.always_enforce_final_templates.is_some()
            || self.refuse_listed_stem_guesses
            || !self.switches.is_production())
        .then(|| {
            format!(
                "{:?}",
                (
                    self.capture_cap,
                    self.always_enforce_final_templates,
                    self.refuse_listed_stem_guesses,
                    self.switches
                )
            )
        })
    }

    /// The one chain that makes a parser from a grammar under this configuration.
    pub fn build(&self, grammar: Arc<Grammar>) -> Morpher {
        Morpher::new(grammar, self.work_cap).configure(self)
    }

    /// [`build`](Self::build) for a parser that also sees a supplied-root overlay.
    pub fn build_with_overlay(
        &self,
        grammar: Arc<Grammar>,
        overlay: Arc<crate::SuppliedRootOverlay>,
    ) -> Morpher {
        Morpher::new_with_overlay(grammar, self.work_cap, overlay).configure(self)
    }

    /// [`build_with_overlay`](Self::build_with_overlay) reusing `base`'s compiled rule cache when its
    /// cache-level switches match `self.switches`; otherwise rebuilds so `self.switches` take effect.
    pub fn build_with_overlay_sharing(
        &self,
        base: &Morpher,
        overlay: Arc<crate::SuppliedRootOverlay>,
    ) -> Morpher {
        if base.matches_rule_cache_switches(&self.switches) {
            Morpher::new_with_overlay_sharing(base, self.work_cap, overlay)
                .configure_sharing_cache(self)
        } else {
            self.build_with_overlay(base.grammar_arc_clone(), overlay)
        }
    }
}

/// The work and generation bound of the service's `generate` op.
pub const GENERATION_WORK_CAP: usize = 50_000_000;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_named_configuration_keeps_its_numbers() {
        let cli = EngineConfig::cli();
        assert_eq!(
            (cli.work_cap, cli.generation_cap),
            (5_000_000_000, 5_000_000_000)
        );
        let abi = EngineConfig::native_abi();
        assert_eq!((abi.work_cap, abi.generation_cap), (50_000_000, 500_000));
        let web = EngineConfig::browser();
        assert_eq!((web.work_cap, web.generation_cap), (10_000_000, 100_000));
        for config in [cli, abi, web] {
            assert_eq!(config.word_mem_cap, Some(DEFAULT_WORD_MEM_CAP_BYTES));
            assert_eq!(config.word_timeout, None);
        }
    }

    #[test]
    fn a_named_configuration_carries_only_production_switches() {
        for config in [
            EngineConfig::cli(),
            EngineConfig::native_abi(),
            EngineConfig::browser(),
            EngineConfig::without_limits(),
        ] {
            assert!(config.switches.is_production());
            assert_eq!(config.identity_overrides(), None);
        }
        let off = EngineConfig::cli().with_switches(EngineSwitches {
            search: SearchSwitches {
                lookup_replay: false,
                ..SearchSwitches::default()
            },
            ..EngineSwitches::default()
        });
        assert!(off.identity_overrides().is_some());
    }

    #[test]
    fn generation_bound_replaces_both_caps_and_keeps_the_rest() {
        let config = EngineConfig::cli().with_guess(Some(true)).for_generation();
        assert_eq!(
            (config.work_cap, config.generation_cap),
            (50_000_000, 50_000_000)
        );
        assert_eq!(config.guess, Some(true));
    }
}
