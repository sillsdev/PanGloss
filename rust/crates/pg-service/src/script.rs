//! Bridge from [`Session`] grammar tables to [`pg_analyzer::script`].

use std::ops::Deref;

pub use pg_analyzer::script::{
    foreign_if_wholly_other_script, scan_encoding_defects, scripts_from_bcp47, Analysis,
    EncodingDefect, EncodingDefectKind, ForeignLetter, ScriptChange, ScriptFix,
};

use crate::Session;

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
