//! The bounded per-parser table behind `compound_head_gate` (#1812): the trie nodes under which a root with a gated rule's head feature lies.

use std::collections::HashMap;

use pg_grammar_model::model::{Grammar, LexEntryId, MRuleId, MprSet, StratumId};
use pg_rules::morph::compound_head_gate::head_gate;

use crate::overlay::SuppliedRootOverlay;
use crate::root_trie::{EligibleNodes, RootAllomorphIndex};

/// The most bytes of node bits one parser keeps.
const MAX_BYTES: usize = 512 * 1024;

#[derive(Default)]
pub(super) struct HeadGate {
    /// The roots with one of the head features, in one stratum's trie.
    nodes: Vec<(StratumId, MprSet, EligibleNodes)>,
    /// For a gated rule met in a stratum, its head features and the `nodes` of that stratum and those before it.
    rules: HashMap<(StratumId, MRuleId), (MprSet, Vec<usize>)>,
}

impl HeadGate {
    pub(super) fn build(g: &Grammar, index: &RootAllomorphIndex) -> Self {
        Self::build_within(g, index, MAX_BYTES)
    }

    fn build_within(g: &Grammar, index: &RootAllomorphIndex, max_bytes: usize) -> Self {
        let mut out = HeadGate::default();
        let mut bytes = 0;
        for (si, sd) in g.strata.iter().enumerate() {
            let stratum = StratumId(si as u8);
            for &rule in &sd.mrules {
                let Some(head) = head_gate(g, stratum, rule) else {
                    continue;
                };
                let mut of_rule = Vec::new();
                for target in (0..=si).map(|j| StratumId(j as u8)) {
                    if g.strata[target.0 as usize].entries.is_empty() {
                        continue;
                    }
                    let known = out
                        .nodes
                        .iter()
                        .position(|(t, h, _)| *t == target && *h == head);
                    let at = known.unwrap_or_else(|| {
                        let nodes = index.trie(target).eligible_nodes(&mut |le: LexEntryId| {
                            g.entries[le.0 as usize].mpr.overlaps(&head)
                        });
                        bytes += nodes.bytes();
                        out.nodes.push((target, head.clone(), nodes));
                        out.nodes.len() - 1
                    });
                    if bytes > max_bytes {
                        return HeadGate::default();
                    }
                    of_rule.push(at);
                }
                out.rules.insert((stratum, rule), (head, of_rule));
            }
        }
        out
    }

    #[cfg(test)]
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
        let (head, targets) = self.rules.get(&(stratum, rule))?;
        let mut shape = shape();
        // A head handed to an earlier stratum is looked up with its pinned identities dropped, which can only match more.
        if stratum.0 > 0 {
            shape = shape.unpinned();
        }
        for &at in targets {
            let (target, _, eligible) = &self.nodes[at];
            let ends = index.eligible_prefix_ends(g, *target, &shape, eligible)?;
            if ends.contains(&true) {
                return Some(true);
            }
        }
        // Added roots are not in the table. An added root carries the features its class gave it and no others.
        if let Some(overlay) = overlay {
            for target in (0..=stratum.0).map(StratumId) {
                if overlay.has_root_at_edge(g, target, &shape, head)? {
                    return Some(true);
                }
            }
        }
        Some(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_grammar_past_the_bound_is_not_gated() {
        let g = crate::integration::compound_head_gate::gated_grammar();
        let index = RootAllomorphIndex::build(&g);
        let built = HeadGate::build_within(&g, &index, MAX_BYTES);
        assert!(!built.rules.is_empty() && built.bytes() > 0);
        let refused = HeadGate::build_within(&g, &index, built.bytes() - 1);
        assert!(refused.rules.is_empty() && refused.bytes() == 0);
    }

    #[test]
    fn a_parser_over_a_base_shares_its_table() {
        let g = std::sync::Arc::new(crate::integration::compound_head_gate::gated_grammar());
        let overlay = std::sync::Arc::new(crate::SuppliedRootOverlay::empty(&g));
        let base = crate::Morpher::new(g.clone(), 1_000);
        let sharing = crate::Morpher::new_with_overlay_sharing(&base, 1_000, overlay.clone());
        assert!(std::sync::Arc::ptr_eq(&base.head_gate, &sharing.head_gate));
        let own = crate::Morpher::new_with_overlay(g, 1_000, overlay);
        assert_eq!(own.head_gate.bytes(), base.head_gate.bytes());
        assert!(own.head_gate.bytes() > 0);
    }
}
