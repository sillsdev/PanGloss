use crate::trace::{RejectionEvidence, TraceObject};
use pg_grammar_model::model::{
    AllomorphCoOccurrenceRuleDef, AllomorphId, CoOccurrenceAdjacency, Grammar,
    MorphemeCoOccurrenceRuleDef, MorphemeId,
};

/// Whether `others` stand around the occurrence of `key` at `anchor`; consumed positionally, not as a set.
fn co_occurs<T: Copy + PartialEq>(
    key: T,
    others: &[T],
    adjacency: CoOccurrenceAdjacency,
    morph_list: &[T],
    anchor: Option<usize>,
) -> bool {
    let mut rest: Vec<T> = others.to_vec();
    match adjacency {
        CoOccurrenceAdjacency::Anywhere => {
            for &cur in morph_list {
                if let Some(pos) = rest.iter().position(|&o| o == cur) {
                    rest.remove(pos);
                }
            }
        }
        CoOccurrenceAdjacency::SomewhereToLeft | CoOccurrenceAdjacency::AdjacentToLeft => {
            for i in 0..anchor.unwrap_or(morph_list.len()) {
                let cur = morph_list[i];
                if !rest.is_empty() && rest[0] == cur {
                    if adjacency == CoOccurrenceAdjacency::AdjacentToLeft {
                        if i == morph_list.len() - 1 {
                            return false;
                        }
                        let next = morph_list[i + 1];
                        if rest.len() > 1 {
                            if rest[1] != next {
                                return false;
                            }
                        } else if key != next {
                            return false;
                        }
                    }
                    rest.remove(0);
                }
            }
        }
        CoOccurrenceAdjacency::SomewhereToRight | CoOccurrenceAdjacency::AdjacentToRight => {
            for i in (anchor.map_or(0, |a| a + 1)..morph_list.len()).rev() {
                let cur = morph_list[i];
                if !rest.is_empty() && *rest.last().unwrap() == cur {
                    if adjacency == CoOccurrenceAdjacency::AdjacentToRight {
                        if i == 0 {
                            return false;
                        }
                        let prev = morph_list[i - 1];
                        if rest.len() > 1 {
                            if rest[rest.len() - 2] != prev {
                                return false;
                            }
                        } else if key != prev {
                            return false;
                        }
                    }
                    rest.pop();
                }
            }
        }
    }
    rest.is_empty()
}

/// Whether `others` stand contiguously, in order, right beside the key at `anchor`.
fn stands_beside<T: Copy + PartialEq>(
    others: &[T],
    adjacency: CoOccurrenceAdjacency,
    morph_list: &[T],
    anchor: usize,
) -> bool {
    let start = match adjacency {
        CoOccurrenceAdjacency::AdjacentToLeft => anchor.checked_sub(others.len()),
        _ => Some(anchor + 1),
    };
    start.and_then(|s| morph_list.get(s..s + others.len())) == Some(others)
}

/// An `exclude` rule fails if any occurrence of `key` has `others` around it (gh-2091, unlike C#); a `require` rule is judged, as in C#, at the first occurrence met in scan direction.
fn co_occurrence_rule_ok<T: Copy + PartialEq>(
    require: bool,
    key: T,
    others: &[T],
    adjacency: CoOccurrenceAdjacency,
    morph_list: &[T],
) -> bool {
    let at = |anchor| co_occurs(key, others, adjacency, morph_list, anchor);
    let mut occurrences = (0..morph_list.len()).filter(|&i| morph_list[i] == key);
    if require {
        let anchor = match adjacency {
            CoOccurrenceAdjacency::SomewhereToRight | CoOccurrenceAdjacency::AdjacentToRight => {
                occurrences.next_back()
            }
            _ => occurrences.next(),
        };
        at(anchor)
    } else {
        // Not `co_occurs` when adjacent: it takes the first matching other in scan order, which need not be the near one.
        let around = |i| match adjacency {
            CoOccurrenceAdjacency::AdjacentToLeft | CoOccurrenceAdjacency::AdjacentToRight => {
                stands_beside(others, adjacency, morph_list, i)
            }
            _ => at(Some(i)),
        };
        match occurrences.next() {
            None => !at(None),
            Some(first) => !around(first) && !occurrences.any(around),
        }
    }
}

