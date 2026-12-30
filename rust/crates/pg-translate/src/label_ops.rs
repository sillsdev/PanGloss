//! Direct parsing of Leipzig and FieldWorks gloss labels into `SemOp` vectors.

use pg_grammar_model::sem_op::{
    SemAspect, SemCase, SemClusivity, SemConcord, SemDegree, SemDerivOp, SemGender, SemMood,
    SemNumber, SemOp, SemPerson, SemRole, SemTense, SemVoiceFocus,
};

use crate::meaning_node::PosCat;

const WORDS: [&str; 8] = ["all", "pass", "ins", "com", "abs", "cont", "comp", "perf"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    Who,
    Whom,
    Owner,
}

impl Role {
    fn sem_role(self) -> SemRole {
        match self {
            Self::Who => SemRole::Who,
            Self::Whom => SemRole::Whom,
            Self::Owner => SemRole::Owner,
        }
    }
}

struct PersonGroup {
    person: SemPerson,
    number: Option<SemNumber>,
    gender: Option<SemGender>,
    clusivity: Option<SemClusivity>,
    role: Option<Role>,
}

#[derive(Clone, Copy)]
enum Item {
    Person(usize),
    Role(Role, bool),
    Other,
}

/// Parses a single gloss label string into `SemOp`s for `pos`, returning `None` if unknown or ill-formed.
pub(crate) fn parse_label(gloss: &str, pos: Option<PosCat>) -> Option<Vec<SemOp>> {
    let mut ops: Vec<SemOp> = Vec::new();
    let mut displaced: Vec<(usize, DisplacedFeat)> = Vec::new();
    let mut groups: Vec<PersonGroup> = Vec::new();
    let mut items: Vec<Item> = Vec::new();
    let mut loose_number: Option<SemNumber> = None;
    let mut loose_clusivity: Option<SemClusivity> = None;
    let mut saw_class = false;
    let mut any = false;
    let mut parts = gloss
        .split(['.', '-', '_', ':', ' ', '+'])
        .filter(|part| !part.is_empty())
        .peekable();
    let alone = parts.clone().count() == 1;

    while let Some(part) = parts.next() {
        any = true;
        let upper = part.to_ascii_uppercase();
        let word = WORDS.iter().any(|w| part.eq_ignore_ascii_case(w));
        let lower = part == part.to_ascii_lowercase();
        if part != upper && (part.len() == 1 || (word && (alone || lower))) {
            return None;
        }
        let digits = upper.len() - upper.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        if digits > 0 {
            let (num_str, rest_raw) = upper.split_at(digits);
            let rest = rest_raw.trim_start_matches('/');
            let person = match num_str {
                "1" => Some(SemPerson::First),
                "2" => Some(SemPerson::Second),
                "3" => Some(SemPerson::Third),
                _ => None,
            };
            let written = match rest {
                "" => {
                    alone
                        || parts
                            .peek()
                            .is_some_and(|n| is_personal(&n.to_ascii_uppercase()))
                }
                rest => is_personal(rest),
            };
            let after_third = matches!(
                items.last(),
                Some(&Item::Person(at)) if groups[at].person == SemPerson::Third
            );
            if let Some(person) = person.filter(|_| written) {
                items.push(Item::Person(groups.len()));
                groups.push(PersonGroup {
                    person,
                    number: None,
                    gender: None,
                    clusivity: None,
                    role: None,
                });
                if !rest.is_empty() {
                    attach_beside(
                        &mut groups,
                        &mut loose_number,
                        &mut loose_clusivity,
                        &mut ops,
                        &mut displaced,
                        rest,
                    );
                }
            } else if rest.is_empty() && groups.is_empty() && loose_number.is_some() {
                saw_class = true;
            } else if !(rest.is_empty() && after_third) {
                return None;
            }
            continue;
        }
        let tok = upper.as_str();
        // On verbs, POSS (possibility) and LOC (locative voice) are not nominal possessive/locative.
        if pos == Some(PosCat::Verb) && matches!(tok, "POSS" | "LOC") {
            return None;
        }
        let role = match tok {
            "SBJ" | "SUBJ" => Some((Role::Who, false)),
            "OBJ" => Some((Role::Whom, false)),
            "POSS" => Some((Role::Owner, false)),
            "S" | "A" => Some((Role::Who, true)),
            "O" | "P" => Some((Role::Whom, true)),
            _ => None,
        };
        if let Some((role, single_letter)) = role {
            items.push(Item::Role(role, single_letter));
            continue;
        }
        if attach_beside(
            &mut groups,
            &mut loose_number,
            &mut loose_clusivity,
            &mut ops,
            &mut displaced,
            tok,
        ) {
            continue;
        }
        items.push(Item::Other);
        match tok {
            "Q" => ops.push(SemOp::Question),
            _ => match simple_op(tok) {
                Some(op) => ops.push(op),
                None if tok.starts_with("CL") || tok.starts_with("NC") => return None,
                None if tok.len() == 1 => saw_class = true,
                None => return None,
            },
        }
    }

    if groups.is_empty() {
        let before = items.len();
        items.retain(|item| !matches!(item, Item::Role(_, true)));
        saw_class |= items.len() < before;
    } else if saw_class {
        return None;
    }
    if !any || (saw_class && loose_number.is_none()) {
        return None;
    }
    if saw_class {
        ops.push(SemOp::Concord {
            kind: SemConcord::NounClass,
        });
    }
    if groups.is_empty() {
        let mut roles = items.iter().filter_map(|item| match item {
            Item::Role(role, _) => Some(*role),
            _ => None,
        });
        if let Some(first) = roles.next() {
            let owner_only = first == Role::Owner && roles.all(|r| r == Role::Owner);
            if !owner_only || loose_number.is_some() {
                return None;
            }
            ops.push(SemOp::Case {
                value: SemCase::Possessive,
            });
        }
    } else {
        place_roles(&items, &mut groups)?;
    }

    if let Some(value) = loose_number {
        ops.push(SemOp::LooseNumber { value });
    }
    if let Some(value) = loose_clusivity {
        ops.push(SemOp::LooseClusivity { value });
    }
    for (group_idx, feat) in displaced {
        let role = groups[group_idx]
            .role
            .map_or(SemRole::Unspecified, Role::sem_role);
        ops.push(match feat {
            DisplacedFeat::Num(value) => SemOp::Number { role, value },
            DisplacedFeat::Clus(value) => SemOp::Clusivity { role, value },
            DisplacedFeat::Gen(value) => SemOp::Gender { role, value },
        });
    }
    for mut group in groups {
        let role = group.role.map_or(SemRole::Unspecified, Role::sem_role);
        if group.clusivity.is_some() && group.number.is_none() {
            group.number = Some(SemNumber::Plural);
        }
        ops.push(SemOp::Person {
            role,
            value: group.person,
        });
        if let Some(value) = group.number {
            ops.push(SemOp::Number { role, value });
        }
        if let Some(value) = group.gender {
            ops.push(SemOp::Gender { role, value });
        }
        if let Some(value) = group.clusivity {
            ops.push(SemOp::Clusivity { role, value });
        }
    }
    Some(ops)
}

