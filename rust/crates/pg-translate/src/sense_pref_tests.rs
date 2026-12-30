//! Tests for contextual sense disambiguation (`SensePreference` and `TranslateOptions`).

use std::collections::BTreeMap;

use super::*;
use crate::word_forms::HeadKind;

fn multi_sense_entry(
    id: &str,
    senses: &[(&str, &str)],
    complex_forms: &[&[&str]],
    head_kind: Option<HeadKind>,
) -> (String, LexEntry) {
    let msa = format!("m{id}");
    let entry = LexEntry {
        msas: vec![msa.clone()],
        senses: senses
            .iter()
            .map(|(sid, gloss)| Sense {
                id: (*sid).to_string(),
                msa: Some(msa.clone()),
                gloss: (*gloss).to_string(),
            })
            .collect(),
        complex_forms: complex_forms
            .iter()
            .map(|link| link.iter().map(|c| (*c).to_string()).collect())
            .collect(),
        heads: head_kind.map(|k| (msa, k)).into_iter().collect(),
    };
    (id.to_string(), entry)
}

fn stem(id: &str, place: usize) -> Piece {
    Piece {
        entry: id.to_string(),
        msa: format!("m{id}"),
        infl_type: None,
        kind: Kind::Stem,
        position: None,
        place,
        gloss: None,
        root: None,
    }
}

fn infl(id: &str, place: usize) -> Piece {
    Piece {
        entry: id.to_string(),
        msa: format!("m{id}"),
        infl_type: None,
        kind: Kind::Inflectional,
        position: Some(Position::Suffix),
        place,
        gloss: None,
        root: None,
    }
}

fn texts(translation: &Translation) -> Vec<&str> {
    translation
        .readings
        .iter()
        .map(|r| r.text.as_str())
        .collect()
}

fn bank_lexicon() -> Lexicon {
    let entries = vec![multi_sense_entry(
        "bank",
        &[
            ("550e8400-e29b-41d4-a716-446655440001", "riverbank"),
            ("550e8400-e29b-41d4-a716-446655440002", "finance"),
            ("550e8400-e29b-41d4-a716-446655440003", "slope"),
        ],
        &[],
        Some(HeadKind::Noun),
    )];
    Lexicon::new(entries)
}

#[test]
fn default_options_match_legacy_entry_points() {
    let lexicon = bank_lexicon();
    let analyses = vec![vec![stem("bank", 0)]];

    let legacy = translate(&lexicon, &analyses);
    let with_opts = translate_with_options(&lexicon, &analyses, &TranslateOptions::default());
    assert_eq!(with_opts, legacy);
    assert_eq!(texts(&with_opts), ["riverbank", "finance", "slope"]);

    let legacy_mode = translate_with_mode(&lexicon, &analyses, TranslateMode::Explain);
    let opts_explain = TranslateOptions {
        mode: TranslateMode::Explain,
        sense_preference: SensePreference::default(),
    };
    assert_eq!(
        translate_with_options(&lexicon, &analyses, &opts_explain),
        legacy_mode
    );
    assert!(SensePreference::default().is_empty());
    assert!(SensePreference::with_sense_guid("   ").is_empty());
    assert!(SensePreference::with_sense_scores([
        ("   ".to_string(), 1.0),
        ("s1".to_string(), f64::NAN),
        ("s2".to_string(), f64::INFINITY),
    ])
    .is_empty());
    assert!(!SensePreference::with_sense_guid("abc").is_empty());
    assert!(!SensePreference::with_sense_scores([("s1".to_string(), 0.0)]).is_empty());
}

#[test]
fn sense_guid_override_selects_non_first_sense_case_insensitively() {
    let lexicon = bank_lexicon();
    let analyses = vec![vec![stem("bank", 0)]];
    let opts = TranslateOptions {
        sense_preference: SensePreference::with_sense_guid(
            "  550E8400-E29B-41D4-A716-446655440002  ",
        ),
        ..Default::default()
    };

    let out = translate_with_options(&lexicon, &analyses, &opts);
    assert_eq!(texts(&out), ["finance", "riverbank", "slope"]);
    assert_eq!(
        out.readings[0].senses,
        ["550e8400-e29b-41d4-a716-446655440002"]
    );
}

