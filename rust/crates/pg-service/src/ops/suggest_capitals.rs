//! A suggestion keeps the typed word's capitals (#1825): applied to a finished group, so the search, the order and the counts are those of the word as searched.

use std::collections::HashSet;

use pg_analyzer::rewrite::{is_title_case, uppercase_for_locale};
use unicode_normalization::UnicodeNormalization;

use super::{SuggestGroup, SuggestStatus};
use crate::bounds::Bounds;
use crate::verdict::{casing_locale, never_offered};

/// What the typed word asks of its suggestions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Capitals {
    Title,
    All,
}

fn capitals_of(word: &str) -> Option<Capitals> {
    let capitals = word.chars().filter(|c| c.is_uppercase()).count();
    if capitals >= 2 && !word.chars().any(char::is_lowercase) {
        Some(Capitals::All)
    } else {
        is_title_case(word).then_some(Capitals::Title)
    }
}

/// `word` with the capitals asked for, by the casing of `locale`.
fn capitalise(word: &str, capitals: Capitals, locale: Option<&str>) -> String {
    let raised: String = match capitals {
        Capitals::All => uppercase_for_locale(word, locale),
        Capitals::Title => {
            let mut chars = word.chars();
            let first = chars.next().map(String::from).unwrap_or_default();
            uppercase_for_locale(&first, locale) + chars.as_str()
        }
    };
    raised.nfc().collect()
}

/// Gives the suggestions of `group` the capitals of the `typed` word. One with capitals of its own keeps them; a form a person rejected is dropped, and of two that become one the first stays.
pub(super) fn apply(group: &mut SuggestGroup, typed: &str, bounds: &Bounds) {
    let Some(capitals) = capitals_of(typed) else {
        return;
    };
    let language = group.language.as_deref();
    let locale = casing_locale(bounds.text_policy(), language);
    let typed: String = typed.nfc().collect();
    let mut seen = HashSet::new();
    group.suggestions.retain_mut(|suggestion| {
        if !suggestion.word.chars().any(char::is_uppercase) {
            let raised = capitalise(&suggestion.word, capitals, locale);
            if raised != suggestion.word {
                if raised == typed || never_offered(bounds, language, &raised) {
                    return false;
                }
                suggestion.word = raised;
            }
        }
        seen.insert(suggestion.word.clone())
    });
    if group.status == SuggestStatus::Suggestions && group.suggestions.is_empty() {
        group.status = SuggestStatus::None;
    }
}
