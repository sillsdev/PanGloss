//! `templates` through `handle()`: POS matching (GUID, abbreviation, name), inherited templates, ordered slots, affix senses, HC XML fallback, and refusals.

use std::sync::Arc;

use pg_grammar::compile::test_support::compile_grammar;
use pg_parse::EngineConfig;
use pg_service::{
    CallCtx, CancelToken, GrammarIdParts, GrammarSource, LoadReport, Request, Session,
};
use pg_snapshot::feature::{
    ClosedFeature, FeatureStructure, FeatureSystem, FeatureSystems, FeatureValue, FeatureValueKind,
    FeatureValueSymbol,
};
use pg_snapshot::lexicon::{Allomorph, LexEntry, Lexicon, Msa, Sense};
use pg_snapshot::morphology::{
    AffixSlot, AffixTemplate, MorphType, Morphology, ParserParameters, PartOfSpeech,
};
use pg_snapshot::phonology::{BoundaryMarker, Phoneme, Phonology};
use pg_snapshot::project::Project;
use pg_snapshot::{Snapshot, WsForm};
use serde_json::{json, Value};

fn ws(lang: &str, form: &str) -> WsForm {
    WsForm {
        ws: lang.into(),
        form: form.into(),
    }
}

fn phon(ch: &str) -> Phoneme {
    Phoneme {
        guid: format!("ph-{ch}"),
        name: ch.into(),
        representations: vec![ws("en", ch)],
        features: None,
        basic_ipa_symbol: None,
    }
}

