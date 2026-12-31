//! Cross-word root candidate grouping and class ranking for `stems` (#1749).

use std::collections::{BTreeMap, HashMap};

use pg_lexicon::SignatureId;
use serde::Serialize;
use unicode_normalization::UnicodeNormalization;

use super::stems::{MorphemeDisplayInfo, StemClass, StemParse, StemsAnswer};

/// One word explained by a grouped root candidate, with its corpus/workspace token count and parse.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct StemCandidateWord {
    /// The explained word in NFC.
    pub word: String,
    /// Token count from `wordCounts`, or `1` when the word was not listed.
    pub count: u64,
    /// First parse of this word that yielded the candidate's stem.
    pub parse: StemParse,
    /// Display info for each distinct non-root morpheme key in `parse.morphemes`, omitted when empty.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub morpheme_info: BTreeMap<String, MorphemeDisplayInfo>,
}

/// One grouped root candidate across all completed `results` words in a `stems` batch.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct StemCandidate {
    /// The grouping key: the NFC-normalized stem.
    pub stem: String,
    /// All distinct classes proposed for this stem across its explained words, ranked by `firsts` DESC, `words` DESC, `best` ASC, `id` ASC. Never empty.
    pub classes: Vec<StemClass>,
    /// Distinct explained words, sorted by `count` DESC, then `word` ASC.
    pub words: Vec<StemCandidateWord>,
    /// Number of distinct words explained (`words.len()`).
    pub word_count: usize,
    /// Saturating sum of `count` across `words`.
    pub tokens: u64,
}

/// Lookup helper for `wordCounts`, falling back across exact input spelling, NFC input, and NFC searched form.
pub(super) struct WordCountLookup<'a> {
    exact: Option<&'a BTreeMap<String, u64>>,
    nfc: HashMap<String, u64>,
}

pub(super) fn word_count_lookup(
    word_counts: Option<&BTreeMap<String, u64>>,
) -> WordCountLookup<'_> {
    let mut nfc = HashMap::new();
    if let Some(counts) = word_counts {
        for (word, &count) in counts {
            let key: String = word.nfc().collect();
            nfc.entry(key).or_insert(count);
        }
    }
    WordCountLookup {
        exact: word_counts,
        nfc,
    }
}

impl WordCountLookup<'_> {
    pub(super) fn get(&self, input_word: &str, answer_word: &str) -> u64 {
        if let Some(counts) = self.exact {
            if let Some(&count) = counts.get(input_word) {
                return count;
            }
            let input_nfc: String = input_word.nfc().collect();
            if let Some(&count) = self.nfc.get(&input_nfc) {
                return count;
            }
            if let Some(&count) = counts.get(answer_word) {
                return count;
            }
            if let Some(&count) = self.nfc.get(answer_word) {
                return count;
            }
        }
        1
    }
}

struct ClassTally {
    class: StemClass,
    firsts: usize,
    words: usize,
    best: usize,
}

/// Groups completed `results` words' choices by NFC-normalized stem and ranks classes, words, and candidates.
pub(super) fn group_candidates(
    entries: &[(&StemsAnswer, u64)],
    morpheme_info: &BTreeMap<String, MorphemeDisplayInfo>,
) -> Vec<StemCandidate> {
    let mut rows: HashMap<String, (StemCandidate, HashMap<SignatureId, ClassTally>)> =
        HashMap::new();

    for &(answer, count) in entries {
        for choice in &answer.choices {
            let key: String = choice.stem.nfc().collect();
            let (row, tally) = rows.entry(key.clone()).or_insert_with(|| {
                (
                    StemCandidate {
                        stem: key,
                        classes: Vec::new(),
                        words: Vec::new(),
                        word_count: 0,
                        tokens: 0,
                    },
                    HashMap::new(),
                )
            });
            // A word that proposes the same NFC stem more than once counts once, using its first proposal.
            if row.words.iter().any(|w| w.word == answer.word) {
                continue;
            }
            row.words.push(StemCandidateWord {
                word: answer.word.clone(),
                count,
                parse: choice.parse.clone(),
                morpheme_info: choice_morpheme_info(&choice.parse, morpheme_info),
            });
            row.word_count += 1;
            row.tokens = row.tokens.saturating_add(count);
            for (rank, cls) in choice.classes.iter().enumerate() {
                let entry = tally
                    .entry(cls.signature.id.clone())
                    .or_insert_with(|| ClassTally {
                        class: cls.clone(),
                        firsts: 0,
                        words: 0,
                        best: rank,
                    });
                entry.words += 1;
                entry.best = entry.best.min(rank);
                if rank == 0 {
                    entry.firsts += 1;
                }
            }
        }
    }

    let mut candidates: Vec<StemCandidate> = rows
        .into_values()
        .map(|(mut row, tally)| {
            row.words
                .sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.word.cmp(&b.word)));
            let mut classes: Vec<ClassTally> = tally.into_values().collect();
            classes.sort_by(|a, b| {
                b.firsts
                    .cmp(&a.firsts)
                    .then_with(|| b.words.cmp(&a.words))
                    .then_with(|| a.best.cmp(&b.best))
                    .then_with(|| a.class.signature.id.cmp(&b.class.signature.id))
            });
            row.classes = classes.into_iter().map(|t| t.class).collect();
            row
        })
        .collect();

    candidates.sort_by(|a, b| {
        b.word_count
            .cmp(&a.word_count)
            .then_with(|| b.tokens.cmp(&a.tokens))
            .then_with(|| a.stem.cmp(&b.stem))
    });
    candidates
}

