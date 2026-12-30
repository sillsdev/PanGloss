//! Word-translation option through the C ABI (`hc_service_open`, `hc_service_call`, `hc_service_free`).

use std::path::PathBuf;

use pangloss_ffi::*;
use pg_service::{CallCtx, CancelToken, Session};
use serde_json::{json, Value};

struct Ffi {
    grammar: HcGrammarHandle,
    service: HcServiceHandle,
    reference: Session,
}

fn take(buf: &mut HcResultBuf) -> String {
    let text = String::from_utf8(unsafe { std::slice::from_raw_parts(buf.data, buf.len) }.to_vec())
        .expect("the service writes UTF-8");
    unsafe { hc_buf_free(buf) };
    text
}

impl Ffi {
    fn open_trace_family() -> Self {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../pg-parse/tests/data/trace-family.xml");
        let xml = std::fs::read_to_string(path).expect("trace-family grammar");
        let reference =
            Session::open_hc_xml(&xml, pg_parse::EngineConfig::native_abi()).expect("session");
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
                    std::ptr::null(),
                    0,
                    &mut service,
                    &mut ready,
                    &mut error,
                )
            },
            HC_OK
        );
        unsafe { hc_buf_free(&mut ready) };
        Self {
            grammar,
            service,
            reference,
        }
    }

    fn call_and_match_service(&self, request: &Value) -> Value {
        let line = request.to_string();
        let mut out = HcResultBuf::EMPTY;
        let code = unsafe { hc_service_call(self.service, line.as_ptr(), line.len(), &mut out) };
        assert_eq!(code, HC_OK, "hc_service_call failed for {line}");
        let ffi_json: Value = serde_json::from_str(&take(&mut out)).expect("FFI JSON");
        let cancel = CancelToken::new();
        let expected = pg_service::handle_line(
            &self.reference,
            &line,
            &CallCtx {
                cancel: &cancel,
                marks: None,
            },
        );
        let expected_json = serde_json::to_value(&expected).expect("service JSON");
        assert_eq!(ffi_json, expected_json, "parity mismatch for {line}");
        ffi_json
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

#[test]
fn translation_modes_and_refusals_match_service_through_c_abi() {
    let ffi = Ffi::open_trace_family();

    // HC XML carries no lexicon catalog, so translation reports unavailable cleanly without failing.
    for mode in [json!(true), json!("explain"), json!("ir")] {
        let answer = ffi.call_and_match_service(&json!({
            "id": "1",
            "op": "parse",
            "word": "vem",
            "analyses": true,
            "translation": mode,
        }));
        assert_eq!(answer["type"], "result", "{answer}");
        assert_eq!(answer["translation"]["status"], "unavailable", "{answer}");
        assert_eq!(
            answer["translation"]["reason"], "the grammar has no lexicon catalog",
            "{answer}"
        );
        assert_eq!(answer["translation"]["readings"], json!([]));
        assert_eq!(answer["translation"]["truncated"], false);
    }

    // `translation: false` omits `translation` and matches omitting the field.
    let omitted = ffi.call_and_match_service(&json!({
        "id": "2",
        "op": "parse",
        "word": "vem",
        "analyses": true,
    }));
    let explicit_false = ffi.call_and_match_service(&json!({
        "id": "2",
        "op": "parse",
        "word": "vem",
        "analyses": true,
        "translation": false,
    }));
    assert!(omitted.get("translation").is_none());
    assert_eq!(omitted, explicit_false);

    // `name: true` must not mask an `unavailable` translation on an unparsed word.
    let unparsed_name = ffi.call_and_match_service(&json!({
        "id": "3",
        "op": "parse",
        "word": "Kelnor",
        "analyses": true,
        "translation": true,
        "name": true,
    }));
    assert_eq!(unparsed_name["translation"]["status"], "unavailable");
    assert_eq!(unparsed_name["translation"]["readings"], json!([]));

    // `translation: true` without `analyses: true` is refused as `bad_request`.
    let bad = ffi.call_and_match_service(&json!({
        "id": "4",
        "op": "parse",
        "word": "vem",
        "translation": true,
    }));
    assert_eq!(bad["type"], "error");
    assert_eq!(bad["code"], "bad_request");
}
