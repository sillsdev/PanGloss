//! What a parsed word means in English: pieces in, readings out.
//!
//! It knows the lexicon and its own [`Piece`]s, not the parser and not a session.

mod lexicon;
mod matching;
mod readings;

pub use lexicon::{IndexSize, LexEntry, Lexicon, Sense, Unavailable};
pub use readings::{
    translate, NotSaid, Reading, Source, Translation, Uncertain, Why, MAX_READINGS,
};

/// What a piece does in its word.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Stem,
    Derivational,
    Inflectional,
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
    /// Position in the word, in written order.
    pub place: usize,
    /// The words the literal reading prints for this piece instead of the lexicon's, for an irregular form.
    pub gloss: Option<String>,
}

#[cfg(test)]
mod project_tests;
#[cfg(test)]
mod tests;
