//! Which compound readings of a word only split a listed stem into its parts (#2120).

use pg_grammar_model::model::{AllomorphOwner, Grammar, LexEntryId};
use pg_snapshot::morphology::MorphType;

use crate::{MorphOccurrence, WordAnalysis};

/// The capability a host reads to tell "not a split" from "this build marks none".
pub const COMPOUND_SPLIT_CAPABILITY: &str = "compoundSplitMarks";

/// The member a marked reading carries: the entry id of the listed stem it splits.
pub const COMPOUND_SPLIT_FIELD: &str = "splitOfListedEntry";

/// How one reading is cut into stems and the morphs around them.
struct Cut<'a> {
    stems: usize,
    /// The first stem record.
    first: &'a MorphOccurrence,
    before: &'a [MorphOccurrence],
    after: &'a [MorphOccurrence],
    /// A non-stem record stands between the first and the last stem record.
    interior: bool,
}

/// For each reading, the entry id of the listed stem it splits, or `None`. A reading is marked when it has two or more
/// stems and another reading of the same word has one listed stem with equal part of speech, syntactic and MPR features,
/// and the same morphs before and after the stems. Of several such entries the smallest id is named.
pub fn listed_entry_splits(readings: &[WordAnalysis], grammar: &Grammar) -> Vec<Option<String>> {
    let cuts: Vec<Option<Cut<'_>>> = readings.iter().map(|r| cut(r, grammar)).collect();
    let listed: Vec<(&WordAnalysis, &Cut<'_>, String)> = readings
        .iter()
        .zip(&cuts)
        .filter_map(|(reading, cut)| {
            let cut = cut.as_ref().filter(|c| c.stems == 1 && !c.interior)?;
            Some((reading, cut, listed_entry(reading, cut.first, grammar)?))
        })
        .collect();
    readings
        .iter()
        .zip(&cuts)
        .map(|(reading, cut)| {
            let cut = cut.as_ref().filter(|c| c.stems > 1 && !reading.guessed)?;
            listed
                .iter()
                .filter(|(whole, whole_cut, _)| {
                    same_category(reading, whole)
                        && same_morphs(cut.before, whole_cut.before)
                        && same_morphs(cut.after, whole_cut.after)
                })
                .map(|(_, _, entry)| entry)
                .min()
                .cloned()
        })
        .collect()
}

fn same_category(a: &WordAnalysis, b: &WordAnalysis) -> bool {
    a.pos_id == b.pos_id && a.syn_fs == b.syn_fs && a.mpr == b.mpr
}

fn same_morphs(a: &[MorphOccurrence], b: &[MorphOccurrence]) -> bool {
    a.iter()
        .map(|m| (m.morpheme_id, m.allomorph_id))
        .eq(b.iter().map(|m| (m.morpheme_id, m.allomorph_id)))
}

fn cut<'a>(reading: &'a WordAnalysis, grammar: &Grammar) -> Option<Cut<'a>> {
    let records = &reading.morph_occurrences;
    let stem_at: Vec<usize> = (0..records.len())
        .filter(|&i| is_stem(&records[i], grammar))
        .collect();
    let (&first, &last) = (stem_at.first()?, stem_at.last()?);
    // The pieces of one stem that an infix cuts apart share an application.
    let stems = stem_at
        .iter()
        .enumerate()
        .filter(|&(n, &i)| {
            !stem_at[..n]
                .iter()
                .any(|&earlier| records[earlier].shares_application(&records[i]))
        })
        .count();
    Some(Cut {
        stems,
        first: &records[first],
        before: &records[..first],
        after: &records[last + 1..],
        interior: last - first + 1 != stem_at.len(),
    })
}

/// The lexical entry behind a grammar root record; `None` for a supplied or guessed root and for an affix.
fn root_entry(record: &MorphOccurrence, grammar: &Grammar) -> Option<LexEntryId> {
    match grammar.allomorph_owners.get(record.allomorph_id as usize)? {
        AllomorphOwner::Root(entry, _) => Some(*entry),
        AllomorphOwner::Affix(..) => None,
    }
}

/// A root that is not a clitic: a clitic on a word does not make the word a compound.
fn is_stem(record: &MorphOccurrence, grammar: &Grammar) -> bool {
    if record.allomorph_id == u32::MAX {
        return true;
    }
    root_entry(record, grammar)
        .and_then(|entry| grammar.entries.get(entry.0 as usize))
        .is_some_and(|entry| {
            !matches!(
                entry.lexeme_morph_type,
                Some(MorphType::Proclitic | MorphType::Enclitic | MorphType::Clitic)
            )
        })
}

/// The id of a listed stem as `morphOccurrences` names it; a guessed root is not listed.
fn listed_entry(
    reading: &WordAnalysis,
    stem: &MorphOccurrence,
    grammar: &Grammar,
) -> Option<String> {
    if reading.guessed {
        return None;
    }
    if stem.allomorph_id == u32::MAX {
        return reading.supplied_root.as_ref().map(|r| r.entry_id.clone());
    }
    let entry = grammar.entries.get(root_entry(stem, grammar)?.0 as usize)?;
    let owner = grammar
        .morphemes
        .get(entry.morpheme.0 as usize)
        .and_then(|info| info.owner.as_ref());
    Some(owner.map_or_else(|| entry.authored_id.clone(), |o| o.entry_guid.clone()))
}
