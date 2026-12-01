#![allow(clippy::print_stderr, clippy::disallowed_methods)]
//! `FomaAnalyzer`: the public
//! product API tying `crate::analyzer::FomaProposer` (propose), `crate::peel::ReduplicationPeeler`
//! (the redup peel), and `crate::confirm` (verify + multiplicity recovery) into one `analyze_word` call
//! whose output shape mirrors `pg_parse::ParseOutcome`'s essentials — `analyses`/`structured`,
//! parallel by index, `pg-parse/src/morpher.rs:79-120` — plus diagnostics.
//!
//! Pipeline: `propose(word)` UNION `peel_candidates(word, propose)`, deduped by
//! `(morphemes, root_index)` (allomorph IDs are NOT part of candidate identity), then
//! `confirm_all` on each surviving candidate, concatenating every match. Over-generation is pruned
//! silently by `confirm_all` (candidates that don't re-derive under restricted search simply
//! contribute zero matches); under-generation would be a recall bug in `propose`/`peel_candidates`
//! themselves, already gated elsewhere.

use std::borrow::Cow;
use std::time::Duration;

#[cfg(not(target_arch = "wasm32"))]
use rayon::prelude::*;

use pg_grammar::model::Grammar;
use pg_parse::{Morpher, WordAnalysis};

use crate::analyzer::{FomaProposer, ProposalCounts, ProposalDiagnostics};
use crate::candidate_filter::legacy;
use crate::candidate_filter::model::ProposedCandidate;
use crate::candidate_filter::report::{
    BoundedDeathLedger, CandidateDeath, FilterTraceSink, PassEvent, RetainedCandidateSink,
};
use crate::candidate_filter::shadow::{self, CandidateFilterSettings, FilterShadowReport};
use crate::compose_budget::{
    ApplyBudget, ApplyDimension, ApplyOutcome, ComposeBudget, ComposeError,
};
use crate::confirm::{self, MorphemeOwner};
use crate::peel::ReduplicationPeeler;
use crate::tags::Candidate;
use crate::word_timer;

/// Serialized proposal result detached from the mutable foma apply handle.
pub struct ProposedWord {
    candidates: Vec<Candidate>,
    peel_used: bool,
    /// See `FomaOutcome::peel_chain_depth_error`'s own doc.
    peel_chain_depth_error: Option<ComposeError>,
    propose_elapsed: Duration,
    /// Carried from the proposing analyzer, since detached confirmation has none in scope.
    filter: CandidateFilterSettings,
}

impl ProposedWord {
    /// The deduped candidates this word was proposed for, in the order confirmation will see them.
    pub fn candidates(&self) -> &[Candidate] {
        &self.candidates
    }
}

type ConfirmedBuckets = Vec<Vec<(WordAnalysis, String, String)>>;
type TimedConfirmedBuckets = (ConfirmedBuckets, pg_parse::StopReasons, Duration);

/// `Ok` payload of `FomaAnalyzer::propose_candidates_with_diagnostics_budgeted`: the deduped
/// candidate set plus peel/diagnostics bookkeeping.
#[doc(hidden)]
pub type ProposeCandidatesOk = (
    Vec<Candidate>,
    bool,
    Option<ComposeError>,
    ProposalDiagnostics,
    usize,
);
/// `Err` payload of `FomaAnalyzer::propose_candidates_with_diagnostics_budgeted`: which budget
/// dimension tripped, the measured value/limit, and diagnostics for the measured prefix.
#[doc(hidden)]
pub type ProposeCandidatesErr = (ApplyDimension, usize, usize, ProposalDiagnostics, usize);

#[cfg(all(feature = "test-concurrency-hook", not(target_arch = "wasm32")))]
#[doc(hidden)]
pub mod test_confirmation_concurrency {
    use std::sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc, Barrier,
    };

    #[derive(Clone)]
    pub struct Probe {
        state: Arc<State>,
    }

    struct State {
        active: AtomicUsize,
        max_active: AtomicUsize,
        rendezvous: Barrier,
        arrivals: AtomicUsize,
        rendezvous_enabled: AtomicBool,
    }

    impl Probe {
        pub(super) fn new() -> Self {
            Self {
                state: Arc::new(State {
                    active: AtomicUsize::new(0),
                    max_active: AtomicUsize::new(0),
                    rendezvous: Barrier::new(2),
                    arrivals: AtomicUsize::new(0),
                    rendezvous_enabled: AtomicBool::new(false),
                }),
            }
        }

        pub(super) fn prepare(&self, possible_concurrency: usize) {
            self.state.active.store(0, Ordering::SeqCst);
            self.state.max_active.store(0, Ordering::SeqCst);
            self.state.arrivals.store(0, Ordering::SeqCst);
            self.state
                .rendezvous_enabled
                .store(possible_concurrency > 1, Ordering::SeqCst);
        }

        pub fn max_active(&self) -> usize {
            self.state.max_active.load(Ordering::SeqCst)
        }
    }

    pub(super) struct Guard(Arc<State>);
    impl Guard {
        pub(super) fn enter(probe: &Probe) -> Self {
            let state = Arc::clone(&probe.state);
            let active = state.active.fetch_add(1, Ordering::SeqCst) + 1;
            state.max_active.fetch_max(active, Ordering::SeqCst);
            if state.rendezvous_enabled.load(Ordering::SeqCst)
                && state.arrivals.fetch_add(1, Ordering::SeqCst) < 2
            {
                state.rendezvous.wait();
            }
            Self(state)
        }
    }
    impl Drop for Guard {
        fn drop(&mut self) {
            self.0.active.fetch_sub(1, Ordering::SeqCst);
        }
    }
}

/// The outcome of `FomaAnalyzer::analyze_word` — the `pg_parse::ParseOutcome`-compatible shape
/// (`analyses`/`structured`), plus diagnostics the propose/confirm gate's numbers come from:
/// how many distinct candidates were proposed before confirm, how many survived confirm, and
/// whether the reduplication peel contributed any candidate for this particular word.
pub struct FomaOutcome {
    /// `(morpheme-join, surface)` pairs, one per confirmed analysis — parallel to `structured` by
    /// index, exactly like `pg_parse::ParseOutcome::analyses`/`structured`.
    pub analyses: Vec<(String, String)>,
    pub structured: Vec<WordAnalysis>,
    /// Distinct `(morphemes, root_index)` candidates offered to confirm (propose UNION peel,
    /// deduped) — the over-generation half of the propose/confirm gate's headline number.
    pub candidates_generated: usize,
    /// `structured.len()` — kept as its own field (rather than making callers re-derive it) since
    /// it is the OTHER half of the same headline number (candidates_generated vs confirmed).
    pub confirmed: usize,
    /// Which limits stopped the confirming parser (work, time, memory, capture, shape). When any is set, `analyses` is at best a prefix (the plain and batch paths return none) and every consumer must treat the word as incomplete, not as having no analyses.
    pub confirmation_stop: pg_parse::StopReasons,
    /// Whether `crate::peel::ReduplicationPeeler::peel_candidates` returned at least one
    /// candidate for this word (regardless of whether it survived the union dedup against
    /// `propose`'s own output) — the redup gate's own diagnostic ("redup words
    /// round-trip"). `false` whenever `Self::peel_chain_depth_error` is `Some` too (a refused
    /// peel contributes zero candidates for this word).
    pub peel_used: bool,
    /// `Some` iff `crate::peel::ReduplicationPeeler::peel_candidates` returned
    /// `crate::compose_budget::ComposeError::ChainDepthExceeded` for this word (see
    /// `crate::peel`'s own module doc) — a genuinely deep nested-reduplication chain exceeded the
    /// configured `chain_depth_cap` field. This word's
    /// `analyses`/`structured`/`candidates_generated` still reflect whatever `propose` (the FST
    /// proposer alone, unaffected) found on its own; the peel's own contribution for this word was
    /// refused rather than silently dropped, and this field is the typed, honest record of that —
    /// never surfaced as a panic or a silent recall gap. `None` (the overwhelming common case,
    /// including every grammar with `chain_depth_cap` unconfigured — production's default) means
    /// the peel completed normally, whether or not it found anything.
    pub peel_chain_depth_error: Option<ComposeError>,
}