fn snapshot_fixture() -> Snapshot {
    let verb_slot_subj = AffixSlot {
        guid: "slot-subj".into(),
        name: "Subject".into(),
        optional: false,
    };
    let verb_slot_tense = AffixSlot {
        guid: "slot-tense".into(),
        name: "Tense".into(),
        optional: true,
    };
    let tv_slot_obj = AffixSlot {
        guid: "slot-obj".into(),
        name: "Object".into(),
        optional: false,
    };
    let noun_slot_num = AffixSlot {
        guid: "slot-num".into(),
        name: "Number".into(),
        optional: true,
    };

    let verb_template = AffixTemplate {
        guid: "tmpl-verb".into(),
        name: "Verb Template".into(),
        disabled: false,
        prefix_slots: vec!["slot-subj".into()],
        suffix_slots: vec!["slot-tense".into()],
        is_final: true,
    };
    let tv_template = AffixTemplate {
        guid: "tmpl-tv".into(),
        name: "Transitive Template".into(),
        disabled: false,
        prefix_slots: Vec::new(),
        suffix_slots: vec!["slot-obj".into()],
        is_final: false,
    };
    let noun_template = AffixTemplate {
        guid: "tmpl-noun".into(),
        name: "Noun Template".into(),
        disabled: false,
        prefix_slots: Vec::new(),
        suffix_slots: vec!["slot-num".into()],
        is_final: true,
    };

    let tv_pos = PartOfSpeech {
        guid: "pos-tv".into(),
        name: "Transitive Verb".into(),
        abbreviation: "vt".into(),
        catalog_source_id: None,
        children: Vec::new(),
        inflection_classes: Vec::new(),
        default_inflection_class: None,
        inflectable_features: Vec::new(),
        stem_names: Vec::new(),
        affix_slots: vec![tv_slot_obj],
        affix_templates: vec![tv_template],
    };
    let verb_pos = PartOfSpeech {
        guid: "pos-verb".into(),
        name: "Verb".into(),
        abbreviation: "v".into(),
        catalog_source_id: None,
        children: vec![tv_pos],
        inflection_classes: Vec::new(),
        default_inflection_class: None,
        inflectable_features: Vec::new(),
        stem_names: Vec::new(),
        affix_slots: vec![verb_slot_subj, verb_slot_tense],
        affix_templates: vec![verb_template],
    };
    let noun_pos = PartOfSpeech {
        guid: "pos-noun".into(),
        name: "Noun".into(),
        abbreviation: "n".into(),
        catalog_source_id: None,
        children: Vec::new(),
        inflection_classes: Vec::new(),
        default_inflection_class: None,
        inflectable_features: Vec::new(),
        stem_names: Vec::new(),
        affix_slots: vec![noun_slot_num],
        affix_templates: vec![noun_template],
    };

    let feat_person = ClosedFeature {
        guid: "feat-person".into(),
        name: "Person".into(),
        abbreviation: "per".into(),
        values: vec![FeatureValueSymbol {
            guid: "val-1st".into(),
            name: "First".into(),
            abbreviation: "1st".into(),
            catalog_source_id: None,
            gloss_abbreviation: String::new(),
        }],
        catalog_source_id: None,
        gloss_abbreviation: String::new(),
    };
    let feat_tense = ClosedFeature {
        guid: "feat-tense".into(),
        name: "Tense".into(),
        abbreviation: "tns".into(),
        values: vec![FeatureValueSymbol {
            guid: "val-pst".into(),
            name: "Past".into(),
            abbreviation: "pst".into(),
            catalog_source_id: None,
            gloss_abbreviation: String::new(),
        }],
        catalog_source_id: None,
        gloss_abbreviation: String::new(),
    };

    let entry_root = LexEntry {
        guid: "entry-root".into(),
        citation_form: vec![ws("en", "ta")],
        lexeme_morph_type: MorphType::Stem,
        allomorphs: vec![Allomorph {
            guid: "allo-root".into(),
            morph_type: MorphType::Stem,
            is_abstract: false,
            forms: vec![ws("en", "ta")],
            environments: Vec::new(),
            positions: Vec::new(),
            stem_name: None,
            inflection_classes: Vec::new(),
            ms_env_features: None,
            ms_env_part_of_speech: None,
            process: None,
        }],
        msas: vec![Msa::Stem {
            guid: "msa-root".into(),
            part_of_speech: Some("pos-tv".into()),
            inflection_class: None,
            features: None,
            exception_features: Vec::new(),
            from_parts_of_speech: Vec::new(),
            slots: Vec::new(),
        }],
        senses: vec![Sense {
            guid: "sense-root".into(),
            gloss: vec![ws("en", "eat")],
            definition: Vec::new(),
            msa: Some("msa-root".into()),
        }],
        entry_refs: Vec::new(),
    };

    let entry_subj = LexEntry {
        guid: "entry-subj".into(),
        citation_form: vec![ws("en", "ni-")],
        lexeme_morph_type: MorphType::Prefix,
        allomorphs: vec![Allomorph {
            guid: "allo-subj".into(),
            morph_type: MorphType::Prefix,
            is_abstract: false,
            forms: vec![ws("en", "ni")],
            environments: Vec::new(),
            positions: Vec::new(),
            stem_name: None,
            inflection_classes: Vec::new(),
            ms_env_features: None,
            ms_env_part_of_speech: None,
            process: None,
        }],
        msas: vec![Msa::Inflectional {
            guid: "msa-subj".into(),
            part_of_speech: Some("pos-verb".into()),
            slots: vec!["slot-subj".into()],
            features: Some(FeatureStructure {
                values: vec![FeatureValue {
                    feature: "feat-person".into(),
                    value: FeatureValueKind::Closed {
                        value: "val-1st".into(),
                    },
                }],
            }),
            exception_features: Vec::new(),
        }],
        senses: vec![Sense {
            guid: "sense-subj".into(),
            gloss: vec![ws("en", "1SG")],
            definition: Vec::new(),
            msa: Some("msa-subj".into()),
        }],
        entry_refs: Vec::new(),
    };

    // One entry with multiple senses sharing one inflectional MSA and two allomorphs.
    let entry_tense = LexEntry {
        guid: "entry-tense".into(),
        citation_form: vec![ws("en", "-ta")],
        lexeme_morph_type: MorphType::Suffix,
        allomorphs: vec![
            Allomorph {
                guid: "allo-tense-a".into(),
                morph_type: MorphType::Suffix,
                is_abstract: false,
                forms: vec![ws("en", "ta")],
                environments: Vec::new(),
                positions: Vec::new(),
                stem_name: None,
                inflection_classes: Vec::new(),
                ms_env_features: None,
                ms_env_part_of_speech: None,
                process: None,
            },
            Allomorph {
                guid: "allo-tense-b".into(),
                morph_type: MorphType::Suffix,
                is_abstract: false,
                forms: vec![ws("en", "da")],
                environments: Vec::new(),
                positions: Vec::new(),
                stem_name: None,
                inflection_classes: Vec::new(),
                ms_env_features: None,
                ms_env_part_of_speech: None,
                process: None,
            },
        ],
        msas: vec![Msa::Inflectional {
            guid: "msa-tense".into(),
            part_of_speech: Some("pos-verb".into()),
            slots: vec!["slot-tense".into()],
            features: Some(FeatureStructure {
                values: vec![FeatureValue {
                    feature: "feat-tense".into(),
                    value: FeatureValueKind::Closed {
                        value: "val-pst".into(),
                    },
                }],
            }),
            exception_features: Vec::new(),
        }],
        senses: vec![
            Sense {
                guid: "sense-tense-1".into(),
                gloss: vec![ws("en", "PST")],
                definition: Vec::new(),
                msa: Some("msa-tense".into()),
            },
            Sense {
                guid: "sense-tense-2".into(),
                gloss: vec![ws("en", "ANT")],
                definition: Vec::new(),
                msa: Some("msa-tense".into()),
            },
        ],
        entry_refs: Vec::new(),
    };

    let entry_obj = LexEntry {
        guid: "entry-obj".into(),
        citation_form: vec![ws("en", "-ku")],
        lexeme_morph_type: MorphType::Suffix,
        allomorphs: vec![Allomorph {
            guid: "allo-obj".into(),
            morph_type: MorphType::Suffix,
            is_abstract: false,
            forms: vec![ws("en", "ku")],
            environments: Vec::new(),
            positions: Vec::new(),
            stem_name: None,
            inflection_classes: Vec::new(),
            ms_env_features: None,
            ms_env_part_of_speech: None,
            process: None,
        }],
        msas: vec![Msa::Inflectional {
            guid: "msa-obj".into(),
            part_of_speech: Some("pos-tv".into()),
            slots: vec!["slot-obj".into()],
            features: None,
            exception_features: Vec::new(),
        }],
        senses: vec![Sense {
            guid: "sense-obj".into(),
            gloss: vec![ws("en", "3SG.OBJ")],
            definition: Vec::new(),
            msa: Some("msa-obj".into()),
        }],
        entry_refs: Vec::new(),
    };

    let entry_noun_num = LexEntry {
        guid: "entry-num".into(),
        citation_form: vec![ws("en", "-s")],
        lexeme_morph_type: MorphType::Suffix,
        allomorphs: vec![Allomorph {
            guid: "allo-num".into(),
            morph_type: MorphType::Suffix,
            is_abstract: false,
            forms: vec![ws("en", "s")],
            environments: Vec::new(),
            positions: Vec::new(),
            stem_name: None,
            inflection_classes: Vec::new(),
            ms_env_features: None,
            ms_env_part_of_speech: None,
            process: None,
        }],
        msas: vec![Msa::Inflectional {
            guid: "msa-num".into(),
            part_of_speech: Some("pos-noun".into()),
            slots: vec!["slot-num".into()],
            features: None,
            exception_features: Vec::new(),
        }],
        senses: vec![Sense {
            guid: "sense-num".into(),
            gloss: vec![ws("en", "PL")],
            definition: Vec::new(),
            msa: Some("msa-num".into()),
        }],
        entry_refs: Vec::new(),
    };

    let entry_deriv = LexEntry {
        guid: "entry-deriv".into(),
        citation_form: vec![ws("en", "-ka")],
        lexeme_morph_type: MorphType::Suffix,
        allomorphs: vec![Allomorph {
            guid: "allo-deriv".into(),
            morph_type: MorphType::Suffix,
            is_abstract: false,
            forms: vec![ws("en", "ka")],
            environments: Vec::new(),
            positions: Vec::new(),
            stem_name: None,
            inflection_classes: Vec::new(),
            ms_env_features: None,
            ms_env_part_of_speech: None,
            process: None,
        }],
        msas: vec![Msa::Derivational {
            guid: "msa-deriv".into(),
            from_part_of_speech: Some("pos-verb".into()),
            to_part_of_speech: Some("pos-noun".into()),
            from_features: None,
            to_features: None,
            from_inflection_class: None,
            to_inflection_class: None,
            from_exception_features: Vec::new(),
            to_exception_features: Vec::new(),
            from_stem_name: None,
        }],
        senses: vec![Sense {
            guid: "sense-deriv".into(),
            gloss: vec![ws("en", "NMLZ")],
            definition: Vec::new(),
            msa: Some("msa-deriv".into()),
        }],
        entry_refs: Vec::new(),
    };

    Snapshot::new(
        Project {
            name: "templates-fixture".into(),
            vernacular_writing_systems: vec!["en".into()],
            analysis_writing_systems: vec!["en".into()],
            writing_systems: Vec::new(),
            exemplar_characters: Vec::new(),
        },
        FeatureSystems {
            phonological: FeatureSystem::default(),
            morphosyntactic: FeatureSystem {
                closed_features: vec![feat_person, feat_tense],
                complex_features: Vec::new(),
                feature_structure_types: vec![],
            },
        },
        Phonology {
            phoneme_set: None,
            phonemes: ["a", "d", "i", "k", "n", "s", "t", "u"]
                .into_iter()
                .map(phon)
                .collect(),
            natural_classes: Vec::new(),
            environments: Vec::new(),
            boundary_markers: vec![BoundaryMarker {
                guid: "bm-plus".into(),
                name: "+".into(),
                representations: vec![ws("en", "+")],
            }],
            rules: Vec::new(),
            feature_constraints: Vec::new(),
            descriptions: Default::default(),
        },
        Morphology {
            parts_of_speech: vec![verb_pos, noun_pos],
            compound_rules: Vec::new(),
            adhoc_prohibitions: Vec::new(),
            adhoc_prohibition_groups: None,
            exception_features: Vec::new(),
            lex_entry_infl_types: Vec::new(),
            parser_parameters: ParserParameters::default(),
            descriptions: Default::default(),
        },
        Lexicon {
            entries: vec![
                entry_root,
                entry_subj,
                entry_tense,
                entry_obj,
                entry_noun_num,
                entry_deriv,
            ],
            msa_equality: None,
            homograph_numbers: Default::default(),
            missing_lexeme_forms: Default::default(),
        },
    )
}

