//! End-to-end Slice 4 tests using only invented morphemes and words.

use pg_grammar_model::sem_op::{
    CompiledMsaSemantics, SemAspect, SemCase, SemClauseLink, SemDefiniteness, SemDerivOp, SemMood,
    SemNumber, SemOp, SemOpSource, SemPerson, SemRole, SemTense, SemVoiceFocus,
};

use crate::lexicon::{LexEntry, Lexicon, Sense};
use crate::meaning_node::{MsaPosTransition, PosCat, RealizationTier};
use crate::readings::{translate_with_mode, Reading, Source, TranslateMode, Uncertain, Why};
use crate::{Kind, Piece, Position};

fn sense(id: &str, msa: &str, gloss: &str) -> Sense {
    Sense {
        id: id.to_string(),
        msa: Some(msa.to_string()),
        gloss: gloss.to_string(),
    }
}

fn lex_entry(id: &str, msa: &str, gloss: &str) -> (String, LexEntry) {
    (
        id.to_string(),
        LexEntry {
            msas: vec![msa.to_string()],
            senses: vec![sense(&format!("{id}.s1"), msa, gloss)],
            complex_forms: Vec::new(),
            heads: Vec::new(),
        },
    )
}

fn make_lex(mut entries: Vec<(String, LexEntry)>) -> Lexicon {
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    Lexicon::new(entries)
}

fn sem(ops: Vec<SemOp>) -> CompiledMsaSemantics {
    CompiledMsaSemantics {
        alternatives: vec![ops],
        source: SemOpSource::FwCatalogId,
        ambiguous: false,
        unmapped_reason: None,
    }
}

fn piece(entry: &str, msa: &str, kind: Kind, position: Option<Position>, place: usize) -> Piece {
    Piece {
        entry: entry.to_string(),
        msa: msa.to_string(),
        infl_type: None,
        kind,
        position,
        place,
        gloss: None,
        root: None,
    }
}

fn register_pos(lex: &mut Lexicon, msa: &str, pos: PosCat) {
    use pg_grammar_model::catalog::{CatalogMsa, CatalogMsaKind, CatalogPos};
    use std::collections::BTreeMap;

    let (source_id, name, abbr) = match pos {
        PosCat::Verb => ("Verb", "Verb", "v"),
        PosCat::Noun => ("Noun", "Noun", "n"),
        PosCat::ProperNoun => ("ProperNoun", "Proper noun", "nprop"),
        PosCat::Adjective => ("Adjective", "Adjective", "adj"),
        PosCat::Adverb => ("Adverb", "Adverb", "adv"),
        PosCat::Numeral => ("Numeral", "Numeral", "num"),
        PosCat::Other => ("Other", "Other", "x"),
    };
    let mut parts = BTreeMap::new();
    let pos_id = format!("pos-{source_id}");
    parts.insert(
        pos_id.clone(),
        CatalogPos {
            name: BTreeMap::from([("en".into(), name.into())]),
            abbr: BTreeMap::from([("en".into(), abbr.into())]),
            catalog_source_id: Some(source_id.into()),
        },
    );
    let msas = vec![CatalogMsa {
        id: msa.to_string(),
        kind: CatalogMsaKind::Stem,
        part_of_speech: Some(pos_id),
        from_part_of_speech: None,
        to_part_of_speech: None,
        sem_ops: None,
        inflection_class: None,
        feature_set: None,
    }];
    lex.populate_pos_metadata(&parts, &msas, &BTreeMap::new());
}

fn register_transition(lex: &mut Lexicon, msa: &str, from: PosCat, to: PosCat) {
    use pg_grammar_model::catalog::{CatalogMsa, CatalogMsaKind, CatalogPos};
    use std::collections::BTreeMap;

    let make_pos = |cat: PosCat| {
        let (sid, name, abbr) = match cat {
            PosCat::Verb => ("Verb", "Verb", "v"),
            PosCat::Noun => ("Noun", "Noun", "n"),
            PosCat::ProperNoun => ("ProperNoun", "Proper noun", "nprop"),
            PosCat::Adjective => ("Adjective", "Adjective", "adj"),
            PosCat::Adverb => ("Adverb", "Adverb", "adv"),
            PosCat::Numeral => ("Numeral", "Numeral", "num"),
            PosCat::Other => ("Other", "Other", "x"),
        };
        let id = format!("pos-{sid}");
        (
            id.clone(),
            CatalogPos {
                name: BTreeMap::from([("en".into(), name.into())]),
                abbr: BTreeMap::from([("en".into(), abbr.into())]),
                catalog_source_id: Some(sid.into()),
            },
        )
    };
    let (fid, fpos) = make_pos(from);
    let (tid, tpos) = make_pos(to);
    let mut parts = BTreeMap::new();
    parts.insert(fid.clone(), fpos);
    parts.insert(tid.clone(), tpos);
    let msas = vec![CatalogMsa {
        id: msa.to_string(),
        kind: CatalogMsaKind::Derivational,
        part_of_speech: None,
        from_part_of_speech: Some(fid),
        to_part_of_speech: Some(tid),
        sem_ops: None,
        inflection_class: None,
        feature_set: None,
    }];
    lex.populate_pos_metadata(&parts, &msas, &BTreeMap::new());
    assert_eq!(
        lex.msa_pos_transition(msa),
        MsaPosTransition {
            from: Some(from),
            to: Some(to),
        }
    );
}

