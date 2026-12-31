//! The rule cache's pruners and the switches that turn them off: each pruner is consulted only through here, so a switched-off one cannot be read by mistake.

use pg_grammar_model::model::{Grammar, MRuleId, StratumId, TableId};

use crate::immutable_syn::ImmutableSyn;
use crate::morph::edge_index::{EdgeCandidates, EdgeIndex};
use crate::morph::rule_reachability::{DeadRules, RuleReachability};
use crate::pair_gate::MprDeadPairs;
use crate::partial_lookahead::PartialRuleLookAhead;
use crate::required_slots::RequiredSlotTables;
use crate::rewrite::site_filter::SiteFilterMode;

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

/// The read-only pruning tables compiled once with the rule cache, under one set of switches.
pub(crate) struct AnalysisGates {
    pub(super) switches: CacheSwitches,
    /// Packed necessary-edge candidate rows.
    pub(super) edge_index: EdgeIndex,
    /// Adjacent affix pairs whose outer required-feature gate can never pass.
    pub(super) mpr_dead_pairs: MprDeadPairs,
    /// Immutable projections of affix allomorph `required_syn_fs` constraints.
    pub(super) immutable_syn: ImmutableSyn,
    /// Per-word dead-rule reachability index.
    pub(super) rule_reachability: RuleReachability,
    /// The canonicalized required-slot look-ahead tables.
    pub(super) required_slots: RequiredSlotTables,
    /// Shape-based look-ahead for owed synthesis-partial rules.
    pub(super) partial_lookahead: PartialRuleLookAhead,
}

impl AnalysisGates {
    pub(super) fn edge_candidates(
        &self,
        g: &Grammar,
        table: TableId,
        shape: &pg_shape::Shape,
    ) -> Option<EdgeCandidates<'_>> {
        if !self.switches.edge_prefilter || !self.switches.edge_index {
            return None;
        }
        self.edge_index.candidates(g, table, shape)
    }

    pub(super) fn dead_rules(
        &self,
        g: &Grammar,
        stratum: StratumId,
        shape: &pg_shape::Shape,
        allow_syn_mpr: bool,
    ) -> DeadRules {
        if !self.switches.rule_reachability {
            return DeadRules::empty();
        }
        self.rule_reachability
            .dead_rules(g, stratum, shape, allow_syn_mpr)
    }

    pub(super) fn rule_immutable_allo_syn(&self, mrid: MRuleId) -> &pg_featstruct::FeatureStruct {
        if self.switches.allo_req_syn_prune {
            self.immutable_syn.rule(mrid)
        } else {
            &pg_featstruct::FeatureStruct::EMPTY
        }
    }

    pub(super) fn mpr_dead_pairs(&self) -> Option<&MprDeadPairs> {
        (self.switches.mpr_pair_gate && !self.mpr_dead_pairs.is_empty())
            .then_some(&self.mpr_dead_pairs)
    }
}
