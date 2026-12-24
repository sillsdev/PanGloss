use pangloss_ffi::*;
use serde_json::{json, Value};
use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, Ordering};

const XML: &str = r#"<HermitCrabInput><Language><Name>FfiJson</Name><PartsOfSpeech><PartOfSpeech id="posN"><Name>Noun</Name></PartOfSpeech></PartsOfSpeech><CharacterDefinitionTable id="t"><Name>T</Name><SegmentDefinitions><SegmentDefinition id="a"><Representations><Representation>a</Representation></Representations></SegmentDefinition><SegmentDefinition id="b"><Representations><Representation>b</Representation></Representations></SegmentDefinition></SegmentDefinitions></CharacterDefinitionTable><Strata><Stratum characterDefinitionTable="t"><Name>S</Name><LexicalEntries><LexicalEntry id="official-a" partOfSpeech="posN"><Allomorphs><Allomorph id="aa"><PhoneticShape>a</PhoneticShape></Allomorph></Allomorphs></LexicalEntry></LexicalEntries></Stratum></Strata></Language></HermitCrabInput>"#;

fn load() -> *mut c_void {
    let mut handle = std::ptr::null_mut();
    let mut error = HcError::EMPTY;
    assert_eq!(
        unsafe { hc_grammar_load(XML.as_ptr(), XML.len(), &mut handle, &mut error) },
        HC_OK
    );
    handle
}

unsafe fn call(
    f: unsafe extern "C" fn(HcGrammarHandle, *const u8, usize, *mut HcResultBuf) -> i32,
    handle: HcGrammarHandle,
    request: &Value,
) -> Value {
    let bytes = serde_json::to_vec(request).unwrap();
    let mut out = HcResultBuf::EMPTY;
    assert_eq!(
        unsafe { f(handle, bytes.as_ptr(), bytes.len(), &mut out) },
        HC_OK
    );
    assert!(!out.data.is_null());
    let value =
        serde_json::from_slice(unsafe { std::slice::from_raw_parts(out.data, out.len) }).unwrap();
    unsafe { hc_buf_free(&mut out) };
    assert!(out.data.is_null());
    value
}

/// One request through a service opened on `handle`: the one way a host adds a user's words.
fn send(handle: HcGrammarHandle, request: &Value) -> Value {
    let mut service = std::ptr::null_mut();
    let mut error = HcError::EMPTY;
    assert_eq!(
        unsafe {
            hc_service_open(
                handle,
                std::ptr::null(),
                0,
                &mut service,
                std::ptr::null_mut(),
                &mut error,
            )
        },
        HC_OK
    );
    let bytes = serde_json::to_vec(request).unwrap();
    let mut out = HcResultBuf::EMPTY;
    assert_eq!(
        unsafe { hc_service_call(service, bytes.as_ptr(), bytes.len(), &mut out) },
        HC_OK
    );
    let value: Value =
        serde_json::from_slice(unsafe { std::slice::from_raw_parts(out.data, out.len) }).unwrap();
    unsafe {
        hc_buf_free(&mut out);
        hc_service_free(service);
    }
    assert_eq!(value["type"], "result", "{value}");
    value
}

/// The word verdict of `word`, through the service.
fn verdict(handle: HcGrammarHandle, word: &str) -> Value {
    // The session refuses an id that is already running, on whichever service it came from.
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let id = format!("parse-{}", NEXT.fetch_add(1, Ordering::Relaxed));
    send(
        handle,
        &json!({"id":id,"op":"parse","word":word,"verdict":true}),
    )["verdict"]
        .clone()
}

/// The grammar's first class as `inventory` lists it, in the shape a LexiconDocument holds.
fn first_class(handle: HcGrammarHandle) -> Value {
    let answer = send(handle, &json!({"id":"classes","op":"inventory"}));
    let mut class = answer["stemClasses"][0].clone();
    let members = class.as_object_mut().unwrap();
    members.remove("info");
    members.remove("properNoun");
    class
}

