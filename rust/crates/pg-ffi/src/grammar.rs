#![allow(clippy::print_stderr, clippy::disallowed_methods)]
//! Grammar handle: load, free, and the self-referential `Morpher` construction (plan §4.2).
//!
//! The handle is immutable and `Send + Sync` once built (compile-time-checked below): one
//! `hc_grammar_load` can back any number of concurrent `hc_parse_word` callers, or one internally
//! parallel `hc_parse_batch` call. **Safety contract the caller must uphold** (undocumentable in
//! the C signature itself, so stated here and in the crate docs): do not call `hc_grammar_free`
//! on a handle while any `hc_parse_word`/`hc_parse_batch` call using it is still in flight on
//! another thread. This is the same "read-only while shared, exclusive to free" contract as any
//! `Arc`-free C API; a future revision could enforce it with a refcount if FieldWorks needs it.

use pg_grammar::model::Grammar;
use pg_parse::Morpher;
use std::sync::Arc;
#[cfg(feature = "foma-tools")]
use std::sync::Mutex;

use crate::error::{
    clear_error, set_error, HcError, HC_ERR_GRAMMAR_LOAD, HC_ERR_NULL_ARG, HC_ERR_UTF8, HC_OK,
};

/// Opaque handle type in the C ABI (`typedef void* HcGrammarHandle;`). Actually a
/// `Box<GrammarHandle>` leaked via `Box::into_raw`; reclaimed by `hc_grammar_free`.
pub type HcGrammarHandle = *mut std::ffi::c_void;

/// The native ABI's per-word work cap (50,000,000 work steps) and generation limit: bounded by default
/// so a native host cannot trigger the unbounded-memory runaway (a prior session hit 55GB+ on an
/// uncapped Indonesian word) merely by loading a grammar and parsing. `hc_grammar_load` takes no cap
/// parameter, so a host that needs another budget needs a new ABI version.
///
/// `pub` so tests can build a plain in-process `pg_parse::Morpher` with the identical
/// configuration the FFI handle uses internally — the FFI-vs-in-process parity test needs both
/// sides run under the same budget, or a mismatch there (not an encoding bug) could
/// masquerade as one.
pub const DEFAULT_ANALYSIS_POLICY: pg_lexicon::AnalysisPolicy =
    pg_lexicon::AnalysisPolicy::native_abi_v1();
pub const DEFAULT_WORK_CAP: usize = DEFAULT_ANALYSIS_POLICY.work_cap;

