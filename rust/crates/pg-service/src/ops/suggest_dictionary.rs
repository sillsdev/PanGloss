//! `suggest` for a pack-backed language: the pack's own candidates, never the grammar generator (serve-protocol.md, "Dictionary languages").

use pg_analyzer::intake::CaseEval;
use pg_analyzer::DictionaryPack;
use unicode_normalization::UnicodeNormalization;

use std::collections::HashSet;

use web_time::{Duration, Instant};

use super::check::CasePolicy;
use super::suggest::{
    finished_status, SuggestGroup, SuggestRequest, SuggestStatus, Suggestion, SuggestionKind,
    DEFAULT_SUGGESTIONS, MAX_EDITS,
};
use super::suggest_words;
use crate::bounds::Bounds;
use crate::candidates;
use crate::cost_table::UNIT;
use crate::edit_metric::{base_letters, osa_distance};
use crate::envelope::{ErrorBody, ErrorCode};
use crate::ranking::{CandidateScorer, SignalStore};
use crate::verdict::{casing_locale, judge_dictionary_with_case_eval, judge_marked_with_case_eval};
use crate::{Source, StopReason};

/// What the pack's search came to, before the group is made.
pub(super) struct Found {
    pub(super) suggestions: Vec<Suggestion>,
    /// Candidates within the edit cap, before `maxSuggestions` truncates the list.
    pub(super) candidates_tried: u64,
    /// `maxSuggestions` was reached with candidates left.
    pub(super) more_after_full: bool,
}

/// A candidate's kind and edits: `case` or `diacritic` cost 0, anything else is an `edit` over base letters. Both are read with `casing`, and `word` as the nearest of its readings.
pub(super) fn classify(
    word: &str,
    candidate: &str,
    casing: Option<&str>,
) -> (SuggestionKind, usize) {
    let lower = candidates::lower_nfd(candidate, casing);
    let to = base_letters(&lower);
    candidates::readings(word, casing)
        .iter()
        .map(|reading| {
            let from = base_letters(reading);
            if from != to {
                (SuggestionKind::Edit, osa_distance(&from, &to))
            } else if *reading == lower {
                (SuggestionKind::Case, 0)
            } else {
                (SuggestionKind::Diacritic, 0)
            }
        })
        .min_by_key(|(kind, edits)| (*edits, *kind != SuggestionKind::Case))
        .expect("a word has a reading")
}

/// Whether `candidate` falls within `cap` base-letter edits of `word` using the dictionary classifier.
pub fn within_edit_cap(word: &str, candidate: &str, cap: u64, casing: Option<&str>) -> bool {
    let (_, edits) = classify(word, candidate, casing);
    edits as u64 <= cap
}

/// Word-break candidates (whitespace) after every single word, otherwise the pack's order (helix-editor/spellbook#21).
fn demote_word_breaks<T>(mut items: Vec<T>, text: impl Fn(&T) -> &str) -> Vec<T> {
    items.sort_by_key(|item| text(item).chars().any(char::is_whitespace));
    items
}

/// Ranks raw dictionary candidates within `cap`, removes rejected ones, then caps at `max`.
fn rank_and_filter(
    raw: impl IntoIterator<Item = String>,
    word: &str,
    cap: u64,
    max: usize,
    casing: Option<&str>,
    reject: impl Fn(&str) -> bool,
) -> Found {
    let mut seen = std::collections::HashSet::new();
    let mut kept: Vec<Suggestion> = Vec::new();
    for candidate in raw {
        let candidate: String = candidate.nfc().collect();
        if candidate == word || !seen.insert(candidate.clone()) {
            continue;
        }
        let (kind, edits) = classify(word, &candidate, casing);
        if edits as u64 > cap {
            continue;
        }
        let cost_units = match kind {
            SuggestionKind::Edit => u64::from(edits.min(u8::MAX as usize) as u8) * UNIT,
            _ => 0,
        };
        kept.push(Suggestion {
            word: candidate,
            kind,
            edits: edits.min(u8::MAX as usize) as u8,
            changes: Vec::new(),
            source: None,
            cost_units,
            base_cost_units: cost_units,
            penalty_units: 0,
            search_index: 0,
            from_grammar: false,
            from_override: false,
            log_prob: None,
            analyses: None,
            has_verdict: false,
        });
    }
    let tried = kept.len() as u64;
    let mut ranked = demote_word_breaks(kept, |s| s.word.as_str());
    ranked.retain(|s| !reject(&s.word));
    let more_after_full = ranked.len() > max;
    ranked.truncate(max);
    Found {
        suggestions: ranked,
        candidates_tried: tried,
        more_after_full,
    }
}

