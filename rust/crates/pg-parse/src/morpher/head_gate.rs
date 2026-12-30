//! The bounded per-parser table behind `compound_head_gate` (#1812, #1874): the trie nodes under which lies a root that may start a gated rule's head shape.

use std::collections::HashMap;

use pg_grammar_model::model::{Grammar, LexEntryId, MRuleId, StratumId};
use pg_rules::grammar_facts::GrammarFacts;
use pg_rules::morph::compound_head_gate::{head_gate_checked, EdgeRoots, HeadGateRefusal};

use crate::overlay::SuppliedRootOverlay;
use crate::root_trie::{EligibleNodes, RootAllomorphIndex};

#[derive(Default)]
pub(super) struct HeadGate {
    /// The roots that may start a gated head shape, in one stratum's trie.
    nodes: Vec<(StratumId, EdgeRoots, EligibleNodes)>,
    /// For a gated rule met in a stratum, its `EdgeRoots` and the `nodes` of that stratum and those before it.
    rules: HashMap<(StratumId, MRuleId), (EdgeRoots, Vec<usize>)>,
    /// Compounding rules with head productivity restrictions that were refused, and why.
    pub(super) refusals: Vec<(StratumId, MRuleId, HeadGateRefusal)>,
    /// Gated rules were left unchecked because the table would pass the bound.
    pub(super) past_bound: bool,
}

impl HeadGate {
    pub(super) fn build_within(
        g: &Grammar,
        facts: &GrammarFacts,
        index: &RootAllomorphIndex,
        max_bytes: usize,
    ) -> Self {
        let mut out = HeadGate::default();
        let mut bytes = 0;
        for (si, sd) in g.strata.iter().enumerate() {
            let stratum = StratumId(si as u8);
            for &rule in &sd.mrules {
                let edge = match head_gate_checked(g, facts, stratum, rule) {
                    Some(Ok(edge)) => edge,
                    Some(Err(reason)) => {
                        out.refusals.push((stratum, rule, reason));
                        continue;
                    }
                    None => continue,
                };
                let mut of_rule = Vec::new();
                for target in (0..=si).map(|j| StratumId(j as u8)) {
                    if g.strata[target.0 as usize].entries.is_empty() {
                        continue;
                    }
                    let known = out
                        .nodes
                        .iter()
                        .position(|(t, e, _)| *t == target && *e == edge);
                    let at = known.unwrap_or_else(|| {
                        let nodes = index.trie(target).eligible_nodes(&mut |le: LexEntryId| {
                            let entry = &g.entries[le.0 as usize];
                            edge.admits(g, g.fs_interner.get(entry.syn_fs), &entry.mpr)
                        });
                        bytes += nodes.bytes();
                        out.nodes.push((target, edge.clone(), nodes));
                        out.nodes.len() - 1
                    });
                    if bytes > max_bytes {
                        return HeadGate {
                            refusals: out.refusals,
                            past_bound: true,
                            ..Default::default()
                        };
                    }
                    of_rule.push(at);
                }
                out.rules.insert((stratum, rule), (edge, of_rule));
            }
        }
        out
    }

    pub(super) fn bytes(&self) -> usize {
        self.nodes.iter().map(|(_, _, n)| n.bytes()).sum()
    }

    /// See `NonHeadLookup::head_root_at_edge`.
    pub(super) fn root_at_edge(
        &self,
        g: &Grammar,
        index: &RootAllomorphIndex,
        overlay: Option<&SuppliedRootOverlay>,
        stratum: StratumId,
        rule: MRuleId,
        shape: &dyn Fn() -> pg_shape::Shape,
    ) -> Option<bool> {
        let (edge, targets) = self.rules.get(&(stratum, rule))?;
        let mut shape = shape();
        // A head handed to an earlier stratum is looked up with its pinned identities dropped, which can only match more.
        if stratum.0 > 0 {
            shape = shape.unpinned();
        }
        for &at in targets {
            let (target, _, eligible) = &self.nodes[at];
            if index.has_eligible_prefix(g, *target, &shape, eligible)? {
                return Some(true);
            }
        }
        // Added roots are not in the table. An added root carries the features its class gave it and no others.
        if let Some(overlay) = overlay {
            for target in (0..=stratum.0).map(StratumId) {
                if overlay.has_root_at_edge(g, target, &shape, edge)? {
                    return Some(true);
                }
            }
        }
        Some(false)
    }
}

#[cfg(test)]
mod tests {
    use super::super::root_annotations::MAX_BYTES;
    use super::*;

    #[test]
    fn a_grammar_past_the_bound_is_not_gated() {
        let g = crate::integration::compound_head_gate::gated_grammar();
        let cache = pg_rules::cache::RuleCache::build(&g);
        let index = RootAllomorphIndex::build(&g);
        let built = HeadGate::build_within(&g, cache.facts(), &index, MAX_BYTES);
        assert!(!built.rules.is_empty() && built.bytes() > 0);
        let refused = HeadGate::build_within(&g, cache.facts(), &index, built.bytes() - 1);
        assert!(refused.rules.is_empty() && refused.bytes() == 0);
        assert!(refused.past_bound && !built.past_bound);
    }

    #[test]
    fn a_parser_over_a_base_shares_its_table() {
        let g = std::sync::Arc::new(crate::integration::compound_head_gate::gated_grammar());
        let overlay = std::sync::Arc::new(crate::SuppliedRootOverlay::empty(&g));
        let base = crate::Morpher::new(g.clone(), 1_000);
        let sharing = crate::Morpher::new_with_overlay_sharing(&base, 1_000, overlay.clone());
        assert!(std::sync::Arc::ptr_eq(
            &base.root_annotations,
            &sharing.root_annotations
        ));
        let own = crate::Morpher::new_with_overlay(g, 1_000, overlay);
        assert_eq!(
            own.root_annotations.head_gate.bytes(),
            base.root_annotations.head_gate.bytes()
        );
        assert!(own.root_annotations.head_gate.bytes() > 0);
    }
}
