//! The service transcripts replayed through the C ABI: `hc_service_open`, `hc_service_call`, `hc_service_free`.

use std::path::PathBuf;

use pangloss_ffi::*;

#[path = "../../pg-service/tests/support/session_record.rs"]
mod session_record;
#[path = "../../pg-service/tests/support/transcript.rs"]
mod transcript;

struct Ffi {
    grammar: HcGrammarHandle,
    service: HcServiceHandle,
    ready: Option<String>,
}

fn take(buf: &mut HcResultBuf) -> String {
    let text = String::from_utf8(unsafe { std::slice::from_raw_parts(buf.data, buf.len) }.to_vec())
        .expect("the service writes UTF-8");
    unsafe { hc_buf_free(buf) };
    text
}

impl Ffi {
    fn open(xml: &str) -> Self {
        Self::open_with(xml, "")
    }

    fn open_with(xml: &str, sources: &str) -> Self {
        let mut grammar = std::ptr::null_mut();
        let mut error = HcError::EMPTY;
        assert_eq!(
            unsafe { hc_grammar_load(xml.as_ptr(), xml.len(), &mut grammar, &mut error) },
            HC_OK
        );
        let mut service = std::ptr::null_mut();
        let mut ready = HcResultBuf::EMPTY;
        assert_eq!(
            unsafe {
                hc_service_open(
                    grammar,
                    sources.as_ptr(),
                    sources.len(),
                    &mut service,
                    &mut ready,
                    &mut error,
                )
            },
            HC_OK
        );
        Ffi {
            grammar,
            service,
            ready: Some(take(&mut ready)),
        }
    }
}

impl transcript::Adapter for Ffi {
    fn ready(&mut self) -> String {
        self.ready.take().expect("ready is read once")
    }

    fn send(&mut self, line: &str) -> String {
        let mut out = HcResultBuf::EMPTY;
        let code = unsafe { hc_service_call(self.service, line.as_ptr(), line.len(), &mut out) };
        assert_eq!(code, HC_OK, "hc_service_call failed for {line}");
        take(&mut out)
    }

    fn has_lexicon(&self) -> bool {
        true
    }

    fn lexicon(&mut self, call: &str, request: &str) -> String {
        let entry = match call {
            "lexicon.add" => hc_lexicon_add_json,
            "lexicon.remove" => hc_lexicon_remove_json,
            "lexicon.catalog" => hc_lexicon_catalog_json,
            other => panic!("no C ABI entry for lexicon call {other}"),
        };
        let mut out = HcResultBuf::EMPTY;
        let code = unsafe { entry(self.grammar, request.as_ptr(), request.len(), &mut out) };
        assert_eq!(code, HC_OK, "{call} failed for {request}");
        take(&mut out)
    }
}

impl Drop for Ffi {
    fn drop(&mut self) {
        unsafe {
            hc_service_free(self.service);
            hc_grammar_free(self.grammar);
        }
    }
}

/// The HC XML a transcript names, or `None` for a project `hc_grammar_load` cannot read (a FieldWorks one).
#[allow(clippy::print_stderr)]
fn grammar_xml(text: &str) -> Option<String> {
    let service = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../pg-service");
    // These hosts hold one grammar and no packs (`pangloss serve --dictionary` is the host that does).
    if !transcript::dictionaries_of(text).is_empty() {
        eprintln!(
            "skipped: the transcript loads packs, and this host has no startup flag for them"
        );
        return None;
    }
    let path = match transcript::project_of(text) {
        Some(named) if !named.ends_with(".xml") => return None,
        Some(named) => service.join(named),
        None => service.join("../pg-parse/tests/data/trace-family.xml"),
    };
    Some(std::fs::read_to_string(path).expect("the transcript's grammar"))
}

/// The `sources_json` a transcript's `# marks:` headers make: `{"spellingMarks":[<document>, ...]}`, or empty for none.
fn sources_of(text: &str) -> String {
    let service = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../pg-service");
    let documents: Vec<String> = transcript::marks_of(text)
        .iter()
        .map(|(_, path)| std::fs::read_to_string(service.join(path)).expect("the marks document"))
        .collect();
    if documents.is_empty() {
        String::new()
    } else {
        format!("{{\"spellingMarks\":[{}]}}", documents.join(","))
    }
}

