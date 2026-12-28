//! Dictionary packs: Hunspell evidence behind a PanGloss interface; no Spellbook type escapes.

use crate::detect::NgramProfile;
use crate::rewrite::lowercase_for_locale;
use crate::script::{scripts_from_bcp47, LetterScripts, ScriptTally};
use crate::text::{CaseForm, CasePolicy, SuggestionMethod};
use spellbook::Dictionary;
use std::collections::{BTreeSet, HashSet};
use unicode_normalization::UnicodeNormalization;
use unicode_script::Script;

/// Who a Dictionary pack is: language, source, content hash, version and licence.
#[derive(Clone, Debug)]
pub struct DictionaryIdentity {
    pub language: String,
    pub source_id: String,
    pub source_sha256: String,
    pub version: String,
    pub licence: String,
}

/// A loaded Dictionary pack: Hunspell `.aff`/`.dic` data and an optional word list.
pub struct DictionaryPack {
    pub(crate) identity: DictionaryIdentity,
    hunspell: Dictionary,
    word_list: BTreeSet<String>,
    pub(crate) ngrams: NgramProfile,
    /// Counts the words' scripts; absent when the language tag names one.
    script_tally: Option<ScriptTally>,
    scripts: HashSet<Script>,
    pub(crate) max_edit_distance: usize,
}

#[derive(Clone, Copy)]
enum MatchKind {
    Hunspell,
    WordList,
}

/// What one pack says about one Wordform.
pub(crate) enum Verdict {
    Accepted,
    /// In the pack's word list; the Hunspell dictionary did not accept it.
    Listed,
    /// No acceptance, with any correction candidates and their methods.
    Rejected(Vec<(String, SuggestionMethod)>),
    /// Rejected, and the suggestion search was not run because the word is over the bound.
    SuggestionsCapped,
}

impl DictionaryPack {
    /// Parse Hunspell data; malformed data is refused, never loaded partially.
    pub fn new(identity: DictionaryIdentity, aff: &str, dic: &str) -> Result<Self, String> {
        if identity.language.is_empty()
            || identity.source_id.is_empty()
            || identity.source_sha256.is_empty()
            || identity.version.is_empty()
            || identity.licence.is_empty()
        {
            return Err(
                "a Dictionary pack needs a language, source, hash, version and licence".into(),
            );
        }
        let hunspell = Dictionary::new(aff, dic)
            .map_err(|e| format!("Dictionary pack {}: {e}", identity.source_id))?;
        let mut ngrams = NgramProfile::default();
        let declared: HashSet<Script> =
            scripts_from_bcp47(&identity.language).into_iter().collect();
        let mut script_tally = declared.is_empty().then(ScriptTally::default);
        let mut letters = LetterScripts::new();
        for stem in dic_stems(dic) {
            ngrams.add(&stem);
            if let Some(tally) = &mut script_tally {
                tally.add(&mut letters, &stem);
            }
        }
        let scripts = script_tally.as_ref().map_or(declared, ScriptTally::scripts);
        Ok(Self {
            identity,
            hunspell,
            word_list: BTreeSet::new(),
            ngrams,
            scripts,
            script_tally,
            max_edit_distance: 2,
        })
    }

    /// Set the maximum Unicode scalar edit distance for classifying a suggestion as a bounded edit (default 2).
    pub fn with_max_edit_distance(mut self, max_edit_distance: usize) -> Self {
        self.max_edit_distance = max_edit_distance;
        self
    }

    /// Add word-list membership evidence. A word missing from the list is never rejected for it.
    pub fn with_word_list<I, S>(mut self, words: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let mut letters = LetterScripts::new();
        for word in words {
            let word: String = word.into();
            self.ngrams.add(&word);
            if let Some(tally) = &mut self.script_tally {
                tally.add(&mut letters, &word);
            }
            self.word_list.insert(word);
        }
        if let Some(tally) = &self.script_tally {
            self.scripts = tally.scripts();
        }
        self
    }

    /// The most edits a suggestion may be from the word, from the manifest's `max_edit_distance` (default 2).
    pub fn max_edit_distance(&self) -> usize {
        self.max_edit_distance
    }

    /// Who the pack is.
    pub fn identity(&self) -> &DictionaryIdentity {
        &self.identity
    }

    /// Read-only character trigram profile built from `.dic` stems and word list (or a future optional `#223` profile).
    pub fn ngrams(&self) -> &NgramProfile {
        &self.ngrams
    }

    /// The script subtag the language tag names; else the scripts at least 1% of the `.dic` stems and word-list entries that have a letter use, empty when none has a letter.
    pub fn scripts(&self) -> &HashSet<Script> {
        &self.scripts
    }

    /// Whole percent of `word`'s trigrams held by this pack's profile; 0 for forms shorter than [`crate::MIN_NGRAM_CHARS`].
    pub fn ngram_coverage_percent(&self, word: &str) -> usize {
        self.ngrams.coverage_percent(word)
    }

    /// Whether the pack accepts `word` exactly as written: Hunspell accepts it, or the word list holds it (as written or lowercase).
    pub fn accepts(&self, word: &str) -> bool {
        self.match_exact(word).is_some()
    }

    /// Whether the pack accepts `word` under `case_policy` (trying NFC then NFD on each candidate form), returning the form that matched.
    pub fn accepts_with_policy(&self, word: &str, case_policy: CasePolicy) -> Option<CaseForm> {
        self.match_with_policy(word, case_policy)
            .map(|(form, _)| form)
    }

    fn lowercase(&self, word: &str) -> String {
        lowercase_for_locale(word, Some(&self.identity.language))
    }