fn session_of(snapshot: &Snapshot) -> Session {
    let (grammar, _) = compile_grammar(snapshot).expect("snapshot compiles");
    Session::open(
        Arc::new(grammar),
        GrammarSource {
            semantic_hash: snapshot.grammar_hash(),
            writing_system_digest: Some(snapshot.writing_system_digest()),
        },
        EngineConfig::cli(),
        LoadReport::default(),
    )
}

fn ask(session: &Session, fields: Value) -> Value {
    let mut line = fields;
    line["id"] = json!("t");
    line["op"] = json!("templates");
    let response = match Request::from_value(line) {
        Ok(request) => pg_service::handle(
            session,
            request,
            &CallCtx {
                cancel: &CancelToken::new(),
                marks: None,
            },
        ),
        Err(refused) => *refused,
    };
    serde_json::to_value(response).unwrap()
}

#[test]
fn templates_returns_own_and_inherited_templates_with_ordered_slots_and_affix_senses() {
    let snapshot = snapshot_fixture();
    let session = session_of(&snapshot);

    // Query child POS by GUID, abbreviation (case-insensitive), and name.
    let by_guid = ask(&session, json!({"pos": "pos-tv"}));
    let by_abbr = ask(&session, json!({"pos": "VT"}));
    let by_name = ask(&session, json!({"pos": "transitive verb"}));
    assert_eq!(by_guid["type"], "result", "{by_guid}");
    assert_eq!(by_guid, by_abbr);
    assert_eq!(by_guid, by_name);

    assert_eq!(
        by_guid["pos"],
        json!({"guid": "pos-tv", "abbreviation": "vt", "name": "Transitive Verb"})
    );

    let templates = by_guid["templates"].as_array().unwrap();
    assert_eq!(templates.len(), 2, "own + inherited, not noun: {by_guid}");

    // Verb Template (inherited from parent Verb): Tense (suffix, optional) then Subject (prefix, required).
    let verb_tmpl = &templates[0];
    assert_eq!(verb_tmpl["guid"], "tmpl-verb");
    assert_eq!(verb_tmpl["name"], "Verb Template");
    assert_eq!(verb_tmpl["final"], true);
    let verb_slots = verb_tmpl["slots"].as_array().unwrap();
    assert_eq!(verb_slots.len(), 2);

    assert_eq!(verb_slots[0]["guid"], "slot-tense");
    assert_eq!(verb_slots[0]["name"], "Tense");
    assert_eq!(verb_slots[0]["optional"], true);
    assert_eq!(verb_slots[0]["zone"], "suffix");

    let tense_affixes = verb_slots[0]["affixes"].as_array().unwrap();
    assert_eq!(
        tense_affixes.len(),
        2,
        "two senses on entry-tense: {by_guid}"
    );
    assert_eq!(tense_affixes[0]["entryGuid"], "entry-tense");
    assert_eq!(tense_affixes[0]["senseGuid"], "sense-tense-1");
    assert_eq!(tense_affixes[0]["msaGuid"], "msa-tense");
    assert_eq!(tense_affixes[0]["forms"], json!(["-ta", "-da"]));
    assert_eq!(tense_affixes[0]["gloss"], "PST");
    assert_eq!(
        tense_affixes[0]["features"],
        json!([{
            "feature": {"id": "feat-tense", "label": "tns"},
            "value": {"symbolic": [{"id": "val-pst", "label": "pst"}]}
        }])
    );
    assert_eq!(tense_affixes[1]["senseGuid"], "sense-tense-2");
    assert_eq!(tense_affixes[1]["gloss"], "ANT");
    assert_eq!(tense_affixes[1]["forms"], json!(["-ta", "-da"]));

    assert_eq!(verb_slots[1]["guid"], "slot-subj");
    assert_eq!(verb_slots[1]["name"], "Subject");
    assert_eq!(verb_slots[1]["optional"], false);
    assert_eq!(verb_slots[1]["zone"], "prefix");
    let subj_affixes = verb_slots[1]["affixes"].as_array().unwrap();
    assert_eq!(subj_affixes.len(), 1);
    assert_eq!(subj_affixes[0]["entryGuid"], "entry-subj");
    assert_eq!(subj_affixes[0]["senseGuid"], "sense-subj");
    assert_eq!(subj_affixes[0]["msaGuid"], "msa-subj");
    assert_eq!(subj_affixes[0]["forms"], json!(["ni-"]));
    assert_eq!(subj_affixes[0]["gloss"], "1SG");
    assert_eq!(
        subj_affixes[0]["features"],
        json!([{
            "feature": {"id": "feat-person", "label": "per"},
            "value": {"symbolic": [{"id": "val-1st", "label": "1st"}]}
        }])
    );

    // Transitive Template (own template on pos-tv).
    let tv_tmpl = &templates[1];
    assert_eq!(tv_tmpl["guid"], "tmpl-tv");
    assert_eq!(tv_tmpl["final"], false);
    let tv_slots = tv_tmpl["slots"].as_array().unwrap();
    assert_eq!(tv_slots.len(), 1);
    assert_eq!(tv_slots[0]["guid"], "slot-obj");
    assert_eq!(tv_slots[0]["optional"], false);
    assert_eq!(tv_slots[0]["zone"], "suffix");
    assert_eq!(tv_slots[0]["affixes"][0]["forms"], json!(["-ku"]));
    assert_eq!(tv_slots[0]["affixes"][0]["features"], json!([]));

    // Parent POS v sees only its own template, not child vt's template.
    let parent = ask(&session, json!({"pos": "v"}));
    assert_eq!(parent["templates"].as_array().unwrap().len(), 1);
    assert_eq!(parent["templates"][0]["guid"], "tmpl-verb");

    // Omitting pos returns all three inflectional templates and omits pos.
    let all = ask(&session, json!({}));
    assert_eq!(all["type"], "result", "{all}");
    assert!(all.get("pos").is_none(), "{all}");
    assert_eq!(all["templates"].as_array().unwrap().len(), 3, "{all}");
}

