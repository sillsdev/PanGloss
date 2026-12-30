//! Integration tests for `constrain(order: "surface")` suffix transitions and `pruneDeadEnds` (#1988).

use std::sync::Arc;

use pg_grammar::compile::test_support::compile_grammar;
use pg_grammar::model::{
    CoOccurrenceAdjacency, MorphRuleDef, MorphemeCoOccurrenceRuleDef, MprFeatureDef, MprId, MprSet,
};
use pg_lexicon::identity_class_id;
use pg_parse::EngineConfig;
use pg_service::{CallCtx, CancelToken, GrammarSource, LoadReport, Request, Session};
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

fn simple_allo(guid: &str, morph_type: MorphType, form: &str) -> Allomorph {
    Allomorph {
        guid: guid.into(),
        morph_type,
        is_abstract: false,
        forms: vec![ws("en", form)],
        environments: Vec::new(),
        positions: Vec::new(),
        stem_name: None,
        inflection_classes: Vec::new(),
        ms_env_features: None,
        ms_env_part_of_speech: None,
        process: None,
    }
}

fn simple_sense(guid: &str, gloss: &str, msa: &str) -> Sense {
    Sense {
        guid: guid.into(),
        gloss: vec![ws("en", gloss)],
        definition: Vec::new(),
        msa: Some(msa.into()),
    }
}

fn infl_entry(
    guid: &str,
    form: &str,
    morph_type: MorphType,
    pos: &str,
    slot: &str,
    gloss: &str,
) -> LexEntry {
    let msa_guid = format!("msa-{guid}");
    LexEntry {
        guid: guid.into(),
        citation_form: vec![ws("en", form)],
        lexeme_morph_type: morph_type,
        allomorphs: vec![simple_allo(
            &format!("all-{guid}"),
            morph_type,
            form.trim_matches('-'),
        )],
        msas: vec![Msa::Inflectional {
            guid: msa_guid.clone(),
            part_of_speech: Some(pos.into()),
            slots: vec![slot.into()],
            features: None,
            exception_features: Vec::new(),
        }],
        senses: vec![simple_sense(&format!("sense-{guid}"), gloss, &msa_guid)],
        entry_refs: Vec::new(),
    }
}

fn deriv_entry(
    guid: &str,
    form: &str,
    from_pos: &str,
    to_pos: &str,
    to_features: Option<FeatureStructure>,
    gloss: &str,
) -> LexEntry {
    let msa_guid = format!("msa-{guid}");
    LexEntry {
        guid: guid.into(),
        citation_form: vec![ws("en", form)],
        lexeme_morph_type: MorphType::Suffix,
        allomorphs: vec![simple_allo(
            &format!("all-{guid}"),
            MorphType::Suffix,
            form.trim_matches('-'),
        )],
        msas: vec![Msa::Derivational {
            guid: msa_guid.clone(),
            from_part_of_speech: Some(from_pos.into()),
            to_part_of_speech: Some(to_pos.into()),
            from_features: None,
            to_features,
            from_inflection_class: None,
            to_inflection_class: None,
            from_exception_features: Vec::new(),
            to_exception_features: Vec::new(),
            from_stem_name: None,
        }],
        senses: vec![simple_sense(&format!("sense-{guid}"), gloss, &msa_guid)],
        entry_refs: Vec::new(),
    }
}

