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

fn multi_entry_snapshot(
    vernacular_ws: Vec<&str>,
    phonemes: &[&str],
    entries: Vec<LexEntry>,
    homograph_numbers: &[(&str, u32)],
    strata: Option<&str>,
) -> Snapshot {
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
    let phonology = Phonology {
        phonemes: phonemes
            .iter()
            .map(|p| Phoneme {
                guid: format!("ph-{p}"),
                name: p.to_string(),
                representations: vernacular_ws.iter().map(|w| ws(w, p)).collect(),
                features: None,
                basic_ipa_symbol: None,
            })
            .collect(),
        boundary_markers: vec![BoundaryMarker {
            guid: "bd-plus".to_string(),
            name: "+".to_string(),
            representations: vernacular_ws.iter().map(|w| ws(w, "+")).collect(),
        }],
        ..Phonology::default()
    };
    let mut snapshot = Snapshot::new(
        Project {
            name: "Test".to_string(),
            vernacular_writing_systems: vernacular_ws.into_iter().map(str::to_string).collect(),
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
            homograph_numbers: homograph_numbers
                .iter()
                .map(|(g, n)| ((*g).to_string(), *n))
                .collect(),
            missing_lexeme_forms: Default::default(),
            entries,
        },
    );
    snapshot.morphology.parser_parameters.strata = strata.map(str::to_string);
    snapshot
}

fn stem_entry(guid: &str, citation: Vec<WsForm>, forms: Vec<WsForm>) -> LexEntry {
    LexEntry {
        guid: guid.to_string(),
        citation_form: citation,
        lexeme_morph_type: MorphType::Stem,
        allomorphs: vec![Allomorph {
            guid: format!("allo-{guid}"),
            morph_type: MorphType::Stem,
            is_abstract: false,
            forms,
            environments: Vec::new(),
            positions: Vec::new(),
            stem_name: None,
            inflection_classes: Vec::new(),
            ms_env_features: None,
            ms_env_part_of_speech: None,
            process: None,
        }],
        msas: vec![Msa::Stem {
            guid: format!("msa-{guid}"),
            part_of_speech: Some("pos-noun".to_string()),
            inflection_class: None,
            features: None,
            exception_features: Vec::new(),
            from_parts_of_speech: Vec::new(),
            slots: Vec::new(),
        }],
        senses: Vec::new(),
        entry_refs: Vec::new(),
    }
}