enum DisplacedFeat {
    Num(SemNumber),
    Clus(SemClusivity),
    Gen(SemGender),
}

fn attach_beside(
    groups: &mut [PersonGroup],
    loose_number: &mut Option<SemNumber>,
    loose_clusivity: &mut Option<SemClusivity>,
    ops: &mut Vec<SemOp>,
    displaced: &mut Vec<(usize, DisplacedFeat)>,
    tok: &str,
) -> bool {
    let feat = match tok {
        "SG" => DisplacedFeat::Num(SemNumber::Singular),
        "PL" => DisplacedFeat::Num(SemNumber::Plural),
        "DU" => DisplacedFeat::Num(SemNumber::Dual),
        "INCL" => DisplacedFeat::Clus(SemClusivity::Inclusive),
        "EXCL" => DisplacedFeat::Clus(SemClusivity::Exclusive),
        "M" => DisplacedFeat::Gen(SemGender::Masculine),
        "F" => DisplacedFeat::Gen(SemGender::Feminine),
        "N" => DisplacedFeat::Gen(SemGender::Neuter),
        _ => return false,
    };
    let last_idx = groups.len().checked_sub(1);
    match (last_idx, feat) {
        (Some(idx), DisplacedFeat::Num(value)) => {
            if let Some(prev) = groups[idx].number.filter(|&prev| prev != value) {
                displaced.push((idx, DisplacedFeat::Num(prev)));
            }
            groups[idx].number = Some(value);
        }
        (Some(idx), DisplacedFeat::Clus(value)) => {
            if let Some(prev) = groups[idx].clusivity.filter(|&prev| prev != value) {
                displaced.push((idx, DisplacedFeat::Clus(prev)));
            }
            groups[idx].clusivity = Some(value);
        }
        (Some(idx), DisplacedFeat::Gen(value)) => {
            if let Some(prev) = groups[idx].gender.filter(|&prev| prev != value) {
                displaced.push((idx, DisplacedFeat::Gen(prev)));
            }
            groups[idx].gender = Some(value);
        }
        (None, DisplacedFeat::Num(value)) => {
            if let Some(prev) = *loose_number {
                if prev != value {
                    ops.push(SemOp::LooseNumber { value: prev });
                }
            }
            *loose_number = Some(value);
        }
        (None, DisplacedFeat::Clus(value)) => {
            if let Some(prev) = *loose_clusivity {
                if prev != value {
                    ops.push(SemOp::LooseClusivity { value: prev });
                }
            }
            *loose_clusivity = Some(value);
        }
        (None, DisplacedFeat::Gen(_)) => return false,
    }
    true
}

