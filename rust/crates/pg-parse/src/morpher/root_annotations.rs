//! Unified store capping `HeadGate`, `RequiredRootGate`, `non_head_eligible`, and `affixed_non_head_kinds` under `MAX_BYTES` with unannotated fallback.

use std::collections::HashMap;

use pg_featstruct::FsId;
use pg_grammar_model::model::{Grammar, LexEntryId, MRuleId, MprSet, StratumId};

use super::head_gate::HeadGate;
use super::required_root_gate::RequiredRootGate;
use crate::root_trie::{KindNodes, RootAllomorphIndex};

/// Shared load-time byte ceiling across all four root-trie annotation tables combined.
pub(super) const MAX_BYTES: usize = 1024 * 1024;

/// All four per-parser root-trie annotation tables, built once under a single shared byte budget.
#[derive(Default)]
pub(super) struct RootAnnotations {
    pub(super) head_gate: HeadGate,
    pub(super) required_root_gate: RequiredRootGate,
    non_head_eligible: NonHeadEligibleTable,
    affixed_non_head_kinds: AffixedNonHeadKinds,
    pub(super) non_head_eligible_past_bound: bool,
    pub(super) affixed_non_head_kinds_past_bound: bool,
}

/// Deduplicated root-kind tables for compounding rules taking affixed non-heads.
#[derive(Default)]
struct AffixedNonHeadKinds {
    slots: HashMap<(StratumId, MRuleId), usize>,
    tables: Vec<KindNodes>,
    past_bound: bool,
}

/// Chunked bitmask lookup for bare non-head eligibility predicates sharing one trie walk per 64 specs.
#[derive(Default)]
struct NonHeadEligibleTable {
    slots: HashMap<(StratumId, FsId, MprSet), (usize, u32)>,
    chunks: HashMap<StratumId, Vec<KindNodes>>,
    bytes: usize,
    past_bound: bool,
}

/// One chunk touched by a batch `non_head_eligible` query and its bit remappings.
struct TouchedChunk {
    chunk_idx: usize,
    wanted: u64,
    pairs: Vec<(u32, u32)>,
}

/// Resolved chunk and bit remapping for a batch `non_head_eligible` query.
pub(super) struct EligibleBatchLookup<'a> {
    chunks: &'a [KindNodes],
    touched: Vec<TouchedChunk>,
}

