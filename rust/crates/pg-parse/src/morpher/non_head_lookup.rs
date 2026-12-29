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
}

impl pg_rules::stratum::NonHeadLookup for MorpherLookup<'_> {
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

    fn eligible_prefix_ends(
        &self,
        st: StratumId,
        non_head_required: FsId,
        non_head_prod: &MprSet,
        shape: &pg_shape::Shape,
    ) -> Option<Vec<bool>> {
        // Roots the grammar does not own, and the census that counts every lookup, need the search itself.
        if self.morpher.overlay.is_some() || pg_rules::branch_census::enabled() {
            return None;
        }
        let eligible = self.morpher.root_annotations.non_head_eligible(
            st,
            non_head_required,
            non_head_prod,
        )?;
        self.morpher
            .root_index
            .eligible_prefix_ends(&self.morpher.g, st, shape, eligible)
    }

    fn root_ends(
        &self,
        st: StratumId,
        rule: MRuleId,
        shape: &pg_shape::Shape,
        start: usize,
        wanted: u64,
    ) -> Option<pg_rules::stratum::RootEnds> {
        // The census counts every lookup, so it needs the search itself.
        if pg_rules::branch_census::enabled() {
            return None;
        }
        let kinds = self
            .morpher
            .root_annotations
            .affixed_non_head_kinds(st, rule)?;
        let ends =
            self.morpher
                .root_index
                .root_ends(&self.morpher.g, st, shape, start, kinds, wanted)?;
        Some(pg_rules::stratum::RootEnds {
            ends,
            all_roots: self.morpher.overlay.is_none(),
        })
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
        m.root_annotations
            .head_gate
            .root_at_edge(&m.g, &m.root_index, overlay, st, rule, shape)
    }

    fn required_root_rules(
        &self,
        st: StratumId,
    ) -> Option<&std::collections::HashMap<MRuleId, u64>> {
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
        // As `eligible_prefix_ends`: supplied roots and the census need the search itself.
        if self.morpher.overlay.is_some() || pg_rules::branch_census::enabled() {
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

    fn has_extra_roots_in(&self, st: StratumId) -> bool {
        self.morpher
            .overlay
            .as_ref()
            .is_some_and(|overlay| overlay.has_roots_in(st))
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
