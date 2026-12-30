//! Deterministic PRNG and typo perturbation generators for `speller-bench` suggest suites.

use std::collections::{BTreeMap, BTreeSet};

use pg_service::cost_table::CostTableWire;
use unicode_normalization::char::is_combining_mark;
use unicode_normalization::UnicodeNormalization;

/// Fixed-seed SplitMix64 PRNG keeping generated typo streams identical across platforms.
#[derive(Debug, Clone)]
pub(crate) struct Rng {
    state: u64,
}

impl Rng {
    pub(crate) fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    pub(crate) fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    pub(crate) fn gen_range(&mut self, upper: usize) -> usize {
        debug_assert!(upper > 0);
        (self.next_u64() % (upper as u64)) as usize
    }
}

/// Stable suggest suite keys emitted in `pangloss.spellerBench/1` JSON.
pub(crate) const TIER_KEYS: [&str; 5] = ["tier0", "d1_kbd", "d1_rand", "d2", "rare_inflected_d1"];

/// Whether `ch` is a combining mark in the 10 South Asian Indic scripts (vowel signs and viramas).
pub(crate) fn is_indic_mark(ch: char) -> bool {
    if !is_combining_mark(ch) {
        return false;
    }
    let cp = ch as u32;
    matches!(
        cp,
        0x0900..=0x097F
            | 0x0980..=0x09FF
            | 0x0A00..=0x0A7F
            | 0x0A80..=0x0AFF
            | 0x0B00..=0x0B7F
            | 0x0B80..=0x0BFF
            | 0x0C00..=0x0C7F
            | 0x0C80..=0x0CFF
            | 0x0D00..=0x0D7F
            | 0x0D80..=0x0DFF
    )
}

/// Builds a deterministic single-char adjacency map from a `CostTableWire`, falling back to QWERTY.
pub(crate) fn keyboard_adjacency(table: Option<&CostTableWire>) -> BTreeMap<char, Vec<char>> {
    let mut adj: BTreeMap<char, BTreeSet<char>> = BTreeMap::new();
    if let Some(table) = table {
        let default_sub = table.default_costs.sub.unwrap_or(1.0);
        for (intended, typed_map) in &table.sub {
            let mut intended_chars = intended.chars();
            let (Some(a), None) = (intended_chars.next(), intended_chars.next()) else {
                continue;
            };
            for (typed, cost) in typed_map {
                if *cost >= default_sub {
                    continue;
                }
                let mut typed_chars = typed.chars();
                let (Some(b), None) = (typed_chars.next(), typed_chars.next()) else {
                    continue;
                };
                if a != b && !b.is_whitespace() {
                    adj.entry(a).or_default().insert(b);
                }
            }
        }
    }
    if adj.is_empty() {
        for &(ch, neighbors) in QWERTY_NEIGHBORS {
            let entry = adj.entry(ch).or_default();
            for n in neighbors.chars() {
                entry.insert(n);
            }
        }
    }
    adj.into_iter()
        .map(|(k, v)| (k, v.into_iter().collect()))
        .collect()
}

const QWERTY_NEIGHBORS: &[(char, &str)] = &[
    ('a', "qwsz"),
    ('b', "vghn"),
    ('c', "xdfv"),
    ('d', "serfcx"),
    ('e', "wsdr"),
    ('f', "drtgvc"),
    ('g', "ftyhbv"),
    ('h', "gyujnb"),
    ('i', "ujko"),
    ('j', "huikmn"),
    ('k', "jiolm"),
    ('l', "kop"),
    ('m', "njk"),
    ('n', "bhjm"),
    ('o', "iklp"),
    ('p', "ol"),
    ('q', "wa"),
    ('r', "edft"),
    ('s', "awedxz"),
    ('t', "rfgy"),
    ('u', "yhji"),
    ('v', "cfgb"),
    ('w', "qase"),
    ('x', "zsdc"),
    ('y', "tghu"),
    ('z', "asx"),
];

/// Collects the deterministic sorted alphabet of non-whitespace scalar values seen in the corpus.
pub(crate) fn corpus_alphabet(words: &[(String, u64)]) -> Vec<char> {
    let mut set = BTreeSet::new();
    for (word, _) in words {
        for ch in word.chars() {
            if !ch.is_whitespace() {
                set.insert(ch);
            }
        }
    }
    set.into_iter().collect()
}

/// Generates a tier-0 perturbation (non-Indic diacritic strip, apostrophe fold, or case toggle).
pub(crate) fn perturb_tier0(word: &str, rng: &mut Rng) -> Option<String> {
    let mut candidates: Vec<String> = Vec::new();
    let stripped: String = word
        .nfd()
        .filter(|ch| !is_combining_mark(*ch) || is_indic_mark(*ch))
        .nfc()
        .collect();
    if stripped != word && !stripped.is_empty() {
        candidates.push(stripped);
    }
    if word.contains('\'') {
        candidates.push(word.replace('\'', "\u{2019}"));
    } else if word.contains('\u{2019}') {
        candidates.push(word.replace('\u{2019}', "'"));
    }
    let lowered: String = word.to_lowercase().nfc().collect();
    if lowered != word && !lowered.is_empty() {
        candidates.push(lowered);
    } else {
        let mut chars = word.chars();
        if let Some(first) = chars.next() {
            let titled: String = first
                .to_uppercase()
                .chain(chars)
                .collect::<String>()
                .nfc()
                .collect();
            if titled != word {
                candidates.push(titled);
            }
        }
        let upper: String = word.to_uppercase().nfc().collect();
        if upper != word && !candidates.contains(&upper) {
            candidates.push(upper);
        }
    }
    if candidates.is_empty() {
        return None;
    }
    let pick = candidates.swap_remove(rng.gen_range(candidates.len()));
    (pick != word && !pick.is_empty() && pick.chars().count() <= 64).then_some(pick)
}

