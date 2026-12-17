//! One request set through `pangloss serve`, the C ABI and the browser binding, with one spelling-marks document: the answers are the same text.

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};

use pangloss_ffi::*;
use pg_wasm::PanGlossGrammar;

const BIN: &str = env!("CARGO_BIN_EXE_pangloss");

/// Requests that touch marks (`check`, `suggest`), the grammar (`parse`), and the refusals every adapter makes.
const REQUESTS: [&str; 7] = [
    r#"{"id":"1","op":"check","checks":[{"word":"vem"},{"word":"zzzz"},{"word":"fom"},{"word":"qqqq"}]}"#,
    r#"{"id":"2","op":"check","checks":[{"word":"Vem"}]}"#,
    r#"{"id":"3","op":"suggest","word":"zzzz"}"#,
    r#"{"id":"4","op":"parse","word":"fom"}"#,
    r#"{"id":"5","op":"no-such-op"}"#,
    r#"{"id":"6","op":"check"}"#,
    "{",
];

fn data(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(name)
}

/// The `ready` record without the values that cannot match across all three adapters: `loadMs` is the wall time of this load; `configHash` (and `inputsStamp`, which includes it) hashes the host's own caps, which differ per adapter; `limits.workSteps` is the browser's deliberate lower cap (`EngineConfig::browser()`). Everything else, `limits.memMib` and `diagnostics` included, is compared.
fn ready_without_host_fields(text: &str) -> serde_json::Value {
    let mut ready: serde_json::Value = serde_json::from_str(text).unwrap();
    for field in ["loadMs", "configHash", "inputsStamp"] {
        ready.as_object_mut().unwrap().remove(field);
    }
    ready["limits"].as_object_mut().unwrap().remove("workSteps");
    ready
}

/// A response with `configHash` and `inputsStamp` blanked: they cover the host's own caps, which differ per adapter (CLI, C ABI, browser).
fn response_without_host_fields(text: &str) -> serde_json::Value {
    let mut response: serde_json::Value = serde_json::from_str(text).unwrap();
    if let Some(object) = response.as_object_mut() {
        object.remove("configHash");
        object.remove("inputsStamp");
        // Whether the background screen build is done is host timing, not part of the contract.
        object.remove("screen");
    }
    response
}

fn serve(marks_path: &str) -> (String, Vec<String>) {
    let project = data("../pg-parse/tests/data/trace-family.xml");
    let mut child = Command::new(BIN)
        .args(["serve", "--project"])
        .arg(&project)
        .arg("--spelling-marks")
        .arg(format!("qaa={marks_path}"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("pangloss serve must start");
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut read = || {
        let mut line = String::new();
        assert!(stdout.read_line(&mut line).unwrap() > 0, "serve closed");
        line.trim_end().to_string()
    };
    let ready = read();
    let mut answers = Vec::new();
    for request in REQUESTS {
        writeln!(stdin, "{request}").unwrap();
        stdin.flush().unwrap();
        answers.push(read());
    }
    drop(stdin);
    let _ = child.wait();
    (ready, answers)
}

fn take(buf: &mut HcResultBuf) -> String {
    let text = String::from_utf8(unsafe { std::slice::from_raw_parts(buf.data, buf.len) }.to_vec())
        .expect("the service writes UTF-8");
    unsafe { hc_buf_free(buf) };
    text
}

fn ffi(xml: &str, sources: &str) -> (String, Vec<String>) {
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
    let ready = take(&mut ready);
    let answers = REQUESTS
        .iter()
        .map(|request| {
            let mut out = HcResultBuf::EMPTY;
            let code =
                unsafe { hc_service_call(service, request.as_ptr(), request.len(), &mut out) };
            assert_eq!(code, HC_OK, "{request}");
            take(&mut out)
        })
        .collect();
    unsafe {
        hc_service_free(service);
        hc_grammar_free(grammar);
    }
    (ready, answers)
}

fn wasm(xml: &str, sources: &str) -> (String, Vec<String>) {
    let grammar = PanGlossGrammar::new(xml)
        .unwrap_or_else(|_| panic!("grammar loads"))
        .held_sources(sources)
        .unwrap_or_else(|refused| panic!("sources hold: {}", refused.message));
    let answers = REQUESTS
        .iter()
        .map(|request| grammar.call(request, None))
        .collect();
    (grammar.ready(), answers)
}

#[test]
fn serve_the_c_abi_and_the_browser_answer_one_request_set_alike_with_a_marks_document() {
    let marks = data("../pg-service/tests/data/marks-trace-family.pgmarks.json");
    let xml = std::fs::read_to_string(data("../pg-parse/tests/data/trace-family.xml")).unwrap();
    let sources = format!(
        "{{\"spellingMarks\":[{}]}}",
        std::fs::read_to_string(&marks).unwrap()
    );
    let from_serve = serve(&marks.to_string_lossy());
    let from_ffi = ffi(&xml, &sources);
    let from_wasm = wasm(&xml, &sources);

    let ready = ready_without_host_fields(&from_serve.0);
    assert_eq!(ready["spellingMarks"][0]["language"], "qaa");
    assert!(ready["spellingMarks"][0]["sourceSha256"].is_string());
    let serve_ready: serde_json::Value = serde_json::from_str(&from_serve.0).unwrap();
    let ffi_ready: serde_json::Value = serde_json::from_str(&from_ffi.0).unwrap();
    let wasm_ready: serde_json::Value = serde_json::from_str(&from_wasm.0).unwrap();
    for r in [&serve_ready, &ffi_ready, &wasm_ready] {
        assert!(r["inputsStamp"].as_str().is_some_and(|s| s.len() == 64));
    }
    // Each adapter uses its own EngineConfig caps, so their configHash and inputsStamp differ, while each echoes its own ready.inputsStamp on check.
    let serve_check0: serde_json::Value = serde_json::from_str(&from_serve.1[0]).unwrap();
    let ffi_check0: serde_json::Value = serde_json::from_str(&from_ffi.1[0]).unwrap();
    let wasm_check0: serde_json::Value = serde_json::from_str(&from_wasm.1[0]).unwrap();
    assert_eq!(serve_check0["inputsStamp"], serve_ready["inputsStamp"]);
    assert_eq!(ffi_check0["inputsStamp"], ffi_ready["inputsStamp"]);
    assert_eq!(wasm_check0["inputsStamp"], wasm_ready["inputsStamp"]);
    assert_eq!(ready, ready_without_host_fields(&from_ffi.0));
    assert_eq!(ready, ready_without_host_fields(&from_wasm.0));

    let answered = |answers: &[String]| -> Vec<serde_json::Value> {
        answers
            .iter()
            .map(|a| response_without_host_fields(a))
            .collect()
    };
    let expected = answered(&from_serve.1);
    assert_eq!(
        expected[0]["results"][0]["status"], "misspelled",
        "marks apply"
    );
    assert_eq!(expected[4]["type"], "error");
    assert_eq!(expected, answered(&from_ffi.1), "serve against the C ABI");
    assert_eq!(
        expected,
        answered(&from_wasm.1),
        "serve against the browser"
    );
}
