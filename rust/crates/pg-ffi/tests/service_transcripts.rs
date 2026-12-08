//! The service transcripts replayed through the C ABI: `hc_service_open`, `hc_service_call`, `hc_service_free`.

use std::path::PathBuf;

use pangloss_ffi::*;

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
        let mut grammar = std::ptr::null_mut();
        let mut error = HcError::EMPTY;
        assert_eq!(
            unsafe { hc_grammar_load(xml.as_ptr(), xml.len(), &mut grammar, &mut error) },
            HC_OK
        );
        let mut service = std::ptr::null_mut();
        let mut ready = HcResultBuf::EMPTY;
        assert_eq!(
            unsafe { hc_service_open(grammar, &mut service, &mut ready, &mut error) },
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
}

impl Drop for Ffi {
    fn drop(&mut self) {
        unsafe {
            hc_service_free(self.service);
            hc_grammar_free(self.grammar);
        }
    }
}

fn trace_family() -> String {
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../pg-parse/tests/data/trace-family.xml");
    std::fs::read_to_string(path).expect("the trace-family grammar")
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
    let xml = trace_family();
    for path in names {
        let name = path.file_stem().unwrap().to_string_lossy().into_owned();
        let mut ffi = Ffi::open(&xml);
        if let Err(failure) =
            transcript::run_transcript(&mut ffi, &name, &std::fs::read_to_string(&path).unwrap())
        {
            panic!("{failure}");
        }
    }
}

#[test]
fn a_call_that_cannot_be_read_is_a_code_not_a_response() {
    let xml = trace_family();
    let ffi = Ffi::open(&xml);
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
