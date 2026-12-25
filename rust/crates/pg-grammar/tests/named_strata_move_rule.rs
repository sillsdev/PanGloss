//! A `<Strata>` name that moves an affix rule: C# leaves the rule with `Stratum == null` (divergence 120), but the strata order is the same, so a parse gives the answer a fixed loader gives.

use pg_grammar::compile::test_support::compile_grammar;
use pg_snapshot::lexicon::{Allomorph, LexEntry, Lexicon, Msa};
use pg_snapshot::morphology::{MorphType, Morphology, PartOfSpeech};
use pg_snapshot::phonology::{BoundaryMarker, Phoneme, Phonology};
use pg_snapshot::project::Project;
use pg_snapshot::{FeatureSystems, Snapshot, WsForm};

fn ws(ws: &str, form: &str) -> WsForm {
    WsForm {
        ws: ws.to_string(),
        form: form.to_string(),
    }
}

fn allomorph(guid: &str, morph_type: MorphType, form: &str) -> Allomorph {
    Allomorph {
        guid: guid.to_string(),
        morph_type,
        is_abstract: false,
        forms: vec![ws("sen", form)],
        environments: Vec::new(),
        positions: Vec::new(),
        stem_name: None,
        inflection_classes: Vec::new(),
        ms_env_features: None,
        ms_env_part_of_speech: None,
        process: None,
    }
}

/// Stem `ka` and an unslotted derivational suffix `-s`, both noun to noun; `strata` is the `<Strata>` parser parameter.
fn snapshot(strata: Option<&str>) -> Snapshot {
    let noun = PartOfSpeech {
        guid: "pos-noun".to_string(),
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
    };
    let phoneme = |p: &str| Phoneme {
        guid: format!("ph-{p}"),
        name: p.to_string(),
        representations: vec![ws("sen", p)],
        features: None,
        basic_ipa_symbol: None,
    };
    let phonology = Phonology {
        phonemes: ["k", "a", "s"].iter().map(|p| phoneme(p)).collect(),
        boundary_markers: vec![BoundaryMarker {
            guid: "bd-plus".to_string(),
            name: "+".to_string(),
            representations: vec![ws("sen", "+")],
        }],
        ..Phonology::default()
    };
    let stem = LexEntry {
        guid: "entry-ka".to_string(),
        citation_form: vec![ws("sen", "ka")],
        lexeme_morph_type: MorphType::Stem,
        allomorphs: vec![allomorph("allo-ka", MorphType::Stem, "ka")],
        msas: vec![Msa::Stem {
            guid: "msa-ka".to_string(),
            part_of_speech: Some("pos-noun".to_string()),
            inflection_class: None,
            features: None,
            exception_features: Vec::new(),
            from_parts_of_speech: Vec::new(),
            slots: Vec::new(),
        }],
        senses: Vec::new(),
        entry_refs: Vec::new(),
    };
    let suffix = LexEntry {
        guid: "entry-s".to_string(),
        citation_form: vec![ws("sen", "-s")],
        lexeme_morph_type: MorphType::Suffix,
        allomorphs: vec![allomorph("allo-s", MorphType::Suffix, "s")],
        msas: vec![Msa::Derivational {
            guid: "msa-s".to_string(),
            from_part_of_speech: Some("pos-noun".to_string()),
            to_part_of_speech: Some("pos-noun".to_string()),
            from_features: None,
            to_features: None,
            from_inflection_class: None,
            to_inflection_class: None,
            from_exception_features: Vec::new(),
            to_exception_features: Vec::new(),
            from_stem_name: None,
        }],
        senses: Vec::new(),
        entry_refs: Vec::new(),
    };
    let mut snapshot = Snapshot::new(
        Project {
            name: "Test".to_string(),
            vernacular_writing_systems: vec!["sen".to_string()],
            analysis_writing_systems: vec!["en".to_string()],
            exemplar_characters: Vec::new(),
            writing_systems: Vec::new(),
        },
        FeatureSystems::default(),
        phonology,
        Morphology {
            parts_of_speech: vec![noun],
            ..Morphology::default()
        },
        Lexicon {
            msa_equality: None,
            homograph_numbers: Default::default(),
            missing_lexeme_forms: Default::default(),
            entries: vec![stem, suffix],
        },
    );
    snapshot.morphology.parser_parameters.strata = strata.map(str::to_string);
    snapshot
}

fn parse_count(strata: Option<&str>, word: &str) -> usize {
    let (grammar, warnings) = compile_grammar(&snapshot(strata)).expect("must compile");
    assert!(warnings.is_empty(), "{warnings:?}");
    pg_parse::Morpher::new(std::sync::Arc::new(grammar), usize::MAX)
        .parse_word(word)
        .analyses
        .len()
}

/// Without a `Strata` string the suffix and the stem share Morphology, so `kas` parses.
#[test]
fn control_without_strata_parses_the_suffixed_word() {
    assert_eq!(parse_count(None, "ka"), 1);
    assert_eq!(parse_count(None, "kas"), 1);
}

/// `-s, Morphology` moves the suffix rule to a stratum before the stem's. The fixed loader (remove before add) gives `ka` 1 and `kas` 0, because the suffix stratum runs before the stem exists; PanGloss gives the same. C# gives the same counts here (the rule keeps working in memory) but leaves the rule with no `Stratum`, which throws in `XmlLanguageWriter`.
#[test]
fn a_moved_rule_alone_parses_like_the_fixed_loader() {
    assert_eq!(parse_count(Some("-s, Morphology"), "ka"), 1);
    assert_eq!(parse_count(Some("-s, Morphology"), "kas"), 0);
}

/// The moved rule really sits in the first stratum and its morpheme records that stratum.
#[test]
fn a_moved_rule_is_in_the_named_stratum_and_its_morpheme_says_so() {
    let (grammar, _) = compile_grammar(&snapshot(Some("-s, Morphology"))).expect("must compile");
    let names: Vec<_> = grammar.strata.iter().map(|s| s.name.as_deref()).collect();
    assert_eq!(names, [Some("-s"), Some("Morphology")]);
    assert_eq!(grammar.strata[0].mrules.len(), 1);
    assert!(
        !grammar.strata[1]
            .mrules
            .contains(&grammar.strata[0].mrules[0]),
        "the suffix rule left Morphology (the default compounding rules stay)"
    );
    assert_eq!(grammar.strata[1].entries.len(), 1);
}
