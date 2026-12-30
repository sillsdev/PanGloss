//! Unit tests for `node_builder`, POS/transition helpers, circumfixes, and `ir_export`.

use std::collections::BTreeMap;

use pg_grammar_model::catalog::{CatalogMsa, CatalogMsaKind, CatalogPos};
use pg_grammar_model::sem_op::{
    CompiledMsaSemantics, SemAspect, SemCase, SemClauseLink, SemClusivity, SemDefiniteness,
    SemDerivOp, SemGender, SemMood, SemNumber, SemOp, SemOpSource, SemPerson, SemRole, SemTense,
};

use crate::lexicon::{LexEntry, Lexicon, Sense};
use crate::matching::{covers, is_circumfix_pair, Word};
use crate::meaning::{self as m, slot, Meaning};
use crate::meaning_node::{
    ArgSlot, ConflictKind, CoreMood, DerivationOp, EvidOp, LexHead, MeaningNode, ModalOp,
    MsaPosTransition, NodeBuildInput, NodePieceInput, NomHead, PosCat, Predicate, RealizationTier,
    ValencyOp, WrapOp,
};
use crate::node_builder::{build_meaning_node, meaning_to_node};
use crate::{
    translate, translate_with_mode, Kind, Piece, Position, Source, TranslateMode, Uncertain,
};

fn head(entry: &str) -> LexHead {
    LexHead {
        entry: entry.to_string(),
        msa: Some(format!("m-{entry}")),
        sense_id: None,
        complex_form_id: None,
        is_proper_name: false,
        root_key: None,
    }
}

fn piece(
    place: usize,
    entry: &str,
    kind: Kind,
    position: Option<Position>,
    ops: Vec<SemOp>,
) -> NodePieceInput {
    NodePieceInput {
        place,
        entry: entry.to_string(),
        msa: format!("m-{entry}-{place}"),
        kind,
        position,
        ops,
        sem_source: SemOpSource::FwCatalogId,
        ambiguous: false,
        pos_transition: MsaPosTransition::default(),
        is_circumfix_pair_secondary: false,
    }
}

#[test]
fn recursive_nominal_pl_poss_loc_rel_pl_abl_separates_inner_and_outer_layers() {
    let input = NodeBuildInput {
        head: head("zor"),
        head_pos: PosCat::Noun,
        pieces: vec![
            piece(
                1,
                "suf-pl-a",
                Kind::Inflectional,
                Some(Position::Suffix),
                vec![SemOp::LooseNumber {
                    value: SemNumber::Plural,
                }],
            ),
            piece(
                2,
                "suf-1sg",
                Kind::Inflectional,
                Some(Position::Suffix),
                vec![
                    SemOp::Person {
                        role: SemRole::Unspecified,
                        value: SemPerson::First,
                    },
                    SemOp::Number {
                        role: SemRole::Unspecified,
                        value: SemNumber::Singular,
                    },
                ],
            ),
            piece(
                3,
                "suf-loc",
                Kind::Inflectional,
                Some(Position::Suffix),
                vec![SemOp::Case {
                    value: SemCase::Locative,
                }],
            ),
            piece(
                4,
                "suf-rel",
                Kind::Derivational,
                Some(Position::Suffix),
                vec![SemOp::ClauseLink {
                    value: SemClauseLink::Rel,
                }],
            ),
            piece(
                5,
                "suf-pl-b",
                Kind::Inflectional,
                Some(Position::Suffix),
                vec![SemOp::LooseNumber {
                    value: SemNumber::Plural,
                }],
            ),
            piece(
                6,
                "suf-abl",
                Kind::Inflectional,
                Some(Position::Suffix),
                vec![SemOp::Case {
                    value: SemCase::Ablative,
                }],
            ),
        ],
    };

    let out = build_meaning_node(&input);
    assert!(out.conflicts.is_empty(), "{:?}", out.conflicts);
    assert!(out.unsupported_pieces.is_empty());
    assert!(out.deriv_depth_exceeded.is_empty());

    let MeaningNode::Nominal(outer) = out.node else {
        panic!("expected outer Nominal");
    };
    assert_eq!(outer.number, Some(SemNumber::Plural));
    assert_eq!(outer.cases, vec![SemCase::Ablative]);
    assert!(outer.owner.is_none());

    let NomHead::Derived {
        op: DerivationOp::Relativizer,
        inner,
        piece: 4,
    } = *outer.head
    else {
        panic!("expected Relativizer derivation");
    };
    let MeaningNode::Nominal(inner_nom) = *inner else {
        panic!("expected inner Nominal");
    };
    assert_eq!(inner_nom.number, Some(SemNumber::Plural));
    assert_eq!(inner_nom.cases, vec![SemCase::Locative]);
    assert_eq!(
        inner_nom.owner,
        Some(ArgSlot::Pron(crate::meaning_node::PersonSpec {
            person: Some(SemPerson::First),
            number: Some(SemNumber::Singular),
            gender: None,
            clusivity: None,
        }))
    );
}