/// Opt-in runtime measurements for the exact proposal/peel/confirm pipeline used by
/// `FomaAnalyzer::analyze_word_with_diagnostics`. Proposal counters are summed across the direct
/// word proposal and every root proposal requested by reduplication peeling.
#[derive(Clone, Debug, Default)]
pub struct FomaWordDiagnostics {
    pub proposal: ProposalDiagnostics,
    pub proposal_calls: usize,
    pub confirm_batch_calls: usize,
    pub confirmation_groups: usize,
    pub confirmation_calls: usize,
    /// Full-HC oracle work steps consumed confirming this word -- see
    /// `confirm::ConfirmBatchDiagnostics::confirmation_work` for why this, and not the call count,
    /// is the unit worth ranking candidates on.
    pub confirmation_work: usize,
    /// At least one restricted confirmation search stopped without a complete result.
    pub confirmation_incomplete: bool,
    /// Raw proposer paths `apply_up` yielded for this word (direct proposal plus every proposal a
    /// reduplication peel requested), before tag-decode/dedup -- equal to `proposal.raw_paths`,
    /// duplicated at this level so a caller pricing propose-side work reads it next to
    /// `confirmation_work` instead of reaching through `proposal`. See
    /// `crate::backend_optimizer::Score::key`'s doc for why propose-side work needs its own counted
    /// unit alongside confirm-side work.
    pub raw_paths: usize,
    pub confirmed_analyses: usize,
    pub confirmation_elapsed: Duration,
    /// What the candidate filter decided for this word, and what confirmation then spent on the
    /// candidates it would have removed. Inert under `FilterMode::Off`, which is the default.
    pub filter: FilterShadowReport,
}

/// A complete ordinary `FomaOutcome` paired with opt-in runtime diagnostics.
pub struct ProfiledFomaOutcome {
    pub outcome: FomaOutcome,
    pub diagnostics: FomaWordDiagnostics,
}

#[doc(hidden)]
pub struct ProfiledFomaOutcomeWithCandidates {
    pub outcome: FomaOutcome,
    pub diagnostics: FomaWordDiagnostics,
    pub candidates: Vec<Candidate>,
}

/// Bounded diagnostics result. An incomplete proposal is never sent to confirmation.
pub enum ProfiledFomaApplyOutcome {
    Complete(ProfiledFomaOutcome),
    Incomplete {
        dimension: ApplyDimension,
        value: usize,
        limit: usize,
        diagnostics: FomaWordDiagnostics,
    },
}

#[doc(hidden)]
pub enum ProfiledFomaApplyOutcomeWithCandidates {
    Complete(ProfiledFomaOutcomeWithCandidates),
    Incomplete {
        dimension: ApplyDimension,
        value: usize,
        limit: usize,
        diagnostics: FomaWordDiagnostics,
    },
}

/// The production counterpart of `ProfiledFomaApplyOutcome`: a budgeted analysis that either
/// finished or was stopped by a deterministic magnitude cap, with no profiling attached.
///
/// The distinction between `Incomplete` and a `Complete` outcome carrying an empty analysis list is
/// the one the whole assessment contract rests on. An empty complete result is a positive claim
/// that the grammar analyzes this word no way at all; an incomplete result is the refusal to make
/// that claim. Collapsing the second into the first turns every budget trip into a confident
/// assertion of ungrammaticality.
pub enum FomaApplyOutcome {
    Complete(FomaOutcome),
    Incomplete {
        dimension: ApplyDimension,
        value: usize,
        limit: usize,
    },
}

fn accumulate_proposal_counts(total: &mut ProposalCounts, next: ProposalCounts) {
    total.raw_paths += next.raw_paths;
    total.unique_candidates += next.unique_candidates;
    total.normalized_alternatives += next.normalized_alternatives;
}

fn remaining_apply_budget_from_counts(budget: &ApplyBudget, used: &ProposalCounts) -> ApplyBudget {
    budget.remaining(
        used.raw_paths,
        used.unique_candidates,
        used.normalized_alternatives,
    )
}

fn accumulate_proposal_diagnostics(total: &mut ProposalDiagnostics, next: ProposalDiagnostics) {
    total.raw_paths += next.raw_paths;
    total.raw_bytes += next.raw_bytes;
    total.decoded_paths += next.decoded_paths;
    total.malformed_paths += next.malformed_paths;
    total.unique_candidates += next.unique_candidates;
    total.normalized_alternatives += next.normalized_alternatives;
    total.traversal_elapsed += next.traversal_elapsed;
    total.decode_dedup_elapsed += next.decode_dedup_elapsed;
}

