//! The lexicon as a compounding rule's non-head lookup: the cached root search and first-member prefix walks.

use std::sync::Mutex;

use pg_featstruct::FsId;
use pg_grammar_model::model::{MRuleId, MprSet, StratumId};
use pg_rules::word::ResolvedRoot;

use super::Morpher;

/// The lexicon as a compounding rule's non-head lookup: the root search with its per-word cache, and the prefix walk over the eligibility bits.
pub(super) struct MorpherLookup<'m> {
    pub(super) morpher: &'m Morpher,
    pub(super) search_cache: &'m Mutex<crate::root_search_cache::RootSearchCache>,
    /// Whether this parse may drop compounding splits by their head.
    pub(super) gate_heads: bool,
    /// Whether this parse may refuse affixes by the roots in the word.
    pub(super) gate_roots: bool,
    /// Whether root guessing is active for this parse.
    pub(super) guess_roots_active: bool,
}

impl pg_rules::stratum::RootOracle for MorpherLookup<'_> {
    fn search(
        &self,
        st: StratumId,
        shape: &pg_shape::Shape,
        stats: Option<&pg_rules::stats::StatsCollector>,
    ) -> Vec<ResolvedRoot> {
        if let Some(stats) = stats {
            stats.record_root_index_attempt(st, shape.len() as u64);
        }
        pg_rules::branch_census::record_non_head_lookup(st, shape);
        self.morpher
            .search_roots(st, shape, stats, self.search_cache)
    }

    fn head_root_at_edge(
        &self,
        st: StratumId,
        rule: MRuleId,
        shape: &dyn Fn() -> pg_shape::Shape,
    ) -> Option<bool> {
        if !self.gate_heads {
            return None;
        }
        let m = self.morpher;
        let overlay = m.overlay.as_deref();
        let census = pg_rules::branch_census::enabled();
        let start = census.then(|| {
            (
                pg_rules::branch_census::active_work_steps(),
                pg_rules::branch_census::Timer::start(),
            )
        });
        let ans = m.root_annotations.head_gate.root_at_edge(
            &m.g,
            &m.root_index,
            overlay,
            st,
            rule,
            shape,
        );
        if let Some(((work0, t0), value)) = start.zip(ans) {
            pg_rules::branch_census::record_gate_head(
                pg_rules::branch_census::active_work_steps().saturating_sub(work0),
                t0.ns(),
                !value,
            );
        }
        ans
    }

    fn has_extra_roots_in(&self, st: StratumId) -> bool {
        self.morpher
            .overlay
            .as_ref()
            .is_some_and(|overlay| overlay.has_roots_in(st))
    }

    fn has_external_roots(&self) -> bool {
        self.morpher.overlay.is_some() || self.guess_roots_active
    }
}

