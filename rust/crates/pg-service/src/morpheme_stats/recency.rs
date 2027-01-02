//! Bounded per-document token recency window and IDF/OOV gate for immediate-context ranking.

use std::collections::{BTreeMap, VecDeque};

use super::live::{DocumentCounts, Documents};
use crate::ranking::fold_nfc;

/// Default ring-buffer capacity in surface tokens.
pub const DEFAULT_WINDOW_CAPACITY: usize = 64;
/// Maximum configurable ring-buffer capacity in surface tokens.
pub const MAX_WINDOW_CAPACITY: usize = 256;
/// Default exponential decay half-life in surface tokens.
pub const DEFAULT_HALF_LIFE_TOKENS: f64 = 16.0;
/// Lower information-content threshold (`-ln(p)`) below which frequent function words receive zero lift.
pub const DEFAULT_MIN_IC_NATS: f64 = 4.5;
/// Upper information-content threshold (`-ln(p)`) at or above which the IDF gate saturates at `1.0`.
pub const DEFAULT_FULL_IC_NATS: f64 = 9.0;
/// Accounted heap overhead per buffered token slot (`VecDeque` element + `Box<str>` allocator header).
const SLOT_OVERHEAD: usize = std::mem::size_of::<RecentEntry>() + 16;

#[derive(Debug, Clone, PartialEq, Eq)]
struct RecentEntry {
    word: Box<str>,
    pos: u64,
}

fn entry_bytes(word: &str) -> usize {
    SLOT_OVERHEAD + word.len()
}

/// Bounded FIFO ring buffer of the most recent surface tokens in one document.
#[derive(Debug, Clone)]
pub struct RecentWindow {
    capacity: usize,
    turkish: bool,
    cursor: u64,
    entries: VecDeque<RecentEntry>,
    tracked_bytes: usize,
}

impl Default for RecentWindow {
    fn default() -> Self {
        Self::new(DEFAULT_WINDOW_CAPACITY)
    }
}

impl RecentWindow {
    /// Creates an empty recency window clamped to `MAX_WINDOW_CAPACITY`.
    pub fn new(capacity: usize) -> Self {
        Self::new_with_locale(capacity, false)
    }

    /// Creates an empty recency window using locale-aware NFC folding (`turkish`: `İ`/`I`).
    pub fn new_with_locale(capacity: usize, turkish: bool) -> Self {
        Self {
            capacity: capacity.min(MAX_WINDOW_CAPACITY),
            turkish,
            cursor: 0,
            entries: VecDeque::new(),
            tracked_bytes: 0,
        }
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Tracked upper-bound heap bytes held by this window.
    pub fn bytes(&self) -> usize {
        self.tracked_bytes
    }

    pub(super) fn fold(&self, word: &str) -> String {
        fold_nfc(word, self.turkish)
    }

    pub(super) fn set_turkish(&mut self, turkish: bool) {
        self.turkish = turkish;
    }

    /// Appends one surface token, evicting the oldest entry when full.
    pub fn push_word(&mut self, word: &str) {
        let _ = self.push_word_within_budget(word, usize::MAX);
    }

    /// Appends one surface token while keeping `self.bytes() <= max_bytes`; returns `false` without advancing `cursor` if it cannot fit.
    pub fn push_word_within_budget(&mut self, word: &str, max_bytes: usize) -> bool {
        if self.capacity == 0 {
            return false;
        }
        let norm = self.fold(word);
        if norm.is_empty() {
            return false;
        }
        let cost = entry_bytes(&norm);
        if cost > max_bytes {
            return false;
        }
        self.shrink_to_max_bytes(max_bytes.saturating_sub(cost));
        while self.entries.len() >= self.capacity {
            if !self.pop_oldest() {
                return false;
            }
        }
        if self.tracked_bytes.saturating_add(cost) > max_bytes {
            return false;
        }
        let pos = self.cursor;
        self.cursor = self.cursor.wrapping_add(1);
        self.tracked_bytes += cost;
        self.entries.push_back(RecentEntry {
            word: norm.into_boxed_str(),
            pos,
        });
        true
    }

    /// Appends an ordered sequence of surface tokens without exceeding capacity.
    pub fn push_tokens<'a>(&mut self, tokens: impl IntoIterator<Item = &'a str>) {
        self.push_tokens_within_budget(tokens, usize::MAX);
    }

