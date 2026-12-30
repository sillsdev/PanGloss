//! The word lists a session holds: per language, the words a person accepted and the words they asked not to be flagged. A request reads one [`HeldWordLists`] snapshot, so a `wordLists` replacing a language never shows half of a list.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use pg_analyzer::rewrite::{is_turkic_locale, lowercase_for_locale};

use crate::word_lists::WordListsDocument;

/// What a list says about a word.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Listed {
    Accepted,
    AcceptWithoutSuggest,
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
    accept_without_suggest: HashSet<String>,
    overrides: HashMap<String, String>,
    overrides_lower: HashMap<String, String>,
    overrides_turkic_lower: HashMap<String, String>,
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
        if !document.is_empty() {
            let mut overrides = HashMap::with_capacity(document.overrides.len());
            let mut overrides_lower = HashMap::with_capacity(document.overrides.len());
            let mut overrides_turkic_lower = HashMap::with_capacity(document.overrides.len());
            for (misspelled, intended) in &document.overrides {
                overrides.insert(misspelled.clone(), intended.clone());
                overrides_lower
                    .entry(lowercase_for_locale(misspelled, None))
                    .or_insert_with(|| intended.clone());
                overrides_turkic_lower
                    .entry(lowercase_for_locale(misspelled, Some("tr")))
                    .or_insert_with(|| intended.clone());
            }
            kept.push(Arc::new(Lists {
                language: language.to_string(),
                grammar,
                sha256: document.sha256(),
                accepted: document.accepted.iter().cloned().collect(),
                ignored: document.ignored.iter().cloned().collect(),
                accept_without_suggest: document.accept_without_suggest.iter().cloned().collect(),
                overrides,
                overrides_lower,
                overrides_turkic_lower,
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

    /// Whether NFD `word` (or its lowercase form when `lower_too`) is excluded from suggestions by `ignored` or `accept_without_suggest`.
    pub(crate) fn is_never_offered_with_locale(
        &self,
        language: Option<&str>,
        word: &str,
        lower_too: bool,
        case_locale: Option<&str>,
    ) -> bool {
        let Some(lists) = self.lists_of(language) else {
            return false;
        };
        if lists.ignored.contains(word) || lists.accept_without_suggest.contains(word) {
            return true;
        }
        if lower_too {
            let lower = lowercase_for_locale(word, case_locale);
            if lower != word
                && (lists.ignored.contains(&lower) || lists.accept_without_suggest.contains(&lower))
            {
                return true;
            }
        }
        false
    }

    /// O(1) lookup for a `misspelled -> intended` override matching NFD `word` (exact first, then locale-lowercased).
    pub(crate) fn override_of(
        &self,
        language: Option<&str>,
        word: &str,
        case_locale: Option<&str>,
    ) -> Option<&str> {
        let lists = self.lists_of(language)?;
        if lists.overrides.is_empty() {
            return None;
        }
        if let Some(intended) = lists.overrides.get(word) {
            return Some(intended.as_str());
        }
        let lower = lowercase_for_locale(word, case_locale);
        if let Some(intended) = lists.overrides.get(&lower) {
            return Some(intended.as_str());
        }
        let folded = if is_turkic_locale(case_locale) {
            &lists.overrides_turkic_lower
        } else {
            &lists.overrides_lower
        };
        folded.get(&lower).map(String::as_str)
    }

    /// What the lists of `language` say about NFD `word`, and whether the lowercase form (asked when `lower_too`) was the one found. Ignored outranks accepted when the two forms are listed differently.
    pub(crate) fn lookup_with_locale(
        &self,
        language: Option<&str>,
        word: &str,
        lower_too: bool,
        case_locale: Option<&str>,
    ) -> Option<(Listed, bool)> {
        let lists = self.lists_of(language)?;
        let lower = lowercase_for_locale(word, case_locale);
        let lower = (lower_too && lower != word).then_some(lower);
        let forms = std::iter::once((word, false)).chain(lower.as_deref().map(|l| (l, true)));
        let mut accepted = None;
        for (form, is_lower) in forms {
            if lists.ignored.contains(form) {
                return Some((Listed::Ignored, is_lower));
            }
            if accepted.is_none() {
                if lists.accepted.contains(form) {
                    accepted = Some((Listed::Accepted, is_lower));
                } else if lists.accept_without_suggest.contains(form) {
                    accepted = Some((Listed::AcceptWithoutSuggest, is_lower));
                }
            }
        }
        accepted
    }
}