fn base_snapshot() -> Snapshot {
    let feat_num = ClosedFeature {
        guid: "feat-num".into(),
        name: "Number".into(),
        abbreviation: "num".into(),
        values: vec![
            FeatureValueSymbol {
                guid: "val-sg".into(),
                name: "Singular".into(),
                abbreviation: "sg".into(),
                catalog_source_id: None,
                gloss_abbreviation: String::new(),
            },
            FeatureValueSymbol {
                guid: "val-pl".into(),
                name: "Plural".into(),
                abbreviation: "pl".into(),
                catalog_source_id: None,
                gloss_abbreviation: String::new(),
            },
        ],
        catalog_source_id: None,
        gloss_abbreviation: String::new(),
    };
    let verb_pos = PartOfSpeech {
        guid: "pos-verb".into(),
        name: "Verb".into(),
        abbreviation: "v".into(),
        catalog_source_id: None,
        children: Vec::new(),
        inflection_classes: Vec::new(),
        default_inflection_class: None,
        inflectable_features: vec!["feat-num".into()],
        stem_names: Vec::new(),
        affix_slots: Vec::new(),
        affix_templates: Vec::new(),
    };
    let noun_pos = PartOfSpeech {
        guid: "pos-noun".into(),
        name: "Noun".into(),
        abbreviation: "n".into(),
        catalog_source_id: None,
        children: Vec::new(),
        inflection_classes: Vec::new(),
        default_inflection_class: None,
        inflectable_features: vec!["feat-num".into()],
        stem_names: Vec::new(),
        affix_slots: Vec::new(),
        affix_templates: Vec::new(),
    };
    let entry_verb = LexEntry {
        guid: "entry-verb-1".into(),
        citation_form: vec![ws("en", "pala")],
        lexeme_morph_type: MorphType::Root,
        allomorphs: vec![simple_allo("all-verb-1", MorphType::Root, "pala")],
        msas: vec![Msa::Stem {
            guid: "msa-verb-1".into(),
            part_of_speech: Some("pos-verb".into()),
            inflection_class: None,
            features: None,
            exception_features: Vec::new(),
            from_parts_of_speech: Vec::new(),
            slots: Vec::new(),
        }],
        senses: vec![simple_sense("sense-verb-1", "walk", "msa-verb-1")],
        entry_refs: Vec::new(),
    };
    let entry_noun = LexEntry {
        guid: "entry-noun-1".into(),
        citation_form: vec![ws("en", "muna")],
        lexeme_morph_type: MorphType::Root,
        allomorphs: vec![simple_allo("all-noun-1", MorphType::Root, "muna")],
        msas: vec![Msa::Stem {
            guid: "msa-noun-1".into(),
            part_of_speech: Some("pos-noun".into()),
            inflection_class: None,
            features: None,
            exception_features: Vec::new(),
            from_parts_of_speech: Vec::new(),
            slots: Vec::new(),
        }],
        senses: vec![simple_sense("sense-noun-1", "stone", "msa-noun-1")],
        entry_refs: Vec::new(),
    };
    Snapshot::new(
        Project {
            name: "synthetic-constrain-surface".into(),
            vernacular_writing_systems: vec!["en".into()],
            analysis_writing_systems: vec!["en".into()],
            writing_systems: Vec::new(),
            exemplar_characters: Vec::new(),
        },
        FeatureSystems {
            phonological: FeatureSystem::default(),
            morphosyntactic: FeatureSystem {
                closed_features: vec![feat_num],
                complex_features: Vec::new(),
                feature_structure_types: Vec::new(),
            },
        },
        Phonology {
            phoneme_set: None,
            phonemes: [
                "a", "e", "h", "i", "k", "l", "m", "n", "o", "p", "r", "s", "t", "u", "w", "y",
            ]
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
            entries: vec![entry_verb, entry_noun],
            msa_equality: None,
            homograph_numbers: Default::default(),
            missing_lexeme_forms: Default::default(),
        },
    )
}

fn session_of_grammar(grammar: Arc<pg_grammar::model::Grammar>) -> Session {
    Session::open(
        grammar,
        GrammarSource {
            semantic_hash: "ab".repeat(32),
            writing_system_digest: None,
        },
        EngineConfig::cli(),
        LoadReport::default(),
    )
}

fn ask(session: &Session, mut body: Value) -> Value {
    body["id"] = json!("c1");
    body["op"] = json!("constrain");
    let resp = match Request::from_value(body) {
        Ok(req) => pg_service::handle(
            session,
            req,
            &CallCtx {
                cancel: &CancelToken::new(),
                marks: None,
            },
        ),
        Err(err) => *err,
    };
    serde_json::to_value(resp).unwrap()
}

fn rule_id_for(answer: &Value, entry_guid: &str) -> String {
    answer["nextMorphemes"]
        .as_array()
        .expect("nextMorphemes")
        .iter()
        .find(|item| item["entryGuid"].as_str() == Some(entry_guid))
        .unwrap_or_else(|| panic!("entryGuid {entry_guid} missing from {answer}"))["ruleId"]
        .as_str()
        .expect("ruleId")
        .to_string()
}

fn has_entry(answer: &Value, entry_guid: &str) -> bool {
    answer["nextMorphemes"]
        .as_array()
        .expect("nextMorphemes")
        .iter()
        .any(|item| item["entryGuid"].as_str() == Some(entry_guid))
}

fn slot(guid: &str, name: &str, optional: bool) -> AffixSlot {
    AffixSlot {
        guid: guid.into(),
        name: name.into(),
        optional,
    }
}

fn template(
    guid: &str,
    name: &str,
    is_final: bool,
    prefixes: &[&str],
    suffixes: &[&str],
) -> AffixTemplate {
    AffixTemplate {
        guid: guid.into(),
        name: name.into(),
        disabled: false,
        is_final,
        prefix_slots: prefixes.iter().map(|s| (*s).into()).collect(),
        suffix_slots: suffixes.iter().map(|s| (*s).into()).collect(),
    }
}

fn affix_rule_idx(grammar: &pg_grammar::model::Grammar, entry_guid: &str) -> usize {
    grammar
        .mrules
        .iter()
        .position(|def| {
            def.morpheme()
                .and_then(|m| grammar.morphemes.get(m.0 as usize))
                .and_then(|info| info.owner.as_ref())
                .is_some_and(|o| o.entry_guid == entry_guid)
        })
        .unwrap_or_else(|| panic!("missing rule for {entry_guid}"))
}