fn first_reading(lex: &Lexicon, word: &[Piece]) -> Reading {
    let tr = translate_with_mode(lex, &[word.to_vec()], TranslateMode::Basic);
    tr.readings
        .into_iter()
        .next()
        .expect("at least one reading")
}

#[test]
fn recursive_nominal_pl_poss_loc_rel_pl_abl_end_to_end() {
    let mut lex = make_lex(vec![
        lex_entry("e-talu", "m-talu", "house"),
        lex_entry("e-pl", "m-pl", "PL"),
        lex_entry("e-poss1", "m-poss1", "1SG.POSS"),
        lex_entry("e-loc", "m-loc", "LOC"),
        lex_entry("e-rel", "m-rel", "REL"),
        lex_entry("e-abl", "m-abl", "ABL"),
    ]);
    register_pos(&mut lex, "m-talu", PosCat::Noun);
    lex.set_msa_sem_ops(
        "m-pl".into(),
        sem(vec![SemOp::Number {
            role: SemRole::Unspecified,
            value: SemNumber::Plural,
        }]),
    );
    lex.set_msa_sem_ops(
        "m-poss1".into(),
        sem(vec![
            SemOp::Person {
                role: SemRole::Owner,
                value: SemPerson::First,
            },
            SemOp::Number {
                role: SemRole::Owner,
                value: SemNumber::Singular,
            },
        ]),
    );
    lex.set_msa_sem_ops(
        "m-loc".into(),
        sem(vec![SemOp::Case {
            value: SemCase::Locative,
        }]),
    );
    lex.set_msa_sem_ops(
        "m-rel".into(),
        sem(vec![SemOp::ClauseLink {
            value: SemClauseLink::Rel,
        }]),
    );
    lex.set_msa_sem_ops(
        "m-abl".into(),
        sem(vec![SemOp::Case {
            value: SemCase::Ablative,
        }]),
    );

    let word = [
        piece("e-talu", "m-talu", Kind::Stem, None, 0),
        piece(
            "e-pl",
            "m-pl",
            Kind::Inflectional,
            Some(Position::Suffix),
            1,
        ),
        piece(
            "e-poss1",
            "m-poss1",
            Kind::Inflectional,
            Some(Position::Suffix),
            2,
        ),
        piece(
            "e-loc",
            "m-loc",
            Kind::Inflectional,
            Some(Position::Suffix),
            3,
        ),
        piece(
            "e-rel",
            "m-rel",
            Kind::Derivational,
            Some(Position::Suffix),
            4,
        ),
        piece(
            "e-pl",
            "m-pl",
            Kind::Inflectional,
            Some(Position::Suffix),
            5,
        ),
        piece(
            "e-abl",
            "m-abl",
            Kind::Inflectional,
            Some(Position::Suffix),
            6,
        ),
    ];
    let tr = translate_with_mode(&lex, &[word.to_vec()], TranslateMode::Ir);
    let r = &tr.readings[0];
    assert_eq!(r.source, Source::Composed, "reading={r:?}");
    assert!(
        r.text.contains("from"),
        "expected ablative outer wrap: {}",
        r.text
    );
    assert!(
        r.text.contains("in"),
        "expected locative inner wrap: {}",
        r.text
    );
    assert!(
        r.text.contains("houses"),
        "expected plural inner noun: {}",
        r.text
    );
    let ir = &tr.ir_readings[0];
    assert!(ir.meaning_node.is_some());
    assert_ne!(ir.realization_tier, Some(RealizationTier::Tier3Fallback));
}

