//! Shipped POS-aware GOLD / UniMorph / Leipzig standard tag table.

use pg_grammar_model::sem_op::{
    SemAspect, SemCase, SemClauseLink, SemClusivity, SemConcord, SemDefiniteness, SemDegree,
    SemDerivOp, SemGender, SemMood, SemNumber, SemOp, SemPerson, SemRole, SemTense, SemVoiceFocus,
};

use super::fw_features::num_op;
use super::{apply_container_role, dedup_preserve, PosKind};

const ENGLISH_WORDS: [&str; 8] = ["all", "pass", "ins", "com", "abs", "cont", "comp", "perf"];

/// Parses a standard Leipzig / UniMorph / GOLD tag string (with `/` syncretism) into `SemOp` alternatives.
pub(super) fn parse_std_label(
    gloss: &str,
    pos: Option<PosKind>,
    is_deriv: bool,
) -> Option<Vec<Vec<SemOp>>> {
    let trimmed = gloss.trim();
    if trimmed.is_empty() {
        return None;
    }
    // Standard Leipzig `/` syncretism produces multiple candidate alternatives.
    if trimmed.contains('/') {
        let mut alts = Vec::new();
        for branch in trimmed.split('/') {
            let b = branch.trim();
            if b.is_empty() {
                return None;
            }
            let branch_alts = parse_single_std_label(b, pos, is_deriv)?;
            alts.extend(branch_alts);
        }
        return (!alts.is_empty()).then_some(alts);
    }
    parse_single_std_label(trimmed, pos, is_deriv)
}