/// Sends a lexicon of one stem, or of none, for the grammar named `grammar`.
fn send_lexicon(
    handle: HcGrammarHandle,
    grammar: &str,
    gloss_language: Value,
    entry: Option<(&str, &str)>,
) {
    let class = first_class(handle);
    let entries: Vec<Value> = entry
        .into_iter()
        .map(|(stem, gloss)| {
            json!({"id":"pgl_BwcHBwcHBwcHBwcHBwcHBw","stem":stem,"gloss":gloss,"signatures":[class["id"]],
                "dateCreated":"2026-01-01 00:00:00.000","dateModified":"2026-01-01 00:00:00.000",
                "authority":"supplied","state":"active"})
        })
        .collect();
    let signatures: Vec<&Value> = entries.iter().map(|_| &class).collect();
    send(
        handle,
        &json!({"id":"lexicon","op":"lexicon","document":{"schemaVersion":2,"grammarName":grammar,
            "sourceGrammarFingerprint":"sha256_any","glossLanguage":gloss_language,
            "signatures":signatures,"entries":entries}}),
    );
}

#[test]
fn abi_version_is_8_and_the_json_api_exposes_structured_errors() {
    assert_eq!(hc_abi_version(), 8);
    let handle = load();

    let mut out = HcResultBuf::EMPTY;
    assert_eq!(
        unsafe { hc_classification_matrix_json(handle, b"{".as_ptr(), 1, &mut out) },
        HC_OK
    );
    let value: Value =
        serde_json::from_slice(unsafe { std::slice::from_raw_parts(out.data, out.len) }).unwrap();
    assert_eq!(value["ok"], false);
    assert_eq!(value["error"]["code"], "invalid_json");
    unsafe {
        hc_buf_free(&mut out);
        hc_grammar_free(handle)
    };
}

#[test]
fn invalid_utf8_is_an_enveloped_error_but_null_nonempty_input_is_transport_failure() {
    let handle = load();
    let invalid = [0xff];
    let mut out = HcResultBuf::EMPTY;
    assert_eq!(
        unsafe { hc_classification_matrix_json(handle, invalid.as_ptr(), 1, &mut out) },
        HC_OK
    );
    let value: Value =
        serde_json::from_slice(unsafe { std::slice::from_raw_parts(out.data, out.len) }).unwrap();
    assert_eq!(value["error"]["code"], "invalid_utf8");
    unsafe { hc_buf_free(&mut out) };
    assert_eq!(
        unsafe { hc_classification_matrix_json(handle, std::ptr::null(), 1, &mut out) },
        HC_ERR_NULL_ARG
    );
    assert!(out.data.is_null());
    unsafe { hc_grammar_free(handle) };
}

#[test]
fn an_added_stem_sent_to_the_service_is_analyzed_with_its_provenance() {
    let handle = load();
    send_lexicon(handle, "FfiJson", json!("en"), Some(("b", "bee")));
    let analysis = verdict(handle, "b");
    let provenance = &analysis["structured"][0]["provenance"];
    assert_eq!(provenance["kind"], "supplied", "{analysis}");
    assert_eq!(provenance["entryId"], "pgl_BwcHBwcHBwcHBwcHBwcHBw");
    let invalid = verdict(handle, "z");
    assert_eq!(invalid["status"], "incomplete", "{invalid}");
    assert_eq!(invalid["invalidShape"], true, "{invalid}");
    assert!(invalid.get("invalidShapePosition").is_none(), "{invalid}");
    send_lexicon(handle, "FfiJson", Value::Null, None);
    let removed = verdict(handle, "b");
    assert_eq!(removed["structured"], json!([]), "{removed}");
    unsafe { hc_grammar_free(handle) };
}