#[test]
fn copula_on_noun_and_adjective_end_to_end() {
    let mut lex = make_lex(vec![
        lex_entry("e-nora", "m-nora", "baker"),
        lex_entry("e-bela", "m-bela", "tall"),
        lex_entry("e-cop", "m-cop", "COP"),
        lex_entry("e-1sg", "m-1sg", "1SG.SBJ"),
        lex_entry("e-pst", "m-pst", "PST"),
    ]);
    register_pos(&mut lex, "m-nora", PosCat::Noun);
    register_pos(&mut lex, "m-bela", PosCat::Adjective);
    lex.set_msa_sem_ops(
        "m-cop".into(),
        sem(vec![SemOp::Deriv {
            value: SemDerivOp::Cop,
        }]),
    );
    lex.set_msa_sem_ops(
        "m-1sg".into(),
        sem(vec![
            SemOp::Person {
                role: SemRole::Who,
                value: SemPerson::First,
            },
            SemOp::Number {
                role: SemRole::Who,
                value: SemNumber::Singular,
            },
        ]),
    );
    lex.set_msa_sem_ops(
        "m-pst".into(),
        sem(vec![SemOp::Tense {
            value: SemTense::Past,
        }]),
    );

    let noun_cop = [
        piece("e-nora", "m-nora", Kind::Stem, None, 0),
        piece(
            "e-cop",
            "m-cop",
            Kind::Derivational,
            Some(Position::Suffix),
            1,
        ),
        piece(
            "e-1sg",
            "m-1sg",
            Kind::Inflectional,
            Some(Position::Suffix),
            2,
        ),
        piece(
            "e-pst",
            "m-pst",
            Kind::Inflectional,
            Some(Position::Suffix),
            3,
        ),
    ];
    let r_noun = first_reading(&lex, &noun_cop);
    assert_eq!(r_noun.source, Source::Composed, "reading={r_noun:?}");
    assert_eq!(r_noun.text, "I was baker");

    let adj_cop = [
        piece("e-bela", "m-bela", Kind::Stem, None, 0),
        piece(
            "e-cop",
            "m-cop",
            Kind::Derivational,
            Some(Position::Suffix),
            1,
        ),
        piece(
            "e-1sg",
            "m-1sg",
            Kind::Inflectional,
            Some(Position::Suffix),
            2,
        ),
        piece(
            "e-pst",
            "m-pst",
            Kind::Inflectional,
            Some(Position::Suffix),
            3,
        ),
    ];
    let r_adj = first_reading(&lex, &adj_cop);
    assert_eq!(r_adj.source, Source::Composed, "reading={r_adj:?}");
    assert_eq!(r_adj.text, "I was tall");
}

#[test]
fn circumfix_pair_composes_without_affix_order_doubt() {
    let mut lex = make_lex(vec![
        lex_entry("e-mela", "m-mela", "walk"),
        lex_entry("e-circ", "m-circ", "NEG"),
    ]);
    register_pos(&mut lex, "m-mela", PosCat::Verb);
    lex.set_msa_sem_ops("m-circ".into(), sem(vec![SemOp::Negation]));

    // Same entry+MSA on both sides with `position: None` marks a paired circumfix.
    let word = [
        piece("e-circ", "m-circ", Kind::Inflectional, None, 0),
        piece("e-mela", "m-mela", Kind::Stem, None, 1),
        piece("e-circ", "m-circ", Kind::Inflectional, None, 2),
    ];
    let r = first_reading(&lex, &word);
    assert!(
        !r.uncertain.contains(&Uncertain::AffixOrder),
        "reading={r:?}"
    );
    assert!(r.text.contains("not"), "reading={r:?}");
}