/// `propose(word)` UNION `peel_candidates(word, propose)`, deduped by `(morphemes, root_index)`,
/// with diagnostics — **the whole pre-confirm half, with no `Morpher` anywhere in its signature.**
///
/// # Why this is a free function and not only a method
/// `FomaAnalyzer` owns a confirming `Morpher`, and building one runs `RuleCache::build`, which
/// compiles every matcher FST in the grammar. A caller that only wants to know WHAT a compiled
/// network proposes — the confirmation-free accuracy check in `crate::backend_accuracy` — should not
/// have to construct the confirmation engine in order to ask. Taking the proposer and peeler as
/// parameters makes "this call cannot confirm anything" a property of the TYPE SIGNATURE rather than
/// a promise in a comment: there is no `Morpher` in scope to call.
///
/// `FomaAnalyzer::analyze_word_with_diagnostics_budgeted`'s own propose stage delegates straight
/// here, so the accuracy check and the certification path propose through one shared definition —
/// they cannot drift into offering different candidate sets for the same word and network.
pub fn propose_union_peel_with_diagnostics(
    g: &Grammar,
    proposer: &mut FomaProposer,
    peeler: &ReduplicationPeeler,
    peel_budget: &ComposeBudget,
    word: &str,
    budget: &ApplyBudget,
) -> std::result::Result<ProposeCandidatesOk, ProposeCandidatesErr> {
    let mut proposal = ProposalDiagnostics::default();
    let mut proposal_calls = 1;
    let direct_budget = remaining_apply_budget(budget, &proposal);
    let (direct, direct_diagnostics) =
        proposer.propose_with_diagnostics_budgeted(word, &direct_budget);
    accumulate_proposal_diagnostics(&mut proposal, direct_diagnostics);
    let mut candidates = match direct {
        ApplyOutcome::Complete(candidates) => candidates,
        ApplyOutcome::Incomplete { dimension, .. } => {
            let (value, limit) = match dimension {
                ApplyDimension::DecodedPaths => (
                    proposal.raw_paths,
                    budget.path_cap().expect("path trip requires a path cap"),
                ),
                ApplyDimension::Candidates => (
                    proposal.unique_candidates,
                    budget
                        .candidate_cap()
                        .expect("candidate trip requires a candidate cap"),
                ),
                ApplyDimension::NormalizedCandidates => (
                    proposal.normalized_alternatives,
                    budget
                        .normalization_cap()
                        .expect("normalization trip requires a normalization cap"),
                ),
                ApplyDimension::StemBound
                | ApplyDimension::Confirmation(_)
                | ApplyDimension::ProductStates
                | ApplyDimension::ProductArcs
                | ApplyDimension::ProductSteps
                | ApplyDimension::ProductBytes
                | ApplyDimension::PinGroups => {
                    unreachable!("a proposer trips neither the stem bound, confirmation nor a cascade-product cap")
                }
            };
            return Err((dimension, value, limit, proposal, proposal_calls));
        }
    };

    let mut incomplete_dimension = None;
    let peel_result = {
        let mut propose_fn = |root: &str| {
            if incomplete_dimension.is_some() {
                return Vec::new();
            }
            let call_budget = remaining_apply_budget(budget, &proposal);
            let (outcome, next) = proposer.propose_with_diagnostics_budgeted(root, &call_budget);
            proposal_calls += 1;
            accumulate_proposal_diagnostics(&mut proposal, next);
            match outcome {
                ApplyOutcome::Complete(candidates) => candidates,
                ApplyOutcome::Incomplete { dimension, .. } => {
                    incomplete_dimension = Some(dimension);
                    Vec::new()
                }
            }
        };
        peeler.peel_candidates(g, word, peel_budget, &mut propose_fn)
    };

    if let Some(dimension) = incomplete_dimension {
        let (value, limit) = match dimension {
            ApplyDimension::DecodedPaths => (
                proposal.raw_paths,
                budget.path_cap().expect("path trip requires a path cap"),
            ),
            ApplyDimension::Candidates => (
                proposal.unique_candidates,
                budget
                    .candidate_cap()
                    .expect("candidate trip requires a candidate cap"),
            ),
            ApplyDimension::NormalizedCandidates => (
                proposal.normalized_alternatives,
                budget
                    .normalization_cap()
                    .expect("normalization trip requires a normalization cap"),
            ),
            ApplyDimension::StemBound
            | ApplyDimension::Confirmation(_)
            | ApplyDimension::ProductStates
            | ApplyDimension::ProductArcs
            | ApplyDimension::ProductSteps
            | ApplyDimension::ProductBytes
            | ApplyDimension::PinGroups => {
                unreachable!("a proposer trips neither the stem bound, confirmation nor a cascade-product cap")
            }
        };
        return Err((dimension, value, limit, proposal, proposal_calls));
    }

    let (peeled, peel_chain_depth_error) = match peel_result {
        Ok(peeled) => (peeled, None),
        Err(error) => (Vec::new(), Some(error)),
    };
    let peel_used = !peeled.is_empty();
    for candidate in peeled {
        let already_present = candidates.iter().any(|existing| {
            existing.root_index == candidate.root_index && existing.morphemes == candidate.morphemes
        });
        if !already_present {
            candidates.push(candidate);
        }
    }

    Ok((
        candidates,
        peel_used,
        peel_chain_depth_error,
        proposal,
        proposal_calls,
    ))
}

fn remaining_apply_budget(budget: &ApplyBudget, used: &ProposalDiagnostics) -> ApplyBudget {
    budget.remaining(
        used.raw_paths,
        used.unique_candidates,
        used.normalized_alternatives,
    )
}

/// Whether a confirmation call should account for its own topology.
///
/// Filtering forces the accounting on regardless: a shadow run exists to price the candidates it
/// would have removed, and that price is only readable from the per-chunk record. The stop flags
/// are collected under both, so a plain call is as cheap as before without ever hiding a stop.
pub(crate) enum ConfirmDetail {
    Plain,
    Diagnostic,
}

/// One word's confirmation, with whatever the filter established about it on the way in.
pub(crate) struct ConfirmationRun {
    pub(crate) buckets: ConfirmedBuckets,
    pub(crate) confirm: confirm::ConfirmBatchDiagnostics,
    pub(crate) filter: FilterShadowReport,
}

/// Discards retained proposals; retention is read off the trace, which carries the ordinals.
struct DiscardRetained;

impl RetainedCandidateSink for DiscardRetained {
    fn accept(&mut self, _candidate: ProposedCandidate) {}
}

/// A ledger that also remembers which proposal ordinals survived, in emission order.
struct ShadowSink {
    ledger: BoundedDeathLedger,
    retained: Vec<usize>,
}

impl FilterTraceSink for ShadowSink {
    fn record_pass_event(&mut self, event: &PassEvent) {
        self.ledger.record_pass_event(event);
    }

    fn record_candidate_death(&mut self, death: &CandidateDeath) {
        self.ledger.record_candidate_death(death);
    }

    fn record_candidate_retained(&mut self, candidate_ordinal: u64, identity: &Candidate) {
        self.ledger
            .record_candidate_retained(candidate_ordinal, identity);
        if let Ok(ordinal) = usize::try_from(candidate_ordinal) {
            self.retained.push(ordinal);
        }
    }

    fn record_ordinal_overflow(&mut self) {
        self.ledger.record_ordinal_overflow();
    }
}

/// The single seam between proposal and confirmation: evaluate the filter, project what survives
/// onto the confirmer, and correlate the two afterwards.
///
/// Every confirmation path in this module goes through here so the three modes cannot diverge by
/// entry point. Under `Off` the candidate slice reaches `confirm_batch` untouched and nothing else
/// runs, so an ordinary analysis is exactly what it was before filtering existed.
///
/// The returned buckets are always in the caller's own candidate order and length, whatever the
/// filter removed: a removed candidate gets an empty bucket, which is what a candidate the
/// confirmer rejects would have produced anyway.
pub(crate) fn filter_then_confirm(
    g: &Grammar,
    owners: &[Option<MorphemeOwner>],
    morpher: &Morpher<'_>,
    settings: &CandidateFilterSettings,
    candidates: &[Candidate],
    word: &str,
    detail: ConfirmDetail,
) -> ConfirmationRun {
    let mut report = FilterShadowReport::inactive(settings.mode(), candidates.len());
    let Some(filter) = settings.filter().filter(|_| settings.is_active()) else {
        let (buckets, confirm) = match detail {
            ConfirmDetail::Plain => {
                confirm::confirm_batch_stopping(g, owners, morpher, candidates, word)
            }
            ConfirmDetail::Diagnostic => {
                confirm::confirm_batch_with_diagnostics(g, owners, morpher, candidates, word)
            }
        };
        return ConfirmationRun {
            buckets,
            confirm,
            filter: report,
        };
    };

    let proposals = legacy::witnesses_for(
        candidates,
        settings.grammar_revision(),
        settings.lexicon_revision(),
    );
    report.candidate_witnesses = proposals
        .iter()
        .map(|proposal| proposal.witnesses.len())
        .sum();

    let mut sink = ShadowSink {
        ledger: BoundedDeathLedger::new(settings.ledger_caps()),
        retained: Vec::with_capacity(candidates.len()),
    };
    report.completion = filter.filter_into_with_word(
        settings.mode(),
        proposals,
        &mut DiscardRetained,
        &mut sink,
        settings.budget(),
        word,
    );

    let counters = sink.ledger.counters();
    report.filter_steps = counters.pass_evaluations;
    report.filter_keeps = counters.keeps;
    report.filter_defers = counters.defers;
    report.filter_rejections = counters.witnesses_rejected;
    report.filter_candidates_removed = counters.candidates_rejected;
    report.filter_pass_panics = counters.panics;
    report.per_pass = counters.per_pass.clone();
    report.death_records_omitted = sink.ledger.omitted_candidate_deaths();

    let presented = sink.retained;
    let confirmed_slice: Cow<'_, [Candidate]> = if presented.len() == candidates.len()
        && presented.iter().enumerate().all(|(at, &of)| at == of)
    {
        Cow::Borrowed(candidates)
    } else {
        Cow::Owned(
            presented
                .iter()
                .filter_map(|&ordinal| candidates.get(ordinal).cloned())
                .collect(),
        )
    };
    report.hc_candidates_received = confirmed_slice.len();

    let (confirmed, confirm, chunks) = confirm::confirm_batch_attributed_with_diagnostics(
        g,
        owners,
        morpher,
        &confirmed_slice,
        word,
    );

    let mut buckets: ConfirmedBuckets = (0..candidates.len()).map(|_| Vec::new()).collect();
    for (position, bucket) in confirmed.into_iter().enumerate() {
        if let Some(&ordinal) = presented.get(position) {
            if let Some(slot) = buckets.get_mut(ordinal) {
                *slot = bucket;
            }
        }
    }

    let doomed: Vec<usize> = sink
        .ledger
        .candidate_deaths()
        .iter()
        .filter_map(|death| usize::try_from(death.candidate_ordinal).ok())
        .collect();
    for death in sink.ledger.candidate_deaths() {
        let Ok(ordinal) = usize::try_from(death.candidate_ordinal) else {
            continue;
        };
        if buckets
            .get(ordinal)
            .is_some_and(|bucket| !bucket.is_empty())
        {
            report.shadow_false_rejections = report.shadow_false_rejections.saturating_add(1);
            report.false_rejection_deaths.push(death.clone());
        }
    }
    report.attribution = shadow::attribute(&doomed, &presented, &chunks);

    ConfirmationRun {
        buckets,
        confirm,
        filter: report,
    }
}

