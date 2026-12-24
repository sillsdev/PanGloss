//! The FieldWorks added-word dictionary: a Hunspell `.dic` file FieldWorks writes (a count line, a placeholder, then one word per line with optional flags and morphological fields), and the rules that find the file of a language in FieldWorks's dictionary folder. The rules are the ones vern applied (`wordlists.ts`), moved here so every host reads the file the same way. Format: `docs/formats/word-lists.md`.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use unicode_normalization::UnicodeNormalization;

/// The placeholder FieldWorks writes first into every added-word dictionary.
pub const FIELDWORKS_PLACEHOLDER: &str = "XXPatternWordDoNotDeleteXX";

/// Why a `.dic` text is not an added-word dictionary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DicError {
    /// The file holds no text at all.
    Empty,
    /// A NUL byte: this is a binary file, not a dictionary.
    Binary,
    /// Text, but neither a count line, the FieldWorks placeholder nor a single word: not a dictionary FieldWorks wrote.
    NotADictionary,
}

impl std::fmt::Display for DicError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Empty => "the file is empty (FieldWorks writes a count line and a placeholder even for no words)",
            Self::Binary => "the file holds a NUL byte, so it is not a text dictionary",
            Self::NotADictionary => {
                "the file has no count line, no FieldWorks placeholder and no word, so it is not an added-word dictionary"
            }
        })
    }
}

/// What reading one `.dic` text gave.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DicWords {
    /// The words, NFD, sorted, deduplicated.
    pub words: Vec<String>,
    /// Entries left out because they hold white space (a Hunspell escape such as `a\ b`), which no wordform does; vern kept them as dead entries.
    pub skipped: Vec<SkippedEntry>,
}

/// One entry of a `.dic` that was read and left out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkippedEntry {
    /// The 1-based line of the file.
    pub line: usize,
    /// The entry as read, NFD.
    pub entry: String,
    /// Why it was left out: `whitespace`.
    pub reason: &'static str,
}

/// JavaScript's `\s` and `trim()`: the Unicode space separators, the line terminators and U+FEFF, but not U+0085, which Rust counts as white space.
fn is_js_space(c: char) -> bool {
    c != '\u{85}' && (c.is_whitespace() || c == '\u{feff}')
}

/// JavaScript's `.`: any character but a line terminator.
fn is_js_dot(c: char) -> bool {
    !matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

/// The word at the start of `line`: the longest run of characters that are not `/`, white space or `\`, where `\x` stands for `x`. The first unescaped `/` starts the flags and white space starts the morphological fields; both are dropped. A trailing lone `\` ends the word.
fn leading_word(line: &str) -> String {
    let mut word = String::new();
    let mut chars = line.chars().peekable();
    while let Some(&c) = chars.peek() {
        if c == '\\' {
            chars.next();
            match chars.peek() {
                Some(&next) if is_js_dot(next) => {
                    word.push(next);
                    chars.next();
                }
                _ => break,
            }
        } else if c == '/' || is_js_space(c) {
            break;
        } else {
            word.push(c);
            chars.next();
        }
    }
    word
}

/// The words of a FieldWorks added-word `.dic` text. A leading BOM is dropped; lines are split on `\n` or `\r\n`; blank lines and lines starting `#` are skipped; line 0 is skipped when it is only digits (the count); the placeholder is skipped. Words are NFD, so a composed and a decomposed spelling are one word.
///
/// Refuses text that cannot be a dictionary instead of answering an empty list ([`DicError`]).
pub fn parse_dic(text: &str) -> Result<DicWords, DicError> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    if text.trim().is_empty() {
        return Err(DicError::Empty);
    }
    if text.contains('\0') {
        return Err(DicError::Binary);
    }
    let mut words = BTreeSet::new();
    let mut skipped = Vec::new();
    let mut recognised = false;
    for (index, raw) in text.split('\n').enumerate() {
        let raw = raw.strip_suffix('\r').unwrap_or(raw);
        let line = raw.trim_matches(is_js_space);
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if index == 0 && line.chars().all(|c| c.is_ascii_digit()) {
            recognised = true;
            continue;
        }
        let word: String = leading_word(line).nfd().collect();
        if word.is_empty() {
            continue;
        }
        if word == FIELDWORKS_PLACEHOLDER {
            recognised = true;
            continue;
        }
        if word.chars().any(char::is_whitespace) {
            skipped.push(SkippedEntry {
                line: index + 1,
                entry: word,
                reason: "whitespace",
            });
            continue;
        }
        words.insert(word);
    }
    if !recognised && words.is_empty() {
        return Err(DicError::NotADictionary);
    }
    Ok(DicWords {
        words: words.into_iter().collect(),
        skipped,
    })
}

/// FieldWorks names a dictionary by the writing system's id with `-` turned into `_`: `fil_Latn_PH` is `fil-Latn-PH`.
pub fn dictionary_tag_of(file_stem: &str) -> String {
    file_stem.replace('_', "-")
}

/// Whether the primary subtag `part` leaves the language unnamed: private use (`qaa` to `qtz`, `x`), `mis`, `mul` or `und`.
fn names_no_language(part: &str) -> bool {
    let part = part.to_ascii_lowercase();
    matches!(part.as_str(), "x" | "mis" | "mul" | "und")
        || matches!(part.as_bytes(), [b'q', b'a'..=b't', b'a'..=b'z'])
}

/// `fil-Latn-PH` then `fil-Latn`, then `fil`: the tags a dictionary of that language may be stored under, most specific first. When the first part names no language, no tag is shorter than the name after `x`; without such a name the tag is not shortened.
pub fn tag_chain(tag: &str) -> Vec<String> {
    let parts: Vec<&str> = tag.split('-').collect();
    let shortest = if names_no_language(parts[0]) {
        parts
            .iter()
            .position(|part| part.eq_ignore_ascii_case("x"))
            .map_or(parts.len(), |x| (x + 2).min(parts.len()))
    } else {
        1
    };
    (shortest..=parts.len())
        .rev()
        .map(|n| parts[..n].join("-"))
        .collect()
}

/// Which of `files` (names in the folder) carries the added words of `language`: the `.dic` whose tag equals it, else the most specific tag it falls back to. Case does not matter. When two files share a tag, the later name in sorted order wins (vern took the later in directory order, which is the machine's).
pub fn dictionary_file_for<'a>(language: &str, files: &[&'a str]) -> Option<&'a str> {
    let mut sorted: Vec<&'a str> = files.to_vec();
    sorted.sort_unstable();
    let mut by_tag = std::collections::HashMap::new();
    for file in sorted {
        let lower = file.to_ascii_lowercase();
        let Some(stem) = lower.strip_suffix(".dic") else {
            continue;
        };
        by_tag.insert(dictionary_tag_of(stem), file);
    }
    tag_chain(language)
        .iter()
        .find_map(|tag| by_tag.get(&tag.to_ascii_lowercase()).copied())
}

/// Where FieldWorks keeps its added-word dictionaries by default: `%APPDATA%\hunspell` on Windows. Elsewhere FieldWorks has no fixed place and a host names the folder.
pub fn default_dictionary_dir(windows: bool, appdata: Option<&str>) -> Option<PathBuf> {
    match (windows, appdata) {
        (true, Some(appdata)) if !appdata.is_empty() => Some(Path::new(appdata).join("hunspell")),
        _ => None,
    }
}

#[cfg(test)]
#[path = "fieldworks_dic_tests.rs"]
mod tests;