#[test]
fn modals_evidentials_and_symmetrical_voice_end_to_end() {
    let mut lex = make_lex(vec![
        lex_entry("e-kora", "m-kora", "open"),
        lex_entry("e-1sg", "m-1sg", "1SG"),
        lex_entry("e-pot", "m-pot", "POT"),
        lex_entry("e-evid", "m-evid", "REP"),
        lex_entry("e-lfoc", "m-lfoc", "LFOC"),
    ]);
    register_pos(&mut lex, "m-kora", PosCat::Verb);
    lex.set_msa_sem_ops(
        "m-1sg".into(),
        sem(vec![
            SemOp::Person {
                role: SemRole::Who,
                value: SemPerson::First,
            },
            SemOp::Number {
                role: SemRole::Who,
                value: SemNumber::Singular,
            },
        ]),
    );
    lex.set_msa_sem_ops(
        "m-pot".into(),
        sem(vec![SemOp::Mood {
            value: SemMood::Potential,
        }]),
    );
    lex.set_msa_sem_ops(
        "m-evid".into(),
        sem(vec![SemOp::Mood {
            value: SemMood::Reportative,
        }]),
    );
    lex.set_msa_sem_ops(
        "m-lfoc".into(),
        sem(vec![SemOp::Voice {
            value: SemVoiceFocus::Locative,
        }]),
    );

    let word = [
        piece("e-kora", "m-kora", Kind::Stem, None, 0),
        piece(
            "e-1sg",
            "m-1sg",
            Kind::Inflectional,
            Some(Position::Suffix),
            1,
        ),
        piece(
            "e-pot",
            "m-pot",
            Kind::Inflectional,
            Some(Position::Suffix),
            2,
        ),
        piece(
            "e-evid",
            "m-evid",
            Kind::Inflectional,
            Some(Position::Suffix),
            3,
        ),
        piece(
            "e-lfoc",
            "m-lfoc",
            Kind::Inflectional,
            Some(Position::Suffix),
            4,
        ),
    ];
    let tr = translate_with_mode(&lex, &[word.to_vec()], TranslateMode::Ir);
    let r = &tr.readings[0];
    assert_eq!(r.source, Source::Composed, "reading={r:?}");
    assert!(r.text.contains("reportedly"), "text={}", r.text);
    assert!(r.text.contains("may"), "text={}", r.text);
    assert!(r.text.contains("loc. focus"), "text={}", r.text);
    assert_eq!(
        tr.ir_readings[0].realization_tier,
        Some(RealizationTier::Tier2Annotated)
    );
}

#[test]
fn single_affix_derivations_pos_shift_and_depth_cap() {
    let mut lex = make_lex(vec![
        lex_entry("e-tama", "m-tama", "build"),
        lex_entry("e-caus", "m-caus", "CAUS"),
        lex_entry("e-nmlz", "m-nmlz", "NMLZ"),
        lex_entry("e-ag", "m-ag", "AG"),
        lex_entry("e-dim", "m-dim", "DIM"),
        lex_entry("e-shift", "m-shift", "ADJ"),
        lex_entry("e-pl", "m-pl", "PL"),
    ]);
    register_pos(&mut lex, "m-tama", PosCat::Verb);
    register_transition(&mut lex, "m-shift", PosCat::Noun, PosCat::Adjective);
    lex.set_msa_sem_ops(
        "m-caus".into(),
        sem(vec![SemOp::Deriv {
            value: SemDerivOp::Caus,
        }]),
    );
    lex.set_msa_sem_ops(
        "m-nmlz".into(),
        sem(vec![SemOp::Deriv {
            value: SemDerivOp::Nmlz,
        }]),
    );
    lex.set_msa_sem_ops(
        "m-ag".into(),
        sem(vec![SemOp::Deriv {
            value: SemDerivOp::AgentNmlz,
        }]),
    );
    lex.set_msa_sem_ops(
        "m-dim".into(),
        sem(vec![SemOp::Deriv {
            value: SemDerivOp::Dim,
        }]),
    );
    lex.set_msa_sem_ops(
        "m-pl".into(),
        sem(vec![SemOp::Number {
            role: SemRole::Unspecified,
            value: SemNumber::Plural,
        }]),
    );

    // Valency (CAUS) + 1 category-changing derivation (NMLZ) -> allowed!
    let val_plus_nmlz = [
        piece("e-tama", "m-tama", Kind::Stem, None, 0),
        piece(
            "e-caus",
            "m-caus",
            Kind::Derivational,
            Some(Position::Suffix),
            1,
        ),
        piece(
            "e-nmlz",
            "m-nmlz",
            Kind::Derivational,
            Some(Position::Suffix),
            2,
        ),
    ];
    let r_ok = first_reading(&lex, &val_plus_nmlz);
    assert_eq!(r_ok.source, Source::Composed, "reading={r_ok:?}");
    assert!(
        !r_ok.uncertain.contains(&Uncertain::Literal),
        "reading={r_ok:?}"
    );

    // 2x category-changing derivations -> capped at MAX_DERIV_DEPTH = 1 (honest Tier 3 fallback).
    let double_deriv = [
        piece("e-tama", "m-tama", Kind::Stem, None, 0),
        piece(
            "e-nmlz",
            "m-nmlz",
            Kind::Derivational,
            Some(Position::Suffix),
            1,
        ),
        piece(
            "e-ag",
            "m-ag",
            Kind::Derivational,
            Some(Position::Suffix),
            2,
        ),
    ];
    let tr_cap = translate_with_mode(&lex, &[double_deriv.to_vec()], TranslateMode::Ir);
    let r_cap = &tr_cap.readings[0];
    assert_eq!(r_cap.source, Source::Literal, "reading={r_cap:?}");
    assert!(
        r_cap.uncertain.contains(&Uncertain::NotSaid),
        "reading={r_cap:?}"
    );
    assert_eq!(
        tr_cap.ir_readings[0].realization_tier,
        Some(RealizationTier::Tier3Fallback)
    );

    // From/ToPOS PosShift (Verb -> Noun).
    let mut noun_lex = make_lex(vec![
        lex_entry("e-sila", "m-sila", "paint"),
        lex_entry("e-shift", "m-shift", "N"),
    ]);
    register_pos(&mut noun_lex, "m-sila", PosCat::Verb);
    register_transition(&mut noun_lex, "m-shift", PosCat::Verb, PosCat::Noun);
    let shifted = [
        piece("e-sila", "m-sila", Kind::Stem, None, 0),
        piece(
            "e-shift",
            "m-shift",
            Kind::Derivational,
            Some(Position::Suffix),
            1,
        ),
    ];
    let r_shift = first_reading(&noun_lex, &shifted);
    assert_eq!(r_shift.source, Source::Composed, "reading={r_shift:?}");
    assert!(r_shift.text.contains("painting"), "text={}", r_shift.text);
}