/// One grammar's compiled foma proposer, uncapped verify `Morpher`, prebuilt morpheme-owner map,
/// and redup peeler, owned together — the propose→confirm composite. `'g` ties this to the
/// same `&Grammar` borrow the verify `Morpher` itself needs.
pub struct FomaAnalyzer<'g> {
    g: &'g Grammar,
    proposer: FomaProposer,
    peeler: ReduplicationPeeler,
    morpher: Morpher<'g>,
    owners: Vec<Option<MorphemeOwner>>,
    /// The budget `Self::propose_candidates` threads into every `peel_candidates` call; read once from `HC_COMPOSE_*` env vars here rather than per word, since `ComposeBudget` is `Copy`.
    peel_budget: ComposeBudget,
    filter: CandidateFilterSettings,
    #[cfg(all(feature = "test-concurrency-hook", not(target_arch = "wasm32")))]
    confirmation_concurrency_probe: Option<test_confirmation_concurrency::Probe>,
}

impl<'g> FomaAnalyzer<'g> {
    /// Build the ordinary propose→peel→confirm analyzer around an already-compiled proposer.
    /// Every non-proposer field is initialized identically to `Self::new`.
    pub fn from_precompiled_proposer(g: &'g Grammar, proposer: FomaProposer) -> Self {
        Self::from_cached(
            g,
            proposer,
            ReduplicationPeeler::new(g),
            confirm::build_morpheme_owners(g),
            CandidateFilterSettings::off(),
        )
    }

    /// `(effective cap, built bound)` when the confirming `Morpher` accepts more stems per word than the compound construction covers, else `None`. The effective cap is the `Morpher`'s limited by the rule-count ceiling, since no derivation can use more stems than that.
    pub fn stem_bound_trip(&self) -> Option<(usize, usize)> {
        let counts = &self.proposer.report.as_ref()?.counts;
        if counts.compound_stem_bound == 0 {
            return None;
        }
        let cap = (self.morpher.max_stem_count() as usize).min(counts.compound_depth_ceiling);
        (cap > counts.compound_stem_bound).then_some((cap, counts.compound_stem_bound))
    }

    /// Effective peel bound, exposed for reproducible differential manifests.
    pub fn peel_chain_depth_cap(&self) -> Option<usize> {
        self.peel_budget.chain_depth_cap
    }

    /// How this analyzer filters candidates before confirming them.
    pub fn candidate_filter(&self) -> &CandidateFilterSettings {
        &self.filter
    }

    pub fn set_candidate_filter(&mut self, settings: CandidateFilterSettings) {
        self.filter = settings;
    }

    pub fn with_candidate_filter(mut self, settings: CandidateFilterSettings) -> Self {
        self.filter = settings;
        self
    }

    #[cfg(all(feature = "test-concurrency-hook", not(target_arch = "wasm32")))]
    #[doc(hidden)]
    pub fn arm_confirmation_concurrency_probe(&mut self) -> test_confirmation_concurrency::Probe {
        let probe = test_confirmation_concurrency::Probe::new();
        self.confirmation_concurrency_probe = Some(probe.clone());
        probe
    }

    /// `propose(word)` UNION `peel_candidates(word, propose)` (deduped by `(morphemes, root_index)`,
    /// first-seen order) → `confirm_all` on every surviving candidate → concatenate every match.
    /// Empty (never panics) for a word neither the proposer nor the peel can reach at all, and for
    /// a word the engine itself would only reach via `guess_root` (this crate never sets it —
    /// `confirm_all` always calls `parse_word_selected` with `ParseOptions::default()` — so the
    /// result here is consistent with `Morpher::parse_word_opts(word, &ParseOptions::default())`
    /// under the SAME options).
    pub fn analyze_word(&mut self, word: &str) -> FomaOutcome {
        let (candidates, peel_used, peel_chain_depth_error) = self.propose_candidates(word);
        let candidates_generated = candidates.len();
        // HC_DEBUG_CANDIDATES=1 (diagnostic-only, off by default): the fast way to tell whether a runaway is in propose/peel vs. confirm without a debugger attached.
        if std::env::var("HC_DEBUG_CANDIDATES").is_ok() {
            eprintln!(
                "[HC_DEBUG_CANDIDATES] word={word:?} candidates_generated={candidates_generated}"
            );
        }
        let mut analyses = Vec::new();
        let mut structured = Vec::new();
        // Batched confirm: one union re-parse routes every outcome to its candidate's bucket, content-identical to per-candidate confirm_all at 1/N the re-parse cost.
        let run = filter_then_confirm(
            self.g,
            &self.owners,
            &self.morpher,
            &self.filter,
            &candidates,
            word,
            ConfirmDetail::Plain,
        );
        // A stopped confirmation returns a prefix of the analyses, so none are returned and the flag says why.
        let confirmation_stop = run.confirm.stop;
        for bucket in run.buckets.into_iter().filter(|_| !confirmation_stop.any()) {
            for (wa, join, surface) in bucket {
                structured.push(wa);
                analyses.push((join, surface));
            }
        }

        FomaOutcome {
            confirmation_stop,
            confirmed: structured.len(),
            analyses,
            structured,
            candidates_generated,
            peel_used,
            peel_chain_depth_error,
        }
    }

