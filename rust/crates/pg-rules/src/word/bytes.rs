//! Byte-size estimates for a `Word`, used to charge the memo byte budget.

use super::*;

/// Approximate heap-byte cost of one `Shape` (per-node overhead plus `feat_width` `u64` lanes); a rough estimate is sufficient since this only sizes the memo byte budget, so no allocator introspection.
fn estimate_shape_bytes(shape: &Shape) -> usize {
    const PER_NODE_FIXED: usize = 16; // kind + char_def(u32) + flags + cd_set, rounded up
    let n = shape.len();
    n * PER_NODE_FIXED + n * shape.feat_width() as usize * std::mem::size_of::<u64>()
}

/// Approximate heap-byte cost of one `FeatureStruct`, recursing into `Complex` values.
pub(super) fn estimate_fs_bytes(fs: &FeatureStruct) -> usize {
    const ENTRY_FIXED: usize = 24; // FeatId + enum discriminant + Vec slot overhead, rounded up
    fs.entries()
        .iter()
        .map(|(_, v)| {
            ENTRY_FIXED
                + match v {
                    pg_featstruct::FeatureValue::Symbolic(_) => {
                        std::mem::size_of::<pg_featstruct::SymbolBits>()
                    }
                    pg_featstruct::FeatureValue::Complex(inner) => estimate_fs_bytes(inner),
                }
        })
        .sum()
}

/// Per-field decomposition of `estimate_word_bytes`'s total, for the `HC_WORD_STATS=1` diagnostic
/// (`crate::word_stats`) — see `docs/research/word-memory-trace.md` for what each field's measured
/// share turned out to be. `non_heads`/`alternatives` are each the *recursive total* of the nested
/// `Word`s they hold, not a per-node count, matching `estimate_word_bytes`'s own recursion.
#[derive(Clone, Copy, Debug, Default)]
pub struct WordByteBreakdown {
    /// `size_of::<Word>()` — the struct's own inline fields (pointers, small enums, indices).
    pub base: usize,
    pub shape: usize,
    pub syn_fs: usize,
    pub real_fs: usize,
    /// Wide words and supplied-root MPR field growth, charged per retained owner.
    pub mpr: usize,
    pub morphs: usize,
    pub mrule_apps: usize,
    pub obligatory: usize,
    pub unapplied_rule_counts: usize,
    pub root_runtime_id: usize,
    /// The `LaneSet` of a bundle: every lane's feature structure and MPR set, and the set itself. Zero on a plain word.
    pub lanes: usize,
    /// Recursive total over every `Word` in `non_heads`.
    pub non_heads: usize,
    /// Recursive total over every `Rc<Word>` in `alternatives` — omitted by `estimate_word_bytes`
    /// before this diagnostic (`docs/research/word-memory-trace.md` §2); alternatives are
    /// "empty on almost every word" (`Word::alternatives`'s doc) but a full merged-candidate
    /// subtree on every one that is not, so a single pathological entry can dominate.
    pub alternatives: usize,
}

impl WordByteBreakdown {
    pub fn total(&self) -> usize {
        self.base
            + self.shape
            + self.syn_fs
            + self.real_fs
            + self.mpr
            + self.morphs
            + self.mrule_apps
            + self.obligatory
            + self.unapplied_rule_counts
            + self.root_runtime_id
            + self.lanes
            + self.non_heads
            + self.alternatives
    }

    /// Component-wise accumulate `other` into `self`, for summing a breakdown over many `Word`s.
    pub fn add_assign(&mut self, other: &WordByteBreakdown) {
        self.base += other.base;
        self.shape += other.shape;
        self.syn_fs += other.syn_fs;
        self.real_fs += other.real_fs;
        self.mpr += other.mpr;
        self.morphs += other.morphs;
        self.mrule_apps += other.mrule_apps;
        self.obligatory += other.obligatory;
        self.unapplied_rule_counts += other.unapplied_rule_counts;
        self.root_runtime_id += other.root_runtime_id;
        self.lanes += other.lanes;
        self.non_heads += other.non_heads;
        self.alternatives += other.alternatives;
    }
}