fn deriv_affix_entry(
    guid: &str,
    morph_type: MorphType,
    citation: Vec<WsForm>,
    forms: Vec<WsForm>,
    positions: Vec<String>,
) -> LexEntry {
    LexEntry {
        guid: guid.to_string(),
        citation_form: citation,
        lexeme_morph_type: morph_type,
        allomorphs: vec![Allomorph {
            guid: format!("allo-{guid}"),
            morph_type,
            is_abstract: false,
            forms,
            environments: Vec::new(),
            positions,
            stem_name: None,
            inflection_classes: Vec::new(),
            ms_env_features: None,
            ms_env_part_of_speech: None,
            process: None,
        }],
        msas: vec![Msa::Derivational {
            guid: format!("msa-{guid}"),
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
    }
}

fn stratum_mrule_names(grammar: &pg_grammar::model::Grammar, stratum_idx: usize) -> Vec<&str> {
    grammar.strata[stratum_idx]
        .mrules
        .iter()
        .filter_map(|id| match &grammar.mrules[id.0 as usize] {
            pg_grammar::model::MorphRuleDef::AffixProcess(r) => r.name.as_deref(),
            _ => None,
        })
        .collect()
}

/// An affix with no citation form falls back to its default-WS lexeme form decorated with FieldWorks affix markers (`un-`, `-ed`, `-in-`).
#[test]
fn affix_without_citation_form_uses_marked_lexeme_form_in_strata() {
    let mut snap = multi_entry_snapshot(
        vec!["sen"],
        &["k", "a", "u", "n", "e", "d", "i"],
        vec![
            stem_entry("e-ka", vec![], vec![ws("sen", "ka")]),
            deriv_affix_entry(
                "e-un",
                MorphType::Prefix,
                vec![],
                vec![ws("sen", "un")],
                vec![],
            ),
            deriv_affix_entry(
                "e-ed",
                MorphType::Suffix,
                vec![],
                vec![ws("sen", "ed")],
                vec![],
            ),
            deriv_affix_entry(
                "e-in",
                MorphType::Infix,
                vec![],
                vec![ws("sen", "in")],
                vec!["env-after-k".to_string()],
            ),
        ],
        &[],
        Some("(un-, -ed, -in-), Morphology"),
    );
    snap.phonology
        .environments
        .push(pg_snapshot::phonology::Environment {
            guid: "env-after-k".to_string(),
            name: "after k".to_string(),
            representation: "/ k _".to_string(),
        });

    let (grammar, warnings) = compile_grammar(&snap).expect("must compile");
    assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");
    assert_eq!(stratum_mrule_names(&grammar, 0), vec!["un-", "-ed", "-in-"]);
    assert!(stratum_mrule_names(&grammar, 1).is_empty());
}

/// A citation form present in the default vernacular WS is used verbatim without extra affix markers, matching FieldWorks `NeedsAffixDecorations`.
#[test]
fn affix_with_citation_form_in_default_ws_is_not_double_marked() {
    let snap = multi_entry_snapshot(
        vec!["sen"],
        &["k", "a", "s"],
        vec![
            stem_entry("e-ka", vec![], vec![ws("sen", "ka")]),
            deriv_affix_entry(
                "e-s",
                MorphType::Suffix,
                vec![ws("sen", "s")],
                vec![ws("sen", "s")],
                vec![],
            ),
        ],
        &[],
        Some("s, Morphology"),
    );

    let (grammar, warnings) = compile_grammar(&snap).expect("must compile");
    assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");
    assert_eq!(stratum_mrule_names(&grammar, 0), vec!["s"]);
}

/// Homograph numbers distinguish both lexical entries (`ka1` vs `ka2`) and affix rules (`-s1` vs `-s2`).
#[test]
fn homograph_numbers_select_only_the_matching_entry_and_affix() {
    let snap = multi_entry_snapshot(
        vec!["sen"],
        &["k", "a", "s"],
        vec![
            stem_entry("e-ka-1", vec![], vec![ws("sen", "ka")]),
            stem_entry("e-ka-2", vec![], vec![ws("sen", "ka")]),
            deriv_affix_entry(
                "e-s-1",
                MorphType::Suffix,
                vec![],
                vec![ws("sen", "s")],
                vec![],
            ),
            deriv_affix_entry(
                "e-s-2",
                MorphType::Suffix,
                vec![],
                vec![ws("sen", "s")],
                vec![],
            ),
        ],
        &[("e-ka-1", 1), ("e-ka-2", 2), ("e-s-1", 1), ("e-s-2", 2)],
        Some("(ka1, -s2), Morphology"),
    );

    let (grammar, warnings) = compile_grammar(&snap).expect("must compile");
    assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");

    assert_eq!(grammar.strata[0].entries.len(), 1);
    assert_eq!(
        grammar.entries[grammar.strata[0].entries[0].0 as usize].authored_id,
        "e-ka-1"
    );
    assert_eq!(grammar.strata[1].entries.len(), 1);
    assert_eq!(
        grammar.entries[grammar.strata[1].entries[0].0 as usize].authored_id,
        "e-ka-2"
    );

    assert_eq!(stratum_mrule_names(&grammar, 0), vec!["-s2"]);
    assert_eq!(stratum_mrule_names(&grammar, 1), vec!["-s1"]);
}

/// When a second vernacular WS has a citation form but the default vernacular WS only has a lexeme form, FieldWorks uses the marked default-WS lexeme form and ignores the second WS.
#[test]
fn second_vernacular_ws_citation_form_does_not_override_default_ws_lexeme_form() {
    let snap_second_ws = multi_entry_snapshot(
        vec!["sen", "sen2"],
        &["k", "a", "s"],
        vec![
            stem_entry(
                "e-ka",
                vec![ws("sen2", "cited2")],
                vec![ws("sen", "ka"), ws("sen2", "ka2")],
            ),
            deriv_affix_entry(
                "e-s",
                MorphType::Suffix,
                vec![ws("sen2", "-cited")],
                vec![ws("sen", "s"), ws("sen2", "s2")],
                vec![],
            ),
        ],
        &[],
        Some("(cited2, -cited), Morphology"),
    );
    let (_grammar, warnings) = compile_grammar(&snap_second_ws).expect("must compile");
    let unknown = warnings
        .iter()
        .find(|w| w.code == pg_snapshot::ImportWarningCode::StrataUnknownRule.wire())
        .unwrap_or_else(|| panic!("second-WS citation forms must not match; got: {warnings:?}"));
    assert!(
        unknown.message.contains("cited2") && unknown.message.contains("-cited"),
        "expected both second-WS citation forms to be unknown; got: {}",
        unknown.message
    );

    let snap_default_ws = multi_entry_snapshot(
        vec!["sen", "sen2"],
        &["k", "a", "s"],
        vec![
            stem_entry(
                "e-ka",
                vec![ws("sen2", "cited2")],
                vec![ws("sen", "ka"), ws("sen2", "ka2")],
            ),
            deriv_affix_entry(
                "e-s",
                MorphType::Suffix,
                vec![ws("sen2", "-cited")],
                vec![ws("sen", "s"), ws("sen2", "s2")],
                vec![],
            ),
        ],
        &[],
        Some("(ka, -s), Morphology"),
    );
    let (grammar, warnings) = compile_grammar(&snap_default_ws).expect("must compile");
    assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");
    assert_eq!(grammar.strata[0].entries.len(), 1);
    assert_eq!(stratum_mrule_names(&grammar, 0), vec!["-s"]);
}
