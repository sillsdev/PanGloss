//! `compile` and `load` share one self-opaquing computation: a simultaneous feature-changing subrule whose environment contradicts its output compiles self-opaquing, as it does from `load` and C# `AnalysisRewriteRule` (the old compile path reported false for every such rule).

use pg_grammar::compile::test_support::compile_grammar;
use pg_snapshot::feature::{
    ClosedFeature, FeatureStructure, FeatureValue, FeatureValueKind, FeatureValueSymbol,
};
use pg_snapshot::lexicon::{Allomorph, LexEntry, Lexicon, Msa, Sense};
use pg_snapshot::morphology::{MorphType, Morphology, PartOfSpeech};
use pg_snapshot::phonology::{
    BoundaryMarker, NaturalClass, PhonContext, Phoneme, PhonologicalRule, Phonology, RewriteRhs,
    RewriteRule, RuleDirection,
};
use pg_snapshot::project::Project;
use pg_snapshot::{FeatureSystems, Snapshot, WsForm};

fn ws(form: &str) -> WsForm {
    WsForm {
        ws: "sen".to_string(),
        form: form.to_string(),
    }
}

/// Phonemes `t` (voiceless) and `k` (voiced).
fn phonemes() -> Vec<Phoneme> {
    [("t", "val-voiceless"), ("k", "val-voiced")]
        .into_iter()
        .map(|(rep, value)| Phoneme {
            guid: format!("ph-{rep}"),
            name: rep.to_string(),
            representations: vec![ws(rep)],
            features: Some(voice_structure(value)),
            basic_ipa_symbol: None,
        })
        .collect()
}

fn voice_structure(value: &str) -> FeatureStructure {
    FeatureStructure {
        values: vec![FeatureValue {
            feature: "feat-voice".to_string(),
            value: FeatureValueKind::Closed {
                value: value.to_string(),
            },
        }],
    }
}

/// One noun root `ttt`.
fn lexicon() -> Lexicon {
    Lexicon {
        entries: vec![LexEntry {
            guid: "entry-ttt".to_string(),
            citation_form: vec![ws("ttt")],
            lexeme_morph_type: MorphType::Root,
            allomorphs: vec![Allomorph {
                guid: "allo-ttt".to_string(),
                morph_type: MorphType::Root,
                is_abstract: false,
                forms: vec![ws("ttt")],
                environments: Vec::new(),
                positions: Vec::new(),
                stem_name: None,
                inflection_classes: Vec::new(),
                ms_env_features: None,
                ms_env_part_of_speech: None,
                process: None,
            }],
            msas: vec![Msa::Stem {
                guid: "msa-ttt".to_string(),
                part_of_speech: Some("pos-n".to_string()),
                inflection_class: None,
                features: None,
                exception_features: Vec::new(),
                from_parts_of_speech: Vec::new(),
                slots: Vec::new(),
            }],
            senses: vec![Sense {
                guid: "sense-ttt".to_string(),
                gloss: vec![WsForm {
                    ws: "en".to_string(),
                    form: "root".to_string(),
                }],
                definition: Vec::new(),
                msa: Some("msa-ttt".to_string()),
            }],
            entry_refs: Vec::new(),
        }],
        msa_equality: None,
        homograph_numbers: Default::default(),
        missing_lexeme_forms: Default::default(),
    }
}

fn morphology() -> Morphology {
    Morphology {
        parts_of_speech: vec![PartOfSpeech {
            guid: "pos-n".to_string(),
            name: "Noun".to_string(),
            abbreviation: "n".to_string(),
            children: Vec::new(),
            inflection_classes: Vec::new(),
            default_inflection_class: None,
            inflectable_features: Vec::new(),
            stem_names: Vec::new(),
            affix_slots: Vec::new(),
            catalog_source_id: None,
            affix_templates: Vec::new(),
        }],
        ..Morphology::default()
    }
}