#[test]
fn templates_supports_hc_xml_and_refuses_unknown_pos() {
    let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language id="lang">
    <Name>Test</Name>
    <PartsOfSpeech>
      <PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech>
    </PartsOfSpeech>
    <HeadFeatures>
      <SymbolicFeature id="fNum"><Name>num</Name><Symbols><Symbol id="sPl">pl</Symbol></Symbols></SymbolicFeature>
    </HeadFeatures>
    <CharacterDefinitionTable id="t1">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition><Representations><Representation>k</Representation></Representations></SegmentDefinition>
        <SegmentDefinition><Representations><Representation>a</Representation></Representations></SegmentDefinition>
        <SegmentDefinition><Representations><Representation>s</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
      <BoundaryDefinitions><BoundaryDefinition id="b1"><Representations><Representation>+</Representation></Representations></BoundaryDefinition></BoundaryDefinitions>
    </CharacterDefinitionTable>
    <NaturalClasses>
      <FeatureNaturalClass id="ncAny"><Name>Any</Name></FeatureNaturalClass>
    </NaturalClasses>
    <Strata>
      <Stratum id="morph" characterDefinitionTable="t1">
        <Name>Morph</Name>
        <MorphologicalRuleDefinitions>
          <MorphologicalRule id="mrPl" requiredPartsOfSpeech="posN">
            <Name>Plural</Name>
            <MorphemeId>PL</MorphemeId>
            <Gloss>PL</Gloss>
            <RequiredHeadFeatures>
              <FeatureValue feature="fNum" symbolValues="sPl" />
            </RequiredHeadFeatures>
            <MorphologicalSubrules>
              <MorphologicalSubrule id="srPl">
                <MorphologicalInput>
                  <PhoneticSequence id="seqStem">
                    <OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence>
                  </PhoneticSequence>
                </MorphologicalInput>
                <MorphologicalOutput>
                  <CopyFromInput index="seqStem" />
                  <InsertSegments><PhoneticShape>s</PhoneticShape></InsertSegments>
                </MorphologicalOutput>
              </MorphologicalSubrule>
            </MorphologicalSubrules>
          </MorphologicalRule>
        </MorphologicalRuleDefinitions>
        <AffixTemplates>
          <AffixTemplate id="atN" requiredPartsOfSpeech="posN" final="true">
            <Name>NounTmpl</Name>
            <Slot optional="true" morphologicalRules="mrPl"><Name>NumSlot</Name></Slot>
          </AffixTemplate>
        </AffixTemplates>
        <LexicalEntries>
          <LexicalEntry id="le1" partOfSpeech="posN">
            <Allomorphs><Allomorph id="a1"><PhoneticShape>ka</PhoneticShape></Allomorph></Allomorphs>
          </LexicalEntry>
        </LexicalEntries>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>"#;
    let session = Session::open_hc_xml(xml, EngineConfig::cli()).expect("xml loads");

    let ok = ask(&session, json!({"pos": "N"}));
    assert_eq!(ok["type"], "result", "{ok}");
    assert_eq!(ok["pos"], json!({"abbreviation": "N", "name": "N"}));
    assert!(ok["pos"].get("guid").is_none());
    let tmpl = &ok["templates"][0];
    assert!(tmpl.get("guid").is_none());
    assert_eq!(tmpl["name"], "NounTmpl");
    assert_eq!(tmpl["final"], true);
    let slot = &tmpl["slots"][0];
    assert!(slot.get("guid").is_none());
    assert_eq!(slot["name"], "NumSlot");
    assert_eq!(slot["optional"], true);
    assert_eq!(slot["zone"], "unspecified");
    let affix = &slot["affixes"][0];
    assert_eq!(affix["ruleId"], "mrPl");
    assert!(affix.get("entryGuid").is_none());
    assert!(affix.get("senseGuid").is_none());
    assert!(affix.get("msaGuid").is_none());
    assert_eq!(affix["forms"], json!(["-s"]));
    assert_eq!(affix["gloss"], "PL");
    assert_eq!(
        affix["features"],
        json!([{
            "feature": {"id": "fNum", "label": "num"},
            "value": {"symbolic": [{"id": "sPl", "label": "pl"}]}
        }])
    );

    let unknown = ask(&session, json!({"pos": "adj"}));
    assert_eq!(unknown["type"], "error", "{unknown}");
    assert_eq!(unknown["code"], "bad_request");
    assert_eq!(unknown["reason"], "pos_unknown");

    let empty = ask(&session, json!({"pos": "   "}));
    assert_eq!(empty["type"], "error", "{empty}");
    assert_eq!(empty["code"], "bad_request");

    let extra = ask(&session, json!({"pos": "N", "bogus": true}));
    assert_eq!(extra["type"], "error", "{extra}");
    assert_eq!(extra["code"], "bad_request");
}