#[test]
fn every_service_transcript_replays_through_the_c_abi() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../pg-service/transcripts");
    let mut names: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "transcript"))
        .collect();
    names.sort();
    assert!(!names.is_empty(), "no transcripts in {}", dir.display());
    let mut replayed = 0;
    for path in names {
        let name = path.file_stem().unwrap().to_string_lossy().into_owned();
        let text = std::fs::read_to_string(&path).unwrap();
        let Some(xml) = grammar_xml(&text) else {
            continue;
        };
        let mut ffi = Ffi::open_with(&xml, &sources_of(&text));
        if let Err(failure) = transcript::run_transcript(&mut ffi, &name, &text) {
            panic!("{failure}");
        }
        replayed += 1;
    }
    assert!(replayed >= 8, "only {replayed} transcripts replayed");
}

#[test]
fn the_c_abi_gives_the_marks_record_of_its_session() {
    let mut ffi = Ffi::open_with(
        &session_record::record_grammar(),
        &session_record::record_sources(),
    );
    session_record::assert_answers_as_serve_without_screen(
        &mut ffi,
        pg_parse::EngineConfig::native_abi(),
    );
}

#[test]
fn a_call_that_cannot_be_read_is_a_code_not_a_response() {
    let ffi = Ffi::open(&grammar_xml("").unwrap());
    let mut out = HcResultBuf::EMPTY;
    let invalid = [0xffu8];
    assert_eq!(
        unsafe { hc_service_call(ffi.service, invalid.as_ptr(), 1, &mut out) },
        HC_ERR_UTF8
    );
    assert!(out.data.is_null());
    assert_eq!(
        unsafe { hc_service_call(ffi.service, std::ptr::null(), 3, &mut out) },
        HC_ERR_NULL_ARG
    );
    assert_eq!(
        unsafe { hc_service_call(std::ptr::null_mut(), b"{}".as_ptr(), 2, &mut out) },
        HC_ERR_NULL_ARG
    );
    // Text that is not a request is a response, with HC_OK.
    let mut out = HcResultBuf::EMPTY;
    assert_eq!(
        unsafe { hc_service_call(ffi.service, b"{".as_ptr(), 1, &mut out) },
        HC_OK
    );
    let response: serde_json::Value = serde_json::from_str(&take(&mut out)).unwrap();
    assert_eq!(response["type"], "error");
    assert_eq!(response["code"], "malformed_json");
}

#[test]
fn a_null_grammar_or_out_is_refused_by_open() {
    let mut service = std::ptr::null_mut();
    let mut error = HcError::EMPTY;
    assert_eq!(
        unsafe {
            hc_service_open(
                std::ptr::null_mut(),
                std::ptr::null(),
                0,
                &mut service,
                std::ptr::null_mut(),
                &mut error,
            )
        },
        HC_ERR_INVALID_ARG
    );
    unsafe { hc_buf_free(&mut error.message) };
    assert!(service.is_null());
}

#[test]
fn the_engine_build_is_the_one_serve_reports() {
    let mut ffi = Ffi::open(&grammar_xml("").unwrap());
    let ready: serde_json::Value =
        serde_json::from_str(&transcript::Adapter::ready(&mut ffi)).unwrap();
    assert_eq!(
        ready["engine"]["build"],
        pg_service::ENGINE_BUILD,
        "{ready}"
    );
    let digest = pg_service::BUILD_REVISION;
    let hashed = digest.len() == 40 && digest.bytes().all(|b| b.is_ascii_hexdigit());
    if cfg!(debug_assertions) {
        assert_eq!(digest, "unknown");
    } else {
        assert!(digest == "unknown" || hashed, "{digest}");
    }
}