#[test]
fn proper_noun_case_possessor_definiteness_copula_and_prop_to_adj() {
    let mut lex = make_lex(vec![
        lex_entry("e-kelnor", "m-kelnor", "Kelnor (city)"),
        lex_entry("e-loc", "m-loc", "LOC"),
        lex_entry("e-def", "m-def", "DEF"),
        lex_entry("e-cop", "m-cop", "COP"),
        lex_entry("e-poss1", "m-poss1", "1SG.POSS"),
        lex_entry("e-1sg", "m-1sg", "1SG.SBJ"),
        lex_entry("e-pst", "m-pst", "PST"),
        lex_entry("e-adjz", "m-adjz", "ADJZ"),
    ]);
    register_pos(&mut lex, "m-kelnor", PosCat::ProperNoun);
    register_transition(&mut lex, "m-adjz", PosCat::ProperNoun, PosCat::Adjective);
    lex.set_msa_sem_ops(
        "m-loc".into(),
        sem(vec![SemOp::Case {
            value: SemCase::Locative,
        }]),
    );
    lex.set_msa_sem_ops(
        "m-def".into(),
        sem(vec![SemOp::Definiteness {
            value: SemDefiniteness::Definite,
        }]),
    );
    lex.set_msa_sem_ops(
        "m-cop".into(),
        sem(vec![SemOp::Deriv {
            value: SemDerivOp::Cop,
        }]),
    );
    lex.set_msa_sem_ops(
        "m-poss1".into(),
        sem(vec![
            SemOp::Person {
                role: SemRole::Owner,
                value: SemPerson::First,
            },
            SemOp::Number {
                role: SemRole::Owner,
                value: SemNumber::Singular,
            },
        ]),
    );
    lex.set_msa_sem_ops(
        "m-1sg".into(),
        sem(vec![
            SemOp::Person {
                role: SemRole::Who,
                value: SemPerson::First,
            },
            SemOp::Number {
                role: SemRole::Who,
                value: SemNumber::Singular,
            },
        ]),
    );
    lex.set_msa_sem_ops(
        "m-pst".into(),
        sem(vec![SemOp::Tense {
            value: SemTense::Past,
        }]),
    );

    // Case + definiteness absorbed on proper name (no "the", capitalization preserved).
    let loc_def = [
        piece("e-kelnor", "m-kelnor", Kind::Stem, None, 0),
        piece(
            "e-def",
            "m-def",
            Kind::Inflectional,
            Some(Position::Suffix),
            1,
        ),
        piece(
            "e-loc",
            "m-loc",
            Kind::Inflectional,
            Some(Position::Suffix),
            2,
        ),
    ];
    let r = first_reading(&lex, &loc_def);
    assert_eq!(r.source, Source::Composed);
    assert_eq!(r.text, "in Kelnor");

    // Possessor on proper name.
    let poss = [
        piece("e-kelnor", "m-kelnor", Kind::Stem, None, 0),
        piece(
            "e-poss1",
            "m-poss1",
            Kind::Inflectional,
            Some(Position::Suffix),
            1,
        ),
    ];
    let r_poss = first_reading(&lex, &poss);
    assert_eq!(r_poss.text, "my Kelnor");

    // Copula on proper name.
    let cop = [
        piece("e-kelnor", "m-kelnor", Kind::Stem, None, 0),
        piece(
            "e-cop",
            "m-cop",
            Kind::Derivational,
            Some(Position::Suffix),
            1,
        ),
        piece(
            "e-1sg",
            "m-1sg",
            Kind::Inflectional,
            Some(Position::Suffix),
            2,
        ),
        piece(
            "e-pst",
            "m-pst",
            Kind::Inflectional,
            Some(Position::Suffix),
            3,
        ),
    ];
    let r_cop = first_reading(&lex, &cop);
    assert_eq!(r_cop.text, "I was Kelnor");

    // Prop -> Adj derivation preserves capitalization.
    let prop_adj = [
        piece("e-kelnor", "m-kelnor", Kind::Stem, None, 0),
        piece(
            "e-adjz",
            "m-adjz",
            Kind::Derivational,
            Some(Position::Suffix),
            1,
        ),
    ];
    let r_adj = first_reading(&lex, &prop_adj);
    assert_eq!(r_adj.source, Source::Composed, "reading={r_adj:?}");
    assert!(r_adj.text.contains("Kelnor"), "text={}", r_adj.text);
}

