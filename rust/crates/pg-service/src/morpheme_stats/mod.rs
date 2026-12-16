//! Morpheme and group counts of texts (#1338): how often each morpheme, part of speech, inflection class,
//! stem class, affix slot and exception feature of a grammar occurs.
//!
//! Every distinct word is parsed once, however often it occurs. A word with several distinct readings splits its
//! count equally over them, in integer units of `1 / SPLIT_SCALE`, and the count of words with one reading is kept
//! beside it. Words the grammar does not analyse add to no row; `totals` says how many there were. Counts are
//! integers, so the document is the same bytes at any thread count, and the counts of two sets of texts add.
//! The module holds no cache: a word is parsed, counted and forgotten.

mod count;
mod document;
mod inventory;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;

use pg_analyzer::{segment_words, Joining};
use unicode_normalization::UnicodeNormalization;

pub use document::{
    Counts, GroupRow, MorphemeRow, MorphemeStats, Totals, SCHEMA, SCHEMA_VERSION, SPLIT_SCALE,
};

use crate::Session;

/// Counts the morphemes and groups of `texts`, each a separate text, on `threads` threads. Words are the
/// word-forming runs of the session's own writing system, in NFC.
pub fn count_texts<S: AsRef<str>>(
    session: &Session,
    texts: &[S],
    threads: usize,
) -> Result<MorphemeStats, String> {
    let inventory = inventory::Inventory::of(session.grammar())?;
    let (_, profile) = session
        .segmentation_profile(None)
        .map_err(|error| error.message)?;
    let mut words: BTreeMap<String, count::Occurrences> = BTreeMap::new();
    for (index, text) in texts.iter().enumerate() {
        let mut here: BTreeMap<String, u64> = BTreeMap::new();
        for occurrence in segment_words(text.as_ref(), profile, Joining::Joiners) {
            *here.entry(occurrence.text.nfc().collect()).or_default() += 1;
        }
        for (word, tokens) in here {
            words.entry(word).or_default().push((index, tokens));
        }
    }
    Ok(count::count_words(
        session,
        &inventory,
        &words,
        texts.len() as u64,
        threads,
    ))
}