/// A project with a `Voice` feature, classes `nc-voiced` and `nc-voiceless`, and `rules`.
fn snapshot(rules: Vec<PhonologicalRule>) -> Snapshot {
    let symbol = |guid: &str, name: &str| FeatureValueSymbol {
        guid: guid.to_string(),
        name: name.to_string(),
        abbreviation: name.to_string(),
    };
    let mut features = FeatureSystems::default();
    features.phonological.closed_features.push(ClosedFeature {
        guid: "feat-voice".to_string(),
        name: "Voice".to_string(),
        abbreviation: "voi".to_string(),
        values: vec![
            symbol("val-voiced", "voiced"),
            symbol("val-voiceless", "voiceless"),
        ],
    });
    let natural_classes = [
        ("nc-voiced", "val-voiced"),
        ("nc-voiceless", "val-voiceless"),
    ]
    .into_iter()
    .map(|(guid, value)| NaturalClass::Features {
        guid: guid.to_string(),
        name: guid.to_string(),
        display_name: None,
        features: FeatureStructure {
            values: vec![FeatureValue {
                feature: "feat-voice".to_string(),
                value: FeatureValueKind::Closed {
                    value: value.to_string(),
                },
            }],
        },
    })
    .collect();
    Snapshot::new(
        Project {
            name: "Test".to_string(),
            vernacular_writing_systems: vec!["sen".to_string()],
            analysis_writing_systems: vec!["en".to_string()],
            exemplar_characters: Vec::new(),
            writing_systems: Vec::new(),
        },
        features,
        Phonology {
            phonemes: phonemes(),
            boundary_markers: vec![BoundaryMarker {
                guid: "bd-plus".to_string(),
                name: "+".to_string(),
                representations: vec![ws("+")],
            }],
            natural_classes,
            rules,
            ..Phonology::default()
        },
        morphology(),
        lexicon(),
    )
}

fn class(guid: &str) -> PhonContext {
    PhonContext::NaturalClass {
        natural_class: guid.to_string(),
        plus_variables: Vec::new(),
        minus_variables: Vec::new(),
    }
}

/// A rule `voiceless -> voiced / <left> _ <right>` in `direction`.
fn voicing_rule(
    guid: &str,
    direction: RuleDirection,
    left: Option<&str>,
    right: Option<&str>,
) -> PhonologicalRule {
    PhonologicalRule::Rewrite(RewriteRule {
        guid: guid.to_string(),
        name: guid.to_string(),
        direction,
        structural_description: vec![class("nc-voiceless")],
        feature_constraint_variables: Vec::new(),
        right_hand_sides: vec![RewriteRhs {
            structural_change: vec![class("nc-voiced")],
            left_context: left.map(class),
            right_context: right.map(class),
            ..RewriteRhs::default()
        }],
    })
}

/// The compiled `self_opaquing` of each rule's one subrule.
fn compiled_flags(rules: Vec<PhonologicalRule>) -> Vec<bool> {
    let (grammar, _warnings) = compile_grammar(&snapshot(rules)).expect("compiles");
    grammar
        .prules
        .iter()
        .map(|r| {
            let pg_grammar::model::PhonRuleDef::Rewrite(r) = r else {
                panic!("rewrite rule expected");
            };
            assert_eq!(r.subrules.len(), 1);
            r.subrules[0].self_opaquing
        })
        .collect()
}

#[test]
fn a_simultaneous_voicing_next_to_a_voiceless_segment_compiles_self_opaquing() {
    let flags = compiled_flags(vec![
        voicing_rule(
            "r-right",
            RuleDirection::Simultaneous,
            None,
            Some("nc-voiceless"),
        ),
        voicing_rule(
            "r-left",
            RuleDirection::Simultaneous,
            Some("nc-voiceless"),
            None,
        ),
    ]);
    assert_eq!(flags, vec![true, true]);
}

#[test]
fn a_simultaneous_voicing_whose_environment_agrees_compiles_not_self_opaquing() {
    let flags = compiled_flags(vec![
        voicing_rule(
            "r-agree",
            RuleDirection::Simultaneous,
            None,
            Some("nc-voiced"),
        ),
        voicing_rule("r-open", RuleDirection::Simultaneous, None, None),
    ]);
    assert_eq!(flags, vec![false, false]);
}

#[test]
fn an_iterative_voicing_never_compiles_self_opaquing() {
    let flags = compiled_flags(vec![voicing_rule(
        "r-iter",
        RuleDirection::LeftToRight,
        None,
        Some("nc-voiceless"),
    )]);
    assert_eq!(flags, vec![false]);
}

/// Root `ttt` under `voiceless -> voiced / voiceless _` (simultaneous) surfaces as `tkk`: both `t`s after the first see a `t` on their left in the input. Analysis un-applies the `k`s; only a self-opaquing subrule repeats until nothing more un-applies, which is what turns `tkk` into `ttk` and then `ttt`.
#[test]
fn a_compiled_self_opaquing_subrule_lets_analysis_reach_the_root_behind_a_chain() {
    let rule = voicing_rule(
        "r-chain",
        RuleDirection::Simultaneous,
        Some("nc-voiceless"),
        None,
    );
    let (grammar, _warnings) = compile_grammar(&snapshot(vec![rule])).expect("compiles");
    let grammar = std::sync::Arc::new(grammar);
    let parses = |word: &str| {
        pg_parse::Morpher::new(std::sync::Arc::clone(&grammar), usize::MAX)
            .parse_word(word)
            .structured
            .len()
    };
    assert_eq!(parses("tkk"), 1, "tkk is ttt after the rule");
    assert_eq!(parses("ttt"), 0, "the rule is obligatory");
    assert_eq!(parses("tkt"), 0);
}