    fn match_exact(&self, form: &str) -> Option<MatchKind> {
        if self.hunspell.check(form) {
            Some(MatchKind::Hunspell)
        } else if self.word_list.contains(form) || self.word_list.contains(&self.lowercase(form)) {
            Some(MatchKind::WordList)
        } else {
            None
        }
    }

    fn match_normalized(&self, form: &str) -> Option<MatchKind> {
        // Packs are not normalised; a published one is NFC nearly always, so the NFC form is asked first.
        let nfc: String = form.nfc().collect();
        if let Some(kind) = self.match_exact(&nfc) {
            return Some(kind);
        }
        let nfd: String = form.nfd().collect();
        if nfd != nfc {
            if let Some(kind) = self.match_exact(&nfd) {
                return Some(kind);
            }
        }
        if form != nfc && form != nfd {
            return self.match_exact(form);
        }
        None
    }

    fn match_with_policy(
        &self,
        word: &str,
        case_policy: CasePolicy,
    ) -> Option<(CaseForm, MatchKind)> {
        if let Some(kind) = self.match_normalized(word) {
            return Some((CaseForm::Written, kind));
        }
        if case_policy == CasePolicy::WrittenThenLower {
            let lower = self.lowercase(word);
            if lower != word {
                if let Some(kind) = self.match_normalized(&lower) {
                    return Some((CaseForm::Lowercase, kind));
                }
            }
        }
        None
    }

    /// Spellbook's corrections for a rejected `word`, best first, without how each was found (one search); `None` when it is over `max_chars`.
    pub fn suggest_words(&self, word: &str, max_chars: usize) -> Option<Vec<String>> {
        if word.chars().count() > max_chars {
            return None;
        }
        let mut found = Vec::new();
        self.hunspell.suggest(word, &mut found);
        found.retain(|s| s != word);
        Some(found)
    }

    /// Spellbook's corrections for a rejected `word`, best first, each with how it was found (a second search labels them); `None` when it is over `max_chars`.
    pub fn suggest(&self, word: &str, max_chars: usize) -> Option<Vec<(String, SuggestionMethod)>> {
        if word.chars().count() > max_chars {
            return None;
        }
        let mut found = Vec::new();
        self.hunspell.suggest(word, &mut found);
        found.retain(|s| s != word);
        if found.is_empty() {
            return Some(Vec::new());
        }
        let mut without_fallback = Vec::new();
        self.hunspell
            .suggester()
            .with_ngram_suggestions(false)
            .suggest(word, &mut without_fallback);
        Some(
            found
                .into_iter()
                .map(|candidate| {
                    let method = if !without_fallback.contains(&candidate) {
                        SuggestionMethod::NgramFallback
                    } else if edit_distance(word, &candidate) <= self.max_edit_distance {
                        SuggestionMethod::EditDistance
                    } else {
                        SuggestionMethod::HunspellRule
                    };
                    (candidate, method)
                })
                .collect(),
        )
    }

    /// `suggestions` is `Some(max_chars)` when corrections are wanted; a longer word is not searched.
    pub(crate) fn check_with_policy(
        &self,
        word: &str,
        case_policy: CasePolicy,
        suggestions: Option<usize>,
    ) -> Verdict {
        if let Some((_, kind)) = self.match_with_policy(word, case_policy) {
            return match kind {
                MatchKind::Hunspell => Verdict::Accepted,
                MatchKind::WordList => Verdict::Listed,
            };
        }
        let Some(max_chars) = suggestions else {
            return Verdict::Rejected(Vec::new());
        };
        let nfc: String = word.nfc().collect();
        match self.suggest(&nfc, max_chars) {
            None => Verdict::SuggestionsCapped,
            Some(found) => Verdict::Rejected(found),
        }
    }
}

// Spellbook 0.4.2 has no interior mutability and `check`/`suggest` take `&self`, so a pack is shared without a lock; a change breaks this build.
const _: fn() = || {
    fn shared<T: Send + Sync>() {}
    shared::<DictionaryPack>();
};

fn edit_distance(word: &str, candidate: &str) -> usize {
    let candidate: Vec<char> = candidate.chars().collect();
    let mut row: Vec<usize> = (0..=candidate.len()).collect();
    for (i, left) in word.chars().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, &right) in candidate.iter().enumerate() {
            let above = row[j + 1];
            row[j + 1] = (diagonal + usize::from(left != right)).min(1 + above.min(row[j]));
            diagonal = above;
        }
    }
    row[candidate.len()]
}

/// Stems of a `.dic` body, tolerating a BOM, a missing count line and `\/` inside a stem.
fn dic_stems(dic: &str) -> Vec<String> {
    let dic = dic.strip_prefix('\u{feff}').unwrap_or(dic);
    let mut lines = dic.lines().peekable();
    if lines
        .peek()
        .is_some_and(|l| !l.trim().is_empty() && l.trim().bytes().all(|b| b.is_ascii_digit()))
    {
        lines.next();
    }
    lines
        .filter_map(|line| {
            let mut stem = String::new();
            let mut chars = line.chars().peekable();
            while let Some(c) = chars.next() {
                match c {
                    '\\' if chars.peek() == Some(&'/') => {
                        stem.push('/');
                        chars.next();
                    }
                    '/' | '\t' | ' ' => break,
                    _ => stem.push(c),
                }
            }
            (!stem.is_empty()).then_some(stem)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::dic_stems;

    #[test]
    fn stems_survive_bom_escaped_slash_flags_and_morphology() {
        let dic = "\u{feff}4\nthe/S\nand\\/or\ncat\tpo:noun\n\n";
        assert_eq!(dic_stems(dic), ["the", "and/or", "cat"]);
    }

    #[test]
    fn a_dic_without_a_count_line_keeps_its_first_stem() {
        assert_eq!(dic_stems("the\nword\n"), ["the", "word"]);
    }
}