fn parse_single_std_label(
    gloss: &str,
    pos: Option<PosKind>,
    is_deriv: bool,
) -> Option<Vec<Vec<SemOp>>> {
    let parts: Vec<&str> = gloss
        .split(['.', '-', '_', ':', ' ', '+'])
        .filter(|p| !p.is_empty())
        .collect();
    if parts.is_empty() {
        return None;
    }
    let alone = parts.len() == 1;
    let mut ops: Vec<SemOp> = Vec::new();
    // Track adjacent role markers so `SBJ.1SG.OBJ.3PL` and `1SG.SBJ.3PL.OBJ` bind distinctly.
    let mut pending_role: Option<(SemRole, bool)> = None;
    let mut last_person_start: Option<usize> = None;
    let mut has_person = false;
    let mut has_number = false;
    let mut lone_class_letter = false;

    // Special case: verbal `LOC.PASS` -> symmetrical locative focus/voice.
    if pos == Some(PosKind::Verb)
        && parts.len() == 2
        && parts[0].eq_ignore_ascii_case("LOC")
        && parts[1].eq_ignore_ascii_case("PASS")
    {
        return Some(vec![vec![SemOp::Voice {
            value: SemVoiceFocus::Locative,
        }]]);
    }

    for &raw_part in &parts {
        let upper = raw_part.to_ascii_uppercase();
        let is_word = ENGLISH_WORDS
            .iter()
            .any(|w| raw_part.eq_ignore_ascii_case(w));
        let is_lower = raw_part == raw_part.to_ascii_lowercase();
        if raw_part != upper && (raw_part.len() == 1 || (is_word && (alone || is_lower))) {
            return None;
        }
        let token = upper.as_str();
        let role_tok = match token {
            "SBJ" | "SUBJ" if parts.len() > 1 => Some((SemRole::Who, false)),
            "S" | "A" if parts.len() > 1 => Some((SemRole::Who, true)),
            "OBJ" if parts.len() > 1 => Some((SemRole::Whom, false)),
            "O" | "P" if parts.len() > 1 => Some((SemRole::Whom, true)),
            "POSS" if pos != Some(PosKind::Verb) && parts.len() > 1 => {
                Some((SemRole::Owner, false))
            }
            "ERG" if parts.len() > 1 && last_person_start.is_some() => Some((SemRole::Erg, false)),
            "ABS" if parts.len() > 1 && last_person_start.is_some() => Some((SemRole::Abs, false)),
            _ => None,
        };
        if let Some((r, single_letter)) = role_tok {
            // Wait to see if a person follows; otherwise bind backwards to the unroled person.
            if let Some(start) = last_person_start {
                let has_unroled = ops[start..].iter().any(|op| {
                    matches!(
                        op,
                        SemOp::Person {
                            role: SemRole::Unspecified,
                            ..
                        }
                    )
                });
                if has_unroled && pending_role.is_none() {
                    apply_container_role(&mut ops[start..], r);
                    last_person_start = None;
                    continue;
                }
            }
            pending_role = Some((r, single_letter));
            continue;
        }
        let start = ops.len();
        let last_is_third = last_person_start.is_some_and(|p_start| {
            ops[p_start..].iter().any(|op| {
                matches!(
                    op,
                    SemOp::Person {
                        value: SemPerson::Third | SemPerson::ThirdProx | SemPerson::ThirdObv,
                        ..
                    }
                )
            })
        });
        let all_digits = !token.is_empty() && token.bytes().all(|b| b.is_ascii_digit());
        if all_digits && last_is_third {
            ops.push(SemOp::Concord {
                kind: SemConcord::NounClass,
            });
            continue;
        }
        let mut token_ops = match map_std_token(token, pos, is_deriv) {
            Some(list) => list,
            None if token.len() == 1 && token.bytes().all(|b| b.is_ascii_alphabetic()) => {
                lone_class_letter = true;
                vec![SemOp::Concord {
                    kind: SemConcord::NounClass,
                }]
            }
            None => return None,
        };
        let is_person = token_ops
            .iter()
            .any(|op| matches!(op, SemOp::Person { .. }));
        let is_number = token_ops
            .iter()
            .any(|op| matches!(op, SemOp::LooseNumber { .. } | SemOp::Number { .. }));
        has_person |= is_person;
        has_number |= is_number;
        let is_modifier = token_ops.iter().any(|op| {
            matches!(
                op,
                SemOp::LooseNumber { .. } | SemOp::LooseClusivity { .. } | SemOp::Gender { .. }
            )
        });
        if let Some((r, single_letter)) = pending_role {
            if is_person {
                apply_container_role(&mut token_ops, r);
                pending_role = None;
                last_person_start = Some(start);
            } else if is_modifier && !single_letter {
                apply_container_role(&mut token_ops, r);
                pending_role = None;
            } else if single_letter {
                // Single role letter with no adjacent person acts as noun-class concord (`A.SG`).
                lone_class_letter = true;
                ops.push(SemOp::Concord {
                    kind: SemConcord::NounClass,
                });
                pending_role = None;
            }
        } else if is_person {
            last_person_start = Some(start);
        } else if is_modifier {
            if let Some(p_start) = last_person_start {
                if let Some(r) = ops[p_start..].iter().find_map(|op| match op {
                    SemOp::Person { role, .. } if *role != SemRole::Unspecified => Some(*role),
                    _ => None,
                }) {
                    apply_container_role(&mut token_ops, r);
                }
            }
        }
        ops.extend(token_ops);
    }

    if let Some((r, single_letter)) = pending_role {
        if let Some(start) = last_person_start {
            apply_container_role(&mut ops[start..], r);
        } else if single_letter {
            lone_class_letter = true;
            ops.push(SemOp::Concord {
                kind: SemConcord::NounClass,
            });
        } else {
            return None;
        }
    }
    if lone_class_letter && (has_person || !has_number) {
        return None;
    }

    if ops.is_empty() {
        return None;
    }
    dedup_preserve(&mut ops);
    Some(vec![ops])
}