fn choice_morpheme_info(
    parse: &StemParse,
    morpheme_info: &BTreeMap<String, MorphemeDisplayInfo>,
) -> BTreeMap<String, MorphemeDisplayInfo> {
    let mut out = BTreeMap::new();
    for (idx, key) in parse.morphemes.iter().enumerate() {
        if u32::try_from(idx).ok() == parse.root_index {
            continue;
        }
        if let Some(info) = morpheme_info.get(key) {
            out.entry(key.clone()).or_insert_with(|| info.clone());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use pg_lexicon::{ClassSignature, SignatureId};

    use super::*;
    use crate::ops::check::CaseForm;
    use crate::ops::stems::{StemChoice, StemsStatus};

    fn sig_id(n: u8) -> SignatureId {
        SignatureId::parse(&format!("sig_{:064x}", n)).unwrap()
    }

    fn stem_class(n: u8) -> StemClass {
        StemClass {
            signature: ClassSignature {
                id: sig_id(n),
                pos: None,
                features: Vec::new(),
                mpr: Vec::new(),
                canonical_encoding: format!("c{n}"),
                entry_count: 1,
            },
            proper_noun: None,
        }
    }

    fn choice(stem: &str, classes: Vec<u8>, morphemes: &[&str], root_index: u32) -> StemChoice {
        StemChoice {
            stem: stem.to_string(),
            classes: classes.into_iter().map(stem_class).collect(),
            parse: StemParse {
                morphemes: morphemes.iter().map(|s| (*s).to_string()).collect(),
                root_index: Some(root_index),
            },
            detail: None,
            suggested_glosses: None,
            likely_proper_noun: None,
        }
    }

    fn answer(word: &str, choices: Vec<StemChoice>) -> StemsAnswer {
        StemsAnswer {
            word: word.to_string(),
            form: CaseForm::Written,
            status: if choices.is_empty() {
                StemsStatus::None
            } else {
                StemsStatus::Choices
            },
            reason: None,
            choices,
            complete: true,
            stop_reason: None,
            limits: Vec::new(),
            classes_not_tried: None,
        }
    }

    #[test]
    fn groups_nfc_and_nfd_stems_into_one_candidate() {
        let a1 = answer(
            "e\u{0301}a",
            vec![choice("e\u{0301}", vec![1], &["e\u{0301}", "A"], 0)],
        );
        let a2 = answer(
            "\u{00e9}b",
            vec![choice("\u{00e9}", vec![1], &["\u{00e9}", "B"], 0)],
        );
        let mi = BTreeMap::new();
        let grouped = group_candidates(&[(&a1, 3), (&a2, 5)], &mi);
        assert_eq!(grouped.len(), 1);
        assert_eq!(grouped[0].stem, "\u{00e9}");
        assert_eq!(grouped[0].word_count, 2);
        assert_eq!(grouped[0].tokens, 8);
        assert_eq!(grouped[0].words[0].word, "\u{00e9}b");
        assert_eq!(grouped[0].words[1].word, "e\u{0301}a");
    }

    #[test]
    fn same_word_proposing_same_nfc_stem_twice_counts_once_with_first_parse() {
        let a = answer(
            "w1",
            vec![
                choice("e\u{0301}", vec![1], &["e\u{0301}", "FIRST"], 0),
                choice("\u{00e9}", vec![2], &["\u{00e9}", "SECOND"], 0),
            ],
        );
        let mi = BTreeMap::new();
        let grouped = group_candidates(&[(&a, 4)], &mi);
        assert_eq!(grouped.len(), 1);
        assert_eq!(grouped[0].word_count, 1);
        assert_eq!(grouped[0].tokens, 4);
        assert_eq!(
            grouped[0].words[0].parse.morphemes,
            vec!["e\u{0301}", "FIRST"]
        );
        assert_eq!(grouped[0].classes.len(), 1);
        assert_eq!(grouped[0].classes[0].signature.id, sig_id(1));
    }

    #[test]
    fn duplicate_words_in_results_deduplicate_by_word() {
        let a1 = answer("dup", vec![choice("s", vec![1], &["s", "A"], 0)]);
        let a2 = answer("dup", vec![choice("s", vec![2], &["s", "B"], 0)]);
        let grouped = group_candidates(&[(&a1, 7), (&a2, 7)], &BTreeMap::new());
        assert_eq!(grouped.len(), 1);
        assert_eq!(grouped[0].word_count, 1);
        assert_eq!(grouped[0].tokens, 7);
        assert_eq!(grouped[0].words[0].parse.morphemes, vec!["s", "A"]);
        assert_eq!(grouped[0].classes.len(), 1);
        assert_eq!(grouped[0].classes[0].signature.id, sig_id(1));
    }

    #[test]
    fn class_ranking_orders_by_firsts_desc_words_desc_best_asc_id_asc() {
        // Tallies: c3(1,2,0), c2(1,1,0), c1(0,2,1), c4(0,2,1), c6(0,1,3), c5(0,1,4).
        let w1 = answer("w1", vec![choice("s", vec![3, 1, 4, 6], &["s"], 0)]);
        let w2 = answer("w2", vec![choice("s", vec![2, 4, 1, 3, 5], &["s"], 0)]);
        let grouped = group_candidates(&[(&w1, 1), (&w2, 1)], &BTreeMap::new());
        let ids: Vec<_> = grouped[0]
            .classes
            .iter()
            .map(|c| c.signature.id.clone())
            .collect();
        assert_eq!(
            ids,
            vec![
                sig_id(3),
                sig_id(2),
                sig_id(1),
                sig_id(4),
                sig_id(6),
                sig_id(5),
            ]
        );
    }

    #[test]
    fn candidate_and_word_ranking_and_saturating_tokens() {
        let w_big = answer("big", vec![choice("z", vec![1], &["z"], 0)]);
        let w_a = answer("a", vec![choice("m", vec![1], &["m"], 0)]);
        let w_b = answer("b", vec![choice("m", vec![1], &["m"], 0)]);
        let w_c = answer("c", vec![choice("a", vec![1], &["a"], 0)]);
        let w_t = answer("t", vec![choice("aa", vec![1], &["aa"], 0)]);
        let w_d = answer("d", vec![choice("b", vec![1], &["b"], 0)]);
        let w_e = answer("e", vec![choice("b", vec![1], &["b"], 0)]);
        let grouped = group_candidates(
            &[
                (&w_big, u64::MAX),
                (&w_a, 3),
                (&w_b, 5),
                (&w_c, 10),
                (&w_t, 10),
                (&w_d, u64::MAX),
                (&w_e, 2),
            ],
            &BTreeMap::new(),
        );
        let stems: Vec<_> = grouped.iter().map(|c| c.stem.as_str()).collect();
        // wordCount DESC, tokens DESC, stem ASC: b(2, MAX), m(2, 8), z(1, MAX), a(1, 10), aa(1, 10)
        assert_eq!(stems, vec!["b", "m", "z", "a", "aa"]);
        assert_eq!(grouped[0].tokens, u64::MAX);
        // words sorted by count DESC then word ASC
        let m_words: Vec<_> = grouped[1].words.iter().map(|w| w.word.as_str()).collect();
        assert_eq!(m_words, vec!["b", "a"]);
    }

    #[test]
    fn words_tie_break_by_word_asc() {
        let w2 = answer("beta", vec![choice("s", vec![1], &["s"], 0)]);
        let w1 = answer("alpha", vec![choice("s", vec![1], &["s"], 0)]);
        let grouped = group_candidates(&[(&w2, 3), (&w1, 3)], &BTreeMap::new());
        let words: Vec<_> = grouped[0].words.iter().map(|w| w.word.as_str()).collect();
        assert_eq!(words, vec!["alpha", "beta"]);
    }

    #[test]
    fn morpheme_info_skips_root_index_and_copies_affix_info() {
        let a = answer(
            "kitabuni",
            vec![choice("kitabu", vec![1], &["kitabu", "LOC"], 0)],
        );
        let mut mi = BTreeMap::new();
        mi.insert(
            "LOC".to_string(),
            MorphemeDisplayInfo {
                form: "-ni".to_string(),
                gloss: Some("LOC".to_string()),
                kind: Some("suffix".to_string()),
            },
        );
        mi.insert(
            "kitabu".to_string(),
            MorphemeDisplayInfo {
                form: "should-skip".to_string(),
                gloss: None,
                kind: None,
            },
        );
        let grouped = group_candidates(&[(&a, 2)], &mi);
        assert_eq!(grouped[0].words[0].morpheme_info.len(), 1);
        assert_eq!(grouped[0].words[0].morpheme_info["LOC"].form, "-ni");
    }

    #[test]
    fn word_count_lookup_handles_exact_nfc_lowercase_zero_and_default() {
        let mut counts = BTreeMap::new();
        counts.insert("Dad".to_string(), 7);
        counts.insert("e\u{0301}x".to_string(), 9);
        counts.insert("zero".to_string(), 0);
        counts.insert("lower".to_string(), 4);
        let lookup = word_count_lookup(Some(&counts));
        assert_eq!(lookup.get("Dad", "dad"), 7);
        assert_eq!(lookup.get("\u{00e9}x", "\u{00e9}x"), 9);
        assert_eq!(lookup.get("zero", "zero"), 0);
        assert_eq!(lookup.get("LOWER", "lower"), 4);
        assert_eq!(lookup.get("missing", "missing"), 1);
    }

    #[test]
    fn empty_results_yield_empty_candidates() {
        let a = answer("zzz", vec![]);
        let grouped = group_candidates(&[(&a, 1)], &BTreeMap::new());
        assert!(grouped.is_empty());
    }
}
