//! English word forms: the spelling rules, and the exceptions to them that a project's glosses need.
//!
//! The rules are the `rule` function of `pg-grammar/data/word-forms/make_word_forms_en.py`, which
//! leaves a word out of the table when they are right. Change both together and make the table again.

use pg_grammar_model::catalog::CatalogWordForms;

use crate::sorted::insert_by;

/// A form of an English word.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Form {
    Plural,
    ThirdSingular,
    Past,
    PastParticiple,
    PresentParticiple,
    Comparative,
    Superlative,
}

impl Form {
    /// The form named as in the word-form table.
    fn from_label(label: &str) -> Option<Self> {
        Some(match label {
            "pl" => Self::Plural,
            "3sg" => Self::ThirdSingular,
            "past" => Self::Past,
            "pp" => Self::PastParticiple,
            "ing" => Self::PresentParticiple,
            "cmp" => Self::Comparative,
            "sup" => Self::Superlative,
            _ => return None,
        })
    }
}

/// Which word of a gloss takes the form.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeadKind {
    Verb,
    Noun,
    Adjective,
}

/// The forms of one project's glosses that the rules get wrong.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Exceptions {
    /// Sorted by word and form.
    rows: Vec<(String, Form, String)>,
}

impl Exceptions {
    /// Rows of word, form and value; a word is in lower case.
    pub fn new(rows: Vec<(String, Form, String)>) -> Self {
        let mut sorted = Vec::new();
        for row in rows {
            insert_by(&mut sorted, row, |a, b| a.cmp(b));
        }
        Self { rows: sorted }
    }

    /// The English rows that a lexicon catalog stores. A word added to the lexicon at run time has
    /// none, so it takes the rules' forms even where they are wrong.
    pub fn from_catalog(table: Option<&CatalogWordForms>) -> Self {
        let rows = table.into_iter().flat_map(|t| &t.rows);
        let english = rows.filter_map(|row| match row.as_slice() {
            [language, word, form, value] if language == "en" => {
                Some((word.clone(), Form::from_label(form)?, value.clone()))
            }
            _ => None,
        });
        Self::new(english.collect())
    }

    pub fn get(&self, word: &str, form: Form) -> Option<&str> {
        let found = self
            .rows
            .binary_search_by(|(w, f, _)| (w.as_str(), *f).cmp(&(word, form)));
        found.ok().map(|at| self.rows[at].2.as_str())
    }
}

/// `gloss` in `form`: a stored form of the whole gloss, else its head word inflected and the rest
/// as it is. `gloss` is a cleaned gloss, see [`clean`](crate::gloss::clean).
pub fn inflect(gloss: &str, form: Form, kind: HeadKind, exceptions: &Exceptions) -> String {
    let keys = lookup_keys(gloss, kind);
    let Some((whole, head_key)) = keys.first().zip(keys.last()) else {
        return gloss.to_string();
    };
    if let Some(value) = exceptions.get(whole, form) {
        return value.to_string();
    }
    let (start, end) = head(gloss, kind);
    let word = &gloss[start..end];
    let mut out = gloss[..start].to_string();
    match exceptions
        .get(head_key, form)
        .or_else(|| of_be(head_key, form))
        .or_else(|| {
            (kind == HeadKind::Verb)
                .then(|| of_modal(head_key, form))
                .flatten()
        }) {
        Some(value) => out.push_str(value),
        None => out.push_str(&rule(word, form)),
    }
    out.push_str(&gloss[end..]);
    out
}

/// The keys compile looks up for a cleaned gloss, in lower case: the whole gloss, then its head
/// word when that differs. None for an empty gloss.
pub fn lookup_keys(gloss: &str, kind: HeadKind) -> Vec<String> {
    let mut keys = Vec::new();
    if !gloss.is_empty() {
        keys.push(gloss.to_ascii_lowercase());
        let (start, end) = head(gloss, kind);
        if end - start < gloss.len() {
            keys.push(gloss[start..end].to_ascii_lowercase());
        }
    }
    keys
}

/// Words that start what follows a noun or adjective: "piece of wood", "one who sings".
fn starts_a_tail(word: &str) -> bool {
    matches!(
        word,
        "of" | "in"
            | "on"
            | "at"
            | "for"
            | "with"
            | "without"
            | "from"
            | "to"
            | "by"
            | "about"
            | "under"
            | "over"
            | "into"
            | "near"
            | "like"
            | "between"
            | "after"
            | "before"
            | "than"
            | "who"
            | "which"
            | "that"
    )
}

/// Where the head word is: a verb phrase's first word, else the last word before its tail.
pub(crate) fn head(gloss: &str, kind: HeadKind) -> (usize, usize) {
    let mut at = 0;
    let mut found = (0, 0);
    for word in gloss.split(' ') {
        let end = at + word.len();
        if at > 0 && starts_a_tail(word) {
            break;
        }
        found = (at, end);
        if kind == HeadKind::Verb {
            break;
        }
        at = end + 1;
    }
    found
}

/// `be` is kept out of the table because it depends on person; these are its forms that do not.
fn of_be(word: &str, form: Form) -> Option<&'static str> {
    match (word, form) {
        ("be", Form::ThirdSingular) => Some("is"),
        ("be", Form::Past) => Some("was"),
        ("be", Form::PastParticiple) => Some("been"),
        _ => None,
    }
}

