//! Regression tests for dual-compiled clitic `MoStemMsa` entries in `generate`.

use std::sync::Arc;

use pg_grammar::model::{Grammar, MRuleId, MorphRuleDef};
use pg_service::ops::generate::DEFAULT_GENERATION_WORK_CAP;
use pg_snapshot::{
    AffixSlot, AffixTemplate, Allomorph, CompoundConstituentRequirement, CompoundOutcome,
    CompoundRule, FwClass, LexEntry, MorphType, Msa, PartOfSpeech, Sense, Snapshot, WsForm,
};
use serde_json::{json, Value};

const KAT_SNAPSHOT: &str =
    include_str!("../../../../docs/divergences/evidence/071/kat-snapshot.json");
const ROOT_ENTRY: &str = "00000000-0000-0000-0000-000000000100";
const ROOT_MSA: &str = "00000000-0000-0000-0000-000000000102";
const PREFIX_ENTRY: &str = "00000000-0000-0000-0000-000000000110";
const PREFIX_MSA: &str = "00000000-0000-0000-0000-000000000112";
const ENCLITIC_ENTRY: &str = "00000000-0000-0000-0000-000000000120";
const ENCLITIC_FORM: &str = "00000000-0000-0000-0000-000000000121";
const ENCLITIC_MSA: &str = "00000000-0000-0000-0000-000000000122";

fn load_clitic_kin_grammar(no_default_compounding: bool, with_authored_compound: bool) -> Grammar {
    let mut snapshot = Snapshot::from_json(KAT_SNAPSHOT).expect("kat snapshot parses");
    snapshot.phonology.rules.clear();
    snapshot.morphology.parser_parameters.no_default_compounding = no_default_compounding;

    let kin_pos = "00000000-0000-0000-0000-0000000000f0".to_string();
    let slot_nc = "00000000-0000-0000-0000-0000000000f1".to_string();
    let ws = |tag: &str, form: &str| {
        vec![WsForm {
            ws: tag.into(),
            form: form.into(),
        }]
    };
    let allo = |guid: &str, morph_type: MorphType, form: &str| Allomorph {
        guid: guid.into(),
        morph_type,
        is_abstract: false,
        forms: ws("fx", form),
        environments: Vec::new(),
        positions: Vec::new(),
        stem_name: None,
        inflection_classes: Vec::new(),
        ms_env_features: None,
        ms_env_part_of_speech: None,
        process: None,
    };
    let sense = |guid: &str, gloss: &str, msa: &str| {
        vec![Sense {
            guid: guid.into(),
            gloss: ws("en", gloss),
            definition: Vec::new(),
            msa: Some(msa.into()),
        }]
    };
    snapshot.morphology.parts_of_speech.push(PartOfSpeech {
        guid: kin_pos.clone(),
        name: "Kin".into(),
        abbreviation: "kin".into(),
        catalog_source_id: None,
        children: Vec::new(),
        inflection_classes: Vec::new(),
        default_inflection_class: None,
        inflectable_features: Vec::new(),
        stem_names: Vec::new(),
        affix_slots: vec![AffixSlot {
            guid: slot_nc.clone(),
            name: "NC".into(),
            optional: false,
        }],
        affix_templates: vec![AffixTemplate {
            guid: "00000000-0000-0000-0000-0000000000f2".into(),
            name: "KinTemplate".into(),
            disabled: false,
            prefix_slots: vec![slot_nc.clone()],
            suffix_slots: Vec::new(),
            is_final: true,
        }],
    });
    let req = || CompoundConstituentRequirement {
        part_of_speech: Some(kin_pos.clone()),
        ..Default::default()
    };
    snapshot.morphology.compound_rules = with_authored_compound
        .then(|| CompoundRule::Endocentric {
            guid: "00000000-0000-0000-0000-0000000000f3".into(),
            name: "KinCompound".into(),
            disabled: false,
            head_last: false,
            left: req(),
            right: req(),
            overriding: CompoundOutcome::default(),
        })
        .into_iter()
        .collect();
    let stem_msa = |guid: &str, from: Vec<String>| Msa::Stem {
        guid: guid.into(),
        part_of_speech: Some(kin_pos.clone()),
        inflection_class: None,
        features: None,
        exception_features: Vec::new(),
        from_parts_of_speech: from,
        slots: Vec::new(),
    };
    snapshot.lexicon.entries.extend([
        LexEntry {
            guid: ROOT_ENTRY.into(),
            citation_form: ws("fx", "taka"),
            lexeme_morph_type: MorphType::Stem,
            allomorphs: vec![allo(
                "00000000-0000-0000-0000-000000000101",
                MorphType::Stem,
                "taka",
            )],
            msas: vec![stem_msa(ROOT_MSA, Vec::new())],
            senses: sense("00000000-0000-0000-0000-000000000103", "kin-stem", ROOT_MSA),
            entry_refs: Vec::new(),
        },
        LexEntry {
            guid: PREFIX_ENTRY.into(),
            citation_form: ws("fx", "na-"),
            lexeme_morph_type: MorphType::Prefix,
            allomorphs: vec![allo(
                "00000000-0000-0000-0000-000000000111",
                MorphType::Prefix,
                "na",
            )],
            msas: vec![Msa::Inflectional {
                guid: PREFIX_MSA.into(),
                part_of_speech: Some(kin_pos.clone()),
                slots: vec![slot_nc],
                features: None,
                exception_features: Vec::new(),
            }],
            senses: sense("00000000-0000-0000-0000-000000000113", "NC", PREFIX_MSA),
            entry_refs: Vec::new(),
        },
        LexEntry {
            guid: ENCLITIC_ENTRY.into(),
            citation_form: ws("fx", "=sa"),
            lexeme_morph_type: MorphType::Enclitic,
            allomorphs: vec![allo(ENCLITIC_FORM, MorphType::Enclitic, "sa")],
            msas: vec![stem_msa(ENCLITIC_MSA, vec![kin_pos.clone()])],
            senses: sense(
                "00000000-0000-0000-0000-000000000123",
                "POSS.ENCL",
                ENCLITIC_MSA,
            ),
            entry_refs: Vec::new(),
        },
    ]);
    pg_grammar::compile::test_support::compile_grammar(&snapshot)
        .expect("clitic kin snapshot compiles")
        .0
}