fn add_anywhere_exclude(grammar: &mut pg_grammar::model::Grammar, entry_a: &str, entry_b: &str) {
    let idx_a = affix_rule_idx(grammar, entry_a);
    let idx_b = affix_rule_idx(grammar, entry_b);
    let m_a = grammar.mrules[idx_a].morpheme().unwrap();
    let m_b = grammar.mrules[idx_b].morpheme().unwrap();
    grammar.morphemes[m_a.0 as usize]
        .co_occurrence
        .push(MorphemeCoOccurrenceRuleDef {
            require: false,
            others: vec![m_b],
            adjacency: CoOccurrenceAdjacency::Anywhere,
            source_guid: None,
        });
}

#[test]
fn surface_order_keeps_optional_suffix_slot_after_prefix_and_deriv_after_suffix() {
    let mut snapshot = base_snapshot();
    let noun_pos = snapshot
        .morphology
        .parts_of_speech
        .iter_mut()
        .find(|p| p.guid == "pos-noun")
        .unwrap();
    noun_pos.affix_slots = vec![
        slot("slot-noun-loc", "Locative", true),
        slot("slot-noun-nc", "NounClass", true),
    ];
    noun_pos.affix_templates = vec![template(
        "tmpl-noun-nc-loc",
        "NounNcLoc",
        true,
        &["slot-noun-nc"],
        &["slot-noun-loc"],
    )];
    snapshot.lexicon.entries.extend([
        infl_entry(
            "entry-nc",
            "m-",
            MorphType::Prefix,
            "pos-noun",
            "slot-noun-nc",
            "NC.1",
        ),
        infl_entry(
            "entry-loc",
            "-ni",
            MorphType::Suffix,
            "pos-noun",
            "slot-noun-loc",
            "LOC",
        ),
        deriv_entry("entry-caus", "-ish", "pos-verb", "pos-verb", None, "CAUS"),
        deriv_entry(
            "entry-deriv-er",
            "-er",
            "pos-verb",
            "pos-noun",
            None,
            "AGT.NMLZ",
        ),
    ]);

    let (grammar, _) = compile_grammar(&snapshot).unwrap();
    let session = session_of_grammar(Arc::new(grammar));

    let start_noun = ask(
        &session,
        json!({
            "root": { "entryGuid": "entry-noun-1" },
            "order": "surface",
            "includeDerivation": false,
            "includeCompounding": false,
        }),
    );
    let nc_id = rule_id_for(&start_noun, "entry-nc");
    let loc_id = rule_id_for(&start_noun, "entry-loc");

    // Pattern 1 (miss_suf0): NC + LOC stays visible under both pruneDeadEnds settings.
    for prune in [false, true] {
        let nc_only = ask(
            &session,
            json!({
                "root": { "entryGuid": "entry-noun-1" },
                "order": "surface",
                "morphemes": [{ "ruleId": nc_id }],
                "includeDerivation": false,
                "includeCompounding": false,
                "pruneDeadEnds": prune,
            }),
        );
        assert_eq!(nc_only["valid"], true, "prune={prune}: {nc_only}");
        assert_eq!(nc_only["canEnd"], true, "prune={prune}: {nc_only}");
        assert!(
            has_entry(&nc_only, "entry-loc"),
            "prune={prune}: optional LOC suffix missing after NC: {nc_only}"
        );
    }
    let nc_loc = ask(
        &session,
        json!({
            "root": { "entryGuid": "entry-noun-1" },
            "order": "surface",
            "morphemes": [{ "ruleId": nc_id }, { "ruleId": loc_id }],
            "includeDerivation": false,
            "includeCompounding": false,
        }),
    );
    assert_eq!(nc_loc["valid"], true, "{nc_loc}");
    assert_eq!(nc_loc["canEnd"], true, "{nc_loc}");

    let verb_start = ask(
        &session,
        json!({
            "root": { "entryGuid": "entry-verb-1" },
            "order": "firing",
            "includeDerivation": true,
            "includeCompounding": false,
        }),
    );
    let caus_id = rule_id_for(&verb_start, "entry-caus");
    let nmlz_id = rule_id_for(&verb_start, "entry-deriv-er");

    // Pattern 1 (miss_suf0): NC.1 + CAUS + AGT.NMLZ stays visible under both pruneDeadEnds settings.
    for prune in [false, true] {
        let verb_nc = ask(
            &session,
            json!({
                "root": { "entryGuid": "entry-verb-1" },
                "order": "surface",
                "morphemes": [{ "ruleId": nc_id }],
                "includeDerivation": true,
                "includeCompounding": false,
                "pruneDeadEnds": prune,
            }),
        );
        assert_eq!(verb_nc["valid"], true, "prune={prune}: {verb_nc}");
        assert!(
            has_entry(&verb_nc, "entry-caus"),
            "prune={prune}: NC.1 must offer CAUS: {verb_nc}"
        );
        let verb_nc_caus = ask(
            &session,
            json!({
                "root": { "entryGuid": "entry-verb-1" },
                "order": "surface",
                "morphemes": [{ "ruleId": nc_id }, { "ruleId": caus_id }],
                "includeDerivation": true,
                "includeCompounding": false,
                "pruneDeadEnds": prune,
            }),
        );
        assert_eq!(verb_nc_caus["valid"], true, "prune={prune}: {verb_nc_caus}");
        assert_eq!(
            verb_nc_caus["canEnd"], false,
            "prune={prune}: {verb_nc_caus}"
        );
        assert!(
            has_entry(&verb_nc_caus, "entry-deriv-er"),
            "prune={prune}: [NC.1, CAUS] must offer AGT.NMLZ: {verb_nc_caus}"
        );
    }

    let full = ask(
        &session,
        json!({
            "root": { "entryGuid": "entry-verb-1" },
            "order": "surface",
            "morphemes": [{ "ruleId": nc_id }, { "ruleId": caus_id }, { "ruleId": nmlz_id }],
            "includeDerivation": true,
            "includeCompounding": false,
        }),
    );
    assert_eq!(full["valid"], true, "{full}");
    assert_eq!(full["canEnd"], true, "{full}");
}

