//! The pins of one concrete morph sequence: which morpheme (and allomorph) sits at each position, how a candidate resolves into sequences, and whether an analysis honours them.

use pg_grammar_model::model::{AllomorphId, MorphemeId};

use super::super::ExpectedMorph;
use crate::WordAnalysis;

/// The most concrete sequences one candidate may expand to before the engine stops asking.
pub(in crate::why_not) const MAX_SEQUENCES: usize = 16;

/// One position of a concrete sequence: the morpheme and, when non-empty, its allowed compiled allomorphs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Pin {
    pub morpheme: MorphemeId,
    pub allomorphs: Vec<AllomorphId>,
}

impl Pin {
    pub(crate) fn allows_allomorph(&self, id: AllomorphId) -> bool {
        self.allomorphs.is_empty() || self.allomorphs.contains(&id)
    }

    pub(crate) fn single_allomorph(&self) -> Option<AllomorphId> {
        match self.allomorphs.as_slice() {
            [one] => Some(*one),
            _ => None,
        }
    }
}

/// A candidate's positions after resolving every choice, in surface order.
pub(in crate::why_not) struct ResolvedSequence {
    pub pins: Vec<Pin>,
    pub choices: Vec<ExpectedMorph>,
}

/// The `(morpheme, allomorph)` pairs of an analysis in surface order, grouped as `Word::applications_in_morph_order` groups them,
/// plus the root's index in that sequence (or `-1` when absent).
pub(super) fn analysis_sequence(a: &WordAnalysis) -> (Vec<(u32, u32)>, i32) {
    let mut occurrences: Vec<_> = a.morph_occurrences.iter().collect();
    occurrences.sort_by_key(|o| o.order);
    let mut seen: Vec<&crate::MorphOccurrence> = Vec::new();
    let mut out = Vec::new();
    for o in occurrences {
        // Not `shares_application`: a subsumed piece of a split morph still belongs to it.
        let same_application = seen.iter().any(|prev| {
            prev.allomorph_id == o.allomorph_id
                && o.application.is_some()
                && prev.application == o.application
        });
        if !same_application {
            seen.push(o);
            let (m, allo) = match a.guessed_pattern {
                Some(p) if o.morpheme_id == MorphemeId::GUESSED.0 => {
                    (p.morpheme_id, p.allomorph_id)
                }
                _ => (o.morpheme_id, o.allomorph_id),
            };
            out.push((m, allo));
        }
    }
    let root_morpheme = usize::try_from(a.root_morpheme_index)
        .ok()
        .and_then(|i| a.morpheme_ids.get(i).copied());
    let root_allomorph = usize::try_from(a.root_morpheme_index).ok().and_then(|idx| {
        let mut dedup = Vec::new();
        for &o in &seen {
            if !dedup.iter().any(|&(a, _)| a == o.allomorph_id) {
                dedup.push((o.allomorph_id, o.morpheme_id));
            }
        }
        dedup.get(idx).map(|&(a, _)| a)
    });
    // Prefer the primary (head) root (`application == Some(0)`), then exact `(morpheme, allomorph)`, then `morpheme`.
    let root_index = root_morpheme
        .and_then(|root_m| {
            seen.iter()
                .position(|o| {
                    o.morpheme_id == root_m
                        && root_allomorph.is_none_or(|root_a| o.allomorph_id == root_a)
                        && o.application == Some(0)
                })
                .or_else(|| {
                    root_allomorph.and_then(|root_a| {
                        seen.iter()
                            .position(|o| o.morpheme_id == root_m && o.allomorph_id == root_a)
                    })
                })
                .or_else(|| seen.iter().position(|o| o.morpheme_id == root_m))
        })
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
        && found
            .iter()
            .zip(pins)
            .all(|(&(m, a), pin)| m == pin.morpheme.0 && pin.allows_allomorph(AllomorphId(a)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AnalysisProvenance, MorphOccurrence};
    use pg_featstruct::FeatureStruct;
    use pg_grammar_model::model::MprSet;

    fn analysis_with(
        morpheme_ids: Vec<u32>,
        root_morpheme_index: i32,
        morph_occurrences: Vec<MorphOccurrence>,
    ) -> WordAnalysis {
        WordAnalysis {
            morpheme_ids,
            morph_occurrences,
            root_morpheme_index,
            pos_id: None,
            syn_fs: FeatureStruct::EMPTY,
            mpr: MprSet::EMPTY,
            guessed: false,
            guessed_string: None,
            guessed_pattern: None,
            provenance: AnalysisProvenance::Grammar,
            supplied_root: None,
            morpheme_roots: Vec::new(),
            compound_plan: None,
        }
    }

    #[test]
    fn analysis_sequence_counts_a_subsumed_piece_with_its_split_root() {
        let piece = |order, allomorph_id, application, subsumed| MorphOccurrence {
            allomorph_id,
            morpheme_id: allomorph_id,
            order,
            application: Some(application),
            subsumed,
        };
        let split = analysis_with(
            vec![7, 9],
            0,
            vec![
                piece(0, 7, 0, Some(true)),
                piece(1, 9, 1, None),
                piece(2, 7, 0, None),
            ],
        );
        assert_eq!(analysis_sequence(&split), (vec![(7, 7), (9, 9)], 0));
    }

    #[test]
    fn analysis_sequence_picks_head_root_in_right_headed_same_morpheme_compound() {
        // Repeated same allomorph, right-headed: non-head has application=1, head has application=0.
        let same_allo = analysis_with(
            vec![3],
            0,
            vec![
                MorphOccurrence {
                    allomorph_id: 7,
                    morpheme_id: 3,
                    order: 0,
                    application: Some(1),
                    subsumed: None,
                },
                MorphOccurrence {
                    allomorph_id: 7,
                    morpheme_id: 3,
                    order: 1,
                    application: Some(0),
                    subsumed: None,
                },
            ],
        );
        let (seq, root_idx) = analysis_sequence(&same_allo);
        assert_eq!(seq, vec![(3, 7), (3, 7)]);
        assert_eq!(
            root_idx, 1,
            "head root at application=0 must win over non-head"
        );

        // Two distinct allomorphs of one morpheme, right-headed (with and without application ids).
        for (app_nh, app_h) in [(Some(1), Some(0)), (None, None)] {
            let two_allos = analysis_with(
                vec![3, 3],
                1,
                vec![
                    MorphOccurrence {
                        allomorph_id: 1,
                        morpheme_id: 3,
                        order: 0,
                        application: app_nh,
                        subsumed: None,
                    },
                    MorphOccurrence {
                        allomorph_id: 2,
                        morpheme_id: 3,
                        order: 1,
                        application: app_h,
                        subsumed: None,
                    },
                ],
            );
            let (seq, root_idx) = analysis_sequence(&two_allos);
            assert_eq!(seq, vec![(3, 1), (3, 2)]);
            assert_eq!(
                root_idx, 1,
                "right-headed allomorph pair must keep root_index=1 (apps={app_nh:?}/{app_h:?})"
            );
        }
    }
}