#[test]
fn copula_on_noun_keeps_subject_distinct_from_owner() {
    // Bare noun + 1SG -> Nominal.owner
    let bare = build_meaning_node(&NodeBuildInput {
        head: head("bela"),
        head_pos: PosCat::Noun,
        pieces: vec![piece(
            1,
            "suf-1sg",
            Kind::Inflectional,
            Some(Position::Suffix),
            vec![
                SemOp::Person {
                    role: SemRole::Unspecified,
                    value: SemPerson::First,
                },
                SemOp::Number {
                    role: SemRole::Unspecified,
                    value: SemNumber::Singular,
                },
            ],
        )],
    });
    let MeaningNode::Nominal(nom) = bare.node else {
        panic!("expected Nominal");
    };
    assert!(nom.owner.is_some());

    // Noun + LOC + portmanteau(COP + 1SG) -> Clause(Copula(Nominal { cases: [Locative], owner: None }), actor: 1SG)
    let cop = build_meaning_node(&NodeBuildInput {
        head: head("bela"),
        head_pos: PosCat::Noun,
        pieces: vec![
            piece(
                1,
                "suf-loc",
                Kind::Inflectional,
                Some(Position::Suffix),
                vec![SemOp::Case {
                    value: SemCase::Locative,
                }],
            ),
            piece(
                2,
                "suf-cop-1sg",
                Kind::Inflectional,
                Some(Position::Suffix),
                vec![
                    SemOp::Deriv {
                        value: SemDerivOp::Cop,
                    },
                    SemOp::Person {
                        role: SemRole::Unspecified,
                        value: SemPerson::First,
                    },
                    SemOp::Number {
                        role: SemRole::Unspecified,
                        value: SemNumber::Singular,
                    },
                ],
            ),
        ],
    });
    assert!(cop.conflicts.is_empty(), "{:?}", cop.conflicts);
    assert!(cop.deriv_depth_exceeded.is_empty());
    let MeaningNode::Clause(clause) = cop.node else {
        panic!("expected Clause");
    };
    let Predicate::Copula { inner } = *clause.pred else {
        panic!("expected Copula predicate");
    };
    let MeaningNode::Nominal(inner_nom) = *inner else {
        panic!("expected Nominal inside Copula");
    };
    assert_eq!(inner_nom.cases, vec![SemCase::Locative]);
    assert!(inner_nom.owner.is_none());
    assert_eq!(
        clause.args.actor,
        Some(ArgSlot::Pron(crate::meaning_node::PersonSpec {
            person: Some(SemPerson::First),
            number: Some(SemNumber::Singular),
            gender: None,
            clusivity: None,
        }))
    );
}