#[test]
fn surface_order_swh_template_suffix_gaps_and_prune_dead_ends() {
    let mut snapshot = base_snapshot();
    let verb_pos = snapshot
        .morphology
        .parts_of_speech
        .iter_mut()
        .find(|p| p.guid == "pos-verb")
        .unwrap();
    verb_pos.affix_slots = vec![
        slot("slot-subj", "SM", false),
        slot("slot-tense", "TAM", true),
        slot("slot-om", "OM", true),
        slot("slot-ind", "IND", false),
        slot("slot-post", "POST.PL", true),
        slot("slot-rel", "REL", false),
    ];
    verb_pos.affix_templates = vec![
        template(
            "tmpl-verb-std",
            "VerbStd",
            true,
            &["slot-subj", "slot-tense", "slot-om"],
            &["slot-ind", "slot-post"],
        ),
        template(
            "tmpl-verb-rel",
            "VerbRel",
            true,
            &["slot-subj", "slot-tense", "slot-om"],
            &["slot-ind", "slot-rel"],
        ),
    ];
    snapshot.lexicon.entries.extend([
        infl_entry(
            "entry-subj-ni",
            "ni-",
            MorphType::Prefix,
            "pos-verb",
            "slot-subj",
            "SM",
        ),
        infl_entry(
            "entry-tense-ta",
            "ta-",
            MorphType::Prefix,
            "pos-verb",
            "slot-tense",
            "TAM",
        ),
        infl_entry(
            "entry-om",
            "mu-",
            MorphType::Prefix,
            "pos-verb",
            "slot-om",
            "OM",
        ),
        infl_entry(
            "entry-ind",
            "-a",
            MorphType::Suffix,
            "pos-verb",
            "slot-ind",
            "IND",
        ),
        infl_entry(
            "entry-rel",
            "-ye",
            MorphType::Suffix,
            "pos-verb",
            "slot-rel",
            "REL",
        ),
        infl_entry(
            "entry-post",
            "-po",
            MorphType::Suffix,
            "pos-verb",
            "slot-post",
            "POST.PL",
        ),
        deriv_entry("entry-appl", "-i", "pos-verb", "pos-verb", None, "APPL"),
        deriv_entry("entry-pass", "-w", "pos-verb", "pos-verb", None, "PASS"),
    ]);

    let (grammar, _) = compile_grammar(&snapshot).unwrap();
    let session = session_of_grammar(Arc::new(grammar));

    let firing_start = ask(
        &session,
        json!({
            "root": { "entryGuid": "entry-verb-1" },
            "order": "firing",
            "includeDerivation": true,
            "includeCompounding": false,
        }),
    );
    let appl_id = rule_id_for(&firing_start, "entry-appl");
    let pass_id = rule_id_for(&firing_start, "entry-pass");
    let ind_id = rule_id_for(&firing_start, "entry-ind");
    let after_ind = ask(
        &session,
        json!({
            "root": { "entryGuid": "entry-verb-1" },
            "order": "firing",
            "morphemes": [{ "ruleId": ind_id }],
            "includeDerivation": true,
            "includeCompounding": false,
        }),
    );
    let rel_id = rule_id_for(&after_ind, "entry-rel");
    let post_id = rule_id_for(&after_ind, "entry-post");
    let om_id = rule_id_for(&after_ind, "entry-om");
    let tam_id = rule_id_for(&after_ind, "entry-tense-ta");
    let sm_id = rule_id_for(&after_ind, "entry-subj-ni");

    // Pattern 2 & 3 (s1_invalid + s1_empty_ce): [SM, IND] keeps REL and POST.PL visible.
    for prune in [false, true] {
        let sm_ind = ask(
            &session,
            json!({
                "root": { "entryGuid": "entry-verb-1" },
                "order": "surface",
                "morphemes": [{ "ruleId": sm_id }, { "ruleId": ind_id }],
                "includeDerivation": true,
                "includeCompounding": false,
                "pruneDeadEnds": prune,
            }),
        );
        assert_eq!(sm_ind["valid"], true, "prune={prune}: {sm_ind}");
        assert_eq!(sm_ind["canEnd"], true, "prune={prune}: {sm_ind}");
        assert!(has_entry(&sm_ind, "entry-rel"), "prune={prune}: {sm_ind}");
        assert!(has_entry(&sm_ind, "entry-post"), "prune={prune}: {sm_ind}");
    }
    for suf in [&rel_id, &post_id] {
        let surf = ask(
            &session,
            json!({
                "root": { "entryGuid": "entry-verb-1" },
                "order": "surface",
                "morphemes": [{ "ruleId": sm_id }, { "ruleId": ind_id }, { "ruleId": suf }],
                "includeDerivation": true,
                "includeCompounding": false,
            }),
        );
        assert_eq!(surf["valid"], true, "{surf}");
        assert_eq!(surf["canEnd"], true, "{surf}");
    }

    // Pattern 4 (miss_suf1): [SM, APPL] offers both PASS and IND under both pruneDeadEnds settings.
    for prune in [false, true] {
        let sm_appl = ask(
            &session,
            json!({
                "root": { "entryGuid": "entry-verb-1" },
                "order": "surface",
                "morphemes": [{ "ruleId": sm_id }, { "ruleId": appl_id }],
                "includeDerivation": true,
                "includeCompounding": false,
                "pruneDeadEnds": prune,
            }),
        );
        assert_eq!(sm_appl["valid"], true, "prune={prune}: {sm_appl}");
        assert!(
            has_entry(&sm_appl, "entry-pass"),
            "prune={prune}: {sm_appl}"
        );
        assert!(has_entry(&sm_appl, "entry-ind"), "prune={prune}: {sm_appl}");
    }

    // Pattern 5: pruneDeadEnds keeps live suffix edges at (2,1), (2,2), and (3,2) with mandatory SM.
    let cases = [
        (vec![&sm_id, &tam_id, &ind_id], "entry-post", "(2,1)"),
        (
            vec![&sm_id, &tam_id, &appl_id, &ind_id],
            "entry-post",
            "(2,2)",
        ),
        (
            vec![&sm_id, &tam_id, &om_id, &appl_id, &pass_id],
            "entry-ind",
            "(3,2)",
        ),
    ];
    for (seq, expected, label) in cases {
        let unpruned = ask(
            &session,
            json!({
                "root": { "entryGuid": "entry-verb-1" },
                "order": "surface",
                "morphemes": seq.iter().map(|id| json!({ "ruleId": id })).collect::<Vec<_>>(),
                "includeDerivation": true,
                "includeCompounding": false,
                "pruneDeadEnds": false,
            }),
        );
        let pruned = ask(
            &session,
            json!({
                "root": { "entryGuid": "entry-verb-1" },
                "order": "surface",
                "morphemes": seq.iter().map(|id| json!({ "ruleId": id })).collect::<Vec<_>>(),
                "includeDerivation": true,
                "includeCompounding": false,
                "pruneDeadEnds": true,
            }),
        );
        assert!(
            has_entry(&unpruned, expected),
            "{label} unpruned: {unpruned}"
        );
        assert!(has_entry(&pruned, expected), "{label} pruned: {pruned}");
    }

    // Verify s1_invalid in isolation with only tmpl-verb-rel (mandatory REL between IND and SM).
    let mut rel_only_snap = snapshot;
    rel_only_snap
        .morphology
        .parts_of_speech
        .iter_mut()
        .find(|p| p.guid == "pos-verb")
        .unwrap()
        .affix_templates
        .retain(|t| t.guid == "tmpl-verb-rel");
    let (rel_grammar, _) = compile_grammar(&rel_only_snap).unwrap();
    let rel_session = session_of_grammar(Arc::new(rel_grammar));
    let rel_start = ask(
        &rel_session,
        json!({
            "root": { "entryGuid": "entry-verb-1" },
            "order": "firing",
            "includeDerivation": false,
            "includeCompounding": false,
        }),
    );
    let r_ind = rule_id_for(&rel_start, "entry-ind");
    let r_after_ind = ask(
        &rel_session,
        json!({
            "root": { "entryGuid": "entry-verb-1" },
            "order": "firing",
            "morphemes": [{ "ruleId": r_ind }],
            "includeDerivation": false,
            "includeCompounding": false,
        }),
    );
    let r_rel = rule_id_for(&r_after_ind, "entry-rel");
    let r_after_rel = ask(
        &rel_session,
        json!({
            "root": { "entryGuid": "entry-verb-1" },
            "order": "firing",
            "morphemes": [{ "ruleId": r_ind }, { "ruleId": r_rel }],
            "includeDerivation": false,
            "includeCompounding": false,
        }),
    );
    let r_sm = rule_id_for(&r_after_rel, "entry-subj-ni");
    for prune in [false, true] {
        let r_sm_ind = ask(
            &rel_session,
            json!({
                "root": { "entryGuid": "entry-verb-1" },
                "order": "surface",
                "morphemes": [{ "ruleId": r_sm }, { "ruleId": r_ind }],
                "includeDerivation": false,
                "includeCompounding": false,
                "pruneDeadEnds": prune,
            }),
        );
        assert_eq!(r_sm_ind["valid"], true, "prune={prune}: {r_sm_ind}");
        assert_eq!(r_sm_ind["canEnd"], false, "prune={prune}: {r_sm_ind}");
        assert!(
            has_entry(&r_sm_ind, "entry-rel"),
            "prune={prune}: {r_sm_ind}"
        );
    }
    let r_full = ask(
        &rel_session,
        json!({
            "root": { "entryGuid": "entry-verb-1" },
            "order": "surface",
            "morphemes": [{ "ruleId": r_sm }, { "ruleId": r_ind }, { "ruleId": r_rel }],
            "includeDerivation": false,
            "includeCompounding": false,
        }),
    );
    assert_eq!(r_full["valid"], true, "{r_full}");
    assert_eq!(r_full["canEnd"], true, "{r_full}");
}

