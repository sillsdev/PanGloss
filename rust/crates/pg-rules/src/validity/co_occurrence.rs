use crate::trace::{RejectionEvidence, TraceObject};
use pg_grammar_model::model::{
    AllomorphCoOccurrenceRuleDef, AllomorphId, CoOccurrenceAdjacency, Grammar,
    MorphemeCoOccurrenceRuleDef, MorphemeId,
};

/// Generic co-occurrence walk; `others` is consumed left-to-right, positionally, not as a set.
fn co_occurs<T: Copy + PartialEq>(
    key: T,
    others: &[T],
    adjacency: CoOccurrenceAdjacency,
    morph_list: &[T],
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
            for i in 0..morph_list.len() {
                let cur = morph_list[i];
                if key == cur {
                    break;
                }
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
            for i in (0..morph_list.len()).rev() {
                let cur = morph_list[i];
                if key == cur {
                    break;
                }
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

/// `require` passes iff `co_occurs`; `exclude` passes iff it does not.
fn co_occurrence_rule_ok<T: Copy + PartialEq>(
    require: bool,
    key: T,
    others: &[T],
    adjacency: CoOccurrenceAdjacency,
    morph_list: &[T],
) -> bool {
    let co = co_occurs(key, others, adjacency, morph_list);
    if require {
        co
    } else {
        !co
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