#[test]
fn unknown_or_blank_sense_guid_falls_back_to_default_order() {
    let lexicon = bank_lexicon();
    let analyses = vec![vec![stem("bank", 0)]];

    for guid in ["", "   ", "00000000-0000-0000-0000-000000000000"] {
        let opts = TranslateOptions {
            sense_preference: SensePreference::with_sense_guid(guid),
            ..Default::default()
        };
        let out = translate_with_options(&lexicon, &analyses, &opts);
        assert_eq!(texts(&out), ["riverbank", "finance", "slope"]);
    }
}

#[test]
fn sense_scores_rank_descending_including_negative_log_probs() {
    let lexicon = bank_lexicon();
    let analyses = vec![vec![stem("bank", 0)]];
    let scores = BTreeMap::from([
        ("550E8400-E29B-41D4-A716-446655440003".to_string(), -0.2),
        ("550e8400-e29b-41d4-a716-446655440002".to_string(), -1.5),
    ]);
    let opts = TranslateOptions {
        sense_preference: SensePreference::with_sense_scores(scores),
        ..Default::default()
    };

    let out = translate_with_options(&lexicon, &analyses, &opts);
    // Negative finite log-probs beat unscored senses.
    assert_eq!(texts(&out), ["slope", "finance", "riverbank"]);
}

#[test]
fn sense_scores_tie_break_preserves_lexicon_order_and_canonicalizes_neg_zero() {
    let lexicon = bank_lexicon();
    let analyses = vec![vec![stem("bank", 0)]];
    let scores = BTreeMap::from([
        ("550e8400-e29b-41d4-a716-446655440002".to_string(), 0.0),
        ("550e8400-e29b-41d4-a716-446655440003".to_string(), -0.0),
    ]);
    let opts = TranslateOptions {
        sense_preference: SensePreference::with_sense_scores(scores),
        ..Default::default()
    };

    let out = translate_with_options(&lexicon, &analyses, &opts);
    assert_eq!(texts(&out), ["finance", "slope", "riverbank"]);
}

#[test]
fn sense_scores_ignore_non_finite_and_unknown_guids() {
    let lexicon = bank_lexicon();
    let analyses = vec![vec![stem("bank", 0)]];
    let scores = BTreeMap::from([
        ("550e8400-e29b-41d4-a716-446655440002".to_string(), f64::NAN),
        (
            "550e8400-e29b-41d4-a716-446655440003".to_string(),
            f64::INFINITY,
        ),
        (
            "550e8400-e29b-41d4-a716-446655440001".to_string(),
            f64::NEG_INFINITY,
        ),
        ("unknown-guid".to_string(), 99.0),
        ("   ".to_string(), 99.0),
    ]);
    let opts = TranslateOptions {
        sense_preference: SensePreference::with_sense_scores(scores),
        ..Default::default()
    };

    let out = translate_with_options(&lexicon, &analyses, &opts);
    assert_eq!(texts(&out), ["riverbank", "finance", "slope"]);
}

#[test]
fn sense_scores_exact_key_beats_case_folded_unless_non_finite() {
    let lexicon = bank_lexicon();
    let analyses = vec![vec![stem("bank", 0)]];

    let scores = BTreeMap::from([
        ("550E8400-E29B-41D4-A716-446655440002".to_string(), 10.0),
        ("550e8400-e29b-41d4-a716-446655440002".to_string(), 0.1),
        ("550e8400-e29b-41d4-a716-446655440003".to_string(), 1.0),
    ]);
    let opts = TranslateOptions {
        sense_preference: SensePreference::with_sense_scores(scores),
        ..Default::default()
    };
    let out = translate_with_options(&lexicon, &analyses, &opts);
    // Exact lowercase match (0.1) applies to sense 2, so sense 3 (1.0) ranks first.
    assert_eq!(texts(&out), ["slope", "finance", "riverbank"]);

    let fallback_scores = BTreeMap::from([
        ("550e8400-e29b-41d4-a716-446655440002".to_string(), f64::NAN),
        ("550E8400-E29B-41D4-A716-446655440002".to_string(), 2.0),
    ]);
    let opts = TranslateOptions {
        sense_preference: SensePreference::with_sense_scores(fallback_scores),
        ..Default::default()
    };
    let out = translate_with_options(&lexicon, &analyses, &opts);
    assert_eq!(texts(&out), ["finance", "riverbank", "slope"]);
}

