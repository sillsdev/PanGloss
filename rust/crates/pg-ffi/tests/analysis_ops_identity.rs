//! The two ops answer what the two C calls answer, over the conformance fixtures.

use pangloss_ffi::*;
use serde_json::{json, Value};

type Call = unsafe extern "C" fn(HcGrammarHandle, *const u8, usize, *mut HcResultBuf) -> i32;

fn load(xml: &str) -> Option<HcGrammarHandle> {
    let mut handle = std::ptr::null_mut();
    let mut error = HcError::EMPTY;
    let code = unsafe { hc_grammar_load(xml.as_ptr(), xml.len(), &mut handle, &mut error) };
    (code == HC_OK).then_some(handle)
}

fn call(f: Call, handle: HcGrammarHandle, request: &Value) -> Value {
    let bytes = serde_json::to_vec(request).unwrap();
    let mut out = HcResultBuf::EMPTY;
    assert_eq!(
        unsafe { f(handle, bytes.as_ptr(), bytes.len(), &mut out) },
        HC_OK
    );
    let value =
        serde_json::from_slice(unsafe { std::slice::from_raw_parts(out.data, out.len) }).unwrap();
    unsafe { hc_buf_free(&mut out) };
    value
}

fn open(handle: HcGrammarHandle) -> HcServiceHandle {
    let mut service = std::ptr::null_mut();
    let mut error = HcError::EMPTY;
    let code = unsafe {
        hc_service_open(
            handle,
            std::ptr::null(),
            0,
            &mut service,
            std::ptr::null_mut(),
            &mut error,
        )
    };
    assert_eq!(code, HC_OK);
    service
}

fn send(service: HcServiceHandle, request: &Value) -> Value {
    let bytes = serde_json::to_vec(request).unwrap();
    let mut out = HcResultBuf::EMPTY;
    assert_eq!(
        unsafe { hc_service_call(service, bytes.as_ptr(), bytes.len(), &mut out) },
        HC_OK
    );
    let value =
        serde_json::from_slice(unsafe { std::slice::from_raw_parts(out.data, out.len) }).unwrap();
    unsafe { hc_buf_free(&mut out) };
    value
}

#[derive(Default)]
struct Counts {
    fixtures: usize,
    words: usize,
    analyses: usize,
    supplied: usize,
    refused: usize,
    stale: usize,
}

/// Both paths over every word; the returned value is one analysis and its revision, for the stale check.
fn compare(
    direct: HcGrammarHandle,
    service: HcServiceHandle,
    words: &[String],
    label: &str,
    counts: &mut Counts,
) -> Option<Value> {
    let mut last = None;
    for word in words {
        let old = call(hc_analyze_word_json, direct, &json!({ "word": word }));
        let new = send(
            service,
            &json!({"id":"p","op":"parse","word":word,"verdict":true}),
        );
        assert_eq!(old["ok"], true, "{label} {word}: {old}");
        assert_eq!(old["value"], new["verdict"], "{label} {word}: {new}");
        counts.words += 1;
        for analysis in old["value"]["structured"].as_array().unwrap() {
            let request = json!({"revision": old["value"]["revision"], "analysis": analysis});
            let generated = call(hc_generate_words_json, direct, &request);
            let answer = send(
                service,
                &json!({"id":"g","op":"generate","analysis":request}),
            );
            if generated["ok"] == true {
                for member in ["revision", "analysis", "words", "completion"] {
                    assert_eq!(
                        generated["value"][member], answer[member],
                        "{label} {word} {member}: {answer}"
                    );
                }
            } else {
                assert_eq!(
                    generated["error"]["code"], answer["reason"],
                    "{label} {word}: {generated} {answer}"
                );
                counts.refused += 1;
            }
            counts.analyses += 1;
            counts.supplied += usize::from(!analysis["suppliedRoot"].is_null());
            last = Some(request);
        }
    }
    last
}

/// A LexiconDocument with `stem` under the grammar's first class, or `None` when the grammar holds no added stems.
fn lexicon_of(service: HcServiceHandle, stem: &str) -> Option<Value> {
    let inventory = send(service, &json!({"id":"i","op":"inventory"}));
    let mut class = inventory["stemClasses"].get(0)?.clone();
    let members = class.as_object_mut()?;
    members.remove("info");
    members.remove("properNoun");
    Some(json!({"id":"l","op":"lexicon","document":{
        "schemaVersion":2,"grammarName":inventory["grammarName"],"sourceGrammarFingerprint":"sha256_any",
        "glossLanguage":null,"signatures":[class],
        "entries":[{"id":"pgl_BwcHBwcHBwcHBwcHBwcHBw","stem":stem,"gloss":"","signatures":[class["id"]],
            "dateCreated":"2026-01-01 00:00:00.000","dateModified":"2026-01-01 00:00:00.000",
            "authority":"supplied","state":"active"}]}}))
}

#[test]
fn the_ops_answer_what_the_c_calls_answer_over_the_conformance_fixtures() {
    let mut counts = Counts::default();
    for fixture in pg_conformance_fixtures::discover() {
        let yaml = fixture.load_words_yaml();
        if yaml.skip_in_generic_replay().is_some() {
            continue;
        }
        let xml = fixture.load_grammar_xml();
        // Separate handles, so that neither path reads the verdict the other cached.
        let (Some(direct), Some(through)) = (load(&xml), load(&xml)) else {
            continue;
        };
        counts.fixtures += 1;
        let label = fixture.label();
        let words: Vec<String> = yaml.words.iter().map(|w| w.word.clone()).collect();
        let (mine, theirs) = (open(direct), open(through));
        let before = compare(direct, theirs, &words, &label, &mut counts);
        let stem = words.first().and_then(|word| {
            lexicon_of(mine, word).filter(|document| {
                send(mine, document)["type"] == "result"
                    && send(theirs, document)["type"] == "result"
            })
        });
        if stem.is_some() {
            compare(direct, theirs, &words, &label, &mut counts);
            if let Some(request) = before {
                let old = call(hc_generate_words_json, direct, &request);
                let new = send(
                    theirs,
                    &json!({"id":"g","op":"generate","analysis":request}),
                );
                if old["error"]["code"] == "revision_conflict" {
                    assert_eq!(new["code"], "revision_conflict", "{label}: {new}");
                    counts.stale += 1;
                } else {
                    assert_eq!(old["value"]["words"], new["words"], "{label}: {new}");
                }
            }
        }
        unsafe {
            hc_service_free(mine);
            hc_service_free(theirs);
            hc_grammar_free(direct);
            hc_grammar_free(through);
        }
    }
    println!(
        "fixtures {} words {} analyses {} supplied {} refused {} stale {}",
        counts.fixtures,
        counts.words,
        counts.analyses,
        counts.supplied,
        counts.refused,
        counts.stale
    );
    assert!(counts.fixtures > 0 && counts.analyses > 0);
    assert!(counts.supplied > 0 && counts.stale > 0);
}