/// Approximate heap-byte cost of one `Word`, broken down by field. Recurses into `non_heads` (the
/// nested-`Word` growth the memo byte budget exists to bound) and into `alternatives` (the
/// stratum-merge's folded-candidate list — see `WordByteBreakdown::alternatives`'s doc for why
/// this recursion was added). `source`'s `Rc<Word>` chain is deliberately **not** recursed into:
/// it is shared across many stratum outputs (see the field's doc), so counting its pointee per
/// clone would wildly overstate distinct memory: only the pointer's own bytes are counted here,
/// same as any other `Option<Rc<_>>` field.
///
/// `alternatives` is now `Vec<Rc<Word>>` too, but is still recursed into (unlike `source`) because
/// the per-entry budget this feeds wants each owner's full attributable cost. That does mean two
/// owners that both hold a clone of the same canonical `Word` — the memo store and the live
/// frontier, most commonly, since a `Vec<Word>` clone now clones `Rc` pointers instead of the
/// subtree — will each count that shared subtree in full: a real double-count of one allocation
/// across two totals, not merely a hypothetical one. It biases the byte budget conservative
/// (evicts sooner than the true retained set requires) rather than under; it is not a live-memory
/// bound (see the work-cap contract).
pub fn estimate_word_bytes_breakdown(w: &Word) -> WordByteBreakdown {
    let mut b = WordByteBreakdown {
        // Fixed at the size `Word` had when the capture budgets were calibrated, so shrinking the struct does not move any estimate.
        base: LEGACY_WORD_BYTES - std::mem::size_of::<Shape>()
            + pg_shape::INLINE_COLUMNS_BYTES
            // `Word` holds two inline feature structures (`syn_fs`, `real_fs`); each keeps its old 24-byte weight.
            + 2 * (pg_featstruct::FEATURE_STRUCT_INLINE_BYTES
                - std::mem::size_of::<FeatureStruct>())
            + std::mem::size_of::<MprSet>()
            - std::mem::size_of::<u64>(),
        shape: estimate_shape_bytes(&w.shape),
        syn_fs: estimate_fs_bytes(w.skeleton_fields().0),
        real_fs: estimate_fs_bytes(&w.real_fs),
        mpr: mpr_extra_bytes(w),
        morphs: w.morphs.len() * std::mem::size_of::<MorphRecord>(),
        mrule_apps: w.trail.len() * std::mem::size_of::<Option<MRuleId>>()
            + w.trail.len() * std::mem::size_of::<Option<AllomorphId>>()
            + std::mem::size_of_val(w.applied_realizational_rules()),
        obligatory: w.obligatory.len() * std::mem::size_of::<FeatId>(),
        unapplied_rule_counts: w.trail.rule_counts().len()
            * (std::mem::size_of::<MRuleId>() + std::mem::size_of::<u32>()),
        root_runtime_id: w.root_runtime_id_or_lanes().map_or(0, str::len),
        lanes: w.lanes().map_or(0, LaneSet::estimated_bytes),
        non_heads: 0,
        alternatives: 0,
    };
    for nh in w.non_heads() {
        b.non_heads += estimate_word_bytes_breakdown(nh).total();
    }
    for alt in w.alternatives.iter() {
        b.alternatives += alt.estimated_bytes();
    }
    b
}

/// Charges every retained supplied payload, including non-head roots flattened into morph records. A bundle's skeleton holds `Placeholder` payloads and placeholder fields, so its real MPR growth is charged per lane in `LaneSet::estimated_bytes`.
fn mpr_extra_bytes(w: &Word) -> usize {
    w.skeleton_fields().1.heap_bytes()
        + w.morphs
            .iter()
            .map(|m| match m.runtime_root_or_placeholder() {
                Some(RuntimeRoot::Supplied(root)) => {
                    std::mem::size_of::<MprSet>() - std::mem::size_of::<u64>()
                        + root.mpr.heap_bytes()
                }
                Some(RuntimeRoot::Guessed(_) | RuntimeRoot::Placeholder) | None => 0,
            })
            .sum::<usize>()
}

/// Approximate heap-byte cost of one `Word` (see `estimate_word_bytes_breakdown` for the
/// per-field decomposition this sums).
pub fn estimate_word_bytes(w: &Word) -> usize {
    estimate_word_bytes_breakdown(w).total()
}

/// Approximate heap-byte cost of a `MemoEntry`'s `results`, the payload the memo byte budget accounts against.
pub fn estimate_words_bytes(words: &[Word]) -> usize {
    words.iter().map(estimate_word_bytes).sum()
}

/// Platform-independent logical charge for a retained search word and its indexes.
/// Fixed weights account for spare collection capacity; the trail slab is charged separately.
pub(crate) fn retained_word_bytes(w: &Word) -> usize {
    512usize
        .saturating_add(mpr_extra_bytes(w))
        .saturating_add(w.lanes().map_or(0, LaneSet::estimated_bytes))
        .saturating_add(w.shape.len().saturating_mul(8))
        .saturating_add(w.morphs.len().saturating_mul(64))
        .saturating_add(w.obligatory.len().saturating_mul(16))
}

#[cfg(test)]
mod tests;
