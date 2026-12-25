//! Supplied roots (`pgl_...`) in `generate { request }` and `parse`: bare, inflected, derived, traced, multi-signature, error reasons, and lexicon replacement.

use std::sync::Arc;

use pg_grammar::model::{AllomorphOwner, Grammar, MorphRuleDef, MorphemeOwner};
use pg_lexicon::{AddRequest, LexiconDocument};
use pg_parse::EngineConfig;
use pg_service::{CallCtx, CancelToken, GrammarSource, LoadReport, Request, Session};
use serde_json::{json, Value};

const TOY_XML: &str = include_str!("../../../tools/fixtures/supplied-lexicon-host-smoke.xml");
const PLURAL_ENTRY: &str = "22222222-2222-4222-8222-222222222221";
const PLURAL_MSA: &str = "22222222-2222-4222-8222-222222222222";
const PLURAL_FORM: &str = "33333333-3333-4333-8333-333333333333";
const DERIV_ENTRY: &str = "66666666-6666-4666-8666-666666666661";
const DERIV_MSA: &str = "66666666-6666-4666-8666-666666666662";
const DERIV_FORM: &str = "66666666-6666-4666-8666-666666666663";
const ROOT_MSA: &str = "44444444-4444-4444-8444-444444444444";
const ROOT_FORM: &str = "55555555-5555-4555-8555-555555555555";

const DERIV_RULE_XML: &str = r#"
          <MorphologicalRule id="mrDeriv" requiredPartsOfSpeech="posN" outputPartOfSpeech="posN">
            <Name>diminutive</Name>
            <MorphemeId>DIM</MorphemeId>
            <Gloss>dim</Gloss>
            <MorphologicalSubrules>
              <MorphologicalSubrule id="subDeriv">
                <MorphologicalInput>
                  <PhoneticSequence id="dstem">
                    <OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAll" /></OptionalSegmentSequence>
                  </PhoneticSequence>
                </MorphologicalInput>
                <MorphologicalOutput>
                  <CopyFromInput index="dstem" />
                  <InsertSegments><PhoneticShape>+ka</PhoneticShape></InsertSegments>
                </MorphologicalOutput>
              </MorphologicalSubrule>
            </MorphologicalSubrules>
          </MorphologicalRule>
"#;

/// Toy grammar with an inflectional plural rule (`+si` for C1, `+ta` for C2) and a derivational rule (`+ka`).
fn grammar() -> Arc<Grammar> {
    let xml = TOY_XML
        .replace(
            "morphologicalRules=\"mrPl\"",
            "morphologicalRules=\"mrPl mrDeriv\"",
        )
        .replace(
            "</MorphologicalRuleDefinitions>",
            &format!("{DERIV_RULE_XML}</MorphologicalRuleDefinitions>"),
        );
    let mut grammar = pg_grammar::load(&xml).expect("fixture loads");
    for morpheme in &mut grammar.morphemes {
        morpheme.source_msa_guid = Some(ROOT_MSA.into());
    }
    for rule in &grammar.mrules {
        if let MorphRuleDef::AffixProcess(def) = rule {
            let info = &mut grammar.morphemes[def.morpheme.0 as usize];
            match info.morph_id.as_deref() {
                Some("PL") => {
                    info.source_msa_guid = Some(PLURAL_MSA.into());
                    info.source_msa_class = Some(pg_snapshot::FwClass::MoInflAffMsa);
                    info.owner = Some(MorphemeOwner {
                        entry_guid: PLURAL_ENTRY.into(),
                        keys_by_infl_type: false,
                    });
                }
                Some("DIM") => {
                    info.source_msa_guid = Some(DERIV_MSA.into());
                    info.source_msa_class = Some(pg_snapshot::FwClass::MoDerivAffMsa);
                    info.owner = Some(MorphemeOwner {
                        entry_guid: DERIV_ENTRY.into(),
                        keys_by_infl_type: false,
                    });
                }
                _ => {}
            }
        }
    }
    for (allomorph, owner) in grammar.allomorph_owners.iter().enumerate() {
        let form = match owner {
            AllomorphOwner::Root(..) => ROOT_FORM,
            AllomorphOwner::Affix(rule_id, _) => match &grammar.mrules[rule_id.0 as usize] {
                MorphRuleDef::AffixProcess(def)
                    if grammar.morphemes[def.morpheme.0 as usize]
                        .morph_id
                        .as_deref()
                        == Some("DIM") =>
                {
                    DERIV_FORM
                }
                _ => PLURAL_FORM,
            },
        };
        grammar.allomorph_sources[allomorph].form_guids = vec![Some(form.into())];
    }
    Arc::new(grammar)
}

fn open() -> Session {
    Session::open(
        grammar(),
        GrammarSource {
            semantic_hash: "cd".repeat(32),
            writing_system_digest: None,
        },
        EngineConfig::cli(),
        LoadReport::default(),
    )
}

