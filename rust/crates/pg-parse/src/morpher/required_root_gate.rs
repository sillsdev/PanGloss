//! The bounded per-parser table behind `required_root_gate`: for each gated affix rule, the trie nodes under which lies a root that satisfies the rule's required MPR features and reachable POS.

use std::collections::HashMap;

use pg_featstruct::FeatureValue;
use pg_grammar_model::model::{
    mpr_group::mpr_required_ok, FamilyId, Grammar, LexEntryId, MRuleId, MprSet, StratumId,
};
use pg_rules::grammar_facts::GrammarFacts;
use pg_rules::morph::required_root_gate::{
    opaque_rules_in_stratum, required_root_rules, RequiredRootGateRule,
};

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
    /// Each gated rule's compiled gate entry.
    rules: HashMap<MRuleId, RequiredRootGateRule>,
    /// The `(required MPR set, reachable POS mask)` of each bit.
    sets: Vec<(MprSet, u64)>,
    /// The bits of the roots, in the trie of this stratum and of each before it.
    tries: Vec<(StratumId, KindNodes)>,
    /// Rules in this stratum that can alter a stem beyond slicing when unapplied.
    opaque_rules: Vec<MRuleId>,
}

fn entry_matches_pos(g: &Grammar, entry: &pg_grammar_model::model::LexEntryDef, mask: u64) -> bool {
    if mask == u64::MAX {
        return true;
    }
    match g.fs_interner.get(entry.syn_fs).get(g.syn_features.pos) {
        Some(FeatureValue::Symbolic(bits)) => bits.0 & mask != 0,
        _ => true,
    }
}

fn entry_bits(g: &Grammar, sets: &[(MprSet, u64)], le: LexEntryId) -> u64 {
    let entry = &g.entries[le.0 as usize];
    sets.iter().enumerate().fold(0, |bits, (at, (set, pos))| {
        let ok =
            entry_matches_pos(g, entry, *pos) && mpr_required_ok(&g.mpr_groups, set, &entry.mpr);
        bits | u64::from(ok) << at
    })
}