#[test]
fn source_literal_never_silently_drops_unmapped_inflection() {
    let mut lex = make_lex(vec![
        lex_entry("e-tama", "m-tama", "build"),
        lex_entry("e-pst", "m-pst", "PST"),
        lex_entry("e-zunk", "m-zunk", "ZUNK"),
    ]);
    register_pos(&mut lex, "m-tama", PosCat::Verb);
    lex.set_msa_sem_ops(
        "m-pst".into(),
        sem(vec![SemOp::Tense {
            value: SemTense::Past,
        }]),
    );
    let word = [
        piece("e-tama", "m-tama", Kind::Stem, None, 0),
        piece(
            "e-pst",
            "m-pst",
            Kind::Inflectional,
            Some(Position::Suffix),
            1,
        ),
        piece(
            "e-zunk",
            "m-zunk",
            Kind::Inflectional,
            Some(Position::Suffix),
            2,
        ),
    ];
    let r = first_reading(&lex, &word);
    assert_eq!(r.source, Source::Literal);
    assert!(
        r.text.contains("[ZUNK]"),
        "unmapped marker missing: {}",
        r.text
    );
    assert!(r
        .not_said
        .iter()
        .any(|n| n.piece == 2 && n.why == Why::UnknownLabel));
}

#[test]
fn ir_reading_meaning_node_is_gloss_independent() {
    let mut lex = make_lex(vec![
        lex_entry("e-tama", "m-tama", ""),
        lex_entry("e-pst", "m-pst", "PST"),
        lex_entry("e-prf", "m-prf", "PRF"),
    ]);
    register_pos(&mut lex, "m-tama", PosCat::Verb);
    lex.set_msa_sem_ops(
        "m-pst".into(),
        sem(vec![SemOp::Tense {
            value: SemTense::Past,
        }]),
    );
    lex.set_msa_sem_ops(
        "m-prf".into(),
        sem(vec![SemOp::Aspect {
            value: SemAspect::Perfect,
        }]),
    );
    let word = [
        piece("e-tama", "m-tama", Kind::Stem, None, 0),
        piece(
            "e-pst",
            "m-pst",
            Kind::Inflectional,
            Some(Position::Suffix),
            1,
        ),
        piece(
            "e-prf",
            "m-prf",
            Kind::Inflectional,
            Some(Position::Suffix),
            2,
        ),
    ];
    let tr = translate_with_mode(&lex, &[word.to_vec()], TranslateMode::Ir);
    let ir = &tr.ir_readings[0];
    let Some(crate::meaning_node::MeaningNode::Clause(clause)) = &ir.meaning_node else {
        panic!("expected Clause meaning_node, got {:?}", ir.meaning_node);
    };
    assert_eq!(clause.tam.tense, Some(SemTense::Past));
    assert_eq!(clause.tam.aspects, vec![SemAspect::Perfect]);
    assert!(
        ir.realization_tier.is_some(),
        "missing realization_tier: {ir:?}"
    );
}

