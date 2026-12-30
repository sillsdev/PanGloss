//! Wrong-script look-alike letters: the inventory, and the inventory letter each foreign letter looks like.

use std::collections::{HashMap, HashSet};

use serde::Serialize;
use unicode_normalization::char::is_combining_mark;
use unicode_normalization::UnicodeNormalization;
use unicode_script::{Script, UnicodeScript};
use unicode_security::confusable_detection::skeleton;

/// One letter of the word as sent that is replaced by the inventory letter it looks like.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct ScriptChange {
    /// The letter's position in the word as sent, counted in code points from 0.
    pub at: usize,
    /// The letter as sent.
    pub from: String,
    /// The inventory letter that replaces it, in the case of the letter it replaces.
    pub to: String,
    /// The script of `from`, as an ISO 15924 code such as `Cyrl`.
    pub from_script: String,
    /// The script of `to`, as an ISO 15924 code such as `Latn`.
    pub to_script: String,
}

/// A letter outside the inventory: either in another script with no single look-alike (`foreignLetters`), or in a script the inventory uses (`outOfInventoryLetters`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct ForeignLetter {
    /// The letter's position in the word as sent, counted in code points from 0.
    pub at: usize,
    pub letter: String,
    /// The letter's script, as an ISO 15924 code such as `Grek`.
    pub script: String,
}

/// What makes a character in a checked word an encoding defect rather than ordinary text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum EncodingDefectKind {
    /// An Alphabetic Presentation Forms compatibility ligature (`U+FB00`..=`U+FB4F`), flagged without NFKC folding.
    CompatibilityLigature,
    /// The Unicode replacement character (`U+FFFD`).
    ReplacementChar,
    /// A Unicode control character (`c.is_control()`).
    ControlChar,
}

/// A character in the word as sent whose encoding is defective (ligature, replacement character, or control character).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct EncodingDefect {
    /// The character's position in the word as sent, counted in code points from 0.
    pub at: usize,
    /// The defective character as sent.
    #[serde(rename = "char")]
    pub character: String,
    pub kind: EncodingDefectKind,
}

/// A verified repair: the word with every wrong-script letter replaced.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ScriptFix {
    /// The repaired word, in NFC.
    pub word: String,
    pub changes: Vec<ScriptChange>,
}

/// What the foreign letters of one word come to.
#[derive(Debug, Default, Clone)]
pub struct Analysis {
    /// The look-alike swaps, in word order.
    pub changes: Vec<ScriptChange>,
    /// The foreign letters with no look-alike.
    pub unmapped: Vec<ForeignLetter>,
    /// Letters outside the inventory in a script the inventory already uses.
    pub out_of_inventory: Vec<ForeignLetter>,
    /// Encoding defects in the word as sent.
    pub encoding_defects: Vec<EncodingDefect>,
    /// The word as sent with the swaps made, otherwise as sent.
    pub mapped: String,
    /// Letters of a script the inventory uses (in it or not): the word is not wholly another script while any exist.
    own_letters: usize,
    /// Letters of a script the inventory does not use.
    foreign_letters: usize,
}

impl Analysis {
    /// Whether the swaps make a candidate repair: at least one, and no foreign letter left.
    pub fn has_candidate_fix(&self) -> bool {
        !self.changes.is_empty() && self.unmapped.is_empty()
    }

    /// Whether every letter is of a script the inventory lacks and one has no look-alike; Common and Inherited characters are not letters.
    pub fn wholly_other_script(&self) -> bool {
        self.foreign_letters > 0 && self.own_letters == 0 && !self.unmapped.is_empty()
    }

    /// Whether the word mixes at least one inventory-script letter with at least one unswappable foreign letter.
    pub fn is_mixed_script(&self) -> bool {
        self.own_letters > 0 && !self.unmapped.is_empty()
    }

    /// The repair, once the grammar has accepted the mapped word.
    pub fn into_fix(self) -> ScriptFix {
        ScriptFix {
            word: self.mapped.nfc().collect(),
            changes: self.changes,
        }
    }
}

