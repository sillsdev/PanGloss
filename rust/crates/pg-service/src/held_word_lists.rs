//! The word lists a session holds: per language, the words a person accepted and the words they asked not to be flagged. A request reads one [`HeldWordLists`] snapshot, so a `wordLists` replacing a language never shows half of a list.

use std::collections::{BTreeSet, HashSet};
use std::sync::Arc;

use crate::word_lists::WordListsDocument;

/// What a list says about a word.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Listed {
    Accepted,
    Ignored,
}

#[derive(Debug)]
struct Lists {
    /// The language as the session writes it.
    language: String,
    /// The lists bind to the grammar, which checks no named language, so they answer whichever tag it is asked under.
    grammar: bool,
    sha256: String,
    /// Sorted, so a scan takes the words in the same order everywhere.
    accepted: BTreeSet<String>,
    ignored: HashSet<String>,
}

/// The lists of every language, an immutable value; the session swaps it whole.
#[derive(Debug, Clone, Default)]
pub struct HeldWordLists(Arc<Vec<Arc<Lists>>>);

impl HeldWordLists {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// `language:sha256` per held language, for a cache key: a changed list is a different key.
    pub fn identities(&self) -> Vec<String> {
        self.0
            .iter()
            .map(|l| format!("wordlist:{}:{}", l.language, l.sha256))
            .collect()
    }

    /// `(language, sha256)` per held language in canonical order, for `inputsStamp`.
    pub(crate) fn entries(&self) -> Vec<(&str, &str)> {
        self.0
            .iter()
            .map(|l| (l.language.as_str(), l.sha256.as_str()))
            .collect()
    }

    /// The hash of the document held for `language`, if any.
    pub fn sha256_of(&self, language: &str) -> Option<&str> {
        self.0
            .iter()
            .find(|l| l.language.eq_ignore_ascii_case(language))
            .map(|l| l.sha256.as_str())
    }

    /// These lists with `language`'s replaced by `document`; an empty document removes them. `language` is as the session writes it.
    pub(crate) fn with(&self, language: &str, grammar: bool, document: &WordListsDocument) -> Self {
        let mut kept: Vec<Arc<Lists>> = self
            .0
            .iter()
            .filter(|l| !l.language.eq_ignore_ascii_case(language))
            .cloned()
            .collect();
        if !document.accepted.is_empty() || !document.ignored.is_empty() {
            kept.push(Arc::new(Lists {
                language: language.to_string(),
                grammar,
                sha256: document.sha256(),
                accepted: document.accepted.iter().cloned().collect(),
                ignored: document.ignored.iter().cloned().collect(),
            }));
            kept.sort_by(|a, b| a.language.cmp(&b.language));
        }
        Self(Arc::new(kept))
    }

    fn lists_of(&self, language: Option<&str>) -> Option<&Lists> {
        match language {
            Some(tag) => self.0.iter().find(|l| l.language.eq_ignore_ascii_case(tag)),
            None => self.0.iter().find(|l| l.grammar),
        }
        .map(Arc::as_ref)
    }

    /// The NFD words the person accepted for `language`.
    pub(crate) fn accepted(&self, language: Option<&str>) -> impl Iterator<Item = &str> {
        self.lists_of(language)
            .into_iter()
            .flat_map(|l| l.accepted.iter().map(String::as_str))
    }

    /// What the lists of `language` say about NFD `word`, and whether the lowercase form (asked when `lower_too`) was the one found. Ignored outranks accepted when the two forms are listed differently.
    pub(crate) fn lookup(
        &self,
        language: Option<&str>,
        word: &str,
        lower_too: bool,
    ) -> Option<(Listed, bool)> {
        self.lookup_with_locale(language, word, lower_too, None)
    }

    /// Locale-aware variant of `lookup`.
    pub(crate) fn lookup_with_locale(
        &self,
        language: Option<&str>,
        word: &str,
        lower_too: bool,
        case_locale: Option<&str>,
    ) -> Option<(Listed, bool)> {
        let lists = self.lists_of(language)?;
        let lower = crate::text_policy::rewrite::lowercase_for_locale(word, case_locale);
        let lower = (lower_too && lower != word).then_some(lower);
        let forms = std::iter::once((word, false)).chain(lower.as_deref().map(|l| (l, true)));
        let mut accepted = None;
        for (form, is_lower) in forms {
            if lists.ignored.contains(form) {
                return Some((Listed::Ignored, is_lower));
            }
            if accepted.is_none() && lists.accepted.contains(form) {
                accepted = Some((Listed::Accepted, is_lower));
            }
        }
        accepted
    }
}