#[test]
fn untrimmed_keys_beat_whitespace_padded_collisions() {
    let lexicon = bank_lexicon();
    let analyses = vec![vec![stem("bank", 0)]];

    // Exact untrimmed "sense2" (0.1) beats trailing-space "sense2 " (10.0) so sense3 (1.0) wins.
    let exact_collision = BTreeMap::from([
        ("550e8400-e29b-41d4-a716-446655440002".to_string(), 0.1),
        ("550e8400-e29b-41d4-a716-446655440002 ".to_string(), 10.0),
        ("550e8400-e29b-41d4-a716-446655440003".to_string(), 1.0),
    ]);
    let opts = TranslateOptions {
        sense_preference: SensePreference::with_sense_scores(exact_collision),
        ..Default::default()
    };
    let out = translate_with_options(&lexicon, &analyses, &opts);
    assert_eq!(texts(&out), ["slope", "finance", "riverbank"]);

    // Untrimmed lowercase key beats whitespace-padded uppercase key on a mixed-case sense id lookup.
    let mixed_lexicon = Lexicon::new(vec![multi_sense_entry(
        "item",
        &[("Abc-1", "first"), ("Def-2", "second")],
        &[],
        Some(HeadKind::Noun),
    )]);
    let folded_collision = BTreeMap::from([
        ("  ABC-1".to_string(), 99.0),
        ("abc-1".to_string(), 0.1),
        ("Def-2".to_string(), 1.0),
    ]);
    let opts = TranslateOptions {
        sense_preference: SensePreference::with_sense_scores(folded_collision),
        ..Default::default()
    };
    let out = translate_with_options(&mixed_lexicon, &[vec![stem("item", 0)]], &opts);
    assert_eq!(texts(&out), ["second", "first"]);
}

#[test]
fn sense_guid_override_takes_precedence_over_sense_scores() {
    let lexicon = bank_lexicon();
    let analyses = vec![vec![stem("bank", 0)]];
    let opts = TranslateOptions {
        sense_preference: SensePreference {
            sense_guid: Some("550e8400-e29b-41d4-a716-446655440003".to_string()),
            sense_scores: BTreeMap::from([
                ("550e8400-e29b-41d4-a716-446655440002".to_string(), 99.0),
                ("550e8400-e29b-41d4-a716-446655440001".to_string(), 1.0),
            ]),
        },
        ..Default::default()
    };

    let out = translate_with_options(&lexicon, &analyses, &opts);
    assert_eq!(texts(&out), ["slope", "finance", "riverbank"]);
}

#[test]
fn homograph_entries_rank_by_override_and_scores() {
    let lexicon = Lexicon::new(vec![
        multi_sense_entry(
            "a_bark",
            &[("s-bark-tree", "tree bark")],
            &[],
            Some(HeadKind::Noun),
        ),
        multi_sense_entry(
            "b_bark",
            &[("s-bark-dog", "dog bark")],
            &[],
            Some(HeadKind::Verb),
        ),
    ]);
    let analyses = vec![vec![stem("a_bark", 0)], vec![stem("b_bark", 0)]];

    assert_eq!(
        texts(&translate(&lexicon, &analyses)),
        ["tree bark", "dog bark"]
    );

    let by_guid = TranslateOptions {
        sense_preference: SensePreference::with_sense_guid("S-BARK-DOG"),
        ..Default::default()
    };
    assert_eq!(
        texts(&translate_with_options(&lexicon, &analyses, &by_guid)),
        ["dog bark", "tree bark"]
    );

    let by_score = TranslateOptions {
        sense_preference: SensePreference::with_sense_scores([
            ("s-bark-dog".to_string(), 0.9),
            ("s-bark-tree".to_string(), 0.2),
        ]),
        ..Default::default()
    };
    assert_eq!(
        texts(&translate_with_options(&lexicon, &analyses, &by_score)),
        ["dog bark", "tree bark"]
    );
}