impl EligibleBatchLookup<'_> {
    /// Walks each touched 64-predicate chunk once and packs results into caller bit positions.
    pub(super) fn walk(
        &self,
        g: &Grammar,
        index: &RootAllomorphIndex,
        stratum: StratumId,
        shape: &pg_shape::Shape,
    ) -> Option<Vec<u64>> {
        let remap = |raw: Vec<u64>, pairs: &[(u32, u32)], out: &mut Vec<u64>| {
            if out.is_empty() {
                out.resize(raw.len(), 0);
            }
            for (dst, src) in out.iter_mut().zip(raw) {
                if src == 0 {
                    continue;
                }
                for &(chunk_bit, caller_bit) in pairs {
                    if (src >> chunk_bit) & 1 != 0 {
                        *dst |= 1u64 << caller_bit;
                    }
                }
            }
        };
        if let [only] = self.touched.as_slice() {
            let raw = index.root_ends(
                g,
                stratum,
                shape,
                0,
                &self.chunks[only.chunk_idx],
                only.wanted,
            )?;
            if only
                .pairs
                .iter()
                .all(|(chunk_bit, caller_bit)| chunk_bit == caller_bit)
            {
                return Some(raw);
            }
            let mut out = Vec::new();
            remap(raw, &only.pairs, &mut out);
            return Some(out);
        }
        let mut out = Vec::new();
        for chunk in &self.touched {
            let raw = index.root_ends(
                g,
                stratum,
                shape,
                0,
                &self.chunks[chunk.chunk_idx],
                chunk.wanted,
            )?;
            if !out.is_empty() && raw.len() != out.len() {
                return None;
            }
            remap(raw, &chunk.pairs, &mut out);
        }
        Some(out)
    }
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
        let non_head_eligible_past_bound = eligible.past_bound;
        let affixed_non_head_kinds_past_bound = kinds.past_bound;
        Self {
            head_gate,
            required_root_gate,
            non_head_eligible: eligible,
            affixed_non_head_kinds: kinds,
            non_head_eligible_past_bound,
            affixed_non_head_kinds_past_bound,
        }
    }

    pub(super) fn non_head_eligible(
        &self,
        stratum: StratumId,
        required: FsId,
        prod: &MprSet,
    ) -> Option<(&KindNodes, u32)> {
        let &(chunk_idx, bit) =
            self.non_head_eligible
                .slots
                .get(&(stratum, required, prod.clone()))?;
        let chunk = self
            .non_head_eligible
            .chunks
            .get(&stratum)?
            .get(chunk_idx)?;
        Some((chunk, bit))
    }

    pub(super) fn non_head_eligible_batch(
        &self,
        stratum: StratumId,
        specs: &[(FsId, &MprSet)],
    ) -> Option<EligibleBatchLookup<'_>> {
        if specs.is_empty() || specs.len() > 64 {
            return None;
        }
        let chunks = self.non_head_eligible.chunks.get(&stratum)?;
        let mut touched: Vec<TouchedChunk> = Vec::new();
        for (caller_bit, &(req, prod)) in specs.iter().enumerate() {
            let &(chunk_idx, chunk_bit) =
                self.non_head_eligible
                    .slots
                    .get(&(stratum, req, prod.clone()))?;
            let entry = match touched.iter_mut().find(|c| c.chunk_idx == chunk_idx) {
                Some(entry) => entry,
                None => {
                    touched.push(TouchedChunk {
                        chunk_idx,
                        wanted: 0,
                        pairs: Vec::new(),
                    });
                    touched.last_mut().expect("just pushed")
                }
            };
            entry.wanted |= 1u64 << chunk_bit;
            entry.pairs.push((chunk_bit, caller_bit as u32));
        }
        Some(EligibleBatchLookup { chunks, touched })
    }

    pub(super) fn affixed_non_head_kinds(
        &self,
        stratum: StratumId,
        rule: MRuleId,
    ) -> Option<&KindNodes> {
        let &slot = self.affixed_non_head_kinds.slots.get(&(stratum, rule))?;
        self.affixed_non_head_kinds.tables.get(slot)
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
            + self.non_head_eligible.bytes
            + self
                .affixed_non_head_kinds
                .tables
                .iter()
                .map(KindNodes::bytes)
                .sum::<usize>()
    }
}

