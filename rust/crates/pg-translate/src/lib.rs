//! What a parsed word means in English: pieces in, readings out.
//!
//! It knows the lexicon and its own [`Piece`]s, not the parser and not a session.

mod derive_realize;
pub mod diff;
pub mod gloss;
#[cfg(not(target_family = "wasm"))]
mod ir_export;
mod label_ops;
mod lexicon;
mod matching;
mod meaning_node;
mod names;
mod node_builder;
mod node_read;
mod provenance;
mod readings;
mod realize;
mod realize_helpers;
mod sense_pref;
mod sorted;
pub mod structured_gloss;
pub mod word_forms;
mod word_gloss;

pub use diff::{
    classify_readings, classify_translation, diff_translations, ChangeKind, DiffSummary,
    TranslationDiffReport, WordChange,
};
#[cfg(not(target_family = "wasm"))]
pub use ir_export::{name_fallback_ir_reading, IrPiece, IrReading};
pub use lexicon::{analysis_signature, is_english, IndexSize, Lexicon, Unavailable};
pub use names::name_fallback_reading;
pub use readings::{
    translate, translate_with_mode, translate_with_options, translate_word,
    translate_word_with_options, DropReason, Dropped, ErrorReason, ExplainPiece, ExplainTie,
    LeftOut, LeftOutReason, Marks, NotSaid, PieceOutcome, Reading, ReadingExplain, Source, TieKind,
    TranslateMode, Translation, Uncertain, Why,
};
pub use sense_pref::{SensePreference, TranslateOptions};
pub use structured_gloss::{
    parse_sense_glosses, parse_structured_gloss, SemanticGroupIndex, SenseGroupMember,
    StructuredGloss,
};

/// What a piece does in its word.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Stem,
    Derivational,
    Inflectional,
    /// An affix whose lexicon MSA is unclassified (`MoUnclassifiedAffixMsa`).
    Unclassified,
}

/// Where an affix is written: which of two neighbouring stems it belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Position {
    Prefix,
    Suffix,
}

/// One morpheme of one analysis.
#[derive(Debug, Clone, PartialEq)]
pub struct Piece {
    /// The entry that owns the morpheme; for a variant this is the variant, and the MSA names the main entry.
    pub entry: String,
    pub msa: String,
    /// The irregular-form type of a variant.
    pub infl_type: Option<String>,
    pub kind: Kind,
    /// For an affix, the side of its stem it is written on, when known.
    pub position: Option<Position>,
    /// Position in the word, in written order.
    pub place: usize,
    /// The words the literal reading prints for this piece instead of the lexicon's, for an irregular form.
    pub gloss: Option<String>,
    /// What tells one root without an entry, supplied or guessed, from another.
    pub root: Option<String>,
}

#[cfg(test)]
use lexicon::{LexEntry, Sense};
#[cfg(test)]
use readings::MAX_READINGS;

#[cfg(test)]
mod node_builder_tests;
#[cfg(test)]
mod phrase_tests;
#[cfg(test)]
mod sense_pref_tests;
#[cfg(test)]
mod slice4_tests;
#[cfg(test)]
mod tests;