    /// Appends an ordered sequence of surface tokens while keeping `self.bytes() <= max_bytes`.
    pub fn push_tokens_within_budget<'a>(
        &mut self,
        tokens: impl IntoIterator<Item = &'a str>,
        max_bytes: usize,
    ) {
        self.shrink_to_max_bytes(max_bytes);
        for token in tokens {
            let _ = self.push_word_within_budget(token, max_bytes);
        }
    }

    /// True when any buffered token matches an already-folded key.
    pub(super) fn contains_folded(&self, folded: &str) -> bool {
        self.entries
            .iter()
            .any(|entry| entry.word.as_ref() == folded)
    }

    /// Evicts oldest buffered tokens until at least `needed_bytes` have been freed (or empty); returns bytes freed.
    pub(super) fn evict_to_free(&mut self, needed_bytes: usize) -> usize {
        let mut freed = 0usize;
        while freed < needed_bytes {
            let Some(old) = self.entries.pop_front() else {
                break;
            };
            let b = entry_bytes(&old.word);
            self.tracked_bytes = self.tracked_bytes.saturating_sub(b);
            freed = freed.saturating_add(b);
        }
        self.maybe_shrink();
        freed
    }

    /// Evicts oldest buffered tokens until `self.bytes() <= max_bytes`; returns bytes freed.
    pub(super) fn shrink_to_max_bytes(&mut self, max_bytes: usize) -> usize {
        let excess = self.tracked_bytes.saturating_sub(max_bytes);
        if excess == 0 {
            return 0;
        }
        self.evict_to_free(excess)
    }

    /// Removes all buffered occurrences matching `word`, keeping remaining token positions intact.
    pub fn remove_word(&mut self, word: &str) {
        if self.entries.is_empty() {
            return;
        }
        let norm = self.fold(word);
        let mut kept = 0usize;
        let mut freed = 0usize;
        self.entries.retain(|entry| {
            if entry.word.as_ref() == norm {
                freed += entry_bytes(&entry.word);
                false
            } else {
                kept += 1;
                true
            }
        });
        self.tracked_bytes = self.tracked_bytes.saturating_sub(freed);
        if kept == 0 || freed > 0 {
            self.maybe_shrink();
        }
    }

    /// Drops all buffered entries and resets position cursor and accounted bytes.
    pub fn clear(&mut self) {
        self.entries.clear();
        self.entries.shrink_to_fit();
        self.cursor = 0;
        self.tracked_bytes = 0;
    }

    /// Exponentially decayed recency score in `[0.0, 1.0]`, capped at `1.0` across repeats.
    pub fn raw_recency(&self, word: &str, half_life_tokens: f64) -> f64 {
        if self.entries.is_empty() || !half_life_tokens.is_finite() || half_life_tokens <= 0.0 {
            return 0.0;
        }
        let decay = std::f64::consts::LN_2 / half_life_tokens;
        if !decay.is_finite() {
            return 0.0;
        }
        let norm = self.fold(word);
        if norm.is_empty() {
            return 0.0;
        }
        let last_pos = self.cursor.wrapping_sub(1);
        let cap = self.capacity as f64;
        let mut score = 0.0;
        for entry in &self.entries {
            if entry.word.as_ref() != norm {
                continue;
            }
            let distance_u64 = last_pos.wrapping_sub(entry.pos);
            if distance_u64 == 0 {
                return 1.0;
            }
            let distance = distance_u64 as f64;
            if distance >= cap {
                continue;
            }
            let term = (-distance * decay).exp();
            if term.is_finite() {
                score += term;
                if score >= 1.0 {
                    return 1.0;
                }
            }
        }
        if score.is_finite() {
            score.clamp(0.0, 1.0)
        } else {
            0.0
        }
    }

    fn maybe_shrink(&mut self) {
        if self.entries.is_empty() || self.entries.capacity() > self.entries.len().saturating_mul(2)
        {
            self.entries.shrink_to_fit();
        }
    }

    fn pop_oldest(&mut self) -> bool {
        let Some(old) = self.entries.pop_front() else {
            return false;
        };
        self.tracked_bytes = self.tracked_bytes.saturating_sub(entry_bytes(&old.word));
        self.maybe_shrink();
        true
    }
}