#[test]
fn grammar_id_depends_only_on_snapshot_semantic_hash_and_ws_digest() {
    let snapshot = snapshot_fixture();
    let session = session_of(&snapshot);
    let ready = session.ready();
    let expected = GrammarIdParts::new(
        &GrammarSource {
            semantic_hash: snapshot.grammar_hash(),
            writing_system_digest: Some(snapshot.writing_system_digest()),
        },
        &ready.engine,
    )
    .id();
    assert_eq!(ready.grammar_id, expected);
}

/// Two strata, a derivational rule in each (the first changes N to V), a compounding rule, and one template affix.
const DERIVATION_XML: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language id="lang">
    <Name>Test</Name>
    <PartsOfSpeech>
      <PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech>
      <PartOfSpeech id="posV"><Name>V</Name></PartOfSpeech>
    </PartsOfSpeech>
    <HeadFeatures>
      <SymbolicFeature id="fNum"><Name>num</Name><Symbols><Symbol id="sPl">pl</Symbol></Symbols></SymbolicFeature>
    </HeadFeatures>
    <CharacterDefinitionTable id="t1">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition><Representations><Representation>k</Representation></Representations></SegmentDefinition>
        <SegmentDefinition><Representations><Representation>a</Representation></Representations></SegmentDefinition>
        <SegmentDefinition><Representations><Representation>s</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
      <BoundaryDefinitions><BoundaryDefinition id="b1"><Representations><Representation>+</Representation></Representations></BoundaryDefinition></BoundaryDefinitions>
    </CharacterDefinitionTable>
    <NaturalClasses>
      <FeatureNaturalClass id="ncAny"><Name>Any</Name></FeatureNaturalClass>
    </NaturalClasses>
    <Strata>
      <Stratum id="s1" characterDefinitionTable="t1" morphologicalRules="mrVerbalize mrCompound">
        <Name>Inner</Name>
        <MorphologicalRuleDefinitions>
          <MorphologicalRule id="mrVerbalize" requiredPartsOfSpeech="posN" outputPartOfSpeech="posV">
            <Name>Verbalize</Name>
            <MorphemeId>VBZ</MorphemeId>
            <Gloss>VBZ</Gloss>
            <MorphologicalSubrules>
              <MorphologicalSubrule id="srVbz">
                <MorphologicalInput>
                  <PhoneticSequence id="seqStem">
                    <OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence>
                  </PhoneticSequence>
                </MorphologicalInput>
                <MorphologicalOutput>
                  <CopyFromInput index="seqStem" />
                  <InsertSegments><PhoneticShape>k</PhoneticShape></InsertSegments>
                </MorphologicalOutput>
              </MorphologicalSubrule>
            </MorphologicalSubrules>
          </MorphologicalRule>
          <CompoundingRule id="mrCompound" headPartsOfSpeech="posN" nonHeadPartsOfSpeech="posN" outputPartOfSpeech="posN">
            <Name>NN</Name>
            <CompoundingSubrules>
              <CompoundingSubrule>
                <HeadMorphologicalInput><PhoneticSequence id="h0"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></HeadMorphologicalInput>
                <NonHeadMorphologicalInput><PhoneticSequence id="n0"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></NonHeadMorphologicalInput>
                <MorphologicalOutput><CopyFromInput index="h0" /><CopyFromInput index="n0" /></MorphologicalOutput>
              </CompoundingSubrule>
            </CompoundingSubrules>
          </CompoundingRule>
        </MorphologicalRuleDefinitions>
        <LexicalEntries>
          <LexicalEntry id="le1" partOfSpeech="posN">
            <Allomorphs><Allomorph id="a1"><PhoneticShape>ka</PhoneticShape></Allomorph></Allomorphs>
          </LexicalEntry>
        </LexicalEntries>
      </Stratum>
      <Stratum id="s2" characterDefinitionTable="t1" morphologicalRuleOrder="unordered" morphologicalRules="mrNominalize mrPl">
        <Name>Outer</Name>
        <MorphologicalRuleDefinitions>
          <MorphologicalRule id="mrNominalize" requiredPartsOfSpeech="posV">
            <Name>Nominalize</Name>
            <MorphemeId>NMLZ</MorphemeId>
            <Gloss>NMLZ</Gloss>
            <MorphologicalSubrules>
              <MorphologicalSubrule id="srNmlz">
                <MorphologicalInput>
                  <PhoneticSequence id="seqStem2">
                    <OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence>
                  </PhoneticSequence>
                </MorphologicalInput>
                <MorphologicalOutput>
                  <CopyFromInput index="seqStem2" />
                  <InsertSegments><PhoneticShape>a</PhoneticShape></InsertSegments>
                </MorphologicalOutput>
              </MorphologicalSubrule>
            </MorphologicalSubrules>
          </MorphologicalRule>
          <MorphologicalRule id="mrPl" requiredPartsOfSpeech="posN">
            <Name>Plural</Name>
            <MorphemeId>PL</MorphemeId>
            <Gloss>PL</Gloss>
            <RequiredHeadFeatures>
              <FeatureValue feature="fNum" symbolValues="sPl" />
            </RequiredHeadFeatures>
            <MorphologicalSubrules>
              <MorphologicalSubrule id="srPl">
                <MorphologicalInput>
                  <PhoneticSequence id="seqStem3">
                    <OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence>
                  </PhoneticSequence>
                </MorphologicalInput>
                <MorphologicalOutput>
                  <CopyFromInput index="seqStem3" />
                  <InsertSegments><PhoneticShape>s</PhoneticShape></InsertSegments>
                </MorphologicalOutput>
              </MorphologicalSubrule>
            </MorphologicalSubrules>
          </MorphologicalRule>
        </MorphologicalRuleDefinitions>
        <AffixTemplates>
          <AffixTemplate id="atN" requiredPartsOfSpeech="posN" final="true">
            <Name>NounTmpl</Name>
            <Slot optional="true" morphologicalRules="mrPl"><Name>NumSlot</Name></Slot>
          </AffixTemplate>
        </AffixTemplates>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>"#;