/// Every rule in `rules` must pass against `key`.
fn morpheme_co_occurrence_rules_ok(
    rules: &[MorphemeCoOccurrenceRuleDef],
    key: MorphemeId,
    morph_list_morphemes: &[MorphemeId],
) -> bool {
    first_failed_morpheme_co_occurrence_rule(rules, key, morph_list_morphemes).is_none()
}

/// Preserve the first failed rule from the ordered validity traversal.
pub(super) fn first_failed_morpheme_co_occurrence_rule(
    rules: &[MorphemeCoOccurrenceRuleDef],
    key: MorphemeId,
    morph_list_morphemes: &[MorphemeId],
) -> Option<usize> {
    rules.iter().position(|rule| {
        !co_occurrence_rule_ok(
            rule.require,
            key,
            &rule.others,
            rule.adjacency,
            morph_list_morphemes,
        )
    })
}

pub(super) fn morpheme_co_occurrence_evidence(
    rules: &[MorphemeCoOccurrenceRuleDef],
    rule_index: usize,
    object: MorphemeId,
    constraint_owner: MorphemeId,
    actual: &[MorphemeId],
) -> RejectionEvidence {
    let rule = &rules[rule_index];
    RejectionEvidence::CoOccurrence {
        object: TraceObject::Morpheme(object),
        constraint_owner: TraceObject::Morpheme(constraint_owner),
        rule_index,
        require: rule.require,
        adjacency: rule.adjacency,
        others: rule
            .others
            .iter()
            .copied()
            .map(TraceObject::Morpheme)
            .collect(),
        actual: actual.iter().copied().map(TraceObject::Morpheme).collect(),
    }
}

/// Every `MorphemeCoOccurrenceRule` attached to `morpheme` must pass.
pub(super) fn morpheme_co_occurrence_ok(
    g: &Grammar,
    morpheme: MorphemeId,
    morph_list_morphemes: &[MorphemeId],
) -> bool {
    morpheme_co_occurrence_rules_ok(
        &g.morphemes[morpheme.0 as usize].co_occurrence,
        morpheme,
        morph_list_morphemes,
    )
}

/// Whether `morphemes` satisfies every morpheme's own co-occurrence rules.
pub fn candidate_morpheme_co_occurrence_ok(g: &Grammar, morphemes: &[MorphemeId]) -> bool {
    morphemes
        .iter()
        .all(|&m| morpheme_co_occurrence_ok(g, m, morphemes))
}

/// Every rule in `rules` must pass against `key`.
pub(super) fn allomorph_co_occurrence_ok(
    rules: &[AllomorphCoOccurrenceRuleDef],
    key: AllomorphId,
    morph_list_allomorphs: &[AllomorphId],
) -> bool {
    first_failed_allomorph_co_occurrence_rule(rules, key, morph_list_allomorphs).is_none()
}

/// Same single-pass result for allomorph-level constraints.
pub(super) fn first_failed_allomorph_co_occurrence_rule(
    rules: &[AllomorphCoOccurrenceRuleDef],
    key: AllomorphId,
    morph_list_allomorphs: &[AllomorphId],
) -> Option<usize> {
    rules.iter().position(|rule| {
        !co_occurrence_rule_ok(
            rule.require,
            key,
            &rule.others,
            rule.adjacency,
            morph_list_allomorphs,
        )
    })
}

