//! Bounded per-document token recency window and IDF/OOV gate for immediate-context ranking (#2209 S2).

use std::collections::VecDeque;

use unicode_normalization::UnicodeNormalization;

use super::live::{DocumentCounts, Documents};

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

/// Normalizes a surface token to NFC lowercase for case-insensitive recency matching.
fn normalize_token(word: &str) -> String {
    let nfc: String = word.nfc().collect();
    nfc.to_lowercase().nfc().collect()
}

/// Bounded FIFO ring buffer of the most recent surface tokens in one document.
#[derive(Debug, Clone)]
pub struct RecentWindow {
    capacity: usize,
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
        Self {
            capacity: capacity.min(MAX_WINDOW_CAPACITY),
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

    /// Appends one surface token, evicting the oldest entry when full.
    pub fn push_word(&mut self, word: &str) {
        let _ = self.push_word_within_budget(word, usize::MAX);
    }

    /// Appends one surface token while keeping `self.bytes() <= max_bytes`; returns `false` if skipped.
    pub fn push_word_within_budget(&mut self, word: &str, max_bytes: usize) -> bool {
        if self.capacity == 0 {
            return false;
        }
        let norm = normalize_token(word);
        if norm.is_empty() {
            return false;
        }
        let pos = self.cursor;
        self.cursor = self.cursor.wrapping_add(1);
        let cost = entry_bytes(&norm);
        if cost > max_bytes {
            return false;
        }
        while self.entries.len() >= self.capacity
            || self.tracked_bytes.saturating_add(cost) > max_bytes
        {
            if !self.pop_oldest() {
                return false;
            }
        }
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
        for token in tokens {
            let _ = self.push_word_within_budget(token, max_bytes);
        }
    }

    /// Removes all buffered occurrences matching `word`, keeping remaining token positions intact.
    pub fn remove_word(&mut self, word: &str) {
        if self.entries.is_empty() {
            return;
        }
        let norm = normalize_token(word);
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
        if kept == 0 {
            self.entries.shrink_to_fit();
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
        let norm = normalize_token(word);
        if norm.is_empty() {
            return 0.0;
        }
        let last_pos = self.cursor.wrapping_sub(1);
        let cap = self.capacity as f64;
        let decay = std::f64::consts::LN_2 / half_life_tokens;
        let mut score = 0.0;
        for entry in &self.entries {
            if entry.word.as_ref() != norm {
                continue;
            }
            let distance = last_pos.wrapping_sub(entry.pos) as f64;
            if distance >= cap {
                continue;
            }
            score += (-distance * decay).exp();
            if score >= 1.0 {
                return 1.0;
            }
        }
        score.clamp(0.0, 1.0)
    }

    fn pop_oldest(&mut self) -> bool {
        let Some(old) = self.entries.pop_front() else {
            return false;
        };
        self.tracked_bytes = self.tracked_bytes.saturating_sub(entry_bytes(&old.word));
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
    if !cfg.min_ic_nats.is_finite() || !cfg.full_ic_nats.is_finite() || span <= 0.0 {
        return 0.0;
    }
    let ic = -p.ln();
    ((ic - cfg.min_ic_nats) / span).clamp(0.0, 1.0)
}

/// Convenience wrapper computing [`idf_gate`] from corpus `(trng_count, trng_total)`.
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
    /// Exponentially decayed recency score for `word` in `doc_id` using [`DEFAULT_HALF_LIFE_TOKENS`].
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

    /// Appends ordered surface tokens into `doc.recency` within the session's remaining byte budget.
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
        doc.recency
            .push_tokens_within_budget(words.iter().map(String::as_str), budget);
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
    fn recency_normalizes_nfc_and_respects_budget_and_remove() {
        let mut win = RecentWindow::new(1000);
        assert_eq!(win.capacity(), MAX_WINDOW_CAPACITY);

        win.push_word("cafe\u{0301}");
        assert_eq!(
            win.raw_recency("caf\u{00E9}", DEFAULT_HALF_LIFE_TOKENS),
            1.0
        );
        let bytes_one = win.bytes();
        assert!(bytes_one > 0);

        // Tight budget evicts the older entry so tracked bytes stay bounded.
        assert!(win.push_word_within_budget("other", bytes_one + 1));
        assert!(win.bytes() <= bytes_one + 1);
        assert_eq!(win.len(), 1);
        assert_eq!(
            win.raw_recency("caf\u{00E9}", DEFAULT_HALF_LIFE_TOKENS),
            0.0
        );
        assert_eq!(win.raw_recency("other", DEFAULT_HALF_LIFE_TOKENS), 1.0);

        // Impossible budget skips pushing without panicking or overflowing.
        assert!(!win.push_word_within_budget("blocked", 4));
        assert_eq!(win.len(), 1);

        // Removing the word drops its bytes to 0.
        win.remove_word("OTHER");
        assert!(win.is_empty());
        assert_eq!(win.bytes(), 0);
    }

    #[test]
    fn recency_rejects_invalid_half_life_and_empty_tokens() {
        let mut win = RecentWindow::new(16);
        assert!(!win.push_word_within_budget("", usize::MAX));
        win.push_word("alpha");
        assert_eq!(win.raw_recency("alpha", 0.0), 0.0);
        assert_eq!(win.raw_recency("alpha", -4.0), 0.0);
        assert_eq!(win.raw_recency("alpha", f64::NAN), 0.0);
        assert_eq!(win.raw_recency("alpha", f64::INFINITY), 0.0);
        assert_eq!(win.raw_recency("", DEFAULT_HALF_LIFE_TOKENS), 0.0);
    }

    #[test]
    fn idf_gate_suppresses_function_words_passes_rare_oov_and_fails_closed() {
        let cfg = IdfGateConfig::default();
        // Frequent function word (`p = 0.05`, `-ln(p) ~= 3.0 < 4.5`) gets zero lift.
        assert_eq!(idf_gated_recency(1.0, Some(0.05), false, cfg), 0.0);
        // Mid-frequency word (`p = 0.001`, `-ln(p) ~= 6.91`) gets smooth partial lift.
        let mid = idf_gate(Some(0.001), false, cfg);
        assert!(mid > 0.4 && mid < 0.7, "mid={mid}");
        // Rare word (`p = 1e-4`, `-ln(p) ~= 9.21 >= 9.0`) gets full 1.0 gate.
        assert_eq!(idf_gate(Some(1e-4), false, cfg), 1.0);
        // OOV / added words always pass with gate = 1.0.
        assert_eq!(idf_gate(Some(0.25), true, cfg), 1.0);
        assert_eq!(idf_gate(None, false, cfg), 1.0);
        assert_eq!(idf_gate_from_counts(0, 10_000, false, cfg), 1.0);
        assert_eq!(idf_gate_from_counts(500, 10_000, false, cfg), 0.0);
        assert_eq!(idf_gate_from_counts(0, 0, true, cfg), 1.0);
        // Fail-closed on zero total, NaN, Inf, negative, or >= 1.0 probability.
        assert_eq!(idf_gate_from_counts(0, 0, false, cfg), 0.0);
        assert_eq!(idf_gate(Some(f64::NAN), false, cfg), 0.0);
        assert_eq!(idf_gate(Some(f64::INFINITY), false, cfg), 0.0);
        assert_eq!(idf_gate(Some(-0.01), false, cfg), 0.0);
        assert_eq!(idf_gate(Some(1.0), false, cfg), 0.0);
        assert_eq!(idf_gated_recency(f64::NAN, None, true, cfg), 0.0);
        assert_eq!(idf_gated_recency(-0.5, None, true, cfg), 0.0);
        // Inverted/degenerate config fails closed.
        let bad = IdfGateConfig {
            min_ic_nats: 9.0,
            full_ic_nats: 4.5,
        };
        assert_eq!(idf_gate(Some(1e-4), false, bad), 0.0);
    }

    #[test]
    fn documents_track_and_bound_recency_bytes_without_changing_counts() {
        use super::super::live::DocumentStatsLimits;
        use crate::Session;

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
</SegmentDefinitions></CharacterDefinitionTable>
<Strata><Stratum characterDefinitionTable="t"><Name>S</Name><LexicalEntries>
<LexicalEntry id="r1" partOfSpeech="n"><Allomorphs><Allomorph id="a1"><PhoneticShape>keli</PhoneticShape></Allomorph></Allomorphs><Gloss>keli</Gloss></LexicalEntry>
<LexicalEntry id="r2" partOfSpeech="n"><Allomorphs><Allomorph id="a2"><PhoneticShape>bolu</PhoneticShape></Allomorph></Allomorphs><Gloss>bolu</Gloss></LexicalEntry>
</LexicalEntries></Stratum></Strata></Language></HermitCrabInput>"#;
        let session = Session::open_hc_xml(xml, pg_parse::EngineConfig::cli()).expect("open");
        let mut docs = Documents::new(DocumentStatsLimits::default());
        let cov = docs
            .replace_text("d1", &session, "keli bolu")
            .expect("replace");
        assert_eq!(cov.tokens, 2);
        let d1_bytes_with_recency = docs.bytes();
        let recency_bytes = docs.get("d1").unwrap().recency.bytes();
        assert!(recency_bytes > 0);
        assert!(d1_bytes_with_recency >= recency_bytes);
        assert!((docs.recent_word_score("d1", "bolu") - 1.0).abs() < 1e-12);
        assert!(docs.recent_word_score("d1", "keli") < 1.0);
        assert!(docs.recent_word_score("d1", "keli") > 0.9);
        assert_eq!(docs.recent_word_score("missing", "keli"), 0.0);

        // Second document with a more recent "keli" drives max_recent_word_score to 1.0.
        docs.replace_text("d2", &session, "bolu keli")
            .expect("replace d2");
        assert!((docs.max_recent_word_score("keli") - 1.0).abs() < 1e-12);
        assert!((docs.max_recent_word_score("bolu") - 1.0).abs() < 1e-12);

        // Deleting the sole occurrence removes it from the recency window too.
        docs.apply_word_deltas("d1", &session, &["keli"], &[])
            .expect("delete keli");
        assert_eq!(docs.recent_word_score("d1", "keli"), 0.0);
        assert_eq!(docs.get("d1").unwrap().occurrences("keli"), 0);
        assert!(docs.bytes() < d1_bytes_with_recency + docs.get("d2").unwrap().bytes());

        // Tight byte budget keeps docs.bytes() <= max_bytes even with many repeated tokens.
        let limits = DocumentStatsLimits::new(d1_bytes_with_recency, 2);
        let mut tight = Documents::new(limits);
        tight
            .replace_text("d1", &session, "keli bolu keli bolu keli bolu")
            .expect("tight replace");
        assert!(tight.bytes() <= limits.max_bytes);
    }
}
