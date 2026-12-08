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
#[cfg(feature = "old-fst")]
use pg_parse::Morpher;
use pg_service::Session;
use std::sync::Arc;
#[cfg(feature = "old-fst")]
use std::sync::Mutex;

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

#[cfg(feature = "old-fst")]
struct FomaState {
    proposer: pg_foma_runtime::analyzer::FomaProposer,
    peeler: pg_foma_runtime::peel::ReduplicationPeeler,
    owners: Vec<Option<pg_foma_runtime::confirm::MorphemeOwner>>,
    /// Carried across every analyzer round trip rather than rebuilt, so nothing silently resets it.
    filter: pg_foma_runtime::candidate_filter::CandidateFilterSettings,
}

#[cfg(feature = "old-fst")]
enum OfficialBackend {
    Foma(Box<FomaState>),
    MorpherFallback { diagnostic: String },
}

#[cfg(feature = "old-fst")]
impl FomaState {
    fn new(grammar: &Arc<Grammar>) -> Result<Self, String> {
        Ok(Self {
            proposer: pg_foma::analyzer::compile_proposer(grammar).map_err(|e| e.to_string())?,
            peeler: pg_foma_runtime::peel::ReduplicationPeeler::new(grammar),
            owners: pg_foma_runtime::confirm::build_morpheme_owners(grammar),
            filter: pg_foma_runtime::candidate_filter::CandidateFilterSettings::off(),
        })
    }
}

/// The boxed handle: one shared session (grammar, parser, identity) and the supplied-lexicon runtime over the same grammar.
///
/// The handle is immutable and `Send + Sync`; a service opened on it holds its own `Arc` of the session, so the grammar
/// may be freed while a service is still open.
pub(crate) struct GrammarHandle {
    pub(crate) session: Arc<Session>,
    pub(crate) runtime: pg_lexicon::SuppliedLexiconRuntime,
    /// The foma runtime needs mutable access while proposing, so calls briefly check the pieces out under a lock.
    #[cfg(feature = "old-fst")]
    official_backend: Mutex<OfficialBackend>,
    #[cfg(all(test, feature = "old-fst"))]
    force_next_foma_panic: std::sync::atomic::AtomicBool,
    /// Nonzero arms the confirming parser's per-word memory cap in tests, so a stopped confirmation is reachable on a tiny grammar.
    #[cfg(all(test, feature = "old-fst"))]
    test_confirm_word_mem_cap: std::sync::atomic::AtomicUsize,
    /// Nonzero arms the confirming parser's work cap in tests, so a capped confirmation is reachable on a tiny grammar.
    #[cfg(all(test, feature = "old-fst"))]
    test_confirm_work_cap: std::sync::atomic::AtomicUsize,
}

impl GrammarHandle {
    fn new(xml: &str) -> Result<Box<GrammarHandle>, String> {
        let session =
            Arc::new(Session::open_hc_xml(xml, ENGINE_CONFIG).map_err(|e| e.to_string())?);
        session.check_loadable()?;
        let runtime = pg_lexicon::SuppliedLexiconRuntime::with_policy(
            Arc::clone(session.grammar_arc()),
            xml,
            *session.config(),
        )
        .expect("a successfully loaded named grammar initializes its runtime");
        #[cfg(feature = "old-fst")]
        let official_backend = match FomaState::new(session.grammar_arc()) {
            Ok(state) => OfficialBackend::Foma(Box::new(state)),
            Err(diagnostic) => OfficialBackend::MorpherFallback { diagnostic },
        };
        Ok(Box::new(GrammarHandle {
            session,
            runtime,
            #[cfg(feature = "old-fst")]
            official_backend: Mutex::new(official_backend),
            #[cfg(all(test, feature = "old-fst"))]
            force_next_foma_panic: std::sync::atomic::AtomicBool::new(false),
            #[cfg(all(test, feature = "old-fst"))]
            test_confirm_word_mem_cap: std::sync::atomic::AtomicUsize::new(0),
            #[cfg(all(test, feature = "old-fst"))]
            test_confirm_work_cap: std::sync::atomic::AtomicUsize::new(0),
        }))
    }

    pub(crate) fn grammar(&self) -> &Arc<Grammar> {
        self.session.grammar_arc()
    }

    #[cfg(all(test, feature = "old-fst"))]
    fn new_with_foma_result(xml: &str, foma: Result<FomaState, String>) -> Box<GrammarHandle> {
        let mut handle = Self::new(xml).expect("the test grammar loads");
        let official_backend = match foma {
            Ok(state) => OfficialBackend::Foma(Box::new(state)),
            Err(diagnostic) => OfficialBackend::MorpherFallback { diagnostic },
        };
        handle.official_backend = Mutex::new(official_backend);
        handle
    }

    /// `guess_fallback` is forwarded verbatim to `pg_lexicon::SuppliedLexiconRuntime::analyze_word_opts`
    /// — `false` for `hc_parse_word`/`hc_parse_batch` (their wire format has no `guessed` bit, so a
    /// guess must never come back unmarked, see `pg-lexicon::analysis`'s own doc), `true` for
    /// `hc_analyze_word_json` (which already carries `guessed` honestly at both word and analysis
    /// level, so it keeps the pre-existing retry-on behavior explicitly rather than losing it as a
    /// side effect of the default flip).
    #[cfg(not(feature = "old-fst"))]
    pub(crate) fn analyze_word(
        &self,
        word: &str,
        guess_fallback: bool,
    ) -> pg_lexicon::UnifiedAnalysis {
        self.runtime.analyze_word_opts(word, None, guess_fallback)
    }