/// Builds bitmask eligibility tables per target stratum (64 `(required, prod)` pairs per chunk) within `max_bytes`.
fn build_non_head_eligible(
    g: &Grammar,
    index: &RootAllomorphIndex,
    max_bytes: usize,
) -> NonHeadEligibleTable {
    let mut per_target: Vec<Vec<(FsId, MprSet)>> = vec![Vec::new(); g.strata.len()];
    let mut push_spec = |target: StratumId, required: FsId, prod: MprSet| {
        let specs = &mut per_target[target.0 as usize];
        if !specs.iter().any(|(r, p)| *r == required && *p == prod) {
            specs.push((required, prod));
        }
    };
    // Live rule predicates first so they share chunk 0; report-only empty restrictions follow.
    for empty_pass in [false, true] {
        for (si, sd) in g.strata.iter().enumerate() {
            let stratum = StratumId(si as u8);
            for &mrid in &sd.mrules {
                let pg_grammar_model::model::MorphRuleDef::Compounding(rule) =
                    &g.mrules[mrid.0 as usize]
                else {
                    continue;
                };
                let prod = if empty_pass {
                    MprSet::EMPTY
                } else {
                    rule.non_head_prod_restrictions_mpr.clone()
                };
                for target in (0..=si).map(|j| StratumId(j as u8)) {
                    if target != stratum && g.strata[target.0 as usize].entries.is_empty() {
                        continue;
                    }
                    push_spec(target, rule.non_head_required_syn_fs, prod.clone());
                }
            }
        }
    }
    let mut slots = HashMap::new();
    let mut chunks: HashMap<StratumId, Vec<KindNodes>> = HashMap::new();
    let mut bytes = 0usize;
    let mut past_bound = false;
    for (ti, specs) in per_target.into_iter().enumerate() {
        if specs.is_empty() {
            continue;
        }
        let target = StratumId(ti as u8);
        let min_needed = index
            .trie(target)
            .node_count()
            .saturating_mul(std::mem::size_of::<u32>());
        for chunk_specs in specs.chunks(64) {
            if bytes.saturating_add(min_needed) > max_bytes {
                past_bound = true;
                continue;
            }
            let preds: Vec<(&pg_featstruct::FeatureStruct, &MprSet)> = chunk_specs
                .iter()
                .map(|(req, prod)| (g.fs_interner.get(*req), prod))
                .collect();
            let mut verdict: HashMap<LexEntryId, u64> = HashMap::new();
            let nodes = index.trie(target).kind_nodes(&mut |le| {
                *verdict.entry(le).or_insert_with(|| {
                    let entry = &g.entries[le.0 as usize];
                    let entry_syn = g.fs_interner.get(entry.syn_fs);
                    let mut mask = 0u64;
                    for (bit, &(req_fs, prod)) in preds.iter().enumerate() {
                        if pg_featstruct::is_unifiable(req_fs, entry_syn)
                            && prod.compound_match(&entry.mpr)
                        {
                            mask |= 1u64 << bit;
                        }
                    }
                    mask
                })
            });
            let entry_bytes = nodes.bytes();
            if bytes.saturating_add(entry_bytes) > max_bytes {
                past_bound = true;
                continue;
            }
            bytes = bytes.saturating_add(entry_bytes);
            let target_chunks = chunks.entry(target).or_default();
            let chunk_idx = target_chunks.len();
            target_chunks.push(nodes);
            for (bit, (req, prod)) in chunk_specs.iter().enumerate() {
                slots.insert((target, *req, prod.clone()), (chunk_idx, bit as u32));
            }
        }
    }
    NonHeadEligibleTable {
        slots,
        chunks,
        bytes,
        past_bound,
    }
}