#[test]
fn stacked_cases_preserve_inner_to_outer_order_without_conflict() {
    let out = build_meaning_node(&NodeBuildInput {
        head: head("tula"),
        head_pos: PosCat::Noun,
        pieces: vec![
            piece(
                1,
                "suf-loc",
                Kind::Inflectional,
                Some(Position::Suffix),
                vec![SemOp::Case {
                    value: SemCase::Locative,
                }],
            ),
            piece(
                2,
                "suf-abl",
                Kind::Inflectional,
                Some(Position::Suffix),
                vec![SemOp::Case {
                    value: SemCase::Ablative,
                }],
            ),
        ],
    });
    assert!(out.conflicts.is_empty());
    let MeaningNode::Nominal(nom) = out.node else {
        panic!("expected Nominal");
    };
    assert_eq!(nom.cases, vec![SemCase::Locative, SemCase::Ablative]);
}

#[test]
fn circumfix_pairs_suppress_affix_order_and_unify_idempotently() {
    let lex = Lexicon::new(vec![
        (
            "e-stem".into(),
            LexEntry {
                msas: vec!["m-stem".into()],
                senses: vec![Sense {
                    id: "s-stem".into(),
                    msa: Some("m-stem".into()),
                    gloss: "zorp".into(),
                }],
                complex_forms: vec![],
                heads: vec![("m-stem".into(), crate::word_forms::HeadKind::Verb)],
            },
        ),
        (
            "e-circ".into(),
            LexEntry {
                msas: vec!["m-circ".into()],
                senses: vec![],
                complex_forms: vec![],
                heads: vec![],
            },
        ),
    ]);
    let pre = Piece {
        entry: "e-circ".into(),
        msa: "m-circ".into(),
        infl_type: None,
        kind: Kind::Derivational,
        position: None,
        place: 0,
        gloss: None,
        root: None,
    };
    let stem = Piece {
        entry: "e-stem".into(),
        msa: "m-stem".into(),
        infl_type: None,
        kind: Kind::Stem,
        position: None,
        place: 1,
        gloss: None,
        root: None,
    };
    let suf = Piece {
        entry: "e-circ".into(),
        msa: "m-circ".into(),
        infl_type: None,
        kind: Kind::Derivational,
        position: None,
        place: 2,
        gloss: None,
        root: None,
    };
    assert!(is_circumfix_pair(&pre, &suf));
    let pieces = vec![pre, stem, suf];
    let word = Word::new(&lex, &pieces);
    let cov = &covers(&lex, &word)[0];
    assert!(!word.order_in_doubt(cov));
    assert_eq!(word.circumfix_secondaries(), vec![2]);

    // Distinct entries with position: None are NOT circumfix pairs.
    let other_pre = Piece {
        entry: "e-tala".into(),
        msa: "m-tala".into(),
        infl_type: None,
        kind: Kind::Derivational,
        position: None,
        place: 0,
        gloss: None,
        root: None,
    };
    let other_suf = Piece {
        entry: "e-moro".into(),
        msa: "m-moro".into(),
        infl_type: None,
        kind: Kind::Derivational,
        position: None,
        place: 2,
        gloss: None,
        root: None,
    };
    assert!(!is_circumfix_pair(&other_pre, &other_suf));

    // Builder idempotent unification with circumfix secondary.
    let mut secondary = piece(
        2,
        "e-circ",
        Kind::Derivational,
        None,
        vec![SemOp::Deriv {
            value: SemDerivOp::Nmlz,
        }],
    );
    secondary.is_circumfix_pair_secondary = true;
    let out = build_meaning_node(&NodeBuildInput {
        head: head("e-stem"),
        head_pos: PosCat::Verb,
        pieces: vec![
            piece(
                0,
                "e-circ",
                Kind::Derivational,
                None,
                vec![SemOp::Deriv {
                    value: SemDerivOp::Nmlz,
                }],
            ),
            secondary,
        ],
    });
    assert!(out.conflicts.is_empty());
    assert!(out.deriv_depth_exceeded.is_empty());
    assert!(out
        .concord_absorbed
        .iter()
        .any(|c| c.piece == Some(2) && c.reason == "extended exponent"));
}

