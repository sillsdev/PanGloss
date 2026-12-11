//! The pins of one concrete morph sequence: which morpheme (and allomorph) sits at each position, how a candidate resolves into sequences, and whether an analysis honours them.

use pg_grammar_model::model::{AllomorphId, MorphemeId};

use super::super::ExpectedMorph;
use crate::WordAnalysis;

/// The most concrete sequences one candidate may expand to before the engine stops asking.
pub(in crate::why_not) const MAX_SEQUENCES: usize = 16;

/// One position of a concrete sequence: the morpheme and, when named, its allomorph.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Pin {
    pub morpheme: MorphemeId,
    pub allomorph: Option<AllomorphId>,
}

/// A candidate's positions after resolving every choice, in surface order.
pub(in crate::why_not) struct ResolvedSequence {
    pub pins: Vec<Pin>,
    pub choices: Vec<ExpectedMorph>,
}

/// The `(morpheme, allomorph)` pairs of an analysis in surface order, each allomorph once.
pub(super) fn analysis_sequence(a: &WordAnalysis) -> Vec<(u32, u32)> {
    let mut occurrences: Vec<_> = a.morph_occurrences.iter().collect();
    occurrences.sort_by_key(|o| o.order);
    let mut seen: Vec<u32> = Vec::new();
    let mut out = Vec::new();
    for o in occurrences {
        if !seen.contains(&o.allomorph_id) {
            seen.push(o.allomorph_id);
            out.push((o.morpheme_id, o.allomorph_id));
        }
    }
    out
}

/// A derivation honours the pins when morphemes, order and pinned allomorphs all agree.
pub(super) fn matches_pins(
    found: &[(u32, u32)],
    pins: &[Pin],
    root_index: usize,
    found_root: i32,
) -> bool {
    found.len() == pins.len()
        && found_root == root_index as i32
        && found.iter().zip(pins).all(|(&(m, a), pin)| {
            m == pin.morpheme.0 && pin.allomorph.is_none_or(|want| want.0 == a)
        })
}
