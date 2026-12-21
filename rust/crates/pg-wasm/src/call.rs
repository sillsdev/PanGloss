//! One request through the service dispatcher, shared by `PanGlossGrammar::call` and `PanGlossSession::call`.
//!
//! A call can carry a host's cancel: an `Int32Array` (over a `SharedArrayBuffer` when another worker sets it)
//! whose first element is non-zero once the work is no longer wanted. This module reads it with `Atomics.load` at
//! the search's own poll points ([`pg_service::with_external_cancel`]); a single-threaded wasm module has no other
//! way to see a flag set outside its memory.

use pg_service::{CallCtx, CancelToken, ErrorBody, ErrorCode, Response, Session, SpellingMarks};
use wasm_bindgen::prelude::*;

thread_local! {
    /// The `onPartial` function of the call now running on this thread; the sink the core is given holds no JS value, so it is `Send + Sync`.
    static ON_PARTIAL: std::cell::RefCell<Option<js_sys::Function>> = const { std::cell::RefCell::new(None) };
}

/// Whether `view[0]` is non-zero. A view that cannot be read (detached, or empty, which `callWithCancel` answers with an error before running) reads as cancelled: a cancel control that cannot act must not be mistaken for "not asked".
fn tripped(view: &js_sys::Int32Array) -> bool {
    js_sys::Atomics::load(view, 0) != Ok(0)
}

/// Answers `request_json` as `pangloss serve` answers a line, with `cancel_view` (if any) polled mid-call.
pub(crate) fn call(
    session: &Session,
    marks: &SpellingMarks,
    request_json: &str,
    cancel_view: Option<js_sys::Int32Array>,
    on_partial: Option<js_sys::Function>,
) -> String {
    let response = match cancel_view {
        None => dispatch(session, marks, request_json, on_partial),
        Some(view) if view.length() == 0 => Response::Error(ErrorBody::new(
            ErrorCode::BadRequest,
            "callWithCancel: cancelView is empty, so it cannot carry a cancel; pass an Int32Array of at least one element or none",
        )),
        Some(view) => pg_service::with_external_cancel(
            move || tripped(&view),
            || dispatch(session, marks, request_json, on_partial),
        ),
    };
    serde_json::to_string(&response).expect("a response serializes")
}

/// `call` for a probe given in Rust: what the tests below the bindgen shim drive, as `callWithCancel` drives it with `Atomics.load`.
pub fn call_with_probe(
    session: &Session,
    marks: &SpellingMarks,
    request_json: &str,
    probe: impl Fn() -> bool + 'static,
) -> String {
    let response =
        pg_service::with_external_cancel(probe, || dispatch(session, marks, request_json, None));
    serde_json::to_string(&response).expect("a response serializes")
}

fn dispatch(
    session: &Session,
    marks: &SpellingMarks,
    request_json: &str,
    on_partial: Option<js_sys::Function>,
) -> Response {
    let cancel = CancelToken::new();
    let ctx = CallCtx {
        cancel: &cancel,
        marks: Some(marks),
    };
    let response = match pg_service::Request::from_line(request_json) {
        Ok(request) => pg_service::handle_framed(
            session,
            request,
            &ctx,
            on_partial.map(|function| {
                ON_PARTIAL.with(|slot| *slot.borrow_mut() = Some(function));
                Box::new(|frame: Response| {
                    let text = serde_json::to_string(&frame).expect("a response serializes");
                    ON_PARTIAL.with(|slot| {
                        if let Some(function) = slot.borrow().as_ref() {
                            let _ = function.call1(&JsValue::NULL, &JsValue::from_str(&text));
                        }
                    });
                }) as Box<dyn Fn(Response) + Send + Sync>
            }),
        ),
        Err(refused) => *refused,
    };
    ON_PARTIAL.with(|slot| *slot.borrow_mut() = None);
    response
}
