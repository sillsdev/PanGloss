//! The words a person vouches for as suggestions: their accepted list and the FieldWorks `correct` marks. A bounded scan of those words, with no grammar call, so the screen cannot drop one. Rank and cap: serve-protocol.md, "Op `wordLists`".

use unicode_normalization::char::is_combining_mark;
use unicode_normalization::UnicodeNormalization;

use super::suggest::{Suggestion, SuggestionKind};
use super::suggest_dictionary::classify;
use crate::bounds::Bounds;
use crate::candidates;
use crate::ranking::{CandidateOrigin, CandidateScorer, SignalStore, SuggestFeatures};
use crate::verdict::casing_locale;
use crate::Source;

/// The most words one scan looks at (about 0.5 microseconds each, so about 10 ms); only a word within `max_edits` of the request's length counts. The words are taken in a fixed order, the accepted list then the FieldWorks marks, each sorted, so the same request gives the same answer on any machine. A longer list is cut and the answer says `word_list_scan_cut`.
pub(super) const SCAN_WORDS: usize = 20_000;

/// The limit code a cut scan notes.
pub(super) const SCAN_CUT: &str = "word_list_scan_cut";

/// Where a kind sorts: the wire order of an answer.
fn rank(kind: SuggestionKind) -> u8 {
    match kind {
        SuggestionKind::Script => 0,
        SuggestionKind::Case => 1,
        SuggestionKind::Diacritic => 2,
        SuggestionKind::Edit => 3,
    }
}

/// Where a vouched word sorts: kind, then edits. Cost is left out: a list word has no cost table, and the person's own word goes before a grammar word of equal (kind, edits) whatever the grammar priced it.
fn key(s: &Suggestion) -> (u8, u8) {
    (rank(s.kind), s.edits)
}

/// The base letters (plus Indic vowel signs/viramas) of a word in lowercase NFD, into `out`: what `edits` counts over.
fn base_into(out: &mut Vec<char>, word: &str, casing: Option<&str>) {
    let base = |c: &char| !is_combining_mark(*c) || crate::script::is_indic_mark(*c);
    out.clear();
    match casing {
        Some(_) => out.extend(candidates::lower_nfd(word, casing).chars().filter(base)),
        None => out.extend(word.nfd().flat_map(char::to_lowercase).filter(base)),
    }
}

/// Whether the optimal-string-alignment distance of `a` and `b` is at most `cap`; leaves as soon as every cell of a row is over it. `rows` is scratch space the caller reuses.
fn within(a: &[char], b: &[char], cap: usize, rows: &mut [Vec<usize>; 3]) -> bool {
    if a.len().abs_diff(b.len()) > cap {
        return false;
    }
    let [prev2, prev, cur] = rows;
    prev.clear();
    prev.extend(0..=b.len());
    prev2.clear();
    for i in 1..=a.len() {
        cur.clear();
        cur.push(i);
        for j in 1..=b.len() {
            let same = usize::from(a[i - 1] != b[j - 1]);
            let mut best = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + same);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                best = best.min(prev2[j - 2] + 1);
            }
            cur.push(best);
        }
        if cur.iter().all(|d| *d > cap) {
            return false;
        }
        std::mem::swap(prev2, prev);
        std::mem::swap(prev, cur);
    }
    prev[b.len()] <= cap
}

/// The vouched words within `max_edits` of NFD `word`, best first: by (kind, edits, word). A word vouched for by both a FieldWorks mark and the list says `fieldworks`. The scan stops at the request's cancel and after `SCAN_WORDS` words; the `bool` says it was cut.
pub(super) fn scan(
    bounds: &Bounds,
    language: Option<&str>,
    word: &str,
    max_edits: u64,
    scorer: &dyn CandidateScorer,
    signals: &SignalStore<'_>,
) -> (Vec<Suggestion>, bool) {
    scan_until(bounds, language, word, max_edits, scorer, signals, None)
}