/// Maps one normalized uppercase standard token to `Vec<SemOp>` by exact match only.
fn map_std_token(token: &str, pos: Option<PosKind>, is_deriv: bool) -> Option<Vec<SemOp>> {
    use SemAspect::*;
    use SemCase::*;
    use SemClauseLink::*;
    use SemClusivity::*;
    use SemDefiniteness::*;
    use SemDegree::*;
    use SemDerivOp::*;
    use SemGender::*;
    use SemMood::*;
    use SemNumber::*;
    use SemPerson::*;
    use SemTense::*;
    use SemVoiceFocus::*;

    let ops: Vec<SemOp> = match token {
        // Standalone person / number / gender / clusivity.
        "1" => vec![SemOp::Person {
            role: SemRole::Unspecified,
            value: First,
        }],
        "2" => vec![SemOp::Person {
            role: SemRole::Unspecified,
            value: Second,
        }],
        "3" => vec![SemOp::Person {
            role: SemRole::Unspecified,
            value: Third,
        }],
        "3PROX" => vec![SemOp::Person {
            role: SemRole::Unspecified,
            value: ThirdProx,
        }],
        "3OBV" => vec![SemOp::Person {
            role: SemRole::Unspecified,
            value: ThirdObv,
        }],
        "SG" => vec![SemOp::LooseNumber { value: Singular }],
        "PL" => vec![SemOp::LooseNumber { value: Plural }],
        "DU" => vec![SemOp::LooseNumber { value: Dual }],
        "TRIAL" => vec![SemOp::LooseNumber { value: Trial }],
        "PAUCAL" => vec![SemOp::LooseNumber { value: Paucal }],
        "M" => vec![SemOp::Gender {
            role: SemRole::Unspecified,
            value: Masculine,
        }],
        "F" => vec![SemOp::Gender {
            role: SemRole::Unspecified,
            value: Feminine,
        }],
        "N" => vec![SemOp::Gender {
            role: SemRole::Unspecified,
            value: Neuter,
        }],
        "ANIM" => vec![SemOp::Gender {
            role: SemRole::Unspecified,
            value: Animate,
        }],
        "INAN" | "INANIM" => vec![SemOp::Gender {
            role: SemRole::Unspecified,
            value: Inanimate,
        }],
        "HUM" => vec![SemOp::Gender {
            role: SemRole::Unspecified,
            value: Human,
        }],
        "INCL" => vec![SemOp::LooseClusivity { value: Inclusive }],
        "EXCL" => vec![SemOp::LooseClusivity { value: Exclusive }],

        // Exact fused person+number / possessor / mood+person bundles (no general DSL).
        "1SG" | "SG1" => person_num(SemRole::Unspecified, First, Singular),
        "2SG" | "SG2" => person_num(SemRole::Unspecified, Second, Singular),
        "3SG" | "SG3" => person_num(SemRole::Unspecified, Third, Singular),
        "1PL" | "PL1" => person_num(SemRole::Unspecified, First, Plural),
        "2PL" | "PL2" => person_num(SemRole::Unspecified, Second, Plural),
        "3PL" | "PL3" => person_num(SemRole::Unspecified, Third, Plural),
        "1DU" | "DU1" => person_num(SemRole::Unspecified, First, Dual),
        "2DU" | "DU2" => person_num(SemRole::Unspecified, Second, Dual),
        "3DU" | "DU3" => person_num(SemRole::Unspecified, Third, Dual),
        "1INCL" => vec![
            SemOp::Person {
                role: SemRole::Unspecified,
                value: First,
            },
            SemOp::LooseNumber { value: Plural },
            SemOp::LooseClusivity { value: Inclusive },
        ],
        "1EXCL" => vec![
            SemOp::Person {
                role: SemRole::Unspecified,
                value: First,
            },
            SemOp::LooseNumber { value: Plural },
            SemOp::LooseClusivity { value: Exclusive },
        ],
        "P1SG" | "PXSG1" => person_num(SemRole::Owner, First, Singular),
        "P2SG" | "PXSG2" => person_num(SemRole::Owner, Second, Singular),
        "P3SG" | "PXSG3" => person_num(SemRole::Owner, Third, Singular),
        "P1PL" | "PXPL1" => person_num(SemRole::Owner, First, Plural),
        "P2PL" | "PXPL2" => person_num(SemRole::Owner, Second, Plural),
        "P3PL" | "PXPL3" => person_num(SemRole::Owner, Third, Plural),
        "PXDU1" => person_num(SemRole::Owner, First, Dual),
        "PXDU2" => person_num(SemRole::Owner, Second, Dual),
        "PXDU3" => person_num(SemRole::Owner, Third, Dual),
        "IMP2SG" => vec![
            SemOp::Mood { value: Imperative },
            SemOp::Person {
                role: SemRole::Who,
                value: Second,
            },
            SemOp::Number {
                role: SemRole::Who,
                value: Singular,
            },
        ],
        "IMP2PL" => vec![
            SemOp::Mood { value: Imperative },
            SemOp::Person {
                role: SemRole::Who,
                value: Second,
            },
            SemOp::Number {
                role: SemRole::Who,
                value: Plural,
            },
        ],
        "IMP3SG" => vec![
            SemOp::Mood { value: Imperative },
            SemOp::Person {
                role: SemRole::Who,
                value: Third,
            },
            SemOp::Number {
                role: SemRole::Who,
                value: Singular,
            },
        ],
        "IMP3PL" => vec![
            SemOp::Mood { value: Imperative },
            SemOp::Person {
                role: SemRole::Who,
                value: Third,
            },
            SemOp::Number {
                role: SemRole::Who,
                value: Plural,
            },
        ],
        "OPT1SG" => vec![
            SemOp::Mood { value: Optative },
            SemOp::Person {
                role: SemRole::Who,
                value: First,
            },
            SemOp::Number {
                role: SemRole::Who,
                value: Singular,
            },
        ],
        "OPT1PL" => vec![
            SemOp::Mood { value: Optative },
            SemOp::Person {
                role: SemRole::Who,
                value: First,
            },
            SemOp::Number {
                role: SemRole::Who,
                value: Plural,
            },
        ],
        "OPT2SG" => vec![
            SemOp::Mood { value: Optative },
            SemOp::Person {
                role: SemRole::Who,
                value: Second,
            },
            SemOp::Number {
                role: SemRole::Who,
                value: Singular,
            },
        ],
        "OPT2PL" => vec![
            SemOp::Mood { value: Optative },
            SemOp::Person {
                role: SemRole::Who,
                value: Second,
            },
            SemOp::Number {
                role: SemRole::Who,
                value: Plural,
            },
        ],
        "INDPRS" => vec![
            SemOp::Mood { value: Indicative },
            SemOp::Tense { value: Present },
        ],
        "INDPRT" => vec![
            SemOp::Mood { value: Indicative },
            SemOp::Tense { value: Preterite },
        ],
        "INDPRTCONNEG" => vec![
            SemOp::Mood { value: Indicative },
            SemOp::Tense { value: Preterite },
            SemOp::Mood { value: Connegative },
        ],
        "CONDPRS" => vec![
            SemOp::Mood { value: Conditional },
            SemOp::Tense { value: Present },
        ],
        "POTPRS" => vec![
            SemOp::Mood { value: Potential },
            SemOp::Tense { value: Present },
        ],
        "ACTIOLOC" => vec![
            SemOp::Deriv { value: ActionNmlz },
            SemOp::Case {
                value: SemCase::Locative,
            },
        ],
        "ACTIOGEN" => vec![
            SemOp::Deriv { value: ActionNmlz },
            SemOp::Case { value: Genitive },
        ],
        "ACTIONOM" => vec![
            SemOp::Deriv { value: ActionNmlz },
            SemOp::Case { value: Nominative },
        ],
        "ACTIOESS" => vec![
            SemOp::Deriv { value: ActionNmlz },
            SemOp::Case { value: Essive },
        ],

        // Tense.
        "PST" | "PAST" => vec![SemOp::Tense { value: Past }],
        "PRET" => vec![SemOp::Tense { value: Preterite }],
        "PRS" | "PRES" => vec![SemOp::Tense { value: Present }],
        "NPST" => vec![SemOp::Tense { value: NonPast }],
        "NFUT" => vec![SemOp::Tense { value: NonFuture }],
        "FUT" => vec![SemOp::Tense { value: Future }],

        // Aspect (including EticGlossList gaps: PRF, AOR, DUR, PUNC, STV).
        "PRF" | "PERF" => vec![SemOp::Aspect { value: Perfect }],
        "PROG" => vec![SemOp::Aspect { value: Progressive }],
        "IPFV" => vec![SemOp::Aspect {
            value: Imperfective,
        }],
        "CONT" => vec![SemOp::Aspect { value: Continuous }],
        "HAB" => vec![SemOp::Aspect { value: Habitual }],
        "PFV" => vec![SemOp::Aspect { value: Perfective }],
        "AOR" => vec![SemOp::Aspect { value: Aorist }],
        "DUR" => vec![SemOp::Aspect { value: Durative }],
        "PUNC" | "PUNCT" => vec![SemOp::Aspect { value: Punctual }],
        "STV" | "STAT" => vec![SemOp::Aspect {
            value: SemAspect::Stative,
        }],
        "RES" => vec![SemOp::Aspect { value: Resultative }],
        "ITER" => vec![SemOp::Aspect { value: Iterative }],
        "FREQ" => vec![SemOp::Aspect {
            value: Frequentative,
        }],
        "DISTR" => vec![SemOp::Aspect {
            value: Distributive,
        }],

        // Mood, modality, evidentiality (incl. ABIL/POT/CONNEG/NECES/EVID gaps).
        "IND" => vec![SemOp::Mood { value: Indicative }],
        "DECL" => vec![SemOp::Mood { value: Declarative }],
        "IMP" | "IMPV" | "IMPRT" => vec![SemOp::Mood { value: Imperative }],
        "SBJV" | "SJV" | "SUBJ" => vec![SemOp::Mood { value: Subjunctive }],
        "COND" => vec![SemOp::Mood { value: Conditional }],
        "OPT" => vec![SemOp::Mood { value: Optative }],
        "JUSS" => vec![SemOp::Mood { value: Jussive }],
        "REAL" => vec![SemOp::Mood { value: Realis }],
        "IRR" => vec![SemOp::Mood { value: Irrealis }],
        "ABIL" => vec![SemOp::Mood { value: Ability }],
        "POT" => vec![SemOp::Mood { value: Potential }],
        "POSS" if pos == Some(PosKind::Verb) => vec![SemOp::Mood { value: Possibility }],
        "POSS" => vec![SemOp::Case { value: Possessive }],
        "POSSBL" => vec![SemOp::Mood { value: Possibility }],
        "OBLIG" => vec![SemOp::Mood { value: Obligation }],
        "NEC" | "NECES" => vec![SemOp::Mood { value: Necessity }],
        "PERM" | "PERMIS" => vec![SemOp::Mood { value: Permission }],
        "PROH" | "PROHIB" => vec![SemOp::Mood { value: Prohibitive }],
        "VOLIT" => vec![SemOp::Mood { value: Volitive }],
        "DUB" | "DUBIT" => vec![SemOp::Mood { value: Dubitative }],
        "SPEC" | "SPECU" => vec![SemOp::Mood { value: Speculative }],
        "EVI" | "EVID" => vec![SemOp::Mood { value: Evidential }],
        "QUOT" => vec![SemOp::Mood { value: Quotative }],
        "REP" => vec![SemOp::Mood { value: Reportative }],
        "DEDUCT" | "DEDUC" => vec![SemOp::Mood { value: Deductive }],
        "ASSUMP" | "ASSUM" => vec![SemOp::Mood { value: Assumptive }],
        "AUDIT" => vec![SemOp::Mood { value: Auditory }],
        "VIS" => vec![SemOp::Mood { value: Visual }],
        "NVIS" | "NONVIS" => vec![SemOp::Mood { value: NonVisual }],
        "SENSOR" => vec![SemOp::Mood { value: Sensory }],
        "CONNEG" => vec![SemOp::Mood { value: Connegative }],

        // Polarity, question, inverse.
        "NEG" => vec![SemOp::Negation],
        "AFF" => vec![SemOp::Affirmative],
        "Q" | "INTEROG" => vec![SemOp::Question],
        "INV" => vec![SemOp::Inverse],

        // Voice / symmetrical focus (incl. EticGlossList gap LF!).
        "ACT" | "AF" => vec![SemOp::Voice { value: Actor }],
        "PF" => vec![SemOp::Voice { value: Patient }],
        "GF" => vec![SemOp::Voice { value: Goal }],
        "IF" => vec![SemOp::Voice {
            value: SemVoiceFocus::Instrumental,
        }],
        "LF" => vec![SemOp::Voice {
            value: SemVoiceFocus::Locative,
        }],
        "PASS" if is_deriv => vec![SemOp::Deriv { value: Pass }],
        "PASS" => vec![SemOp::Voice { value: Passive }],
        "IMPERSPASS" => vec![SemOp::Voice {
            value: ImpersonalPassive,
        }],
        "REFL" if is_deriv => vec![SemOp::Deriv { value: Refl }],
        "REFL" => vec![SemOp::Voice { value: Reflexive }],
        "RECP" | "RECIP" if is_deriv => vec![SemOp::Deriv { value: Recp }],
        "RECP" | "RECIP" => vec![SemOp::Voice { value: Reciprocal }],
        "ANTIP" => vec![SemOp::Voice { value: Antipassive }],
        "MID" => vec![SemOp::Voice { value: Middle }],

        // Definiteness.
        "DEF" | "DEFID" => vec![SemOp::Definiteness { value: Definite }],
        "INDF" | "INDEF" => vec![SemOp::Definiteness { value: Indefinite }],

        // Case (with verb-aware LOC).
        "LOC" if pos == Some(PosKind::Verb) => vec![SemOp::Voice {
            value: SemVoiceFocus::Locative,
        }],
        "LOC" => vec![SemOp::Case {
            value: SemCase::Locative,
        }],
        "NOM" => vec![SemOp::Case { value: Nominative }],
        "ACC" => vec![SemOp::Case { value: Accusative }],
        "ERG" => vec![SemOp::Case { value: Ergative }],
        "ABS" => vec![SemOp::Case { value: Absolutive }],
        "GEN" => vec![SemOp::Case { value: Genitive }],
        "DAT" => vec![SemOp::Case { value: Dative }],
        "ABL" => vec![SemOp::Case { value: Ablative }],
        "ALL" => vec![SemOp::Case { value: Allative }],
        "INS" | "INST" => vec![SemOp::Case {
            value: SemCase::Instrumental,
        }],
        "COM" => vec![SemOp::Case { value: Comitative }],
        "ILL" => vec![SemOp::Case { value: Illative }],
        "ESS" => vec![SemOp::Case { value: Essive }],
        "VOC" => vec![SemOp::Case { value: Vocative }],
        "BEN" => vec![SemOp::Case {
            value: SemCase::Benefactive,
        }],
        "PARTI" => vec![SemOp::Case { value: Partitive }],
        "INESS" => vec![SemOp::Case { value: Inessive }],
        "ELAT" => vec![SemOp::Case { value: Elative }],
        "TRANSLAT" => vec![SemOp::Case { value: Translative }],
        "EQUA" => vec![SemOp::Case { value: Equative }],
        "ABESS" => vec![SemOp::Case { value: Abessive }],
        "OBL" => vec![SemOp::Case { value: Oblique }],
        "ATTR" => vec![SemOp::Case { value: Attributive }],

        // Degree.
        "CMPR" | "CMPV" | "COMP" => vec![SemOp::Degree { value: Comparative }],
        "SUPL" | "SPRL" | "SUPERL" => vec![SemOp::Degree { value: Superlative }],

        // Clause links (incl. REL/CONV/GER/SS/DS/SEQ/SIM gaps).
        "REL" => vec![SemOp::ClauseLink { value: Rel }],
        "CONV" => vec![SemOp::ClauseLink { value: Conv }],
        "GER" => vec![SemOp::ClauseLink { value: Ger }],
        "SS" => vec![SemOp::ClauseLink { value: Ss }],
        "DS" => vec![SemOp::ClauseLink { value: Ds }],
        "SEQ" => vec![SemOp::ClauseLink { value: Seq }],
        "SIM" => vec![SemOp::ClauseLink { value: Sim }],

        // Derivational & non-finite (incl. CAUS/INF/PTCP/NMLZ/COP/REDUP/DEIC/DIM/AUG/ORD gaps).
        "CAUS" => vec![SemOp::Deriv { value: Caus }],
        "APPL" => vec![SemOp::Deriv { value: Appl }],
        "INF" => vec![SemOp::Deriv { value: Inf }],
        "PTCP" => vec![SemOp::Deriv { value: Ptcp }],
        "PRSPRC" => vec![SemOp::Deriv { value: PrsPtcp }],
        "PRFPRC" => vec![SemOp::Deriv { value: PstPtcp }],
        "NMLZ" => vec![SemOp::Deriv { value: Nmlz }],
        "NOMAG" => vec![SemOp::Deriv { value: AgentNmlz }],
        "NOMACT" | "ACTIO" => vec![SemOp::Deriv { value: ActionNmlz }],
        "VBLZ" => vec![SemOp::Deriv { value: Vblz }],
        "COP" => vec![SemOp::Deriv { value: Cop }],
        "RED" | "REDUP" => vec![SemOp::Deriv { value: Redup }],
        "PLUR" => vec![SemOp::Deriv {
            value: Pluractional,
        }],
        "DIM" => vec![SemOp::Deriv { value: Dim }],
        "AUG" => vec![SemOp::Deriv { value: Aug }],
        "ORD" => vec![SemOp::Deriv { value: Ord }],
        "DEIC" => vec![SemOp::Deriv { value: Deic }],
        "HON" => vec![SemOp::Deriv { value: Hon }],
        _ => return None,
    };
    Some(ops)
}

fn person_num(role: SemRole, person: SemPerson, number: SemNumber) -> Vec<SemOp> {
    vec![
        SemOp::Person {
            role,
            value: person,
        },
        num_op(role, number),
    ]
}