fn find_enclitic_mrule(grammar: &Grammar) -> usize {
    grammar
        .mrules
        .iter()
        .position(|rule| {
            rule.morpheme().is_some_and(|m| {
                let info = &grammar.morphemes[m.0 as usize];
                info.owner
                    .as_ref()
                    .is_some_and(|o| o.entry_guid == ENCLITIC_ENTRY)
                    && info.source_msa_guid.as_deref() == Some(ENCLITIC_MSA)
            })
        })
        .expect("enclitic affix-process rule")
}

fn ask_generate(grammar: &Arc<Grammar>, enclitic_item: Value) -> Value {
    crate::ops::test_support_ask::ask(
        grammar,
        DEFAULT_GENERATION_WORK_CAP,
        "generate",
        &json!({
            "request": {
                "schemaVersion": 1,
                "root": {"entryGuid": ROOT_ENTRY, "msaGuid": ROOT_MSA},
                "morphemes": [
                    enclitic_item,
                    {"entryGuid": PREFIX_ENTRY, "msaGuid": PREFIX_MSA},
                ],
            }
        }),
    )
}

fn assert_enclitic_surface(reply: &Value, label: &str) {
    assert_eq!(reply["type"], "result", "{label}: {reply}");
    let seed = &reply["seeds"][0];
    assert_eq!(seed["allomorphs"][1]["role"], "rule", "{label}: {reply}");
    let surfaces: Vec<&str> = seed["surfaces"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["surface"].as_str().unwrap())
        .collect();
    assert_eq!(surfaces, vec!["natakasa"], "{label}: {reply}");
}