#[test]
fn classification_and_guide_handles_have_explicit_lifetimes() {
    let handle = load();
    let matrix = unsafe { call(hc_classification_matrix_json, handle, &json!({"stem":"b"})) };
    let bytes = serde_json::to_vec(&matrix["value"]).unwrap();
    let mut guide = std::ptr::null_mut();
    let mut out = HcResultBuf::EMPTY;
    assert_eq!(
        unsafe {
            hc_classification_guide_new_json(bytes.as_ptr(), bytes.len(), &mut guide, &mut out)
        },
        HC_OK
    );
    assert!(!guide.is_null());
    unsafe { hc_buf_free(&mut out) };
    let remaining =
        unsafe { call_guide(hc_classification_guide_remaining_json, guide, &json!({})) };
    assert!(remaining["value"].is_array());
    assert!(
        unsafe { call_guide(hc_classification_guide_next_json, guide, &json!({})) }["ok"]
            .as_bool()
            .unwrap()
    );
    assert!(
        unsafe { call_guide(hc_classification_guide_useful_json, guide, &json!({})) }["value"]
            .is_array()
    );
    assert!(
        unsafe { call_guide(hc_classification_guide_selection_json, guide, &json!({})) }["value"]
            .is_object()
    );
    assert_eq!(
        unsafe {
            call_guide(
                hc_classification_guide_answer_json,
                guide,
                &json!({"formId":"missing","judgment":"yes"}),
            )
        }["error"]["code"],
        "unknown_form"
    );
    assert_eq!(
        unsafe { call_guide(hc_classification_guide_undo_json, guide, &json!({})) }["value"],
        false
    );
    unsafe {
        hc_classification_guide_free(guide);
        hc_grammar_free(handle)
    };
}

#[test]
fn json_reads_and_mutations_can_share_a_live_handle() {
    let handle = load() as usize;
    let mut threads = Vec::new();
    for _ in 0..8 {
        threads.push(std::thread::spawn(move || {
            let h = handle as HcGrammarHandle;
            for _ in 0..20 {
                assert_eq!(verdict(h, "a")["status"], "accepted");
            }
        }));
    }
    for thread in threads {
        thread.join().unwrap();
    }
    unsafe { hc_grammar_free(handle as HcGrammarHandle) };
}

#[test]
fn shared_binding_fixture_normalizes_native_json_contract() {
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../tools/fixtures/supplied-lexicon-binding.json"
    ))
    .unwrap();
    let handle = load_handle_from_xml(fixture["grammarXml"].as_str().unwrap());
    let class = first_class(handle);
    let signature = class["id"].as_str().unwrap();
    send_lexicon(
        handle,
        "BindingFixture",
        json!("en"),
        Some(("b", "letter bee")),
    );
    let matrix = unsafe { call(hc_classification_matrix_json, handle, &json!({"stem":"b"})) };
    let mut guide_matrix = matrix["value"].clone();
    guide_matrix["forms"] = json!([{"id":"form-1","surface":"bs","predictions":[{"signatureId":signature,"derivations":[[{"id":"rule-pl","label":"plural"}]]}]}]);
    let matrix_bytes = serde_json::to_vec(&guide_matrix).unwrap();
    let mut guide = std::ptr::null_mut();
    let mut guide_out = HcResultBuf::EMPTY;
    assert_eq!(
        unsafe {
            hc_classification_guide_new_json(
                matrix_bytes.as_ptr(),
                matrix_bytes.len(),
                &mut guide,
                &mut guide_out,
            )
        },
        HC_OK
    );
    unsafe { hc_buf_free(&mut guide_out) };
    let guide_remaining =
        unsafe { call_guide(hc_classification_guide_remaining_json, guide, &json!({})) };
    let guide_next = unsafe { call_guide(hc_classification_guide_next_json, guide, &json!({})) };
    let guide_useful =
        unsafe { call_guide(hc_classification_guide_useful_json, guide, &json!({})) };
    let guide_selection =
        unsafe { call_guide(hc_classification_guide_selection_json, guide, &json!({})) };
    let guide_answer = unsafe {
        call_guide(
            hc_classification_guide_answer_json,
            guide,
            &json!({"formId":"form-1","judgment":"yes"}),
        )
    };
    let guide_after_answer =
        unsafe { call_guide(hc_classification_guide_remaining_json, guide, &json!({})) };
    let guide_undo = unsafe { call_guide(hc_classification_guide_undo_json, guide, &json!({})) };
    let guide_error = unsafe {
        call_guide(
            hc_classification_guide_answer_json,
            guide,
            &json!({"formId":"missing","judgment":"yes"}),
        )
    };
    unsafe { hc_classification_guide_free(guide) };
    let supplied_analysis = verdict(handle, "b");
    let grammar_analysis = verdict(handle, "a");
    let case_handle = load_handle_from_xml(fixture["grammarXml"].as_str().unwrap());
    send_lexicon(case_handle, "BindingFixture", Value::Null, Some(("B", "")));
    let case_analysis = verdict(case_handle, "B");
    let transcript = json!({
        "classificationMatrix": matrix["value"],
        "guide": {"remaining":guide_remaining["value"],"next":guide_next["value"],"useful":guide_useful["value"],"selection":guide_selection["value"],"answer":guide_answer["value"],"afterAnswer":guide_after_answer["value"],"undo":guide_undo["value"],"invalidAnswer":guide_error["error"]},
        "analysis":{"supplied":supplied_analysis,"grammar":grammar_analysis},
        "authoredCase":{"analysis":case_analysis}
    });
    let normalized = normalize_binding(transcript, signature);
    let expected =
        expand_fixture_refs(fixture["expectedTranscript"].clone(), &fixture["fragments"]);
    assert_eq!(normalized, expected);
    unsafe {
        hc_grammar_free(case_handle);
        hc_grammar_free(handle);
    };
}