#[test]
fn surface_order_prune_dead_ends_strips_conflicting_pending_suffix() {
    let mut snapshot = base_snapshot();
    let verb_pos = snapshot
        .morphology
        .parts_of_speech
        .iter_mut()
        .find(|p| p.guid == "pos-verb")
        .unwrap();
    verb_pos.affix_slots = vec![
        slot("slot-subj", "SM", false),
        slot("slot-live", "Live", true),
        slot("slot-dead", "Dead", true),
    ];
    verb_pos.affix_templates = vec![template(
        "tmpl-verb",
        "Verb",
        true,
        &["slot-subj"],
        &["slot-live", "slot-dead"],
    )];
    snapshot.lexicon.entries.extend([
        infl_entry(
            "entry-subj",
            "ni-",
            MorphType::Prefix,
            "pos-verb",
            "slot-subj",
            "SM",
        ),
        infl_entry(
            "entry-live",
            "-a",
            MorphType::Suffix,
            "pos-verb",
            "slot-live",
            "LIVE",
        ),
        infl_entry(
            "entry-dead",
            "-e",
            MorphType::Suffix,
            "pos-verb",
            "slot-dead",
            "DEAD",
        ),
    ]);

    let (mut grammar, _) = compile_grammar(&snapshot).unwrap();
    add_anywhere_exclude(&mut grammar, "entry-dead", "entry-subj");
    let session = session_of_grammar(Arc::new(grammar));

    let start = ask(
        &session,
        json!({
            "root": { "entryGuid": "entry-verb-1" },
            "order": "surface",
            "includeDerivation": false,
            "includeCompounding": false,
        }),
    );
    let sm_id = rule_id_for(&start, "entry-subj");
    let live_id = rule_id_for(&start, "entry-live");

    let unpruned = ask(
        &session,
        json!({
            "root": { "entryGuid": "entry-verb-1" },
            "order": "surface",
            "morphemes": [{ "ruleId": sm_id }, { "ruleId": live_id }],
            "includeDerivation": false,
            "includeCompounding": false,
            "pruneDeadEnds": false,
        }),
    );
    let pruned = ask(
        &session,
        json!({
            "root": { "entryGuid": "entry-verb-1" },
            "order": "surface",
            "morphemes": [{ "ruleId": sm_id }, { "ruleId": live_id }],
            "includeDerivation": false,
            "includeCompounding": false,
            "pruneDeadEnds": true,
        }),
    );
    assert!(has_entry(&unpruned, "entry-dead"), "{unpruned}");
    assert!(!has_entry(&pruned, "entry-dead"), "{pruned}");
}

