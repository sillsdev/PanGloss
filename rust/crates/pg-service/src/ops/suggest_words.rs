//! The words a person vouches for as suggestions: their accepted list and the FieldWorks `correct` marks. A bounded scan of those words, with no grammar call, so the screen cannot drop one. Rank and cap: serve-protocol.md, "Op `wordLists`".

use std::time::{Duration, Instant};

use unicode_normalization::UnicodeNormalization;

use super::suggest::{Suggestion, SuggestionKind};
use super::suggest_dictionary::classify;
use crate::bounds::Bounds;
use crate::cost_table::UNIT;
use crate::Source;

/// The most time one scan may take; a longer list is cut and the answer says `word_list_scan_cut`.
const SCAN_BUDGET: Duration = Duration::from_millis(100);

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

/// The order key of a suggestion: kind, then edits, then cost.
fn key(s: &Suggestion) -> (u8, u8, u64) {
    (rank(s.kind), s.edits, s.cost_units)
}

/// The vouched words within `max_edits` of NFD `word`, best first: by (kind, edits, cost, word). A word vouched for by both a FieldWorks mark and the list says `fieldworks`. The scan stops at the request's cancel and at its own budget; the `bool` says it was cut.
pub(super) fn scan(
    bounds: &Bounds,
    language: Option<&str>,
    word: &str,
    max_edits: u64,
) -> (Vec<Suggestion>, bool) {
    let lists = bounds.lists();
    let marks = bounds.marks();
    let approved = marks.approved(language).map(|w| (w, Source::Fieldworks));
    let accepted = lists.accepted(language).map(|w| (w, Source::Wordlist));
    let nfc_word: String = word.nfc().collect();
    let started = Instant::now();
    let mut found: Vec<Suggestion> = Vec::new();
    for (at, (form, source)) in approved.chain(accepted).enumerate() {
        if at % 256 == 0 && (bounds.is_cancelled() || started.elapsed() > SCAN_BUDGET) {
            return (finish(found), true);
        }
        if form == word || super::check::never_offered(bounds, language, form) {
            continue;
        }
        let candidate: String = form.nfc().collect();
        let (kind, edits) = classify(&nfc_word, &candidate);
        if edits as u64 > max_edits {
            continue;
        }
        let edits = edits.min(usize::from(u8::MAX)) as u8;
        found.push(Suggestion {
            word: candidate,
            kind,
            edits,
            changes: Vec::new(),
            source: Some(source),
            cost_units: if kind == SuggestionKind::Edit {
                u64::from(edits) * UNIT
            } else {
                0
            },
        });
    }
    (finish(found), false)
}

/// Sorts by (kind, edits, cost, word); a word in both sources keeps the FieldWorks one, which comes first.
fn finish(mut found: Vec<Suggestion>) -> Vec<Suggestion> {
    found.sort_by(|a, b| key(a).cmp(&key(b)).then_with(|| a.word.cmp(&b.word)));
    found.dedup_by(|later, earlier| later.word == earlier.word);
    found
}

/// Merges the vouched words into a search's `found`, which is already in order. A vouched word goes before a found one of equal (kind, edits, cost): the person's own word is the likelier. A found word the person also vouches for keeps its place and gains the `source`. Keeps `max`; returns whether a word was cut.
pub(super) fn merge(found: &mut Vec<Suggestion>, vouched: &[Suggestion], max: usize) -> bool {
    for word in vouched {
        if let Some(own) = found.iter_mut().find(|s| s.word == word.word) {
            own.source = word.source;
            continue;
        }
        let at = found
            .iter()
            .position(|s| key(s) > key(word))
            .unwrap_or(found.len());
        found.insert(at, word.clone());
    }
    let cut = found.len() > max;
    found.truncate(max);
    cut
}

/// Puts the vouched words before a dictionary's own, which keep the pack's order: a pack's order is no rank to merge by. A pack word the person also vouches for moves up and gains the `source`. Keeps `max`; returns whether a word was cut.
pub(super) fn prepend(found: &mut Vec<Suggestion>, vouched: &[Suggestion], max: usize) -> bool {
    found.retain(|s| !vouched.iter().any(|v| v.word == s.word));
    found.splice(0..0, vouched.iter().cloned());
    let cut = found.len() > max;
    found.truncate(max);
    cut
}