#[test]
fn include_derivation_lists_strata_derivational_affixes_and_compounding() {
    let session = Session::open_hc_xml(DERIVATION_XML, EngineConfig::cli()).expect("xml loads");

    let default = ask(&session, json!({}));
    assert_eq!(default["type"], "result", "{default}");
    for key in ["strata", "affixRules", "compoundRules"] {
        assert!(default.get(key).is_none(), "default bytes carry {key}");
    }
    let explicit_off = ask(&session, json!({"includeDerivation": false}));
    assert_eq!(explicit_off, default);

    let ok = ask(&session, json!({"includeDerivation": true}));
    assert_eq!(ok["type"], "result", "{ok}");
    assert_eq!(ok["templates"], default["templates"], "templates unchanged");

    let strata = ok["strata"].as_array().unwrap();
    assert_eq!(strata.len(), 2, "{ok}");
    assert_eq!(strata[0]["name"], "Inner");
    assert_eq!(strata[0]["ruleOrder"], "linear");
    assert_eq!(strata[0]["rules"], json!(["mrVerbalize", "mrCompound"]));
    assert_eq!(strata[1]["name"], "Outer");
    assert_eq!(strata[1]["ruleOrder"], "unordered");
    assert_eq!(strata[1]["rules"], json!(["mrNominalize", "mrPl"]));

    let affixes = ok["affixRules"].as_array().unwrap();
    let ids: Vec<&str> = affixes
        .iter()
        .map(|a| a["ruleId"].as_str().unwrap())
        .collect();
    assert_eq!(
        ids,
        ["mrVerbalize", "mrNominalize"],
        "template rule mrPl is excluded: {ok}"
    );
    let verbalize = &affixes[0];
    assert_eq!(verbalize["stratum"], 0);
    assert_eq!(verbalize["gloss"], "VBZ");
    assert_eq!(verbalize["requires"]["pos"][0]["abbreviation"], "N");
    assert_eq!(
        verbalize["produces"]["pos"][0]["abbreviation"], "V",
        "POS-changing"
    );
    assert_eq!(verbalize["forms"], json!(["-k"]));
    assert_eq!(verbalize["kind"], "suffix");
    assert!(
        verbalize.get("msaClass").is_none(),
        "HC XML has no MSA class"
    );
    let nominalize = &affixes[1];
    assert_eq!(nominalize["stratum"], 1);
    assert_eq!(nominalize["requires"]["pos"][0]["abbreviation"], "V");

    let compounds = ok["compoundRules"].as_array().unwrap();
    assert_eq!(compounds.len(), 1, "{ok}");
    assert_eq!(compounds[0]["ruleId"], "mrCompound");
    assert_eq!(compounds[0]["stratum"], 0);
    assert_eq!(compounds[0]["head"]["pos"][0]["abbreviation"], "N");
    assert_eq!(compounds[0]["nonHead"]["pos"][0]["abbreviation"], "N");
    assert_eq!(compounds[0]["output"]["pos"][0]["abbreviation"], "N");
    assert_eq!(compounds[0]["inflectBeforeCompounding"], false);
    assert_eq!(compounds[0]["deriveBeforeCompounding"], false);
    assert_eq!(compounds[0]["requireAffixedNonHead"], false);
}