fn place_roles(items: &[Item], groups: &mut [PersonGroup]) -> Option<()> {
    let mut waiting: Vec<usize> = (0..items.len())
        .filter(|&at| matches!(items[at], Item::Role(..)))
        .collect();
    while !waiting.is_empty() {
        let free = |at: usize| match items.get(at) {
            Some(&Item::Person(group)) if groups[group].role.is_none() => Some(group),
            _ => None,
        };
        let (index, group) = waiting.iter().enumerate().find_map(|(index, &at)| {
            match (at.checked_sub(1).and_then(free), free(at + 1)) {
                (Some(group), None) | (None, Some(group)) => Some((index, group)),
                _ => None,
            }
        })?;
        if let Item::Role(role, _) = items[waiting.remove(index)] {
            groups[group].role = Some(role);
        }
    }
    Some(())
}

fn is_personal(tok: &str) -> bool {
    matches!(tok, "SG" | "PL" | "DU" | "INCL" | "EXCL")
}

fn simple_op(tok: &str) -> Option<SemOp> {
    Some(match tok {
        "PST" => SemOp::Tense {
            value: SemTense::Past,
        },
        "PRS" | "PRES" | "NPST" => SemOp::Tense {
            value: SemTense::Present,
        },
        "FUT" => SemOp::Tense {
            value: SemTense::Future,
        },
        "PRF" | "PERF" => SemOp::Aspect {
            value: SemAspect::Perfect,
        },
        "PROG" | "IPFV" | "CONT" => SemOp::Aspect {
            value: SemAspect::Progressive,
        },
        "HAB" => SemOp::Aspect {
            value: SemAspect::Habitual,
        },
        "PFV" => SemOp::Aspect {
            value: SemAspect::Perfective,
        },
        "IMP" => SemOp::Mood {
            value: SemMood::Imperative,
        },
        "SBJV" | "SJV" => SemOp::Mood {
            value: SemMood::Subjunctive,
        },
        "COND" => SemOp::Mood {
            value: SemMood::Conditional,
        },
        "INF" => SemOp::Deriv {
            value: SemDerivOp::Inf,
        },
        "NEG" => SemOp::Negation,
        "PASS" => SemOp::Voice {
            value: SemVoiceFocus::Passive,
        },
        "REFL" => SemOp::Voice {
            value: SemVoiceFocus::Reflexive,
        },
        "LOC" => SemOp::Case {
            value: SemCase::Locative,
        },
        "DAT" => SemOp::Case {
            value: SemCase::Dative,
        },
        "INS" | "INST" | "COM" => SemOp::Case {
            value: SemCase::Instrumental,
        },
        "ABL" => SemOp::Case {
            value: SemCase::Ablative,
        },
        "ALL" => SemOp::Case {
            value: SemCase::Allative,
        },
        "GEN" => SemOp::Case {
            value: SemCase::Genitive,
        },
        "CMPR" | "CMPV" | "COMP" => SemOp::Degree {
            value: SemDegree::Comparative,
        },
        "SUPL" | "SPRL" => SemOp::Degree {
            value: SemDegree::Superlative,
        },
        "NOM" => SemOp::Case {
            value: SemCase::Nominative,
        },
        "ACC" => SemOp::Case {
            value: SemCase::Accusative,
        },
        "ERG" => SemOp::Case {
            value: SemCase::Ergative,
        },
        "ABS" => SemOp::Case {
            value: SemCase::Absolutive,
        },
        "VOC" => SemOp::Case {
            value: SemCase::Vocative,
        },
        "IND" => SemOp::Mood {
            value: SemMood::Indicative,
        },
        "DECL" => SemOp::Mood {
            value: SemMood::Declarative,
        },
        _ => return None,
    })
}