#[test]
fn generate_promotes_dual_compiled_enclitic_without_authored_compounding_rules() {
    let no_compound = Arc::new(load_clitic_kin_grammar(true, false));
    assert!(
        !no_compound
            .mrules
            .iter()
            .any(|rule| matches!(rule, MorphRuleDef::Compounding(_))),
        "noDefaultCompounding suppresses all compounding rules"
    );
    let enclitic_mrid = find_enclitic_mrule(&no_compound);
    let identities = pg_grammar::trace_identity::TraceRuleIdentities::build(&no_compound);
    let enclitic_rule_id = identities
        .morph_rule(MRuleId(enclitic_mrid as u32))
        .key
        .clone();

    for (label, enclitic_item) in [
        (
            "omitted msaClass",
            json!({"entryGuid": ENCLITIC_ENTRY, "msaGuid": ENCLITIC_MSA}),
        ),
        (
            "explicit MoStemMsa",
            json!({"entryGuid": ENCLITIC_ENTRY, "msaGuid": ENCLITIC_MSA, "msaClass": "MoStemMsa"}),
        ),
        (
            "explicit ruleId",
            json!({"ruleId": enclitic_rule_id, "entryGuid": ENCLITIC_ENTRY, "msaGuid": ENCLITIC_MSA, "msaClass": "MoStemMsa"}),
        ),
    ] {
        let reply = ask_generate(&no_compound, enclitic_item);
        assert_enclitic_surface(&reply, label);
    }

    let wrong_class = ask_generate(
        &no_compound,
        json!({"entryGuid": ENCLITIC_ENTRY, "msaGuid": ENCLITIC_MSA, "msaClass": "MoInflAffMsa"}),
    );
    assert_eq!(
        (wrong_class["type"].as_str(), wrong_class["code"].as_str()),
        (Some("error"), Some("msa_not_owned_by_entry")),
        "{wrong_class}"
    );

    let as_root = pg_parse::source_identity::resolve_fw_entry_msa(
        &no_compound,
        ENCLITIC_ENTRY,
        ENCLITIC_MSA,
        FwClass::MoStemMsa,
    );
    assert!(as_root.is_ok(), "enclitic as root: {as_root:?}");

    let with_form_guid = ask_generate(
        &no_compound,
        json!({"entryGuid": ENCLITIC_ENTRY, "msaGuid": ENCLITIC_MSA, "formGuid": ENCLITIC_FORM}),
    );
    assert_eq!(with_form_guid["type"], "result", "{with_form_guid}");
    assert_eq!(
        with_form_guid["seeds"][0]["allomorphs"][1]["role"], "nonHead",
        "{with_form_guid}"
    );

    let default_compound = Arc::new(load_clitic_kin_grammar(false, false));
    assert!(
        default_compound
            .mrules
            .iter()
            .any(|rule| matches!(rule, MorphRuleDef::Compounding(c) if c.source_guid.is_none())),
        "expected synthesized default compounding rules"
    );
    assert!(
        !default_compound
            .mrules
            .iter()
            .any(|rule| matches!(rule, MorphRuleDef::Compounding(c) if c.source_guid.is_some())),
        "no authored compounding rules"
    );
    let reply_with_defaults = ask_generate(
        &default_compound,
        json!({"entryGuid": ENCLITIC_ENTRY, "msaGuid": ENCLITIC_MSA}),
    );
    assert_enclitic_surface(&reply_with_defaults, "synthesized default compounding");

    let authored_compound = Arc::new(load_clitic_kin_grammar(false, true));
    assert!(
        authored_compound
            .mrules
            .iter()
            .any(|rule| matches!(rule, MorphRuleDef::Compounding(c) if c.source_guid.is_some())),
        "expected authored compounding rule"
    );
    let non_head = ask_generate(
        &authored_compound,
        json!({"entryGuid": ENCLITIC_ENTRY, "msaGuid": ENCLITIC_MSA}),
    );
    assert_eq!(non_head["type"], "result", "{non_head}");
    assert_eq!(
        non_head["seeds"][0]["allomorphs"][1]["role"], "nonHead",
        "{non_head}"
    );
}

#[test]
fn generate_does_not_promote_ambiguous_non_clitic_or_infl_type_enclitic() {
    let mut dup = load_clitic_kin_grammar(true, false);
    let enclitic_mrid = find_enclitic_mrule(&dup);
    let mut copy = load_clitic_kin_grammar(true, false);
    let dup_def = copy.mrules.swap_remove(enclitic_mrid);
    dup.mrules.push(dup_def);
    let dup = Arc::new(dup);
    let ambig_reply = ask_generate(
        &dup,
        json!({"entryGuid": ENCLITIC_ENTRY, "msaGuid": ENCLITIC_MSA}),
    );
    assert_eq!(ambig_reply["type"], "result", "{ambig_reply}");
    assert_eq!(
        ambig_reply["seeds"][0]["allomorphs"][1]["role"], "nonHead",
        "{ambig_reply}"
    );

    let mut non_clitic = load_clitic_kin_grammar(true, false);
    let mrid = find_enclitic_mrule(&non_clitic);
    if let MorphRuleDef::AffixProcess(def) = &mut non_clitic.mrules[mrid] {
        def.is_clitic_rule = Some(false);
    } else {
        panic!("expected affix process rule");
    }
    let non_clitic = Arc::new(non_clitic);
    let non_clitic_reply = ask_generate(
        &non_clitic,
        json!({"entryGuid": ENCLITIC_ENTRY, "msaGuid": ENCLITIC_MSA}),
    );
    assert_eq!(non_clitic_reply["type"], "result", "{non_clitic_reply}");
    assert_eq!(
        non_clitic_reply["seeds"][0]["allomorphs"][1]["role"], "nonHead",
        "{non_clitic_reply}"
    );

    let mut infl_variant = load_clitic_kin_grammar(true, false);
    let enclitic_morpheme = infl_variant
        .entries
        .iter()
        .find(|entry| {
            entry.source_guid.as_deref() == Some(ENCLITIC_ENTRY)
                && infl_variant.morphemes[entry.morpheme.0 as usize]
                    .source_msa_guid
                    .as_deref()
                    == Some(ENCLITIC_MSA)
        })
        .expect("enclitic lex entry")
        .morpheme;
    infl_variant.morphemes[enclitic_morpheme.0 as usize].source_infl_type_guid =
        Some("00000000-0000-0000-0000-000000000199".into());
    let infl_variant = Arc::new(infl_variant);
    let infl_reply = ask_generate(
        &infl_variant,
        json!({"entryGuid": ENCLITIC_ENTRY, "msaGuid": ENCLITIC_MSA}),
    );
    assert_eq!(infl_reply["type"], "result", "{infl_reply}");
    assert_eq!(
        infl_reply["seeds"][0]["allomorphs"][1]["role"], "nonHead",
        "{infl_reply}"
    );
}