    /// `Self::analyze_word` under a deterministic magnitude budget, with no profiling.
    ///
    /// One `budget` is shared cumulatively by the direct proposal and every proposal reduplication
    /// peeling requests, matching the diagnostic path's semantics exactly. A trip returns before
    /// confirmation runs: partial candidates are never confirmed, because a partial confirm would
    /// produce an analysis set that looks authoritative and is not.
    ///
    /// A confirmation that stops on any limit of its own (work, time, memory, capture, shape)
    /// returns `ApplyDimension::Confirmation` with no analyses, for the same reason.
    pub fn analyze_word_budgeted(&mut self, word: &str, budget: &ApplyBudget) -> FomaApplyOutcome {
        let (candidates, peel_used, peel_chain_depth_error) =
            match self.propose_candidates_budgeted(word, budget) {
                Ok(complete) => complete,
                Err((dimension, value, limit)) => {
                    return FomaApplyOutcome::Incomplete {
                        dimension,
                        value,
                        limit,
                    }
                }
            };

        let candidates_generated = candidates.len();
        let mut analyses = Vec::new();
        let mut structured = Vec::new();
        let run = filter_then_confirm(
            self.g,
            &self.owners,
            &self.morpher,
            &self.filter,
            &candidates,
            word,
            ConfirmDetail::Plain,
        );
        // A stopped confirmation returns a prefix of the analyses, so none are returned.
        if run.confirm.incomplete {
            return FomaApplyOutcome::Incomplete {
                dimension: ApplyDimension::Confirmation(run.confirm.stop),
                value: run.confirm.confirmation_work,
                limit: 0,
            };
        }
        for bucket in run.buckets {
            for (wa, join, surface) in bucket {
                structured.push(wa);
                analyses.push((join, surface));
            }
        }

        FomaApplyOutcome::Complete(FomaOutcome {
            confirmation_stop: pg_parse::StopReasons::default(),
            confirmed: structured.len(),
            analyses,
            structured,
            candidates_generated,
            peel_used,
            peel_chain_depth_error,
        })
    }

    /// `Self::propose_candidates` under one cumulative budget, using counters rather than the clocked diagnostic proposal.
    #[allow(clippy::type_complexity)]
    fn propose_candidates_budgeted(
        &mut self,
        word: &str,
        budget: &ApplyBudget,
    ) -> std::result::Result<
        (Vec<Candidate>, bool, Option<ComposeError>),
        (ApplyDimension, usize, usize),
    > {
        if let Some((cap, bound)) = self.stem_bound_trip() {
            return Err((ApplyDimension::StemBound, cap, bound));
        }
        let mut used = ProposalCounts::default();
        let trip = |dimension: ApplyDimension, used: &ProposalCounts| match dimension {
            ApplyDimension::DecodedPaths => (
                dimension,
                used.raw_paths,
                budget.path_cap().expect("path trip requires a path cap"),
            ),
            ApplyDimension::Candidates => (
                dimension,
                used.unique_candidates,
                budget
                    .candidate_cap()
                    .expect("candidate trip requires a candidate cap"),
            ),
            ApplyDimension::NormalizedCandidates => (
                dimension,
                used.normalized_alternatives,
                budget
                    .normalization_cap()
                    .expect("normalization trip requires a normalization cap"),
            ),
            ApplyDimension::StemBound
            | ApplyDimension::Confirmation(_)
            | ApplyDimension::ProductStates
            | ApplyDimension::ProductArcs
            | ApplyDimension::ProductSteps
            | ApplyDimension::ProductBytes
            | ApplyDimension::PinGroups => {
                unreachable!("a proposer trips neither the stem bound, confirmation nor a cascade-product cap")
            }
        };

        let direct_budget = remaining_apply_budget_from_counts(budget, &used);
        let (direct, direct_counts) = self.proposer.propose_budgeted_counted(word, &direct_budget);
        accumulate_proposal_counts(&mut used, direct_counts);
        let mut candidates = match direct {
            ApplyOutcome::Complete(candidates) => candidates,
            ApplyOutcome::Incomplete { dimension, .. } => return Err(trip(dimension, &used)),
        };

        let peel_budget = self.peel_budget;
        let mut incomplete_dimension = None;
        let peel_result = {
            let proposer = &mut self.proposer;
            let mut propose_fn = |root: &str| {
                if incomplete_dimension.is_some() {
                    return Vec::new();
                }
                let call_budget = remaining_apply_budget_from_counts(budget, &used);
                let (outcome, next) = proposer.propose_budgeted_counted(root, &call_budget);
                accumulate_proposal_counts(&mut used, next);
                match outcome {
                    ApplyOutcome::Complete(candidates) => candidates,
                    ApplyOutcome::Incomplete { dimension, .. } => {
                        incomplete_dimension = Some(dimension);
                        Vec::new()
                    }
                }
            };
            self.peeler
                .peel_candidates(self.g, word, &peel_budget, &mut propose_fn)
        };

        if let Some(dimension) = incomplete_dimension {
            return Err(trip(dimension, &used));
        }

        let (peeled, peel_chain_depth_error) = match peel_result {
            Ok(peeled) => (peeled, None),
            Err(error) => (Vec::new(), Some(error)),
        };
        let peel_used = !peeled.is_empty();
        for candidate in peeled {
            let already_present = candidates.iter().any(|existing| {
                existing.root_index == candidate.root_index
                    && existing.morphemes == candidate.morphemes
            });
            if !already_present {
                candidates.push(candidate);
            }
        }

        Ok((candidates, peel_used, peel_chain_depth_error))
    }

    /// Opt-in diagnostic sibling of `Self::analyze_word`.
    pub fn analyze_word_with_diagnostics(&mut self, word: &str) -> ProfiledFomaOutcome {
        match self.analyze_word_with_diagnostics_budgeted(word, &ApplyBudget::unbounded()) {
            ProfiledFomaApplyOutcome::Complete(profiled) => profiled,
            ProfiledFomaApplyOutcome::Incomplete { .. } => {
                unreachable!("ApplyBudget::unbounded() can never report Incomplete")
            }
        }
    }

    /// Bounded diagnostic pipeline. One shared `ApplyBudget` is consumed by the direct proposal
    /// and every proposal requested by reduplication peeling. A trip returns diagnostics for the
    /// measured prefix and never confirms partial candidates.
    pub fn analyze_word_with_diagnostics_budgeted(
        &mut self,
        word: &str,
        budget: &ApplyBudget,
    ) -> ProfiledFomaApplyOutcome {
        match self.analyze_word_with_diagnostics_budgeted_with_candidates(word, budget) {
            ProfiledFomaApplyOutcomeWithCandidates::Complete(profiled) => {
                ProfiledFomaApplyOutcome::Complete(ProfiledFomaOutcome {
                    outcome: profiled.outcome,
                    diagnostics: profiled.diagnostics,
                })
            }
            ProfiledFomaApplyOutcomeWithCandidates::Incomplete {
                dimension,
                value,
                limit,
                diagnostics,
            } => ProfiledFomaApplyOutcome::Incomplete {
                dimension,
                value,
                limit,
                diagnostics,
            },
        }
    }