fn normalize_binding(value: Value, signature: &str) -> Value {
    fn walk(value: Value, signature: &str, key: Option<&str>) -> Value {
        match value {
            Value::String(text) if text == signature => json!("$signature"),
            Value::String(text) if text.starts_with("pgl_") => json!("$entry"),
            Value::String(_) if matches!(key, Some("dateCreated" | "dateModified")) => {
                json!("$date")
            }
            Value::String(_)
                if matches!(key, Some("grammarFingerprint" | "sourceGrammarFingerprint")) =>
            {
                json!("$grammarFingerprint")
            }
            Value::String(_) if matches!(key, Some("buildFingerprint")) => {
                json!("$buildFingerprint")
            }
            Value::Array(items) => Value::Array(
                items
                    .into_iter()
                    .map(|v| walk(v, signature, None))
                    .collect(),
            ),
            Value::Object(items) => Value::Object(
                items
                    .into_iter()
                    .map(|(k, v)| {
                        let normalized_key = if k == signature {
                            "$signature".into()
                        } else {
                            k
                        };
                        let normalized_value = walk(v, signature, Some(&normalized_key));
                        (normalized_key, normalized_value)
                    })
                    .collect(),
            ),
            other => other,
        }
    }
    walk(value, signature, None)
}

fn expand_fixture_refs(value: Value, fragments: &Value) -> Value {
    match value {
        Value::Object(ref map) if map.len() == 1 && map.contains_key("$ref") => {
            let name = map["$ref"].as_str().unwrap();
            expand_fixture_refs(fragments[name].clone(), fragments)
        }
        Value::Array(items) => Value::Array(
            items
                .into_iter()
                .map(|v| expand_fixture_refs(v, fragments))
                .collect(),
        ),
        Value::Object(items) => Value::Object(
            items
                .into_iter()
                .map(|(k, v)| (k, expand_fixture_refs(v, fragments)))
                .collect(),
        ),
        other => other,
    }
}

fn load_handle_from_xml(xml: &str) -> HcGrammarHandle {
    let mut handle = std::ptr::null_mut();
    let mut error = HcError::EMPTY;
    assert_eq!(
        unsafe { hc_grammar_load(xml.as_ptr(), xml.len(), &mut handle, &mut error) },
        HC_OK
    );
    handle
}

unsafe fn call_guide(
    f: unsafe extern "C" fn(HcClassificationGuideHandle, *const u8, usize, *mut HcResultBuf) -> i32,
    guide: HcClassificationGuideHandle,
    request: &Value,
) -> Value {
    let bytes = serde_json::to_vec(request).unwrap();
    let mut out = HcResultBuf::EMPTY;
    assert_eq!(
        unsafe { f(guide, bytes.as_ptr(), bytes.len(), &mut out) },
        HC_OK
    );
    let value =
        serde_json::from_slice(unsafe { std::slice::from_raw_parts(out.data, out.len) }).unwrap();
    unsafe { hc_buf_free(&mut out) };
    value
}
