#![allow(clippy::print_stderr, clippy::disallowed_methods)]
//! Grammar handle: load and free; the handle owns a shared `pg_service::Session` (plan §4.2).
//!
//! The handle is immutable and `Send + Sync` once built (compile-time-checked below): one
//! `hc_grammar_load` can back any number of concurrent `hc_parse_word` callers, or one internally
//! parallel `hc_parse_batch` call. **Safety contract the caller must uphold** (undocumentable in
//! the C signature itself, so stated here and in the crate docs): do not call `hc_grammar_free`
//! on a handle while any `hc_parse_word`/`hc_parse_batch` call using it is still in flight on
//! another thread. This is the same "read-only while shared, exclusive to free" contract as any
//! `Arc`-free C API; a future revision could enforce it with a refcount if FieldWorks needs it.

use pg_grammar::model::Grammar;
use pg_parse::EngineConfig;
use pg_service::{CallCtx, CancelToken, Session, WordVerdict};
use std::sync::Arc;

use crate::error::{
    clear_error, set_error, HcError, HC_ERR_GRAMMAR_LOAD, HC_ERR_NULL_ARG, HC_ERR_UTF8, HC_OK,
};

/// Opaque handle type in the C ABI (`typedef void* HcGrammarHandle;`). Actually a
/// `Box<GrammarHandle>` leaked via `Box::into_raw`; reclaimed by `hc_grammar_free`.
pub type HcGrammarHandle = *mut std::ffi::c_void;

/// The native ABI's engine configuration: bounded by default so a native host cannot trigger the
/// unbounded-memory runaway (a prior session hit 55GB+ on an uncapped Indonesian word) merely by
/// loading a grammar and parsing. `hc_grammar_load` takes no cap parameter, so a host that needs
/// another budget needs a new ABI version.
pub const ENGINE_CONFIG: EngineConfig = EngineConfig::native_abi();
pub const DEFAULT_WORK_CAP: usize = ENGINE_CONFIG.work_cap;

/// The boxed handle: one shared session (grammar, parser, identity and supplied lexicon).
///
/// The handle is immutable and `Send + Sync`; a service opened on it holds its own `Arc` of the session, so the grammar
/// may be freed while a service is still open.
pub(crate) struct GrammarHandle {
    pub(crate) session: Arc<Session>,
}

impl GrammarHandle {
    fn new(xml: &str) -> Result<Box<GrammarHandle>, String> {
        // A screen build inside `hc_service_call` would outlast the request's `timeoutMs` and ignore `cancel`.
        let session = Session::open_hc_xml(xml, ENGINE_CONFIG).map_err(|e| e.to_string())?;
        let session = Arc::new(session.without_screen());
        session.check_loadable()?;
        session
            .lexicon()
            .map_err(|e| format!("initialize supplied lexicon: {}", e.message))?;
        Ok(Box::new(GrammarHandle { session }))
    }

    pub(crate) fn grammar(&self) -> &Arc<Grammar> {
        self.session.grammar_arc()
    }

    /// The session's verdict on `word`.
    pub(crate) fn analyze_word(&self, word: &str) -> Arc<WordVerdict> {
        self.session.check_word(
            word,
            &CallCtx {
                cancel: &CancelToken::new(),
                marks: None,
            },
        )
    }
}

// Compile-time proof the handle is Send + Sync; a future field that breaks this fails to compile here rather than becoming a data race under concurrent FFI load.
const _: fn() = || {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<GrammarHandle>();
};