/// Configuration for the smooth information-content (`-ln(p)`) recency gate.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct IdfGateConfig {
    pub min_ic_nats: f64,
    pub full_ic_nats: f64,
}

impl Default for IdfGateConfig {
    fn default() -> Self {
        Self {
            min_ic_nats: DEFAULT_MIN_IC_NATS,
            full_ic_nats: DEFAULT_FULL_IC_NATS,
        }
    }
}

/// Smooth `[0.0, 1.0]` gate suppressing high-frequency function words while passing rare, OOV, or added words.
pub fn idf_gate(p_corpus: Option<f64>, is_oov_or_added: bool, cfg: IdfGateConfig) -> f64 {
    if is_oov_or_added {
        return 1.0;
    }
    let Some(p) = p_corpus else {
        return 1.0;
    };
    if !p.is_finite() || p < 0.0 {
        return 0.0;
    }
    if p == 0.0 {
        return 1.0;
    }
    if p >= 1.0 {
        return 0.0;
    }
    let span = cfg.full_ic_nats - cfg.min_ic_nats;
    if !cfg.min_ic_nats.is_finite()
        || !cfg.full_ic_nats.is_finite()
        || !span.is_finite()
        || span <= 0.0
    {
        return 0.0;
    }
    let ic = -p.ln();
    if !ic.is_finite() {
        return 0.0;
    }
    let ratio = (ic - cfg.min_ic_nats) / span;
    if ratio.is_finite() {
        ratio.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// Convenience wrapper computing `idf_gate` from corpus `(trng_count, trng_total)`.
pub fn idf_gate_from_counts(
    trng_count: u64,
    trng_total: u64,
    is_oov_or_added: bool,
    cfg: IdfGateConfig,
) -> f64 {
    if is_oov_or_added {
        return 1.0;
    }
    if trng_total == 0 {
        return 0.0;
    }
    if trng_count == 0 {
        return 1.0;
    }
    idf_gate(Some(trng_count as f64 / trng_total as f64), false, cfg)
}

/// Effective IDF-gated recency lift in `[0.0, 1.0]`.
pub fn idf_gated_recency(
    raw_recency: f64,
    p_corpus: Option<f64>,
    is_oov_or_added: bool,
    cfg: IdfGateConfig,
) -> f64 {
    if !raw_recency.is_finite() || raw_recency <= 0.0 {
        return 0.0;
    }
    raw_recency.clamp(0.0, 1.0) * idf_gate(p_corpus, is_oov_or_added, cfg)
}

impl Documents {
    /// Exponentially decayed recency score for `word` in `doc_id` using `DEFAULT_HALF_LIFE_TOKENS`.
    pub fn recent_word_score(&self, doc_id: &str, word: &str) -> f64 {
        self.docs.get(doc_id).map_or(0.0, |doc| {
            doc.recency.raw_recency(word, DEFAULT_HALF_LIFE_TOKENS)
        })
    }

    /// Maximum exponentially decayed recency score for `word` across all open documents.
    pub fn max_recent_word_score(&self, word: &str) -> f64 {
        self.docs
            .values()
            .map(|doc| doc.recency.raw_recency(word, DEFAULT_HALF_LIFE_TOKENS))
            .fold(0.0, f64::max)
    }

    /// True when `doc_id` is open and has at least one token in its recency window.
    pub(crate) fn has_recent_words(&self, doc_id: &str) -> bool {
        self.docs
            .get(doc_id)
            .is_some_and(|doc| !doc.recency.is_empty())
    }

    /// True when any open document has at least one token in its recency window.
    pub(crate) fn any_has_recent_words(&self) -> bool {
        self.docs.values().any(|doc| !doc.recency.is_empty())
    }

    /// Returns a cloned snapshot of `doc_id`'s recency window when non-empty.
    pub(crate) fn recency_snapshot(&self, doc_id: &str) -> Option<RecentWindow> {
        self.docs
            .get(doc_id)
            .filter(|doc| !doc.recency.is_empty())
            .map(|doc| doc.recency.clone())
    }

    /// Frees up to `needed_bytes` of best-effort recency buffers across open documents; returns bytes freed.
    pub(super) fn reclaim_recency_bytes(&mut self, needed_bytes: usize) -> usize {
        let mut freed = 0usize;
        for doc in self.docs.values_mut() {
            if freed >= needed_bytes {
                break;
            }
            freed = freed.saturating_add(doc.recency.evict_to_free(needed_bytes - freed));
        }
        self.bytes = self.bytes.saturating_sub(freed);
        freed
    }

    /// Reclaims recency bytes (`doc` first, then other open docs) only if `extra_bytes` can fit afterward.
    pub(super) fn reclaim_primary_headroom(
        &mut self,
        doc: &mut DocumentCounts,
        other_docs_bytes: &mut usize,
        extra_bytes: usize,
    ) -> bool {
        let current = other_docs_bytes
            .saturating_add(doc.bytes())
            .saturating_add(extra_bytes);
        if current <= self.limits.max_bytes {
            return true;
        }
        let excess = current - self.limits.max_bytes;
        let other_recency: usize = self.docs.values().map(|d| d.recency.bytes()).sum();
        if excess > doc.recency.bytes().saturating_add(other_recency) {
            return false;
        }
        let freed_own = doc.recency.evict_to_free(excess);
        if freed_own < excess {
            let freed_other = self.reclaim_recency_bytes(excess - freed_own);
            *other_docs_bytes = other_docs_bytes.saturating_sub(freed_other);
        }
        true
    }

    /// Appends ordered surface tokens into `doc.recency` within remaining byte budget, skipping words absent from `doc`.
    pub(super) fn record_recent_words(
        &self,
        doc: &mut DocumentCounts,
        other_docs_bytes: usize,
        words: &[String],
    ) {
        if words.is_empty() {
            return;
        }
        let doc_without_recency = doc.bytes().saturating_sub(doc.recency.bytes());
        let budget = self
            .limits
            .max_bytes
            .saturating_sub(other_docs_bytes.saturating_add(doc_without_recency));
        let retained: Vec<&str> = words
            .iter()
            .map(String::as_str)
            .filter(|w| doc.occurrences(w) > 0)
            .collect();
        doc.recency.push_tokens_within_budget(retained, budget);
    }

    /// Keeps only the most recent `net_added[word]` occurrences for words still retained in `doc`.
    pub(super) fn record_net_recent_words(
        &self,
        doc: &mut DocumentCounts,
        other_docs_bytes: usize,
        added_order: &[String],
        net_added: &BTreeMap<String, u32>,
    ) {
        if added_order.is_empty() || net_added.is_empty() {
            return;
        }
        let mut remaining = net_added.clone();
        let mut kept: Vec<String> = Vec::new();
        for word in added_order.iter().rev() {
            if doc.occurrences(word) == 0 {
                continue;
            }
            if let Some(count) = remaining.get_mut(word) {
                if *count > 0 {
                    *count -= 1;
                    kept.push(word.clone());
                }
            }
        }
        kept.reverse();
        self.record_recent_words(doc, other_docs_bytes, &kept);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recency_decays_monotonically_with_half_life_and_caps_repeats() {
        let mut win = RecentWindow::new(64);
        assert_eq!(win.raw_recency("target", DEFAULT_HALF_LIFE_TOKENS), 0.0);

        win.push_word("Target");
        let s0 = win.raw_recency("target", DEFAULT_HALF_LIFE_TOKENS);
        assert!((s0 - 1.0).abs() < 1e-12);

        for _ in 0..3 {
            win.push_word("filler");
        }
        let s3 = win.raw_recency("target", DEFAULT_HALF_LIFE_TOKENS);
        assert!((s3 - 0.5_f64.powf(3.0 / 16.0)).abs() < 1e-12);

        for _ in 0..2 {
            win.push_word("filler");
        }
        let s5 = win.raw_recency("target", DEFAULT_HALF_LIFE_TOKENS);
        for _ in 0..11 {
            win.push_word("filler");
        }
        let s16 = win.raw_recency("target", DEFAULT_HALF_LIFE_TOKENS);
        assert!((s16 - 0.5).abs() < 1e-12);
        assert!(s0 > s3 && s3 > s5 && s5 > s16 && s16 > 0.0);

        // Once 64 filler tokens push "target" out of the window, its score drops to 0.
        for _ in 0..48 {
            win.push_word("filler");
        }
        assert_eq!(win.len(), 64);
        assert_eq!(win.raw_recency("target", DEFAULT_HALF_LIFE_TOKENS), 0.0);

        // Repeating a word many times never exceeds 1.0.
        let mut rep = RecentWindow::new(64);
        for _ in 0..20 {
            rep.push_word("kampala");
        }
        assert_eq!(rep.raw_recency("kampala", DEFAULT_HALF_LIFE_TOKENS), 1.0);
        assert_eq!(rep.raw_recency("KAMPALA", DEFAULT_HALF_LIFE_TOKENS), 1.0);
    }

    #[test]
    fn recency_normalizes_nfc_turkish_and_respects_budget_and_cursor() {
        let mut win = RecentWindow::new(1000);
        assert_eq!(win.capacity(), MAX_WINDOW_CAPACITY);

        win.push_word("cafe\u{0301}");
        assert_eq!(
            win.raw_recency("caf\u{00E9}", DEFAULT_HALF_LIFE_TOKENS),
            1.0
        );
        let bytes_one = win.bytes();
        assert!(bytes_one > 0);

        // Failed push leaves cursor unchanged so distances stay exact.
        let cursor_before = win.cursor;
        assert!(!win.push_word_within_budget("blocked", 4));
        assert_eq!(win.cursor, cursor_before);
        assert_eq!(win.len(), 1);

        // Tight budget evicts the older entry so tracked bytes stay bounded.
        assert!(win.push_word_within_budget("other", bytes_one + 1));
        assert!(win.bytes() <= bytes_one + 1);
        assert_eq!(win.len(), 1);
        assert_eq!(
            win.raw_recency("caf\u{00E9}", DEFAULT_HALF_LIFE_TOKENS),
            0.0
        );
        assert_eq!(win.raw_recency("other", DEFAULT_HALF_LIFE_TOKENS), 1.0);

        // Removing the word drops its bytes to 0.
        win.remove_word("OTHER");
        assert!(win.is_empty());
        assert_eq!(win.bytes(), 0);

        // Turkish folding maps İ -> i and I -> ı.
        let mut tr = RecentWindow::new_with_locale(16, true);
        tr.push_word("\u{0130}stanbul");
        tr.push_word("I\u{015F}\u{0131}k");
        assert_eq!(
            tr.raw_recency("i\u{0307}stanbul", DEFAULT_HALF_LIFE_TOKENS),
            0.0
        );
        assert!(tr.raw_recency("istanbul", DEFAULT_HALF_LIFE_TOKENS) > 0.9);
        assert_eq!(
            tr.raw_recency("\u{0131}\u{015F}\u{0131}k", DEFAULT_HALF_LIFE_TOKENS),
            1.0
        );
    }

    #[test]
    fn recency_and_idf_gate_handle_extreme_finite_floats() {
        let mut win = RecentWindow::new(16);
        assert!(!win.push_word_within_budget("", usize::MAX));
        win.push_word("alpha");
        win.push_word("beta");
        assert_eq!(win.raw_recency("alpha", 0.0), 0.0);
        assert_eq!(win.raw_recency("alpha", -4.0), 0.0);
        assert_eq!(win.raw_recency("alpha", f64::NAN), 0.0);
        assert_eq!(win.raw_recency("alpha", f64::INFINITY), 0.0);
        assert_eq!(win.raw_recency("alpha", f64::MIN_POSITIVE), 0.0);
        assert_eq!(win.raw_recency("beta", f64::MIN_POSITIVE), 1.0);
        assert_eq!(win.raw_recency("alpha", f64::MAX), 1.0);
        assert_eq!(win.raw_recency("", DEFAULT_HALF_LIFE_TOKENS), 0.0);

        let cfg = IdfGateConfig::default();
        assert_eq!(idf_gated_recency(1.0, Some(0.05), false, cfg), 0.0);
        let mid = idf_gate(Some(0.001), false, cfg);
        assert!(mid > 0.4 && mid < 0.7, "mid={mid}");
        assert_eq!(idf_gate(Some(1e-4), false, cfg), 1.0);
        assert_eq!(idf_gate(Some(0.25), true, cfg), 1.0);
        assert_eq!(idf_gate(None, false, cfg), 1.0);
        assert_eq!(idf_gate_from_counts(0, 10_000, false, cfg), 1.0);
        assert_eq!(idf_gate_from_counts(500, 10_000, false, cfg), 0.0);
        assert_eq!(idf_gate_from_counts(0, 0, true, cfg), 1.0);
        assert_eq!(idf_gate_from_counts(0, 0, false, cfg), 0.0);
        assert_eq!(idf_gate(Some(f64::NAN), false, cfg), 0.0);
        assert_eq!(idf_gate(Some(f64::INFINITY), false, cfg), 0.0);
        assert_eq!(idf_gate(Some(-0.01), false, cfg), 0.0);
        assert_eq!(idf_gate(Some(1.0), false, cfg), 0.0);
        assert_eq!(idf_gated_recency(f64::NAN, None, true, cfg), 0.0);
        assert_eq!(idf_gated_recency(-0.5, None, true, cfg), 0.0);
        let overflow_span = IdfGateConfig {
            min_ic_nats: -f64::MAX,
            full_ic_nats: f64::MAX,
        };
        assert_eq!(idf_gate(Some(1e-4), false, overflow_span), 0.0);
        let inverted = IdfGateConfig {
            min_ic_nats: 9.0,
            full_ic_nats: 4.5,
        };
        assert_eq!(idf_gate(Some(1e-4), false, inverted), 0.0);
    }

    fn test_session() -> crate::Session {
        let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput><Language><Name>Recency</Name>
<PartsOfSpeech><PartOfSpeech id="n"><Name>N</Name></PartOfSpeech></PartsOfSpeech>
<CharacterDefinitionTable id="t"><Name>T</Name><SegmentDefinitions>
<SegmentDefinition id="sk"><Representations><Representation>k</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="se"><Representations><Representation>e</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="sl"><Representations><Representation>l</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="si"><Representations><Representation>i</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="sb"><Representations><Representation>b</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="so"><Representations><Representation>o</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="su"><Representations><Representation>u</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="sm"><Representations><Representation>m</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="sa"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="sr"><Representations><Representation>r</Representation></Representations></SegmentDefinition>
</SegmentDefinitions></CharacterDefinitionTable>
<Strata><Stratum characterDefinitionTable="t"><Name>S</Name><LexicalEntries>
<LexicalEntry id="r1" partOfSpeech="n"><Allomorphs><Allomorph id="a1"><PhoneticShape>keli</PhoneticShape></Allomorph></Allomorphs><Gloss>keli</Gloss></LexicalEntry>
<LexicalEntry id="r2" partOfSpeech="n"><Allomorphs><Allomorph id="a2"><PhoneticShape>bolu</PhoneticShape></Allomorph></Allomorphs><Gloss>bolu</Gloss></LexicalEntry>
<LexicalEntry id="r3" partOfSpeech="n"><Allomorphs><Allomorph id="a3"><PhoneticShape>mara</PhoneticShape></Allomorph></Allomorphs><Gloss>mara</Gloss></LexicalEntry>
</LexicalEntries></Stratum></Strata></Language></HermitCrabInput>"#;
        crate::Session::open_hc_xml(xml, pg_parse::EngineConfig::cli()).expect("open")
    }

    #[test]
    fn documents_preserve_case_variants_net_edits_and_prioritize_primary_words() {
        use super::super::live::DocumentStatsLimits;
        use crate::Bounds;
        use crate::CancelToken;

        let session = test_session();
        let mut docs = Documents::new(DocumentStatsLimits::default());
        let cov = docs
            .replace_text("d1", &session, "Keli keli bolu")
            .expect("replace");
        assert_eq!(cov.tokens, 3);
        let d1_bytes_with_recency = docs.bytes();
        assert!(docs.get("d1").unwrap().recency.bytes() > 0);
        assert!((docs.recent_word_score("d1", "bolu") - 1.0).abs() < 1e-12);
        assert!(docs.recent_word_score("d1", "keli") > 0.9);
        assert_eq!(docs.recent_word_score("missing", "keli"), 0.0);

        // Removing "Keli" while "keli" remains must keep "keli" in recency.
        docs.apply_word_deltas("d1", &session, &["Keli"], &[])
            .expect("remove Keli");
        assert_eq!(docs.get("d1").unwrap().occurrences("Keli"), 0);
        assert_eq!(docs.get("d1").unwrap().occurrences("keli"), 1);
        assert!(docs.recent_word_score("d1", "keli") > 0.9);

        // Removing the final "keli" removes it from recency too.
        docs.apply_word_deltas("d1", &session, &["keli"], &[])
            .expect("remove keli");
        assert_eq!(docs.recent_word_score("d1", "keli"), 0.0);

        // Add-then-remove in one batch must leave no ghost token in recency.
        let cancel = CancelToken::new();
        let bounds = Bounds::unbounded(&cancel);
        docs.apply_text_edits_bounded(
            "d1",
            &session,
            &[
                super::super::live::TextEdit {
                    removed: "",
                    added: "mara",
                },
                super::super::live::TextEdit {
                    removed: "mara",
                    added: "",
                },
            ],
            usize::MAX,
            &bounds,
        )
        .expect("netted add-then-remove");
        assert_eq!(docs.get("d1").unwrap().occurrences("mara"), 0);
        assert_eq!(docs.recent_word_score("d1", "mara"), 0.0);

        // Second document with more recent "keli" drives max_recent_word_score to 1.0.
        docs.replace_text("d2", &session, "bolu keli")
            .expect("replace d2");
        assert!((docs.max_recent_word_score("keli") - 1.0).abs() < 1e-12);
        assert!(docs.bytes() <= DocumentStatsLimits::default().max_bytes);

        // Opening a doc under a tight cap reclaims recency from d1 instead of returning DocumentsFull.
        let tight_open_cap = d1_bytes_with_recency;
        let mut tight_docs = Documents::new(DocumentStatsLimits::new(tight_open_cap, 2));
        tight_docs
            .replace_text("d1", &session, "keli bolu")
            .expect("d1");
        let after_d1 = tight_docs.bytes();
        let d1_rec = tight_docs.get("d1").unwrap().recency.bytes();
        assert!(d1_rec > 0);
        let d1_primary = after_d1 - d1_rec;
        let mut open_limit = Documents::new(DocumentStatsLimits::new(d1_primary + 260, 2));
        open_limit
            .replace_text("d1", &session, "keli bolu keli bolu")
            .expect("d1 fill");
        assert!(open_limit.open("d2", &session).is_ok());
        assert!(open_limit.bytes() <= d1_primary + 260);

        // Tight pending->parsed step must reclaim recency rather than demoting Pending to Cap.
        let mut probe = Documents::default();
        let text = "keli bolu keli bolu keli bolu keli bolu";
        probe
            .replace_text_bounded("d1", &session, text, 0, &bounds)
            .expect("probe pending");
        let rec_before = probe.get("d1").unwrap().recency.bytes();
        assert!(
            rec_before > 120,
            "expected substantial recency buffer: {rec_before}"
        );
        probe.step("d1", &session, 2, &bounds).expect("probe step");
        let after_step_total = probe.bytes();
        let step_cap = after_step_total - 60;

        let mut step_docs = Documents::new(DocumentStatsLimits::new(step_cap, 2));
        let cov_p = step_docs
            .replace_text_bounded("d1", &session, text, 0, &bounds)
            .expect("pending");
        assert_eq!(cov_p.pending_types, 2);
        let rec_pre_step = step_docs.get("d1").unwrap().recency.bytes();
        let cov_s = step_docs
            .step("d1", &session, 2, &bounds)
            .expect("step reclaims recency");
        assert_eq!(cov_s.uncounted_types, 0);
        assert_eq!(step_docs.get("d1").unwrap().word_count(), 2);
        assert!(step_docs.get("d1").unwrap().recency.bytes() < rec_pre_step);
        assert!(step_docs.bytes() <= step_cap);
    }

    #[test]
    fn cross_doc_reclaim_saves_d2_and_infeasible_ops_keep_existing_recency() {
        use super::super::live::DocumentStatsLimits;
        use crate::{Bounds, CancelToken};

        let session = test_session();
        let cancel = CancelToken::new();
        let bounds = Bounds::unbounded(&cancel);

        // Build d1 with substantial recency and measure primary-only footprint of d1 + d2("mara").
        let mut probe = Documents::default();
        probe
            .replace_text(
                "d1",
                &session,
                "keli bolu keli bolu keli bolu keli bolu keli bolu",
            )
            .expect("probe d1");
        let d1_rec_full = probe.get("d1").unwrap().recency.bytes();
        let d1_primary = probe.bytes() - d1_rec_full;
        assert!(d1_rec_full > 160);
        probe
            .replace_text("d2", &session, "mara")
            .expect("probe d2");
        let total_with_rec = probe.bytes();

        // Strictly below total_with_rec, so d2 must reclaim d1's recency rather than hitting Cap.
        let cap = total_with_rec - 60;
        let mut docs = Documents::new(DocumentStatsLimits::new(cap, 4));
        docs.replace_text(
            "d1",
            &session,
            "keli bolu keli bolu keli bolu keli bolu keli bolu",
        )
        .expect("d1");
        let d1_rec_before = docs.get("d1").unwrap().recency.bytes();
        assert!(d1_rec_before > 0);
        let cov_d2 = docs
            .replace_text_bounded("d2", &session, "mara", usize::MAX, &bounds)
            .expect("d2 fits by reclaiming d1 recency");
        assert_eq!(cov_d2.uncounted_types, 0);
        assert_eq!(docs.get("d2").unwrap().occurrences("mara"), 1);
        assert!(docs.get("d1").unwrap().recency.bytes() < d1_rec_before);
        assert!(docs.bytes() <= cap);

        // An infeasible open or oversized word must NOT wipe existing recency.
        let mut guarded = Documents::new(DocumentStatsLimits::new(d1_primary + 200, 4));
        guarded
            .replace_text("d1", &session, "keli bolu")
            .expect("d1 guarded");
        let rec_intact = guarded.get("d1").unwrap().recency.bytes();
        assert!(rec_intact > 0);
        let err = guarded.open("d2_too_big_for_cap", &session);
        assert!(err.is_err());
        assert_eq!(guarded.get("d1").unwrap().recency.bytes(), rec_intact);

        let huge_word = "k".repeat(512);
        let cov_huge = guarded
            .apply_word_deltas("d1", &session, &[], &[&huge_word])
            .expect("oversized word goes uncounted");
        assert_eq!(cov_huge.uncounted_types, 1);
        assert_eq!(guarded.get("d1").unwrap().recency.bytes(), rec_intact);
    }
}
