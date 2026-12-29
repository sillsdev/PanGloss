//! The bounded per-parser table behind `required_root_gate` (#1820): for each gated affix rule, the trie nodes under which lies a root that has what the rule requires.

use std::collections::HashMap;

use pg_grammar_model::model::{
    mpr_group::mpr_required_ok, Grammar, LexEntryId, MRuleId, MprSet, StratumId,
};
use pg_rules::grammar_facts::GrammarFacts;
use pg_rules::morph::required_root_gate::required_root_rules;

use crate::overlay::SuppliedRootOverlay;
use crate::root_trie::{KindNodes, RootAllomorphIndex};

#[derive(Default)]
pub(super) struct RequiredRootGate {
    /// Indexed by stratum; empty when nothing is gated.
    strata: Vec<Option<StratumGate>>,
    /// Gated rules were left unchecked because the table would pass the bound.
    pub(super) past_bound: bool,
}

struct StratumGate {
    /// Each gated rule's bits, one for each set one of its allomorphs requires.
    rules: HashMap<MRuleId, u64>,
    /// The required set of each bit.
    sets: Vec<MprSet>,
    /// The bits of the roots, in the trie of this stratum and of each before it.
    tries: Vec<(StratumId, KindNodes)>,
}

impl RequiredRootGate {
    pub(super) fn build_within(
        g: &Grammar,
        facts: &GrammarFacts,
        index: &RootAllomorphIndex,
        max_bytes: usize,
    ) -> Self {
        let mut strata = Vec::new();
        let mut bytes = 0;
        for si in 0..g.strata.len() {
            let stratum = StratumId(si as u8);
            let mut sets: Vec<MprSet> = Vec::new();
            let mut rules = HashMap::new();
            for (rule, required) in required_root_rules(g, facts, stratum) {
                let known = sets.len();
                let mut bits = 0u64;
                for set in required {
                    let at = sets.iter().position(|s| *s == set).unwrap_or_else(|| {
                        sets.push(set);
                        sets.len() - 1
                    });
                    if at < 64 {
                        bits |= 1 << at;
                    }
                }
                // One bit per set: a rule whose sets do not all fit is not gated.
                if sets.len() > 64 {
                    sets.truncate(known);
                } else {
                    rules.insert(rule, bits);
                }
            }
            if rules.is_empty() {
                strata.push(None);
                continue;
            }
            let mut tries = Vec::new();
            for target in (0..=si).map(|j| StratumId(j as u8)) {
                if g.strata[target.0 as usize].entries.is_empty() {
                    continue;
                }
                let nodes = index.trie(target).kind_nodes(&mut |le: LexEntryId| {
                    let mpr = &g.entries[le.0 as usize].mpr;
                    sets.iter().enumerate().fold(0, |bits, (at, set)| {
                        bits | u64::from(mpr_required_ok(&g.mpr_groups, set, mpr)) << at
                    })
                });
                bytes += nodes.bytes();
                if bytes > max_bytes {
                    return RequiredRootGate {
                        past_bound: true,
                        ..Default::default()
                    };
                }
                tries.push((target, nodes));
            }
            strata.push(Some(StratumGate { rules, sets, tries }));
        }
        if strata.iter().all(Option::is_none) {
            strata.clear();
        }
        RequiredRootGate {
            strata,
            past_bound: false,
        }
    }

    fn stratum(&self, stratum: StratumId) -> Option<&StratumGate> {
        self.strata.get(stratum.0 as usize)?.as_ref()
    }

    /// See `NonHeadLookup::required_root_rules`.
    pub(super) fn rules(&self, stratum: StratumId) -> Option<&HashMap<MRuleId, u64>> {
        self.stratum(stratum).map(|gate| &gate.rules)
    }

    /// See `NonHeadLookup::required_roots_present`.
    pub(super) fn present(
        &self,
        g: &Grammar,
        index: &RootAllomorphIndex,
        overlay: Option<&SuppliedRootOverlay>,
        stratum: StratumId,
        shape: &pg_shape::Shape,
    ) -> u64 {
        let Some(gate) = self.stratum(stratum) else {
            return u64::MAX;
        };
        let all = u64::MAX >> (64 - gate.sets.len());
        let mut found = 0;
        // Added roots are not in the table: a set one of them may have is not refused.
        if let Some(overlay) = overlay {
            for (at, set) in gate.sets.iter().enumerate() {
                if (0..=stratum.0).any(|t| overlay.may_carry(StratumId(t), set)) {
                    found |= 1 << at;
                }
            }
        }
        // A word handed to an earlier stratum is looked up with its pinned identities dropped, which can only match more.
        let unpinned;
        let shape = if stratum.0 > 0 {
            unpinned = shape.unpinned();
            &unpinned
        } else {
            shape
        };
        for (target, nodes) in &gate.tries {
            if found == all {
                break;
            }
            let Some(here) = index.kinds_present(g, *target, shape, nodes, all & !found) else {
                return u64::MAX;
            };
            found |= here;
        }
        found
    }