#[test]
fn the_c_abi_has_the_identity_parse_and_caps_the_session_gives_the_same_grammar() {
    use pg_service::{CallCtx, CancelToken, Session};
    use transcript::Adapter;
    let xml = grammar_xml("").unwrap();
    let reference = Session::open_hc_xml(&xml, pg_parse::EngineConfig::native_abi()).unwrap();
    let mut ffi = Ffi::open(&xml);
    let ready: serde_json::Value = serde_json::from_str(&ffi.ready()).unwrap();
    assert_eq!(ready["grammarId"], reference.grammar_id());
    assert_eq!(ready["configHash"], reference.config_hash());
    assert_eq!(
        ready["limits"]["workSteps"],
        pg_parse::EngineConfig::native_abi().work_cap as u64
    );
    let line = r#"{"id":"1","op":"parse","word":"vem"}"#;
    let cancel = CancelToken::new();
    let expected = pg_service::handle_line(
        &reference,
        line,
        &CallCtx {
            cancel: &cancel,
            marks: None,
        },
    );
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&ffi.send(line)).unwrap(),
        serde_json::to_value(&expected).unwrap()
    );
}

fn call(service: usize, request: &str) -> serde_json::Value {
    let mut out = HcResultBuf::EMPTY;
    let code = unsafe {
        hc_service_call(
            service as HcServiceHandle,
            request.as_ptr(),
            request.len(),
            &mut out,
        )
    };
    assert_eq!(code, HC_OK, "hc_service_call failed for {request}");
    serde_json::from_str(&take(&mut out)).unwrap()
}