/// The pack's corrections for `word` (NFC), within `cap` edits, word breaks last, excluding `reject`, at most `max` of them, or `None` when the pack cannot take a word of that length.
pub(super) fn search(
    pack: &DictionaryPack,
    word: &str,
    cap: u64,
    max: usize,
    casing: Option<&str>,
    reject: impl Fn(&str) -> bool,
) -> Option<Found> {
    let raw = pack.suggest_words(word, super::suggest::MAX_WORD_CHARS)?;
    Some(rank_and_filter(raw, word, cap, max, casing, reject))
}

/// One dictionary language's answer: the pack's suggestions, filtered and ranked by `suggest_dictionary`.
pub(super) fn search_dictionary(
    pack: &pg_analyzer::DictionaryPack,
    request: &SuggestRequest,
    bounds: &Bounds,
    started: Instant,
    timeout: Duration,
    language: String,
    scorer: &dyn CandidateScorer,
) -> Result<SuggestGroup, ErrorBody> {
    let cap = request
        .max_edits
        .unwrap_or(MAX_EDITS)
        .min(pack.max_edit_distance() as u64);
    let max = request.max_suggestions.unwrap_or(DEFAULT_SUGGESTIONS) as usize;
    let word: String = request.word.nfc().collect();
    let group =
        |status, suggestions, stop_reason: Option<StopReason>, limits: Vec<String>, tried| {
            SuggestGroup {
                language: Some(language.clone()),
                source: Source::Dictionary,
                status,
                max_edits_applied: cap,
                suggestions,
                complete: stop_reason.is_none(),
                stop_reason,
                limits,
                candidates_tried: tried,
                verified: 0,
                screened_out: 0,
                candidates_made: 0,
                weights: scorer.weights_used(),
                counts_loaded: false,
                scoring_basis: Default::default(),
                screen: None,
            }
        };
    // A person's mark decides as `check` does: approved needs no fix, rejected gets fixes even if the pack accepts it.
    let nfd_word: String = request.word.nfd().collect();
    let casing = casing_locale(bounds.text_policy(), Some(&language));
    let case_eval = CaseEval {
        policy: CasePolicy::WrittenThenLower,
        title_case_only: false,
        locale: casing,
    };
    let decided = judge_marked_with_case_eval(
        bounds.marks(),
        bounds.lists(),
        Some(&language),
        &mut HashSet::new(),
        &nfd_word,
        case_eval,
    );
    let status = decided.as_ref().map_or_else(
        || judge_dictionary_with_case_eval(pack, &word, case_eval).status,
        |judged| judged.status,
    );
    if let Some(finished) = finished_status(status) {
        let mut done = group(finished, Vec::new(), None, Vec::new(), 0);
        if let Some(by) = decided.and_then(|judged| judged.by) {
            done.source = by;
        }
        return Ok(done);
    }
    // Spellbook's search cannot be interrupted: a stop is only honest before it starts.
    let stop = if bounds.is_cancelled() {
        Some(StopReason::Cancelled)
    } else if timeout.saturating_sub(started.elapsed()).is_zero() {
        Some(StopReason::Deadline)
    } else {
        None
    };
    if stop.is_some() {
        return Ok(group(SuggestStatus::None, Vec::new(), stop, Vec::new(), 0));
    }
    let Some(mut found) = search(pack, &word, cap, max, casing, |candidate| {
        super::check::never_offered(bounds, Some(&language), candidate)
    }) else {
        return Err(ErrorBody::new(
            ErrorCode::Internal,
            format!(
                "the dictionary for \"{language}\" refused a word that validation allowed ({} characters)",
                word.chars().count()
            ),
        ));
    };
    // Spellbook cannot be interrupted, so an overrun is reported after the fact with its candidates kept.
    let stop_reason = if started.elapsed() > timeout {
        Some(StopReason::Deadline)
    } else {
        found.more_after_full.then_some(StopReason::MaxSuggestions)
    };
    let signals = SignalStore::empty()
        .with_word_lists(Some(bounds.lists()))
        .with_spelling_marks(Some(bounds.marks()));
    let (vouched, scan_cut) =
        suggest_words::scan(bounds, Some(&language), &nfd_word, cap, scorer, &signals);
    let mut stop_reason = if suggest_words::prepend(&mut found.suggestions, &vouched, max) {
        stop_reason.or(Some(StopReason::MaxSuggestions))
    } else {
        stop_reason
    };
    if let Some(intended_nfd) = bounds
        .lists()
        .override_of(Some(&language), &nfd_word, casing)
    {
        let intended_nfc: String = intended_nfd.nfc().collect();
        if intended_nfc != word
            && !super::check::never_offered(bounds, Some(&language), intended_nfd)
        {
            let ov_decided = judge_marked_with_case_eval(
                bounds.marks(),
                bounds.lists(),
                Some(&language),
                &mut HashSet::new(),
                intended_nfd,
                case_eval,
            );
            let source = match ov_decided {
                Some(judged) if judged.status == crate::verdict::Status::Accepted => {
                    Some(judged.by.unwrap_or(Source::Wordlist))
                }
                Some(_) => None,
                None => (judge_dictionary_with_case_eval(pack, &intended_nfc, case_eval).status
                    == crate::verdict::Status::Accepted)
                    .then_some(Source::Wordlist),
            };
            if let Some(source) = source {
                let (kind, edits) = classify(&word, &intended_nfc, casing);
                let override_sugg = Suggestion {
                    word: intended_nfc.clone(),
                    kind,
                    edits: edits.min(usize::from(u8::MAX)) as u8,
                    changes: Vec::new(),
                    source: Some(source),
                    cost_units: 0,
                    base_cost_units: 0,
                    penalty_units: 0,
                    search_index: 0,
                    from_grammar: false,
                    from_override: true,
                    log_prob: None,
                    analyses: None,
                    has_verdict: false,
                };
                found.suggestions.retain(|s| s.word != intended_nfc);
                found.suggestions.insert(0, override_sugg);
                if found.suggestions.len() > max {
                    found.suggestions.truncate(max);
                    stop_reason = stop_reason.or(Some(StopReason::MaxSuggestions));
                }
            }
        }
    }
    let limits = if scan_cut {
        vec![suggest_words::SCAN_CUT.to_string()]
    } else {
        Vec::new()
    };
    let status = if found.suggestions.is_empty() {
        SuggestStatus::None
    } else {
        SuggestStatus::Suggestions
    };
    Ok(group(
        status,
        found.suggestions,
        stop_reason,
        limits,
        found.candidates_tried,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn word_breaks_rank_after_every_single_word_and_the_rest_keep_their_order() {
        let ranked =
            demote_word_breaks(vec!["a aabora", "abora", "ab ora", "aborda", "bora"], |s| s);
        assert_eq!(ranked, ["abora", "aborda", "bora", "a aabora", "ab ora"]);
    }

    #[test]
    fn classify_names_case_diacritic_and_edit() {
        assert_eq!(classify("paris", "Paris", None), (SuggestionKind::Case, 0));
        assert_eq!(
            classify("cafe", "caf\u{e9}", None),
            (SuggestionKind::Diacritic, 0)
        );
        assert_eq!(
            classify("cafe", "Caf\u{e9}", None),
            (SuggestionKind::Diacritic, 0)
        );
        assert_eq!(classify("teh", "the", None), (SuggestionKind::Edit, 1));
        assert_eq!(classify("cat", "cart", None), (SuggestionKind::Edit, 1));
        assert_eq!(classify("abc", "xyz", None), (SuggestionKind::Edit, 3));
        // A word break is an inserted space.
        assert_eq!(
            classify("aabora", "a abora", None),
            (SuggestionKind::Edit, 1)
        );
    }

    #[test]
    fn classify_scores_indic_vowel_signs_and_viramas_as_edits() {
        // Tamil: கல்ி vs கேல் (2 edits, NOT diacritic 0) and vs கல்லி (1 edit, outranks கேல்).
        let two = classify(
            "\u{0b95}\u{0bb2}\u{0bcd}\u{0bbf}",
            "\u{0b95}\u{0bc7}\u{0bb2}\u{0bcd}",
            None,
        );
        let one = classify(
            "\u{0b95}\u{0bb2}\u{0bcd}\u{0bbf}",
            "\u{0b95}\u{0bb2}\u{0bcd}\u{0bb2}\u{0bbf}",
            None,
        );
        assert_eq!(two, (SuggestionKind::Edit, 2));
        assert_eq!(one, (SuggestionKind::Edit, 1));
        assert!(one.1 < two.1);
        // Tamil pulli/virama drop and vowel-sign swap.
        assert_eq!(
            classify(
                "\u{0b95}\u{0bb2}\u{0bcd}\u{0bbf}",
                "\u{0b95}\u{0bb2}\u{0bbf}",
                None
            ),
            (SuggestionKind::Edit, 1)
        );
        assert_eq!(
            classify("\u{0b95}\u{0bb2}\u{0bbf}", "\u{0b95}\u{0bb2}\u{0bc0}", None),
            (SuggestionKind::Edit, 1)
        );
        // Other Indic scripts: Devanagari (1-char vowel sign) and Kannada (`\u{0cc7}` decomposes in NFD to `\u{0cc6}\u{0cd5}`).
        assert_eq!(
            classify("\u{0915}\u{093f}", "\u{0915}\u{0940}", None),
            (SuggestionKind::Edit, 1)
        );
        assert_eq!(
            classify("\u{0c95}\u{0cbf}", "\u{0c95}\u{0cc7}", None),
            (SuggestionKind::Edit, 2)
        );
        // Latin combining diacritic stays zero-cost diacritic.
        assert_eq!(
            classify("cafe", "caf\u{e9}", None),
            (SuggestionKind::Diacritic, 0)
        );
    }

    #[test]
    fn never_offered_entries_are_filtered_before_truncating_to_max() {
        let raw = vec![
            "cat".to_string(),
            "cot".to_string(),
            "cut".to_string(),
            "bet".to_string(),
        ];
        // Rejecting the top two entries still yields max (2) suggestions and no false truncation.
        let found = rank_and_filter(raw.clone(), "cet", 1, 2, None, |w| {
            matches!(w, "cat" | "cot")
        });
        let words: Vec<&str> = found.suggestions.iter().map(|s| s.word.as_str()).collect();
        assert_eq!(words, ["cut", "bet"]);
        assert_eq!(found.candidates_tried, 4);
        assert!(!found.more_after_full);

        // When more than max remain after rejection, more_after_full stays true.
        let found = rank_and_filter(raw, "cet", 1, 2, None, |w| w == "cat");
        let words: Vec<&str> = found.suggestions.iter().map(|s| s.word.as_str()).collect();
        assert_eq!(words, ["cot", "cut"]);
        assert_eq!(found.candidates_tried, 4);
        assert!(found.more_after_full);
    }
}