#[test]
fn generate_promotes_enclitic_when_authored_compounding_cannot_match_entry() {
    let mut unrelated_pos = load_clitic_kin_grammar(false, true);
    let other_pos_fs = unrelated_pos
        .entries
        .iter()
        .find(|entry| {
            entry.source_guid.as_deref() != Some(ENCLITIC_ENTRY)
                && entry.source_guid.as_deref() != Some(ROOT_ENTRY)
        })
        .expect("non-kin entry in kat snapshot")
        .syn_fs;
    let kin_syn_fs = unrelated_pos
        .entries
        .iter()
        .find(|entry| entry.source_guid.as_deref() == Some(ENCLITIC_ENTRY))
        .expect("enclitic entry")
        .syn_fs;
    assert!(
        !pg_featstruct::is_unifiable(
            unrelated_pos.fs_interner.get(other_pos_fs),
            unrelated_pos.fs_interner.get(kin_syn_fs),
        ),
        "expected unrelated POS feature struct"
    );
    for rule in &mut unrelated_pos.mrules {
        if let MorphRuleDef::Compounding(c) = rule {
            if c.source_guid.is_some() {
                c.non_head_required_syn_fs = other_pos_fs;
            }
        }
    }
    let unrelated_pos = Arc::new(unrelated_pos);
    let unrelated_reply = ask_generate(
        &unrelated_pos,
        json!({"entryGuid": ENCLITIC_ENTRY, "msaGuid": ENCLITIC_MSA}),
    );
    assert_enclitic_surface(&unrelated_reply, "unrelated-POS authored compounding");

    let mut mpr_mismatch = load_clitic_kin_grammar(false, true);
    let mut required_mpr = pg_grammar::model::MprSet::EMPTY;
    required_mpr.insert(pg_grammar::model::MprId(0));
    for rule in &mut mpr_mismatch.mrules {
        if let MorphRuleDef::Compounding(c) = rule {
            if c.source_guid.is_some() {
                c.non_head_prod_restrictions_mpr = required_mpr.clone();
            }
        }
    }
    let mpr_mismatch = Arc::new(mpr_mismatch);
    let mpr_reply = ask_generate(
        &mpr_mismatch,
        json!({"entryGuid": ENCLITIC_ENTRY, "msaGuid": ENCLITIC_MSA}),
    );
    assert_enclitic_surface(&mpr_reply, "MPR-mismatched authored compounding");

    let mut inflect_before = load_clitic_kin_grammar(false, true);
    for rule in &mut inflect_before.mrules {
        if let MorphRuleDef::Compounding(c) = rule {
            if c.source_guid.is_some() {
                c.non_head_prod_restrictions_mpr = required_mpr.clone();
                c.inflect_before_compounding = true;
            }
        }
    }
    let inflect_before = Arc::new(inflect_before);
    let inflect_reply = ask_generate(
        &inflect_before,
        json!({"entryGuid": ENCLITIC_ENTRY, "msaGuid": ENCLITIC_MSA}),
    );
    assert_eq!(inflect_reply["type"], "result", "{inflect_reply}");
    assert_eq!(
        inflect_reply["seeds"][0]["allomorphs"][1]["role"], "nonHead",
        "{inflect_reply}"
    );
}

#[test]
fn generate_rule_identities_cached_on_runtime() {
    let grammar = Arc::new(load_clitic_kin_grammar(true, false));
    let session = crate::Session::open(
        Arc::clone(&grammar),
        crate::GrammarSource {
            semantic_hash: "cd".repeat(32),
            writing_system_digest: None,
        },
        pg_parse::EngineConfig::cli().with_work_cap(DEFAULT_GENERATION_WORK_CAP),
        crate::LoadReport::default(),
    );
    let first = session.rule_identities_of(0);
    let second = session.rule_identities_of(0);
    assert!(std::ptr::eq(first, second));
    let expected = pg_grammar::trace_identity::TraceRuleIdentities::build(&grammar);
    for i in 0..grammar.mrules.len() {
        let mrid = MRuleId(i as u32);
        let key = &expected.morph_rule(mrid).key;
        assert_eq!(first.identities.morph_rule(mrid).key, *key);
        assert_eq!(first.key_to_rule.get(key), Some(&mrid));
    }
}