/// Builds deduplicated root-kind masks for compounding rules taking affixed non-heads within `max_bytes`.
fn build_affixed_non_head_kinds(
    g: &Grammar,
    cache: &pg_rules::cache::RuleCache,
    index: &RootAllomorphIndex,
    max_bytes: usize,
) -> AffixedNonHeadKinds {
    let mut slots = HashMap::new();
    let mut tables = Vec::new();
    let mut bytes = 0usize;
    let mut past_bound = false;
    for (si, sd) in g.strata.iter().enumerate() {
        let stratum = StratumId(si as u8);
        let mut built: HashMap<
            (StratumId, pg_rules::morph::affixed_non_head::NonHeadSpec),
            Option<usize>,
        > = HashMap::new();
        for &mrid in &sd.mrules {
            let Some(kinds) = cache.affixed_non_head_roots(g, mrid, stratum) else {
                continue;
            };
            let spec = kinds.spec();
            let mut of_entry = HashMap::new();
            for target in (0..=si).map(|j| StratumId(j as u8)) {
                if target != stratum && g.strata[target.0 as usize].entries.is_empty() {
                    continue;
                }
                let key = (target, spec.clone());
                if let Some(&existing) = built.get(&key) {
                    if let Some(slot) = existing {
                        slots.insert((target, mrid), slot);
                    }
                    continue;
                }
                let min_needed = index
                    .trie(target)
                    .node_count()
                    .saturating_mul(std::mem::size_of::<u32>());
                if bytes.saturating_add(min_needed) > max_bytes {
                    past_bound = true;
                    built.insert(key, None);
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
                    built.insert(key, None);
                    continue;
                }
                bytes = bytes.saturating_add(entry_bytes);
                let slot = tables.len();
                tables.push(nodes);
                built.insert(key, Some(slot));
                slots.insert((target, mrid), slot);
            }
        }
    }
    AffixedNonHeadKinds {
        slots,
        tables,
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

    #[test]
    fn non_head_eligible_batch_matches_single_queries_and_rejects_empty_or_oversized() {
        let g = std::sync::Arc::new(crate::integration::compound_head_gate::gated_grammar());
        let cache = pg_rules::cache::RuleCache::build(&g);
        let index = RootAllomorphIndex::build(&g);
        let ann = RootAnnotations::build_within(&g, &cache, &index, MAX_BYTES);
        let mut specs: Vec<(FsId, MprSet)> = Vec::new();
        for sd in &g.strata {
            for &mrid in &sd.mrules {
                if let pg_grammar_model::model::MorphRuleDef::Compounding(r) =
                    &g.mrules[mrid.0 as usize]
                {
                    let key = (
                        r.non_head_required_syn_fs,
                        r.non_head_prod_restrictions_mpr.clone(),
                    );
                    if !specs.contains(&key) {
                        specs.push(key);
                    }
                    let empty = (r.non_head_required_syn_fs, MprSet::EMPTY);
                    if !specs.contains(&empty) {
                        specs.push(empty);
                    }
                }
            }
        }
        assert!(!specs.is_empty());
        let spec_refs: Vec<(FsId, &MprSet)> = specs.iter().map(|(f, p)| (*f, p)).collect();
        assert!(ann.non_head_eligible_batch(StratumId(0), &[]).is_none());
        let over: Vec<(FsId, &MprSet)> = std::iter::repeat_n(spec_refs[0], 65).collect();
        assert!(ann.non_head_eligible_batch(StratumId(0), &over).is_none());
        let table = &g.char_tables[g.strata[0].table.0 as usize];
        let shape = pg_rules::shape_feat::segment_with_features(&g, table, "badu").expect("shape");
        let batch = ann
            .non_head_eligible_batch(StratumId(0), &spec_refs)
            .expect("batch")
            .walk(&g, &index, StratumId(0), &shape)
            .expect("walk");
        for (bit, &(req, prod)) in spec_refs.iter().enumerate() {
            let (kinds, slot) = ann
                .non_head_eligible(StratumId(0), req, prod)
                .expect("slot");
            let single = index
                .root_ends(&g, StratumId(0), &shape, 0, kinds, 1u64 << slot)
                .expect("single");
            assert_eq!(batch.len(), single.len());
            for (end, (&mask, &s)) in batch.iter().zip(&single).enumerate() {
                assert_eq!((mask >> bit) & 1 != 0, s != 0, "spec {bit} end {end}");
            }
        }
    }

    #[test]
    fn affixed_non_head_kinds_deduplicates_identical_non_head_specs() {
        let mut g = crate::integration::compound_head_gate::gated_grammar();
        let first_mrid = g.strata[0]
            .mrules
            .iter()
            .copied()
            .find(|m| {
                matches!(
                    g.mrules[m.0 as usize],
                    pg_grammar_model::model::MorphRuleDef::Compounding(_)
                )
            })
            .expect("compounding rule");
        let pg_grammar_model::model::MorphRuleDef::Compounding(ref mut first_rule) =
            g.mrules[first_mrid.0 as usize]
        else {
            unreachable!();
        };
        first_rule.inflect_before_compounding = true;
        let dup_rule: pg_grammar_model::model::CompoundingRuleDef =
            serde_json::from_value(serde_json::to_value(&*first_rule).unwrap()).unwrap();
        let dup_mrid = MRuleId(g.mrules.len() as u32);
        g.mrules
            .push(pg_grammar_model::model::MorphRuleDef::Compounding(dup_rule));
        g.strata[0].mrules.push(dup_mrid);

        let cache = pg_rules::cache::RuleCache::build(&g);
        let index = RootAllomorphIndex::build(&g);
        let ann = RootAnnotations::build_within(&g, &cache, &index, MAX_BYTES);
        assert_eq!(ann.affixed_non_head_kinds.slots.len(), 2);
        assert_eq!(ann.affixed_non_head_kinds.tables.len(), 1);
        assert!(std::ptr::eq(
            ann.affixed_non_head_kinds(StratumId(0), first_mrid)
                .unwrap(),
            ann.affixed_non_head_kinds(StratumId(0), dup_mrid).unwrap(),
        ));

        let pg_grammar_model::model::MorphRuleDef::Compounding(ref mut dup_mut) =
            g.mrules[dup_mrid.0 as usize]
        else {
            unreachable!();
        };
        dup_mut.derive_before_compounding = true;
        let cache = pg_rules::cache::RuleCache::build(&g);
        let ann = RootAnnotations::build_within(&g, &cache, &index, MAX_BYTES);
        assert_eq!(ann.affixed_non_head_kinds.slots.len(), 2);
        assert_eq!(ann.affixed_non_head_kinds.tables.len(), 2);
    }

    #[test]
    fn shared_affixed_non_head_kinds_produces_bit_identical_parses() {
        let mut g = crate::integration::compound_head_gate::gated_grammar();
        let first_mrid = g.strata[0]
            .mrules
            .iter()
            .copied()
            .find(|m| {
                matches!(
                    g.mrules[m.0 as usize],
                    pg_grammar_model::model::MorphRuleDef::Compounding(_)
                )
            })
            .expect("compounding rule");
        let pg_grammar_model::model::MorphRuleDef::Compounding(ref mut first_rule) =
            g.mrules[first_mrid.0 as usize]
        else {
            unreachable!();
        };
        first_rule.inflect_before_compounding = true;
        let dup_rule: pg_grammar_model::model::CompoundingRuleDef =
            serde_json::from_value(serde_json::to_value(&*first_rule).unwrap()).unwrap();
        let dup_mrid = MRuleId(g.mrules.len() as u32);
        g.mrules
            .push(pg_grammar_model::model::MorphRuleDef::Compounding(dup_rule));
        g.strata[0].mrules.push(dup_mrid);

        let g = std::sync::Arc::new(g);
        let shared = crate::Morpher::new(std::sync::Arc::clone(&g), 100_000);
        assert_eq!(
            shared.root_annotations.affixed_non_head_kinds.slots.len(),
            2
        );
        assert_eq!(
            shared.root_annotations.affixed_non_head_kinds.tables.len(),
            1
        );
        assert!(std::ptr::eq(
            shared
                .root_annotations
                .affixed_non_head_kinds(StratumId(0), first_mrid)
                .unwrap(),
            shared
                .root_annotations
                .affixed_non_head_kinds(StratumId(0), dup_mrid)
                .unwrap(),
        ));

        let unfiltered = crate::engine_config::EngineConfig::cli()
            .with_work_cap(100_000)
            .with_switches(crate::engine_config::EngineSwitches {
                cache: pg_rules::cache::CacheSwitches {
                    affixed_non_head_filter: false,
                    ..pg_rules::cache::CacheSwitches::default()
                },
                ..Default::default()
            })
            .build(g);

        for word in ["bakist", "bakists", "badu", "badust", "kidus"] {
            let a = shared.parse_word(word);
            let b = unfiltered.parse_word(word);
            assert_eq!(a.analyses, b.analyses, "analyses differ for {word}");
            assert_eq!(a.capped, b.capped, "capped differs for {word}");
            assert_eq!(
                a.depth_capped, b.depth_capped,
                "depth_capped differs for {word}"
            );
        }
    }
}