#[test]
fn surface_order_rejects_prefix_when_mandatory_suffix_conflicts() {
    let mut snapshot = base_snapshot();
    let verb_pos = snapshot
        .morphology
        .parts_of_speech
        .iter_mut()
        .find(|p| p.guid == "pos-verb")
        .unwrap();
    verb_pos.affix_slots = vec![
        slot("slot-subj", "SM", false),
        slot("slot-req-bad", "ReqBad", false),
    ];
    verb_pos.affix_templates = vec![template(
        "tmpl-verb",
        "Verb",
        true,
        &["slot-subj"],
        &["slot-req-bad"],
    )];
    snapshot.lexicon.entries.extend([
        infl_entry(
            "entry-subj",
            "ni-",
            MorphType::Prefix,
            "pos-verb",
            "slot-subj",
            "SM",
        ),
        infl_entry(
            "entry-req-bad",
            "-e",
            MorphType::Suffix,
            "pos-verb",
            "slot-req-bad",
            "REQ",
        ),
    ]);

    let (mut grammar, _) = compile_grammar(&snapshot).unwrap();
    add_anywhere_exclude(&mut grammar, "entry-req-bad", "entry-subj");
    let session = session_of_grammar(Arc::new(grammar));

    let start = ask(
        &session,
        json!({
            "order": "surface",
            "includeDerivation": false,
            "includeCompounding": false,
        }),
    );
    let sm_id = rule_id_for(&start, "entry-subj");
    let res = ask(
        &session,
        json!({
            "root": { "entryGuid": "entry-verb-1" },
            "order": "surface",
            "morphemes": [{ "ruleId": sm_id }],
            "includeDerivation": false,
            "includeCompounding": false,
        }),
    );
    assert_eq!(res["valid"], false, "{res}");
    assert_eq!(res["complete"], true, "{res}");
}