/// [`scan`], also stopping if `deadline` has passed when polling.
pub(super) fn scan_until(
    bounds: &Bounds,
    language: Option<&str>,
    word: &str,
    max_edits: u64,
    scorer: &dyn CandidateScorer,
    signals: &SignalStore<'_>,
    deadline: Option<web_time::Instant>,
) -> (Vec<Suggestion>, bool) {
    let lists = signals.word_lists().unwrap_or_else(|| bounds.lists());
    let marks = signals.spelling_marks().unwrap_or_else(|| bounds.marks());
    let approved = marks.approved(language).map(|w| (w, Source::Fieldworks));
    let accepted = lists.accepted(language).map(|w| (w, Source::Wordlist));
    let nfc_word: String = word.nfc().collect();
    let casing = casing_locale(bounds.text_policy(), language);
    let mut theirs = Vec::new();
    let wanted: Vec<Vec<char>> = candidates::readings(word, casing)
        .iter()
        .map(|reading| {
            let mut letters = Vec::new();
            base_into(&mut letters, reading, casing);
            letters
        })
        .collect();
    let mut rows: [Vec<usize>; 3] = Default::default();
    let mut found: Vec<Suggestion> = Vec::new();
    let mut looked_at = 0;
    for (at, (form, source)) in accepted.chain(approved).enumerate() {
        if at % 256 == 0
            && (bounds.is_cancelled() || deadline.is_some_and(|dl| web_time::Instant::now() >= dl))
        {
            return (finish(found), true);
        }
        // Most of a long list is out of reach: decide that on reused buffers, before any allocation. A word outside the length window uses none of the budget.
        base_into(&mut theirs, form, casing);
        if theirs.len().abs_diff(wanted[0].len()) as u64 > max_edits {
            continue;
        }
        if looked_at >= SCAN_WORDS {
            return (finish(found), true);
        }
        looked_at += 1;
        let near = |letters: &Vec<char>| within(letters, &theirs, max_edits as usize, &mut rows);
        if form == word || !wanted.iter().any(near) {
            continue;
        }
        let candidate: String = form.nfc().collect();
        let (kind, edits) = classify(&nfc_word, &candidate, casing);
        if edits as u64 > max_edits || super::check::never_offered(bounds, language, form) {
            continue;
        }
        let edits = edits.min(usize::from(u8::MAX)) as u8;
        let score = scorer.score_suggest(
            &SuggestFeatures {
                word: &candidate,
                kind,
                edits,
                raw_edit_cost_units: 0,
                script_swapped: false,
                origin: CandidateOrigin::Vouched(source),
                readings: &[],
            },
            signals,
        );
        found.push(Suggestion {
            word: candidate,
            kind,
            edits,
            changes: Vec::new(),
            source: Some(source),
            cost_units: score.cost_units,
            base_cost_units: score.base_cost_units,
            penalty_units: score.penalty_units,
            search_index: 0,
            from_grammar: false,
        });
    }
    (finish(found), false)
}

/// Sorts by (kind, edits, word); a word in both sources keeps the FieldWorks one, which comes first.
fn finish(mut found: Vec<Suggestion>) -> Vec<Suggestion> {
    found.sort_by(|a, b| key(a).cmp(&key(b)).then_with(|| a.word.cmp(&b.word)));
    found.dedup_by(|later, earlier| later.word == earlier.word);
    found
}