    #[doc(hidden)]
    pub fn analyze_word_with_diagnostics_budgeted_with_candidates(
        &mut self,
        word: &str,
        budget: &ApplyBudget,
    ) -> ProfiledFomaApplyOutcomeWithCandidates {
        let proposed = self.propose_candidates_with_diagnostics_budgeted(word, budget);
        let (candidates, peel_used, peel_chain_depth_error, proposal, proposal_calls) =
            match proposed {
                Ok(complete) => complete,
                Err((dimension, value, limit, proposal, proposal_calls)) => {
                    return ProfiledFomaApplyOutcomeWithCandidates::Incomplete {
                        dimension,
                        value,
                        limit,
                        diagnostics: FomaWordDiagnostics {
                            raw_paths: proposal.raw_paths,
                            proposal,
                            proposal_calls,
                            ..FomaWordDiagnostics::default()
                        },
                    };
                }
            };

        let confirmation_timer = word_timer::start();
        let run = filter_then_confirm(
            self.g,
            &self.owners,
            &self.morpher,
            &self.filter,
            &candidates,
            word,
            ConfirmDetail::Diagnostic,
        );
        let confirmation_elapsed = confirmation_timer.elapsed();
        let confirmation = run.confirm;
        let mut analyses = Vec::new();
        let mut structured = Vec::new();
        for bucket in run.buckets {
            for (analysis, join, surface) in bucket {
                structured.push(analysis);
                analyses.push((join, surface));
            }
        }
        let outcome = FomaOutcome {
            confirmation_stop: confirmation.stop,
            confirmed: structured.len(),
            analyses,
            structured,
            candidates_generated: candidates.len(),
            peel_used,
            peel_chain_depth_error,
        };
        let diagnostics = FomaWordDiagnostics {
            raw_paths: proposal.raw_paths,
            proposal,
            proposal_calls,
            confirm_batch_calls: 1,
            confirmation_groups: confirmation.confirmation_groups,
            confirmation_calls: confirmation.confirmation_calls,
            confirmation_work: confirmation.confirmation_work,
            confirmation_incomplete: confirmation.incomplete,
            confirmed_analyses: outcome.confirmed,
            confirmation_elapsed,
            filter: run.filter,
        };
        ProfiledFomaApplyOutcomeWithCandidates::Complete(ProfiledFomaOutcomeWithCandidates {
            outcome,
            diagnostics,
            candidates,
        })
    }

    fn propose_candidates_with_diagnostics_budgeted(
        &mut self,
        word: &str,
        budget: &ApplyBudget,
    ) -> std::result::Result<ProposeCandidatesOk, ProposeCandidatesErr> {
        if let Some((cap, bound)) = self.stem_bound_trip() {
            return Err((
                ApplyDimension::StemBound,
                cap,
                bound,
                ProposalDiagnostics::default(),
                0,
            ));
        }
        propose_union_peel_with_diagnostics(
            self.g,
            &mut self.proposer,
            &self.peeler,
            &self.peel_budget,
            word,
            budget,
        )
    }

    /// `propose(word)` union `peel_candidates(word, propose)`, deduped by `(morphemes, root_index)`; the pre-confirm half of `Self::analyze_word`/`Self::analyze_words`, factored out to run sequentially over every word.
    fn propose_candidates(&mut self, word: &str) -> (Vec<Candidate>, bool, Option<ComposeError>) {
        // The unbudgeted result type has no incomplete channel, so a mismatched cap must stop here rather than yield a complete-looking row.
        if let Some((cap, bound)) = self.stem_bound_trip() {
            panic!(
                "the confirming parser accepts {cap} stems per word but this proposer was built for {bound}; use a budgeted analysis, which reports the word incomplete"
            );
        }
        let mut candidates: Vec<Candidate> = self.proposer.propose(word);

        // Disjoint field borrows: `proposer` and the `peel_candidates` call below touch different fields, so no conflict; `self.peel_budget` is `Copy`, copied out for the same reason.
        let peel_budget = self.peel_budget;
        let (peeled, peel_chain_depth_error): (Vec<Candidate>, Option<ComposeError>) = {
            let proposer = &mut self.proposer;
            let mut propose_fn = |r: &str| proposer.propose(r);
            match self
                .peeler
                .peel_candidates(self.g, word, &peel_budget, &mut propose_fn)
            {
                Ok(peeled) => (peeled, None),
                Err(e) => (Vec::new(), Some(e)),
            }
        };
        let peel_used = !peeled.is_empty();

        for c in peeled {
            let already_present = candidates.iter().any(|existing| {
                existing.root_index == c.root_index && existing.morphemes == c.morphemes
            });
            if !already_present {
                candidates.push(c);
            }
        }

        // Distinct candidates yield disjoint matched sequences (confirm keys on exactly `(morphemes, root_index)`), so no double-count is possible once this list has no duplicate key.
        debug_assert!(
            {
                let mut seen: Vec<(Vec<u32>, i32)> = Vec::with_capacity(candidates.len());
                candidates.iter().all(|c| {
                    let key = (c.morphemes.iter().map(|m| m.0).collect::<Vec<_>>(), c.root_index);
                    if seen.contains(&key) {
                        false
                    } else {
                        seen.push(key);
                        true
                    }
                })
            },
            "propose UNION peel produced a duplicate (morphemes, root_index) candidate for {word:?}"
        );

        (candidates, peel_used, peel_chain_depth_error)
    }

    /// Batch entry point: analyze every word in `words`, running PROPOSE
    /// sequentially but CONFIRM in parallel across words.
    ///
    /// **Why propose stays sequential:** `FomaProposer::propose` takes `&mut self` because it
    /// drives the single foma `ApplyHandle` this analyzer owns — that handle is deliberately
    /// built ONCE per grammar and reused (`analyzer.rs`'s own doc: `apply_init` deep-clones the
    /// whole compiled network, so rebuilding or cloning one per worker thread would cost far more
    /// than the propose stage itself saves). There is exactly one handle, so propose for N words
    /// cannot run on more than one thread without either a lock (serializing it anyway) or N
    /// redundant network clones — neither is a real win, so this stage stays a plain sequential
    /// loop over `words`, identical in content and cost to N calls to `Self::analyze_word`'s own
    /// propose half.
    ///
    /// **Why confirm parallelizes across words:** a tracer measured `pg_foma::confirm::confirm_batch`
    /// as the dominant cost of `analyze_word` on real corpora, and it is safe to run concurrently,
    /// one word per task: `Morpher` is `Sync` (its only interior-mutable state, an
    /// `AnalysisScope` behind a `RefCell`, is created fresh inside `parse_word_core_selected` per
    /// call — never a shared field), `RuleCache` and `pg_fst::Fst` hold no interior mutability at
    /// all, and `pg-parse`/`pg-rules`/`pg-fst` are all `#![forbid(unsafe_code)]` — so two words'
    /// confirm calls touch no shared mutable state. This runs on a DEDICATED rayon pool (not the
    /// global default pool) with large worker stacks
    /// (`crate::emission_support::PROBE_STACK_BYTES` — same size `crate::preexpand::build_composites` and
    /// `crate::junctions::PhonologyProbe` already use, and for the same reason: the analysis
    /// cascade `confirm_batch`'s pinned `parse_word_selected` recurses through can overflow
    /// rayon's default 2-8MB stacks on heavy words). `wasm32-unknown-unknown` cannot spawn OS
    /// threads (a rayon pool ctor would panic there), so that target keeps the plain sequential
    /// loop instead — matching this crate's existing convention
    /// (`junctions.rs`/`preexpand.rs`'s own `#[cfg(target_arch = "wasm32")]` fallback arms).
    ///
    /// Returns one `(`[`FomaOutcome`]`, elapsed)` pair per input word, in the SAME order as
    /// `words` — independent of dispatch/completion order or thread count
    /// (`par_iter().map(..).collect::<Vec<_>>()` over an `IndexedParallelIterator`, like
    /// `crate::preexpand::build_composites`'s own doc notes, preserves original input order),
    /// each `FomaOutcome` content-identical to calling `Self::analyze_word` on that word alone.
    /// `elapsed` is that word's own propose (stage 1) plus confirm (stage 2) wall time — timed
    /// separately per word in each stage (stage 2's timer runs inside that word's own parallel
    /// task, so it reflects real per-word cost, not a share of the pool's total wall time) and
    /// summed, mirroring `pg_parse::batch::BatchWordOutcome::elapsed`'s own per-word-not-per-batch
    /// convention.
    pub fn analyze_words(&mut self, words: &[String]) -> Vec<(FomaOutcome, Duration)> {
        self.analyze_words_with_threads(words, 0)
    }