#[test]
fn a_cancel_from_a_second_thread_stops_a_running_call() {
    let xml = std::fs::read_to_string(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../pg-service/tests/data/match-fixture.xml"),
    )
    .unwrap();
    let ffi = Ffi::open(&xml);
    let service = ffi.service as usize;
    let slow = serde_json::json!({
        "id": "slow", "op": "match", "pattern": "([V])*([V])*([V])*([V])*([V])*[Stop][Stop]",
        "words": [format!("{}b", "a".repeat(20000))],
        "maxWork": 50_000_000u64, "wordTimeoutMs": 60_000,
    })
    .to_string();
    let started = std::time::Instant::now();
    let worker = std::thread::spawn(move || call(service, &slow));
    std::thread::sleep(std::time::Duration::from_millis(100));
    let stop = call(service, r#"{"id":"stop","op":"cancel","target":"slow"}"#);
    assert_eq!(stop["state"], "running", "{stop}");
    let slow = worker.join().unwrap();
    assert_eq!(slow["stopReason"], "cancelled", "{slow}");
    assert!(
        started.elapsed() < std::time::Duration::from_secs(30),
        "the cancel, not the deadline, ended it"
    );
}

const MARKS: &str = r#"{"format":"pangloss-spelling-marks/v1","language":"qaa","correct":["zzzz"],"incorrect":["vem"]}"#;

fn check_vem(ffi: &Ffi) -> serde_json::Value {
    call(
        ffi.service as usize,
        r#"{"id":"1","op":"check","checks":[{"word":"vem"}]}"#,
    )
}

#[test]
fn marks_belong_to_the_service_so_two_services_on_one_grammar_differ() {
    let xml = grammar_xml("").unwrap();
    let marked = Ffi::open_with(&xml, &format!("{{\"spellingMarks\":[{MARKS}]}}"));
    let mut grammar = std::ptr::null_mut();
    let mut error = HcError::EMPTY;
    assert_eq!(
        unsafe { hc_grammar_load(xml.as_ptr(), xml.len(), &mut grammar, &mut error) },
        HC_OK
    );
    let open = |sources: &str| {
        let mut service = std::ptr::null_mut();
        let mut ready = HcResultBuf::EMPTY;
        let mut error = HcError::EMPTY;
        let code = unsafe {
            hc_service_open(
                grammar,
                sources.as_ptr(),
                sources.len(),
                &mut service,
                &mut ready,
                &mut error,
            )
        };
        assert_eq!(code, HC_OK);
        (service as usize, take(&mut ready))
    };
    let (plain, plain_ready) = open("");
    let (with_marks, marks_ready) = open(&format!("{{\"spellingMarks\":[{MARKS}]}}"));
    let ready = |text: &str| serde_json::from_str::<serde_json::Value>(text).unwrap();
    let (plain_ready, marks_ready) = (ready(&plain_ready), ready(&marks_ready));
    assert!(plain_ready.get("spellingMarks").is_none());
    assert_eq!(marks_ready["spellingMarks"][0]["language"], "qaa");
    assert!(marks_ready["capabilities"]
        .as_array()
        .unwrap()
        .contains(&serde_json::json!("spellingMarks")));
    assert_eq!(plain_ready["grammarId"], marks_ready["grammarId"]);
    assert_eq!(plain_ready["configHash"], marks_ready["configHash"]);
    let request = r#"{"id":"1","op":"check","checks":[{"word":"vem"}]}"#;
    assert_eq!(call(plain, request)["results"][0]["status"], "accepted");
    let marked_answer = call(with_marks, request);
    assert_eq!(marked_answer["results"][0]["status"], "misspelled");
    assert_eq!(marked_answer["results"][0]["source"], "fieldworks");
    assert_eq!(check_vem(&marked)["results"][0]["source"], "fieldworks");
    unsafe {
        hc_service_free(plain as HcServiceHandle);
        hc_service_free(with_marks as HcServiceHandle);
        hc_grammar_free(grammar);
    }
}

#[test]
fn sources_that_cannot_be_held_fail_the_open_and_say_why() {
    let xml = grammar_xml("").unwrap();
    let mut grammar = std::ptr::null_mut();
    let mut error = HcError::EMPTY;
    assert_eq!(
        unsafe { hc_grammar_load(xml.as_ptr(), xml.len(), &mut grammar, &mut error) },
        HC_OK
    );
    let refused = |sources: &str| {
        let mut service = std::ptr::null_mut();
        let mut error = HcError::EMPTY;
        let code = unsafe {
            hc_service_open(
                grammar,
                sources.as_ptr(),
                sources.len(),
                &mut service,
                std::ptr::null_mut(),
                &mut error,
            )
        };
        assert!(service.is_null(), "{sources}");
        (code, take(&mut error.message))
    };
    let (code, message) = refused(r#"{"packs":[]}"#);
    assert_eq!(code, HC_ERR_INVALID_ARG);
    assert!(message.contains("packs"), "{message}");
    let (_, message) = refused(&format!(
        "{{\"spellingMarks\":[{}]}}",
        MARKS.replace("v1", "v9")
    ));
    assert!(message.contains("v9"), "{message}");
    let both = MARKS.replace("\"incorrect\":[\"vem\"]", "\"incorrect\":[\"zzzz\"]");
    let (_, message) = refused(&format!("{{\"spellingMarks\":[{both}]}}"));
    assert!(message.contains("both"), "{message}");
    let (_, message) = refused(&format!("{{\"spellingMarks\":[{MARKS},{MARKS}]}}"));
    assert!(message.contains("twice"), "{message}");
    let (_, message) = refused("not json");
    assert!(message.contains("not JSON"), "{message}");
    let mut service = std::ptr::null_mut();
    let mut error = HcError::EMPTY;
    assert_eq!(
        unsafe {
            hc_service_open(
                grammar,
                std::ptr::null(),
                3,
                &mut service,
                std::ptr::null_mut(),
                &mut error,
            )
        },
        HC_ERR_NULL_ARG
    );
    unsafe {
        hc_buf_free(&mut error.message);
        hc_grammar_free(grammar);
    }
}

#[test]
fn a_first_suggest_builds_no_screen() {
    let xml = std::fs::read_to_string(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../pg-service/tests/data/match-fixture.xml"),
    )
    .unwrap();
    let mut ffi = Ffi::open(&xml);
    let ready: serde_json::Value = serde_json::from_str(&ffi.ready.take().unwrap()).unwrap();
    let capabilities = ready["capabilities"].as_array().unwrap();
    let service = ffi.service as usize;
    let answer = call(service, r#"{"id":"s","op":"suggest","word":"zzz"}"#);
    assert_eq!(answer["screen"], "absent", "{answer}");
    assert!(!capabilities.iter().any(|name| name == "screen"), "{ready}");
    let refused = call(service, r#"{"id":"r","op":"screen","words":["zzz"]}"#);
    assert_eq!(refused["code"], "unknown_op", "{refused}");
}
