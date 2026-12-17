//! The alternative index: how a stratum folds candidates that share an analysis state into one canonical word.

use crate::canonical::Canonicals;
use crate::observations::Recorder;
use crate::word::key::WordKey;
use crate::word::Word;
use crate::word_set::fold_hash;
use pg_featstruct::union;
use rustc_hash::FxHashMap as HashMap;

/// Widen the canonical's syntactic FS over the folded alternative's, since only the canonical is un-applied further (C# `AnalysisStratumRule.GeneralizeSyntacticFeatureStruct`).
pub(super) fn generalize_syn_fs(
    canonical: &mut Word,
    alternative: &Word,
    mask_of: &impl Fn(pg_featstruct::FeatId) -> u64,
) {
    widen_syn_fs(canonical.syn_fs_mut(), alternative.syn_fs(), mask_of);
}

/// `generalize_syn_fs` on the feature structures themselves.
pub(super) fn widen_syn_fs(
    canonical: &mut pg_featstruct::FeatureStruct,
    alternative: &pg_featstruct::FeatureStruct,
    mask_of: &impl Fn(pg_featstruct::FeatId) -> u64,
) {
    if canonical != alternative {
        *canonical = union(canonical, alternative, mask_of);
    }
}

/// What `dedup_alternative` remembers about one canonical's alternatives: which of them it has kept, as hash plus position. An alternative's `AltKey` is `WordKey` plus the two fields `Word::expand_alternatives`/`is_word_valid_traced` read off it that `WordKey` omits (`docs/research/alt-yield.md` §pruning); the kept alternatives and the canonical already hold all three, so none is copied here and equality is still checked field by field.
#[derive(Default)]
pub(super) struct AltIndex {
    /// The canonical's syntactic FS when its first alternative arrived. `generalize_syn_fs` widens the stored canonical afterwards, so the original has to be kept; it is one shared pointer.
    pub(super) canonical_syn_fs: pg_featstruct::FeatureStruct,
    /// `(hash, j)`: `j` is a position in the canonical's `alternatives`, or `CANONICAL` for the canonical itself.
    pub(super) table: hashbrown::HashTable<(u32, u32)>,
}

pub(super) type AltKeys = HashMap<usize, AltIndex>;

impl AltIndex {
    pub(super) const CANONICAL: u32 = u32::MAX;
}

pub(super) fn alt_key_hash(
    key: &WordKey,
    syn_fs: &pg_featstruct::FeatureStruct,
    obligatory: &[pg_featstruct::FeatId],
) -> u32 {
    use std::hash::BuildHasher;
    fold_hash(rustc_hash::FxBuildHasher.hash_one((key, syn_fs, obligatory)))
}

/// A match against the canonical's frozen state or an earlier-kept alternative replays identically, so `w` is pure duplication (docs/research/alt-yield.md); a returned word must be pushed onto `alternatives` before the next call.
pub(super) fn dedup_alternative(
    words: &mut Canonicals,
    alt_keys: &mut AltKeys,
    idx: usize,
    dedup_key: &WordKey,
    w: Word,
    mask_of: &impl Fn(pg_featstruct::FeatId) -> u64,
    recorder: Option<&dyn Recorder>,
) -> Option<Word> {
    pub(super) fn spread(h: u32) -> u64 {
        u64::from(h) << 32 | u64::from(h)
    }
    // The canonical read in place: its key fields, and beside them its syntactic features and alternatives.
    let canonical = words.key_fields(idx);
    let seen = alt_keys.entry(idx).or_insert_with(|| {
        let mut index = AltIndex {
            canonical_syn_fs: words.syn_fs(idx).clone(),
            ..AltIndex::default()
        };
        let h = alt_key_hash(
            &WordKey::of(&canonical),
            words.syn_fs(idx),
            &canonical.rest.obligatory,
        );
        index
            .table
            .insert_unique(spread(h), (h, AltIndex::CANONICAL), |&(h, _)| spread(h));
        index
    });
    let h = alt_key_hash(dedup_key, w.syn_fs(), &w.obligatory);
    let canonical_syn_fs = &seen.canonical_syn_fs;
    let found = seen.table.find(spread(h), |&(stored, j)| {
        if stored != h {
            return false;
        }
        if j == AltIndex::CANONICAL {
            return *canonical_syn_fs == *w.syn_fs()
                && canonical.rest.obligatory == w.obligatory
                && dedup_key.matches_fields(&canonical);
        }
        let alt = words
            .alternatives(idx)
            .get(j as usize)
            .expect("an alternative index entry names a kept alternative");
        *alt.syn_fs() == *w.syn_fs() && alt.matches_fields(dedup_key, &w.obligatory, &canonical)
    });
    let novel = found.is_none();
    if let (Some(recorder), Some(&(_, at))) = (recorder, found) {
        let retained = if at == AltIndex::CANONICAL {
            words.trace_at(idx)
        } else {
            words
                .alternatives(idx)
                .get(at as usize)
                .and_then(|alternative| alternative.trace(words.trace_at(idx)))
        };
        recorder.merged(&w, retained, true);
    }
    if novel {
        let next = u32::try_from(words.alternatives(idx).len())
            .expect("a canonical holds fewer than 2^32 alternatives");
        seen.table
            .insert_unique(spread(h), (h, next), |&(h, _)| spread(h));
    }
    widen_syn_fs(words.syn_fs_mut(idx), w.syn_fs(), mask_of);
    novel.then_some(w)
}

#[cfg(test)]
mod dedup_alternative_tests;
#[cfg(test)]
mod generalize_syn_fs_tests;
