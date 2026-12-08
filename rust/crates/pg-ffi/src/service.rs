//! The service adapter: `hc_service_open`, `hc_service_call` and `hc_service_free`, the only entry points that
//! parse. It owns bytes and handles; every request goes through [`pg_service::handle`], so a host sees the same
//! answers, refusals and `ready` record as `pangloss serve`.
//!
//! A service borrows the grammar handle it was opened on: free the service before the grammar, and do not free
//! either while a call is in flight. Calls from many threads on one service are fine.

use std::ffi::c_void;

use pg_service::{
    CallCtx, CancelToken, Engine, GrammarSource, Limits, LoadInfo, Request, Response, Session,
};

use crate::error::{
    clear_error, panic_message, set_error, write_buf, write_empty_buf, HcError, HcResultBuf,
    HC_ERR_INVALID_ARG, HC_ERR_NULL_ARG, HC_ERR_PANIC, HC_ERR_UTF8, HC_OK,
};
use crate::grammar::{self, HcGrammarHandle};

/// Opaque handle type in the C ABI (`typedef void* HcServiceHandle;`), a leaked `Box<ServiceHandle>`.
pub type HcServiceHandle = *mut c_void;

struct ServiceHandle {
    /// Borrows the grammar and morpher of the `HcGrammarHandle` it was opened on (see the module contract).
    session: Session<'static>,
}

// Compile-time proof the handle is Send + Sync, so concurrent `hc_service_call`s are sound.
const _: fn() = || {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<ServiceHandle>();
};

fn bytes_of<'a>(ptr: *const u8, len: usize) -> &'a [u8] {
    if len == 0 {
        &[]
    } else {
        // SAFETY: the caller's documented precondition: `ptr` addresses `len` readable bytes.
        unsafe { std::slice::from_raw_parts(ptr, len) }
    }
}