/// How one letter of a word stands against the inventory.
enum Standing {
    /// In the inventory, or not a letter of any script.
    Fine,
    /// Outside the inventory, in a script the inventory uses.
    SameScript(Script),
    Foreign(Script),
}

/// The language's letters, lowercase NFD, and the scripts they are written in.
#[derive(Debug, Default)]
pub struct Inventory {
    chars: HashSet<char>,
    scripts: HashSet<Script>,
    by_skeleton: HashMap<String, Vec<char>>,
}

fn is_real(script: Script) -> bool {
    !matches!(script, Script::Common | Script::Inherited | Script::Unknown)
}

fn scripts_of(c: char) -> impl Iterator<Item = Script> {
    c.script_extension().iter().filter(|s| is_real(*s))
}

/// The script `c` is a letter of; `None` for a non-letter, a combining mark, or a letter several scripts share.
fn sole_script(c: char) -> Option<Script> {
    if !c.is_alphabetic() || is_combining_mark(c) {
        return None;
    }
    let script = c.script();
    (is_real(script) && c.script_extension() == script.into()).then_some(script)
}

const LETTER_SLOTS: usize = 512;

/// [`sole_script`] of the letters met in one pass over a word source, so its Unicode table searches run once per letter; at most 4 KiB, dropped with the pass.
pub(crate) struct LetterScripts([(char, Option<Script>); LETTER_SLOTS]);

impl LetterScripts {
    pub(crate) fn new() -> Self {
        // NUL is no letter, so an untouched slot already answers for it.
        Self([('\0', None); LETTER_SLOTS])
    }

    fn of(&mut self, c: char) -> Option<Script> {
        let slot = &mut self.0[c as usize % LETTER_SLOTS];
        if slot.0 != c {
            *slot = (c, sole_script(c));
        }
        slot.1
    }
}

/// How many of a word source's entries are written in each script.
#[derive(Debug, Default)]
pub(crate) struct ScriptTally {
    lettered: usize,
    /// `(script, entries that use it, the last such entry's number)`.
    counts: Vec<(Script, usize, usize)>,
}

impl ScriptTally {
    pub(crate) fn add(&mut self, letters: &mut LetterScripts, entry: &str) {
        let number = self.lettered + 1;
        let mut previous = None;
        for script in entry.chars().filter_map(|c| letters.of(c)) {
            // A run of one script is one lookup: most entries are a single run.
            if previous == Some(script) {
                continue;
            }
            previous = Some(script);
            self.lettered = number;
            match self.counts.iter_mut().find(|(s, _, _)| *s == script) {
                Some((_, entries, last)) if *last != number => {
                    *entries += 1;
                    *last = number;
                }
                Some(_) => {}
                None => self.counts.push((script, 1, number)),
            }
        }
    }

    /// The scripts at least 1% of the entries that have a letter use.
    pub(crate) fn scripts(&self) -> HashSet<Script> {
        self.counts
            .iter()
            .filter(|(_, entries, _)| entries * 100 >= self.lettered)
            .map(|(script, _, _)| *script)
            .collect()
    }
}

/// Scans `text` (caller-sent, before NFC/NFD or equivalence rewrites) for encoding defects.
pub fn scan_encoding_defects(text: &str) -> Vec<EncodingDefect> {
    text.chars()
        .enumerate()
        .filter_map(|(at, c)| encoding_defect_at(at, c))
        .collect()
}

fn encoding_defect_at(at: usize, c: char) -> Option<EncodingDefect> {
    let kind = if ('\u{FB00}'..='\u{FB4F}').contains(&c) {
        EncodingDefectKind::CompatibilityLigature
    } else if c == '\u{FFFD}' {
        EncodingDefectKind::ReplacementChar
    } else if c.is_control() {
        EncodingDefectKind::ControlChar
    } else {
        return None;
    };
    Some(EncodingDefect {
        at,
        character: c.to_string(),
        kind,
    })
}

