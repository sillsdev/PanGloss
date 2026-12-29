//! Conversion from compiled numeric `SemOp` bundles into `Meaning` slots.

use pg_grammar_model::sem_op::{
    SemAspect, SemCase, SemClusivity, SemDegree, SemDerivOp, SemGender, SemMood, SemNumber, SemOp,
    SemPerson, SemRole, SemTense, SemVoiceFocus,
};

use crate::meaning::{self as m, slot, Meaning, Pos};
use crate::Kind;

/// Result of converting a compiled `Vec<SemOp>` bundle into the current flat slot `Meaning`.
#[derive(Debug, Clone, Default)]
pub(crate) struct SemOpConvert {
    pub meaning: Meaning,
    pub transparent_concord: bool,
    pub slot_conflict: bool,
    pub unsupported_ops: Vec<SemOp>,
}

/// Converts compiled numeric `SemOp`s into slots without parsing gloss strings at runtime.
pub(crate) fn from_sem_ops(ops: &[SemOp], pos: Option<Pos>, kind: Kind) -> SemOpConvert {
    let mut meaning = Meaning::default();
    let mut transparent_concord = false;
    let mut unsupported_ops = Vec::new();

    for &op in ops {
        match op {
            SemOp::Person { role, value } => {
                let p = match value {
                    SemPerson::First => 1,
                    SemPerson::Second => 2,
                    SemPerson::Third => 3,
                    SemPerson::ThirdProx | SemPerson::ThirdObv | SemPerson::Impersonal => {
                        unsupported_ops.push(op);
                        continue;
                    }
                };
                match role {
                    SemRole::Who => meaning.set_slot(slot::WHO + slot::PERSON, p),
                    SemRole::Whom => meaning.set_slot(slot::WHOM + slot::PERSON, p),
                    SemRole::Owner => meaning.set_slot(slot::OWNER + slot::PERSON, p),
                    SemRole::Unspecified => {
                        if meaning.get(slot::WHO + slot::PERSON) != 0 && meaning.bare() {
                            meaning.mark_tie();
                        }
                        meaning.mark_bare();
                        meaning.set_slot(slot::WHO + slot::PERSON, p);
                    }
                    SemRole::Erg | SemRole::Abs => unsupported_ops.push(op),
                }
            }
            SemOp::Number { role, value } => {
                let n = match value {
                    SemNumber::Singular => m::SINGULAR,
                    SemNumber::Plural => m::PLURAL,
                    SemNumber::Dual => m::DUAL,
                    SemNumber::Trial | SemNumber::Paucal => {
                        unsupported_ops.push(op);
                        continue;
                    }
                };
                match role {
                    SemRole::Who => meaning.set_slot(slot::WHO + slot::NUMBER, n),
                    SemRole::Whom => meaning.set_slot(slot::WHOM + slot::NUMBER, n),
                    SemRole::Owner => meaning.set_slot(slot::OWNER + slot::NUMBER, n),
                    SemRole::Unspecified => meaning.set_slot(slot::LOOSE_NUMBER, n),
                    SemRole::Erg | SemRole::Abs => unsupported_ops.push(op),
                }
            }
            SemOp::LooseNumber { value } => match value {
                SemNumber::Singular => meaning.set_slot(slot::LOOSE_NUMBER, m::SINGULAR),
                SemNumber::Plural => meaning.set_slot(slot::LOOSE_NUMBER, m::PLURAL),
                SemNumber::Dual => meaning.set_slot(slot::LOOSE_NUMBER, m::DUAL),
                SemNumber::Trial | SemNumber::Paucal => unsupported_ops.push(op),
            },
            SemOp::Gender { role, value } => {
                let g = match value {
                    SemGender::Masculine => m::MASCULINE,
                    SemGender::Feminine => m::FEMININE,
                    SemGender::Neuter => m::NEUTER,
                    SemGender::Animate | SemGender::Inanimate | SemGender::Human => {
                        if pos == Some(Pos::Noun) {
                            meaning.set_slot(slot::NOUN_MARK, 1);
                            transparent_concord = true;
                        } else {
                            unsupported_ops.push(op);
                        }
                        continue;
                    }
                };
                match role {
                    SemRole::Who => meaning.set_slot(slot::WHO + slot::GENDER, g),
                    SemRole::Whom => meaning.set_slot(slot::WHOM + slot::GENDER, g),
                    SemRole::Owner => meaning.set_slot(slot::OWNER + slot::GENDER, g),
                    SemRole::Unspecified => {
                        if meaning.bare() {
                            meaning.set_slot(slot::WHO + slot::GENDER, g);
                        } else if pos == Some(Pos::Noun) {
                            meaning.set_slot(slot::NOUN_MARK, 1);
                            transparent_concord = true;
                        } else {
                            unsupported_ops.push(op);
                        }
                    }
                    SemRole::Erg | SemRole::Abs => unsupported_ops.push(op),
                }
            }
            SemOp::Clusivity { role, value } => {
                let c = match value {
                    SemClusivity::Inclusive => m::INCLUSIVE,
                    SemClusivity::Exclusive => m::EXCLUSIVE,
                };
                match role {
                    SemRole::Who => meaning.set_slot(slot::WHO + slot::CLUSIVITY, c),
                    SemRole::Whom => meaning.set_slot(slot::WHOM + slot::CLUSIVITY, c),
                    SemRole::Owner => meaning.set_slot(slot::OWNER + slot::CLUSIVITY, c),
                    SemRole::Unspecified => meaning.set_slot(slot::LOOSE_CLUSIVITY, c),
                    SemRole::Erg | SemRole::Abs => unsupported_ops.push(op),
                }
            }
            SemOp::LooseClusivity { value } => {
                let c = match value {
                    SemClusivity::Inclusive => m::INCLUSIVE,
                    SemClusivity::Exclusive => m::EXCLUSIVE,
                };
                meaning.set_slot(slot::LOOSE_CLUSIVITY, c);
            }
            SemOp::Tense { value } => match value {
                SemTense::Past | SemTense::Preterite => meaning.set_slot(slot::TENSE, m::PAST),
                SemTense::Present | SemTense::NonPast => meaning.set_slot(slot::TENSE, m::PRESENT),
                SemTense::Future => meaning.set_slot(slot::TENSE, m::FUTURE),
                _ => unsupported_ops.push(op),
            },
            SemOp::Aspect { value } => match value {
                SemAspect::Perfect => meaning.set_slot(slot::ASPECT, m::PERFECT),
                SemAspect::Progressive | SemAspect::Imperfective | SemAspect::Continuous => {
                    meaning.set_slot(slot::ASPECT, m::PROGRESSIVE)
                }
                SemAspect::Habitual => meaning.set_slot(slot::ASPECT, m::HABITUAL),
                SemAspect::Perfective => meaning.set_slot(slot::ASPECT, m::PERFECTIVE),
                _ => unsupported_ops.push(op),
            },
            SemOp::Mood { value } => match value {
                SemMood::Indicative | SemMood::Declarative | SemMood::Realis => {
                    transparent_concord = true;
                }
                SemMood::Imperative => meaning.set_slot(slot::MOOD, m::IMPERATIVE),
                SemMood::Subjunctive | SemMood::Optative | SemMood::Jussive => {
                    meaning.set_slot(slot::MOOD, m::SUBJUNCTIVE)
                }
                SemMood::Conditional => meaning.set_slot(slot::MOOD, m::CONDITIONAL),
                SemMood::Interrogative => meaning.set_slot(slot::QUESTION, 1),
                _ => unsupported_ops.push(op),
            },
            SemOp::Negation => meaning.set_slot(slot::NEGATION, 1),
            SemOp::Affirmative => transparent_concord = true,
            SemOp::Question => meaning.set_slot(slot::QUESTION, 1),
            SemOp::Voice { value } => match value {
                SemVoiceFocus::Actor => transparent_concord = true,
                SemVoiceFocus::Passive => meaning.set_slot(slot::VOICE, m::PASSIVE),
                SemVoiceFocus::Reflexive => meaning.set_slot(slot::VOICE, m::REFLEXIVE),
                _ => unsupported_ops.push(op),
            },
            SemOp::Case { value } => match value {
                SemCase::Locative if pos == Some(Pos::Verb) => unsupported_ops.push(op),
                SemCase::Locative | SemCase::Inessive => meaning.set_slot(slot::CASE, m::LOCATIVE),
                SemCase::Dative => meaning.set_slot(slot::CASE, m::DATIVE),
                SemCase::Allative | SemCase::Illative => meaning.set_slot(slot::CASE, m::ALLATIVE),
                SemCase::Instrumental | SemCase::Comitative => {
                    meaning.set_slot(slot::CASE, m::INSTRUMENTAL)
                }
                SemCase::Ablative | SemCase::Elative => meaning.set_slot(slot::CASE, m::ABLATIVE),
                SemCase::Genitive => meaning.set_slot(slot::CASE, m::GENITIVE),
                SemCase::Possessive if pos == Some(Pos::Verb) => unsupported_ops.push(op),
                SemCase::Possessive => meaning.set_slot(slot::POSSESSIVE, 1),
                SemCase::Nominative
                | SemCase::Accusative
                | SemCase::Ergative
                | SemCase::Absolutive
                | SemCase::Vocative => {
                    if pos == Some(Pos::Noun) {
                        meaning.set_slot(slot::NOUN_MARK, 1);
                    }
                    transparent_concord = true;
                }
                _ => unsupported_ops.push(op),
            },
            SemOp::Degree { value } => match value {
                SemDegree::Positive => transparent_concord = true,
                SemDegree::Comparative => meaning.set_slot(slot::DEGREE, m::COMPARATIVE),
                SemDegree::Superlative => meaning.set_slot(slot::DEGREE, m::SUPERLATIVE),
            },
            SemOp::Deriv {
                value: SemDerivOp::Inf,
            } if kind == Kind::Inflectional => {
                meaning.set_slot(slot::MOOD, m::INFINITIVE);
            }
            SemOp::Concord { .. } => {
                transparent_concord = true;
            }
            SemOp::Definiteness { .. }
            | SemOp::ClauseLink { .. }
            | SemOp::Deriv { .. }
            | SemOp::Inverse => unsupported_ops.push(op),
        }
    }

    // Default clusivity without number to plural, matching `of_pos`.
    for base in [slot::WHO, slot::WHOM, slot::OWNER] {
        if meaning.get(base + slot::CLUSIVITY) != 0 && meaning.get(base + slot::NUMBER) == 0 {
            meaning.set_slot(base + slot::NUMBER, m::PLURAL);
        }
    }
    if meaning.get(slot::WHO + slot::PERSON) != 0 && meaning.get(slot::LOOSE_NUMBER) != 0 {
        meaning.merge(slot::LOOSE_NUMBER, slot::WHO + slot::NUMBER);
    }
    if meaning.get(slot::WHO + slot::PERSON) != 0 && meaning.get(slot::LOOSE_CLUSIVITY) != 0 {
        meaning.merge(slot::LOOSE_CLUSIVITY, slot::WHO + slot::CLUSIVITY);
    }
    let slot_conflict = meaning.tie();
    SemOpConvert {
        meaning,
        transparent_concord,
        slot_conflict,
        unsupported_ops,
    }
}