    pub fn analyze_words_with_threads(
        &mut self,
        words: &[String],
        max_threads: usize,
    ) -> Vec<(FomaOutcome, Duration)> {
        let proposed = self.propose_words(words);
        #[cfg(all(feature = "test-concurrency-hook", not(target_arch = "wasm32")))]
        {
            confirm_proposed_words_with_probe(
                self.g,
                &self.owners,
                words,
                proposed,
                max_threads,
                self.confirmation_concurrency_probe.as_ref(),
            )
        }
        #[cfg(not(all(feature = "test-concurrency-hook", not(target_arch = "wasm32"))))]
        confirm_proposed_words(self.g, &self.owners, words, proposed, max_threads)
    }

    /// Run the mutable foma proposal phase without retaining the confirming analyzer.
    pub fn propose_words(&mut self, words: &[String]) -> Vec<ProposedWord> {
        words
            .iter()
            .map(|word| {
                let t0 = word_timer::start();
                let (candidates, peel_used, peel_chain_depth_error) = self.propose_candidates(word);
                ProposedWord {
                    candidates,
                    peel_used,
                    peel_chain_depth_error,
                    propose_elapsed: t0.elapsed(),
                    filter: self.filter.clone(),
                }
            })
            .collect()
    }

    /// Arm (or leave unarmed) the internal confirming `Morpher`'s `--word-timeout-ms` deadline
    /// (`pg_parse::Morpher::with_word_timeout`). `None` (also `Self::new`/`Self::from_cached`'s
    /// implicit default) is a complete no-op — behavior stays byte-identical to before this
    /// existed. NOTE: this only threads through the `Morpher` `Self::new`/`Self::from_cached`
    /// just built for THIS instance — `Self::into_parts`/`Self::from_cached`'s cached-pieces
    /// round trip does not persist the timeout (the `Morpher<'g>` it rebuilds is never one of the
    /// cached pieces, per that method's own doc), so a caller using that path must call this again
    /// after every `from_cached`. The `Self::into_parts_with_morpher`/
    /// `Self::from_cached_with_morpher` round trip DOES persist it, precisely because it carries
    /// the same `Morpher<'g>` across instead of rebuilding one.
    pub fn with_word_timeout(self, timeout: Option<Duration>) -> Self {
        FomaAnalyzer {
            morpher: self.morpher.with_word_timeout(timeout),
            ..self
        }
    }

    /// Rehydrate a `FomaAnalyzer` from previously-built OWNED pieces (a compiled `FomaProposer`
    /// — the expensive `emit`+foma-compile step — a `ReduplicationPeeler`, and an owners map)
    /// plus a fresh borrow of `g` for this call. `PanGlossGrammar::new` builds `FomaAnalyzer`: a long-lived host (`pg-wasm`'s
    /// `PanGlossGrammar`) that also OWNS the `Grammar` these borrow from can't store a
    /// `FomaAnalyzer<'g>` as a sibling field of that same `Grammar` (that would be a
    /// self-referential struct) — but it CAN store the three owned pieces here and reconstruct a
    /// short-lived `FomaAnalyzer` from them plus `&self.grammar` for the duration of one call,
    /// exactly the way `Morpher<'g>` itself is never stored, only ever built fresh per call from
    /// an owned `&Grammar`. Pair with `Self::into_parts` to hand the (unchanged) owned pieces
    /// back to long-term storage once the call is done.
    pub fn from_cached(
        g: &'g Grammar,
        proposer: FomaProposer,
        peeler: ReduplicationPeeler,
        owners: Vec<Option<MorphemeOwner>>,
        filter: CandidateFilterSettings,
    ) -> Self {
        Self::from_cached_with_morpher(
            g,
            proposer,
            peeler,
            owners,
            Morpher::new(g, usize::MAX),
            filter,
        )
    }

    /// `Self::from_cached` with the confirming `Morpher` supplied by the caller instead of built
    /// here, so a caller that constructs MANY analyzers over one `&Grammar` pays for it once.
    ///
    /// **`Morpher::new` is not cheap, and this exists because a doc comment on
    /// `Self::into_parts` used to claim it was.** It builds `RootAllomorphIndex::build(g)`,
    /// `collect_lexical_patterns(g)` and — the expensive one — `RuleCache::build(g)`, which compiles
    /// EVERY phonological/morphological matcher FST in the grammar (`pg_rules::cache`'s own module
    /// doc: "build once, at `Morpher` construction"). Rebuilding it per analyzer pays a
    /// grammar-wide FST compilation for an object that is identical across all of them.
    ///
    /// Sharing one instance is sound because the `Morpher` is **immutable in use**: every confirm
    /// path here reaches it as `&self.morpher` through `crate::confirm::confirm_batch`, `RuleCache`
    /// is documented read-only after `build` (and is already shared across every
    /// `pangloss batch --threads=N` worker as a single `&RuleCache`), and it carries no per-word
    /// state — a `parse_word` call's mutable state lives in its own `WordBudget`/`AnalyzerConfig`,
    /// not on the `Morpher`. The only `Morpher` fields a caller can vary (`work_cap`,
    /// `word_timeout`, `max_stem_count`) are construction-time knobs, so a supplied `Morpher` also
    /// lets a caller set them once for a whole batch of analyzers. Pair with
    /// `Self::into_parts_with_morpher` to hand it back for the next one.
    pub fn from_cached_with_morpher(
        g: &'g Grammar,
        proposer: FomaProposer,
        peeler: ReduplicationPeeler,
        owners: Vec<Option<MorphemeOwner>>,
        morpher: Morpher<'g>,
        filter: CandidateFilterSettings,
    ) -> Self {
        FomaAnalyzer {
            g,
            proposer,
            peeler,
            morpher,
            owners,
            peel_budget: ComposeBudget::from_env(),
            filter,
            #[cfg(all(feature = "test-concurrency-hook", not(target_arch = "wasm32")))]
            confirmation_concurrency_probe: None,
        }
    }

    /// The inverse of `Self::from_cached`: reclaim the three owned pieces this analyzer was
    /// built from (or built fresh in `Self::new`), DROPPING its `Morpher<'g>`.
    ///
    /// Dropping the morpher is a real cost, not a free discard — the next `Self::from_cached`
    /// rebuilds it with `Morpher::new`, which compiles every matcher FST in the grammar
    /// (`Self::from_cached_with_morpher`'s doc has the accounting). An earlier version of this
    /// comment claimed the morpher was "recreated for free on the next `from_cached` call", which
    /// is false and is exactly why nobody looked: a caller that round-trips one analyzer per
    /// candidate over a fixed grammar was paying a grammar-wide FST compilation per candidate. Use
    /// `Self::into_parts_with_morpher` to keep it instead.
    pub fn into_parts(
        self,
    ) -> (
        FomaProposer,
        ReduplicationPeeler,
        Vec<Option<MorphemeOwner>>,
        CandidateFilterSettings,
    ) {
        let (proposer, peeler, owners, _morpher, filter) = self.into_parts_with_morpher();
        (proposer, peeler, owners, filter)
    }