#[test]
fn negated_and_finite_inner_clauses_do_not_double_negate_or_double_inflect() {
    let mut lex = make_lex(vec![
        lex_entry("e-kora", "m-kora", "mend"),
        lex_entry("e-neg", "m-neg", "NEG"),
        lex_entry("e-pass", "m-pass", "PASS"),
        lex_entry("e-1sg", "m-1sg", "1SG"),
        lex_entry("e-pst", "m-pst", "PST"),
        lex_entry("e-nmlz", "m-nmlz", "NMLZ"),
        lex_entry("e-pstp", "m-pstp", "PST.PTCP"),
        lex_entry("e-inf", "m-inf", "INF"),
    ]);
    register_pos(&mut lex, "m-kora", PosCat::Verb);
    lex.set_msa_sem_ops("m-neg".into(), sem(vec![SemOp::Negation]));
    lex.set_msa_sem_ops(
        "m-pass".into(),
        sem(vec![SemOp::Deriv {
            value: SemDerivOp::Pass,
        }]),
    );
    lex.set_msa_sem_ops(
        "m-1sg".into(),
        sem(vec![
            SemOp::Person {
                role: SemRole::Who,
                value: SemPerson::First,
            },
            SemOp::Number {
                role: SemRole::Who,
                value: SemNumber::Singular,
            },
        ]),
    );
    lex.set_msa_sem_ops(
        "m-pst".into(),
        sem(vec![SemOp::Tense {
            value: SemTense::Past,
        }]),
    );
    lex.set_msa_sem_ops(
        "m-nmlz".into(),
        sem(vec![SemOp::Deriv {
            value: SemDerivOp::Nmlz,
        }]),
    );
    lex.set_msa_sem_ops(
        "m-pstp".into(),
        sem(vec![SemOp::Deriv {
            value: SemDerivOp::PstPtcp,
        }]),
    );
    lex.set_msa_sem_ops(
        "m-inf".into(),
        sem(vec![SemOp::Deriv {
            value: SemDerivOp::Inf,
        }]),
    );

    let neg_nmlz = [
        piece("e-kora", "m-kora", Kind::Stem, None, 0),
        piece(
            "e-neg",
            "m-neg",
            Kind::Inflectional,
            Some(Position::Suffix),
            1,
        ),
        piece(
            "e-nmlz",
            "m-nmlz",
            Kind::Derivational,
            Some(Position::Suffix),
            2,
        ),
    ];
    let r = first_reading(&lex, &neg_nmlz);
    assert_eq!(r.source, Source::Composed, "reading={r:?}");
    assert_eq!(r.text, "not mending");

    let neg_pass_nmlz = [
        piece("e-kora", "m-kora", Kind::Stem, None, 0),
        piece(
            "e-pass",
            "m-pass",
            Kind::Derivational,
            Some(Position::Suffix),
            1,
        ),
        piece(
            "e-neg",
            "m-neg",
            Kind::Inflectional,
            Some(Position::Suffix),
            2,
        ),
        piece(
            "e-nmlz",
            "m-nmlz",
            Kind::Derivational,
            Some(Position::Suffix),
            3,
        ),
    ];
    let r_pass = first_reading(&lex, &neg_pass_nmlz);
    assert_eq!(r_pass.source, Source::Composed, "reading={r_pass:?}");
    assert_eq!(r_pass.text, "not being mended");

    let neg_pstp = [
        piece("e-kora", "m-kora", Kind::Stem, None, 0),
        piece(
            "e-neg",
            "m-neg",
            Kind::Inflectional,
            Some(Position::Suffix),
            1,
        ),
        piece(
            "e-pstp",
            "m-pstp",
            Kind::Derivational,
            Some(Position::Suffix),
            2,
        ),
    ];
    let r_pstp = first_reading(&lex, &neg_pstp);
    assert_eq!(r_pstp.source, Source::Composed, "reading={r_pstp:?}");
    assert_eq!(r_pstp.text, "not mended");

    let neg_inf = [
        piece("e-kora", "m-kora", Kind::Stem, None, 0),
        piece(
            "e-neg",
            "m-neg",
            Kind::Inflectional,
            Some(Position::Suffix),
            1,
        ),
        piece(
            "e-inf",
            "m-inf",
            Kind::Derivational,
            Some(Position::Suffix),
            2,
        ),
    ];
    let r_inf = first_reading(&lex, &neg_inf);
    assert_eq!(r_inf.source, Source::Composed, "reading={r_inf:?}");
    assert_eq!(r_inf.text, "not to mend");

    let finite_nmlz = [
        piece("e-kora", "m-kora", Kind::Stem, None, 0),
        piece(
            "e-1sg",
            "m-1sg",
            Kind::Inflectional,
            Some(Position::Suffix),
            1,
        ),
        piece(
            "e-pst",
            "m-pst",
            Kind::Inflectional,
            Some(Position::Suffix),
            2,
        ),
        piece(
            "e-nmlz",
            "m-nmlz",
            Kind::Derivational,
            Some(Position::Suffix),
            3,
        ),
    ];
    let r_fin = first_reading(&lex, &finite_nmlz);
    assert_eq!(r_fin.source, Source::Literal, "reading={r_fin:?}");
    assert!(
        !r_fin.text.contains("Iing"),
        "double-inflected: {}",
        r_fin.text
    );
    assert!(
        !r_fin.not_said.is_empty(),
        "expected populated not_said: {r_fin:?}"
    );
}