/// Closed-class English modal verbs kept out of the word-form table: they take no `-s`/`-ed`/`-ing`.
fn of_modal(word: &str, form: Form) -> Option<&'static str> {
    let past = match word {
        "can" => "could",
        "may" => "might",
        "shall" => "should",
        "will" => "would",
        "must" => "must",
        "would" => "would",
        "could" => "could",
        "should" => "should",
        "might" => "might",
        "ought" => "ought",
        _ => return None,
    };
    Some(match form {
        Form::Past => past,
        _ => match word {
            "can" => "can",
            "may" => "may",
            "shall" => "shall",
            "will" => "will",
            _ => past,
        },
    })
}

fn is_vowel(c: u8) -> bool {
    matches!(c, b'a' | b'e' | b'i' | b'o' | b'u')
}

/// Vowel groups, a rough count of syllables.
fn syllables(word: &str) -> usize {
    let bytes = word.as_bytes();
    let from = usize::from(bytes.first() == Some(&b'y'));
    let mut count = 0;
    let mut inside = false;
    for &c in &bytes[from..] {
        let vowel = is_vowel(c) || c == b'y';
        count += usize::from(vowel && !inside);
        inside = vowel;
    }
    if count > 1 && word.ends_with('e') && !word.ends_with("le") && !word.ends_with("ee") {
        count -= 1;
    }
    count
}

/// Consonants, one vowel, one consonant that doubles before an ending: "stop", "quit".
fn doubles(word: &[u8]) -> bool {
    let [before @ .., vowel, last] = word else {
        return false;
    };
    b"bdfgklmnprtz".contains(last)
        && is_vowel(*vowel)
        && (before == b"qu" || !before.iter().any(|&c| is_vowel(c)))
}

/// `word` without its last `cut` bytes, then `ending`.
fn end_with(word: &str, cut: usize, ending: &str) -> String {
    let mut out = word[..word.len() - cut].to_string();
    out.push_str(ending);
    out
}

fn double_then(word: &str, ending: &str) -> String {
    let mut out = word.to_string();
    out.push_str(&word[word.len() - 1..]);
    out.push_str(ending);
    out
}

fn apply_case(original: &str, inflected: String) -> String {
    let mut alpha = original.bytes().filter(|b| b.is_ascii_alphabetic());
    let all_upper = alpha.clone().count() > 1 && alpha.all(|b| b.is_ascii_uppercase());
    if all_upper {
        return inflected.to_ascii_uppercase();
    }
    let mut out = String::with_capacity(inflected.len());
    let mut orig_chars = original.chars();
    let mut inf_chars = inflected.chars();
    let mut matching = true;
    for ic in inf_chars.by_ref() {
        if matching {
            if let Some(oc) = orig_chars.next() {
                if oc.eq_ignore_ascii_case(&ic) {
                    out.push(oc);
                    continue;
                }
            }
            matching = false;
        }
        out.push(ic);
    }
    out
}

fn rule(word: &str, form: Form) -> String {
    if !word.bytes().any(|b| b.is_ascii_uppercase()) {
        return rule_lower(word, form);
    }
    let lower = word.to_ascii_lowercase();
    let inflected = rule_lower(&lower, form);
    if let Some(prefix) = ["more ", "most "]
        .iter()
        .find(|&&p| inflected.starts_with(p) && &inflected[p.len()..] == lower)
    {
        return format!("{prefix}{word}");
    }
    apply_case(word, inflected)
}

fn rule_lower(word: &str, form: Form) -> String {
    let bytes = word.as_bytes();
    let before_last = bytes.len().checked_sub(2).map(|at| bytes[at]);
    let after_consonant =
        |end: u8| bytes.last() == Some(&end) && before_last.is_some_and(|c| !is_vowel(c));
    let consonant_y = after_consonant(b'y');
    let add = |ending: &str| end_with(word, 0, ending);
    match form {
        Form::Plural | Form::ThirdSingular => {
            if ["s", "x", "z", "ch", "sh"]
                .iter()
                .any(|e| word.ends_with(e))
            {
                add("es")
            } else if consonant_y {
                end_with(word, 1, "ies")
            } else if form == Form::ThirdSingular && after_consonant(b'o') {
                add("es")
            } else {
                add("s")
            }
        }
        Form::Past | Form::PastParticiple => {
            if word.ends_with('e') {
                add("d")
            } else if consonant_y {
                end_with(word, 1, "ied")
            } else if doubles(bytes) {
                double_then(word, "ed")
            } else if word.ends_with("ic") {
                add("ked")
            } else {
                add("ed")
            }
        }
        Form::PresentParticiple => {
            let silent_e = word.ends_with('e')
                && word.chars().count() > 2
                && !["ee", "oe", "ye"].iter().any(|e| word.ends_with(e));
            if word.ends_with("ie") {
                end_with(word, 2, "ying")
            } else if silent_e {
                end_with(word, 1, "ing")
            } else if doubles(bytes) {
                double_then(word, "ing")
            } else if word.ends_with("ic") {
                add("king")
            } else {
                add("ing")
            }
        }
        Form::Comparative | Form::Superlative => {
            let comparative = form == Form::Comparative;
            let ending = if comparative { "er" } else { "est" };
            let syllables = syllables(word);
            if syllables == 2 && word.ends_with("le") {
                add(&ending[1..])
            } else if syllables == 1 || (syllables == 2 && word.ends_with('y')) {
                if word.ends_with('e') {
                    add(&ending[1..])
                } else if consonant_y {
                    let mut out = end_with(word, 1, "i");
                    out.push_str(ending);
                    out
                } else if doubles(bytes) {
                    double_then(word, ending)
                } else {
                    add(ending)
                }
            } else {
                let mut out = String::from(if comparative { "more " } else { "most " });
                out.push_str(word);
                out
            }
        }
    }
}

#[cfg(test)]
mod tests;