const COMPOSITE_SCRIPTS: &[(&str, &[Script])] = &[
    ("Hans", &[Script::Han]),
    ("Hant", &[Script::Han]),
    ("Hanb", &[Script::Han, Script::Bopomofo]),
    ("Jpan", &[Script::Han, Script::Hiragana, Script::Katakana]),
    ("Hrkt", &[Script::Hiragana, Script::Katakana]),
    ("Kore", &[Script::Hangul, Script::Han]),
];

/// Real Unicode scripts named by an explicit BCP 47 4-letter script subtag in `tag`, if any.
pub fn scripts_from_bcp47(tag: &str) -> Vec<Script> {
    let mut parts = tag.split('-');
    let Some(lang) = parts.next() else {
        return Vec::new();
    };
    if lang.len() <= 1 {
        return Vec::new();
    }
    let allow_extlang =
        (2..=3).contains(&lang.len()) && lang.bytes().all(|b| b.is_ascii_alphabetic());
    let mut extlangs = 0;
    let Some(sub) = parts.find(|p| {
        if allow_extlang
            && extlangs < 3
            && p.len() == 3
            && p.bytes().all(|b| b.is_ascii_alphabetic())
        {
            extlangs += 1;
            false
        } else {
            true
        }
    }) else {
        return Vec::new();
    };
    if sub.len() == 4 && sub.bytes().all(|b| b.is_ascii_alphabetic()) {
        let b = sub.as_bytes();
        let norm = [
            b[0].to_ascii_uppercase(),
            b[1].to_ascii_lowercase(),
            b[2].to_ascii_lowercase(),
            b[3].to_ascii_lowercase(),
        ];
        let code = std::str::from_utf8(&norm).expect("ASCII letters");
        if let Some((_, expanded)) = COMPOSITE_SCRIPTS.iter().find(|(k, _)| *k == code) {
            return expanded.to_vec();
        }
        if let Some(script) = Script::from_short_name(code).filter(|s| is_real(*s)) {
            return vec![script];
        }
    }
    Vec::new()
}

/// Foreign letters of `sent` when every real-script non-defect letter lies outside `known_scripts`, or `None` if any lies inside or none exist.
pub fn foreign_if_wholly_other_script(
    sent: &str,
    known_scripts: &HashSet<Script>,
) -> Option<Vec<ForeignLetter>> {
    if known_scripts.is_empty() {
        return None;
    }
    let mut foreign = Vec::new();
    for (at, c) in sent.chars().enumerate() {
        if encoding_defect_at(at, c).is_some() {
            if c.is_alphabetic()
                && scripts_of(c.nfd().next().unwrap_or(c)).any(|s| known_scripts.contains(&s))
            {
                return None;
            }
            continue;
        }
        if !c.is_alphabetic() {
            continue;
        }
        let base = c.nfd().next().unwrap_or(c);
        let mut own = scripts_of(base).peekable();
        let Some(&first) = own.peek() else {
            continue;
        };
        if own.any(|s| known_scripts.contains(&s)) {
            return None;
        }
        foreign.push(ForeignLetter {
            at,
            letter: c.to_string(),
            script: first.short_name().to_string(),
        });
    }
    (!foreign.is_empty()).then_some(foreign)
}