fn ask(session: &Session, op: &str, mut fields: Value) -> Value {
    fields["id"] = json!("g5");
    fields["op"] = json!(op);
    let response = match Request::from_value(fields) {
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

fn document_with(stems: &[(&str, &[&str])]) -> LexiconDocument {
    let scratch = open();
    let lexicon = scratch.lexicon().unwrap();
    for &(stem, mpr_tags) in stems {
        let sigs = mpr_tags
            .iter()
            .map(|tag| {
                lexicon
                    .catalog()
                    .signatures()
                    .iter()
                    .find(|s| s.canonical_encoding.contains(tag))
                    .unwrap_or_else(|| panic!("class containing {tag}"))
                    .id
                    .clone()
            })
            .collect();
        lexicon
            .add(AddRequest {
                stem: stem.into(),
                gloss: String::new(),
                signatures: sigs,
                expected_revision: None,
            })
            .unwrap();
    }
    lexicon.export_document()
}

fn surfaces_of(answer: &Value) -> Vec<String> {
    let mut out = Vec::new();
    for seed in answer["seeds"].as_array().expect("seeds") {
        for s in seed["surfaces"].as_array().expect("surfaces") {
            out.push(s["surface"].as_str().expect("surface").to_string());
        }
    }
    out.sort();
    out
}

#[test]
fn supplied_root_generates_bare_inflected_derived_and_traced() {
    let session = open();
    let doc = document_with(&[("lumi", &["mprC1"])]);
    let id = doc.entries[0].id.as_str().to_string();
    assert_eq!(
        ask(&session, "lexicon", json!({"document": doc}))["type"],
        "result"
    );

    // Bare root (explicit, omitted, and null msaClass).
    let bare = ask(
        &session,
        "generate",
        json!({"request": {"schemaVersion": 1, "root": {"entryGuid": id, "msaClass": "MoStemMsa"}, "morphemes": []}}),
    );
    assert_eq!(bare["type"], "result", "{bare}");
    assert_eq!(surfaces_of(&bare), vec!["lumi"]);
    assert_eq!(bare["seeds"][0]["seedKey"], "r0/p0");
    assert_eq!(
        bare["seeds"][0]["allomorphs"][0],
        json!({
            "role": "root",
            "entryGuid": id,
            "msaGuid": null,
            "allomorphId": null,
            "formGuid": null,
            "shape": "lumi",
            "ruleName": null,
        })
    );
    let omitted = ask(
        &session,
        "generate",
        json!({"request": {"schemaVersion": 1, "root": {"entryGuid": id}, "morphemes": []}}),
    );
    let nulled = ask(
        &session,
        "generate",
        json!({"request": {"schemaVersion": 1, "root": {"entryGuid": id, "msaClass": null}, "morphemes": []}}),
    );
    assert_eq!(omitted, bare);
    assert_eq!(nulled, bare);

    // Inflected with plural affix and trace: true.
    let inflected = ask(
        &session,
        "generate",
        json!({
            "request": {
                "schemaVersion": 1,
                "root": {"entryGuid": id},
                "morphemes": [{"entryGuid": PLURAL_ENTRY, "msaGuid": PLURAL_MSA, "msaClass": "MoInflAffMsa"}],
            },
            "trace": true,
        }),
    );
    assert_eq!(inflected["type"], "result", "{inflected}");
    assert_eq!(surfaces_of(&inflected), vec!["lumisi"]);
    assert_eq!(
        inflected["seeds"][0]["surfaces"][0]["steps"]
            .as_array()
            .expect("steps")
            .len(),
        1,
        "{inflected}"
    );
    let spans = inflected["seeds"][0]["surfaces"][0]["morphSpans"]
        .as_array()
        .expect("morphSpans");
    assert_eq!(spans.len(), 1, "{inflected}");
    assert_eq!(spans[0]["segmentCount"], 6, "{inflected}");
    let span_morphemes = spans[0]["morphemes"].as_array().expect("morphemes");
    assert_eq!(span_morphemes.len(), 2, "{inflected}");
    assert_eq!(span_morphemes[0]["spans"][0]["segments"], json!([0, 4]));
    assert_eq!(span_morphemes[1]["spans"][0]["segments"], json!([4, 6]));

    // Derived with diminutive affix.
    let derived = ask(
        &session,
        "generate",
        json!({
            "request": {
                "schemaVersion": 1,
                "root": {"entryGuid": id},
                "morphemes": [{"entryGuid": DERIV_ENTRY, "msaGuid": DERIV_MSA, "msaClass": "MoDerivAffMsa"}],
            }
        }),
    );
    assert_eq!(derived["type"], "result", "{derived}");
    assert_eq!(surfaces_of(&derived), vec!["lumika"]);
}

#[test]
fn supplied_root_with_multiple_signatures_prefixes_seed_keys() {
    let session = open();
    let doc = document_with(&[("lumi", &["mprC1", "mprC2"])]);
    let id = doc.entries[0].id.as_str().to_string();
    assert_eq!(
        ask(&session, "lexicon", json!({"document": doc}))["type"],
        "result"
    );

    let answer = ask(
        &session,
        "generate",
        json!({
            "request": {
                "schemaVersion": 1,
                "root": {"entryGuid": id},
                "morphemes": [{"entryGuid": PLURAL_ENTRY, "msaGuid": PLURAL_MSA, "msaClass": "MoInflAffMsa"}],
            }
        }),
    );
    assert_eq!(answer["type"], "result", "{answer}");
    assert_eq!(surfaces_of(&answer), vec!["lumisi", "lumita"]);
    let keys: Vec<&str> = answer["seeds"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["seedKey"].as_str().unwrap())
        .collect();
    assert_eq!(keys, vec!["s0/r0/p0", "s1/r0/p0"]);
}

#[test]
fn supplied_root_errors_are_typed_and_replacement_drops_old_id() {
    let session = open();
    let doc_a = document_with(&[("lumi", &["mprC1"])]);
    let id_a = doc_a.entries[0].id.as_str().to_string();

    // No lexicon loaded yet.
    let before = ask(
        &session,
        "generate",
        json!({"request": {"schemaVersion": 1, "root": {"entryGuid": id_a}, "morphemes": []}}),
    );
    assert_eq!(before["code"], "bad_request", "{before}");
    assert_eq!(before["reason"], "unknown_supplied_root", "{before}");
    assert!(before["message"].as_str().unwrap().contains(&id_a));

    // Load A, then verify field/id/position errors.
    assert_eq!(
        ask(&session, "lexicon", json!({"document": doc_a}))["type"],
        "result"
    );

    let malformed = ask(
        &session,
        "generate",
        json!({"request": {"schemaVersion": 1, "root": {"entryGuid": "pgl_notvalid"}, "morphemes": []}}),
    );
    assert_eq!(malformed["code"], "bad_request", "{malformed}");
    assert_eq!(malformed["reason"], "invalid_supplied_id", "{malformed}");

    let with_msa = ask(
        &session,
        "generate",
        json!({"request": {"schemaVersion": 1, "root": {"entryGuid": id_a, "msaGuid": ROOT_MSA}, "morphemes": []}}),
    );
    assert_eq!(with_msa["code"], "bad_request", "{with_msa}");
    assert_eq!(with_msa["reason"], "supplied_root_field", "{with_msa}");

    let with_form = ask(
        &session,
        "generate",
        json!({"request": {"schemaVersion": 1, "root": {"entryGuid": id_a, "formGuid": ROOT_FORM}, "morphemes": []}}),
    );
    assert_eq!(with_form["code"], "bad_request", "{with_form}");
    assert_eq!(with_form["reason"], "supplied_root_field", "{with_form}");

    for field in ["msaGuid", "formGuid"] {
        let with_null = ask(
            &session,
            "generate",
            json!({"request": {"schemaVersion": 1, "root": {"entryGuid": id_a, field: null}, "morphemes": []}}),
        );
        assert_eq!(with_null["code"], "bad_request", "{field}: {with_null}");
        assert_eq!(
            with_null["reason"], "supplied_root_field",
            "{field}: {with_null}"
        );
    }

    let wrong_class = ask(
        &session,
        "generate",
        json!({"request": {"schemaVersion": 1, "root": {"entryGuid": id_a, "msaClass": "MoInflAffMsa"}, "morphemes": []}}),
    );
    assert_eq!(wrong_class["code"], "bad_request", "{wrong_class}");
    assert_eq!(
        wrong_class["reason"], "supplied_root_field",
        "{wrong_class}"
    );

    let as_morpheme = ask(
        &session,
        "generate",
        json!({"request": {"schemaVersion": 1, "root": {"entryGuid": id_a}, "morphemes": [{"entryGuid": id_a}]}}),
    );
    assert_eq!(as_morpheme["code"], "bad_request", "{as_morpheme}");
    assert_eq!(
        as_morpheme["reason"], "supplied_root_unavailable",
        "{as_morpheme}"
    );

    // Replace lexicon with B: A stops generating, B succeeds.
    let doc_b = document_with(&[("tula", &["mprC1"])]);
    let id_b = doc_b.entries[0].id.as_str().to_string();
    assert_eq!(
        ask(&session, "lexicon", json!({"document": doc_b}))["type"],
        "result"
    );

    let old = ask(
        &session,
        "generate",
        json!({"request": {"schemaVersion": 1, "root": {"entryGuid": id_a}, "morphemes": []}}),
    );
    assert_eq!(old["code"], "bad_request", "{old}");
    assert_eq!(old["reason"], "unknown_supplied_root", "{old}");
    assert!(old["message"].as_str().unwrap().contains(&id_a));

    let fresh = ask(
        &session,
        "generate",
        json!({"request": {"schemaVersion": 1, "root": {"entryGuid": id_b}, "morphemes": []}}),
    );
    assert_eq!(fresh["type"], "result", "{fresh}");
    assert_eq!(surfaces_of(&fresh), vec!["tula"]);
}