#[test]
fn named_slot_conflict_identifies_both_pieces() {
    let out = build_meaning_node(&NodeBuildInput {
        head: head("vako"),
        head_pos: PosCat::Verb,
        pieces: vec![
            piece(
                1,
                "suf-pst",
                Kind::Inflectional,
                Some(Position::Suffix),
                vec![SemOp::Tense {
                    value: SemTense::Past,
                }],
            ),
            piece(
                2,
                "suf-fut",
                Kind::Inflectional,
                Some(Position::Suffix),
                vec![SemOp::Tense {
                    value: SemTense::Future,
                }],
            ),
        ],
    });
    assert_eq!(out.conflicts.len(), 1);
    let c = &out.conflicts[0];
    assert_eq!(c.kind, ConflictKind::SlotValueMismatch);
    assert_eq!(c.layer_path, "root");
    assert_eq!(c.piece_a, 1);
    assert_eq!(c.piece_b, Some(2));
    assert_eq!(c.msa_a, "m-suf-pst-1");
    assert_eq!(c.msa_b.as_deref(), Some("m-suf-fut-2"));
}

#[test]
fn valency_plus_one_derivation_allowed_while_double_category_derivation_capped() {
    // Valency (Passive) + 1 category-changing derivation (Nmlz) -> allowed.
    let val_plus_nmlz = build_meaning_node(&NodeBuildInput {
        head: head("kema"),
        head_pos: PosCat::Verb,
        pieces: vec![
            piece(
                1,
                "suf-pass",
                Kind::Derivational,
                Some(Position::Suffix),
                vec![SemOp::Deriv {
                    value: SemDerivOp::Pass,
                }],
            ),
            piece(
                2,
                "suf-nmlz",
                Kind::Derivational,
                Some(Position::Suffix),
                vec![SemOp::Deriv {
                    value: SemDerivOp::Nmlz,
                }],
            ),
        ],
    });
    assert!(val_plus_nmlz.conflicts.is_empty());
    assert!(val_plus_nmlz.deriv_depth_exceeded.is_empty());
    let MeaningNode::Nominal(nom) = val_plus_nmlz.node else {
        panic!("expected outer Nominal");
    };
    let NomHead::Derived {
        op: DerivationOp::Nmlz,
        inner,
        ..
    } = *nom.head
    else {
        panic!("expected Nmlz");
    };
    let MeaningNode::Clause(clause) = *inner else {
        panic!("expected inner Clause");
    };
    assert!(matches!(
        *clause.pred,
        Predicate::Valency {
            op: ValencyOp::Passive,
            ..
        }
    ));

    // 2x category-changing derivations (Priv + Nmlz) -> capped at depth 1.
    let double = build_meaning_node(&NodeBuildInput {
        head: head("pira"),
        head_pos: PosCat::Noun,
        pieces: vec![
            piece(
                1,
                "suf-priv",
                Kind::Derivational,
                Some(Position::Suffix),
                vec![SemOp::Deriv {
                    value: SemDerivOp::Priv,
                }],
            ),
            piece(
                2,
                "suf-nmlz",
                Kind::Derivational,
                Some(Position::Suffix),
                vec![SemOp::Deriv {
                    value: SemDerivOp::Nmlz,
                }],
            ),
        ],
    });
    assert_eq!(double.deriv_depth_exceeded, vec![2]);
}

#[test]
fn modals_evidentials_and_connegative_build_outer_wraps() {
    let out = build_meaning_node(&NodeBuildInput {
        head: head("duno"),
        head_pos: PosCat::Verb,
        pieces: vec![
            piece(
                1,
                "suf-abil-neg",
                Kind::Inflectional,
                Some(Position::Suffix),
                vec![
                    SemOp::Mood {
                        value: SemMood::Ability,
                    },
                    SemOp::Negation,
                ],
            ),
            piece(
                2,
                "suf-evid",
                Kind::Inflectional,
                Some(Position::Suffix),
                vec![SemOp::Mood {
                    value: SemMood::Reportative,
                }],
            ),
            piece(
                3,
                "suf-conneg",
                Kind::Inflectional,
                Some(Position::Suffix),
                vec![SemOp::Mood {
                    value: SemMood::Connegative,
                }],
            ),
        ],
    });
    assert!(out.conflicts.is_empty());
    let MeaningNode::Wrap {
        op: WrapOp::Connegative,
        inner: w1,
        ..
    } = out.node
    else {
        panic!("expected Connegative outer wrap");
    };
    let MeaningNode::Wrap {
        op: WrapOp::Evidential {
            op: EvidOp::Reportative,
        },
        inner: w2,
        ..
    } = *w1
    else {
        panic!("expected Reportative wrap");
    };
    assert!(matches!(
        *w2,
        MeaningNode::Wrap {
            op: WrapOp::Modal {
                op: ModalOp::Ability,
                negated: true
            },
            ..
        }
    ));
}

