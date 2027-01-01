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

/// Stable suggest suite keys emitted in `pangloss.spellerBench/1` JSON (legacy five first for RNG stability).
pub(crate) const TIER_KEYS: [&str; 8] = [
    "tier0",
    "d1_kbd",
    "d1_rand",
    "d2",
    "rare_inflected_d1",
    "tier0_diacritic",
    "tier0_case",
    "d1_kbd_alpha",
];

/// Whether `ch` is a combining mark in the 10 South Asian Indic scripts (vowel signs and viramas).
pub(crate) fn is_indic_mark(ch: char) -> bool {
    if !is_combining_mark(ch) {
        return false;
    }
    let cp = ch as u32;
    matches!(cp, 0x0900..=0x0DFF)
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

fn strip_non_indic_diacritics(word: &str) -> String {
    word.nfd()
        .filter(|ch| !is_combining_mark(*ch) || is_indic_mark(*ch))
        .nfc()
        .collect()
}

fn case_variants(word: &str) -> Vec<String> {
    let mut candidates = Vec::new();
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
    candidates
}

/// Generates a tier-0 perturbation (non-Indic diacritic strip, apostrophe fold, or case toggle).
pub(crate) fn perturb_tier0(word: &str, rng: &mut Rng) -> Option<String> {
    let mut candidates: Vec<String> = Vec::new();
    let stripped = strip_non_indic_diacritics(word);
    if stripped != word && !stripped.is_empty() {
        candidates.push(stripped);
    }
    if word.contains('\'') {
        candidates.push(word.replace('\'', "\u{2019}"));
    } else if word.contains('\u{2019}') {
        candidates.push(word.replace('\u{2019}', "'"));
    }
    candidates.extend(case_variants(word));
    if candidates.is_empty() {
        return None;
    }
    let pick = candidates.swap_remove(rng.gen_range(candidates.len()));
    (pick != word && !pick.is_empty() && pick.chars().count() <= 64).then_some(pick)
}

/// Generates a diacritic-only tier-0 perturbation, returning `None` when no non-Indic marks are stripped.
pub(crate) fn perturb_tier0_diacritic(word: &str) -> Option<String> {
    let stripped = strip_non_indic_diacritics(word);
    (stripped != word && !stripped.is_empty() && stripped.chars().count() <= 64).then_some(stripped)
}

/// Generates a case-folding-only tier-0 perturbation distinct from `word`.
pub(crate) fn perturb_tier0_case(word: &str, rng: &mut Rng) -> Option<String> {
    let mut candidates = case_variants(word);
    if candidates.is_empty() {
        return None;
    }
    let pick = candidates.swap_remove(rng.gen_range(candidates.len()));
    (pick != word && !pick.is_empty() && pick.chars().count() <= 64).then_some(pick)
}

fn perturb_d1_kbd_inner(
    word: &str,
    adj: &BTreeMap<char, Vec<char>>,
    rng: &mut Rng,
    alpha_only: bool,
) -> Option<String> {
    let chars: Vec<char> = word.nfc().collect();
    let eligible: Vec<usize> = chars
        .iter()
        .enumerate()
        .filter_map(|(i, ch)| {
            if alpha_only && !ch.is_alphabetic() {
                return None;
            }
            let lower = ch.to_lowercase().next()?;
            let neighbors = adj.get(&lower)?;
            let has_neighbor = if alpha_only {
                neighbors.iter().any(|n| n.is_alphabetic())
            } else {
                !neighbors.is_empty()
            };
            has_neighbor.then_some(i)
        })
        .collect();
    if eligible.is_empty() {
        return None;
    }
    let idx = eligible[rng.gen_range(eligible.len())];
    let orig = chars[idx];
    let lower = orig.to_lowercase().next()?;
    let neighbors = adj.get(&lower)?;
    let replacement = if alpha_only {
        let alpha_neighbors: Vec<char> = neighbors
            .iter()
            .copied()
            .filter(|n| n.is_alphabetic())
            .collect();
        alpha_neighbors[rng.gen_range(alpha_neighbors.len())]
    } else {
        neighbors[rng.gen_range(neighbors.len())]
    };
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

/// Generates a single keyboard-adjacent substitution preserving uppercase when the original was uppercase.
pub(crate) fn perturb_d1_kbd(
    word: &str,
    adj: &BTreeMap<char, Vec<char>>,
    rng: &mut Rng,
) -> Option<String> {
    perturb_d1_kbd_inner(word, adj, rng, false)
}

/// Generates a single keyboard-adjacent substitution restricted strictly to alphabetic characters and neighbors.
pub(crate) fn perturb_d1_kbd_alpha(
    word: &str,
    adj: &BTreeMap<char, Vec<char>>,
    rng: &mut Rng,
) -> Option<String> {
    perturb_d1_kbd_inner(word, adj, rng, true)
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
            assert_eq!(
                perturb_tier0_case(word, &mut r1),
                perturb_tier0_case(word, &mut r2)
            );
            assert_eq!(
                perturb_d1_kbd_alpha(word, &adj, &mut r1),
                perturb_d1_kbd_alpha(word, &adj, &mut r2)
            );
        }
    }

    #[test]
    fn perturb_tier0_diacritic_strips_only_non_indic_marks_without_case_fallback() {
        // Non-Indic diacritics strip cleanly.
        assert_eq!(
            perturb_tier0_diacritic("caf\u{00E9}"),
            Some("cafe".to_string())
        );
        assert_eq!(
            perturb_tier0_diacritic("\u{00DC}ber"),
            Some("Uber".to_string())
        );
        assert_eq!(
            perturb_tier0_diacritic("\u{0161}u\u{010D}a"),
            Some("suca".to_string())
        );
        // Plain ASCII / uncased / apostrophe-only / Indic-only return None (never fall back to case).
        assert_eq!(perturb_tier0_diacritic("kat"), None);
        assert_eq!(perturb_tier0_diacritic("Kat"), None);
        assert_eq!(perturb_tier0_diacritic("don't"), None);
        let tamil = "\u{0B95}\u{0BB2}\u{0BCD}\u{0BBF}";
        assert_eq!(perturb_tier0_diacritic(tamil), None);
        assert_eq!(perturb_tier0_diacritic("\u{0301}"), None);
    }

    #[test]
    fn perturb_tier0_case_only_changes_case_and_skips_uncased() {
        let mut rng = Rng::new(7);
        for _ in 0..20 {
            let out = perturb_tier0_case("caf\u{00E9}", &mut rng).expect("case variant");
            assert_ne!(out, "caf\u{00E9}");
            // Must preserve diacritic and fold to the same lowercase form.
            assert_eq!(out.to_lowercase(), "caf\u{00E9}");
            assert!(out == "Caf\u{00E9}" || out == "CAF\u{00C9}");
        }
        assert_eq!(perturb_tier0_case("Kat", &mut rng), Some("kat".to_string()));
        assert_eq!(perturb_tier0_case("123", &mut rng), None);
        assert_eq!(perturb_tier0_case("\u{0B95}\u{0BB2}", &mut rng), None);
    }

    #[test]
    fn perturb_d1_kbd_alpha_emits_only_alphabetic_substitutions() {
        let adj = BTreeMap::from([
            ('a', vec!['1', ';', '<', 's']),
            ('l', vec![';', 'k']),
            ('w', vec!['3', '4']),
        ]);
        let mut rng = Rng::new(99);
        for _ in 0..50 {
            let out = perturb_d1_kbd_alpha("Ala", &adj, &mut rng).expect("alpha neighbor");
            assert_ne!(out, "Ala");
            assert!(
                out.chars().all(char::is_alphabetic),
                "expected strictly alphabetic output, got `{out}`"
            );
            assert!(
                out == "Sla" || out == "Aka" || out == "Als",
                "unexpected output `{out}`"
            );
        }
        // Only non-alpha neighbors available -> None.
        assert_eq!(perturb_d1_kbd_alpha("w", &adj, &mut rng), None);
        // Non-alpha key in word skipped even if it appears in adj.
        let adj_punct = BTreeMap::from([('3', vec!['e', 'w'])]);
        assert_eq!(perturb_d1_kbd_alpha("3", &adj_punct, &mut rng), None);
    }
}
