//! Legacy flat `Meaning` to `MeaningNode` adapter.

use pg_grammar_model::sem_op::{
    SemAspect, SemCase, SemClusivity, SemDegree, SemGender, SemNumber, SemPerson, SemTense,
};

use crate::meaning::{self as m, slot, Meaning};
use crate::meaning_node::{
    ArgSlot, BuildConflict, ConcordNote, ConflictKind, CoreMood, LexHead, MeaningNode,
    NodeBuildOutput, PersonSpec, Pivot, PosCat,
};
use crate::node_builder::initial_node;

/// Converts a legacy flat `Meaning` into a `MeaningNode` with parity for existing `phrase_tests`.
pub(crate) fn meaning_to_node(
    head: LexHead,
    head_pos: PosCat,
    meaning: &Meaning,
) -> NodeBuildOutput {
    let mut node = initial_node(head, head_pos);
    let mut conflicts = Vec::new();
    let mut concord = Vec::new();

    if meaning.tie() {
        conflicts.push(BuildConflict {
            kind: ConflictKind::SlotValueMismatch,
            layer_path: "root".to_string(),
            piece_a: 0,
            msa_a: String::new(),
            piece_b: None,
            msa_b: None,
            detail: "conflicting slot values in legacy Meaning".to_string(),
        });
    }

    let read_spec = |base: usize| -> Option<ArgSlot> {
        let person = match meaning.get(base + slot::PERSON) {
            1 => Some(SemPerson::First),
            2 => Some(SemPerson::Second),
            3 => Some(SemPerson::Third),
            _ => None,
        };
        let number = match meaning.get(base + slot::NUMBER) {
            m::SINGULAR => Some(SemNumber::Singular),
            m::PLURAL => Some(SemNumber::Plural),
            m::DUAL => Some(SemNumber::Dual),
            _ => None,
        };
        let gender = match meaning.get(base + slot::GENDER) {
            m::MASCULINE => Some(SemGender::Masculine),
            m::FEMININE => Some(SemGender::Feminine),
            m::NEUTER => Some(SemGender::Neuter),
            _ => None,
        };
        let clusivity = match meaning.get(base + slot::CLUSIVITY) {
            m::INCLUSIVE => Some(SemClusivity::Inclusive),
            m::EXCLUSIVE => Some(SemClusivity::Exclusive),
            _ => None,
        };
        let spec = PersonSpec {
            person,
            number,
            gender,
            clusivity,
        };
        (!spec.is_empty()).then_some(ArgSlot::Pron(spec))
    };

    let loose_number = match meaning.get(slot::LOOSE_NUMBER) {
        m::SINGULAR => Some(SemNumber::Singular),
        m::PLURAL => Some(SemNumber::Plural),
        m::DUAL => Some(SemNumber::Dual),
        _ => None,
    };
    let loose_clusivity = match meaning.get(slot::LOOSE_CLUSIVITY) {
        m::INCLUSIVE => Some(SemClusivity::Inclusive),
        m::EXCLUSIVE => Some(SemClusivity::Exclusive),
        _ => None,
    };

    if meaning.get(slot::NOUN_MARK) != 0 {
        concord.push(ConcordNote {
            piece: None,
            reason: "noun class or unmarked case".to_string(),
        });
    }

    match &mut node {
        MeaningNode::Clause(clause) => {
            clause.args.actor = read_spec(slot::WHO);
            clause.args.patient = read_spec(slot::WHOM);
            if let Some(ln) = loose_number {
                if let Some(ArgSlot::Pron(ref mut spec)) = clause.args.actor {
                    if spec.number.is_none() {
                        spec.number = Some(ln);
                    }
                } else {
                    clause.loose_number = Some(ln);
                }
            }
            if let Some(lc) = loose_clusivity {
                if let Some(ArgSlot::Pron(ref mut spec)) = clause.args.actor {
                    if spec.clusivity.is_none() {
                        spec.clusivity = Some(lc);
                    }
                } else {
                    clause.loose_clusivity = Some(lc);
                }
            }
            clause.tam.tense = match meaning.get(slot::TENSE) {
                m::PAST => Some(SemTense::Past),
                m::PRESENT => Some(SemTense::Present),
                m::FUTURE => Some(SemTense::Future),
                _ => None,
            };
            match meaning.get(slot::ASPECT) {
                m::PERFECT => clause.tam.aspects.push(SemAspect::Perfect),
                m::PROGRESSIVE => clause.tam.aspects.push(SemAspect::Progressive),
                m::HABITUAL => clause.tam.aspects.push(SemAspect::Habitual),
                m::PERFECTIVE => clause.tam.aspects.push(SemAspect::Perfective),
                _ => {}
            }
            clause.tam.mood = match meaning.get(slot::MOOD) {
                m::IMPERATIVE => Some(CoreMood::Imperative),
                m::SUBJUNCTIVE => Some(CoreMood::Subjunctive),
                m::CONDITIONAL => Some(CoreMood::Conditional),
                m::INFINITIVE => Some(CoreMood::Infinitive),
                _ => None,
            };
            clause.tam.negated = meaning.get(slot::NEGATION) != 0;
            clause.tam.question = meaning.get(slot::QUESTION) != 0;
            clause.pivot = match meaning.get(slot::VOICE) {
                m::PASSIVE => Pivot::Passive,
                m::REFLEXIVE => Pivot::Reflexive,
                _ => Pivot::Actor,
            };
        }
        MeaningNode::Nominal(nom) => {
            let from_bare_who = meaning.get(slot::OWNER + slot::PERSON) == 0 && meaning.bare();
            nom.owner = read_spec(slot::OWNER).or_else(|| {
                if meaning.bare() {
                    read_spec(slot::WHO)
                } else {
                    None
                }
            });
            nom.number = loose_number;
            nom.loose_clusivity = loose_clusivity;
            if from_bare_who {
                if let Some(ArgSlot::Pron(ref mut spec)) = nom.owner {
                    if spec.number.is_none() && nom.number.is_some() {
                        spec.number = nom.number.take();
                    }
                    if spec.clusivity.is_none() && nom.loose_clusivity.is_some() {
                        spec.clusivity = nom.loose_clusivity.take();
                    }
                }
            }
            nom.possessive_mark = meaning.get(slot::POSSESSIVE) != 0;
            let case = match meaning.get(slot::CASE) {
                m::LOCATIVE => Some(SemCase::Locative),
                m::DATIVE => Some(SemCase::Dative),
                m::INSTRUMENTAL => Some(SemCase::Instrumental),
                m::ABLATIVE => Some(SemCase::Ablative),
                m::ALLATIVE => Some(SemCase::Allative),
                m::GENITIVE => Some(SemCase::Genitive),
                _ => None,
            };
            if let Some(c) = case {
                nom.cases.push(c);
            }
        }
        MeaningNode::Modifier(modifier) => {
            modifier.degree = match meaning.get(slot::DEGREE) {
                m::COMPARATIVE => Some(SemDegree::Comparative),
                m::SUPERLATIVE => Some(SemDegree::Superlative),
                _ => None,
            };
        }
        MeaningNode::Wrap { .. } => {}
    }

    NodeBuildOutput {
        node,
        conflicts,
        concord_absorbed: concord,
        unsupported_pieces: Vec::new(),
        deriv_depth_exceeded: Vec::new(),
    }
}