    /// `Self::into_parts` that also hands back the confirming `Morpher` instead of dropping it —
    /// the reclaim half of `Self::from_cached_with_morpher`. Nothing in this type mutates the
    /// morpher, so what comes back is the same object that went in.
    pub fn into_parts_with_morpher(
        self,
    ) -> (
        FomaProposer,
        ReduplicationPeeler,
        Vec<Option<MorphemeOwner>>,
        Morpher<'g>,
        CandidateFilterSettings,
    ) {
        (
            self.proposer,
            self.peeler,
            self.owners,
            self.morpher,
            self.filter,
        )
    }
}

/// Confirm detached proposals using at most `max_threads` workers (`0` = available cores).
pub fn confirm_proposed_words(
    g: &Grammar,
    owners: &[Option<MorphemeOwner>],
    words: &[String],
    proposed: Vec<ProposedWord>,
    max_threads: usize,
) -> Vec<(FomaOutcome, Duration)> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let mut builder =
            rayon::ThreadPoolBuilder::new().stack_size(crate::emission_support::PROBE_STACK_BYTES);
        if max_threads > 0 {
            builder = builder.num_threads(max_threads);
        }
        let pool = builder
            .build()
            .expect("build detached foma confirmation rayon pool");
        confirm_proposed_words_in_pool(g, owners, words, proposed, &pool)
    }

    #[cfg(target_arch = "wasm32")]
    {
        let _ = max_threads;
        if words.is_empty() {
            return Vec::new();
        }
        assert_eq!(words.len(), proposed.len(), "one proposal record per word");
        let morpher = Morpher::new(g, usize::MAX);
        let buckets_per_word: Vec<TimedConfirmedBuckets> = words
            .iter()
            .zip(proposed.iter())
            .map(|(word, proposal)| {
                let t0 = word_timer::start();
                let run = filter_then_confirm(
                    g,
                    owners,
                    &morpher,
                    &proposal.filter,
                    &proposal.candidates,
                    word,
                    ConfirmDetail::Plain,
                );
                (run.buckets, run.confirm.stop, t0.elapsed())
            })
            .collect();
        finish_confirmed(proposed, buckets_per_word)
    }
}

/// Confirm detached proposals inside a caller-owned pool, allowing a host batch to reuse that
/// same requested-size pool for its later overlay-union phase.
#[cfg(not(target_arch = "wasm32"))]
pub fn confirm_proposed_words_in_pool(
    g: &Grammar,
    owners: &[Option<MorphemeOwner>],
    words: &[String],
    proposed: Vec<ProposedWord>,
    pool: &rayon::ThreadPool,
) -> Vec<(FomaOutcome, Duration)> {
    confirm_proposed_words_in_pool_with_morpher(
        g,
        owners,
        words,
        proposed,
        pool,
        &Morpher::new(g, usize::MAX),
    )
}

/// `confirm_proposed_words_in_pool` with the caller's confirming `Morpher`, so its limits apply to every word.
#[cfg(not(target_arch = "wasm32"))]
pub fn confirm_proposed_words_in_pool_with_morpher(
    g: &Grammar,
    owners: &[Option<MorphemeOwner>],
    words: &[String],
    proposed: Vec<ProposedWord>,
    pool: &rayon::ThreadPool,
    morpher: &Morpher<'_>,
) -> Vec<(FomaOutcome, Duration)> {
    if words.is_empty() {
        return Vec::new();
    }
    assert_eq!(words.len(), proposed.len(), "one proposal record per word");
    let buckets_per_word: Vec<TimedConfirmedBuckets> = pool.install(|| {
        words
            .par_iter()
            .zip(proposed.par_iter())
            .map(|(word, proposal)| {
                let t0 = word_timer::start();
                let run = filter_then_confirm(
                    g,
                    owners,
                    morpher,
                    &proposal.filter,
                    &proposal.candidates,
                    word,
                    ConfirmDetail::Plain,
                );
                (run.buckets, run.confirm.stop, t0.elapsed())
            })
            .collect()
    });
    finish_confirmed(proposed, buckets_per_word)
}

#[cfg(all(feature = "test-concurrency-hook", not(target_arch = "wasm32")))]
fn confirm_proposed_words_with_probe(
    g: &Grammar,
    owners: &[Option<MorphemeOwner>],
    words: &[String],
    proposed: Vec<ProposedWord>,
    max_threads: usize,
    probe: Option<&test_confirmation_concurrency::Probe>,
) -> Vec<(FomaOutcome, Duration)> {
    let mut builder =
        rayon::ThreadPoolBuilder::new().stack_size(crate::emission_support::PROBE_STACK_BYTES);
    if max_threads > 0 {
        builder = builder.num_threads(max_threads);
    }
    let pool = builder
        .build()
        .expect("build detached foma confirmation rayon pool");
    if let Some(probe) = probe {
        probe.prepare(words.len().min(pool.current_num_threads()));
    }
    confirm_proposed_words_in_pool_with_probe(g, owners, words, proposed, &pool, probe)
}

#[cfg(all(feature = "test-concurrency-hook", not(target_arch = "wasm32")))]
/// Test-only variant of `confirm_proposed_words_in_pool` that reports confirmation concurrency
/// through an analyzer-owned probe.
#[doc(hidden)]
pub fn confirm_proposed_words_in_pool_with_probe(
    g: &Grammar,
    owners: &[Option<MorphemeOwner>],
    words: &[String],
    proposed: Vec<ProposedWord>,
    pool: &rayon::ThreadPool,
    probe: Option<&test_confirmation_concurrency::Probe>,
) -> Vec<(FomaOutcome, Duration)> {
    if let Some(probe) = probe {
        probe.prepare(words.len().min(pool.current_num_threads()));
    }
    if words.is_empty() {
        return Vec::new();
    }
    assert_eq!(words.len(), proposed.len(), "one proposal record per word");
    let morpher = Morpher::new(g, usize::MAX);
    let buckets_per_word: Vec<TimedConfirmedBuckets> = pool.install(|| {
        words
            .par_iter()
            .zip(proposed.par_iter())
            .map(|(word, proposal)| {
                let _concurrency = probe.map(test_confirmation_concurrency::Guard::enter);
                let t0 = word_timer::start();
                let run = filter_then_confirm(
                    g,
                    owners,
                    &morpher,
                    &proposal.filter,
                    &proposal.candidates,
                    word,
                    ConfirmDetail::Plain,
                );
                (run.buckets, run.confirm.stop, t0.elapsed())
            })
            .collect()
    });
    finish_confirmed(proposed, buckets_per_word)
}

fn finish_confirmed(
    proposed: Vec<ProposedWord>,
    buckets_per_word: Vec<TimedConfirmedBuckets>,
) -> Vec<(FomaOutcome, Duration)> {
    proposed
        .into_iter()
        .zip(buckets_per_word)
        .map(
            |(proposal, (buckets, confirmation_stop, confirm_elapsed))| {
                let candidates_generated = proposal.candidates.len();
                let mut analyses = Vec::new();
                let mut structured = Vec::new();
                // A stopped confirmation returns a prefix of the analyses, so none are returned.
                for bucket in buckets.into_iter().filter(|_| !confirmation_stop.any()) {
                    for (wa, join, surface) in bucket {
                        structured.push(wa);
                        analyses.push((join, surface));
                    }
                }
                let outcome = FomaOutcome {
                    confirmation_stop,
                    confirmed: structured.len(),
                    analyses,
                    structured,
                    candidates_generated,
                    peel_used: proposal.peel_used,
                    peel_chain_depth_error: proposal.peel_chain_depth_error,
                };
                (outcome, proposal.propose_elapsed + confirm_elapsed)
            },
        )
        .collect()
}
