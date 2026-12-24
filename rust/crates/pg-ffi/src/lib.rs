//! C ABI boundary for the .NET host (plan §4.2). This crate holds the FFI `unsafe`
//! (`#[no_mangle] pub unsafe extern "C" fn`s dereferencing caller-supplied raw pointers). `extern "C"`,
//! UTF-8 in/out, `x86_64-pc-windows-msvc`.
//!
//! ## The entry points
//! - `hc_abi_version` — version probe, no grammar needed.
//! - `grammar::hc_grammar_load` / `grammar::hc_grammar_free` — load/free a compiled grammar.
//! - `service::hc_service_open` / `service::hc_service_call` / `service::hc_service_free` — the one way to parse:
//!   open a service on a grammar, send it JSON requests, read JSON responses. Every request goes through
//!   `pg_service::handle`, so it is the same contract `pangloss serve` speaks (`docs/formats/serve-protocol.md`).
//! - `error::hc_buf_free` — free a result/error-message buffer.
//!
//! Everything else is a service op: a word's analyses (`parse` with `verdict`), generation from one (`generate` with
//! `analysis`), class classification (`classificationMatrix`, `classificationGuide`) and a user's words (`lexicon`,
//! `wordLists`).
//!
//! ## No panic crosses the boundary (plan §8 layer 7)
//! **Every** entry point's entire body is wrapped in `std::panic::catch_unwind`, converting any
//! caught panic into `HC_ERR_PANIC` (see `error`) rather than letting an unwind reach the
//! `extern "C"` frame (undefined behavior, not just an ugly error). This holds for
//! `hc_service_call` too.
//!
//! `panic = "unwind"` in the workspace's `[profile.release]` (`../../Cargo.toml`) is a hard
//! requirement for this to work at all — `"abort"` would make every `catch_unwind` here silently
//! void. That setting is deliberately left alone by this crate; see the workspace `Cargo.toml`'s
//! own comment on it.
//!
//! ## Grammar handle
//! Immutable and `Send + Sync` once built (compile-time-checked in `grammar`): one
//! `hc_grammar_load` can back any number of concurrent `hc_service_call` callers (the FieldWorks
//! parallelize-across-words pattern). See
//! `grammar`'s module docs for the one safety contract the C signature can't express: don't
//! free a handle while a call using it is still in flight.
//!
//! ## Wire format
//! UTF-8 JSON in and out, length-delimited, the `pangloss.service` envelope. `HcResultBuf` is a `(data, len, cap)` triple.

pub mod error;
pub mod grammar;
pub mod service;

pub use error::{
    hc_buf_free, HcError, HcResultBuf, HC_ERR_GRAMMAR_LOAD, HC_ERR_INVALID_ARG, HC_ERR_NULL_ARG,
    HC_ERR_PANIC, HC_ERR_UTF8, HC_OK,
};
pub use grammar::{hc_grammar_free, hc_grammar_load, HcGrammarHandle, DEFAULT_WORK_CAP};
pub use service::{hc_service_call, hc_service_free, hc_service_open, HcServiceHandle};

/// A dev library carries the header it was built beside, so the header smoke can refuse a library built beside another.
#[cfg(debug_assertions)]
#[used]
static BUILT_BESIDE_HEADER: [u8; include_bytes!("../include/pangloss.h").len()] =
    *include_bytes!("../include/pangloss.h");

/// ABI version — bump on any struct layout or semantic change so the managed side can detect a
/// mismatched native DLL and fall back to the managed engine (plan §4.2).
///
/// - `2`: binary parse ABI unchanged; JSON API added.
/// - `3` (HC-rust port gap G3, `docs/hermitcrab-rust-port-audit.md` sec 2/3 item 1): purely
///   additive — `hc_parse_word`/`hc_parse_batch` and their existing wire format are completely
///   untouched. Adds `hc_parse_word_opts`/`hc_parse_batch_opts` (a `guess_root: i32` opt-in
///   surface for the P11 lexical-pattern guesser) plus their own distinct wire format/magic
///   (`buffer::encode_single_guess`/`encode_batch_guess`, decoded by `buffer::decode_guess`)
///   carrying a `guessed` bit per word and per analysis.
/// - `4`: no signature or layout changed. The per-word cap semantics did: a grammar handle's cap is
///   now a work cap (50,000,000 work steps; the analysis-attempt cap of 500,000 is gone), and
///   confirmation may spend one sixteenth more than the cap. A word can report `capped` where it
///   did not, and the reverse. Generation keeps its own 500,000 limit, set explicitly.
/// - `5`: the binary parse ABI is gone. `hc_parse_word`, `hc_parse_batch`, their `_opts` siblings,
///   `hc_generate_words` and `HcStr` are removed; `hc_service_open`, `hc_service_call` and `hc_service_free` replace
///   them, speaking the `pangloss.service` JSON contract.
/// - `6`: `hc_service_open` takes `sources_json` and `sources_len` after the grammar handle: one JSON object of sources,
///   `{"spellingMarks":[...]}`, held by the service. There is no other open call.
/// - `7`: the `hc_lexicon_*_json` calls are removed. A host adds a user's words through `hc_service_call`
///   (`lexicon` and `wordLists`) and lists classes with `inventory`.
/// - `8`: `hc_analyze_word_json` and `hc_generate_words_json` are removed. A host sends `parse` with `verdict` and
///   `generate` with `analysis` through `hc_service_call`.
/// - `9`: the `hc_classification_*` calls and `HcClassificationGuideHandle` are removed. A host sends
///   `classificationMatrix` and `classificationGuide` through `hc_service_call`.
pub const HC_ABI_VERSION: i32 = 9;

/// `hc_abi_version()` — the managed loader checks this before trusting the DLL.
#[no_mangle]
pub extern "C" fn hc_abi_version() -> i32 {
    HC_ABI_VERSION
}

#[cfg(test)]
mod tests {
    #[test]
    fn abi_version_is_exposed() {
        assert_eq!(super::hc_abi_version(), super::HC_ABI_VERSION);
    }
}
