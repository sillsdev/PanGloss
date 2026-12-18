//! The order of `stems` choices: one weighted score per (stem, class) row, lowest first, with every preference a weight and no tiers.

use std::collections::HashMap;
use std::sync::Arc;

use pg_lexicon::{StemShape, SuppliedLexiconRuntime};
use pg_parse::SettleRank;
use unicode_normalization::UnicodeNormalization;

/// The weights of the row score, in nats. A term that needs data the session may lack (the model of how root-like a stem looks) fades with the roots it was built from, and a heavy weight on morphemes takes its place, so a grammar with few roots is ordered as before: fewest morphemes, the class with most entries, class id, stem. Tuned on held-out roots of the tam, swh and sme lanes; one set for every grammar.
pub(super) struct StemWeights {
    /// Per morpheme in the reading: more affixes cost more.
    pub morpheme: f64,
    /// Per nat of class rarity, `-ln` of the class's share of the grammar's entries.
    pub class: f64,
    /// Per nat of `-ln P(stem)` under the model of the grammar's roots.
    pub shape: f64,
    /// Added when the whole word is the stem; negative favours a word that is itself a root.
    pub whole_word: f64,
    /// The roots at which the shape model counts half: its weight is scaled by `roots / (roots + this)`.
    pub shape_half_roots: f64,
    /// Added to the morpheme weight, times the square of the share of the shape model not yet earned, so a grammar with few roots orders by morpheme count first.
    pub few_roots_morpheme: f64,
    /// The order pairs are tried in under a cap (`order`): weight of the stem's whole cost under the root model.
    pub order_shape: f64,
    /// Weight of the stem's cost per character, so a long stem is not tried last only for its length.
    pub order_per_char: f64,
    /// Added when the whole word is the stem.
    pub order_whole_word: f64,
}

impl StemWeights {
    pub(super) const FIXED: Self = Self {
        morpheme: 6.0,
        class: 0.5,
        shape: 2.0,
        whole_word: -2.5,
        shape_half_roots: 100.0,
        few_roots_morpheme: 100.0,
        order_shape: 0.5,
        order_per_char: 8.0,
        order_whole_word: -10.0,
    };
}

/// The scoring of one request: the grammar's class sizes and root model at the current revision.
pub(super) struct StemRanker {
    shape: Arc<StemShape>,
    class_cost: HashMap<String, f64>,
    morpheme: f64,
    shape_weight: f64,
    class_floor: f64,
}

impl StemRanker {
    pub(super) fn new(
        lexicon: &SuppliedLexiconRuntime,
        doc_probs: Option<&HashMap<String, f64>>,
        document_weight: f64,
    ) -> Self {
        let w = &StemWeights::FIXED;
        let shape = lexicon.stem_shape();
        let signatures = lexicon.catalog().signatures();
        let total: f64 = signatures.iter().map(|s| s.entry_count as f64).sum();
        let spread = 0.5 * signatures.len() as f64;
        let doc_weight = document_weight.clamp(0.0, 1.0);
        let class_cost: HashMap<String, f64> = signatures
            .iter()
            .map(|s| {
                let p_base = (s.entry_count as f64 + 0.5) / (total + spread);
                let p = match doc_probs
                    .and_then(|probs| probs.get(s.id.as_str()).copied())
                    .filter(|_| doc_weight > 0.0)
                {
                    Some(p_doc) => (1.0 - doc_weight) * p_base + doc_weight * p_doc,
                    None => p_base,
                };
                (s.id.as_str().to_string(), -p.ln())
            })
            .collect();
        let class_floor = class_cost.values().copied().fold(f64::INFINITY, f64::min);
        let roots = shape.roots() as f64;
        let earned = roots / (roots + w.shape_half_roots);
        Self {
            morpheme: w.morpheme + w.few_roots_morpheme * (1.0 - earned).powi(2),
            shape_weight: w.shape * earned,
            class_floor: if class_floor.is_finite() {
                class_floor
            } else {
                0.0
            },
            class_cost,
            shape,
        }
    }

    pub(super) fn for_word(&self, word: &str) -> WordRank<'_> {
        WordRank {
            ranker: self,
            word: word.nfc().collect(),
        }
    }
}

/// The scoring of one word's rows.
pub(super) struct WordRank<'a> {
    ranker: &'a StemRanker,
    word: String,
}

impl WordRank<'_> {
    /// The score of the row of `stem` (NFC) in the class `class_id`, read with `morphemes` morphemes.
    pub(super) fn row_score(&self, stem: &str, class_id: &str, morphemes: usize) -> f64 {
        let r = self.ranker;
        let class = r
            .class_cost
            .get(class_id)
            .copied()
            .expect("every wildcard class is a class of the catalog");
        let whole = if stem == self.word {
            StemWeights::FIXED.whole_word
        } else {
            0.0
        };
        r.morpheme * morphemes as f64
            + StemWeights::FIXED.class * class
            + r.shape_weight * r.shape.cost(stem)
            + whole
    }
}

impl SettleRank for WordRank<'_> {
    fn score(&self, stem: &str, realization_id: &str, morphemes: usize) -> f64 {
        let class_id = realization_id
            .rsplit_once(':')
            .map_or(realization_id, |(_, class)| class);
        let stem: String = stem.nfc().collect();
        self.row_score(&stem, class_id, morphemes)
    }

    /// The order pairs are tried in under a cap: fewest morphemes, then the class with most entries, then how root-like the stem looks, by the model's cost for the whole stem (half weight) and per character (eight times), so a stem of any length can come first; a stem that is the whole word is favoured. The weights are in `StemWeights`; tuned on the tune half of held-out roots (#1395).
    fn order(&self, stem: &str, realization_id: &str, floor: usize) -> f64 {
        let w = &StemWeights::FIXED;
        let r = self.ranker;
        let class_id = realization_id
            .rsplit_once(':')
            .map_or(realization_id, |(_, class)| class);
        let class = r
            .class_cost
            .get(class_id)
            .copied()
            .expect("every wildcard class is a class of the catalog");
        let stem: String = stem.nfc().collect();
        let cost = r.shape.cost(&stem);
        let per_char = cost / stem.chars().count().max(1) as f64;
        let whole = if stem == self.word {
            w.order_whole_word
        } else {
            0.0
        };
        r.morpheme * floor as f64
            + w.class * class
            + r.shape_weight * (w.order_shape * cost + w.order_per_char * per_char)
            + whole
    }

    /// Every term at its least; only a one-morpheme word can be a stem by itself.
    fn order_bound(&self, floor: usize) -> f64 {
        let w = &StemWeights::FIXED;
        let r = self.ranker;
        let min = r.shape.min_symbol_cost();
        r.morpheme * floor as f64
            + w.class * r.class_floor
            + r.shape_weight * (w.order_shape * 2.0 * min + w.order_per_char * min)
            + if floor <= 1 { w.order_whole_word } else { 0.0 }
    }

    /// Every term at its least: the readings still to come have at least `floor` morphemes, the largest class, a stem of one character, and the whole-word credit.
    fn lower_bound(&self, floor: usize) -> f64 {
        let r = self.ranker;
        r.morpheme * floor as f64
            + StemWeights::FIXED.class * r.class_floor
            + r.shape_weight * 2.0 * r.shape.min_symbol_cost()
            + StemWeights::FIXED.whole_word.min(0.0)
    }
}