#[test]
fn relativizer_outer_plural_uses_the_ones_without_pl_suffix() {
    let mut lex = make_lex(vec![
        lex_entry("e-talu", "m-talu", "house"),
        lex_entry("e-loc", "m-loc", "LOC"),
        lex_entry("e-rel", "m-rel", "REL"),
        lex_entry("e-pl", "m-pl", "PL"),
    ]);
    register_pos(&mut lex, "m-talu", PosCat::Noun);
    lex.set_msa_sem_ops(
        "m-loc".into(),
        sem(vec![SemOp::Case {
            value: SemCase::Locative,
        }]),
    );
    lex.set_msa_sem_ops(
        "m-rel".into(),
        sem(vec![SemOp::ClauseLink {
            value: SemClauseLink::Rel,
        }]),
    );
    lex.set_msa_sem_ops(
        "m-pl".into(),
        sem(vec![SemOp::Number {
            role: SemRole::Unspecified,
            value: SemNumber::Plural,
        }]),
    );

    let word = [
        piece("e-talu", "m-talu", Kind::Stem, None, 0),
        piece(
            "e-loc",
            "m-loc",
            Kind::Inflectional,
            Some(Position::Suffix),
            1,
        ),
        piece(
            "e-rel",
            "m-rel",
            Kind::Derivational,
            Some(Position::Suffix),
            2,
        ),
        piece(
            "e-pl",
            "m-pl",
            Kind::Inflectional,
            Some(Position::Suffix),
            3,
        ),
    ];
    let r = first_reading(&lex, &word);
    assert_eq!(r.source, Source::Composed, "reading={r:?}");
    assert_eq!(r.text, "the ones in house");
}

#[test]
fn unattributed_fallback_and_mismatched_slots_report_not_said_and_conflicts() {
    let mut lex = make_lex(vec![
        lex_entry("e-kora", "m-kora", "open"),
        lex_entry("e-imp", "m-imp", "IMP"),
        lex_entry("e-pst", "m-pst", "PST"),
        lex_entry("e-talu", "m-talu", "house"),
        lex_entry("e-q", "m-q", "Q"),
    ]);
    register_pos(&mut lex, "m-kora", PosCat::Verb);
    register_pos(&mut lex, "m-talu", PosCat::Noun);
    lex.set_msa_sem_ops(
        "m-imp".into(),
        sem(vec![SemOp::Mood {
            value: SemMood::Imperative,
        }]),
    );
    lex.set_msa_sem_ops(
        "m-pst".into(),
        sem(vec![SemOp::Tense {
            value: SemTense::Past,
        }]),
    );
    lex.set_msa_sem_ops("m-q".into(), sem(vec![SemOp::Question]));

    // Incompatible IMP + PST -> unattributed fallback populates not_said + explain note.
    let imp_pst = [
        piece("e-kora", "m-kora", Kind::Stem, None, 0),
        piece(
            "e-imp",
            "m-imp",
            Kind::Inflectional,
            Some(Position::Suffix),
            1,
        ),
        piece(
            "e-pst",
            "m-pst",
            Kind::Inflectional,
            Some(Position::Suffix),
            2,
        ),
    ];
    let tr = translate_with_mode(&lex, &[imp_pst.to_vec()], TranslateMode::Explain);
    let r = &tr.readings[0];
    assert_eq!(r.source, Source::Literal, "reading={r:?}");
    assert!(!r.not_said.is_empty(), "expected non-empty not_said: {r:?}");
    let explain = r.explain.as_ref().expect("explain present");
    assert!(
        explain.pieces.iter().any(|p| p.note.is_some()),
        "expected fallback note in explain: {explain:?}"
    );

    // Mismatched Question on Nominal emits CategoryMismatch conflict and falls back honestly.
    let q_noun = [
        piece("e-talu", "m-talu", Kind::Stem, None, 0),
        piece("e-q", "m-q", Kind::Inflectional, Some(Position::Suffix), 1),
    ];
    let tr_q = translate_with_mode(&lex, &[q_noun.to_vec()], TranslateMode::Ir);
    assert_eq!(tr_q.readings[0].source, Source::Literal);
    assert!(tr_q.readings[0].uncertain.contains(&Uncertain::Tie));
    assert!(!tr_q.ir_readings[0].build_conflicts.is_empty());
    assert_eq!(
        tr_q.ir_readings[0].realization_tier,
        Some(RealizationTier::Tier3Fallback)
    );
}
