//! Bridge from [`Session`] grammar tables to [`pg_analyzer::script`].

use std::ops::Deref;

use unicode_normalization::char::is_combining_mark;
use unicode_script::{Script, UnicodeScript};

pub use pg_analyzer::script::{
    foreign_if_wholly_other_script, scan_encoding_defects, Analysis, EncodingDefect,
    EncodingDefectKind, ForeignLetter, ScriptChange, ScriptFix,
};

use crate::Session;

/// Whether `ch` is a combining mark (dependent vowel sign, virama/pulli, etc.) in one of the
/// 10 South Asian Indic scripts, where such marks are phonemic rather than optional diacritics.
pub(crate) fn is_indic_mark(ch: char) -> bool {
    is_combining_mark(ch)
        && matches!(
            ch.script(),
            Script::Devanagari
                | Script::Bengali
                | Script::Gurmukhi
                | Script::Gujarati
                | Script::Oriya
                | Script::Tamil
                | Script::Telugu
                | Script::Kannada
                | Script::Malayalam
                | Script::Sinhala
        )
}

/// Wrapper around [`pg_analyzer::script::Inventory`] attaching `Session` slot construction.
#[derive(Debug, Default)]
#[repr(transparent)]
pub(crate) struct Inventory(pg_analyzer::script::Inventory);

impl Inventory {
    pub(crate) fn of_slot(session: &Session, slot_idx: usize) -> Self {
        Self(pg_analyzer::script::Inventory::new(entries_of(
            session, slot_idx,
        )))
    }
}

impl Deref for Inventory {
    type Target = pg_analyzer::script::Inventory;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

/// The text elements the inventory and the edit alphabet share.
pub(crate) fn entries_of(session: &Session, slot_idx: usize) -> Vec<&str> {
    let mut entries: Vec<&str> = Vec::new();
    for table in &session.grammar_of(slot_idx).char_tables {
        for (_, def) in table.iter() {
            if def.kind() == pg_grammar::chardef::CharDefKind::Segment {
                entries.extend(def.representations_nfd().iter().map(String::as_str));
            }
        }
    }
    entries.extend(
        session
            .trace_metadata_of(slot_idx)
            .exemplar_characters
            .iter()
            .map(String::as_str),
    );
    entries
}

/// The spellings the grammar itself stores: every root allomorph and every inserted affix shape, as written.
pub(crate) fn lexicon_forms_of(session: &Session, slot_idx: usize) -> Vec<&str> {
    use pg_grammar::model::{MorphRuleDef, OutputAction};
    let grammar = session.grammar_of(slot_idx);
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