/// `hc_service_open(HcGrammarHandle grammar, HcServiceHandle* out, HcResultBuf* ready, HcError* err)`.
/// Opens a service on a loaded grammar. On success `*out` is the service and `*ready` the UTF-8 `ready` JSON record
/// (free it with `hc_buf_free`); the host reads `capabilities` and `schemaVersion` from it before sending anything.
///
/// # Safety
/// `grammar` must be a live handle from `hc_grammar_load` that outlives the service. `out`, `ready` and `err` must
/// be valid writable storage (`ready` and `err` may be null if the host does not want them).
#[no_mangle]
pub unsafe extern "C" fn hc_service_open(
    grammar: HcGrammarHandle,
    out: *mut HcServiceHandle,
    ready: *mut HcResultBuf,
    err: *mut HcError,
) -> i32 {
    write_empty_buf(ready);
    if !out.is_null() {
        // SAFETY: `out` is writable storage (documented precondition).
        unsafe { *out = std::ptr::null_mut() };
    }
    let result =
        std::panic::catch_unwind(|| -> Result<(Box<ServiceHandle>, Vec<u8>), (i32, String)> {
            if out.is_null() {
                return Err((HC_ERR_NULL_ARG, "hc_service_open: out is null".to_string()));
            }
            // SAFETY: `grammar` validity is this function's documented precondition.
            let Some(handle) = (unsafe { grammar::borrow(grammar) }) else {
                return Err((
                    HC_ERR_INVALID_ARG,
                    "hc_service_open: grammar handle is null".to_string(),
                ));
            };
            // SAFETY: the grammar handle outlives the service (module contract); its grammar and morpher never move.
            let grammar_ref: &'static pg_grammar::model::Grammar =
                unsafe { &*(handle.grammar.as_ref() as *const pg_grammar::model::Grammar) };
            let morpher_ref: &'static pg_parse::Morpher<'static> =
                unsafe { &*(&handle.morpher as *const pg_parse::Morpher<'static>) };
            let session = Session::new(
                grammar_ref,
                morpher_ref,
                LoadInfo {
                    load_ms: 0,
                    diagnostics: serde_json::json!([]),
                    timing: None,
                    engine: Engine {
                        version: env!("CARGO_PKG_VERSION").to_string(),
                        build: format!("pangloss/{}", env!("CARGO_PKG_VERSION")),
                    },
                    source: GrammarSource {
                        semantic_hash: handle.source_hash.clone(),
                        writing_system_digest: None,
                    },
                    metadata: Default::default(),
                    guess: false,
                    ceilings: Limits {
                        work_steps: Some(grammar::DEFAULT_WORK_CAP as u64),
                        ..Limits::default()
                    },
                },
            );
            let ready_json =
                serde_json::to_vec(&session.ready()).expect("the ready record serializes");
            Ok((Box::new(ServiceHandle { session }), ready_json))
        });
    match result {
        Ok(Ok((service, ready_json))) => {
            // SAFETY: `out` is non-null, checked above.
            unsafe { *out = Box::into_raw(service) as HcServiceHandle };
            write_buf(ready, ready_json);
            clear_error(err);
            HC_OK
        }
        Ok(Err((code, message))) => {
            set_error(err, code, &message);
            code
        }
        Err(payload) => {
            let message = format!("hc_service_open: caught panic: {}", panic_message(payload));
            set_error(err, HC_ERR_PANIC, &message);
            HC_ERR_PANIC
        }
    }
}

/// `hc_service_call(HcServiceHandle, const uint8_t* request_json, size_t len, HcResultBuf* out)`.
/// Sends one request (a JSON object, as `pangloss serve` reads per line) and writes one response JSON object to
/// `*out`. Every refusal and failure of the request is a response (`"type":"error"`) returned with `HC_OK`; a nonzero
/// code means the call itself was unusable (null argument, text that is not UTF-8) and `*out` is empty.
///
/// # Safety
/// `handle` must be a live service. `request` must address `len` readable bytes (null only if `len == 0`). `out`
/// must be valid writable storage; free a nonempty result with `hc_buf_free`.
#[no_mangle]
pub unsafe extern "C" fn hc_service_call(
    handle: HcServiceHandle,
    request: *const u8,
    len: usize,
    out: *mut HcResultBuf,
) -> i32 {
    if out.is_null() {
        return HC_ERR_NULL_ARG;
    }
    write_empty_buf(out);
    if handle.is_null() || (len > 0 && request.is_null()) {
        return HC_ERR_NULL_ARG;
    }
    let result = std::panic::catch_unwind(|| -> Result<Vec<u8>, i32> {
        let text = std::str::from_utf8(bytes_of(request, len)).map_err(|_| HC_ERR_UTF8)?;
        // SAFETY: `handle` is a live service (documented precondition).
        let service = unsafe { &*(handle as *const ServiceHandle) };
        let response = match Request::from_line(text) {
            Ok(request) => {
                let cancel = CancelToken::new();
                pg_service::handle(&service.session, request, &CallCtx { cancel: &cancel })
            }
            Err(refused) => *refused,
        };
        Ok(response_bytes(&response))
    });
    match result {
        Ok(Ok(bytes)) => {
            write_buf(out, bytes);
            HC_OK
        }
        Ok(Err(code)) => code,
        Err(_) => HC_ERR_PANIC,
    }
}

fn response_bytes(response: &Response) -> Vec<u8> {
    serde_json::to_vec(response).expect("a response serializes")
}

/// `hc_service_free(HcServiceHandle)`. A null handle is a no-op.
///
/// # Safety
/// `handle` must be null or a service from `hc_service_open`, not yet freed and not in use by a call in flight.
#[no_mangle]
pub unsafe extern "C" fn hc_service_free(handle: HcServiceHandle) {
    let result = std::panic::catch_unwind(|| {
        if !handle.is_null() {
            // SAFETY: produced by `Box::into_raw` in `hc_service_open` (documented precondition).
            drop(unsafe { Box::from_raw(handle as *mut ServiceHandle) });
        }
    });
    // A void function has no channel for the panic; it is swallowed, never printed.
    drop(result);
}
