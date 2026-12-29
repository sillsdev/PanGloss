//! Unified store capping `HeadGate`, `RequiredRootGate`, `non_head_eligible`, and `affixed_non_head_kinds` under `MAX_BYTES` with unannotated fallback.

use std::collections::HashMap;

use pg_featstruct::FsId;
use pg_grammar_model::model::{Grammar, LexEntryId, MRuleId, MprSet, StratumId};

use super::head_gate::HeadGate;
use super::required_root_gate::RequiredRootGate;
use crate::root_trie::{EligibleNodes, KindNodes, RootAllomorphIndex};

/// Shared load-time byte ceiling across all four root-trie annotation tables combined.
pub(super) const MAX_BYTES: usize = 1024 * 1024;

/// All four per-parser root-trie annotation tables, built once under a single shared byte budget.
#[derive(Default)]
pub(super) struct RootAnnotations {
    pub(super) head_gate: HeadGate,
    pub(super) required_root_gate: RequiredRootGate,
    non_head_eligible: HashMap<(StratumId, FsId, MprSet), EligibleNodes>,
    affixed_non_head_kinds: HashMap<(StratumId, MRuleId), KindNodes>,
    pub(super) non_head_eligible_past_bound: bool,
    pub(super) affixed_non_head_kinds_past_bound: bool,
}

impl RootAnnotations {
    pub(super) fn build(
        g: &Grammar,
        cache: &pg_rules::cache::RuleCache,
        index: &RootAllomorphIndex,
    ) -> Self {
        Self::build_within(g, cache, index, MAX_BYTES)
    }

    pub(super) fn build_within(
        g: &Grammar,
        cache: &pg_rules::cache::RuleCache,
        index: &RootAllomorphIndex,
        max_bytes: usize,
    ) -> Self {
        let head_gate = HeadGate::build_within(g, cache.facts(), index, max_bytes);
        let mut spent = head_gate.bytes();
        let required_root_gate = RequiredRootGate::build_within(
            g,
            cache.facts(),
            index,
            max_bytes.saturating_sub(spent),
        );
        spent = spent.saturating_add(required_root_gate.bytes());
        let eligible = build_non_head_eligible(g, index, max_bytes.saturating_sub(spent));
        spent = spent.saturating_add(eligible.bytes);
        let kinds = build_affixed_non_head_kinds(g, cache, index, max_bytes.saturating_sub(spent));
        Self {
            head_gate,
            required_root_gate,
            non_head_eligible: eligible.entries,
            affixed_non_head_kinds: kinds.entries,
            non_head_eligible_past_bound: eligible.past_bound,
            affixed_non_head_kinds_past_bound: kinds.past_bound,
        }
    }

    pub(super) fn non_head_eligible(
        &self,
        stratum: StratumId,
        required: FsId,
        prod: &MprSet,
    ) -> Option<&EligibleNodes> {
        self.non_head_eligible
            .get(&(stratum, required, prod.clone()))
    }

    pub(super) fn affixed_non_head_kinds(
        &self,
        stratum: StratumId,
        rule: MRuleId,
    ) -> Option<&KindNodes> {
        self.affixed_non_head_kinds.get(&(stratum, rule))
    }

    #[cfg(test)]
    pub(super) fn with_required_root_gate(required_root_gate: RequiredRootGate) -> Self {
        Self {
            required_root_gate,
            ..Default::default()
        }
    }

    #[cfg(test)]
    pub(super) fn bytes(&self) -> usize {
        self.head_gate.bytes()
            + self.required_root_gate.bytes()
            + self
                .non_head_eligible
                .values()
                .map(EligibleNodes::bytes)
                .sum::<usize>()
            + self
                .affixed_non_head_kinds
                .values()
                .map(KindNodes::bytes)
                .sum::<usize>()
    }
}

struct BuiltTable<T> {
    entries: T,
    bytes: usize,
    past_bound: bool,
}

type EligibleTable = HashMap<(StratumId, FsId, MprSet), EligibleNodes>;
type KindTable = HashMap<(StratumId, MRuleId), KindNodes>;

