use super::*;
use crate::{
    hc_analyze_word_json, hc_buf_free, hc_service_call, hc_service_free, hc_service_open, HcError,
    HcResultBuf, HC_OK,
};

const XML: &str = r#"<HermitCrabInput><Language><Name>BackendTest</Name><PartsOfSpeech><PartOfSpeech id="p"><Name>N</Name></PartOfSpeech></PartsOfSpeech><CharacterDefinitionTable id="t"><Name>T</Name><SegmentDefinitions><SegmentDefinition id="a"><Representations><Representation>a</Representation></Representations></SegmentDefinition></SegmentDefinitions></CharacterDefinitionTable><Strata><Stratum characterDefinitionTable="t"><Name>S</Name><LexicalEntries><LexicalEntry id="official-a" partOfSpeech="p"><Allomorphs><Allomorph id="aa"><PhoneticShape>a</PhoneticShape></Allomorph></Allomorphs></LexicalEntry></LexicalEntries></Stratum></Strata></Language></HermitCrabInput>"#;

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
    let mut service = std::ptr::null_mut();
    let mut error = HcError::EMPTY;
    assert_eq!(
        unsafe {
            hc_service_open(
                raw,
                std::ptr::null(),
                0,
                &mut service,
                std::ptr::null_mut(),
                &mut error,
            )
        },
        HC_OK
    );
    let send = || {
        let mut out = HcResultBuf::EMPTY;
        assert_eq!(
            unsafe { hc_service_call(service, bytes.as_ptr(), bytes.len(), &mut out) },
            HC_OK
        );
        let value: serde_json::Value =
            serde_json::from_slice(unsafe { std::slice::from_raw_parts(out.data, out.len) })
                .unwrap();
        unsafe { hc_buf_free(&mut out) };
        value
    };
    let first = send();
    assert_eq!(first["code"], "internal", "{first}");
    let second = send();
    assert_eq!(second["type"], "result", "{second}");

    let mut out = HcResultBuf::EMPTY;
    let analyze = br#"{"word":"a"}"#;
    assert_eq!(
        unsafe { hc_analyze_word_json(raw, analyze.as_ptr(), analyze.len(), &mut out) },
        HC_OK
    );
    let third: serde_json::Value =
        serde_json::from_slice(unsafe { std::slice::from_raw_parts(out.data, out.len) }).unwrap();
    assert_eq!(third["ok"], true);
    unsafe {
        hc_buf_free(&mut out);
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
    let request = br#"{"word":"palasaaaaaai"}"#;
    let mut out = HcResultBuf::EMPTY;
    assert_eq!(
        unsafe { hc_analyze_word_json(raw, request.as_ptr(), request.len(), &mut out) },
        HC_OK
    );
    let parsed: serde_json::Value =
        serde_json::from_slice(unsafe { std::slice::from_raw_parts(out.data, out.len) }).unwrap();
    unsafe { hc_buf_free(&mut out) };
    assert_eq!(parsed["ok"], true);
    assert_eq!(parsed["value"]["capped"], false);
    let analysis = parsed["value"]["structured"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| !a["suppliedRoot"].is_null())
        .unwrap();
    assert_eq!(
        analysis["suppliedRoot"]["mpr"],
        serde_json::json!({"version":1,"ids":[299]})
    );
    let generation = serde_json::to_vec(
        &serde_json::json!({"revision":parsed["value"]["revision"], "analysis":analysis}),
    )
    .unwrap();
    assert_eq!(
        unsafe {
            crate::hc_generate_words_json(raw, generation.as_ptr(), generation.len(), &mut out)
        },
        HC_OK
    );
    let generated: serde_json::Value =
        serde_json::from_slice(unsafe { std::slice::from_raw_parts(out.data, out.len) }).unwrap();
    assert_eq!(generated["ok"], true);
    assert_eq!(
        generated["value"]["words"],
        serde_json::json!(["palasaaaaaai"])
    );
    unsafe {
        hc_buf_free(&mut out);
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
    for handle in [std::ptr::null_mut(), raw] {
        for id in [0, 67_108_863, 268_435_455] {
            let request = serde_json::to_vec(&mpr_allocation::request(id)).unwrap();
            let mut out = HcResultBuf::EMPTY;
            let (code, largest) = mpr_allocation::measured(|| unsafe {
                crate::hc_generate_words_json(handle, request.as_ptr(), request.len(), &mut out)
            });
            let response: serde_json::Value =
                serde_json::from_slice(unsafe { std::slice::from_raw_parts(out.data, out.len) })
                    .unwrap();
            unsafe { hc_buf_free(&mut out) };
            assert_eq!(code, HC_OK);
            assert!(largest < 65_536, "ID {id} allocated {largest} bytes");
            assert_eq!(response["ok"], false);
            assert_eq!(
                response["error"]["code"],
                if handle.is_null() {
                    "null_handle"
                } else {
                    "revision_conflict"
                }
            );
        }
    }
    unsafe { crate::hc_grammar_free(raw) };
}

#[test]
fn host_generation_rejects_out_of_inventory_mpr_in_every_payload_before_expansion() {
    let fixture =
        pg_conformance_fixtures::require_fixture("edge-cases", "mpr-wide-inflection-classes");
    let xml = fixture.load_grammar_xml();
    let handle = GrammarHandle::new(&xml).unwrap();
    assert_eq!(handle.grammar().mpr_features.len(), 303);
    let revision =
        serde_json::to_value(handle.session.lexicon().unwrap().snapshot().revision()).unwrap();
    let raw = Box::into_raw(handle).cast();
    for id in [303, 67_108_863, 268_435_455, u32::MAX] {
        for location in 0..3 {
            let mut request = mpr_allocation::request_at(id, location);
            request["revision"] = revision.clone();
            let request = serde_json::to_vec(&request).unwrap();
            let mut out = HcResultBuf::EMPTY;
            let (code, largest) = mpr_allocation::measured(|| unsafe {
                crate::hc_generate_words_json(raw, request.as_ptr(), request.len(), &mut out)
            });
            let response: serde_json::Value =
                serde_json::from_slice(unsafe { std::slice::from_raw_parts(out.data, out.len) })
                    .unwrap();
            unsafe { hc_buf_free(&mut out) };
            assert_eq!(code, HC_OK);
            assert!(
                largest < 65_536,
                "ID {id} at {location} allocated {largest} bytes"
            );
            assert_eq!(response["ok"], false);
            assert_eq!(response["error"]["code"], "invalid_mpr_id", "{response}");
        }
    }
    unsafe { crate::hc_grammar_free(raw) };
}