/// True when `0..=si` has at least one root matching `pos_reach` and every such root already satisfies `sets`.
fn every_root_satisfies(g: &Grammar, si: usize, pos_reach: u64, sets: &[MprSet]) -> bool {
    let mut saw_any = false;
    for target in 0..=si {
        for &le in &g.strata[target].entries {
            let entry = &g.entries[le.0 as usize];
            if !entry_matches_pos(g, entry, pos_reach) {
                continue;
            }
            saw_any = true;
            if !sets
                .iter()
                .any(|set| mpr_required_ok(&g.mpr_groups, set, &entry.mpr))
            {
                return false;
            }
        }
    }
    saw_any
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
            let mut sets: Vec<(MprSet, u64)> = Vec::new();
            let mut rules = HashMap::new();
            for req in required_root_rules(g, facts, stratum) {
                // Skip rules whose required sets already cover every reachable root: gating them only adds trie-scan work.
                if every_root_satisfies(g, si, req.pos_reach, &req.sets) {
                    continue;
                }
                let known = sets.len();
                let mut bits = 0u64;
                for set in req.sets {
                    let key = (set, req.pos_reach);
                    let at = sets.iter().position(|s| *s == key).unwrap_or_else(|| {
                        sets.push(key);
                        sets.len() - 1
                    });
                    if at < 64 {
                        bits |= 1 << at;
                    }
                }
                // One bit per predicate: a rule whose predicates do not all fit is not gated.
                if sets.len() > 64 {
                    sets.truncate(known);
                } else {
                    rules.insert(
                        req.rule,
                        RequiredRootGateRule {
                            wanted: bits,
                            mode: req.mode,
                            gate_at_app: req.min_apps,
                            check_trail_shape: req.check_trail_shape,
                        },
                    );
                }
            }
            if rules.is_empty() {
                strata.push(None);
                continue;
            }
            let opaque_rules = if rules.values().any(|r| r.check_trail_shape) {
                opaque_rules_in_stratum(g, facts, stratum)
            } else {
                Vec::new()
            };
            // Memoize per-entry and per-family bits locally while annotating this stratum's tries.
            let mut per_entry: HashMap<LexEntryId, u64> = HashMap::new();
            let mut per_family: HashMap<FamilyId, u64> = HashMap::new();
            let mut tries = Vec::new();
            for target in (0..=si).map(|j| StratumId(j as u8)) {
                if g.strata[target.0 as usize].entries.is_empty() {
                    continue;
                }
                let nodes = index.trie(target).kind_nodes(&mut |le: LexEntryId| {
                    let entry = &g.entries[le.0 as usize];
                    let own = *per_entry
                        .entry(le)
                        .or_insert_with(|| entry_bits(g, &sets, le));
                    let Some(fam) = entry.family else {
                        return own;
                    };
                    // Blocking may replace a family entry with any same-or-earlier-stratum sibling, so union their bits onto it.
                    let fam_bits = *per_family.entry(fam).or_insert_with(|| {
                        g.families[fam.0 as usize]
                            .entries
                            .iter()
                            .fold(0, |acc, &other| {
                                let other_entry = &g.entries[other.0 as usize];
                                if g.morphemes[other_entry.morpheme.0 as usize].stratum.0
                                    <= si as u8
                                {
                                    acc | *per_entry
                                        .entry(other)
                                        .or_insert_with(|| entry_bits(g, &sets, other))
                                } else {
                                    acc
                                }
                            })
                    });
                    own | fam_bits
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
            strata.push(Some(StratumGate {
                rules,
                sets,
                tries,
                opaque_rules,
            }));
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
    pub(super) fn rules(
        &self,
        stratum: StratumId,
    ) -> Option<&HashMap<MRuleId, RequiredRootGateRule>> {
        self.stratum(stratum).map(|gate| &gate.rules)
    }

    /// See `NonHeadLookup::is_opaque_rule_in_stratum`.
    pub(super) fn is_opaque_rule(&self, stratum: StratumId, id: MRuleId) -> bool {
        self.stratum(stratum)
            .is_some_and(|gate| gate.opaque_rules.contains(&id))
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
        let pre_wanted = gate
            .rules
            .values()
            .filter(|r| r.mode == pg_rules::morph::required_root_gate::RequiredRootMode::PreUnapply)
            .fold(0u64, |acc, r| acc | r.wanted);
        self.present_for(g, index, overlay, stratum, shape, pre_wanted)
    }

    /// See `NonHeadLookup::required_roots_present_for`.
    pub(super) fn present_for(
        &self,
        g: &Grammar,
        index: &RootAllomorphIndex,
        overlay: Option<&SuppliedRootOverlay>,
        stratum: StratumId,
        shape: &pg_shape::Shape,
        wanted: u64,
    ) -> u64 {
        let Some(gate) = self.stratum(stratum) else {
            return u64::MAX;
        };
        let all = u64::MAX >> (64 - gate.sets.len());
        let target_bits = all & wanted;
        let mut found = 0;
        // Added roots are not in the table: a set one of them may have is not refused.
        if let Some(overlay) = overlay {
            for (at, (set, _)) in gate.sets.iter().enumerate() {
                if (target_bits & (1 << at)) != 0
                    && (0..=stratum.0).any(|t| overlay.may_carry(StratumId(t), set))
                {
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
            if found == target_bits {
                break;
            }
            let Some(here) = index.kinds_present(g, *target, shape, nodes, target_bits & !found)
            else {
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
    fn a_rule_satisfied_by_every_reachable_root_is_not_gated() {
        let g = crate::integration::required_root_gate::all_roots_match_grammar();
        let cache = pg_rules::cache::RuleCache::build(&g);
        let index = RootAllomorphIndex::build(&g);
        let built = RequiredRootGate::build_within(&g, cache.facts(), &index, MAX_BYTES);
        assert!(built.strata.is_empty() && built.bytes() == 0);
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