fn native_v1_morpher(grammar: &'static Grammar) -> Morpher<'static> {
    Morpher::new(grammar, DEFAULT_ANALYSIS_POLICY.work_cap)
        .with_generation_cap(DEFAULT_ANALYSIS_POLICY.generation_cap)
}

#[cfg(feature = "foma-tools")]
struct FomaState {
    proposer: pg_foma_runtime::analyzer::FomaProposer,
    peeler: pg_foma_runtime::peel::ReduplicationPeeler,
    owners: Vec<Option<pg_foma_runtime::confirm::MorphemeOwner>>,
    /// Carried across every analyzer round trip rather than rebuilt, so nothing silently resets it.
    filter: pg_foma_runtime::candidate_filter::CandidateFilterSettings,
}

#[cfg(feature = "foma-tools")]
enum OfficialBackend {
    Foma(Box<FomaState>),
    MorpherFallback { diagnostic: String },
}

#[cfg(feature = "foma-tools")]
impl FomaState {
    fn new(grammar: &Grammar) -> Result<Self, String> {
        Ok(Self {
            proposer: pg_foma::analyzer::compile_proposer(grammar).map_err(|e| e.to_string())?,
            peeler: pg_foma_runtime::peel::ReduplicationPeeler::new(grammar),
            owners: pg_foma_runtime::confirm::build_morpheme_owners(grammar),
            filter: pg_foma_runtime::candidate_filter::CandidateFilterSettings::off(),
        })
    }
}

/// The boxed, self-owning grammar + pre-built `Morpher`.
///
/// `Morpher<'g>` borrows the `Grammar` it parses against; to store both in one heap allocation
/// behind an opaque C pointer, `grammar` is boxed first (a stable heap address that does not move
/// even if this outer struct is moved — only the `Box`'s pointer moves), and `morpher` holds a
/// `'static`-lifetime-erased reference into it, constructed once in `GrammarHandle::new` and
/// never re-pointed. This is sound because:
/// - the boxed `Grammar` is never mutated or moved out of this struct after construction, so its
///   heap address is stable for the handle's whole lifetime;
/// - `morpher` (declared first, so it drops first — see field order below) never outlives
///   `grammar`, since both live and die inside the same `Box<GrammarHandle>`; and
/// - `HcGrammarHandle` never exposes the `Grammar` reference or the `Morpher` separately, only
///   this struct as a single opaque unit.
pub(crate) struct GrammarHandle {
    /// Declared before `grammar` so it drops first. Neither type's `Drop` impl (there isn't one)
    /// dereferences the other, so this ordering isn't load-bearing for *this* struct today — but
    /// it is the correct discipline for a self-referential struct regardless, and keeps this
    /// sound if either type ever gains a `Drop` impl later.
    pub(crate) morpher: Morpher<'static>,
    pub(crate) runtime: pg_lexicon::SuppliedLexiconRuntime,
    /// The foma runtime needs mutable access while proposing, so calls briefly check the pieces out under a lock.
    #[cfg(feature = "foma-tools")]
    official_backend: Mutex<OfficialBackend>,
    #[cfg(all(test, feature = "foma-tools"))]
    force_next_foma_panic: std::sync::atomic::AtomicBool,
    /// Nonzero arms the confirming parser's per-word memory cap in tests, so a stopped confirmation is reachable on a tiny grammar.
    #[cfg(all(test, feature = "foma-tools"))]
    test_confirm_word_mem_cap: std::sync::atomic::AtomicUsize,
    /// Nonzero arms the confirming parser's work cap in tests, so a capped confirmation is reachable on a tiny grammar.
    #[cfg(all(test, feature = "foma-tools"))]
    test_confirm_work_cap: std::sync::atomic::AtomicUsize,
    #[cfg(all(test, not(target_arch = "wasm32")))]
    force_next_pool_build_failure: std::sync::atomic::AtomicBool,
    #[cfg(all(test, not(target_arch = "wasm32")))]
    pool_build_count: std::sync::atomic::AtomicUsize,
    pub(crate) grammar: Arc<Grammar>,
}

impl GrammarHandle {
    fn new(grammar: Grammar, grammar_source: &str) -> Box<GrammarHandle> {
        let grammar = Arc::new(grammar);
        // SAFETY: `grammar` is heap-allocated and never moved or mutated again after this point;
        // `morpher` (declared first) drops before `grammar` is freed, so the transmuted `'static`
        // lifetime only asserts that the referent outlives every use of `morpher`.
        let grammar_ref: &'static Grammar = unsafe { &*(grammar.as_ref() as *const Grammar) };
        let morpher = native_v1_morpher(grammar_ref);
        let runtime = pg_lexicon::SuppliedLexiconRuntime::with_policy(
            grammar.clone(),
            grammar_source,
            DEFAULT_ANALYSIS_POLICY,
        )
        .expect("a successfully loaded named grammar initializes its runtime");
        #[cfg(feature = "foma-tools")]
        let foma = FomaState::new(&grammar);
        #[cfg(feature = "foma-tools")]
        let official_backend = match foma {
            Ok(state) => OfficialBackend::Foma(Box::new(state)),
            Err(diagnostic) => OfficialBackend::MorpherFallback { diagnostic },
        };
        Box::new(GrammarHandle {
            morpher,
            runtime,
            #[cfg(feature = "foma-tools")]
            official_backend: Mutex::new(official_backend),
            #[cfg(all(test, feature = "foma-tools"))]
            force_next_foma_panic: std::sync::atomic::AtomicBool::new(false),
            #[cfg(all(test, feature = "foma-tools"))]
            test_confirm_word_mem_cap: std::sync::atomic::AtomicUsize::new(0),
            #[cfg(all(test, feature = "foma-tools"))]
            test_confirm_work_cap: std::sync::atomic::AtomicUsize::new(0),
            #[cfg(all(test, not(target_arch = "wasm32")))]
            force_next_pool_build_failure: std::sync::atomic::AtomicBool::new(false),
            #[cfg(all(test, not(target_arch = "wasm32")))]
            pool_build_count: std::sync::atomic::AtomicUsize::new(0),
            grammar,
        })
    }

    #[cfg(all(test, feature = "foma-tools"))]
    fn new_with_foma_result(
        grammar: Grammar,
        grammar_source: &str,
        foma: Result<FomaState, String>,
    ) -> Box<GrammarHandle> {
        let grammar = Arc::new(grammar);
        // SAFETY: identical ownership/lifetime argument to `new` above.
        let grammar_ref: &'static Grammar = unsafe { &*(grammar.as_ref() as *const Grammar) };
        let morpher = native_v1_morpher(grammar_ref);
        let runtime = pg_lexicon::SuppliedLexiconRuntime::with_policy(
            grammar.clone(),
            grammar_source,
            DEFAULT_ANALYSIS_POLICY,
        )
        .expect("a successfully loaded named grammar initializes its runtime");
        Self::new_with_foma_result_inner(grammar, morpher, runtime, foma)
    }

    #[cfg(all(test, feature = "foma-tools"))]
    fn new_with_foma_result_inner(
        grammar: Arc<Grammar>,
        morpher: Morpher<'static>,
        runtime: pg_lexicon::SuppliedLexiconRuntime,
        foma: Result<FomaState, String>,
    ) -> Box<GrammarHandle> {
        let official_backend = match foma {
            Ok(state) => OfficialBackend::Foma(Box::new(state)),
            Err(diagnostic) => OfficialBackend::MorpherFallback { diagnostic },
        };
        Box::new(GrammarHandle {
            morpher,
            runtime,
            official_backend: Mutex::new(official_backend),
            #[cfg(all(test, feature = "foma-tools"))]
            force_next_foma_panic: std::sync::atomic::AtomicBool::new(false),
            #[cfg(all(test, feature = "foma-tools"))]
            test_confirm_word_mem_cap: std::sync::atomic::AtomicUsize::new(0),
            #[cfg(all(test, feature = "foma-tools"))]
            test_confirm_work_cap: std::sync::atomic::AtomicUsize::new(0),
            #[cfg(all(test, not(target_arch = "wasm32")))]
            force_next_pool_build_failure: std::sync::atomic::AtomicBool::new(false),
            #[cfg(all(test, not(target_arch = "wasm32")))]
            pool_build_count: std::sync::atomic::AtomicUsize::new(0),
            grammar,
        })
    }

    /// `guess_fallback` is forwarded verbatim to `pg_lexicon::SuppliedLexiconRuntime::analyze_word_opts`
    /// — `false` for `hc_parse_word`/`hc_parse_batch` (their wire format has no `guessed` bit, so a
    /// guess must never come back unmarked, see `pg-lexicon::analysis`'s own doc), `true` for
    /// `hc_analyze_word_json` (which already carries `guessed` honestly at both word and analysis
    /// level, so it keeps the pre-existing retry-on behavior explicitly rather than losing it as a
    /// side effect of the default flip).
    #[cfg(not(feature = "foma-tools"))]
    pub(crate) fn analyze_word(
        &self,
        word: &str,
        guess_fallback: bool,
    ) -> pg_lexicon::UnifiedAnalysis {
        self.runtime.analyze_word_opts(word, None, guess_fallback)
    }

    #[cfg(feature = "foma-tools")]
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
                &self.grammar,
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
                *backend = match FomaState::new(&self.grammar) {
                    Ok(state) => OfficialBackend::Foma(Box::new(state)),
                    Err(diagnostic) => OfficialBackend::MorpherFallback { diagnostic },
                };
                drop(backend);
                std::panic::resume_unwind(payload)
            }
        }
    }

    /// Analyze a batch while holding the mutable foma backend lock only for serialized proposal.
    /// Confirmation (the dominant official cost) and overlay union run outside that lock with the
    /// caller's requested parallelism.
    #[cfg(feature = "foma-tools")]
    pub(crate) fn analyze_words(
        &self,
        words: &[String],
        max_threads: usize,
        guess_fallback: bool,
    ) -> Result<Vec<(pg_lexicon::UnifiedAnalysis, std::time::Duration)>, ()> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.analyze_words_native(words, max_threads, guess_fallback)
        }
        #[cfg(target_arch = "wasm32")]
        {
            self.analyze_words_wasm(words, max_threads, guess_fallback)
        }
    }
    #[cfg(not(feature = "foma-tools"))]
    pub(crate) fn analyze_words(
        &self,
        words: &[String],
        max_threads: usize,
        guess_fallback: bool,
    ) -> Result<Vec<(pg_lexicon::UnifiedAnalysis, std::time::Duration)>, ()> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            for word in words {
                pg_parse::batch::test_panic_if_requested(word);
            }
            let pool = self.build_batch_pool(max_threads)?;
            Ok(self.analyze_words_without_official(words, &pool, guess_fallback))
        }
        #[cfg(target_arch = "wasm32")]
        {
            Ok(words
                .iter()
                .map(|word| {
                    (
                        self.runtime.analyze_word_opts(word, None, guess_fallback),
                        std::time::Duration::ZERO,
                    )
                })
                .collect())
        }
    }
    #[cfg(all(feature = "foma-tools", not(target_arch = "wasm32")))]
    fn analyze_words_native(
        &self,
        words: &[String],
        max_threads: usize,
        guess_fallback: bool,
    ) -> Result<Vec<(pg_lexicon::UnifiedAnalysis, std::time::Duration)>, ()> {
        for word in words {
            pg_parse::batch::test_panic_if_requested(word);
        }
        let pool = self.build_batch_pool(max_threads)?;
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
        let (proposed, owners) = match checked_out {
            OfficialBackend::MorpherFallback { diagnostic } => {
                *backend = OfficialBackend::MorpherFallback { diagnostic };
                drop(backend);
                return Ok(self.analyze_words_without_official(words, &pool, guess_fallback));
            }
            OfficialBackend::Foma(state) => {
                let state = *state;
                let attempted = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    self.test_panic_if_requested();
                    let mut analyzer = pg_foma_runtime::composite::FomaAnalyzer::from_cached(
                        &self.grammar,
                        state.proposer,
                        state.peeler,
                        state.owners,
                        state.filter,
                    );
                    let proposed = analyzer.propose_words(words);
                    let (proposer, peeler, owners, filter) = analyzer.into_parts();
                    (proposed, proposer, peeler, owners, filter)
                }));
                match attempted {
                    Ok((proposed, proposer, peeler, owners, filter)) => {
                        let confirm_owners = owners.clone();
                        *backend = OfficialBackend::Foma(Box::new(FomaState {
                            proposer,
                            peeler,
                            owners,
                            filter,
                        }));
                        drop(backend);
                        (proposed, confirm_owners)
                    }
                    Err(payload) => {
                        *backend = match FomaState::new(&self.grammar) {
                            Ok(state) => OfficialBackend::Foma(Box::new(state)),
                            Err(diagnostic) => OfficialBackend::MorpherFallback { diagnostic },
                        };
                        drop(backend);
                        std::panic::resume_unwind(payload)
                    }
                }
            }
        };
        #[cfg(not(target_arch = "wasm32"))]
        let official = pg_foma_runtime::composite::confirm_proposed_words_in_pool_with_morpher(
            &self.grammar,
            &owners,
            words,
            proposed,
            &pool,
            &self.confirming_morpher(),
        );
        #[cfg(target_arch = "wasm32")]
        let official = pg_foma_runtime::composite::confirm_proposed_words(
            &self.grammar,
            &owners,
            words,
            proposed,
            max_threads,
        );
        Ok(self.union_official_batch(words, official, &pool, guess_fallback))
    }

    #[cfg(all(feature = "foma-tools", target_arch = "wasm32"))]
    fn analyze_words_wasm(
        &self,
        words: &[String],
        max_threads: usize,
        guess_fallback: bool,
    ) -> Result<Vec<(pg_lexicon::UnifiedAnalysis, std::time::Duration)>, ()> {
        for word in words {
            pg_parse::batch::test_panic_if_requested(word);
        }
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
        let (proposed, owners) = match checked_out {
            OfficialBackend::MorpherFallback { diagnostic } => {
                *backend = OfficialBackend::MorpherFallback { diagnostic };
                drop(backend);
                return Ok(words
                    .iter()
                    .map(|word| {
                        (
                            self.runtime.analyze_word_opts(word, None, guess_fallback),
                            std::time::Duration::ZERO,
                        )
                    })
                    .collect());
            }
            OfficialBackend::Foma(state) => {
                let state = *state;
                let attempted = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    self.test_panic_if_requested();
                    let mut analyzer = pg_foma_runtime::composite::FomaAnalyzer::from_cached(
                        &self.grammar,
                        state.proposer,
                        state.peeler,
                        state.owners,
                        state.filter,
                    );
                    let proposed = analyzer.propose_words(words);
                    let (proposer, peeler, owners, filter) = analyzer.into_parts();
                    (proposed, proposer, peeler, owners, filter)
                }));
                match attempted {
                    Ok((proposed, proposer, peeler, owners, filter)) => {
                        let confirm_owners = owners.clone();
                        *backend = OfficialBackend::Foma(Box::new(FomaState {
                            proposer,
                            peeler,
                            owners,
                            filter,
                        }));
                        drop(backend);
                        (proposed, confirm_owners)
                    }
                    Err(payload) => {
                        *backend = match FomaState::new(&self.grammar) {
                            Ok(state) => OfficialBackend::Foma(Box::new(state)),
                            Err(diagnostic) => OfficialBackend::MorpherFallback { diagnostic },
                        };
                        drop(backend);
                        std::panic::resume_unwind(payload)
                    }
                }
            }
        };
        let official = pg_foma_runtime::composite::confirm_proposed_words(
            &self.grammar,
            &owners,
            words,
            proposed,
            max_threads,
        );
        Ok(words
            .iter()
            .zip(official)
            .map(|(word, (outcome, elapsed))| {
                let unified = self.runtime.analyze_word_opts(
                    word,
                    Some(pg_lexicon::OfficialOutcome {
                        analyses: outcome.analyses,
                        structured: outcome.structured,
                        candidates_generated: outcome.candidates_generated,
                        confirmation_stop: outcome.confirmation_stop,
                    }),
                    guess_fallback,
                );
                (unified, elapsed)
            })
            .collect())
    }
    #[cfg(all(test, feature = "foma-tools", not(target_arch = "wasm32")))]
    fn analyze_words_with_confirmation_concurrency_probe(
        &self,
        words: &[String],
        max_threads: usize,
        guess_fallback: bool,
    ) -> Result<
        (
            Vec<(pg_lexicon::UnifiedAnalysis, std::time::Duration)>,
            pg_foma_runtime::composite::test_confirmation_concurrency::Probe,
        ),
        (),
    > {
        for word in words {
            pg_parse::batch::test_panic_if_requested(word);
        }
        let pool = self.build_batch_pool(max_threads)?;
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
        let (proposed, owners, probe) = match checked_out {
            OfficialBackend::MorpherFallback { diagnostic } => {
                *backend = OfficialBackend::MorpherFallback { diagnostic };
                drop(backend);
                return Err(());
            }
            OfficialBackend::Foma(state) => {
                let state = *state;
                let attempted = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    self.test_panic_if_requested();
                    let mut analyzer = pg_foma_runtime::composite::FomaAnalyzer::from_cached(
                        &self.grammar,
                        state.proposer,
                        state.peeler,
                        state.owners,
                        state.filter,
                    );
                    let probe = analyzer.arm_confirmation_concurrency_probe();
                    let proposed = analyzer.propose_words(words);
                    let (proposer, peeler, owners, filter) = analyzer.into_parts();
                    (proposed, proposer, peeler, owners, filter, probe)
                }));
                match attempted {
                    Ok((proposed, proposer, peeler, owners, filter, probe)) => {
                        let confirm_owners = owners.clone();
                        *backend = OfficialBackend::Foma(Box::new(FomaState {
                            proposer,
                            peeler,
                            owners,
                            filter,
                        }));
                        drop(backend);
                        (proposed, confirm_owners, probe)
                    }
                    Err(payload) => {
                        *backend = match FomaState::new(&self.grammar) {
                            Ok(state) => OfficialBackend::Foma(Box::new(state)),
                            Err(diagnostic) => OfficialBackend::MorpherFallback { diagnostic },
                        };
                        drop(backend);
                        std::panic::resume_unwind(payload)
                    }
                }
            }
        };
        let official = pg_foma_runtime::composite::confirm_proposed_words_in_pool_with_probe(
            &self.grammar,
            &owners,
            words,
            proposed,
            &pool,
            Some(&probe),
        );
        Ok((
            self.union_official_batch(words, official, &pool, guess_fallback),
            probe,
        ))
    }
    #[cfg(not(target_arch = "wasm32"))]
    fn build_batch_pool(&self, max_threads: usize) -> Result<rayon::ThreadPool, ()> {
        #[cfg(test)]
        if self
            .force_next_pool_build_failure
            .swap(false, std::sync::atomic::Ordering::SeqCst)
        {
            return Err(());
        }
        let mut builder = rayon::ThreadPoolBuilder::new().stack_size(1 << 30);
        if max_threads > 0 {
            builder = builder.num_threads(max_threads);
        }
        let pool = builder.build().map_err(|_| ())?;
        #[cfg(test)]
        self.pool_build_count
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(pool)
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn analyze_words_without_official(
        &self,
        words: &[String],
        pool: &rayon::ThreadPool,
        guess_fallback: bool,
    ) -> Vec<(pg_lexicon::UnifiedAnalysis, std::time::Duration)> {
        self.parallel_map(words, pool, |word| {
            let started = std::time::Instant::now();
            let outcome = self.runtime.analyze_word_opts(word, None, guess_fallback);
            (outcome, started.elapsed())
        })
    }

    #[cfg(all(feature = "foma-tools", not(target_arch = "wasm32")))]
    fn union_official_batch(
        &self,
        words: &[String],
        official: Vec<(pg_foma_runtime::composite::FomaOutcome, std::time::Duration)>,
        pool: &rayon::ThreadPool,
        guess_fallback: bool,
    ) -> Vec<(pg_lexicon::UnifiedAnalysis, std::time::Duration)> {
        let inputs: Vec<_> = words.iter().zip(official).collect();
        self.parallel_map(&inputs, pool, |(word, (outcome, elapsed))| {
            let started = std::time::Instant::now();
            let unified = self.runtime.analyze_word_opts(
                word,
                Some(pg_lexicon::OfficialOutcome {
                    analyses: outcome.analyses.clone(),
                    structured: outcome.structured.clone(),
                    candidates_generated: outcome.candidates_generated,
                    confirmation_stop: outcome.confirmation_stop,
                }),
                guess_fallback,
            );
            (unified, *elapsed + started.elapsed())
        })
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn parallel_map<T: Sync, R: Send>(
        &self,
        inputs: &[T],
        pool: &rayon::ThreadPool,
        operation: impl Fn(&T) -> R + Sync + Send,
    ) -> Vec<R> {
        use rayon::prelude::*;
        pool.install(|| inputs.par_iter().map(operation).collect())
    }

    #[cfg(all(test, feature = "foma-tools"))]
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

    #[cfg(all(test, feature = "foma-tools"))]
    fn force_next_foma_panic(&self) {
        self.force_next_foma_panic
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }

    #[cfg(all(test, not(target_arch = "wasm32")))]
    fn force_next_pool_build_failure_for_test(&self) {
        self.force_next_pool_build_failure
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }

    #[cfg(all(test, not(target_arch = "wasm32")))]
    fn pool_build_count_for_test(&self) -> usize {
        self.pool_build_count
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    /// The grammar-wide confirming parser every official analysis uses, bounded by the native ABI's work and memory caps; tests may arm tighter ones.
    #[cfg(feature = "foma-tools")]
    fn confirming_morpher(&self) -> Morpher<'_> {
        let policy = DEFAULT_ANALYSIS_POLICY;
        #[allow(unused_mut)]
        let mut work_cap = policy.work_cap;
        #[allow(unused_mut)]
        let mut word_mem_cap = policy.word_mem_cap;
        #[cfg(test)]
        {
            let armed = self
                .test_confirm_work_cap
                .load(std::sync::atomic::Ordering::SeqCst);
            if armed != 0 {
                work_cap = armed;
            }
            let armed = self
                .test_confirm_word_mem_cap
                .load(std::sync::atomic::Ordering::SeqCst);
            if armed != 0 {
                word_mem_cap = Some(armed);
            }
        }
        Morpher::new(&self.grammar, work_cap).with_word_mem_cap(word_mem_cap)
    }

    #[cfg(all(test, feature = "foma-tools"))]
    fn arm_confirm_work_cap(&self, cap: usize) {
        self.test_confirm_work_cap
            .store(cap, std::sync::atomic::Ordering::SeqCst);
    }

    #[cfg(all(test, feature = "foma-tools"))]
    fn arm_confirm_word_mem_cap(&self, cap: usize) {
        self.test_confirm_word_mem_cap
            .store(cap, std::sync::atomic::Ordering::SeqCst);
    }

    #[cfg(feature = "foma-tools")]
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
        let grammar = pg_grammar::load(xml)
            .map_err(|e| (HC_ERR_GRAMMAR_LOAD, format!("hc_grammar_load: {e}")))?;
        Ok(GrammarHandle::new(grammar, xml))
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