#[test]
fn composed_inflection_uses_preferred_sense_gloss() {
    let lexicon = Lexicon::new(vec![
        multi_sense_entry("past", &[("s-past", "PST")], &[], None),
        multi_sense_entry(
            "walk",
            &[("s-walk-1", "walk"), ("s-walk-2", "stroll")],
            &[],
            Some(HeadKind::Verb),
        ),
    ]);
    let analyses = vec![vec![stem("walk", 0), infl("past", 1)]];

    assert_eq!(
        texts(&translate(&lexicon, &analyses)),
        ["walked", "strolled"]
    );

    let opts = TranslateOptions {
        sense_preference: SensePreference::with_sense_guid("s-walk-2"),
        ..Default::default()
    };
    assert_eq!(
        texts(&translate_with_options(&lexicon, &analyses, &opts)),
        ["strolled", "walked"]
    );
}

#[test]
fn explicit_override_beats_complex_form_while_soft_score_keeps_fewest_pieces_rule() {
    let lexicon = Lexicon::new(vec![
        multi_sense_entry(
            "argue",
            &[("s-argue", "argue")],
            &[&["shout", "recp"]],
            Some(HeadKind::Verb),
        ),
        multi_sense_entry("past", &[("s-past", "PST")], &[], None),
        multi_sense_entry("recp", &[("s-recp", "RECP")], &[], None),
        multi_sense_entry("shout", &[("s-shout", "shout")], &[], Some(HeadKind::Verb)),
    ]);
    let recp_piece = Piece {
        kind: Kind::Derivational,
        ..infl("recp", 1)
    };
    let analyses = vec![
        vec![stem("shout", 0), recp_piece],
        vec![stem("shout", 0), infl("past", 1)],
    ];

    assert_eq!(texts(&translate(&lexicon, &analyses)), ["argue", "shouted"]);

    let soft = TranslateOptions {
        sense_preference: SensePreference::with_sense_scores([("s-shout".to_string(), 10.0)]),
        ..Default::default()
    };
    assert_eq!(
        texts(&translate_with_options(&lexicon, &analyses, &soft)),
        ["argue", "shouted"]
    );

    let hard = TranslateOptions {
        sense_preference: SensePreference::with_sense_guid("s-shout"),
        ..Default::default()
    };
    let out = translate_with_options(&lexicon, &analyses, &hard);
    assert_eq!(texts(&out), ["shouted", "argue"]);
    assert_eq!(out.readings[0].senses, ["s-shout"]);
}

#[test]
fn tied_complex_forms_rank_by_override_and_scores() {
    let lexicon = Lexicon::new(vec![
        multi_sense_entry(
            "battle",
            &[("s-battle", "battle")],
            &[&["hit", "recp"]],
            Some(HeadKind::Verb),
        ),
        multi_sense_entry(
            "fight",
            &[("s-fight", "fight")],
            &[&["hit", "recp"]],
            Some(HeadKind::Verb),
        ),
        multi_sense_entry("hit", &[("s-hit", "hit")], &[], Some(HeadKind::Verb)),
        multi_sense_entry("recp", &[("s-recp", "RECP")], &[], None),
    ]);
    let recp_piece = Piece {
        kind: Kind::Derivational,
        ..infl("recp", 1)
    };
    let analyses = vec![vec![stem("hit", 0), recp_piece]];

    assert_eq!(texts(&translate(&lexicon, &analyses)), ["battle", "fight"]);

    let by_score = TranslateOptions {
        sense_preference: SensePreference::with_sense_scores([
            ("s-fight".to_string(), 0.9),
            ("s-battle".to_string(), 0.1),
        ]),
        ..Default::default()
    };
    assert_eq!(
        texts(&translate_with_options(&lexicon, &analyses, &by_score)),
        ["fight", "battle"]
    );

    let by_guid = TranslateOptions {
        sense_preference: SensePreference::with_sense_guid("s-fight"),
        ..Default::default()
    };
    assert_eq!(
        texts(&translate_with_options(&lexicon, &analyses, &by_guid)),
        ["fight", "battle"]
    );
}