/// Generates a single keyboard-adjacent substitution preserving uppercase when the original was uppercase.
pub(crate) fn perturb_d1_kbd(
    word: &str,
    adj: &BTreeMap<char, Vec<char>>,
    rng: &mut Rng,
) -> Option<String> {
    let chars: Vec<char> = word.nfc().collect();
    let eligible: Vec<usize> = chars
        .iter()
        .enumerate()
        .filter_map(|(i, ch)| {
            let lower = ch.to_lowercase().next()?;
            adj.contains_key(&lower).then_some(i)
        })
        .collect();
    if eligible.is_empty() {
        return None;
    }
    let idx = eligible[rng.gen_range(eligible.len())];
    let orig = chars[idx];
    let lower = orig.to_lowercase().next()?;
    let neighbors = adj.get(&lower)?;
    let replacement = neighbors[rng.gen_range(neighbors.len())];
    let replacement = if orig.is_uppercase() {
        replacement.to_uppercase().next().unwrap_or(replacement)
    } else {
        replacement
    };
    let mut out = chars;
    out[idx] = replacement;
    let mutated: String = out.into_iter().collect::<String>().nfc().collect();
    (mutated != word && !mutated.is_empty() && mutated.chars().count() <= 64).then_some(mutated)
}

/// Generates a single random insert, delete, substitute, or adjacent transposition.
pub(crate) fn perturb_d1_rand(word: &str, alphabet: &[char], rng: &mut Rng) -> Option<String> {
    if alphabet.is_empty() {
        return None;
    }
    let chars: Vec<char> = word.nfc().collect();
    if chars.is_empty() {
        return None;
    }
    let mut ops: Vec<u8> = vec![1, 2];
    if chars.len() > 2 {
        ops.push(0);
    }
    if chars.len() >= 2 && chars.windows(2).any(|w| w[0] != w[1]) {
        ops.push(3);
    }
    for _ in 0..8 {
        let op = ops[rng.gen_range(ops.len())];
        let mut out = chars.clone();
        match op {
            // Delete.
            0 => {
                let idx = rng.gen_range(out.len());
                out.remove(idx);
            }
            // Insert.
            1 => {
                let idx = rng.gen_range(out.len() + 1);
                let ch = alphabet[rng.gen_range(alphabet.len())];
                out.insert(idx, ch);
            }
            // Substitute.
            2 => {
                let idx = rng.gen_range(out.len());
                let ch = alphabet[rng.gen_range(alphabet.len())];
                if ch == out[idx] {
                    continue;
                }
                out[idx] = ch;
            }
            // Adjacent transpose.
            _ => {
                let pairs: Vec<usize> = (0..out.len() - 1)
                    .filter(|&i| out[i] != out[i + 1])
                    .collect();
                if pairs.is_empty() {
                    continue;
                }
                let idx = pairs[rng.gen_range(pairs.len())];
                out.swap(idx, idx + 1);
            }
        }
        let mutated: String = out.into_iter().collect::<String>().nfc().collect();
        if mutated != word && !mutated.is_empty() && mutated.chars().count() <= 64 {
            return Some(mutated);
        }
    }
    None
}

/// Generates a two-edit perturbation by applying two single-edit mutations.
pub(crate) fn perturb_d2(word: &str, alphabet: &[char], rng: &mut Rng) -> Option<String> {
    for _ in 0..8 {
        let mid = perturb_d1_rand(word, alphabet, rng)?;
        if let Some(final_word) = perturb_d1_rand(&mid, alphabet, rng) {
            if final_word != word && !final_word.is_empty() && final_word.chars().count() <= 64 {
                return Some(final_word);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn indic_marks_are_not_stripped_as_zero_cost_diacritics() {
        // Tamil vowel sign U+0BBF and virama U+0BCD stay intact; Latin combining acute strips.
        let tamil = "\u{0B95}\u{0BB2}\u{0BCD}\u{0BBF}";
        assert!(is_indic_mark('\u{0BCD}'));
        assert!(is_indic_mark('\u{0BBF}'));
        assert!(!is_indic_mark('\u{0301}'));
        let stripped: String = tamil
            .nfd()
            .filter(|ch| !is_combining_mark(*ch) || is_indic_mark(*ch))
            .nfc()
            .collect();
        assert_eq!(stripped, tamil);
    }

    #[test]
    fn same_seed_produces_identical_perturbations() {
        let words = vec![("kat".to_string(), 12), ("tata".to_string(), 7)];
        let alphabet = corpus_alphabet(&words);
        let adj = keyboard_adjacency(None);
        let mut r1 = Rng::new(42);
        let mut r2 = Rng::new(42);
        for (word, _) in &words {
            assert_eq!(perturb_tier0(word, &mut r1), perturb_tier0(word, &mut r2));
            assert_eq!(
                perturb_d1_kbd(word, &adj, &mut r1),
                perturb_d1_kbd(word, &adj, &mut r2)
            );
            assert_eq!(
                perturb_d1_rand(word, &alphabet, &mut r1),
                perturb_d1_rand(word, &alphabet, &mut r2)
            );
            assert_eq!(
                perturb_d2(word, &alphabet, &mut r1),
                perturb_d2(word, &alphabet, &mut r2)
            );
        }
    }
}
