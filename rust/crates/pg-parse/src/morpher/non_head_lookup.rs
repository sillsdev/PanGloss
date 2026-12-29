//! The lexicon as a compounding rule's non-head lookup: eligibility bits per requirement, the cached root search, and the first-member prefix walks.

use std::sync::Mutex;

use pg_featstruct::FsId;
use pg_grammar_model::model::{Grammar, LexEntryId, MRuleId, MprSet, StratumId};
use pg_rules::word::ResolvedRoot;

use super::Morpher;
use crate::root_trie::{EligibleNodes, KindNodes, RootAllomorphIndex};

/// Eligibility bits for each (target stratum, requirement) pair a compounding rule in `>= target stratum` asks about; empty without compounding.
pub(super) fn build_non_head_eligible(
    g: &Grammar,
    index: &RootAllomorphIndex,
) -> std::collections::HashMap<(StratumId, FsId, MprSet), EligibleNodes> {
    let mut out = std::collections::HashMap::new();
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
            // The rule's own restriction, and none: the second is what a recorded parse asks for to name the splits the first drops.
            let restrictions = [rule.non_head_prod_restrictions_mpr.clone(), MprSet::EMPTY];
            for target in (0..=si).map(|j| StratumId(j as u8)) {
                if target != stratum && g.strata[target.0 as usize].entries.is_empty() {
                    continue;
                }
                for prod in &restrictions {
                    if out.contains_key(&(target, required, prod.clone())) {
                        continue;
                    }
                    let mut verdict: std::collections::HashMap<LexEntryId, bool> =
                        std::collections::HashMap::new();
                    let nodes = index.trie(target).eligible_nodes(&mut |le| {
                        *verdict.entry(le).or_insert_with(|| {
                            let entry = &g.entries[le.0 as usize];
                            pg_featstruct::is_unifiable(
                                required_fs,
                                g.fs_interner.get(entry.syn_fs),
                            ) && prod.compound_match(&entry.mpr)
                        })
                    });
                    out.insert((target, required, prod.clone()), nodes);
                }
            }
        }
    }
    out
}

/// The root kinds of every compounding rule that takes an affixed non-head, marked on its own and non-empty earlier strata's tries; empty when none does.
pub(super) fn build_affixed_non_head_kinds(
    g: &Grammar,
    cache: &pg_rules::cache::RuleCache,
    index: &RootAllomorphIndex,
) -> std::collections::HashMap<(StratumId, MRuleId), KindNodes> {
    let mut out = std::collections::HashMap::new();
    for (si, sd) in g.strata.iter().enumerate() {
        let stratum = StratumId(si as u8);
        for &mrid in &sd.mrules {
            let Some(kinds) = cache.affixed_non_head_roots(g, mrid, stratum) else {
                continue;
            };
            let mut of_entry = std::collections::HashMap::new();
            for target in (0..=si).map(|j| StratumId(j as u8)) {
                if target != stratum && g.strata[target.0 as usize].entries.is_empty() {
                    continue;
                }
                let nodes = index.trie(target).kind_nodes(&mut |le: LexEntryId| {
                    *of_entry
                        .entry(le)
                        .or_insert_with(|| kinds.of(&g.entries[le.0 as usize]))
                });
                out.insert((target, mrid), nodes);
            }
        }
    }
    out
}

/// The lexicon as a compounding rule's non-head lookup: the root search with its per-word cache, and the prefix walk over the eligibility bits.
pub(super) struct MorpherLookup<'m> {
    pub(super) morpher: &'m Morpher,
    pub(super) search_cache: &'m Mutex<crate::root_search_cache::RootSearchCache>,
    pub(super) affixed: pg_rules::stratum::AffixedMemo,
    pub(super) splits: pg_rules::stratum::SplitMemo,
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
        let eligible =
            self.morpher
                .non_head_eligible
                .get(&(st, non_head_required, non_head_prod.clone()))?;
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
        let kinds = self.morpher.affixed_non_head_kinds.get(&(st, rule))?;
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
        m.head_gate
            .root_at_edge(&m.g, &m.root_index, overlay, st, rule, shape)
    }

    fn required_root_rules(
        &self,
        st: StratumId,
    ) -> Option<&std::collections::HashMap<MRuleId, u64>> {
        if !self.gate_roots {
            return None;
        }
        self.morpher.required_root_gate.rules(st)
    }

    fn required_roots_present(&self, st: StratumId, shape: &pg_shape::Shape) -> u64 {
        let m = self.morpher;
        let overlay = m.overlay.as_deref();
        m.required_root_gate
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

    fn affixed_memo(&self) -> Option<&pg_rules::stratum::AffixedMemo> {
        // The census counts every lookup, repeats included.
        (!pg_rules::branch_census::enabled()).then_some(&self.affixed)
    }

    fn split_memo(&self) -> Option<&pg_rules::stratum::SplitMemo> {
        // The census counts every lookup, repeats included.
        (self.morpher.compound_rows && !pg_rules::branch_census::enabled()).then_some(&self.splits)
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