/// Merges the vouched words into a search's `found`, which is already in order. A vouched word goes before a found one of equal (kind, edits): the person's own word is the likelier. The caller then orders the whole by score, which keeps that order whenever the weights give the vouched word the lower score. A found word the person also vouches for keeps its place and gains the `source`.
pub(super) fn merge(found: &mut Vec<Suggestion>, vouched: &[Suggestion]) {
    for word in vouched {
        if let Some(own) = found.iter_mut().find(|s| s.word == word.word) {
            own.source = word.source;
        }
    }
    let fresh: Vec<&Suggestion> = vouched
        .iter()
        .filter(|v| !found.iter().any(|s| s.word == v.word))
        .collect();
    let mut own = std::mem::take(found).into_iter().peekable();
    let mut merged = Vec::new();
    for word in fresh {
        while own.peek().is_some_and(|s| key(s) < key(word)) {
            merged.extend(own.next());
        }
        merged.push(word.clone());
    }
    merged.extend(own);
    *found = merged;
}

/// Puts the vouched words before a dictionary's own, which keep the pack's order: a pack's order is no rank to merge by. A pack word the person also vouches for moves up and gains the `source`. Keeps `max`; returns whether a word was cut.
pub(super) fn prepend(found: &mut Vec<Suggestion>, vouched: &[Suggestion], max: usize) -> bool {
    found.retain(|s| !vouched.iter().any(|v| v.word == s.word));
    found.splice(0..0, vouched.iter().cloned());
    let cut = found.len() > max;
    found.truncate(max);
    cut
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cost_table::UNIT;

    fn s(word: &str, kind: SuggestionKind, edits: u8, source: Option<Source>) -> Suggestion {
        let cost_units = u64::from(edits) * UNIT;
        Suggestion {
            word: word.to_string(),
            kind,
            edits,
            changes: Vec::new(),
            source,
            cost_units,
            base_cost_units: cost_units,
            penalty_units: 0,
            search_index: 0,
            from_grammar: source.is_none(),
        }
    }

    fn words(found: &[Suggestion]) -> Vec<&str> {
        found.iter().map(|x| x.word.as_str()).collect()
    }

    #[test]
    fn the_bounded_distance_agrees_with_the_classifier() {
        let words = [
            "milo",
            "Milo",
            "mil\u{f3}",
            "milu",
            "mlio",
            "mi",
            "m",
            "milooo",
            "kolo",
            "tanu",
            "tnau",
            "cafe\u{301}",
            "cafe",
            "CAFE",
            "",
        ];
        let mut rows: [Vec<usize>; 3] = Default::default();
        for a in words {
            for b in words {
                let (mut x, mut y) = (Vec::new(), Vec::new());
                base_into(&mut x, &a.nfd().collect::<String>(), None);
                base_into(&mut y, &b.nfd().collect::<String>(), None);
                for cap in 0..=2 {
                    let edits = if a.is_empty() || b.is_empty() {
                        None
                    } else {
                        Some(classify(a, b, None).1)
                    };
                    if let Some(edits) = edits {
                        assert_eq!(
                            within(&x, &y, cap, &mut rows),
                            edits <= cap,
                            "{a:?} {b:?} {cap}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn the_bounded_distance_agrees_with_the_classifier_on_every_short_word_over_two_letters() {
        let mut all = Vec::new();
        for len in 1..=4usize {
            for n in 0..2usize.pow(len as u32) {
                all.push(
                    (0..len)
                        .map(|i| if n >> i & 1 == 0 { 'a' } else { 'b' })
                        .collect::<String>(),
                );
            }
        }
        let mut rows: [Vec<usize>; 3] = Default::default();
        let (mut x, mut y) = (Vec::new(), Vec::new());
        for a in &all {
            for b in &all {
                base_into(&mut x, a, None);
                base_into(&mut y, b, None);
                let edits = classify(a, b, None).1;
                for cap in 0..=3 {
                    assert_eq!(
                        within(&x, &y, cap, &mut rows),
                        edits <= cap,
                        "{a} {b} {cap}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_vouched_word_ranks_by_kind_then_edits_and_wins_a_tie() {
        let list = Some(Source::Wordlist);
        let mut found = vec![
            s("g-case", SuggestionKind::Case, 0, None),
            s("g-edit1", SuggestionKind::Edit, 1, None),
            s("g-edit2", SuggestionKind::Edit, 2, None),
        ];
        let vouched = vec![
            s("l-dia", SuggestionKind::Diacritic, 0, list),
            s("l-edit1", SuggestionKind::Edit, 1, list),
            s("l-edit2", SuggestionKind::Edit, 2, list),
        ];
        merge(&mut found, &vouched);
        assert_eq!(
            words(&found),
            ["g-case", "l-dia", "l-edit1", "g-edit1", "l-edit2", "g-edit2"]
        );
    }

    #[test]
    fn a_vouched_word_goes_before_a_grammar_word_of_equal_kind_and_edits_whatever_the_grammar_priced_it(
    ) {
        let mut cheap = s("g-cheap", SuggestionKind::Edit, 1, None);
        cheap.cost_units = UNIT * 3 / 10;
        let mut dear = s("g-dear", SuggestionKind::Edit, 1, None);
        dear.cost_units = UNIT * 14 / 10;
        let mut found = vec![cheap, dear];
        let vouched = vec![s("l", SuggestionKind::Edit, 1, Some(Source::Wordlist))];
        merge(&mut found, &vouched);
        assert_eq!(words(&found), ["l", "g-cheap", "g-dear"]);
    }

    #[test]
    fn a_word_both_find_keeps_its_place_and_gains_the_source() {
        let mut found = vec![
            s("a", SuggestionKind::Edit, 1, None),
            s("b", SuggestionKind::Edit, 2, None),
        ];
        let vouched = vec![s("a", SuggestionKind::Edit, 1, Some(Source::Fieldworks))];
        merge(&mut found, &vouched);
        assert_eq!(words(&found), ["a", "b"]);
        assert_eq!(found[0].source, Some(Source::Fieldworks));
        let vouched = vec![s("z", SuggestionKind::Case, 0, Some(Source::Wordlist))];
        merge(&mut found, &vouched);
        assert_eq!(words(&found), ["z", "a", "b"]);
    }

    #[test]
    fn a_dictionary_keeps_its_order_after_the_vouched_words() {
        let mut found = vec![
            s("p1", SuggestionKind::Edit, 2, None),
            s("p2", SuggestionKind::Edit, 1, None),
        ];
        let vouched = vec![
            s("p2", SuggestionKind::Edit, 1, Some(Source::Wordlist)),
            s("q", SuggestionKind::Edit, 1, Some(Source::Wordlist)),
        ];
        assert!(!prepend(&mut found, &vouched, 3));
        assert_eq!(words(&found), ["p2", "q", "p1"]);
        assert_eq!(found[0].source, Some(Source::Wordlist));
    }

    #[test]
    fn indic_vowel_signs_and_pulli_count_as_edits_not_zero_cost_diacritics() {
        let mut rows: [Vec<usize>; 3] = Default::default();
        let (mut x, mut y) = (Vec::new(), Vec::new());
        // Synthetic Tamil: கல்ி vs கேல் (2 mark edits) vs கல்லி (1 consonant edit); Latin cafe vs café stays 0.
        let pairs = [
            (
                "\u{0b95}\u{0bb2}\u{0bcd}\u{0bbf}",
                "\u{0b95}\u{0bc7}\u{0bb2}\u{0bcd}",
                SuggestionKind::Edit,
                2,
            ),
            (
                "\u{0b95}\u{0bb2}\u{0bcd}\u{0bbf}",
                "\u{0b95}\u{0bb2}\u{0bcd}\u{0bb2}\u{0bbf}",
                SuggestionKind::Edit,
                1,
            ),
            (
                "\u{0b95}\u{0bb2}\u{0bbf}",
                "\u{0b95}\u{0bb2}\u{0bc0}",
                SuggestionKind::Edit,
                1,
            ),
            (
                "\u{0b95}\u{0bb2}\u{0bcd}\u{0bbf}",
                "\u{0b95}\u{0bb2}\u{0bbf}",
                SuggestionKind::Edit,
                1,
            ),
            ("cafe", "caf\u{e9}", SuggestionKind::Diacritic, 0),
        ];
        for (a, b, want_kind, want_edits) in pairs {
            assert_eq!(
                classify(a, b, None),
                (want_kind, want_edits),
                "{a:?} -> {b:?}"
            );
            base_into(&mut x, &a.nfd().collect::<String>(), None);
            base_into(&mut y, &b.nfd().collect::<String>(), None);
            for cap in 0..=2 {
                assert_eq!(
                    within(&x, &y, cap, &mut rows),
                    want_edits <= cap,
                    "{a:?} -> {b:?} cap={cap}"
                );
            }
        }
        // In merge/sort order, the 1-edit word outranks the 2-mark vowel-sign change.
        let list = Some(Source::Wordlist);
        let one = classify(
            "\u{0b95}\u{0bb2}\u{0bcd}\u{0bbf}",
            "\u{0b95}\u{0bb2}\u{0bcd}\u{0bb2}\u{0bbf}",
            None,
        );
        let two = classify(
            "\u{0b95}\u{0bb2}\u{0bcd}\u{0bbf}",
            "\u{0b95}\u{0bc7}\u{0bb2}\u{0bcd}",
            None,
        );
        let vouched = finish_for_test(vec![
            s("\u{0b95}\u{0bc7}\u{0bb2}\u{0bcd}", two.0, two.1 as u8, list),
            s(
                "\u{0b95}\u{0bb2}\u{0bcd}\u{0bb2}\u{0bbf}",
                one.0,
                one.1 as u8,
                list,
            ),
        ]);
        assert_eq!(
            words(&vouched),
            [
                "\u{0b95}\u{0bb2}\u{0bcd}\u{0bb2}\u{0bbf}",
                "\u{0b95}\u{0bc7}\u{0bb2}\u{0bcd}"
            ]
        );
    }

    fn finish_for_test(found: Vec<Suggestion>) -> Vec<Suggestion> {
        finish(found)
    }

    #[test]
    fn scan_keeps_precomposed_indic_vowel_sign_within_edit_1_of_nfd_vouched_word() {
        let nfd_accepted: String = "\u{0b95}\u{0bca}\u{0bb2}\u{0bcd}".nfd().collect();
        let nfc_accepted: String = "\u{0b95}\u{0bca}\u{0bb2}\u{0bcd}".nfc().collect();
        let doc = crate::word_lists::WordListsDocument {
            format: crate::word_lists::WORD_LISTS_FORMAT.to_string(),
            language: "ta".to_string(),
            accepted: vec![nfd_accepted],
            ignored: Vec::new(),
        };
        let lists = crate::HeldWordLists::default().with("ta", false, &doc);
        let cancel = crate::CancelToken::new();
        let bounds = Bounds::unbounded(&cancel).with_lists(lists);
        let scorer = crate::ranking::WeightedLinearScorer::default_static();
        let signals = SignalStore::empty().with_word_lists(Some(bounds.lists()));
        // Query in both NFD (the contract) and NFC (defense in depth for multi-piece U+0BCA).
        let nfd_query: String = "\u{0b95}\u{0bca}\u{0bb2}\u{0bbf}".nfd().collect();
        let nfc_query: String = "\u{0b95}\u{0bca}\u{0bb2}\u{0bbf}".nfc().collect();
        for query in [nfd_query.as_str(), nfc_query.as_str()] {
            let (found, cut) = scan(&bounds, Some("ta"), query, 1, scorer, &signals);
            assert!(!cut);
            assert_eq!(found.len(), 1, "query {query:?}: {found:?}");
            assert_eq!(found[0].word, nfc_accepted);
            assert_eq!(found[0].kind, SuggestionKind::Edit);
            assert_eq!(found[0].edits, 1);
        }
    }
}
