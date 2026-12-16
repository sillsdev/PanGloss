//! Wrong-script look-alike letters: the inventory, and the inventory letter each foreign letter looks like.

use std::collections::{HashMap, HashSet};

use serde::Serialize;
use unicode_normalization::UnicodeNormalization;
use unicode_script::{Script, UnicodeScript};
use unicode_security::confusable_detection::skeleton;

use crate::Session;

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

/// A letter outside the inventory, in a script the inventory does not use, that has no single inventory look-alike (it looks like none, or like several).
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
pub(crate) struct Analysis {
    /// The look-alike swaps, in word order.
    pub(crate) changes: Vec<ScriptChange>,
    /// The foreign letters with no look-alike.
    pub(crate) unmapped: Vec<ForeignLetter>,
    /// The word as sent with the swaps made, otherwise as sent.
    pub(crate) mapped: String,
    /// Letters of a script the inventory uses (in it or not): the word is not wholly another script while any exist.
    own_letters: usize,
    /// Letters of a script the inventory does not use.
    foreign_letters: usize,
}

impl Analysis {
    /// Whether the swaps make a candidate repair: at least one, and no foreign letter left.
    pub(crate) fn has_candidate_fix(&self) -> bool {
        !self.changes.is_empty() && self.unmapped.is_empty()
    }

    /// Whether every letter is of a script the inventory lacks and one has no look-alike; Common and Inherited characters are not letters.
    pub(crate) fn wholly_other_script(&self) -> bool {
        self.foreign_letters > 0 && self.own_letters == 0 && !self.unmapped.is_empty()
    }

    /// The repair, once the grammar has accepted the mapped word.
    pub(crate) fn into_fix(self) -> ScriptFix {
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
    /// Outside the inventory but in a script it uses: a same-script look-alike or a typo, never flagged here.
    SameScript,
    Foreign(Script),
}

/// The language's letters, lowercase NFD, and the scripts they are written in.
#[derive(Debug, Default)]
pub(crate) struct Inventory {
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

/// The text elements the inventory and the edit alphabet share.
pub(crate) fn entries(session: &Session) -> Vec<&str> {
    let mut entries: Vec<&str> = Vec::new();
    for table in &session.grammar().char_tables {
        for (_, def) in table.iter() {
            if def.kind() == pg_grammar::chardef::CharDefKind::Segment {
                entries.extend(def.representations_nfd().iter().map(String::as_str));
            }
        }
    }
    entries.extend(
        session
            .trace_metadata()
            .exemplar_characters
            .iter()
            .map(String::as_str),
    );
    entries
}

/// The spellings the grammar itself stores: every root allomorph and every inserted affix shape, as written.
pub(crate) fn lexicon_forms(session: &Session) -> Vec<&str> {
    use pg_grammar::model::{MorphRuleDef, OutputAction};
    let grammar = session.grammar();
    let mut forms: Vec<&str> = grammar
        .entries
        .iter()
        .flat_map(|e| e.allomorphs.iter().map(|a| a.shape.text.as_str()))
        .collect();
    for rule in &grammar.mrules {
        if let MorphRuleDef::AffixProcess(affix) = rule {
            for sub in &affix.allomorphs {
                for action in &sub.rhs {
                    if let OutputAction::InsertSegments { shape, .. } = action {
                        forms.push(shape.text.as_str());
                    }
                }
            }
        }
    }
    forms
}

impl Inventory {
    pub(crate) fn of(session: &Session) -> Self {
        Self::new(entries(session))
    }

    pub(crate) fn new<'a>(entries: impl IntoIterator<Item = &'a str>) -> Self {
        let mut inventory = Self::default();
        for entry in entries {
            for c in entry.nfd() {
                inventory.chars.insert(c);
                inventory.chars.extend(c.to_lowercase());
            }
        }
        for &c in &inventory.chars {
            if c.is_alphabetic() {
                inventory.scripts.extend(scripts_of(c));
            }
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
    pub(crate) fn is_empty(&self) -> bool {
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
        if own.any(|s| self.scripts.contains(&s)) {
            Standing::SameScript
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
    pub(crate) fn analyse(&self, sent: &str) -> Analysis {
        let mut analysis = Analysis::default();
        if self.is_empty() {
            analysis.mapped = sent.to_string();
            return analysis;
        }
        for (at, c) in sent.chars().enumerate() {
            let script = match self.standing(c) {
                Standing::Foreign(script) => script,
                Standing::SameScript => {
                    analysis.own_letters += 1;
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