#[test]
fn meaning_to_node_preserves_clause_and_nominal_parity() {
    let verb_meaning = Meaning::from_slots(&[
        (slot::WHO + slot::PERSON, 2),
        (slot::WHO + slot::NUMBER, m::PLURAL),
        (slot::WHOM + slot::PERSON, 3),
        (slot::WHOM + slot::GENDER, m::FEMININE),
        (slot::TENSE, m::PAST),
        (slot::ASPECT, m::PERFECT),
        (slot::MOOD, m::CONDITIONAL),
        (slot::NEGATION, 1),
        (slot::QUESTION, 1),
        (slot::VOICE, m::PASSIVE),
    ]);
    let out = meaning_to_node(head("lopa"), PosCat::Verb, &verb_meaning);
    assert!(out.conflicts.is_empty());
    let MeaningNode::Clause(clause) = out.node else {
        panic!("expected Clause");
    };
    assert_eq!(clause.tam.tense, Some(SemTense::Past));
    assert_eq!(clause.tam.aspects, vec![SemAspect::Perfect]);
    assert_eq!(clause.tam.mood, Some(CoreMood::Conditional));
    assert!(clause.tam.negated);
    assert!(clause.tam.question);
    assert_eq!(clause.pivot, crate::meaning_node::Pivot::Passive);
    assert!(matches!(
        clause.args.patient,
        Some(ArgSlot::Pron(ref p))
            if p.person == Some(SemPerson::Third) && p.gender == Some(SemGender::Feminine)
    ));

    let noun_meaning = Meaning::from_slots(&[
        (slot::LOOSE_NUMBER, m::PLURAL),
        (slot::OWNER + slot::PERSON, 1),
        (slot::OWNER + slot::CLUSIVITY, m::INCLUSIVE),
        (slot::CASE, m::LOCATIVE),
        (slot::POSSESSIVE, 1),
    ]);
    let out = meaning_to_node(head("pelo"), PosCat::Noun, &noun_meaning);
    assert!(out.conflicts.is_empty());
    let MeaningNode::Nominal(nom) = out.node else {
        panic!("expected Nominal");
    };
    assert_eq!(nom.number, Some(SemNumber::Plural));
    assert_eq!(nom.cases, vec![SemCase::Locative]);
    assert!(nom.possessive_mark);
    assert!(matches!(
        nom.owner,
        Some(ArgSlot::Pron(ref p))
            if p.person == Some(SemPerson::First) && p.clusivity == Some(SemClusivity::Inclusive)
    ));
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn ir_reading_builds_gloss_independent_meaning_node_when_stem_gloss_is_empty() {
    let mut lex = Lexicon::new(vec![
        (
            "e-zor".into(),
            LexEntry {
                msas: vec!["m-zor".into()],
                senses: vec![Sense {
                    id: "s-zor".into(),
                    msa: Some("m-zor".into()),
                    gloss: String::new(),
                }],
                complex_forms: vec![],
                heads: vec![("m-zor".into(), crate::word_forms::HeadKind::Noun)],
            },
        ),
        (
            "e-def".into(),
            LexEntry {
                msas: vec!["m-def".into()],
                senses: vec![],
                complex_forms: vec![],
                heads: vec![],
            },
        ),
    ]);
    lex.set_msa_sem_ops(
        "m-def".into(),
        CompiledMsaSemantics {
            alternatives: vec![vec![SemOp::Definiteness {
                value: SemDefiniteness::Definite,
            }]],
            source: SemOpSource::FwCatalogId,
            ambiguous: false,
            unmapped_reason: None,
        },
    );
    let pieces = vec![
        Piece {
            entry: "e-zor".into(),
            msa: "m-zor".into(),
            infl_type: None,
            kind: Kind::Stem,
            position: None,
            place: 0,
            gloss: None,
            root: None,
        },
        Piece {
            entry: "e-def".into(),
            msa: "m-def".into(),
            infl_type: None,
            kind: Kind::Inflectional,
            position: Some(Position::Suffix),
            place: 1,
            gloss: None,
            root: None,
        },
    ];
    let tr = translate_with_mode(&lex, &[pieces], TranslateMode::Ir);
    assert_eq!(tr.readings[0].source, Source::Literal);
    assert_eq!(tr.ir_readings.len(), 1);
    let ir = &tr.ir_readings[0];
    assert_eq!(ir.realization_tier, Some(RealizationTier::Tier3Fallback));
    let Some(MeaningNode::Nominal(nom)) = &ir.meaning_node else {
        panic!(
            "expected gloss-independent Nominal meaning_node, got {:?}",
            ir.meaning_node
        );
    };
    assert_eq!(nom.definiteness, Some(SemDefiniteness::Definite));
}

#[test]
fn literal_emits_bracketed_marker_instead_of_silently_dropping_unmapped_inflection() {
    let lex = Lexicon::new(vec![
        (
            "e-v".into(),
            LexEntry {
                msas: vec!["m-v".into()],
                senses: vec![Sense {
                    id: "s-v".into(),
                    msa: Some("m-v".into()),
                    gloss: "glop".into(),
                }],
                complex_forms: vec![],
                heads: vec![("m-v".into(), crate::word_forms::HeadKind::Verb)],
            },
        ),
        (
            "e-x".into(),
            LexEntry {
                msas: vec!["m-x".into()],
                senses: vec![Sense {
                    id: "s-x".into(),
                    msa: Some("m-x".into()),
                    gloss: "MYSTTAG".into(),
                }],
                complex_forms: vec![],
                heads: vec![],
            },
        ),
    ]);
    let pieces = vec![
        Piece {
            entry: "e-v".into(),
            msa: "m-v".into(),
            infl_type: None,
            kind: Kind::Stem,
            position: None,
            place: 0,
            gloss: None,
            root: None,
        },
        Piece {
            entry: "e-x".into(),
            msa: "m-x".into(),
            infl_type: None,
            kind: Kind::Inflectional,
            position: Some(Position::Suffix),
            place: 1,
            gloss: None,
            root: None,
        },
    ];
    let tr = translate(&lex, &[pieces]);
    assert_eq!(tr.readings[0].source, Source::Literal);
    assert_eq!(tr.readings[0].text, "glop-[MYSTTAG]");
    assert!(tr.readings[0].uncertain.contains(&Uncertain::NotSaid));
}

#[test]
fn lexicon_pos_cat_proper_noun_and_transitions_from_catalog() {
    let en = |s: &str| BTreeMap::from([("en".to_string(), s.to_string())]);
    let mut parts_of_speech = BTreeMap::new();
    parts_of_speech.insert(
        "pos-v".into(),
        CatalogPos {
            abbr: en("v"),
            name: en("Verb"),
            catalog_source_id: Some("Verb".into()),
        },
    );
    parts_of_speech.insert(
        "pos-n".into(),
        CatalogPos {
            abbr: en("n"),
            name: en("Noun"),
            catalog_source_id: Some("Noun".into()),
        },
    );
    parts_of_speech.insert(
        "pos-pn-id".into(),
        CatalogPos {
            abbr: en("x"),
            name: en("Place"),
            catalog_source_id: Some("ProperNoun".into()),
        },
    );
    parts_of_speech.insert(
        "pos-pn-abbr".into(),
        CatalogPos {
            abbr: en("nprop"),
            name: en("Name"),
            catalog_source_id: None,
        },
    );
    parts_of_speech.insert(
        "pos-pn-name".into(),
        CatalogPos {
            abbr: en("nm"),
            name: en("Proper Noun"),
            catalog_source_id: None,
        },
    );

    let msas = vec![
        CatalogMsa {
            id: "m-pn-1".into(),
            kind: CatalogMsaKind::Stem,
            part_of_speech: Some("pos-pn-id".into()),
            from_part_of_speech: None,
            to_part_of_speech: None,
            sem_ops: None,
        },
        CatalogMsa {
            id: "m-pn-2".into(),
            kind: CatalogMsaKind::Stem,
            part_of_speech: Some("pos-pn-abbr".into()),
            from_part_of_speech: None,
            to_part_of_speech: None,
            sem_ops: None,
        },
        CatalogMsa {
            id: "m-pn-3".into(),
            kind: CatalogMsaKind::Stem,
            part_of_speech: Some("pos-pn-name".into()),
            from_part_of_speech: None,
            to_part_of_speech: None,
            sem_ops: None,
        },
        CatalogMsa {
            id: "m-deriv".into(),
            kind: CatalogMsaKind::Derivational,
            part_of_speech: None,
            from_part_of_speech: Some("pos-v".into()),
            to_part_of_speech: Some("pos-n".into()),
            sem_ops: None,
        },
    ];
    let mut lex = Lexicon::default();
    lex.populate_pos_metadata(&parts_of_speech, &msas, &BTreeMap::new());
    assert!(lex.is_proper_noun("e-pn", "m-pn-1"));
    assert!(lex.is_proper_noun("e-pn", "m-pn-2"));
    assert!(lex.is_proper_noun("e-pn", "m-pn-3"));
    assert_eq!(lex.pos_cat("e-pn", "m-pn-1"), Some(PosCat::ProperNoun));
    assert_eq!(
        lex.msa_pos_transition("m-deriv"),
        MsaPosTransition {
            from: Some(PosCat::Verb),
            to: Some(PosCat::Noun),
        }
    );
}

#[test]
fn prefix_inflection_scopes_outside_suffix_derivation_for_pl_sing_agent() {
    // PL (prefix, Infl) - sing (stem) - AGENT (suffix, Deriv) -> Nominal(AgentNmlz(Clause(sing)), number: Plural).
    let out = build_meaning_node(&NodeBuildInput {
        head: head("sing"),
        head_pos: PosCat::Verb,
        pieces: vec![
            piece(
                0,
                "pre-pl",
                Kind::Inflectional,
                Some(Position::Prefix),
                vec![SemOp::LooseNumber {
                    value: SemNumber::Plural,
                }],
            ),
            piece(
                2,
                "suf-agent",
                Kind::Derivational,
                Some(Position::Suffix),
                vec![SemOp::Deriv {
                    value: SemDerivOp::AgentNmlz,
                }],
            ),
        ],
    });
    assert!(out.conflicts.is_empty(), "{:?}", out.conflicts);
    let MeaningNode::Nominal(nom) = out.node else {
        panic!("expected outer Nominal, got {:?}", out.node);
    };
    assert_eq!(nom.number, Some(SemNumber::Plural));
    let NomHead::Derived {
        op: DerivationOp::AgentNmlz,
        inner,
        piece: 2,
    } = *nom.head
    else {
        panic!("expected AgentNmlz derivation");
    };
    let MeaningNode::Clause(inner_clause) = *inner else {
        panic!("expected inner Clause");
    };
    assert_eq!(inner_clause.loose_number, None);

    // Outer PL (prefix, Infl) - inner CAUS (prefix, Deriv) - sing - AGENT (suffix, Deriv).
    let nested = build_meaning_node(&NodeBuildInput {
        head: head("sing"),
        head_pos: PosCat::Verb,
        pieces: vec![
            piece(
                0,
                "pre-pl",
                Kind::Inflectional,
                Some(Position::Prefix),
                vec![SemOp::LooseNumber {
                    value: SemNumber::Plural,
                }],
            ),
            piece(
                1,
                "pre-caus",
                Kind::Derivational,
                Some(Position::Prefix),
                vec![SemOp::Deriv {
                    value: SemDerivOp::Caus,
                }],
            ),
            piece(
                3,
                "suf-agent",
                Kind::Derivational,
                Some(Position::Suffix),
                vec![SemOp::Deriv {
                    value: SemDerivOp::AgentNmlz,
                }],
            ),
        ],
    });
    assert!(nested.conflicts.is_empty(), "{:?}", nested.conflicts);
    let MeaningNode::Nominal(nom2) = nested.node else {
        panic!("expected outer Nominal");
    };
    assert_eq!(nom2.number, Some(SemNumber::Plural));
    let NomHead::Derived {
        op: DerivationOp::AgentNmlz,
        inner: inner2,
        piece: 3,
    } = *nom2.head
    else {
        panic!("expected AgentNmlz derivation");
    };
    let MeaningNode::Clause(inner_clause2) = *inner2 else {
        panic!("expected inner Clause");
    };
    assert_eq!(inner_clause2.loose_number, None);
    assert!(matches!(
        *inner_clause2.pred,
        Predicate::Valency {
            op: ValencyOp::Causative,
            ..
        }
    ));
}

#[test]
fn same_side_inner_inflections_stay_contiguous_before_prefix_derivation() {
    // NMLZ (0) - 1SG (1) - PST (2) - sing (stem) - AGENT (4): PST and 1SG must both stay inside NMLZ.
    let out = build_meaning_node(&NodeBuildInput {
        head: head("sing"),
        head_pos: PosCat::Verb,
        pieces: vec![
            piece(
                0,
                "pre-nmlz",
                Kind::Derivational,
                Some(Position::Prefix),
                vec![SemOp::Deriv {
                    value: SemDerivOp::Nmlz,
                }],
            ),
            piece(
                1,
                "pre-1sg",
                Kind::Inflectional,
                Some(Position::Prefix),
                vec![
                    SemOp::Person {
                        role: SemRole::Who,
                        value: SemPerson::First,
                    },
                    SemOp::Number {
                        role: SemRole::Who,
                        value: SemNumber::Singular,
                    },
                ],
            ),
            piece(
                2,
                "pre-pst",
                Kind::Inflectional,
                Some(Position::Prefix),
                vec![SemOp::Tense {
                    value: SemTense::Past,
                }],
            ),
            piece(
                4,
                "suf-agent",
                Kind::Derivational,
                Some(Position::Suffix),
                vec![SemOp::Deriv {
                    value: SemDerivOp::AgentNmlz,
                }],
            ),
        ],
    });
    assert!(
        !out.conflicts
            .iter()
            .any(|c| c.piece_a == 1 || c.piece_b == Some(1)),
        "1SG must not split onto outer Nominal: {:?}",
        out.conflicts
    );
    let MeaningNode::Nominal(outer) = out.node else {
        panic!("expected outer Nominal, got {:?}", out.node);
    };
    let NomHead::Derived {
        op: DerivationOp::AgentNmlz,
        inner: nmlz_node,
        piece: 4,
    } = *outer.head
    else {
        panic!("expected outer AgentNmlz");
    };
    let MeaningNode::Nominal(nmlz) = *nmlz_node else {
        panic!("expected inner Nmlz Nominal");
    };
    let NomHead::Derived {
        op: DerivationOp::Nmlz,
        inner: clause_node,
        piece: 0,
    } = *nmlz.head
    else {
        panic!("expected inner Nmlz");
    };
    let MeaningNode::Clause(inner_clause) = *clause_node else {
        panic!("expected inner Clause");
    };
    assert_eq!(inner_clause.tam.tense, Some(SemTense::Past));
    assert!(matches!(
        inner_clause.args.actor,
        Some(ArgSlot::Pron(ref p))
            if p.person == Some(SemPerson::First) && p.number == Some(SemNumber::Singular)
    ));
}