#[test]
fn include_derivation_gives_msa_class_to_template_and_derivational_affixes() {
    let session = session_of(&snapshot_fixture());
    let default = ask(&session, json!({}));
    assert!(!default.to_string().contains("msaClass"), "default bytes");
    for key in ["strata", "affixRules", "compoundRules"] {
        assert!(default.get(key).is_none(), "default bytes carry {key}");
    }
    let explicit_off = ask(&session, json!({"includeDerivation": false}));
    assert_eq!(explicit_off, default);

    let ok = ask(&session, json!({"includeDerivation": true}));
    assert_eq!(ok["type"], "result", "{ok}");
    let num = ok["templates"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|t| t["slots"].as_array().unwrap())
        .flat_map(|s| s["affixes"].as_array().unwrap())
        .find(|a| a["msaGuid"] == "msa-num")
        .expect("number affix");
    assert_eq!(num["msaClass"], "MoInflAffMsa");

    let deriv = ok["affixRules"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["msaGuid"] == "msa-deriv")
        .unwrap_or_else(|| panic!("derivational affix missing: {ok}"));
    assert_eq!(deriv["msaClass"], "MoDerivAffMsa");
    assert_eq!(deriv["entryGuid"], "entry-deriv");
    assert_eq!(deriv["senseGuid"], "sense-deriv");
    assert_eq!(deriv["gloss"], "NMLZ");
    assert_eq!(deriv["requires"]["pos"][0]["guid"], "pos-verb");
    assert_eq!(deriv["produces"]["pos"][0]["guid"], "pos-noun");
    assert_eq!(deriv["stratum"], 0);

    // Snapshot template-only inflectional rules must appear in strata[].rules with no duplicates.
    let strata = ok["strata"].as_array().unwrap();
    assert_eq!(strata.len(), 3, "{ok}");
    assert_eq!(strata[0]["name"], "Morphology");
    assert_eq!(strata[1]["name"], "Clitics");
    assert_eq!(strata[2]["name"], "Surface");
    let stratum_rules: Vec<&str> = strata[0]["rules"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r.as_str().unwrap())
        .collect();
    assert_eq!(
        stratum_rules,
        vec![
            "Default Left Head Compounding",
            "Default Right Head Compounding",
            "msa-deriv",
            "msa-tense",
            "msa-subj",
            "msa-obj",
            "msa-num",
        ],
        "mrules order first, then template/slot order, no duplicates: {ok}"
    );
    let unique_rules: std::collections::HashSet<&str> = stratum_rules.iter().copied().collect();
    assert_eq!(stratum_rules.len(), unique_rules.len());
    let deriv_rule_id = deriv["ruleId"].as_str().unwrap();
    assert!(unique_rules.contains(deriv_rule_id));
    let template_rule_ids: std::collections::HashSet<&str> = ok["templates"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|t| t["slots"].as_array().unwrap())
        .flat_map(|s| s["affixes"].as_array().unwrap())
        .map(|a| a["ruleId"].as_str().unwrap())
        .collect();
    assert!(!template_rule_ids.is_empty(), "expected template affixes");
    for rule_id in &template_rule_ids {
        assert!(
            unique_rules.contains(rule_id),
            "template-only rule {rule_id} missing from strata[0].rules: {stratum_rules:?}"
        );
    }
}