/// `hc_grammar_load(const uint8_t* xml_utf8, size_t len, HcGrammarHandle* out, HcError* err)`
/// (plan §4.2). Entire body wrapped in `catch_unwind` (plan §8 layer 7) — no panic from XML
/// parsing, grammar compilation, or lint checking crosses this boundary.
///
/// # Safety
/// `xml_utf8` must point to `len` readable bytes (or `len == 0`, in which case it may be null);
/// `out` and `err` must each be a valid pointer to storage for their respective out-types, valid
/// for the duration of the call. On success, `*out` receives a handle that must eventually be
/// passed to `hc_grammar_free` exactly once.
#[no_mangle]
pub unsafe extern "C" fn hc_grammar_load(
    xml_utf8: *const u8,
    len: usize,
    out: *mut HcGrammarHandle,
    err: *mut HcError,
) -> i32 {
    let result = std::panic::catch_unwind(|| -> Result<Box<GrammarHandle>, (i32, String)> {
        if out.is_null() {
            return Err((HC_ERR_NULL_ARG, "hc_grammar_load: out is null".to_string()));
        }
        if len > 0 && xml_utf8.is_null() {
            return Err((
                HC_ERR_NULL_ARG,
                "hc_grammar_load: xml_utf8 is null but len > 0".to_string(),
            ));
        }
        // SAFETY: `xml_utf8`/`len` validity is this function's documented precondition; the
        // null+zero-length case is handled above without dereferencing anything.
        let bytes: &[u8] = if len == 0 {
            &[]
        } else {
            unsafe { std::slice::from_raw_parts(xml_utf8, len) }
        };
        let xml = std::str::from_utf8(bytes).map_err(|e| {
            (
                HC_ERR_UTF8,
                format!("hc_grammar_load: invalid UTF-8 in grammar xml: {e}"),
            )
        })?;
        GrammarHandle::new(xml).map_err(|e| (HC_ERR_GRAMMAR_LOAD, format!("hc_grammar_load: {e}")))
    });

    match result {
        Ok(Ok(handle)) => {
            // SAFETY: `out` non-null already checked above.
            unsafe {
                *out = Box::into_raw(handle) as HcGrammarHandle;
            }
            clear_error(err);
            HC_OK
        }
        Ok(Err((code, msg))) => {
            set_error(err, code, &msg);
            code
        }
        Err(payload) => {
            let msg = crate::error::panic_message(payload);
            let full = format!("hc_grammar_load: caught panic: {msg}");
            set_error(err, crate::error::HC_ERR_PANIC, &full);
            crate::error::HC_ERR_PANIC
        }
    }
}

/// `hc_grammar_free(HcGrammarHandle)` (plan §4.2). Reclaims the handle built by
/// `hc_grammar_load`. A null handle is a no-op. Wrapped in `catch_unwind` per plan §8 layer 7
/// even though this path is not expected to panic — every entry point gets the same treatment,
/// not just the ones judged risky, since that judgment is exactly what a regression would
/// invalidate.
///
/// # Safety
/// `handle` must be either null or a value previously returned via `*out` by a successful
/// `hc_grammar_load` call, not yet freed, and not in concurrent use by any in-flight
/// `hc_parse_word`/`hc_parse_batch` call (see module docs).
#[no_mangle]
pub unsafe extern "C" fn hc_grammar_free(handle: HcGrammarHandle) {
    let result = std::panic::catch_unwind(|| {
        if handle.is_null() {
            return;
        }
        // SAFETY: per this function's documented precondition, `handle` is a still-valid,
        // not-yet-freed value produced by `Box::into_raw` in `hc_grammar_load`.
        unsafe {
            drop(Box::from_raw(handle as *mut GrammarHandle));
        }
    });
    if let Err(payload) = result {
        // No error channel on this signature (void return); the panic is caught but not reportable beyond a diagnostic.
        eprintln!(
            "hc_grammar_free: caught panic: {}",
            crate::error::panic_message(payload)
        );
    }
}

/// Borrow the `GrammarHandle` behind an opaque `HcGrammarHandle`, or `None` if null.
///
/// # Safety
/// `handle` must be either null or a value returned by a successful `hc_grammar_load` and not
/// yet freed via `hc_grammar_free`.
pub(crate) unsafe fn borrow<'a>(handle: HcGrammarHandle) -> Option<&'a GrammarHandle> {
    if handle.is_null() {
        None
    } else {
        // SAFETY: precondition documented above.
        Some(unsafe { &*(handle as *const GrammarHandle) })
    }
}

#[cfg(test)]
mod runtime_backend_tests;