impl pg_rules::stratum::NonHeadLookup for MorpherLookup<'_> {
    fn eligible_prefix_ends(
        &self,
        st: StratumId,
        non_head_required: FsId,
        non_head_prod: &MprSet,
        shape: &pg_shape::Shape,
    ) -> Option<Vec<bool>> {
        // Roots the grammar does not own need the search itself.
        if self.morpher.overlay.is_some() {
            return None;
        }
        let (kinds, bit) = self.morpher.root_annotations.non_head_eligible(
            st,
            non_head_required,
            non_head_prod,
        )?;
        let census = pg_rules::branch_census::enabled();
        let start = census.then(|| {
            (
                pg_rules::branch_census::active_work_steps(),
                pg_rules::branch_census::Timer::start(),
            )
        });
        let ans = self
            .morpher
            .root_index
            .root_ends(&self.morpher.g, st, shape, 0, kinds, 1u64 << bit)
            .map(|masks| masks.into_iter().map(|mask| mask != 0).collect());
        if let Some((work0, t0)) = start {
            pg_rules::branch_census::record_gate_eligible_prefix(
                pg_rules::branch_census::active_work_steps().saturating_sub(work0),
                t0.ns(),
            );
        }
        ans
    }

    fn eligible_prefix_ends_batch(
        &self,
        st: StratumId,
        specs: &[(FsId, &MprSet)],
        shape: &pg_shape::Shape,
    ) -> Option<Vec<u64>> {
        // Roots the grammar does not own need the search itself.
        if self.morpher.overlay.is_some() {
            return None;
        }
        let lookup = self
            .morpher
            .root_annotations
            .non_head_eligible_batch(st, specs)?;
        let census = pg_rules::branch_census::enabled();
        let start = census.then(|| {
            (
                pg_rules::branch_census::active_work_steps(),
                pg_rules::branch_census::Timer::start(),
            )
        });
        let ans = lookup.walk(&self.morpher.g, &self.morpher.root_index, st, shape);
        if let Some((work0, t0)) = start {
            pg_rules::branch_census::record_gate_eligible_prefix(
                pg_rules::branch_census::active_work_steps().saturating_sub(work0),
                t0.ns(),
            );
        }
        ans
    }

    fn root_ends(
        &self,
        st: StratumId,
        rule: MRuleId,
        shape: &pg_shape::Shape,
        start: usize,
        wanted: u64,
    ) -> Option<pg_rules::stratum::RootEnds> {
        let kinds = self
            .morpher
            .root_annotations
            .affixed_non_head_kinds(st, rule)?;
        let census = pg_rules::branch_census::enabled();
        let start_t = census.then(|| {
            (
                pg_rules::branch_census::active_work_steps(),
                pg_rules::branch_census::Timer::start(),
            )
        });
        let ends =
            self.morpher
                .root_index
                .root_ends(&self.morpher.g, st, shape, start, kinds, wanted)?;
        if let Some((work0, t0)) = start_t {
            pg_rules::branch_census::record_gate_root_ends(
                pg_rules::branch_census::active_work_steps().saturating_sub(work0),
                t0.ns(),
            );
        }
        Some(pg_rules::stratum::RootEnds {
            ends,
            all_roots: self.morpher.overlay.is_none(),
        })
    }

    fn required_root_rules(
        &self,
        st: StratumId,
    ) -> Option<
        &std::collections::HashMap<
            MRuleId,
            pg_rules::morph::required_root_gate::RequiredRootGateRule,
        >,
    > {
        if !self.gate_roots {
            return None;
        }
        self.morpher.root_annotations.required_root_gate.rules(st)
    }

    fn required_roots_present(&self, st: StratumId, shape: &pg_shape::Shape) -> u64 {
        let m = self.morpher;
        let overlay = m.overlay.as_deref();
        m.root_annotations
            .required_root_gate
            .present(&m.g, &m.root_index, overlay, st, shape)
    }

    fn required_roots_present_for(
        &self,
        st: StratumId,
        shape: &pg_shape::Shape,
        wanted: u64,
    ) -> u64 {
        let m = self.morpher;
        let overlay = m.overlay.as_deref();
        m.root_annotations.required_root_gate.present_for(
            &m.g,
            &m.root_index,
            overlay,
            st,
            shape,
            wanted,
        )
    }

    fn is_opaque_rule_in_stratum(&self, st: StratumId, id: MRuleId) -> bool {
        if !self.gate_roots {
            return false;
        }
        self.morpher
            .root_annotations
            .required_root_gate
            .is_opaque_rule(st, id)
    }

    fn head_split_dropped(
        &self,
        word: &pg_rules::word::Word,
        rule: MRuleId,
        head: &pg_shape::Shape,
    ) {
        let g = &self.morpher.g;
        let table = &g.char_tables[g.strata[word.stratum.0 as usize].table.0 as usize];
        let residue = crate::surface::to_plain_string(table, head, false);
        pg_rules::partials::record_dropped(rule, residue, || {
            self.morpher.morpheme_ids_of(&word.trail.rules())
        });
    }

    fn prefix_roots(
        &self,
        st: StratumId,
        shape: pg_shape::Shape,
    ) -> Option<Box<dyn pg_rules::stratum::PrefixRoots + '_>> {
        // Supplied roots need the search itself.
        if self.morpher.overlay.is_some() {
            return None;
        }
        Some(Box::new(CachedPrefixRoots {
            morpher: self.morpher,
            shape,
            walks: None,
            stratum: st,
            search_cache: self.search_cache,
        }))
    }
}