#[test]
fn include_derivation_keeps_derivational_and_compounding_rules_inside_template_slots() {
    use pg_grammar::model::{CompoundingRuleDef, MorphRuleDef, MprSet};

    let snapshot = snapshot_fixture();
    let (mut grammar, _) = compile_grammar(&snapshot).expect("snapshot compiles");

    let deriv_idx = grammar
        .mrules
        .iter()
        .position(|def| match def {
            MorphRuleDef::AffixProcess(d) => grammar
                .morphemes
                .get(d.morpheme.0 as usize)
                .is_some_and(|m| m.source_msa_guid.as_deref() == Some("msa-deriv")),
            _ => false,
        })
        .expect("derivational rule present");

    let pos_fs = grammar.templates[0].required_syn_fs;
    let cmp_idx = grammar.mrules.len();
    grammar
        .mrules
        .push(MorphRuleDef::Compounding(CompoundingRuleDef {
            xml_id: "cmp-slotted-xml".into(),
            name: Some("Slotted Compound".into()),
            source_guid: Some("cmp-slotted".into()),
            blockable: true,
            max_apps: 2,
            head_required_syn_fs: pos_fs,
            non_head_required_syn_fs: pos_fs,
            out_syn_fs: pos_fs,
            inflect_before_compounding: true,
            derive_before_compounding: true,
            require_affixed_non_head: false,
            head_prod_restrictions_mpr: MprSet::EMPTY,
            non_head_prod_restrictions_mpr: MprSet::EMPTY,
            output_prod_restrictions_mpr: MprSet::EMPTY,
            obligatory_features: Vec::new(),
            subrules: Vec::new(),
        }));
    grammar.strata[0]
        .mrules
        .push(pg_grammar::model::MRuleId(cmp_idx as u32));

    // Place both the derivational rule and compounding rule inside a template slot and mark is_template_rule.
    if let MorphRuleDef::AffixProcess(d) = &mut grammar.mrules[deriv_idx] {
        d.is_template_rule = true;
    }
    grammar.templates[0].slots[0]
        .rules
        .push(pg_grammar::model::MRuleId(deriv_idx as u32));
    grammar.templates[0].slots[0]
        .rules
        .push(pg_grammar::model::MRuleId(cmp_idx as u32));

    let session = Session::open(
        Arc::new(grammar),
        GrammarSource {
            semantic_hash: snapshot.grammar_hash(),
            writing_system_digest: Some(snapshot.writing_system_digest()),
        },
        EngineConfig::cli(),
        LoadReport::default(),
    );

    let default = ask(&session, json!({"pos": "n"}));
    assert_eq!(default["type"], "result", "{default}");
    assert!(
        !default.to_string().contains("msa-deriv"),
        "default hides deriv"
    );
    assert!(
        !default.to_string().contains("cmp-slotted"),
        "default hides compound"
    );

    let ok = ask(&session, json!({"pos": "n", "includeDerivation": true}));
    assert_eq!(ok["type"], "result", "{ok}");

    let deriv = ok["affixRules"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["msaGuid"] == "msa-deriv")
        .unwrap_or_else(|| panic!("slotted MoDerivAffMsa was dropped: {ok}"));
    assert_eq!(deriv["msaClass"], "MoDerivAffMsa");
    assert_eq!(deriv["stratum"], 0);

    let cmp = ok["compoundRules"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["guid"] == "cmp-slotted")
        .unwrap_or_else(|| panic!("slotted compounding rule was dropped: {ok}"));
    assert_eq!(cmp["name"], "Slotted Compound");
    assert_eq!(cmp["maxApps"], 2);
    assert_eq!(cmp["stratum"], 0);
    assert_eq!(cmp["inflectBeforeCompounding"], true);
    assert_eq!(cmp["deriveBeforeCompounding"], true);
    assert_eq!(cmp["requireAffixedNonHead"], false);

    let stratum_rules: Vec<&str> = ok["strata"][0]["rules"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r.as_str().unwrap())
        .collect();
    let unique_rules: std::collections::HashSet<&str> = stratum_rules.iter().copied().collect();
    assert_eq!(
        stratum_rules.len(),
        unique_rules.len(),
        "rules present in both mrules and template slots must not duplicate: {stratum_rules:?}"
    );
    let deriv_rule_id = deriv["ruleId"].as_str().unwrap();
    let cmp_rule_id = cmp["ruleId"].as_str().unwrap();
    assert!(unique_rules.contains(deriv_rule_id));
    assert!(unique_rules.contains(cmp_rule_id));
}

#[test]
fn include_derivation_works_on_pgpack_roundtrip() {
    use pg_service::{
        build_pack_metadata, encode_pack_metadata, encode_runtime_payload,
        RUNTIME_PAYLOAD_FORMAT_VERSION,
    };

    let snapshot = snapshot_fixture();
    let direct = session_of(&snapshot);
    let direct_ready = direct.ready();
    let (grammar, _) = compile_grammar(&snapshot).expect("snapshot compiles");
    let encoded = encode_runtime_payload(&grammar).expect("runtime encodes");
    let sem = snapshot.grammar_hash();
    let ws = snapshot.writing_system_digest();
    let id = GrammarIdParts::new(
        &GrammarSource {
            semantic_hash: sem.clone(),
            writing_system_digest: Some(ws.clone()),
        },
        &direct_ready.engine,
    )
    .id();
    let source = GrammarSource {
        semantic_hash: sem,
        writing_system_digest: Some(ws),
    };
    let trace_meta = pg_service::rich_trace::TraceMetadata {
        source_kind: "snapshot".to_string(),
        grammar_hash_semantics: Some("snapshot".to_string()),
        ..Default::default()
    };
    let pack_meta = build_pack_metadata(id.clone(), &source, &trace_meta, encoded.catalog);
    let meta_bytes = encode_pack_metadata(&pack_meta).expect("metadata encodes");
    let manifest = pg_pack::PackManifest {
        manifest_schema_version: pg_pack::MANIFEST_SCHEMA_VERSION,
        grammar_id: id,
        package_fingerprint: pg_pack::fingerprint_v2_hex(
            &encoded.bytes,
            b"",
            Some(&meta_bytes),
            None,
            None,
        ),
        required_runtime_features: pg_pack::RequiredRuntimeFeatures {
            payload_format_version: RUNTIME_PAYLOAD_FORMAT_VERSION,
            runtime_operations: vec![],
            foma_feature_level: 1,
            hc_port_semver: (0, 47, 0),
            extensions: vec![],
        },
        fst_health: pg_health::health::HealthReport::new(vec![]),
        backend_assessments: vec![],
        license: None,
        created_by: "test".to_string(),
        created_at: String::new(),
        text_policy: None,
        signature: None,
    };
    let pack_bytes = pg_pack::write_pack_v2(
        &manifest,
        &pg_pack::PackV2Sections {
            runtime_payload: &encoded.bytes,
            runtime_flags: 0,
            foma_payload: b"",
            meta_payload: Some(&meta_bytes),
            meta_flags: 0,
            screen_payload: None,
            screen_flags: 0,
            tier0_payload: None,
            training_payload: None,
            morphlm_payload: None,
            morphlm_vocab_payload: None,
            speller_weights_payload: None,
        },
    )
    .expect("pack writes");
    let read = pg_pack::read_pack(&pack_bytes).expect("pack reads");
    let session = Session::open_pack(
        &read,
        &pg_pack::PackLimits::untrusted_native(),
        EngineConfig::cli(),
    )
    .expect("pack opens");

    assert_eq!(ask(&session, json!({})), ask(&direct, json!({})));
    assert_eq!(
        ask(&session, json!({"includeDerivation": true})),
        ask(&direct, json!({"includeDerivation": true}))
    );
}