    #[cfg(feature = "old-fst")]
    pub(crate) fn analyze_word(
        &self,
        word: &str,
        guess_fallback: bool,
    ) -> pg_lexicon::UnifiedAnalysis {
        let mut backend = self
            .official_backend
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let checked_out = std::mem::replace(
            &mut *backend,
            OfficialBackend::MorpherFallback {
                diagnostic: "foma state temporarily checked out".into(),
            },
        );
        let state = match checked_out {
            OfficialBackend::Foma(state) => *state,
            OfficialBackend::MorpherFallback { diagnostic } => {
                *backend = OfficialBackend::MorpherFallback { diagnostic };
                drop(backend);
                // `None` deliberately selects the unified runtime's authoritative grammar Morpher, not an overlay-only path.
                return self.runtime.analyze_word_opts(word, None, guess_fallback);
            }
        };
        let attempted = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.test_panic_if_requested();
            let mut analyzer = pg_foma_runtime::composite::FomaAnalyzer::from_cached_with_morpher(
                self.grammar(),
                state.proposer,
                state.peeler,
                state.owners,
                self.confirming_morpher(),
                state.filter,
            );
            let outcome = analyzer.analyze_word_budgeted(
                word,
                &pg_foma_runtime::compose_budget::ApplyBudget::unbounded(),
            );
            let (proposer, peeler, owners, filter) = analyzer.into_parts();
            let official = match outcome {
                pg_foma_runtime::composite::FomaApplyOutcome::Complete(outcome) => {
                    pg_lexicon::OfficialOutcome {
                        analyses: outcome.analyses,
                        structured: outcome.structured,
                        candidates_generated: outcome.candidates_generated,
                        confirmation_stop: outcome.confirmation_stop,
                    }
                }
                pg_foma_runtime::composite::FomaApplyOutcome::Incomplete { dimension, .. } => {
                    pg_lexicon::OfficialOutcome {
                        analyses: Vec::new(),
                        structured: Vec::new(),
                        candidates_generated: 0,
                        confirmation_stop: match dimension {
                            pg_foma_runtime::compose_budget::ApplyDimension::Confirmation(stop) => {
                                stop
                            }
                            // An unbounded budget trips only the stem bound; the host sees it as the generic cap.
                            _ => pg_parse::StopReasons {
                                capped: true,
                                ..Default::default()
                            },
                        },
                    }
                }
            };
            (
                official,
                FomaState {
                    proposer,
                    peeler,
                    owners,
                    filter,
                },
            )
        }));
        match attempted {
            Ok((official, state)) => {
                *backend = OfficialBackend::Foma(Box::new(state));
                drop(backend);
                self.runtime
                    .analyze_word_opts(word, Some(official), guess_fallback)
            }
            Err(payload) => {
                *backend = match FomaState::new(self.grammar()) {
                    Ok(state) => OfficialBackend::Foma(Box::new(state)),
                    Err(diagnostic) => OfficialBackend::MorpherFallback { diagnostic },
                };
                drop(backend);
                std::panic::resume_unwind(payload)
            }
        }
    }

    #[cfg(all(test, feature = "old-fst"))]
    fn backend_kind(&self) -> &'static str {
        match &*self
            .official_backend
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
        {
            OfficialBackend::Foma(_) => "foma",
            OfficialBackend::MorpherFallback { diagnostic } => {
                assert!(!diagnostic.is_empty());
                "morpherFallback"
            }
        }
    }

    #[cfg(all(test, feature = "old-fst"))]
    fn force_next_foma_panic(&self) {
        self.force_next_foma_panic
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }

    /// The grammar-wide confirming parser every official analysis uses, bounded by the native ABI's work and memory caps; tests may arm tighter ones.
    #[cfg(feature = "old-fst")]
    fn confirming_morpher(&self) -> Morpher {
        #[allow(unused_mut)]
        let mut config = ENGINE_CONFIG;
        #[cfg(test)]
        {
            let armed = self
                .test_confirm_work_cap
                .load(std::sync::atomic::Ordering::SeqCst);
            if armed != 0 {
                config = config.with_work_cap(armed);
            }
            let armed = self
                .test_confirm_word_mem_cap
                .load(std::sync::atomic::Ordering::SeqCst);
            if armed != 0 {
                config = config.with_word_mem_cap(Some(armed));
            }
        }
        config.build(Arc::clone(self.grammar()))
    }

    #[cfg(all(test, feature = "old-fst"))]
    fn arm_confirm_work_cap(&self, cap: usize) {
        self.test_confirm_work_cap
            .store(cap, std::sync::atomic::Ordering::SeqCst);
    }

    #[cfg(all(test, feature = "old-fst"))]
    fn arm_confirm_word_mem_cap(&self, cap: usize) {
        self.test_confirm_word_mem_cap
            .store(cap, std::sync::atomic::Ordering::SeqCst);
    }

    #[cfg(feature = "old-fst")]
    fn test_panic_if_requested(&self) {
        #[cfg(test)]
        if self
            .force_next_foma_panic
            .swap(false, std::sync::atomic::Ordering::SeqCst)
        {
            panic!("forced native foma analyzer panic");
        }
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