pub(super) fn allomorph_co_occurrence_evidence(
    rules: &[AllomorphCoOccurrenceRuleDef],
    rule_index: usize,
    object: AllomorphId,
    constraint_owner: AllomorphId,
    actual: &[AllomorphId],
) -> RejectionEvidence {
    let rule = &rules[rule_index];
    RejectionEvidence::CoOccurrence {
        object: TraceObject::Allomorph(object),
        constraint_owner: TraceObject::Allomorph(constraint_owner),
        rule_index,
        require: rule.require,
        adjacency: rule.adjacency,
        others: rule
            .others
            .iter()
            .copied()
            .map(TraceObject::Allomorph)
            .collect(),
        actual: actual.iter().copied().map(TraceObject::Allomorph).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use CoOccurrenceAdjacency::{
        AdjacentToLeft, AdjacentToRight, Anywhere, SomewhereToLeft, SomewhereToRight,
    };

    const KEY: u32 = 1;
    const OTHER: u32 = 2;
    const FILL: u32 = 3;

    fn excluded(adjacency: CoOccurrenceAdjacency, list: &[u32]) -> bool {
        !co_occurrence_rule_ok(false, KEY, &[OTHER], adjacency, list)
    }

    #[test]
    fn exclude_is_checked_at_every_occurrence_of_the_key() {
        // The other stands beside only one of the two keys.
        assert!(excluded(AdjacentToLeft, &[KEY, OTHER, KEY]));
        assert!(excluded(SomewhereToLeft, &[KEY, OTHER, KEY]));
        assert!(excluded(AdjacentToRight, &[KEY, OTHER, KEY]));
        assert!(excluded(SomewhereToRight, &[KEY, OTHER, KEY]));
        assert!(excluded(Anywhere, &[KEY, OTHER, KEY]));
        assert!(excluded(SomewhereToLeft, &[KEY, OTHER, FILL, KEY]));
        assert!(excluded(SomewhereToRight, &[KEY, FILL, OTHER, KEY]));
        assert!(!excluded(AdjacentToLeft, &[KEY, OTHER, FILL, KEY]));
        assert!(!excluded(AdjacentToRight, &[KEY, FILL, OTHER, KEY]));
        assert!(!excluded(SomewhereToLeft, &[KEY, FILL, KEY]));
        assert!(!excluded(SomewhereToRight, &[KEY, FILL, KEY]));
    }

    #[test]
    fn a_nearer_other_does_not_hide_behind_a_farther_one() {
        assert!(excluded(AdjacentToRight, &[KEY, OTHER, FILL, OTHER]));
        assert!(excluded(AdjacentToLeft, &[OTHER, FILL, OTHER, KEY]));
    }

    #[test]
    fn several_others_stand_contiguously_in_order_beside_the_key() {
        let excluded = |adjacency, list: &[u32]| {
            !co_occurrence_rule_ok(false, KEY, &[OTHER, 4], adjacency, list)
        };
        assert!(excluded(AdjacentToRight, &[KEY, OTHER, 4]));
        assert!(excluded(AdjacentToLeft, &[OTHER, 4, KEY]));
        assert!(!excluded(AdjacentToRight, &[KEY, 4, OTHER]));
        assert!(!excluded(AdjacentToLeft, &[4, OTHER, KEY]));
        assert!(!excluded(AdjacentToRight, &[KEY, OTHER]));
        assert!(!excluded(AdjacentToLeft, &[4, KEY]));
    }

    #[test]
    fn a_single_key_keeps_its_side() {
        assert!(excluded(AdjacentToLeft, &[OTHER, KEY]));
        assert!(!excluded(AdjacentToLeft, &[KEY, OTHER]));
        assert!(excluded(AdjacentToRight, &[KEY, OTHER]));
        assert!(!excluded(AdjacentToRight, &[OTHER, KEY]));
        assert!(!excluded(SomewhereToLeft, &[KEY, OTHER]));
        assert!(!excluded(SomewhereToRight, &[OTHER, KEY]));
    }

    #[test]
    fn require_is_still_judged_at_the_first_occurrence_in_scan_direction() {
        let required =
            |adjacency, list: &[u32]| co_occurrence_rule_ok(true, KEY, &[OTHER], adjacency, list);
        assert!(!required(SomewhereToLeft, &[KEY, OTHER, KEY]));
        assert!(!required(SomewhereToRight, &[KEY, OTHER, KEY]));
        assert!(required(SomewhereToLeft, &[OTHER, KEY, KEY]));
        assert!(required(SomewhereToRight, &[KEY, KEY, OTHER]));
    }
}