    pub(super) fn bytes(&self) -> usize {
        self.strata
            .iter()
            .flatten()
            .flat_map(|gate| gate.tries.iter())
            .map(|(_, nodes)| nodes.bytes())
            .sum()
    }
}

#[cfg(test)]
mod tests {
    use super::super::root_annotations::{RootAnnotations, MAX_BYTES};
    use super::*;

    fn gated() -> Grammar {
        crate::integration::required_root_gate::gated_grammar()
    }

    #[test]
    fn a_grammar_past_the_bound_is_not_gated() {
        let g = gated();
        let cache = pg_rules::cache::RuleCache::build(&g);
        let index = RootAllomorphIndex::build(&g);
        let built = RequiredRootGate::build_within(&g, cache.facts(), &index, MAX_BYTES);
        assert!(!built.strata.is_empty() && built.bytes() > 0);
        let refused = RequiredRootGate::build_within(&g, cache.facts(), &index, built.bytes() - 1);
        assert!(refused.strata.is_empty() && refused.bytes() == 0);
        assert!(refused.past_bound && !built.past_bound);
    }

    #[test]
    fn a_parser_names_the_check_it_could_not_build() {
        let g = std::sync::Arc::new(gated());
        let mut morpher = crate::Morpher::new(g, 1_000);
        assert!(morpher.unbuilt_checks().is_empty());
        let refused = RequiredRootGate::build_within(
            &morpher.g,
            morpher.cache.facts(),
            &morpher.root_index,
            0,
        );
        morpher.root_annotations =
            std::sync::Arc::new(RootAnnotations::with_required_root_gate(refused));
        assert_eq!(morpher.unbuilt_checks(), ["required_root_gate"]);
    }

    #[test]
    fn only_as_many_sets_as_one_word_of_bits_holds_are_gated() {
        let g = crate::integration::required_root_gate::many_sets_grammar();
        let cache = pg_rules::cache::RuleCache::build(&g);
        let index = RootAllomorphIndex::build(&g);
        let built = RequiredRootGate::build_within(&g, cache.facts(), &index, MAX_BYTES);
        let gate = built.strata.iter().flatten().next().expect("gated");
        assert_eq!((gate.sets.len(), gate.rules.len()), (64, 64));
    }

    #[test]
    fn a_parser_over_a_base_shares_its_table() {
        let g = std::sync::Arc::new(gated());
        let overlay = std::sync::Arc::new(crate::SuppliedRootOverlay::empty(&g));
        let base = crate::Morpher::new(g, 1_000);
        let sharing = crate::Morpher::new_with_overlay_sharing(&base, 1_000, overlay);
        assert!(base.root_annotations.required_root_gate.bytes() > 0);
        assert!(std::sync::Arc::ptr_eq(
            &base.root_annotations,
            &sharing.root_annotations
        ));
    }

    #[test]
    fn single_pass_kinds_present_matches_per_start_root_ends() {
        let g = gated();
        let cache = pg_rules::cache::RuleCache::build(&g);
        let index = RootAllomorphIndex::build(&g);
        let gate = RequiredRootGate::build_within(&g, cache.facts(), &index, MAX_BYTES);
        let sg = gate.stratum(StratumId(0)).expect("stratum 0 gated");
        let (target, nodes) = &sg.tries[0];
        let all = u64::MAX >> (64 - sg.sets.len());
        let table = &g.char_tables[0];
        for word in ["", "pilo", "takumi", "pilomi", "nesa", "takupilomi", "lume"] {
            let shape =
                pg_rules::shape_feat::segment_with_features(&g, table, word).expect("shape");
            let single = index
                .kinds_present(&g, *target, &shape, nodes, all)
                .expect("kinds_present");
            let mut per_start = 0u64;
            let mut start = 0;
            let mut segments = 0;
            while start <= segments {
                let ends = index
                    .root_ends(&g, *target, &shape, start, nodes, all)
                    .expect("root_ends");
                segments = ends.len() - 1;
                per_start |= ends.iter().fold(0, |acc, &b| acc | b);
                start += 1;
            }
            assert_eq!(single, per_start, "word={word}");
        }
    }
}
