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

/// The `(morpheme, allomorph)` pairs of an analysis in surface order, collapsing only pieces of one application,
/// plus the root's index in that sequence (or `-1` when absent).
pub(super) fn analysis_sequence(a: &WordAnalysis) -> (Vec<(u32, u32)>, i32) {
    let mut occurrences: Vec<_> = a.morph_occurrences.iter().collect();
    occurrences.sort_by_key(|o| o.order);
    let mut seen: Vec<&crate::MorphOccurrence> = Vec::new();
    let mut out = Vec::new();
    for o in occurrences {
        let same_application = seen.iter().any(|prev| {
            if prev.application.is_some() || o.application.is_some() {
                prev.shares_application(o)
            } else {
                prev.allomorph_id == o.allomorph_id
            }
        });
        if !same_application {
            seen.push(o);
            out.push((o.morpheme_id, o.allomorph_id));
        }
    }
    let root_morpheme = usize::try_from(a.root_morpheme_index)
        .ok()
        .and_then(|i| a.morpheme_ids.get(i).copied());
    let root_index = root_morpheme
        .and_then(|root| out.iter().position(|&(m, _)| m == root))
        .map_or(-1, |i| i as i32);
    (out, root_index)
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