#[test]
fn pending_template_prefix_cap_sets_incomplete_and_propagates_to_no_root_surface() {
    let mut snapshot = base_snapshot();
    let verb_pos = snapshot
        .morphology
        .parts_of_speech
        .iter_mut()
        .find(|p| p.guid == "pos-verb")
        .unwrap();
    verb_pos.affix_slots = vec![
        slot("slot-cap-p", "CapP", true),
        slot("slot-cap-s", "CapS", false),
    ];
    verb_pos.affix_templates = vec![template(
        "tmpl-cap",
        "Cap",
        true,
        &["slot-cap-p"],
        &["slot-cap-s"],
    )];
    snapshot.lexicon.entries.push(infl_entry(
        "entry-cap-p",
        "ka-",
        MorphType::Prefix,
        "pos-verb",
        "slot-cap-p",
        "CAP.P",
    ));
    for i in 0..70 {
        let form = format!("-s{i}");
        snapshot.lexicon.entries.push(infl_entry(
            &format!("entry-cap-s-{i}"),
            &form,
            MorphType::Suffix,
            "pos-verb",
            "slot-cap-s",
            "CAP.S",
        ));
    }

    let (mut grammar, _) = compile_grammar(&snapshot).unwrap();
    let mpr_id = MprId(grammar.mpr_features.len() as u32);
    grammar.mpr_names.push("never-set".into());
    grammar.mpr_features.push(MprFeatureDef {
        xml_id: "mpr-never-set".into(),
        name: "never-set".into(),
        abbreviation: None,
        description: None,
    });
    let mut req_mpr = MprSet::EMPTY;
    req_mpr.insert(mpr_id);
    let p_idx = affix_rule_idx(&grammar, "entry-cap-p");
    if let MorphRuleDef::AffixProcess(def) = &mut grammar.mrules[p_idx] {
        def.allomorphs[0].required_mpr = req_mpr;
    }
    let verb_sig = identity_class_id(
        &grammar,
        grammar
            .entries
            .iter()
            .find(|e| e.source_guid.as_deref() == Some("entry-verb-1"))
            .unwrap(),
    )
    .unwrap()
    .as_str()
    .to_string();
    let session = session_of_grammar(Arc::new(grammar));

    let start = ask(
        &session,
        json!({
            "order": "surface",
            "includeDerivation": false,
            "includeCompounding": false,
        }),
    );
    let cap_p_id = rule_id_for(&start, "entry-cap-p");

    let rooted = ask(
        &session,
        json!({
            "root": { "entryGuid": "entry-verb-1" },
            "order": "surface",
            "morphemes": [{ "ruleId": cap_p_id }],
            "includeDerivation": false,
            "includeCompounding": false,
        }),
    );
    assert_eq!(rooted["valid"], true, "{rooted}");
    assert_eq!(rooted["complete"], false, "{rooted}");
    assert_eq!(rooted["stopReason"], "work_limit", "{rooted}");
    assert!(rooted.get("stateHash").is_none(), "{rooted}");

    let no_root = ask(
        &session,
        json!({
            "order": "surface",
            "morphemes": [{ "ruleId": cap_p_id }],
            "includeDerivation": false,
            "includeCompounding": false,
        }),
    );
    assert_eq!(no_root["valid"], true, "{no_root}");
    assert_eq!(no_root["complete"], false, "{no_root}");
    assert_eq!(no_root["stopReason"], "work_limit", "{no_root}");
    assert!(no_root.get("stateHash").is_none(), "{no_root}");
    let classes: Vec<&str> = no_root["compatibleStemClasses"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert!(classes.contains(&verb_sig.as_str()), "{no_root}");
}

#[test]
fn pending_suffix_derivations_prune_checks_actual_prefix_constraints() {
    let mut snapshot = base_snapshot();
    let noun_pos = snapshot
        .morphology
        .parts_of_speech
        .iter_mut()
        .find(|p| p.guid == "pos-noun")
        .unwrap();
    noun_pos.affix_slots = vec![
        slot("slot-noun-pfx", "NPfx", false),
        slot("slot-noun-req", "NReq", false),
    ];
    noun_pos.affix_templates = vec![template(
        "tmpl-noun",
        "Noun",
        true,
        &["slot-noun-pfx"],
        &["slot-noun-req"],
    )];
    let fs_pl = FeatureStructure {
        values: vec![FeatureValue {
            feature: "feat-num".into(),
            value: FeatureValueKind::Closed {
                value: "val-pl".into(),
            },
        }],
    };
    snapshot.lexicon.entries.extend([
        infl_entry(
            "entry-p-target",
            "ma-",
            MorphType::Prefix,
            "pos-noun",
            "slot-noun-pfx",
            "TGT",
        ),
        infl_entry(
            "entry-p-other",
            "ki-",
            MorphType::Prefix,
            "pos-noun",
            "slot-noun-pfx",
            "OTH",
        ),
        infl_entry(
            "entry-n-req",
            "-o",
            MorphType::Suffix,
            "pos-noun",
            "slot-noun-req",
            "REQ",
        ),
        deriv_entry(
            "entry-deriv-ok",
            "-er",
            "pos-verb",
            "pos-noun",
            Some(fs_pl),
            "OK",
        ),
        deriv_entry(
            "entry-deriv-bad",
            "-as",
            "pos-verb",
            "pos-noun",
            None,
            "BAD",
        ),
    ]);

    let (mut grammar, _) = compile_grammar(&snapshot).unwrap();
    let ok_idx = affix_rule_idx(&grammar, "entry-deriv-ok");
    let bad_idx = affix_rule_idx(&grammar, "entry-deriv-bad");
    let bad_out = match &grammar.mrules[bad_idx] {
        MorphRuleDef::AffixProcess(def) => grammar.fs_interner.get(def.out_syn_fs),
        _ => panic!("expected affix process"),
    };
    fn find_extra_feat(
        ok_fs: &pg_featstruct::FeatureStruct,
        bad_fs: &pg_featstruct::FeatureStruct,
    ) -> Option<pg_featstruct::FeatId> {
        for (f, v) in ok_fs.entries() {
            match (v, bad_fs.get(*f)) {
                (_, None) => return Some(*f),
                (
                    pg_featstruct::FeatureValue::Complex(ok_inner),
                    Some(pg_featstruct::FeatureValue::Complex(bad_inner)),
                ) => {
                    if let Some(found) = find_extra_feat(ok_inner, bad_inner) {
                        return Some(found);
                    }
                }
                _ => {}
            }
        }
        None
    }
    let num_feat = match &grammar.mrules[ok_idx] {
        MorphRuleDef::AffixProcess(def) => {
            find_extra_feat(grammar.fs_interner.get(def.out_syn_fs), bad_out)
                .expect("feat-num present on entry-deriv-ok but not entry-deriv-bad")
        }
        _ => panic!("expected affix process"),
    };
    let tgt_idx = affix_rule_idx(&grammar, "entry-p-target");
    if let MorphRuleDef::AffixProcess(def) = &mut grammar.mrules[tgt_idx] {
        def.obligatory_features.push(num_feat);
    }
    let session = session_of_grammar(Arc::new(grammar));

    let start = ask(
        &session,
        json!({
            "order": "surface",
            "includeDerivation": true,
            "includeCompounding": false,
        }),
    );
    let tgt_id = rule_id_for(&start, "entry-p-target");

    let unpruned = ask(
        &session,
        json!({
            "root": { "entryGuid": "entry-verb-1" },
            "order": "surface",
            "morphemes": [{ "ruleId": tgt_id }],
            "includeDerivation": true,
            "includeCompounding": false,
            "pruneDeadEnds": false,
        }),
    );
    let pruned = ask(
        &session,
        json!({
            "root": { "entryGuid": "entry-verb-1" },
            "order": "surface",
            "morphemes": [{ "ruleId": tgt_id }],
            "includeDerivation": true,
            "includeCompounding": false,
            "pruneDeadEnds": true,
        }),
    );
    assert!(has_entry(&unpruned, "entry-deriv-ok"), "{unpruned}");
    assert!(has_entry(&unpruned, "entry-deriv-bad"), "{unpruned}");
    assert!(has_entry(&pruned, "entry-deriv-ok"), "{pruned}");
    assert!(
        !has_entry(&pruned, "entry-deriv-bad"),
        "entry-p-other must not satisfy entry-p-target's obligatory feature: {pruned}"
    );
}