impl Inventory {
    pub fn new<'a>(entries: impl IntoIterator<Item = &'a str>) -> Self {
        let mut inventory = Self::default();
        for entry in entries {
            for c in entry.nfd() {
                inventory.chars.insert(c);
                inventory.chars.extend(c.to_lowercase());
            }
        }
        // A letter several scripts share says nothing of which the language is written in, unless no letter does.
        inventory.scripts = inventory
            .chars
            .iter()
            .copied()
            .filter_map(sole_script)
            .collect();
        if inventory.scripts.is_empty() {
            let letters = inventory.chars.iter().filter(|c| c.is_alphabetic());
            inventory.scripts = letters.flat_map(|&c| scripts_of(c)).collect();
        }
        let mut by_skeleton: HashMap<String, Vec<char>> = HashMap::new();
        for &c in &inventory.chars {
            if c.is_alphabetic() && c.to_lowercase().eq(std::iter::once(c)) {
                by_skeleton
                    .entry(skeleton(&c.to_string()).collect())
                    .or_default()
                    .push(c);
            }
        }
        inventory.by_skeleton = by_skeleton;
        inventory
    }

    /// No letters known: nothing is ever foreign.
    pub fn is_empty(&self) -> bool {
        self.scripts.is_empty()
    }

    fn holds(&self, c: char) -> bool {
        self.chars.contains(&c) || c.to_lowercase().all(|l| self.chars.contains(&l))
    }

    fn standing(&self, c: char) -> Standing {
        if !c.is_alphabetic() || c.nfd().all(|d| self.holds(d)) {
            return Standing::Fine;
        }
        let base = c.nfd().next().unwrap_or(c);
        let mut own = scripts_of(base).peekable();
        let Some(&first) = own.peek() else {
            return Standing::Fine;
        };
        if let Some(matched) = own.find(|s| self.scripts.contains(s)) {
            Standing::SameScript(matched)
        } else {
            Standing::Foreign(first)
        }
    }

    /// The one inventory letter `c` has the same UTS #39 skeleton as, compared without case and given `c`'s case.
    fn look_alike(&self, c: char) -> Option<char> {
        let mut lower = c.to_lowercase();
        let (first, None) = (lower.next()?, lower.next()) else {
            return None;
        };
        let found = self
            .by_skeleton
            .get(&skeleton(&first.to_string()).collect::<String>())?;
        let [target] = found.as_slice() else {
            return None;
        };
        if c.is_uppercase() {
            let mut upper = target.to_uppercase();
            let (up, None) = (upper.next()?, upper.next()) else {
                return None;
            };
            return Some(up);
        }
        Some(*target)
    }

    /// The foreign letters of `sent`, as sent, each swapped for its look-alike where it has one.
    pub fn analyse(&self, sent: &str) -> Analysis {
        let mut analysis = Analysis::default();
        if self.is_empty() {
            analysis.encoding_defects = scan_encoding_defects(sent);
            analysis.mapped = sent.to_string();
            return analysis;
        }
        for (at, c) in sent.chars().enumerate() {
            if let Some(defect) = encoding_defect_at(at, c) {
                analysis.encoding_defects.push(defect);
                if c.is_alphabetic()
                    && scripts_of(c.nfd().next().unwrap_or(c)).any(|s| self.scripts.contains(&s))
                {
                    analysis.own_letters += 1;
                }
                analysis.mapped.push(c);
                continue;
            }
            let script = match self.standing(c) {
                Standing::Foreign(script) => script,
                Standing::SameScript(script) => {
                    analysis.own_letters += 1;
                    analysis.out_of_inventory.push(ForeignLetter {
                        at,
                        letter: c.to_string(),
                        script: script.short_name().to_string(),
                    });
                    analysis.mapped.push(c);
                    continue;
                }
                Standing::Fine => {
                    if c.is_alphabetic() && scripts_of(c.nfd().next().unwrap_or(c)).next().is_some()
                    {
                        analysis.own_letters += 1;
                    }
                    analysis.mapped.push(c);
                    continue;
                }
            };
            analysis.foreign_letters += 1;
            // A precomposed letter maps by its base and keeps its marks.
            let mut parts = c.nfd();
            let base = parts.next().unwrap_or(c);
            let marks: String = parts.collect();
            match self.look_alike(base) {
                Some(to) => {
                    let replacement: String = std::iter::once(to).chain(marks.chars()).collect();
                    analysis.changes.push(ScriptChange {
                        at,
                        from: c.to_string(),
                        to: replacement.nfc().collect(),
                        from_script: script.short_name().to_string(),
                        to_script: scripts_of(to)
                            .next()
                            .map_or_else(String::new, |s| s.short_name().to_string()),
                    });
                    analysis.mapped.push_str(&replacement);
                }
                None => {
                    analysis.unmapped.push(ForeignLetter {
                        at,
                        letter: c.to_string(),
                        script: script.short_name().to_string(),
                    });
                    analysis.mapped.push(c);
                }
            }
        }
        analysis
    }
}

#[cfg(test)]
#[path = "script_tests.rs"]
mod tests;
