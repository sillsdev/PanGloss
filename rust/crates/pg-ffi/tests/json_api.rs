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

/// [`answer`], for a request that must give a result.
fn send(handle: HcGrammarHandle, request: &Value) -> Value {
    let value = answer(handle, request);
    assert_eq!(value["type"], "result", "{value}");
    value
}

/// One request through a service opened on `handle`: the one way into the engine.
fn answer(handle: HcGrammarHandle, request: &Value) -> Value {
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
    value
}

/// One request under an id no other request has: the session refuses one that is already running.
fn op(handle: HcGrammarHandle, mut request: Value) -> Value {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    request["id"] = json!(format!("op-{}", NEXT.fetch_add(1, Ordering::Relaxed)));
    answer(handle, &request)
}

/// The word verdict of `word`, through the service.
fn verdict(handle: HcGrammarHandle, word: &str) -> Value {
    op(handle, json!({"op":"parse","word":word,"verdict":true}))["verdict"].clone()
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
fn abi_version_is_9() {
    assert_eq!(hc_abi_version(), 9);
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
    let matrix = op(handle, json!({"op":"classificationMatrix","stem":"b"}))["matrix"].clone();
    let mut guide_matrix = matrix.clone();
    guide_matrix["forms"] = json!([{"id":"form-1","surface":"bs","predictions":[{"signatureId":signature,"derivations":[[{"id":"rule-pl","label":"plural"}]]}]}]);
    let guide = |answers: Value| {
        let mut answer = op(
            handle,
            json!({"op":"classificationGuide","matrix":guide_matrix,"answers":answers}),
        );
        let members = answer.as_object_mut().unwrap();
        for envelope in ["type", "op", "id", "grammarId", "configHash"] {
            members.remove(envelope);
        }
        members.remove("code");
        answer
    };
    let guide_initial = guide(json!([]));
    let guide_answered = guide(json!([{"formId":"form-1","judgment":"yes"}]));
    let guide_error = guide(json!([{"formId":"missing","judgment":"yes"}]));
    let supplied_analysis = verdict(handle, "b");
    let grammar_analysis = verdict(handle, "a");
    let case_handle = load_handle_from_xml(fixture["grammarXml"].as_str().unwrap());
    send_lexicon(case_handle, "BindingFixture", Value::Null, Some(("B", "")));
    let case_analysis = verdict(case_handle, "B");
    let transcript = json!({
        "classificationMatrix": matrix,
        "guide": {"initial":guide_initial,"answered":guide_answered,"invalidAnswer":guide_error},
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