/// Builds eligibility bits per `(target stratum, requirement, prod)` pair within `max_bytes`.
fn build_non_head_eligible(
    g: &Grammar,
    index: &RootAllomorphIndex,
    max_bytes: usize,
) -> BuiltTable<EligibleTable> {
    let mut out = HashMap::new();
    let mut bytes = 0usize;
    let mut past_bound = false;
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
            // Rule restriction plus empty set: the second lets recorded parses report dropped splits.
            let restrictions = [rule.non_head_prod_restrictions_mpr.clone(), MprSet::EMPTY];
            for target in (0..=si).map(|j| StratumId(j as u8)) {
                if target != stratum && g.strata[target.0 as usize].entries.is_empty() {
                    continue;
                }
                for prod in &restrictions {
                    if out.contains_key(&(target, required, prod.clone())) {
                        continue;
                    }
                    let needed = index.trie(target).node_count();
                    if bytes.saturating_add(needed) > max_bytes {
                        past_bound = true;
                        continue;
                    }
                    let mut verdict: HashMap<LexEntryId, bool> = HashMap::new();
                    let nodes = index.trie(target).eligible_nodes(&mut |le| {
                        *verdict.entry(le).or_insert_with(|| {
                            let entry = &g.entries[le.0 as usize];
                            pg_featstruct::is_unifiable(
                                required_fs,
                                g.fs_interner.get(entry.syn_fs),
                            ) && prod.compound_match(&entry.mpr)
                        })
                    });
                    bytes = bytes.saturating_add(nodes.bytes());
                    out.insert((target, required, prod.clone()), nodes);
                }
            }
        }
    }
    BuiltTable {
        entries: out,
        bytes,
        past_bound,
    }
}

/// Builds root-kind masks for compounding rules taking affixed non-heads within `max_bytes`.
fn build_affixed_non_head_kinds(
    g: &Grammar,
    cache: &pg_rules::cache::RuleCache,
    index: &RootAllomorphIndex,
    max_bytes: usize,
) -> BuiltTable<KindTable> {
    let mut out = HashMap::new();
    let mut bytes = 0usize;
    let mut past_bound = false;
    for (si, sd) in g.strata.iter().enumerate() {
        let stratum = StratumId(si as u8);
        for &mrid in &sd.mrules {
            let Some(kinds) = cache.affixed_non_head_roots(g, mrid, stratum) else {
                continue;
            };
            let mut of_entry = HashMap::new();
            for target in (0..=si).map(|j| StratumId(j as u8)) {
                if target != stratum && g.strata[target.0 as usize].entries.is_empty() {
                    continue;
                }
                let min_needed = index
                    .trie(target)
                    .node_count()
                    .saturating_mul(std::mem::size_of::<u32>());
                if bytes.saturating_add(min_needed) > max_bytes {
                    past_bound = true;
                    continue;
                }
                let nodes = index.trie(target).kind_nodes(&mut |le: LexEntryId| {
                    *of_entry
                        .entry(le)
                        .or_insert_with(|| kinds.of(&g.entries[le.0 as usize]))
                });
                let entry_bytes = nodes.bytes();
                if bytes.saturating_add(entry_bytes) > max_bytes {
                    past_bound = true;
                    continue;
                }
                bytes = bytes.saturating_add(entry_bytes);
                out.insert((target, mrid), nodes);
            }
        }
    }
    BuiltTable {
        entries: out,
        bytes,
        past_bound,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unified_budget_caps_all_four_tables_and_reports_unbuilt_checks() {
        let g = std::sync::Arc::new(crate::integration::compound_head_gate::gated_grammar());
        let cache = pg_rules::cache::RuleCache::build(&g);
        let index = RootAllomorphIndex::build(&g);
        let full = RootAnnotations::build_within(&g, &cache, &index, MAX_BYTES);
        assert!(full.bytes() > 0 && full.bytes() <= MAX_BYTES);
        assert!(!full.head_gate.past_bound);
        assert!(!full.non_head_eligible_past_bound);

        // One byte shy of full forces at least one table to stop before exceeding the cap.
        let tight = RootAnnotations::build_within(&g, &cache, &index, full.bytes() - 1);
        assert!(tight.bytes() < full.bytes());
        assert!(
            tight.head_gate.past_bound
                || tight.required_root_gate.past_bound
                || tight.non_head_eligible_past_bound
                || tight.affixed_non_head_kinds_past_bound
        );

        let zero = RootAnnotations::build_within(&g, &cache, &index, 0);
        assert_eq!(zero.bytes(), 0);
        let mut morpher = crate::Morpher::new(g, 1_000);
        morpher.root_annotations = std::sync::Arc::new(zero);
        let unbuilt = morpher.unbuilt_checks();
        assert!(unbuilt.contains(&"compound_head_gate"), "{unbuilt:?}");
        assert!(unbuilt.contains(&"non_head_eligible"), "{unbuilt:?}");
    }

    #[test]
    fn switching_off_a_gate_hides_its_unbuilt_warning() {
        let g = std::sync::Arc::new(crate::integration::compound_head_gate::gated_grammar());
        let cache = pg_rules::cache::RuleCache::build(&g);
        let index = RootAllomorphIndex::build(&g);
        let zero = RootAnnotations::build_within(&g, &cache, &index, 0);
        let mut morpher = crate::Morpher::new(g, 1_000);
        morpher.root_annotations = std::sync::Arc::new(zero);
        morpher.head_gate_enabled = false;
        let unbuilt = morpher.unbuilt_checks();
        assert!(!unbuilt.contains(&"compound_head_gate"), "{unbuilt:?}");
        assert!(unbuilt.contains(&"non_head_eligible"), "{unbuilt:?}");
    }
}