#[test]
fn literal_fallback_orders_head_and_non_head_senses() {
    let lexicon = Lexicon::new(vec![
        multi_sense_entry(
            "alpha",
            &[("s-a1", "first"), ("s-a2", "chief")],
            &[],
            Some(HeadKind::Noun),
        ),
        multi_sense_entry(
            "beta",
            &[("s-b1", "cup"), ("s-b2", "prize")],
            &[],
            Some(HeadKind::Noun),
        ),
    ]);
    let analyses = vec![vec![stem("alpha", 0), stem("beta", 1)]];

    assert_eq!(
        texts(&translate(&lexicon, &analyses)),
        ["first-cup", "chief-cup"]
    );

    let opts = TranslateOptions {
        sense_preference: SensePreference::with_sense_scores([
            ("s-a2".to_string(), 0.9),
            ("s-b2".to_string(), 0.8),
        ]),
        ..Default::default()
    };
    let out = translate_with_options(&lexicon, &analyses, &opts);
    assert_eq!(texts(&out), ["chief-prize", "first-prize"]);
    assert_eq!(out.readings[0].senses, ["s-a2", "s-b2"]);
}

#[test]
fn wfi_gloss_precedes_sense_preference_when_enabled() {
    let mut lexicon = bank_lexicon();
    let analyses = vec![vec![stem("bank", 0)]];
    let sig = analysis_signature(&lexicon, &analyses[0]);
    lexicon.set_wfi_glosses_for_analysis("bank".to_string(), sig, vec!["shore".to_string()]);

    let opts = TranslateOptions {
        sense_preference: SensePreference::with_sense_guid("550e8400-e29b-41d4-a716-446655440002"),
        ..Default::default()
    };

    let with_wfi = translate_word_with_options(&lexicon, "bank", &analyses, &opts, true);
    assert_eq!(texts(&with_wfi), ["shore", "finance", "riverbank", "slope"]);
    assert_eq!(with_wfi.readings[0].source, Source::WordGloss);

    let without_wfi = translate_word_with_options(&lexicon, "bank", &analyses, &opts, false);
    assert_eq!(texts(&without_wfi), ["finance", "riverbank", "slope"]);
    assert_eq!(without_wfi.readings[0].source, Source::Entry);
}

#[test]
fn same_text_senses_list_preferred_sense_id_first() {
    let lexicon = Lexicon::new(vec![multi_sense_entry(
        "run",
        &[("s-run-1", "run"), ("s-run-2", "run")],
        &[],
        Some(HeadKind::Verb),
    )]);
    let analyses = vec![vec![stem("run", 0)]];
    let opts = TranslateOptions {
        sense_preference: SensePreference::with_sense_guid("s-run-2"),
        ..Default::default()
    };

    let out = translate_with_options(&lexicon, &analyses, &opts);
    assert_eq!(out.readings.len(), 1);
    assert_eq!(out.readings[0].senses, ["s-run-2", "s-run-1"]);
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn ir_mode_orders_preferred_sense_first() {
    let lexicon = bank_lexicon();
    let analyses = vec![vec![stem("bank", 0)]];
    let opts = TranslateOptions {
        mode: TranslateMode::Ir,
        sense_preference: SensePreference::with_sense_guid("550e8400-e29b-41d4-a716-446655440002"),
    };

    let out = translate_with_options(&lexicon, &analyses, &opts);
    assert_eq!(texts(&out), ["finance", "riverbank", "slope"]);
    assert!(!out.ir_readings.is_empty());
    let first_node = out.ir_readings[0].meaning_node.as_ref().unwrap();
    let crate::meaning_node::MeaningNode::Nominal(nom) = first_node else {
        panic!("expected nominal meaning node");
    };
    let crate::meaning_node::NomHead::Lex { head } = nom.head.as_ref() else {
        panic!("expected lexical head");
    };
    assert_eq!(
        head.sense_id.as_deref(),
        Some("550e8400-e29b-41d4-a716-446655440002")
    );
}
