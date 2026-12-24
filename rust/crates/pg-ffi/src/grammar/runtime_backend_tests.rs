use super::*;
use crate::{
    hc_buf_free, hc_service_call, hc_service_free, hc_service_open, HcError, HcResultBuf,
    HcServiceHandle, HC_OK,
};
use serde_json::{json, Value};

const XML: &str = r#"<HermitCrabInput><Language><Name>BackendTest</Name><PartsOfSpeech><PartOfSpeech id="p"><Name>N</Name></PartOfSpeech></PartsOfSpeech><CharacterDefinitionTable id="t"><Name>T</Name><SegmentDefinitions><SegmentDefinition id="a"><Representations><Representation>a</Representation></Representations></SegmentDefinition></SegmentDefinitions></CharacterDefinitionTable><Strata><Stratum characterDefinitionTable="t"><Name>S</Name><LexicalEntries><LexicalEntry id="official-a" partOfSpeech="p"><Allomorphs><Allomorph id="aa"><PhoneticShape>a</PhoneticShape></Allomorph></Allomorphs></LexicalEntry></LexicalEntries></Stratum></Strata></Language></HermitCrabInput>"#;

fn open(grammar: HcGrammarHandle) -> HcServiceHandle {
    let mut service = std::ptr::null_mut();
    let mut error = HcError::EMPTY;
    assert_eq!(
        unsafe {
            hc_service_open(
                grammar,
                std::ptr::null(),
                0,
                &mut service,
                std::ptr::null_mut(),
                &mut error,
            )
        },
        HC_OK
    );
    service
}

fn call(service: HcServiceHandle, request: &[u8]) -> Value {
    let mut out = HcResultBuf::EMPTY;
    assert_eq!(
        unsafe { hc_service_call(service, request.as_ptr(), request.len(), &mut out) },
        HC_OK
    );
    let value =
        serde_json::from_slice(unsafe { std::slice::from_raw_parts(out.data, out.len) }).unwrap();
    unsafe { hc_buf_free(&mut out) };
    value
}

/// A `generate` request from a structured analysis, `{"revision", "analysis"}`.
fn generate(analysis: &Value) -> Vec<u8> {
    serde_json::to_vec(&json!({"id":"generate","op":"generate","analysis":analysis})).unwrap()
}

#[test]
fn mutation_panic_is_structured_and_same_handle_remains_mutable_and_analyzable() {
    let handle = GrammarHandle::new(XML).unwrap();
    let lexicon = handle.session.lexicon().unwrap();
    let class = lexicon.catalog().signatures()[0].clone();
    let request = serde_json::json!({"id":"1","op":"lexicon","document":{"schemaVersion":2,
        "grammarName":"BackendTest","sourceGrammarFingerprint":"sha256_any","glossLanguage":null,
        "signatures":[class],"entries":[{"id":"pgl_BwcHBwcHBwcHBwcHBwcHBw","stem":"a","gloss":"",
        "signatures":[class.id],"dateCreated":"2026-01-01 00:00:00.000",
        "dateModified":"2026-01-01 00:00:00.000","authority":"supplied","state":"active"}]}});
    let bytes = serde_json::to_vec(&request).unwrap();
    lexicon.force_next_mutation_panic_for_test();
    let raw = Box::into_raw(handle).cast();
    let service = open(raw);
    let first = call(service, &bytes);
    assert_eq!(first["code"], "internal", "{first}");
    let second = call(service, &bytes);
    assert_eq!(second["type"], "result", "{second}");

    let third = call(
        service,
        br#"{"id":"2","op":"parse","word":"a","verdict":true}"#,
    );
    assert_eq!(third["verdict"]["status"], "accepted", "{third}");
    unsafe {
        hc_service_free(service);
        crate::hc_grammar_free(raw)
    };
}

#[test]
fn wide_mpr_native_json_round_trips_supplied_generation() {
    let fixture =
        pg_conformance_fixtures::require_fixture("edge-cases", "mpr-wide-inflection-classes");
    let xml = fixture.load_grammar_xml();
    let handle = GrammarHandle::new(&xml).unwrap();
    let signature = handle
        .session
        .lexicon()
        .unwrap()
        .catalog()
        .signatures()
        .iter()
        .find(|s| s.mpr.iter().any(|m| m.id == "ic299"))
        .unwrap()
        .id
        .clone();
    handle
        .session
        .lexicon()
        .unwrap()
        .add(pg_lexicon::AddRequest {
            stem: "pala".into(),
            gloss: String::new(),
            signatures: vec![signature],
            expected_revision: None,
        })
        .unwrap();
    let raw = Box::into_raw(handle).cast();
    let service = open(raw);
    let parsed = call(
        service,
        br#"{"id":"1","op":"parse","word":"palasaaaaaai","verdict":true}"#,
    );
    let verdict = &parsed["verdict"];
    assert_eq!(verdict["capped"], false, "{parsed}");
    let analysis = verdict["structured"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| !a["suppliedRoot"].is_null())
        .unwrap();
    assert_eq!(
        analysis["suppliedRoot"]["mpr"],
        json!({"version":1,"ids":[299]})
    );
    let generated = call(
        service,
        &generate(&json!({"revision":verdict["revision"], "analysis":analysis})),
    );
    assert_eq!(generated["words"], json!(["palasaaaaaai"]), "{generated}");
    unsafe {
        hc_service_free(service);
        crate::hc_grammar_free(raw);
    }
}
#[path = "../../../../test-support/mpr_allocation.rs"]
mod mpr_allocation;

#[test]
fn untrusted_mpr_ids_do_not_expand_before_host_validation() {
    let fixture =
        pg_conformance_fixtures::require_fixture("edge-cases", "mpr-wide-inflection-classes");
    let xml = fixture.load_grammar_xml();
    let raw = Box::into_raw(GrammarHandle::new(&xml).unwrap()).cast();
    let service = open(raw);
    for id in [0, 67_108_863, 268_435_455] {
        let request = generate(&mpr_allocation::request(id));
        let (response, largest) = mpr_allocation::measured(|| call(service, &request));
        assert!(largest < 65_536, "ID {id} allocated {largest} bytes");
        assert_eq!(response["code"], "revision_conflict", "{response}");
    }
    unsafe {
        hc_service_free(service);
        crate::hc_grammar_free(raw);
    }
}

#[test]
fn host_generation_rejects_out_of_inventory_mpr_in_every_payload_before_expansion() {
    let fixture =
        pg_conformance_fixtures::require_fixture("edge-cases", "mpr-wide-inflection-classes");
    let xml = fixture.load_grammar_xml();
    let handle = GrammarHandle::new(&xml).unwrap();
    assert_eq!(handle.session.grammar_arc().mpr_features.len(), 303);
    let revision =
        serde_json::to_value(handle.session.lexicon().unwrap().snapshot().revision()).unwrap();
    let raw = Box::into_raw(handle).cast();
    let service = open(raw);
    for id in [303, 67_108_863, 268_435_455, u32::MAX] {
        for location in 0..3 {
            let mut request = mpr_allocation::request_at(id, location);
            request["revision"] = revision.clone();
            let request = generate(&request);
            let (response, largest) = mpr_allocation::measured(|| call(service, &request));
            assert!(
                largest < 65_536,
                "ID {id} at {location} allocated {largest} bytes"
            );
            assert_eq!(response["code"], "bad_request", "{response}");
            assert_eq!(response["reason"], "invalid_mpr_id", "{response}");
        }
    }
    unsafe {
        hc_service_free(service);
        crate::hc_grammar_free(raw);
    }
}