/// One rule application's first-member walks behind the word's root search cache: each split is looked up and filled exactly as `search_roots` would, and only a miss steps a walk, which is made, with its one encoding of the shape, on the first miss.
struct CachedPrefixRoots<'m> {
    morpher: &'m Morpher,
    shape: pg_shape::Shape,
    walks: Option<crate::root_trie::PrefixRootWalks<'m>>,
    stratum: StratumId,
    search_cache: &'m Mutex<crate::root_search_cache::RootSearchCache>,
}

impl pg_rules::stratum::PrefixRoots for CachedPrefixRoots<'_> {
    fn roots_at(
        &mut self,
        start: usize,
        end: usize,
        key: &pg_shape::Shape,
    ) -> Option<Vec<ResolvedRoot>> {
        let cached = self
            .search_cache
            .lock()
            .expect("root cache poisoned")
            .get(self.stratum, key);
        let hit = cached.is_some();
        if pg_rules::branch_census::enabled() {
            pg_rules::branch_census::record_prefix_root(hit);
        }
        let raw = match cached {
            Some(raw) => raw,
            None => {
                // The walk's roots and work at `end` are the search's on `key`, so the cache weighs and keeps the entry as it would have.
                let walks = self.walks.get_or_insert_with(|| {
                    self.morpher.root_index.prefix_root_walks(
                        &self.morpher.g,
                        self.stratum,
                        &self.shape,
                    )
                });
                let (roots, work) = walks.roots_and_work_at(start, end)?;
                let raw = roots.to_vec();
                self.search_cache
                    .lock()
                    .expect("root cache poisoned")
                    .insert(self.stratum, key, &raw, work);
                raw
            }
        };
        Some(
            raw.into_iter()
                .map(|(allo, entry)| ResolvedRoot::Grammar(allo, entry))
                .collect(),
        )
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use crate::engine_config::EngineConfig;
    use pg_rules::branch_census::{self, BranchCensusSnapshot};

    fn parse_with_census(
        morpher: &crate::Morpher,
        word: &str,
    ) -> (crate::ParseOutcome, BranchCensusSnapshot) {
        let _on = branch_census::scoped(true);
        branch_census::reset();
        let outcome = morpher.parse_word(word);
        let snap = branch_census::snapshot();
        branch_census::reset();
        (outcome, snap)
    }

    fn assert_non_destructive_and_attributed(morpher: &crate::Morpher, words: &[&str]) {
        for &word in words {
            let off = {
                let _off = branch_census::scoped(false);
                morpher.parse_word(word)
            };
            let (on, snap) = parse_with_census(morpher, word);
            assert_eq!(on.analyses, off.analyses, "analyses differ for {word}");
            assert_eq!(
                on.work_steps, off.work_steps,
                "census changed work steps for {word}"
            );
            assert_eq!(
                snap.unassigned_work,
                0,
                "unassigned work for {word}: {}",
                snap.to_tsv()
            );
        }
    }

    #[test]
    fn census_keeps_head_gate_and_compound_filters_active() {
        let g = Arc::new(crate::integration::compound_head_gate::gated_grammar());
        let morpher = EngineConfig::cli().build(g);
        assert_non_destructive_and_attributed(
            &morpher,
            &["bakist", "bakists", "badu", "badust", "kidus"],
        );
        let (_, snap) = parse_with_census(&morpher, "bakist");
        assert!(
            snap.gate_head_refusals > 0,
            "expected head gate refusals: {}",
            snap.to_tsv()
        );
    }

    #[test]
    fn census_keeps_required_root_gate_active_and_attributes_required_slots() {
        let g = Arc::new(crate::integration::required_root_gate::gated_grammar());
        let morpher = EngineConfig::cli().build(g);
        assert_non_destructive_and_attributed(
            &morpher,
            &["pilomi", "takumi", "taku", "takutami", "nesami"],
        );
        let (_, takumi) = parse_with_census(&morpher, "takumi");
        assert!(
            takumi.gate_required_root_refusals > 0,
            "expected required-root gate refusals: {}",
            takumi.to_tsv()
        );
        let (_, taku) = parse_with_census(&morpher, "taku");
        assert!(
            taku.required_slot_work > 0 && taku.required_slot_refusals > 0,
            "expected attributed required-slot work and refusal: {}",
            taku.to_tsv()
        );
    }
}
