//! Per-stratum analysis/synthesis orchestration and the affix-template battery.
//!
//! Composes `crate::rewrite`, `crate::morph`, and `crate::cascade` into the per-stratum drivers,
//! porting C#'s `AnalysisStratumRule` (prules, then interleaved templates and the mrule cascade,
//! then shape-merge dedup), `SynthesisStratumRule`, the affix-template rules, and `RuleBatch` (a
//! union of rule outputs; disjunctive = early exit).
//!
//! A `WordBudget` owns one allowance across analysis, lookup and confirmation. Scoped
//! matcher calls consume that same allowance inside traversal and candidate expansion.
//! Exhaustion unwinds the descent and marks the result incomplete.

use crate::observations::{CutCause, Decision, Recorder, TemplateClause};
use std::cell::Cell;
use std::rc::Rc;
use web_time::Duration;

use crate::analysis_state_key::AnalysisStateKey;
use pg_featstruct::{is_unifiable, subsumes, subtract, union};
use pg_grammar_model::model::{
    AllomorphId, AllomorphOwner, Grammar, MRuleId, MorphRuleDef, MorphRuleOrder, PRuleId, SlotDef,
    StratumId, TemplateId,
};
use pg_shape::Shape;
use rustc_hash::FxHashMap as HashMap;

/// Lexicon access injected so compounding analysis can prune non-heads against the lexicon without
/// `pg-rules` depending on `pg-parse` (the dependency runs the other way). `search` matches
/// `RootAllomorphIndex::search`'s return shape, so `pg-parse` hands its own method straight in.
///
/// Only the lexicon *search* crosses the boundary — do not widen this beyond a raw shape search.
/// The syntactic-FS and MPR-productivity checks that follow each matched root, the per-allomorph
/// resolution, and the per-subrule dedup all stay on this side (`morph::resolve_non_head_roots`),
/// because `Grammar` already carries everything they need. `+ Sync` so parallelizing batch parsing
/// later is not a breaking API change.
///
/// A plain closure `Fn(StratumId, &Shape, Option<&StatsCollector>) -> Vec<ResolvedRoot>` is a lookup with no prefix answer.
pub trait NonHeadLookup: Sync {
    fn search(
        &self,
        stratum: StratumId,
        shape: &Shape,
        stats: Option<&StatsCollector>,
    ) -> Vec<crate::word::ResolvedRoot>;

    /// For a compounding rule whose non-head must unify with `non_head_required` and share a feature with `non_head_prod` (or any root, when it is empty): element `k` says whether some root of `stratum`'s lexicon that does both can match the first `k` segments of `shape`.
    /// `None` means no answer, and the caller must search every split as it always did (also when the work budget ran out, or roots the grammar does not own are in play).
    /// A `false` is a promise: `search` on any verbatim copy of that prefix returns no root the rule would keep.
    fn eligible_prefix_ends(
        &self,
        _stratum: StratumId,
        _non_head_required: pg_featstruct::FsId,
        _non_head_prod: &pg_grammar_model::model::MprSet,
        _shape: &Shape,
    ) -> Option<Vec<bool>> {
        None
    }

    /// The lazy first-member walks of `shape`, taken over by the answer: its `roots_at(start, k, key)` is exactly what `search(stratum, key)` returns when `key` is a verbatim copy of segments `start..k`, and costs no more.
    /// `None` means no answer, and the caller must search as it always did.
    fn prefix_roots(
        &self,
        _stratum: StratumId,
        _shape: Shape,
    ) -> Option<Box<dyn PrefixRoots + '_>> {
        None
    }
}

/// The first-member walks of one shape that `NonHeadLookup::prefix_roots` hands out, one per start.
pub trait PrefixRoots {
    /// What `search` returns on `key`, a verbatim copy of the walked shape's segments from `start` to `end`; `None` when the work budget ran out, and the caller must search instead.
    fn roots_at(
        &mut self,
        start: usize,
        end: usize,
        key: &Shape,
    ) -> Option<Vec<crate::word::ResolvedRoot>>;
}

impl<F> NonHeadLookup for F
where
    F: Fn(StratumId, &Shape, Option<&StatsCollector>) -> Vec<crate::word::ResolvedRoot> + Sync,
{
    fn search(
        &self,
        stratum: StratumId,
        shape: &Shape,
        stats: Option<&StatsCollector>,
    ) -> Vec<crate::word::ResolvedRoot> {
        self(stratum, shape, stats)
    }
}

pub type NonHeadRootFilter<'a> = &'a dyn NonHeadLookup;

/// Pins a closure to the lookup signature, so its parameter types are inferred; a convenience for callers that have no prefix answer to give.
pub fn lookup_fn<F>(f: F) -> impl NonHeadLookup
where
    F: Fn(StratumId, &Shape, Option<&StatsCollector>) -> Vec<crate::word::ResolvedRoot> + Sync,
{
    f
}

/// The admission unit C#'s `Morpher.RuleSelector` gates: one variant per rule kind with its own
/// selector read site. Rust has no shared `IHCRule` object to hand back, so the caller's closure
/// switches on the variant instead of doing a type test — a deviation in mechanism only, since the
/// SET of admissible rules a predicate computes is what parity requires, not its shape.
///
/// Phonological-rule-level gating has no variant here, deliberately: C#'s own predicate keeps every
/// phonological rule permanently open, so nothing is blocked by the absence.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum RuleRef {
    /// Mirrors C#'s stratum-level gate (`AnalysisLanguageRule`/`SynthesisStratumRule`).
    Stratum(StratumId),
    /// Mirrors C#'s template-level gate (`AnalysisAffixTemplateRule`).
    Template(TemplateId),
    /// The morphological-rule-level gate; one `MRuleId` covers affix-process, compounding, and realizational rules alike.
    MRule(MRuleId),
}

/// The Rust mirror of `Morpher.RuleSelector` (`Func<IHCRule, bool>`) — see `RuleRef`'s doc for
/// exactly which gates this predicate reaches. `None` (every pre-existing caller) means
/// "every rule admitted", byte-identical to C#'s default `rule => true`.
pub type RuleFilter<'a> = &'a (dyn Fn(RuleRef) -> bool + Sync);

/// Decided per stratum by the parse owner from grammar facts. The analyzer receives this decision
/// rather than inspecting grammar-wide partiality or template ownership itself.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FinalTemplateAnalysisPolicy {
    pub enforce: bool,
    pub all_templates_final: bool,
}

/// Synthesis-side override for the final-template rescue gate. Kept separate from analysis policy
/// because synthesis decides against each candidate's own partiality and rule metadata.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FinalTemplateSynthesisPolicy {
    pub always_enforce: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum RuleInvocationRole {
    Ordinary,
    TemplateSlot,
}

use crate::battery::{BatterySet, BatteryWord};
use crate::cache::RuleCache;
use crate::canonical::Canonicals;
use crate::cascade::Cascade;
use crate::required_slots::{RequiredSlotLookahead, RequiredSlotMaterial};
use crate::shared_values::SharedValues;
use crate::stats::{PRuleStatsCtx, StatsCollector};
use crate::trace::{
    FailureReason, TemplateSlotOutcome, TemplateSlotStatus, TraceHandle, TraceSink,
};
use crate::word::{estimate_word_bytes, FinalTemplateState, Word, WordKey};
use crate::word_set::{fold_hash, PositionIndex, Releasing, WordIndex, WordSet};
use crate::{metathesis, morph, rewrite};

#[cfg(test)]
#[path = "stratum/template_analysis_tests.rs"]
mod template_analysis_tests;

/// Where `apply_mrules`/`apply_templates` push each produced word instead of returning an owned `Vec<Word>` for the caller to concatenate -- the fix for the multiplicative re-flattening `docs/research/live-frontier-memory-bound.md` measured (`push` is the stratum's own dedup fold; `remaining`, when set, is `AnalyzerConfig::max_unapplications`'s live budget).
struct WordSink<'x> {
    push: &'x mut dyn FnMut(Word),
    remaining: Option<&'x Cell<usize>>,
}

impl WordSink<'_> {
    /// Once the output cap is reached, further pushes are refused; the descent keeps recursing but stops growing the output.
    fn done(&self) -> bool {
        self.remaining.is_some_and(|r| r.get() == 0)
    }

    fn push(&mut self, w: Word) {
        if !self.done() {
            (self.push)(w);
        }
    }
}

/// `HC_FRONTIER_STATS=1` counters: the peak size of the *live search frontier* the per-arrival
/// cascade builds — the raw cascade's output, its dedup accumulator, the template battery's
/// output, and the interleaved `apply_mrules`/`apply_templates` recursion depth. This is the
/// bound that survived the memo's removal: it measures the in-flight set one call builds, which
/// no retention policy ever bounded
/// (see `docs/research/live-frontier-memory-bound.md`). Off by default; every field is a plain
/// thread-local max, so disabled cost is one cached env read, no allocation.
pub mod frontier_profile {
    use std::cell::Cell;

    thread_local! {
        static ENABLED: Cell<Option<bool>> = const { Cell::new(None) };
        static CUR_DEPTH: Cell<u64> = const { Cell::new(0) };
        static MAX_DEPTH: Cell<u64> = const { Cell::new(0) };
        static MAX_LOCAL_LEN: Cell<u64> = const { Cell::new(0) };
        static MAX_LOCAL_BYTES: Cell<u64> = const { Cell::new(0) };
        static MAX_DEDUP_LEN: Cell<u64> = const { Cell::new(0) };
        static MAX_DEDUP_BYTES: Cell<u64> = const { Cell::new(0) };
        static MAX_RAW_CASCADE_LEN: Cell<u64> = const { Cell::new(0) };
        static MAX_RAW_CASCADE_BYTES: Cell<u64> = const { Cell::new(0) };
        static MAX_TEMPLATE_LEN: Cell<u64> = const { Cell::new(0) };
        static MAX_TEMPLATE_BYTES: Cell<u64> = const { Cell::new(0) };
        static MAX_APPLY_MRULES_LEN: Cell<u64> = const { Cell::new(0) };
        static MAX_APPLY_MRULES_BYTES: Cell<u64> = const { Cell::new(0) };
        static MAX_APPLY_TEMPLATES_LEN: Cell<u64> = const { Cell::new(0) };
        static MAX_APPLY_TEMPLATES_BYTES: Cell<u64> = const { Cell::new(0) };
        static MAX_LIVE_WORDS: Cell<u64> = const { Cell::new(0) };
        static MAX_LIVE_BYTES: Cell<u64> = const { Cell::new(0) };
    }

    /// Cached `HC_FRONTIER_STATS` read (one env lookup per thread).
    pub fn enabled() -> bool {
        ENABLED.with(|c| {
            if let Some(v) = c.get() {
                return v;
            }
            let v = std::env::var("HC_FRONTIER_STATS").is_ok();
            c.set(Some(v));
            v
        })
    }

    /// RAII depth tracker for the mutually-recursive `apply_mrules`/`apply_templates`
    /// descent: construct on entry to a frame, drop restores the caller's
    /// depth. Only ever constructed when `enabled()` (via `.then(DepthGuard::enter)`), so the
    /// no-op cost when disabled is a single `bool` check, no `Cell` traffic.
    pub struct DepthGuard;
    impl DepthGuard {
        pub fn enter() -> Self {
            let d = CUR_DEPTH.with(|c| {
                let d = c.get() + 1;
                c.set(d);
                d
            });
            MAX_DEPTH.with(|c| c.set(c.get().max(d)));
            DepthGuard
        }
    }
    impl Drop for DepthGuard {
        fn drop(&mut self) {
            CUR_DEPTH.with(|c| c.set(c.get().saturating_sub(1)));
        }
    }

    /// The live recursion depth right now, for callers combining it with a durable accumulator's own length into one live-word estimate.
    pub fn current_depth() -> u64 {
        CUR_DEPTH.with(Cell::get)
    }

    macro_rules! recorder {
        ($fn_name:ident, $len_cell:ident, $bytes_cell:ident) => {
            pub fn $fn_name(len: usize, bytes: usize) {
                $len_cell.with(|c| c.set(c.get().max(len as u64)));
                $bytes_cell.with(|c| c.set(c.get().max(bytes as u64)));
            }
        };
    }
    recorder!(record_local, MAX_LOCAL_LEN, MAX_LOCAL_BYTES);
    recorder!(record_dedup, MAX_DEDUP_LEN, MAX_DEDUP_BYTES);
    recorder!(
        record_raw_cascade,
        MAX_RAW_CASCADE_LEN,
        MAX_RAW_CASCADE_BYTES
    );
    recorder!(record_template, MAX_TEMPLATE_LEN, MAX_TEMPLATE_BYTES);
    recorder!(
        record_apply_mrules,
        MAX_APPLY_MRULES_LEN,
        MAX_APPLY_MRULES_BYTES
    );
    recorder!(
        record_apply_templates,
        MAX_APPLY_TEMPLATES_LEN,
        MAX_APPLY_TEMPLATES_BYTES
    );

    /// The size of the one durable per-stratum dedup accumulator plus the live recursion depth at
    /// the moment a word reached it -- the direct replacement metric for the removed
    /// `apply_mrules`/`apply_templates` `Vec<Word>` lengths above, which this accumulator's own
    /// length now bounds instead of multiplying (`docs/research/live-frontier-memory-bound.md`).
    pub fn record_live_words(live: u64) {
        MAX_LIVE_WORDS.with(|c| c.set(c.get().max(live)));
    }

    /// Bytes-denominated companion to [`record_live_words`]: the caller's own running total of
    /// `crate::word::estimate_word_bytes` over every `Word` this stratum call has retained so far
    /// (pushed as a new canonical or folded into one's `alternatives` — either way the payload is
    /// retained, so both count), independent of the word-count metric above (a plain frontier
    /// depth, not a byte quantity, so it has no byte analog to add in here).
    pub fn record_live_bytes(bytes: u64) {
        MAX_LIVE_BYTES.with(|c| c.set(c.get().max(bytes)));
    }

    /// One word's whole cumulative frontier picture -- snapshot only, never reset.
    #[derive(Debug, Clone, Copy, Default)]
    pub struct FrontierProfileSnapshot {
        pub max_depth: u64,
        pub max_local_len: u64,
        pub max_local_bytes: u64,
        pub max_dedup_len: u64,
        pub max_dedup_bytes: u64,
        pub max_raw_cascade_len: u64,
        pub max_raw_cascade_bytes: u64,
        pub max_template_len: u64,
        pub max_template_bytes: u64,
        pub max_apply_mrules_len: u64,
        pub max_apply_mrules_bytes: u64,
        pub max_apply_templates_len: u64,
        pub max_apply_templates_bytes: u64,
        pub max_live_words: u64,
        pub max_live_bytes: u64,
    }

    pub fn snapshot() -> FrontierProfileSnapshot {
        FrontierProfileSnapshot {
            max_depth: MAX_DEPTH.with(Cell::get),
            max_local_len: MAX_LOCAL_LEN.with(Cell::get),
            max_local_bytes: MAX_LOCAL_BYTES.with(Cell::get),
            max_dedup_len: MAX_DEDUP_LEN.with(Cell::get),
            max_dedup_bytes: MAX_DEDUP_BYTES.with(Cell::get),
            max_raw_cascade_len: MAX_RAW_CASCADE_LEN.with(Cell::get),
            max_raw_cascade_bytes: MAX_RAW_CASCADE_BYTES.with(Cell::get),
            max_template_len: MAX_TEMPLATE_LEN.with(Cell::get),
            max_template_bytes: MAX_TEMPLATE_BYTES.with(Cell::get),
            max_apply_mrules_len: MAX_APPLY_MRULES_LEN.with(Cell::get),
            max_apply_mrules_bytes: MAX_APPLY_MRULES_BYTES.with(Cell::get),
            max_apply_templates_len: MAX_APPLY_TEMPLATES_LEN.with(Cell::get),
            max_apply_templates_bytes: MAX_APPLY_TEMPLATES_BYTES.with(Cell::get),
            max_live_words: MAX_LIVE_WORDS.with(Cell::get),
            max_live_bytes: MAX_LIVE_BYTES.with(Cell::get),
        }
    }

    /// Clear per-word frontier maxima on this thread while preserving the cached env gate.
    pub fn reset() {
        CUR_DEPTH.with(|c| c.set(0));
        MAX_DEPTH.with(|c| c.set(0));
        MAX_LOCAL_LEN.with(|c| c.set(0));
        MAX_LOCAL_BYTES.with(|c| c.set(0));
        MAX_DEDUP_LEN.with(|c| c.set(0));
        MAX_DEDUP_BYTES.with(|c| c.set(0));
        MAX_RAW_CASCADE_LEN.with(|c| c.set(0));
        MAX_RAW_CASCADE_BYTES.with(|c| c.set(0));
        MAX_TEMPLATE_LEN.with(|c| c.set(0));
        MAX_TEMPLATE_BYTES.with(|c| c.set(0));
        MAX_APPLY_MRULES_LEN.with(|c| c.set(0));
        MAX_APPLY_MRULES_BYTES.with(|c| c.set(0));
        MAX_APPLY_TEMPLATES_LEN.with(|c| c.set(0));
        MAX_APPLY_TEMPLATES_BYTES.with(|c| c.set(0));
        MAX_LIVE_WORDS.with(|c| c.set(0));
        MAX_LIVE_BYTES.with(|c| c.set(0));
    }

    /// Test-only control the real `HC_FRONTIER_STATS=1` env gate can't give unit tests: force this
    /// thread's counters on and zero them, independent of process environment and other threads.
    #[cfg(test)]
    pub fn test_reset_and_enable() {
        ENABLED.with(|c| c.set(Some(true)));
        CUR_DEPTH.with(|c| c.set(0));
        MAX_DEPTH.with(|c| c.set(0));
        MAX_LOCAL_LEN.with(|c| c.set(0));
        MAX_LOCAL_BYTES.with(|c| c.set(0));
        MAX_DEDUP_LEN.with(|c| c.set(0));
        MAX_DEDUP_BYTES.with(|c| c.set(0));
        MAX_RAW_CASCADE_LEN.with(|c| c.set(0));
        MAX_RAW_CASCADE_BYTES.with(|c| c.set(0));
        MAX_TEMPLATE_LEN.with(|c| c.set(0));
        MAX_TEMPLATE_BYTES.with(|c| c.set(0));
        MAX_APPLY_MRULES_LEN.with(|c| c.set(0));
        MAX_APPLY_MRULES_BYTES.with(|c| c.set(0));
        MAX_APPLY_TEMPLATES_LEN.with(|c| c.set(0));
        MAX_APPLY_TEMPLATES_BYTES.with(|c| c.set(0));
        MAX_LIVE_WORDS.with(|c| c.set(0));
        MAX_LIVE_BYTES.with(|c| c.set(0));
    }
}

/// One word's work allowance across analysis, lookup and confirmation, with one shared deadline.
///
/// Analysis may spend the whole work cap. Lookup and confirmation may spend up to the cap plus one sixteenth of it
/// (the reserve; none under 16), so a word whose total work is within the cap never stops, and a word's total never
/// exceeds `cap + cap / 16`. Once analysis reaches the cap it stops for good and `capped()` reports it.
pub struct WordBudget {
    work: pg_fst::work::WorkBudget,
    work_cap: usize,
    analysis_capped: Cell<bool>,
    /// This word's unapplication graph over shapes; see `crate::shape_graph`.
    shape_graph: crate::shape_graph::ShapeGraph,
}

/// The reserve is this fraction of the work cap; it sits on top of the cap, for confirming candidates analysis had already found.
const CONFIRMATION_RESERVE_DIVISOR: usize = 16;

impl WordBudget {
    /// A parse allowance: the cap plus its confirmation reserve.
    pub fn new(work_cap: usize) -> Self {
        let reserve = if work_cap >= CONFIRMATION_RESERVE_DIVISOR {
            work_cap / CONFIRMATION_RESERVE_DIVISOR
        } else {
            0
        };
        Self::with_reserve(work_cap, reserve)
    }

    /// An exact allowance for synthesis and generation, which have no analysis phase to protect a reserve for.
    pub fn without_reserve(work_cap: usize) -> Self {
        Self::with_reserve(work_cap, 0)
    }

    fn with_reserve(work_cap: usize, reserve: usize) -> Self {
        let work = pg_fst::work::WorkBudget::new(work_cap.saturating_add(reserve));
        Self {
            shape_graph: crate::shape_graph::ShapeGraph::new(work.clone()),
            work,
            work_cap,
            analysis_capped: Cell::new(false),
        }
    }

    pub fn with_timeout(mut self, timeout: Option<Duration>) -> Self {
        self.work = self.work.with_timeout(timeout);
        self
    }

    /// Ceiling on capture state held at once while matching (`None` = unbounded); see `pg_fst::work::DEFAULT_RETAINED_CAP_BYTES`.
    pub fn with_retained_cap(mut self, cap: Option<usize>) -> Self {
        self.work = self.work.with_retained_cap(cap);
        self
    }

    /// Ceiling for the parser's counted per-word retained state (`None` means unbounded).
    pub fn with_word_cap(mut self, cap: Option<usize>) -> Self {
        self.work = self.work.with_word_cap(cap);
        self
    }

    /// Whether the parser-state ceiling stopped this word.
    pub fn word_capped(&self) -> bool {
        self.work.word_capped()
    }

    /// Whether the retained-capture ceiling, rather than the step cap, stopped the search. `capped()` is also true then.
    pub fn capture_capped(&self) -> bool {
        self.work.retained_capped()
    }

    /// The word's shape graph.
    pub(crate) fn shape_graph(&self) -> &crate::shape_graph::ShapeGraph {
        &self.shape_graph
    }

    pub fn enter(&self) -> pg_fst::work::WorkScope {
        self.work.enter()
    }

    /// Whether analysis may not start another unit of work: it has spent the whole cap. Latches, and is checked only where a unit follows, so a word that needs no more than the cap never trips it.
    pub fn analysis_exhausted(&self) -> bool {
        if self.work.used() >= self.work_cap {
            self.analysis_capped.set(true);
        }
        self.analysis_capped.get()
    }

    fn over_budget(&self) -> bool {
        if self.work.used() > self.work_cap {
            self.analysis_capped.set(true);
        }
        self.analysis_capped.get() || self.work.stopped()
    }

    fn synthesis_over_budget(&self) -> bool {
        !self.work.consume()
    }

    /// One analysis unit: refused once analysis holds the whole cap.
    pub fn analysis_unit(&self) -> bool {
        !self.analysis_exhausted() && self.work.consume()
    }

    #[inline]
    fn tick(&self) -> bool {
        if self.work.used() >= self.work_cap {
            self.analysis_capped.set(true);
            return false;
        }
        !(self.analysis_capped.get() || self.work.stopped()) && self.work.consume()
    }

    /// A bounded sub-search stopped at its fixed depth (the affixed non-head of a compound rule that sets an option, #905): the word is capped though its search ran on.
    pub fn depth_capped(&self) -> bool {
        self.work.depth_capped()
    }

    pub fn capped(&self) -> bool {
        self.analysis_capped.get() || self.work.capped()
    }

    pub fn search_stopped(&self) -> bool {
        self.capped() || self.capture_capped() || self.word_capped() || self.timed_out()
    }

    pub fn work_limit_reached(&self) -> bool {
        self.analysis_capped.get()
            || (self.work.capped() && !self.work.retained_capped() && !self.work.word_capped())
    }

    pub fn timed_out(&self) -> bool {
        self.work.timed_out()
    }

    /// The ceiling that stopped this word's search, or `None` while it has allowance.
    pub fn cut_cause(&self) -> Option<CutCause> {
        if self.word_capped() || self.capture_capped() {
            Some(CutCause::PathCap)
        } else if self.capped() || self.timed_out() {
            Some(CutCause::Budget)
        } else {
            None
        }
    }

    /// Total work reserved, never exceeding the cap plus its reserve.
    pub fn work_steps(&self) -> usize {
        self.work.used()
    }
}
mod required_slot_check;

#[cfg(test)]
mod required_slot_lookahead_tests;
#[cfg(test)]
mod required_slot_order_tests;
#[cfg(test)]
mod required_slot_review_tests;

#[cfg(test)]
mod shape_graph_tests;

#[cfg(test)]
mod word_budget_tests;

#[cfg(test)]
mod final_template_policy_tests;

#[cfg(test)]
mod template_slot_sharing_tests;

#[inline]
fn analysis_state_after_mrule(
    role: RuleInvocationRole,
    is_realizational: bool,
) -> FinalTemplateState {
    match (role, is_realizational) {
        (_, true) | (RuleInvocationRole::TemplateSlot, false) => FinalTemplateState::None,
        (RuleInvocationRole::Ordinary, false) => FinalTemplateState::NonTemplate,
    }
}

/// Configuration for a stratum (un)application run. C# reads these off the `Morpher`; here they are
/// explicit so callers/tests can pin them.
#[derive(Clone, Copy, Debug)]
pub struct AnalyzerConfig {
    /// Mirrors C# `Morpher.MergeEquivalentAnalyses` (default `true`): collapse this stratum's
    /// candidates that share an analysis state (or an equal `WordKey` differing only in
    /// syntactic FS) into one canonical word, folding the repeats into its `Word::alternatives`. A
    /// de-duplication, not a pruning — synthesis re-expands them.
    pub merge_equivalent: bool,
    /// Mirrors C# `Morpher.MaxUnapplications`: stop once the analysis output reaches this many
    /// candidates (`0` = unlimited).
    pub max_unapplications: usize,
    /// Mirrors C# `Morpher.MaxStemCount` (default `2`): refuse to unapply a compounding rule once
    /// `non_heads.len() + 1 >= max_stem_count`. Without it, a compounding subrule whose patterns
    /// are "1+ of any segment" matches every split of every substring at every depth — a
    /// Catalan-scale blowup that burns the whole work cap.
    pub max_stem_count: u32,
    /// When enabled, reject an allomorph analysis match if repeated copies of an input part
    /// disagree in segment count or feature unifiability. Indeterminate captures are retained.
    pub prune_disagreeing_copies: bool,
    /// Mirrors Machine `Morpher.RemoveRedundantDeletionUnapplications` (default `true`): a one-subrule, one-node pure-deletion rule skips re-insertions that only repeat the candidate another gap builds.
    pub remove_redundant_deletion_unapplications: bool,
    /// Mirrors C# `Morpher.RequiredSlotLookahead` (default `On`): drop template partials whose required slot can no longer find the segments its affix inserts.
    pub required_slot_lookahead: RequiredSlotLookahead,
}

impl Default for AnalyzerConfig {
    fn default() -> Self {
        AnalyzerConfig {
            merge_equivalent: true,
            max_unapplications: 0,
            max_stem_count: 2,
            prune_disagreeing_copies: true,
            remove_redundant_deletion_unapplications: true,
            required_slot_lookahead: RequiredSlotLookahead::default(),
        }
    }
}

/// The result of running a stratum's analysis (unapplication) rule.
pub struct StratumAnalysis {
    /// The deduplicated candidate set (the post-prule input word is always the first element — the
    /// "nothing unapplied" candidate that C# seeds `output` with).
    pub words: Vec<Word>,
    /// Whether the work cap fired (partial results). See the module docs.
    pub capped: bool,
}

/// `StratumAnalysis` with the candidate set as the analysis built it, each word stored against the analysis' input.
pub struct StoredStratumAnalysis {
    /// The deduplicated candidate set, the post-prule input word first.
    pub words: Canonicals,
    /// Whether the work cap fired (partial results).
    pub capped: bool,
}

impl StoredStratumAnalysis {
    /// The analysis with every word built.
    pub fn into_analysis(self) -> StratumAnalysis {
        StratumAnalysis {
            words: self.words.into_words(),
            capped: self.capped,
        }
    }
}

/// The caller's root check for the last-analysed stratum's output words.
#[derive(Copy, Clone)]
pub struct RootGate<'a> {
    /// Whether any root matches a word. It must answer from the word's shape and stratum alone and spend none of the word's work.
    pub has_root: &'a dyn Fn(&Word) -> bool,
    /// The check is not asked while the stratum holds fewer output words than this, so an ordinary word never pays for it.
    pub from_words: usize,
}

// Analysis stratum rule.

/// Analyze (unapply) `input` through `stratum` — a faithful port of C#'s `AnalysisStratumRule`.
/// The primary analysis entry point: lexical lookup runs this per stratum, deepest first, and
/// matches root allomorphs against each candidate's shape.
pub fn analyze_stratum(
    g: &Grammar,
    stratum: StratumId,
    input: Word,
    cfg: &AnalyzerConfig,
    budget: &WordBudget,
) -> StratumAnalysis {
    analyze_stratum_filtered(g, stratum, input, cfg, None, None, budget)
}

/// Identical to `analyze_stratum`, plus the compounding non-head root filter (C#'s
/// `AnalysisCompoundingRule.Apply` root-allomorph-search gate). Production callers pass
/// `Some(cache)` — the cache is built once per `Morpher` and shared across every stratum,
/// candidate, and worker of a parse. `None` recompiles matchers per call, which is what the
/// unfiltered entry points above hand in: hand-built fixtures do not always register their
/// `AffixAllomorphDef.id`s in `Grammar::allomorph_owners`, which the cache requires — see
/// `crate::cache`'s module doc.
pub fn analyze_stratum_filtered(
    g: &Grammar,
    stratum: StratumId,
    input: Word,
    cfg: &AnalyzerConfig,
    non_head_root_filter: Option<NonHeadRootFilter>,
    cache: Option<&RuleCache>,
    budget: &WordBudget,
) -> StratumAnalysis {
    analyze_stratum_filtered_ruled(
        g,
        stratum,
        input,
        cfg,
        non_head_root_filter,
        None,
        cache,
        budget,
    )
}

/// Identical to `analyze_stratum_filtered`, plus the morphological-rule/template-level
/// selector — see `RuleFilter`. `None` admits every rule, exactly as passing no filter does.
#[allow(clippy::too_many_arguments)]
pub fn analyze_stratum_filtered_ruled(
    g: &Grammar,
    stratum: StratumId,
    input: Word,
    cfg: &AnalyzerConfig,
    non_head_root_filter: Option<NonHeadRootFilter>,
    rule_filter: Option<RuleFilter>,
    cache: Option<&RuleCache>,
    budget: &WordBudget,
) -> StratumAnalysis {
    analyze_stratum_filtered_ruled_traced(
        g,
        stratum,
        input,
        cfg,
        non_head_root_filter,
        rule_filter,
        cache,
        budget,
        None,
        &crate::trace::NoopSink,
        TraceHandle::DUMMY,
    )
}

/// `analyze_stratum_filtered_ruled`'s traced sibling — identical in every other respect.
/// The intended caller is `pg_parse::Morpher::parse_word_selected_traced`; see `crate::morph`'s
/// analysis-tracing docs and `StratumAnalyzer`'s `trace`/`parent` fields. `stats` is `None` for
/// every existing caller — gated collection is `pg-parse`'s decision, not this layer's.
#[allow(clippy::too_many_arguments)]
pub fn analyze_stratum_filtered_ruled_traced(
    g: &Grammar,
    stratum: StratumId,
    input: Word,
    cfg: &AnalyzerConfig,
    non_head_root_filter: Option<NonHeadRootFilter>,
    rule_filter: Option<RuleFilter>,
    cache: Option<&RuleCache>,
    budget: &WordBudget,
    stats: Option<&StatsCollector>,
    trace: &dyn TraceSink,
    parent: TraceHandle,
) -> StratumAnalysis {
    analyze_stratum_filtered_ruled_traced_with_policy(
        g,
        stratum,
        input,
        cfg,
        non_head_root_filter,
        rule_filter,
        cache,
        budget,
        &SharedValues::default(),
        FinalTemplateAnalysisPolicy::default(),
        stats,
        trace,
        parent,
    )
}

/// Policy-aware sibling of `analyze_stratum_filtered_ruled_traced`. Existing wrappers keep
/// pruning disabled for API compatibility; production parse callers use this sibling after
/// selecting a policy from the grammar's precomputed facts.
#[allow(clippy::too_many_arguments)]
pub fn analyze_stratum_filtered_ruled_traced_with_policy(
    g: &Grammar,
    stratum: StratumId,
    input: Word,
    cfg: &AnalyzerConfig,
    non_head_root_filter: Option<NonHeadRootFilter>,
    rule_filter: Option<RuleFilter>,
    cache: Option<&RuleCache>,
    budget: &WordBudget,
    values: &SharedValues,
    policy: FinalTemplateAnalysisPolicy,
    stats: Option<&StatsCollector>,
    trace: &dyn TraceSink,
    parent: TraceHandle,
) -> StratumAnalysis {
    analyze_last_stratum(
        g,
        stratum,
        input,
        cfg,
        non_head_root_filter,
        rule_filter,
        cache,
        budget,
        values,
        policy,
        stats,
        trace,
        parent,
        None,
    )
    .into_analysis()
}

/// `analyze_stratum_filtered_ruled_traced_with_policy` for a stratum whose outputs feed no later stratum, its candidate set left as the analysis built it. With a `root_gate`, once the output has grown to `RootGate::from_words` words, a word no root matches keeps its place in the output and in the visited set but none of the alternatives that fold into it: nothing can be synthesized from it, so they would never be read. The words, their order and the work are the same either way.
#[allow(clippy::too_many_arguments)]
pub fn analyze_last_stratum(
    g: &Grammar,
    stratum: StratumId,
    input: Word,
    cfg: &AnalyzerConfig,
    non_head_root_filter: Option<NonHeadRootFilter>,
    rule_filter: Option<RuleFilter>,
    cache: Option<&RuleCache>,
    budget: &WordBudget,
    values: &SharedValues,
    policy: FinalTemplateAnalysisPolicy,
    stats: Option<&StatsCollector>,
    trace: &dyn TraceSink,
    parent: TraceHandle,
    root_gate: Option<RootGate>,
) -> StoredStratumAnalysis {
    let _work_scope = budget.enter();
    StratumAnalyzer::new(
        g,
        stratum,
        *cfg,
        non_head_root_filter,
        rule_filter,
        cache,
        budget,
        values,
        policy,
        stats,
        trace,
        parent,
    )
    .analyze(input, root_gate)
}

/// The stratum orchestrator. Borrows the caller's `WordBudget` rather than owning its own work counter.
struct StratumAnalyzer<'g, 'f, 'r, 'c, 'b, 't> {
    g: &'g Grammar,
    stratum_id: StratumId,
    stratum: &'g pg_grammar_model::model::StratumDef,
    order: MorphRuleOrder,
    /// The stratum's morphological rules reversed; the cascade indexes this list, so the closure maps `i -> reversed[i]` to record the correct `MRuleId`.
    reversed_mrules: Vec<MRuleId>,
    cfg: AnalyzerConfig,
    budget: &'b WordBudget,
    /// The parse's shared shapes and syntactic feature structures; every word this stratum produces points into it.
    values: &'b SharedValues,
    /// The non-head lexicon filter, or `None` for unfiltered. See `NonHeadRootFilter`.
    non_head_root_filter: Option<NonHeadRootFilter<'f>>,
    /// The mrule/template selector, or `None` to admit every rule. See `RuleFilter`.
    rule_filter: Option<RuleFilter<'r>>,
    /// Per `MRuleId`, whether the selector admits it, decided once at construction; `None` when no selector restricts the parse.
    admitted_mrules: Option<Vec<bool>>,
    /// The compile-once FST cache; `None` recompiles per call. See `analyze_stratum_filtered` for why the fallback is still needed.
    cache: Option<&'c RuleCache>,
    /// The gated `--stats` collector, or `None` when stats collection is off; see `crate::stats`.
    stats: Option<&'b StatsCollector>,
    /// Caller-decided final-template prune policy for this stratum.
    policy: FinalTemplateAnalysisPolicy,
    /// The analysis-side trace sink; every entry point but `analyze_stratum_filtered_ruled_traced` passes `NoopSink`.
    trace: &'t dyn TraceSink,
    trace_mode: crate::trace::TraceMode<'t>,
    /// The ambient trace cursor; call sites resolve `word.trace.unwrap_or(parent)` so successful (un)applications nest under the deepest event on that branch.
    parent: TraceHandle,
    /// The stratum's templates' reversed slot sequences, built on the first untraced battery.
    slot_trie: std::cell::OnceCell<SlotTrie>,
    /// The look-ahead tables when there is no `RuleCache` to hold them.
    fallback_material: std::cell::OnceCell<Vec<RequiredSlotMaterial>>,
}

/// Per `MRuleId`, whether `rule_filter` admits it; `None` for no selector.
fn admitted_mrule_flags(g: &Grammar, rule_filter: Option<RuleFilter>) -> Option<Vec<bool>> {
    rule_filter.map(|f| {
        (0..g.mrules.len())
            .map(|i| f(RuleRef::MRule(MRuleId(i as u32))))
            .collect()
    })
}

/// Templates' slots in walk order (last first), sharing a node only while every walked slot is identical.
struct SlotTrie {
    nodes: Vec<SlotTrieNode>,
}

struct SlotTrieNode {
    /// Slots walked from the root to reach this node.
    depth: usize,
    /// The `(template, slot index)` of one slot this edge stands for; `None` at the root.
    slot: Option<(TemplateId, usize)>,
    children: Vec<usize>,
    /// Battery positions of the templates whose walk ends here (their first slot, or no slots).
    terminal: Vec<usize>,
    /// Battery positions of every template whose walk passes through here.
    below: Vec<usize>,
}

/// The per-call state of the shared walk: one flag per template (admitted, and dead once its look-ahead fails), and each template's outputs.
struct TrieWalk<'i> {
    admitted: Vec<bool>,
    dead: Vec<bool>,
    outs: Vec<BatterySet<'i>>,
}

impl TrieWalk<'_> {
    fn live(&self, pos: usize) -> bool {
        self.admitted[pos] && !self.dead[pos]
    }
}

/// The slots fired for template `pos` on this path; empty outside shadow mode.
fn fired_of(fired: &[Vec<usize>], pos: usize) -> &[usize] {
    fired.get(pos).map_or(&[], Vec::as_slice)
}

impl SlotTrie {
    const ROOT: usize = 0;

    fn build(g: &Grammar, templates: &[TemplateId]) -> Self {
        let mut nodes = vec![SlotTrieNode {
            depth: 0,
            slot: None,
            children: Vec::new(),
            terminal: Vec::new(),
            below: Vec::new(),
        }];
        for (pos, &tid) in templates.iter().enumerate() {
            let slots = &g.templates[tid.0 as usize].slots;
            let mut cur = Self::ROOT;
            nodes[cur].below.push(pos);
            for index in (0..slots.len()).rev() {
                let slot = &slots[index];
                let existing = nodes[cur].children.iter().copied().find(|&child| {
                    let (other_tid, other_index) =
                        nodes[child].slot.expect("only the root has no slot");
                    let other = &g.templates[other_tid.0 as usize].slots[other_index];
                    other.rules == slot.rules && slot_optional(other) == slot_optional(slot)
                });
                cur = match existing {
                    Some(child) => child,
                    None => {
                        nodes.push(SlotTrieNode {
                            depth: nodes[cur].depth + 1,
                            slot: Some((tid, index)),
                            children: Vec::new(),
                            terminal: Vec::new(),
                            below: Vec::new(),
                        });
                        let child = nodes.len() - 1;
                        nodes[cur].children.push(child);
                        child
                    }
                };
                nodes[cur].below.push(pos);
            }
            nodes[cur].terminal.push(pos);
        }
        SlotTrie { nodes }
    }

    fn slot<'g>(&self, g: &'g Grammar, node: usize) -> &'g SlotDef {
        let (tid, index) = self.nodes[node].slot.expect("only the root has no slot");
        &g.templates[tid.0 as usize].slots[index]
    }
}

impl<'g, 'f, 'r, 'c, 'b, 't> StratumAnalyzer<'g, 'f, 'r, 'c, 'b, 't> {
    #[allow(clippy::too_many_arguments)]
    fn new(
        g: &'g Grammar,
        stratum_id: StratumId,
        cfg: AnalyzerConfig,
        non_head_root_filter: Option<NonHeadRootFilter<'f>>,
        rule_filter: Option<RuleFilter<'r>>,
        cache: Option<&'c RuleCache>,
        budget: &'b WordBudget,
        values: &'b SharedValues,
        policy: FinalTemplateAnalysisPolicy,
        stats: Option<&'b StatsCollector>,
        trace: &'t dyn TraceSink,
        parent: TraceHandle,
    ) -> Self {
        let stratum = &g.strata[stratum_id.0 as usize];
        let admitted_mrules = admitted_mrule_flags(g, rule_filter);
        // A selector-excluded rule is neither attempted nor charged by the cascade.
        let reversed_mrules: Vec<MRuleId> = stratum
            .mrules
            .iter()
            .rev()
            .copied()
            .filter(|id| admitted_mrules.as_ref().is_none_or(|a| a[id.0 as usize]))
            .collect();
        StratumAnalyzer {
            g,
            stratum_id,
            stratum,
            order: stratum.mrule_order,
            reversed_mrules,
            cfg,
            budget,
            values,
            non_head_root_filter,
            rule_filter,
            admitted_mrules,
            cache,
            stats,
            policy,
            trace,
            trace_mode: trace.mode(),
            parent,
            slot_trie: std::cell::OnceCell::new(),
            fallback_material: std::cell::OnceCell::new(),
        }
    }

    /// Rule admission — `true` when no filter was supplied, matching C#'s `rule => true` default.
    #[inline]
    fn rule_admitted(&self, r: RuleRef) -> bool {
        match (r, &self.admitted_mrules) {
            (RuleRef::MRule(id), Some(admitted)) => admitted[id.0 as usize],
            _ => self.rule_filter.is_none_or(|f| f(r)),
        }
    }

    /// True when the selector excludes every rule of a non-empty `slot`, so its batch can produce nothing.
    fn slot_fully_excluded(&self, slot: &SlotDef) -> bool {
        !slot.rules.is_empty()
            && self
                .admitted_mrules
                .as_ref()
                .is_some_and(|a| !slot.rules.iter().any(|id| a[id.0 as usize]))
    }

    /// The order-independent state key for `w` (`AnalyzerConfig::merge_equivalent`'s fold key), with each rule's count saturated at its `max_apps` -- the only reader compares `count >= max_apps`, so counts above it are behaviorally identical (C# does not saturate, `AnalysisStateKey.cs:14-34` -- deliberate divergence).
    fn state_key(&self, w: &Word) -> AnalysisStateKey {
        crate::analysis_state_key::key_of(w, &|id| self.max_apps(id))
    }

    fn max_apps(&self, id: MRuleId) -> u32 {
        u32::from(self.g.mrules[id.0 as usize].max_apps())
    }

    /// True once the shared budget is exhausted; delegates to the shared `WordBudget`.
    fn over_budget(&self) -> bool {
        self.budget.over_budget()
    }

    /// Record `w` as abandoned by the ceiling that stopped the search, so a cut path is never silent.
    fn cut(&self, w: &Word) {
        if let (Some(recorder), Some(cause)) = (self.trace_mode.recorder(), self.budget.cut_cause())
        {
            recorder.record_terminal(
                w,
                Decision::Cut {
                    cause,
                    stratum: w.stratum,
                },
            );
        }
    }

    fn tick(&self) -> bool {
        self.budget.tick()
    }

    fn edge_candidates<'a>(
        &'a self,
        w: &Word,
        mut rules: impl Iterator<Item = MRuleId>,
    ) -> Option<crate::morph::edge_index::EdgeCandidates<'a>> {
        if self.trace_mode.is_tree() || self.over_budget() {
            return None;
        }
        let candidates = self
            .cache?
            .edge_candidates(self.g, self.stratum.table, &w.shape)?;
        rules.any(|id| candidates.rejects(id)).then_some(candidates)
    }

    /// Unapply a single morphological rule and record the bookkeeping on every output; `morph::analyze` stays semantics-pure.
    fn apply_one_mrule(
        &self,
        id: MRuleId,
        w: &Word,
        role: RuleInvocationRole,
        candidates: Option<&crate::morph::edge_index::EdgeCandidates<'_>>,
    ) -> Vec<Word> {
        if !crate::branch_census::enabled() {
            return self.apply_one_mrule_uncounted(id, w, role, candidates);
        }
        let parent = crate::branch_census::node(w);
        let may_compound = (w.non_heads().len() as u32 + 1) < self.cfg.max_stem_count
            && self.g.strata[..=self.stratum_id.0 as usize]
                .iter()
                .any(|st| {
                    st.mrules.iter().any(|m| {
                        matches!(self.g.mrules[m.0 as usize], MorphRuleDef::Compounding(_))
                    })
                });
        if may_compound {
            crate::branch_census::mark_may_compound(parent);
        }
        let work0 = self.budget.work_steps();
        let t0 = web_time::Instant::now();
        let outs = self.apply_one_mrule_uncounted(id, w, role, candidates);
        crate::branch_census::charge_analysis(
            parent,
            (self.budget.work_steps() - work0) as u64,
            t0.elapsed().as_nanos() as u64,
        );
        for o in &outs {
            crate::branch_census::edge(parent, crate::branch_census::node(o));
        }
        outs
    }

    fn apply_one_mrule_uncounted(
        &self,
        id: MRuleId,
        w: &Word,
        role: RuleInvocationRole,
        candidates: Option<&crate::morph::edge_index::EdgeCandidates<'_>>,
    ) -> Vec<Word> {
        // Checked before the budget tick: a rejected-by-gate rule was never attempted.
        if !self.rule_admitted(RuleRef::MRule(id)) {
            return Vec::new();
        }
        if self.over_budget() {
            self.cut(w);
            return Vec::new();
        }
        let rule = &self.g.mrules[id.0 as usize];
        // Depth gate; see `AnalyzerConfig::max_stem_count`. Outside `tick()`, same reason as the gate above.
        if matches!(rule, MorphRuleDef::Compounding(_))
            && w.non_heads().len() as u32 + 1 >= self.cfg.max_stem_count
        {
            return Vec::new();
        }
        // Once unapplied on `w`'s trail `max_apps` times, skipped for this candidate; outside `tick()`.
        if w.trail.count_of(id) >= u32::from(rule.max_apps()) {
            return Vec::new();
        }
        // Synthesis rejects this pair at the outer rule's feature gate for every root (pair_gate.rs).
        if let (Some(cache), MorphRuleDef::AffixProcess(_)) = (self.cache, rule) {
            if let Some(dead) = cache.mpr_dead_pairs() {
                if let Some((Some(outer), _)) = w.trail.slots_rev().next() {
                    if dead.is_dead(outer, id) {
                        return Vec::new();
                    }
                }
            }
        }
        if let (Some(candidates), MorphRuleDef::AffixProcess(affix)) = (candidates, rule) {
            let syn_admitted = morph::ana_syn_gate(
                self.g,
                affix.required_syn_fs,
                affix.out_syn_fs,
                w,
                self.stats.map(|stats| crate::stats::MRuleStatsCtx {
                    stats,
                    stratum: self.stratum_id,
                    id,
                    direction: crate::stats::Direction::Analysis,
                }),
            );
            if syn_admitted && candidates.rejects(id) {
                if candidates.charge_needed() {
                    let _owner = self.stats.map(|stats| {
                        stats.time_enter(
                            crate::stats::ObjectKind::MorphRule,
                            self.stratum_id,
                            id.0,
                            crate::stats::ALLOMORPH_NONE,
                            crate::stats::Direction::Analysis,
                        )
                    });
                    pg_fst::work::consume();
                }
                return Vec::new();
            }
        }
        let _obj_time = self.stats.map(|stats| {
            stats.time_enter(
                crate::stats::ObjectKind::MorphRule,
                self.stratum_id,
                id.0,
                crate::stats::ALLOMORPH_NONE,
                crate::stats::Direction::Analysis,
            )
        });
        if !self.tick() {
            self.cut(w);
            return Vec::new();
        }
        // `morph`'s allomorph loops record attempts/work/outputs themselves now; see `crate::stats::MRuleStatsCtx`.
        let mstats = self.stats.map(|stats| crate::stats::MRuleStatsCtx {
            stats,
            stratum: self.stratum_id,
            id,
            direction: crate::stats::Direction::Analysis,
        });
        // Threaded into `morph::ana_compound` rather than post-filtering: root-allomorph resolution must join `ana_compound_subrule`'s own per-subrule dedup scope.
        let node_parent = w.trace.unwrap_or(self.parent);
        let mut outs = match (rule, self.non_head_root_filter) {
            (MorphRuleDef::Compounding(_), Some(filter)) => match self.cache {
                Some(cache) => morph::analyze_cached_with_root_filter_traced(
                    self.g,
                    id,
                    w,
                    rule,
                    cache,
                    filter,
                    mstats,
                    self.trace,
                    node_parent,
                    self.cfg.prune_disagreeing_copies,
                    Some(self.budget.shape_graph()),
                ),
                None => morph::analyze_with_root_filter_stats(
                    self.g,
                    w,
                    rule,
                    filter,
                    mstats,
                    self.cfg.prune_disagreeing_copies,
                ),
            },
            _ => match self.cache {
                Some(cache) => morph::analyze_cached_traced(
                    self.g,
                    id,
                    w,
                    rule,
                    cache,
                    mstats,
                    self.trace,
                    node_parent,
                    self.cfg.prune_disagreeing_copies,
                    Some(self.budget.shape_graph()),
                ),
                None => {
                    morph::analyze_stats(self.g, w, rule, mstats, self.cfg.prune_disagreeing_copies)
                }
            },
        };
        drop(_obj_time);
        if pg_fst::work::stopped() {
            self.cut(w);
            return Vec::new();
        }
        // PORT-CORRESPONDENCE: `AnalysisAffixProcessRule` leaves `FinalTemplateState` alone for a clitic rule, in a template slot or not.
        let keeps_template_state =
            matches!(rule, MorphRuleDef::AffixProcess(def) if self.g.affix_rule_is_clitic(def));
        for o in &mut outs {
            let selected = if matches!(rule, MorphRuleDef::AffixProcess(_)) {
                Some(
                    o.analysis_allomorph
                        .take()
                        .expect("affix analysis did not record its allomorph"),
                )
            } else {
                o.analysis_allomorph = None;
                None
            };
            self.values.share(o);
            // Analysis always records the known rule; the null case only arises from generation seeding a bare non-head directly.
            o.trail.push(Some(id), selected);
            o.mrule_app_index = o.trail.len() as i32 - 1;
            // `morph::ana_compound` already pushed the split-off non-head; this pairs that push with the index bump.
            o.non_head_app_index = o.non_heads().len() as i32 - 1;
            if self.policy.enforce && !keeps_template_state {
                o.flags.final_template_state = analysis_state_after_mrule(
                    role,
                    matches!(rule, MorphRuleDef::Realizational(_)),
                );
            }
            if let Some(recorder) = self.trace_mode.recorder() {
                o.trace = recorder.advance(w.trace);
            }
        }
        outs
    }

    /// The mrule cascade over the reversed rule list: permutation for `Linear`, combination for `Unordered`, deduped by full word key.
    fn run_mrule_cascade(&self, input: &Word) -> crate::cascade::CascadeOutput<Word> {
        let prepare = |w: &Word, start: usize, applied: Option<&[bool]>| {
            self.edge_candidates(
                w,
                self.reversed_mrules
                    .iter()
                    .enumerate()
                    .skip(start)
                    .filter(|(i, _)| applied.is_none_or(|a| !a[*i]))
                    .map(|(_, &id)| id),
            )
        };
        let apply_rule =
            |i: usize,
             w: &Word,
             candidates: &Option<crate::morph::edge_index::EdgeCandidates<'_>>| {
                self.apply_one_mrule(
                    self.reversed_mrules[i],
                    w,
                    RuleInvocationRole::Ordinary,
                    candidates.as_ref(),
                )
            };
        let key = |w: &Word| w.dedup_key();
        let casc = Cascade::new(true, usize::MAX).with_rule_work_owner(
            self.stats,
            self.stratum_id,
            &self.reversed_mrules,
            crate::stats::Direction::Analysis,
        );
        let n = self.reversed_mrules.len();
        let out = match self.order {
            MorphRuleOrder::Linear => {
                casc.permutation_prepared(n, input.clone(), &prepare, &apply_rule, &key)
            }
            MorphRuleOrder::Unordered => {
                casc.combination_prepared(n, input.clone(), &prepare, &apply_rule, &key)
            }
        };
        if frontier_profile::enabled() {
            frontier_profile::record_raw_cascade(
                out.words.len(),
                crate::word::estimate_words_bytes(&out.words),
            );
        }
        out
    }

    /// Run the mrule cascade, then per stratum order interleave templates, streaming each output into `sink` (see `WordSink`) rather than returning an owned subtree.
    fn apply_mrules(&self, input: &Word, sink: &mut WordSink<'_>) {
        if self.over_budget() {
            self.cut(input);
            return;
        }
        if sink.done() {
            return;
        }
        let _depth = frontier_profile::enabled().then(frontier_profile::DepthGuard::enter);
        // `.Distinct(...)` in C# is redundant here — the cascade already deduped by key.
        let cascade = self.run_mrule_cascade(input);
        let _memory = cascade.memory;
        for w in cascade.words {
            if self.budget.word_capped() {
                self.cut(&w);
                break;
            }
            if sink.done() {
                break;
            }
            match self.order {
                MorphRuleOrder::Linear => sink.push(w),
                MorphRuleOrder::Unordered => {
                    self.apply_templates(&w, &mut *sink);
                    sink.push(w);
                }
            }
        }
    }

    /// Run the template battery, then per stratum order interleave mrules and stream the template output when it changed the word, into `sink` (see `WordSink`) rather than returning an owned subtree.
    fn apply_templates(&self, input: &Word, sink: &mut WordSink<'_>) {
        if self.over_budget() {
            self.cut(input);
            return;
        }
        if sink.done() {
            return;
        }
        let _depth = frontier_profile::enabled().then(frontier_profile::DepthGuard::enter);
        // Reject an all-final battery before any template work.
        if self.policy.enforce
            && input.flags.final_template_state == crate::word::FinalTemplateState::NonTemplate
            && self.policy.all_templates_final
        {
            if let Some(stats) = self.stats {
                stats.record_template_battery_skipped(
                    self.stratum_id,
                    crate::stats::Direction::Analysis,
                );
            }
            for &tid in &self.stratum.templates {
                self.record_template_ineligible(tid, input, TemplateClause::FinalPolicy);
            }
            return;
        }
        let in_key = input.dedup_key();
        // The battery's buffer is given back as this loop empties it.
        let (batch, _memory) = self.run_template_batch(input);
        for t in Releasing::new(batch) {
            if self.budget.word_capped() {
                self.cut(&t.into_word(input));
                break;
            }
            if sink.done() {
                break;
            }
            let t = t.into_word(input);
            let changed = t.dedup_key() != in_key;
            match self.order {
                MorphRuleOrder::Linear => {
                    self.apply_mrules(&t, &mut *sink);
                    if changed {
                        sink.push(t);
                    }
                }
                MorphRuleOrder::Unordered => {
                    if changed {
                        self.apply_mrules(&t, &mut *sink);
                        sink.push(t);
                    }
                }
            }
        }
    }

    /// The template battery: non-disjunctive union of every affix template's output, deduped by key, each output stored against `input`.
    fn run_template_batch<'i>(
        &self,
        input: &'i Word,
    ) -> (Vec<BatteryWord>, pg_fst::work::WordMemory) {
        if let Some(stats) = self.stats {
            stats.record_template_battery(self.stratum_id, crate::stats::Direction::Analysis);
        }
        // Tracing keeps the per-template walk, whose begin/end events and slot outcomes are per template.
        let per_template: Vec<BatterySet<'i>> = if self.trace_mode.is_tree() {
            let outputs: Vec<_> = self
                .stratum
                .templates
                .iter()
                .map(|&tid| self.analyze_template(tid, input))
                .collect();
            pg_cost::discount_bytes(
                outputs.capacity() * std::mem::size_of::<pg_fst::work::WordMemory>(),
            );
            outputs
        } else {
            self.shared_slot_battery(input)
        };
        // Each template's words are already distinct by key, so the first template with any is the union so far and the rest merge into it; copying it into a second set would hold every word twice.
        let mut per_template = per_template.into_iter();
        let mut union = per_template
            .find(|words| !words.is_empty())
            .unwrap_or_else(|| BatterySet::new(input));
        for template_out in per_template {
            // Each template's set shrinks as the union grows, and is gone once merged.
            let (template_words, _template_memory) = template_out.into_stored();
            for w in Releasing::new(template_words) {
                if self.budget.word_capped() {
                    self.cut(&w.into_word(input));
                    break;
                }
                let key = w.dedup_key(input);
                match union.position(&key) {
                    // WordKey ignores syntactic features, so a collision retains their existing generalization.
                    Some(idx) => {
                        let retained = union.get_mut(idx);
                        widen_syn_fs(retained.syn_fs_mut(), w.syn_fs(), &|f| {
                            self.g.syn_features.mask(f)
                        });
                        if let Some(recorder) = self.trace_mode.recorder() {
                            recorder.merged(&w.into_word(input), retained.trace(input), true);
                        }
                    }
                    None => union.push_new(&key, w),
                }
            }
        }
        let (out, memory) = union.into_stored();
        if frontier_profile::enabled() {
            let bytes = out.iter().map(|w| w.estimated_bytes(input)).sum();
            frontier_profile::record_template(out.len(), bytes);
        }
        (out, memory)
    }

    /// Required syntactic features gate admission; only slot analysis changes output features.
    fn analyze_template<'i>(&self, tid: TemplateId, input: &'i Word) -> BatterySet<'i> {
        if !self.template_admits(tid, input) {
            return BatterySet::new(input);
        }
        let tmpl = &self.g.templates[tid.0 as usize];
        // Fires once per `Apply`, right after the required-syn-FS gate and before the slot walk.
        let node_parent = input.trace.unwrap_or(self.parent);
        if self.trace_mode.is_tree() {
            self.trace.begin_unapply_template(node_parent, tid, input);
        }
        let mut out = BatterySet::new(input);
        let slot_outcomes =
            (self.trace_mode.is_tree() && self.trace.captures_details()).then(Vec::new);
        let last_slot = tmpl.slots.len() as isize - 1;
        let mut fired = Vec::new();
        if self.required_slot_cannot_unapply(tid, input, last_slot, &mut fired, &mut None) {
            self.end_unapply_template(tid, input, false, None);
            return BatterySet::new(input);
        }
        // Descend from the last slot.
        self.template_unapply_slots(tid, input, last_slot, &mut out, slot_outcomes, fired);
        out
    }

    /// Name the template this path did not enter, so a route the grammar offers but the word cannot take is never silent.
    fn record_template_ineligible(&self, tid: TemplateId, input: &Word, clause: TemplateClause) {
        if let Some(recorder) = self.trace_mode.recorder() {
            recorder.record_at(
                input,
                Decision::TemplateIneligible {
                    template: tid,
                    clause,
                    analysis: true,
                },
            );
        }
    }

    /// The template's admission gates in `AnalysisAffixTemplateRule.Apply` order, recording their stats.
    fn template_admits(&self, tid: TemplateId, input: &Word) -> bool {
        if !self.rule_admitted(RuleRef::Template(tid)) {
            return false;
        }
        let tmpl = &self.g.templates[tid.0 as usize];
        // A required slot whose rules are all excluded leaves the template no path to an output; tracing keeps the walk for its events.
        if !self.trace_mode.is_tree()
            && tmpl
                .slots
                .iter()
                .any(|slot| !slot_optional(slot) && self.slot_fully_excluded(slot))
        {
            return false;
        }
        // In mixed strata, reject final templates before required-FS admission and slot walking.
        if self.policy.enforce
            && input.flags.final_template_state == crate::word::FinalTemplateState::NonTemplate
            && tmpl.is_final
        {
            if let Some(stats) = self.stats {
                stats.record_final_template_skipped(
                    self.stratum_id,
                    crate::stats::Direction::Analysis,
                );
            }
            self.record_template_ineligible(tid, input, TemplateClause::FinalPolicy);
            return false;
        }
        if let Some(stats) = self.stats {
            stats.record_template_entry(self.stratum_id, crate::stats::Direction::Analysis);
        }
        let req = self.g.fs_interner.get(tmpl.required_syn_fs);
        if !is_unifiable(&input.syn_fs, req) {
            self.record_template_ineligible(tid, input, TemplateClause::Syntactic);
            return false;
        }
        if let Some(stats) = self.stats {
            stats.record_template_admitted(self.stratum_id, crate::stats::Direction::Analysis);
        }
        true
    }

    /// Per-template `analyze_template` outputs, running each shared slot batch once (divergence 095).
    fn shared_slot_battery<'i>(&self, input: &'i Word) -> Vec<BatterySet<'i>> {
        let trie = self
            .slot_trie
            .get_or_init(|| SlotTrie::build(self.g, &self.stratum.templates));
        let admitted: Vec<bool> = self
            .stratum
            .templates
            .iter()
            .map(|&tid| self.template_admits(tid, input))
            .collect();
        let outs: Vec<_> = (0..admitted.len())
            .map(|_| BatterySet::new(input))
            .collect();
        pg_cost::discount_bytes(outs.capacity() * std::mem::size_of::<pg_fst::work::WordMemory>());
        let mut walk = TrieWalk {
            dead: vec![false; admitted.len()],
            outs,
            admitted,
        };
        if walk.admitted.iter().any(|&a| a) {
            self.walk_slot_trie(trie, SlotTrie::ROOT, input, &mut walk, &[], true);
        }
        walk.outs
    }

    /// `template_unapply_slots` for every live template below `node`; `entered` is false on an optional skip. A template that fails the look-ahead on `w` is dead below this node while its siblings go on (divergence 110).
    fn walk_slot_trie(
        &self,
        trie: &SlotTrie,
        node: usize,
        w: &Word,
        walk: &mut TrieWalk<'_>,
        fired: &[Vec<usize>],
        entered: bool,
    ) {
        if entered && self.over_budget() {
            self.cut(w);
            return;
        }
        let here = &trie.nodes[node];
        let (marked, fired_here) = self.shared_look_ahead(here, w, walk, fired);
        let fired = fired_here.as_deref().unwrap_or(fired);
        for &pos in &here.terminal {
            if walk.admitted[pos] && !walk.dead[pos] {
                self.shadow_completed(fired_of(fired, pos));
                walk.outs[pos].insert(w, self.trace_mode.recorder());
            }
        }
        for &child in &here.children {
            let served = trie.nodes[child]
                .below
                .iter()
                .filter(|&&pos| walk.live(pos))
                .count();
            if served == 0 {
                continue;
            }
            let slot = trie.slot(self.g, child);
            if self.slot_fully_excluded(slot) {
                // The batch would be empty; an optional slot is passed over, a required one ends the path.
                let optional = slot_optional(slot);
                self.observe_shared_slot(&trie.nodes[child], walk, w, optional);
                if optional {
                    self.walk_slot_trie(trie, child, w, walk, fired, false);
                }
                continue;
            }
            if !pg_fst::work::consume() {
                self.cut(w);
                break;
            }
            if served > 1 {
                if let Some(stats) = self.stats {
                    stats.record_shared_slot_batch(
                        self.stratum_id,
                        crate::stats::Direction::Analysis,
                        served as u64 - 1,
                    );
                }
            }
            for (ow, _) in self.apply_slot_batch(slot, w) {
                for &pos in &trie.nodes[child].below {
                    let slot_index = self.g.templates[self.stratum.templates[pos].0 as usize]
                        .slots
                        .len()
                        - trie.nodes[child].depth;
                    self.shadow_violated(fired_of(fired, pos), slot_index);
                }
                self.walk_slot_trie(trie, child, &ow, walk, fired, true);
            }
            if slot_optional(slot) {
                self.observe_shared_slot(&trie.nodes[child], walk, w, true);
                self.walk_slot_trie(trie, child, w, walk, fired, false);
            } else {
                self.observe_shared_slot(&trie.nodes[child], walk, w, false);
            }
        }
        for pos in marked {
            walk.dead[pos] = false;
        }
    }

    fn observe_shared_slot(
        &self,
        node: &SlotTrieNode,
        walk: &TrieWalk<'_>,
        word: &Word,
        optional: bool,
    ) {
        if let Some(recorder) = self.trace_mode.recorder() {
            if self.budget.search_stopped() {
                self.cut(word);
                return;
            }
            for &pos in &node.below {
                if !walk.live(pos) {
                    continue;
                }
                let template = self.stratum.templates[pos];
                let slot = self.g.templates[template.0 as usize].slots.len() - node.depth;
                recorder.record_at(
                    word,
                    if optional {
                        Decision::OptionalSlotSkipped {
                            template,
                            slot,
                            analysis: true,
                        }
                    } else {
                        Decision::RequiredSlotUnfilled {
                            template,
                            slot,
                            analysis: true,
                        }
                    },
                );
            }
        }
    }

    /// Fires `EndUnapplyTemplate` against `w`'s own resolved cursor, if tracing is on at all.
    fn end_unapply_template(
        &self,
        tid: TemplateId,
        w: &Word,
        unapplied: bool,
        slot_outcomes: Option<&[TemplateSlotOutcome]>,
    ) {
        if self.trace_mode.is_tree() {
            let node_parent = w.trace.unwrap_or(self.parent);
            if let Some(slot_outcomes) = slot_outcomes.filter(|_| self.trace.captures_details()) {
                self.trace.end_unapply_template_with_slots(
                    node_parent,
                    tid,
                    w,
                    unapplied,
                    slot_outcomes,
                );
            } else {
                self.trace
                    .end_unapply_template(node_parent, tid, w, unapplied);
            }
        }
    }

    /// From `index` down, unapply each slot's rule batch and recurse into earlier slots; a non-optional slot forces a return, since its material had to be consumed here.
    fn template_unapply_slots(
        &self,
        tid: TemplateId,
        in_word: &Word,
        index: isize,
        out: &mut BatterySet<'_>,
        mut slot_outcomes: Option<Vec<TemplateSlotOutcome>>,
        fired: Vec<usize>,
    ) {
        if self.over_budget() {
            self.cut(in_word);
            return;
        }
        let tmpl = &self.g.templates[tid.0 as usize];
        let mut i = index;
        while i >= 0 {
            if !pg_fst::work::consume() {
                self.cut(in_word);
                return;
            }
            let slot = &tmpl.slots[i as usize];
            let slot_index = i as usize;
            for (ow, rid) in self.apply_slot_batch(slot, in_word) {
                let mut applied_outcomes = slot_outcomes.clone();
                if let Some(outcomes) = &mut applied_outcomes {
                    outcomes.push(TemplateSlotOutcome {
                        slot_index,
                        status: TemplateSlotStatus::Applied,
                        selected_rule: Some(rid),
                    });
                }
                self.shadow_violated(&fired, slot_index);
                let mut ow_fired = fired.clone();
                if self.required_slot_cannot_unapply(tid, &ow, i - 1, &mut ow_fired, &mut None) {
                    self.end_unapply_template(tid, &ow, false, None);
                    continue;
                }
                self.template_unapply_slots(tid, &ow, i - 1, out, applied_outcomes, ow_fired);
            }
            if !slot_optional(slot) {
                // This level's `in_word` could not get past a non-optional slot.
                if let Some(recorder) = self.trace_mode.recorder() {
                    if self.budget.search_stopped() {
                        self.cut(in_word);
                    } else {
                        recorder.record_at(
                            in_word,
                            Decision::RequiredSlotUnfilled {
                                template: tid,
                                slot: slot_index,
                                analysis: true,
                            },
                        );
                    }
                }
                if let Some(outcomes) = &mut slot_outcomes {
                    outcomes.push(TemplateSlotOutcome {
                        slot_index,
                        status: TemplateSlotStatus::RequiredUnfilled,
                        selected_rule: None,
                    });
                    outcomes.extend((0..slot_index).map(|not_reached| TemplateSlotOutcome {
                        slot_index: not_reached,
                        status: TemplateSlotStatus::NotReached,
                        selected_rule: None,
                    }));
                    outcomes.sort_by_key(|outcome| outcome.slot_index);
                }
                self.end_unapply_template(tid, in_word, false, slot_outcomes.as_deref());
                return;
            }
            if let Some(outcomes) = &mut slot_outcomes {
                outcomes.push(TemplateSlotOutcome {
                    slot_index,
                    status: TemplateSlotStatus::OptionalSkipped,
                    selected_rule: None,
                });
            }
            i -= 1;
        }
        // Fell through every slot: all optional, or consumed.
        if let Some(outcomes) = &mut slot_outcomes {
            outcomes.sort_by_key(|outcome| outcome.slot_index);
        }
        self.end_unapply_template(tid, in_word, true, slot_outcomes.as_deref());
        self.shadow_completed(&fired);
        out.insert(in_word, self.trace_mode.recorder());
    }

    /// One slot's non-disjunctive `RuleBatch`: the deduped union of its alternative rules' outputs.
    fn apply_slot_batch(&self, slot: &SlotDef, in_word: &Word) -> Vec<(Word, MRuleId)> {
        let mut seen = WordIndex::default();
        let mut out: Vec<(Word, MRuleId)> = Vec::new();
        let rules: Vec<MRuleId> = slot
            .rules
            .iter()
            .copied()
            .filter(|&id| self.rule_admitted(RuleRef::MRule(id)))
            .collect();
        if let Some(stats) = self.stats {
            stats.record_slot_batch(
                self.stratum_id,
                crate::stats::Direction::Analysis,
                rules.len() as u64,
            );
        }
        let candidates = self.edge_candidates(in_word, rules.iter().copied());
        for &rid in &rules {
            for w in self.apply_one_mrule(
                rid,
                in_word,
                RuleInvocationRole::TemplateSlot,
                candidates.as_ref(),
            ) {
                let key = w.dedup_key();
                match seen.find(&key, |at| &out[at].0) {
                    // Same FS-blind collapse as `run_template_batch_raw`, one slot rule down: widen rather than drop.
                    Some(idx) => {
                        if let Some(recorder) = self.trace_mode.recorder() {
                            recorder.merged(&w, out[idx].0.trace, true);
                        }
                        generalize_syn_fs(&mut out[idx].0, &w, &|f| self.g.syn_features.mask(f))
                    }
                    None => {
                        seen.insert(&key, out.len());
                        // Retain the first dedup representative's producer, without asserting unique provenance.
                        out.push((w, rid));
                    }
                }
            }
        }
        out
    }

    /// Port of `AnalysisStratumRule.Apply`.
    // map_entry: saving one hash here would restructure the dedup block this port mirrors statement for statement.
    #[allow(clippy::map_entry)]
    fn analyze(&self, mut input: Word, root_gate: Option<RootGate>) -> StoredStratumAnalysis {
        let census = crate::branch_census::enabled();
        let received = census.then(|| crate::branch_census::node(&input));
        // Fires against the word exactly as received, before the clone below; the resolved parent is reused for the matching end-event calls.
        let node_parent = input.trace.unwrap_or(self.parent);
        if self.trace_mode.is_tree() {
            self.trace
                .begin_unapply_stratum(node_parent, self.stratum_id, &input);
        }

        // Records the incoming word as `Source` so `expand_alternatives` can later walk the per-stratum spine.
        let source = Rc::new(input.clone());
        input.stratum = self.stratum_id;
        // PORT-CORRESPONDENCE: `AnalysisStratumRule.Apply` clears the template state only on a blocking stratum; it crosses any other.
        if self
            .g
            .is_blocking_stratum(self.stratum_id, |s| self.rule_admitted(RuleRef::Stratum(s)))
        {
            input.flags.final_template_state = crate::word::FinalTemplateState::None;
        }
        input.source = Some(source.clone());
        input.alternatives.clear();

        // A linear cascade over the prules reversed, applied in place with no per-prule cursor advance (a deliberately coarser trace depth).
        for &pid in self.stratum.prules.iter().rev() {
            if !self.budget.analysis_unit() {
                self.cut(&input);
                break;
            }
            let prule_stats = self.stats.map(|stats| PRuleStatsCtx {
                stats,
                stratum: self.stratum_id,
                id: pid,
                direction: crate::stats::Direction::Analysis,
            });
            let _phon_time = prule_stats.map(PRuleStatsCtx::time);
            let result = match &self.g.prules[pid.0 as usize] {
                pg_grammar_model::model::PhonRuleDef::Rewrite(r) => {
                    let rewritten = match self.cache {
                        Some(cache) => rewrite::analyze_cached_traced(
                            self.g,
                            pid,
                            r,
                            &input.shape,
                            cache,
                            prule_stats,
                            self.trace,
                            self.parent,
                            self.cfg.remove_redundant_deletion_unapplications,
                        ),
                        None => rewrite::analyze_traced(
                            self.g,
                            pid,
                            r,
                            &input.shape,
                            prule_stats,
                            self.trace,
                            self.parent,
                            self.cfg.remove_redundant_deletion_unapplications,
                        ),
                    };
                    if let Some(recorder) = self.trace_mode.recorder() {
                        if rewritten.is_empty() {
                            if self.budget.search_stopped() {
                                self.cut(&input);
                            } else {
                                recorder.record_at(
                                    &input,
                                    Decision::RewriteNoOutput {
                                        rule: pid,
                                        analysis: true,
                                    },
                                );
                            }
                        }
                    }
                    rewritten
                }
                pg_grammar_model::model::PhonRuleDef::Metathesis(r) => {
                    // `rewrite` records its own counters; `metathesis` takes no stats context.
                    if let Some(ctx) = prule_stats {
                        ctx.record_attempt(input.shape.len() as u64);
                    }
                    let out = match self.cache {
                        Some(cache) => metathesis::analyze_cached_traced(
                            pid,
                            r,
                            &input.shape,
                            cache.prule_metathesis(pid),
                            self.trace,
                            self.parent,
                        ),
                        None => metathesis::analyze_traced(
                            self.g,
                            pid,
                            r,
                            &input.shape,
                            self.trace,
                            self.parent,
                        ),
                    };
                    if let Some(ctx) = prule_stats {
                        ctx.record_outcome(out.len() as u64);
                    }
                    out
                }
            };
            let applied = !result.is_empty();
            drop(_phon_time);
            if applied && self.stats.is_some() {
                input
                    .applied_phonological_rules_mut()
                    .push((self.stratum_id, pid));
            }
            if let Some(s) = result.into_iter().next() {
                input.shape = s;
                if let Some(recorder) = self.trace_mode.recorder() {
                    input.trace = recorder.advance(input.trace);
                }
            }
        }
        self.values.share(&mut input);

        // The first end-event, for `input` itself, placed before any nested template/mrule event since C#'s lazy evaluation reaches it first there and this port is eager.
        if self.trace_mode.is_tree() {
            self.trace
                .end_unapply_stratum(node_parent, self.stratum_id, &input);
        }

        // The visited set: analysis state -> canonical word index, held as positions in `words` and compared exactly against the canonical itself (`AnalysisStateKey::matches_word`), so no canonical's key is stored. The seed's state is deliberately not registered (AnalysisStratumRule.cs never seeds `wordCache` from `input`).
        let mut state_words = PositionIndex::default();
        // The output words, each stored as its difference from `input`, with the `WordKey` index an identity-fallback fold (below) finds its canonical by.
        let mut words = Canonicals::of_base(input.clone());
        // This call's own running byte total, the `record_live_bytes` companion to `words.len()`.
        let live_bytes = Cell::new(estimate_word_bytes(&input) as u64);
        // Per-canonical dedup state for `dedup_alternative`, below.
        let mut alt_keys: AltKeys = HashMap::default();
        if let Some(received) = received {
            crate::branch_census::edge(received, crate::branch_census::node(&input));
        }
        // Only the merge keeps alternatives, so without it there is nothing to drop.
        let root_gate = root_gate.filter(|_| self.cfg.merge_equivalent);
        // What the gate said of each word it was asked about, by the word's position; grown only when the gate is asked.
        let mut rooted: Vec<Option<bool>> = Vec::new();
        // An arrival that folds into canonical `idx` is kept as an alternative unless the gate, once the output is large enough to ask it, finds the canonical rootless.
        let keeps_alternatives =
            |rooted: &mut Vec<Option<bool>>, words: &Canonicals, idx: usize| {
                root_gate.is_none_or(|gate| {
                    if words.len() < gate.from_words {
                        return true;
                    }
                    if rooted.len() < words.len() {
                        rooted.resize(words.len(), None);
                    }
                    *rooted[idx].get_or_insert_with(|| (gate.has_root)(&words.word(idx)))
                })
            };
        words.push_new(&input.dedup_key(), input.clone());
        if self.budget.word_capped() {
            self.cut(&input);
            return StoredStratumAnalysis {
                words,
                capped: true,
            };
        }

        // A live count-down on candidates beyond the seed, unset by default -- a plain stop past the cap, no exception.
        let remaining =
            (self.cfg.max_unapplications > 0).then(|| Cell::new(self.cfg.max_unapplications));
        // The stratum's own dedup fold, now also the sink `apply_templates`/`apply_mrules` stream into directly -- the one durable accumulator this stratum call ever holds (`docs/research/live-frontier-memory-bound.md`).
        let mut fold = |mut w: Word| {
            if self.budget.word_capped() {
                self.cut(&w);
                return;
            }
            let pre_fold = census.then(|| crate::branch_census::node(&w));
            w.source = Some(source.clone());
            let dedup_key = w.dedup_key();
            if let Some(pre_fold) = pre_fold {
                crate::branch_census::edge(pre_fold, crate::branch_census::node(&w));
            }
            let state_key = self.cfg.merge_equivalent.then(|| {
                use std::hash::BuildHasher;
                let key = self.state_key(&w);
                let hash = fold_hash(rustc_hash::FxBuildHasher.hash_one(&key));
                (key, hash)
            });
            if let Some((state_key, state_hash)) = &state_key {
                let state_canonical = state_words.find(*state_hash, |at| {
                    // A canonical's own syntactic features are widened once alternatives arrive; the features its key was taken with are the ones `alt_keys` froze at the first arrival.
                    let keyed_syn_fs = alt_keys
                        .get(&at)
                        .map_or(words.syn_fs(at), |seen| &seen.canonical_syn_fs);
                    state_key.matches_fields(&words.key_fields(at), keyed_syn_fs, &|id| {
                        self.max_apps(id)
                    })
                });
                let canonical = state_canonical.or_else(|| words.position(&dedup_key));
                if let (true, Some(idx)) = (census, canonical) {
                    crate::branch_census::alias(
                        crate::branch_census::node(&words.word(idx)),
                        crate::branch_census::node(&w),
                    );
                }
                if let Some(idx) = state_canonical {
                    if !keeps_alternatives(&mut rooted, &words, idx) {
                        if let Some(recorder) = self.trace_mode.recorder() {
                            recorder.record_at(&w, Decision::RootNotViable { stratum: w.stratum });
                        }
                        return;
                    }
                    if let Some(w) = dedup_alternative(
                        &mut words,
                        &mut alt_keys,
                        idx,
                        &dedup_key,
                        w,
                        &|f| self.g.syn_features.mask(f),
                        self.trace_mode.recorder(),
                    ) {
                        words.fold_alternative(idx, w);
                        let stored = words.alternatives(idx).iter().next_back();
                        live_bytes.set(
                            live_bytes.get() + stored.map_or(0, |alt| alt.estimated_bytes()) as u64,
                        );
                    }
                    return;
                }
                // `WordKey` ignores syntactic FS, so a distinct state key can still collide here; fold rather than let output dedup drop it silently.
                if let Some(idx) = words.position(&dedup_key) {
                    if !keeps_alternatives(&mut rooted, &words, idx) {
                        if let Some(recorder) = self.trace_mode.recorder() {
                            recorder.record_at(&w, Decision::RootNotViable { stratum: w.stratum });
                        }
                        return;
                    }
                    if let Some(w) = dedup_alternative(
                        &mut words,
                        &mut alt_keys,
                        idx,
                        &dedup_key,
                        w,
                        &|f| self.g.syn_features.mask(f),
                        self.trace_mode.recorder(),
                    ) {
                        words.fold_alternative(idx, w);
                        let stored = words.alternatives(idx).iter().next_back();
                        live_bytes.set(
                            live_bytes.get() + stored.map_or(0, |alt| alt.estimated_bytes()) as u64,
                        );
                    }
                    return;
                }
            }
            // The second end-event, once per surviving candidate; must NOT be gated on the `output_keys` insert below, since a key-duplicate still fires it.
            if self.trace_mode.is_tree() {
                let w_parent = w.trace.unwrap_or(node_parent);
                self.trace
                    .end_unapply_stratum(w_parent, self.stratum_id, &w);
            }
            if let Some(idx) = words.position(&dedup_key) {
                if let Some(recorder) = self.trace_mode.recorder() {
                    recorder.merged(&w, words.trace_at(idx), true);
                }
            } else {
                // Registered only once the word is certain to reach the output, so a rejected word never becomes a canonical.
                if let Some((_, state_hash)) = state_key {
                    state_words.insert(state_hash, words.len());
                }
                live_bytes.set(live_bytes.get() + estimate_word_bytes(&w) as u64);
                words.push_new(&dedup_key, w);
                if let Some(r) = &remaining {
                    r.set(r.get().saturating_sub(1));
                }
            }
            // The durable accumulator's size plus the live recursion depth: everything this stratum call can hold at once, now that no level returns an owned subtree (`docs/research/live-frontier-memory-bound.md`).
            if frontier_profile::enabled() {
                frontier_profile::record_live_words(
                    words.len() as u64 + frontier_profile::current_depth(),
                );
                frontier_profile::record_live_bytes(live_bytes.get());
            }
        };
        let mut sink = WordSink {
            push: &mut fold,
            remaining: remaining.as_ref(),
        };
        self.apply_templates(&input, &mut sink);
        self.apply_mrules(&input, &mut sink);

        // `HC_WORD_STATS=1`: attribute this stratum pass's `words` to their own fields (docs/research/word-memory-trace.md).
        if crate::word_stats::enabled() {
            crate::word_stats::record_live_words(&words.words().collect::<Vec<_>>());
        }

        StoredStratumAnalysis {
            words,
            capped: self.budget.capped(),
        }
    }
}

/// Widen the canonical's syntactic FS over the folded alternative's, since only the canonical is un-applied further (C# `AnalysisStratumRule.GeneralizeSyntacticFeatureStruct`).
fn generalize_syn_fs(
    canonical: &mut Word,
    alternative: &Word,
    mask_of: &impl Fn(pg_featstruct::FeatId) -> u64,
) {
    widen_syn_fs(&mut canonical.syn_fs, &alternative.syn_fs, mask_of);
}

/// `generalize_syn_fs` on the feature structures themselves.
fn widen_syn_fs(
    canonical: &mut pg_featstruct::FeatureStruct,
    alternative: &pg_featstruct::FeatureStruct,
    mask_of: &impl Fn(pg_featstruct::FeatId) -> u64,
) {
    if canonical != alternative {
        *canonical = union(canonical, alternative, mask_of);
    }
}

/// What `dedup_alternative` remembers about one canonical's alternatives: which of them it has kept, as hash plus position. An alternative's `AltKey` is `WordKey` plus the two fields `Word::expand_alternatives`/`is_word_valid_traced` read off it that `WordKey` omits (`docs/research/alt-yield.md` §pruning); the kept alternatives and the canonical already hold all three, so none is copied here and equality is still checked field by field.
#[derive(Default)]
struct AltIndex {
    /// The canonical's syntactic FS when its first alternative arrived. `generalize_syn_fs` widens the stored canonical afterwards, so the original has to be kept; it is one shared pointer.
    canonical_syn_fs: pg_featstruct::FeatureStruct,
    /// `(hash, j)`: `j` is a position in the canonical's `alternatives`, or `CANONICAL` for the canonical itself.
    table: hashbrown::HashTable<(u32, u32)>,
}

type AltKeys = HashMap<usize, AltIndex>;

impl AltIndex {
    const CANONICAL: u32 = u32::MAX;
}

fn alt_key_hash(
    key: &WordKey,
    syn_fs: &pg_featstruct::FeatureStruct,
    obligatory: &[pg_featstruct::FeatId],
) -> u32 {
    use std::hash::BuildHasher;
    fold_hash(rustc_hash::FxBuildHasher.hash_one((key, syn_fs, obligatory)))
}

/// A match against the canonical's frozen state or an earlier-kept alternative replays identically, so `w` is pure duplication (docs/research/alt-yield.md); a returned word must be pushed onto `alternatives` before the next call.
fn dedup_alternative(
    words: &mut Canonicals,
    alt_keys: &mut AltKeys,
    idx: usize,
    dedup_key: &WordKey,
    w: Word,
    mask_of: &impl Fn(pg_featstruct::FeatId) -> u64,
    recorder: Option<&dyn Recorder>,
) -> Option<Word> {
    fn spread(h: u32) -> u64 {
        u64::from(h) << 32 | u64::from(h)
    }
    // The canonical read in place: its key fields, and beside them its syntactic features and alternatives.
    let canonical = words.key_fields(idx);
    let seen = alt_keys.entry(idx).or_insert_with(|| {
        let mut index = AltIndex {
            canonical_syn_fs: words.syn_fs(idx).clone(),
            ..AltIndex::default()
        };
        let h = alt_key_hash(
            &WordKey::of(&canonical),
            words.syn_fs(idx),
            &canonical.rest.obligatory,
        );
        index
            .table
            .insert_unique(spread(h), (h, AltIndex::CANONICAL), |&(h, _)| spread(h));
        index
    });
    let h = alt_key_hash(dedup_key, &w.syn_fs, &w.obligatory);
    let canonical_syn_fs = &seen.canonical_syn_fs;
    let found = seen.table.find(spread(h), |&(stored, j)| {
        if stored != h {
            return false;
        }
        if j == AltIndex::CANONICAL {
            return *canonical_syn_fs == w.syn_fs
                && canonical.rest.obligatory == w.obligatory
                && dedup_key.matches_fields(&canonical);
        }
        let alt = words
            .alternatives(idx)
            .get(j as usize)
            .expect("an alternative index entry names a kept alternative");
        *alt.syn_fs() == w.syn_fs && alt.matches_fields(dedup_key, &w.obligatory, &canonical)
    });
    let novel = found.is_none();
    if let (Some(recorder), Some(&(_, at))) = (recorder, found) {
        let retained = if at == AltIndex::CANONICAL {
            words.trace_at(idx)
        } else {
            words
                .alternatives(idx)
                .get(at as usize)
                .and_then(|alternative| alternative.trace(words.trace_at(idx)))
        };
        recorder.merged(&w, retained, true);
    }
    if novel {
        let next = u32::try_from(words.alternatives(idx).len())
            .expect("a canonical holds fewer than 2^32 alternatives");
        seen.table
            .insert_unique(spread(h), (h, next), |&(h, _)| spread(h));
    }
    widen_syn_fs(words.syn_fs_mut(idx), &w.syn_fs, mask_of);
    novel.then_some(w)
}

// Unit-tested here directly: the differing-FS case is unreachable through the public analysis API (an equal state key already forces equal syn_fs).
#[cfg(test)]
mod generalize_syn_fs_tests;

#[cfg(test)]
mod dedup_alternative_tests;

/// A slot with no rules is always optional; otherwise its declared flag.
fn slot_optional(slot: &SlotDef) -> bool {
    slot.rules.is_empty() || slot.optional
}

// Synthesis affix-template rule (self-contained; the driver below is gated on lexicon state).

/// Mirrors C#'s `SynthesisAffixTemplateRule.Apply` + `ApplySlots`: slots applied bottom-up, a
/// non-optional slot that produced nothing terminating the path. The **ungated** walk — every slot
/// rule applies unconditionally, unlike production's `guided_template_apply`, which confirms the
/// analysis first. Independent of lexicon state, so usable standalone; `cap` is its work cap.
pub fn synthesize_template(g: &Grammar, tid: TemplateId, input: &Word, cap: usize) -> Vec<Word> {
    let tmpl = &g.templates[tid.0 as usize];
    let mut out = WordSet::default();
    let apply = |g: &Grammar, rid: MRuleId, w: &Word| {
        morph::synthesize_with_policy_and_role(
            g,
            w,
            &g.mrules[rid.0 as usize],
            FinalTemplateSynthesisPolicy::default(),
            RuleInvocationRole::TemplateSlot,
        )
    };
    // Builds its own budget with none armed, so this entry point stays cap-only.
    let budget = WordBudget::without_reserve(cap);
    let _work_scope = budget.enter();
    synth_slots_generic(
        g,
        tmpl,
        input,
        0,
        &mut out,
        &apply,
        &crate::trace::NoopSink,
        tid,
        TraceHandle::DUMMY,
        &budget,
        None,
    );
    out.into_vec()
}

/// `synthesize_template`'s structure, but each rule goes through `guided_synth` and the caller's work budget is shared.
#[allow(clippy::too_many_arguments)]
fn guided_template_apply(
    g: &Grammar,
    stratum: StratumId,
    tid: TemplateId,
    input: &Word,
    cache: &RuleCache,
    stats: Option<&StatsCollector>,
    trace: &dyn TraceSink,
    parent: TraceHandle,
    budget: &WordBudget,
    policy: FinalTemplateSynthesisPolicy,
) -> Vec<Word> {
    let tmpl = &g.templates[tid.0 as usize];
    let mut out = WordSet::default();
    let mut observed_input;
    let input = if let Some(recorder) = trace.mode().recorder() {
        observed_input = input.clone();
        observed_input.trace = recorder.advance(input.trace);
        &observed_input
    } else {
        input
    };
    let apply = |g: &Grammar, rid: MRuleId, w: &Word| {
        guided_synth(
            g,
            stratum,
            rid,
            w,
            cache,
            stats,
            trace,
            parent,
            policy,
            RuleInvocationRole::TemplateSlot,
        )
    };
    if trace.is_tracing() {
        let node_parent = input.trace.unwrap_or(parent);
        trace.begin_apply_template(node_parent, tid, input);
    }
    synth_slots_generic(
        g,
        tmpl,
        input,
        0,
        &mut out,
        &apply,
        trace,
        tid,
        parent,
        budget,
        (trace.is_tracing() && trace.captures_details()).then(Vec::new),
    );
    out.into_vec()
}

/// Fires `EndApplyTemplate` against `w`'s own resolved cursor, if tracing is on at all.
fn end_apply_template(
    trace: &dyn TraceSink,
    tid: TemplateId,
    w: &Word,
    parent: TraceHandle,
    applied: bool,
    slot_outcomes: Option<&[TemplateSlotOutcome]>,
) {
    if trace.is_tracing() {
        let node_parent = w.trace.unwrap_or(parent);
        if let Some(slot_outcomes) = slot_outcomes.filter(|_| trace.captures_details()) {
            trace.end_apply_template_with_slots(node_parent, tid, w, applied, slot_outcomes);
        } else {
            trace.end_apply_template(node_parent, tid, w, applied);
        }
    }
}

/// Record `w` as abandoned by the ceiling that stopped the search, so a cut path is never silent.
fn cut_synthesis(trace: &dyn TraceSink, budget: &WordBudget, w: &Word) {
    if let (Some(recorder), Some(cause)) = (trace.mode().recorder(), budget.cut_cause()) {
        recorder.record_terminal(
            w,
            Decision::Cut {
                cause,
                stratum: w.stratum,
            },
        );
    }
}

/// Bottom-up template traversal sharing its caller's work allowance.
#[allow(clippy::too_many_arguments)]
fn synth_slots_generic<F>(
    g: &Grammar,
    tmpl: &pg_grammar_model::model::AffixTemplateDef,
    input: &Word,
    index: usize,
    out: &mut WordSet,
    apply: &F,
    trace: &dyn TraceSink,
    tid: TemplateId,
    parent: TraceHandle,
    budget: &WordBudget,
    mut slot_outcomes: Option<Vec<TemplateSlotOutcome>>,
) where
    F: Fn(&Grammar, MRuleId, &Word) -> Vec<Word>,
{
    if budget.synthesis_over_budget() {
        cut_synthesis(trace, budget, input);
        return;
    }
    let mut i = index;
    while i < tmpl.slots.len() {
        if !pg_fst::work::consume() {
            cut_synthesis(trace, budget, input);
            return;
        }
        let slot = &tmpl.slots[i];
        // The slot's non-disjunctive `RuleBatch`, in the synthesis direction.
        let recorder = trace.mode().recorder();
        let mut seen: HashMap<WordKey, ()> = HashMap::default();
        let mut observed = recorder.map(|recorder| (recorder, HashMap::default()));
        for &rid in &slot.rules {
            if budget.synthesis_over_budget() {
                cut_synthesis(trace, budget, input);
                return;
            }
            for mut w in apply(g, rid, input) {
                if w.track_rules() {
                    if let Some(crate::extras::FiredRule::Morphological { slot, .. }) =
                        w.extras.fired_rules_mut().last_mut()
                    {
                        *slot = Some((tid, i as u16));
                    }
                }
                let key = w.dedup_key();
                if let Some((recorder, seen)) = &mut observed {
                    use std::collections::hash_map::Entry;
                    match seen.entry(key) {
                        Entry::Occupied(retained) => {
                            recorder.merged(&w, *retained.get(), false);
                            continue;
                        }
                        Entry::Vacant(vacant) => {
                            vacant.insert(w.trace);
                        }
                    }
                } else if seen.insert(key, ()).is_some() {
                    continue;
                }
                let mut applied_outcomes = slot_outcomes.clone();
                if let Some(outcomes) = &mut applied_outcomes {
                    outcomes.push(TemplateSlotOutcome {
                        slot_index: i,
                        status: TemplateSlotStatus::Applied,
                        selected_rule: Some(rid),
                    });
                }
                synth_slots_generic(
                    g,
                    tmpl,
                    &w,
                    i + 1,
                    out,
                    apply,
                    trace,
                    tid,
                    parent,
                    budget,
                    applied_outcomes,
                );
            }
        }
        if !slot_optional(slot) {
            if let Some(recorder) = trace.mode().recorder() {
                if budget.search_stopped() {
                    cut_synthesis(trace, budget, input);
                } else {
                    recorder.record_at(
                        input,
                        Decision::RequiredSlotUnfilled {
                            template: tid,
                            slot: i,
                            analysis: false,
                        },
                    );
                }
            }
            if let Some(outcomes) = &mut slot_outcomes {
                outcomes.push(TemplateSlotOutcome {
                    slot_index: i,
                    status: TemplateSlotStatus::RequiredUnfilled,
                    selected_rule: None,
                });
                outcomes.extend(
                    (i + 1..tmpl.slots.len()).map(|not_reached| TemplateSlotOutcome {
                        slot_index: not_reached,
                        status: TemplateSlotStatus::NotReached,
                        selected_rule: None,
                    }),
                );
                outcomes.sort_by_key(|outcome| outcome.slot_index);
            }
            end_apply_template(trace, tid, input, parent, false, slot_outcomes.as_deref());
            return;
        }
        if let Some(outcomes) = &mut slot_outcomes {
            outcomes.push(TemplateSlotOutcome {
                slot_index: i,
                status: TemplateSlotStatus::OptionalSkipped,
                selected_rule: None,
            });
        }
        if let Some(recorder) = trace.mode().recorder() {
            if budget.search_stopped() {
                cut_synthesis(trace, budget, input);
            } else {
                recorder.record_at(
                    input,
                    Decision::OptionalSlotSkipped {
                        template: tid,
                        slot: i,
                        analysis: false,
                    },
                );
            }
        }
        i += 1;
    }
    if let Some(outcomes) = &mut slot_outcomes {
        outcomes.sort_by_key(|outcome| outcome.slot_index);
    }
    end_apply_template(trace, tid, input, parent, true, slot_outcomes.as_deref());
    let (at, inserted) = out.insert_with(input.dedup_key(), || input.clone());
    if !inserted {
        if let Some(recorder) = trace.mode().recorder() {
            recorder.merged(input, out.get(at).trace, false);
        }
    }
}

fn insert_synthesis_word(out: &mut WordSet, word: Word, recorder: Option<&dyn Recorder>) {
    if let Some(recorder) = recorder {
        let key = word.dedup_key();
        let mut pending = Some(word);
        let (at, _) = out.insert_with(key, || pending.take().expect("word awaiting insertion"));
        if let Some(discarded) = pending {
            recorder.merged(&discarded, out.get(at).trace, false);
        }
    } else {
        out.insert(word);
    }
}

// Synthesis stratum rule.

/// Guided single-rule synthesis confirms the analysis: a rule re-applies only as the word's current expected unapplication; `MaxApplicationCount` is not enforced (needs a per-word count this port lacks).
#[allow(clippy::too_many_arguments)]
fn guided_synth(
    g: &Grammar,
    stratum: StratumId,
    id: MRuleId,
    w: &Word,
    cache: &RuleCache,
    stats: Option<&StatsCollector>,
    trace: &dyn TraceSink,
    parent: TraceHandle,
    policy: FinalTemplateSynthesisPolicy,
    role: RuleInvocationRole,
) -> Vec<Word> {
    if w.mrule_app_index < 0 {
        return Vec::new();
    }
    let idx = w.mrule_app_index as usize;
    let Some(pending) = w.trail.rule(idx) else {
        return Vec::new();
    };
    let is_compound = matches!(&g.mrules[id.0 as usize], MorphRuleDef::Compounding(_));
    let applicable = match pending {
        Some(cur) => cur == id,
        None => is_compound,
    };
    if !applicable {
        return Vec::new();
    }
    let _morph_time = stats.map(|stats| {
        stats.time_enter(
            crate::stats::ObjectKind::MorphRule,
            stratum,
            id.0,
            crate::stats::ALLOMORPH_NONE,
            crate::stats::Direction::Synthesis,
        )
    });
    // The synthesis-direction counterpart of `Analyzer::apply_one_mrule`'s ctx: this invocation is the confirm-pass reapplication of `id`.
    let mstats = stats.map(|stats| crate::stats::MRuleStatsCtx {
        stats,
        stratum,
        id,
        direction: crate::stats::Direction::Synthesis,
    });
    // Threaded INTO `synthesize_cached_traced` rather than applied after: it fires applied/not-applied events at its own internal gates and sets each output's `.trace`.
    let node_parent = w.trace.unwrap_or(parent);
    // A compounding rule that sets an affixed-non-head option (#905) first replays the non-head's own trail, so the member has its affixes when the rule compounds it.
    let with_affixed_non_head = if is_compound {
        affixed_non_head_variants(g, stratum, id, w, cache, stats, trace, parent, policy)
    } else {
        None
    };
    let mut outs = match with_affixed_non_head {
        None => morph::synthesize_cached_traced_with_policy_and_role(
            g,
            id,
            w,
            &g.mrules[id.0 as usize],
            cache,
            mstats,
            trace,
            node_parent,
            policy,
            role,
        ),
        Some(variants) => variants
            .iter()
            .flat_map(|v| {
                morph::synthesize_cached_traced_with_policy_and_role(
                    g,
                    id,
                    v,
                    &g.mrules[id.0 as usize],
                    cache,
                    mstats,
                    trace,
                    node_parent,
                    policy,
                    role,
                )
            })
            .collect(),
    };
    if pg_fst::work::stopped() {
        if let (Some(recorder), Some(cause)) = (trace.mode().recorder(), CutCause::active()) {
            recorder.record_terminal(
                w,
                Decision::Cut {
                    cause,
                    stratum: w.stratum,
                },
            );
        }
        return Vec::new();
    }
    for o in &mut outs {
        // C# `Word.MorphologicalRuleApplied` steps the index only while a rule is pending. A blocking output is a fresh seed already at -1, and stepping it to -2 made `is_word_valid` drop it (sillsdev/PanGloss#423). The non-head index steps for every compounding rule, as in C#.
        if o.mrule_app_index >= 0 {
            o.mrule_app_index -= 1;
        }
        if is_compound {
            o.non_head_app_index -= 1;
        }
        if let Some(recorder) = trace.mode().recorder() {
            o.trace = recorder.advance(w.trace);
        }
        if o.track_rules() {
            o.extras
                .fired_rules_mut()
                .push(crate::extras::FiredRule::Morphological {
                    rule: id,
                    slot: None,
                });
        }
    }
    outs
}

/// For a compounding rule that lets its non-head carry affixes (#905, divergence 143) and a word whose current non-head still has unapplied rules: one copy of `w` per way the non-head's trail re-applies, each with the finished non-head in place. `None` leaves `w` to the ordinary path: the rule sets neither option, or its non-head is a bare root.
#[allow(clippy::too_many_arguments)]
fn affixed_non_head_variants(
    g: &Grammar,
    stratum: StratumId,
    id: MRuleId,
    w: &Word,
    cache: &RuleCache,
    stats: Option<&StatsCollector>,
    trace: &dyn TraceSink,
    parent: TraceHandle,
    policy: FinalTemplateSynthesisPolicy,
) -> Option<Vec<Word>> {
    let MorphRuleDef::Compounding(rule) = &g.mrules[id.0 as usize] else {
        return None;
    };
    if !morph::affixed_non_head::rule_takes_affixed_non_head(rule) {
        return None;
    }
    let nh = w.current_non_head().filter(|nh| nh.mrule_app_index >= 0)?;
    let at = w.non_head_app_index as usize;
    let mut seen = rustc_hash::FxHashSet::default();
    let mut variants = Vec::new();
    let mut current = vec![nh.clone()];
    while !current.is_empty() {
        let mut next = Vec::new();
        for member in current {
            if member.mrule_app_index < 0 {
                if seen.insert(member.dedup_key()) {
                    let mut with = w.clone();
                    with.non_heads_mut()[at] = member;
                    variants.push(with);
                }
                continue;
            }
            if !pg_fst::work::consume() {
                return Some(Vec::new());
            }
            let Some(Some(rid)) = member.trail.rule(member.mrule_app_index as usize) else {
                continue;
            };
            let role = match &g.mrules[rid.0 as usize] {
                MorphRuleDef::AffixProcess(def) if def.is_template_rule => {
                    RuleInvocationRole::TemplateSlot
                }
                _ => RuleInvocationRole::Ordinary,
            };
            // Entering a template: as on a word, the template's own required syntactic features (its part of speech) must unify with the word as it stands, or the template does not apply.
            if role == RuleInvocationRole::TemplateSlot {
                let after_template = |idx: i32| -> bool {
                    usize::try_from(idx)
                        .ok()
                        .and_then(|i| member.trail.rule(i))
                        .flatten()
                        .is_some_and(|prev| {
                            matches!(
                                &g.mrules[prev.0 as usize],
                                MorphRuleDef::AffixProcess(def) if def.is_template_rule
                            )
                        })
                };
                if !after_template(member.mrule_app_index + 1)
                    && !g.strata[stratum.0 as usize].templates.iter().any(|&tid| {
                        let tmpl = &g.templates[tid.0 as usize];
                        !tmpl.is_final
                            && tmpl.slots.iter().any(|slot| slot.rules.contains(&rid))
                            && is_unifiable(&member.syn_fs, g.fs_interner.get(tmpl.required_syn_fs))
                    })
                {
                    continue;
                }
            }
            next.extend(guided_synth(
                g, stratum, rid, &member, cache, stats, trace, parent, policy, role,
            ));
        }
        current = next;
    }
    Some(variants)
}

/// The ascending indices in `rules` that `guided_synth` could confirm `w` with: the trail's pending rule, or any compounding rule for an unspecified slot.
fn trail_positions(g: &Grammar, rules: &[MRuleId], w: &Word) -> Vec<usize> {
    let Some(pending) = usize::try_from(w.mrule_app_index)
        .ok()
        .and_then(|idx| w.trail.rule(idx))
    else {
        return Vec::new();
    };
    rules
        .iter()
        .enumerate()
        .filter(|&(_, &id)| match pending {
            Some(cur) => cur == id,
            None => matches!(g.mrules[id.0 as usize], MorphRuleDef::Compounding(_)),
        })
        .map(|(i, _)| i)
        .collect()
}

/// The stratum whose `mrules` list or affix-template slots contain `id`; a linear scan is fine since only a few final candidates use it.
fn owning_stratum(g: &Grammar, id: MRuleId) -> Option<StratumId> {
    for (si, sd) in g.strata.iter().enumerate() {
        if sd.mrules.contains(&id) {
            return Some(StratumId(si as u8));
        }
        for &tid in &sd.templates {
            if !pg_fst::work::consume() {
                return None;
            }
            for slot in &g.templates[tid.0 as usize].slots {
                if slot.rules.contains(&id) {
                    return Some(StratumId(si as u8));
                }
            }
        }
    }
    None
}

/// The word still has a pending unapplied rule belonging to `stratum`, so it left without finishing; a null pending slot's stratum comes from the pending non-head instead.
fn has_remaining_rules_from_stratum(g: &Grammar, w: &Word, stratum: StratumId) -> bool {
    if w.mrule_app_index < 0 {
        return false;
    }
    let idx = w.mrule_app_index as usize;
    match w.trail.rule(idx) {
        Some(Some(cur)) => owning_stratum(g, cur) == Some(stratum),
        Some(None) => w.current_non_head().map(|nh| nh.stratum) == Some(stratum),
        None => false,
    }
}

/// Mirrors C#'s `SynthesisStratumRule.Apply`. Gates, in order: pass the word through unchanged if
/// its root's stratum is shallower than this one (depth is the strata index, and lexical lookup has
/// already set `input.stratum` from the root entry); keep only words whose last applied rule was
/// final; drop words that still owe this stratum a rule; then apply trailing in-place prules and
/// clear the final flag.
///
/// `cache` is required, unlike the analysis entry points above: this is the hot synthesis path the
/// compile-once cache exists for. See `crate::cache`'s module doc.
pub fn synthesize_stratum(
    g: &Grammar,
    stratum: StratumId,
    input: Word,
    cap: usize,
    cache: &RuleCache,
) -> Vec<Word> {
    // No production call site: `pg-parse` threads its own budget through `synthesize_stratum_traced` directly; this exists for test callers.
    let budget = WordBudget::without_reserve(cap);
    synthesize_stratum_traced(
        g,
        stratum,
        input,
        cache,
        &budget,
        None,
        &crate::trace::NoopSink,
        TraceHandle::DUMMY,
    )
}

/// The result of applying one stratum's ordered phonological rules to a single word.
///
/// A stopped fold has no output: its last shape is only an intermediate and must not be treated as
/// a completed surface. `work_steps` is the cumulative owner-budget measurement.
#[derive(Debug)]
pub struct PhonologyCascadeOutcome {
    pub output: Option<Word>,
    /// Rule identities whose budgeted invocation began, in authored order.
    pub visited_prule_ids: Vec<PRuleId>,
    /// Invoked rules that produced a shape; an empty result means the rule was visited but did not apply.
    pub applied_prule_ids: Vec<PRuleId>,
    pub capped: bool,
    pub timed_out: bool,
    pub work_steps: usize,
}

/// Apply only `stratum`'s authored phonological-rule order to `input`.
///
/// This is the shared owner fold used by ordinary stratum synthesis and by callers that already
/// have a resolved `Word` context. It intentionally does not run morphological rules, templates,
/// or final-template admission. Rule selection, first-result semantics, statistics, tracing, and
/// the shared work/deadline budget match the existing trailing phonological pass.
#[allow(clippy::too_many_arguments)]
pub fn synthesize_phonological_stratum_traced(
    g: &Grammar,
    stratum: StratumId,
    mut input: Word,
    cache: &RuleCache,
    budget: &WordBudget,
    stats: Option<&StatsCollector>,
    trace: &dyn TraceSink,
    parent: TraceHandle,
) -> PhonologyCascadeOutcome {
    let _work_scope = budget.enter();
    let sd = &g.strata[stratum.0 as usize];
    let rule_parent = input.trace.unwrap_or(parent);
    let mut visited_prule_ids = Vec::new();
    let mut applied_prule_ids = Vec::new();

    for &pid in &sd.prules {
        if budget.synthesis_over_budget() {
            break;
        }
        visited_prule_ids.push(pid);
        let prule_stats = stats.map(|stats| PRuleStatsCtx {
            stats,
            stratum,
            id: pid,
            direction: crate::stats::Direction::Synthesis,
        });
        let _phon_time = prule_stats.map(PRuleStatsCtx::time);
        if let Some(ctx) = prule_stats {
            ctx.record_attempt(input.shape.len() as u64);
        }
        let mut reordered_morphs = None;
        let mut anchor_keys = None;
        let result = match &g.prules[pid.0 as usize] {
            pg_grammar_model::model::PhonRuleDef::Rewrite(r) => {
                match rewrite::synthesize_with_mpr_cached_traced_stats(
                    g,
                    pid,
                    r,
                    &input,
                    cache,
                    trace,
                    rule_parent,
                    prule_stats,
                ) {
                    Some(rewritten) => {
                        anchor_keys = rewritten.anchor_keys;
                        vec![rewritten.shape]
                    }
                    None => Vec::new(),
                }
            }
            pg_grammar_model::model::PhonRuleDef::Metathesis(r) => {
                match metathesis::synthesize_cached_traced(
                    g,
                    pid,
                    r,
                    &input,
                    cache.prule_metathesis(pid),
                    trace,
                    rule_parent,
                ) {
                    Some(applied) => {
                        reordered_morphs = Some((applied.morphs, applied.extras));
                        vec![applied.shape]
                    }
                    None => Vec::new(),
                }
            }
        };
        if let Some(ctx) = prule_stats {
            ctx.record_outcome(result.len() as u64);
        }
        if let Some(shape) = result.into_iter().next() {
            applied_prule_ids.push(pid);
            if input.track_rules() {
                input
                    .extras
                    .fired_rules_mut()
                    .push(crate::extras::FiredRule::Phonological { rule: pid });
            }
            if let Some(keys) = anchor_keys {
                input.note_rewrite_spans(&shape, &keys, pid);
                input.remap_morph_orders(input.shape.len(), &keys);
            }
            input.shape = shape;
            if let Some((morphs, extras)) = reordered_morphs {
                input.morphs = morphs;
                // Only the shape marks and stretched ends are carried, since the swap leaves pinned starts and the rest of the extras as they were.
                input
                    .extras
                    .set_shape_marks(extras.deleted_gaps().to_vec(), extras.bare_nodes().to_vec());
                input
                    .extras
                    .set_stretched_ends(extras.stretched_ends().to_vec());
                if let Some(marks) = extras.span_marks() {
                    *input.extras.span_marks_mut() = marks.clone();
                }
            }
            if let Some(recorder) = trace.mode().recorder() {
                input.trace = recorder.advance(input.trace);
            }
        }
    }

    let stopped = pg_fst::work::stopped();
    PhonologyCascadeOutcome {
        output: (!stopped).then_some(input),
        visited_prule_ids,
        applied_prule_ids,
        capped: budget.capped(),
        timed_out: budget.timed_out(),
        work_steps: budget.work_steps(),
    }
}

/// `synthesize_stratum`'s traced sibling; the caller passes a real handle once, and every deeper call resolves the cursor off the `Word` itself.
#[allow(clippy::too_many_arguments)]
pub fn synthesize_stratum_traced(
    g: &Grammar,
    stratum: StratumId,
    input: Word,
    cache: &RuleCache,
    budget: &WordBudget,
    stats: Option<&StatsCollector>,
    trace: &dyn TraceSink,
    parent: TraceHandle,
) -> Vec<Word> {
    synthesize_stratum_traced_with_policy(
        g,
        stratum,
        input,
        cache,
        budget,
        FinalTemplateSynthesisPolicy::default(),
        None,
        stats,
        trace,
        parent,
    )
}

/// Policy-aware sibling of `synthesize_stratum_traced`; the compatibility wrapper preserves the
/// historical partial-word rescue behavior. `rule_filter` is the morpher-wide selector, consulted
/// only to find the last admitted stratum (`Grammar::is_blocking_stratum`); `None` admits every
/// stratum, so the grammar's last stratum blocks.
#[allow(clippy::too_many_arguments)]
pub fn synthesize_stratum_traced_with_policy(
    g: &Grammar,
    stratum: StratumId,
    mut input: Word,
    cache: &RuleCache,
    budget: &WordBudget,
    policy: FinalTemplateSynthesisPolicy,
    rule_filter: Option<RuleFilter>,
    stats: Option<&StatsCollector>,
    trace: &dyn TraceSink,
    parent: TraceHandle,
) -> Vec<Word> {
    let _work_scope = budget.enter();
    input.flags.final_template_state = crate::word::FinalTemplateState::None;
    // Entry gate. C# has no trace call here either, so this stays untraced to match.
    if (input.stratum.0 as usize) > (stratum.0 as usize) {
        return vec![input];
    }

    let sd = &g.strata[stratum.0 as usize];
    let node_parent = input.trace.unwrap_or(parent);
    let trace_mode = trace.mode();
    if trace_mode.is_tree() {
        trace.begin_apply_stratum(node_parent, stratum, &input);
    }

    let admitted = admitted_mrule_flags(g, rule_filter);
    let admitted = admitted.as_deref();
    let mut candidates = synth_apply_mrules(
        g,
        stratum,
        sd,
        admitted,
        &input,
        cache,
        stats,
        trace,
        node_parent,
        budget,
        policy,
    );
    candidates.extend(synth_apply_templates(
        g,
        stratum,
        sd,
        admitted,
        &input,
        cache,
        stats,
        trace,
        node_parent,
        budget,
        policy,
    ));

    let blocking = g.is_blocking_stratum(stratum, |s| {
        rule_filter.is_none_or(|f| f(RuleRef::Stratum(s)))
    });
    let mut out = WordSet::default();
    let mut remaining = candidates.into_iter();
    while let Some(w) = remaining.next() {
        if !pg_fst::work::consume() {
            cut_synthesis(trace, budget, &w);
            for abandoned in remaining {
                cut_synthesis(trace, budget, &abandoned);
            }
            return Vec::new();
        }
        let w_parent = w.trace.unwrap_or(node_parent);
        // PORT-CORRESPONDENCE: `SynthesisStratumRule.Apply` passes a non-blocking stratum's words on unchecked and still open.
        if !blocking {
            if trace_mode.is_tree() {
                trace.end_apply_stratum(w_parent, stratum, &w);
            }
            insert_synthesis_word(&mut out, w, trace_mode.recorder());
            continue;
        }
        // Only a word whose last applied template was non-final is refused; `None` (no template) proceeds.
        if w.flags.is_last_applied_rule_final == Some(false) {
            if trace_mode.is_tree() {
                trace.non_final_template_applied_last(w_parent, stratum, &w);
            } else if let Some(recorder) = trace_mode.recorder() {
                recorder.record_at(&w, Decision::NonfinalTemplateLast { stratum });
            }
            continue;
        }
        // Drop partial parses that still owe this stratum a rule.
        if has_remaining_rules_from_stratum(g, &w, stratum) {
            if trace_mode.is_tree() {
                if trace.captures_details() {
                    trace.failed_partial_parse(
                        w_parent,
                        &w,
                        crate::trace::PartialParseCause::RemainingRulesInStratum,
                    );
                } else {
                    trace.failed(w_parent, &w, FailureReason::PartialParse);
                }
            } else if let Some(recorder) = trace_mode.recorder() {
                recorder.record_at(&w, Decision::RemainingRulesInStratum { stratum });
            }
            continue;
        }
        // C# `SynthesisStratumRule.Apply` never reassigns `Word.Stratum`, unlike the analysis direction.
        let outcome = synthesize_phonological_stratum_traced(
            g,
            stratum,
            w.clone(),
            cache,
            budget,
            stats,
            trace,
            node_parent,
        );
        let Some(mut nw) = outcome.output else {
            cut_synthesis(trace, budget, &w);
            return Vec::new();
        };
        nw.flags.is_last_applied_rule_final = None;
        if trace_mode.is_tree() {
            trace.end_apply_stratum(w_parent, stratum, &nw);
        }
        insert_synthesis_word(&mut out, nw, trace_mode.recorder());
    }
    if trace_mode.is_tree() && out.is_empty() {
        trace.end_apply_stratum(node_parent, stratum, &input);
    }
    out.into_vec()
}

#[allow(clippy::too_many_arguments)]
fn synth_apply_mrules(
    g: &Grammar,
    stratum: StratumId,
    sd: &pg_grammar_model::model::StratumDef,
    admitted: Option<&[bool]>,
    input: &Word,
    cache: &RuleCache,
    stats: Option<&StatsCollector>,
    trace: &dyn TraceSink,
    parent: TraceHandle,
    budget: &WordBudget,
    policy: FinalTemplateSynthesisPolicy,
) -> Vec<Word> {
    if budget.synthesis_over_budget() {
        cut_synthesis(trace, budget, input);
        return Vec::new();
    }
    let key = |w: &Word| w.dedup_key();
    // A selector-excluded rule never matches a trail; only a compounding rule can match an unspecified slot, so it stays.
    let rules: Vec<MRuleId> = sd
        .mrules
        .iter()
        .copied()
        .filter(|id| {
            admitted.is_none_or(|a| {
                a[id.0 as usize] || matches!(g.mrules[id.0 as usize], MorphRuleDef::Compounding(_))
            })
        })
        .collect();
    let apply_rule = |i: usize, w: &Word| -> Vec<Word> {
        if budget.synthesis_over_budget() {
            cut_synthesis(trace, budget, w);
            return Vec::new();
        }
        guided_synth(
            g,
            stratum,
            rules[i],
            w,
            cache,
            stats,
            trace,
            parent,
            policy,
            RuleInvocationRole::Ordinary,
        )
    };
    let casc = Cascade::new(true, usize::MAX).with_rule_work_owner(
        stats,
        stratum,
        &rules,
        crate::stats::Direction::Synthesis,
    );
    let n = rules.len();
    // Only the rule the trail expects next can confirm a word, so only its position is attempted.
    let positions = |w: &Word| trail_positions(g, &rules, w);
    // Synthesis mrules are in declaration order — no reverse, unlike analysis.
    let cascade_out = match sd.mrule_order {
        MorphRuleOrder::Linear => casc.linear_at(input.clone(), &positions, &apply_rule, &key),
        MorphRuleOrder::Unordered => casc.combination_at(
            n,
            input.clone(),
            &positions,
            &|_, _, _| (),
            &|i, w, &()| apply_rule(i, w),
            &key,
        ),
    };
    let mut result = Vec::new();
    let _cascade_memory = cascade_out.memory;
    for w in cascade_out.words {
        if !pg_fst::work::consume() {
            cut_synthesis(trace, budget, &w);
            return Vec::new();
        }
        // A final word yields directly; otherwise run templates on it.
        if w.flags.is_last_applied_rule_final == Some(true) {
            result.push(w);
        } else {
            result.extend(synth_apply_templates(
                g, stratum, sd, admitted, &w, cache, stats, trace, parent, budget, policy,
            ));
        }
    }
    result
}

/// Whether `word`'s root *entry* (distinct from `Word::flags.is_partial`) is flagged partial; the guessed-root arm is load-bearing since indexing `allomorph_owners` with the guessed sentinel panics.
fn root_is_partial(g: &Grammar, word: &Word) -> bool {
    match word.root_allomorph {
        Some(allo) if allo == AllomorphId::GUESSED => match word.root_runtime() {
            Some(crate::word::RuntimeRoot::Guessed(gr)) => {
                g.entries[gr.pattern_entry.0 as usize].is_partial()
            }
            Some(crate::word::RuntimeRoot::Supplied(_)) | None => false,
        },
        Some(allo) => match g.allomorph_owners[allo.0 as usize] {
            AllomorphOwner::Root(le, _) => g.entries[le.0 as usize].is_partial(),
            AllomorphOwner::Affix(..) => false,
        },
        None => false,
    }
}

/// Walks the root's family (if any) in document order for the most specific applicable relative, swapping in against `best`'s CURRENT (possibly already-swapped) FS, never the original `input`; a guessed root returns unchanged, faithfully (C#'s fabrication never sets a family either).
fn choose_inflectional_stem(g: &Grammar, input: &Word, recorder: Option<&dyn Recorder>) -> Word {
    let Some(root_id) = input.root_allomorph else {
        return input.clone();
    };
    if root_id == AllomorphId::GUESSED {
        return input.clone();
    }
    let AllomorphOwner::Root(le, _) = g.allomorph_owners[root_id.0 as usize] else {
        return input.clone();
    };
    let Some(family) = g.entries[le.0 as usize].family else {
        return input.clone();
    };
    if input.real_fs.is_empty() {
        return input.clone();
    }

    let mut best = input.clone();
    for &rel in &g.families[family.0 as usize].entries {
        if rel == le {
            continue;
        }
        let rel_entry = &g.entries[rel.0 as usize];
        if g.morphemes[rel_entry.morpheme.0 as usize].stratum != input.stratum {
            continue;
        }
        let rel_syn = g.fs_interner.get(rel_entry.syn_fs);
        if !is_unifiable(&input.real_fs, rel_syn) || !subsumes(&best.syn_fs, rel_syn) {
            continue;
        }
        let remainder = subtract(rel_syn, &best.syn_fs);
        if !remainder.is_empty() && is_unifiable(&input.real_fs, &remainder) {
            let parent = best.trace;
            best = crate::morph::seed_from_entry(g, rel, input.real_fs.clone());
            best.set_collect_partials(input.collect_partials());
            best.set_track_rules(input.track_rules());
            if let Some(recorder) = recorder {
                best.trace = recorder.advance(parent);
            }
        }
    }
    best
}

#[allow(clippy::too_many_arguments)]
fn synth_apply_templates(
    g: &Grammar,
    stratum: StratumId,
    sd: &pg_grammar_model::model::StratumDef,
    admitted: Option<&[bool]>,
    input: &Word,
    cache: &RuleCache,
    stats: Option<&StatsCollector>,
    trace: &dyn TraceSink,
    parent: TraceHandle,
    budget: &WordBudget,
    policy: FinalTemplateSynthesisPolicy,
) -> Vec<Word> {
    if budget.synthesis_over_budget() {
        cut_synthesis(trace, budget, input);
        return Vec::new();
    }
    // The realizational/syntactic unifiability check returns early BEFORE `choose_inflectional_stem` runs, against the word as handed in.
    if !is_unifiable(&input.real_fs, &input.syn_fs) {
        return Vec::new();
    }
    // Shadowed so every use below reads the POST-swap word.
    let recorder = trace.mode().recorder();
    let input = choose_inflectional_stem(g, input, recorder);
    let input = &input;
    let in_key = input.dedup_key();
    let mut out = WordSet::default();
    // The root does not change across templates, so this check is hoisted out of the loop.
    let root_partial = root_is_partial(g, input);
    let mut applicable = false;
    let mut unique_applicable = None;
    for &tid in &sd.templates {
        if !pg_fst::work::consume() {
            cut_synthesis(trace, budget, input);
            return Vec::new();
        }
        let tmpl = &g.templates[tid.0 as usize];
        let req = g.fs_interner.get(tmpl.required_syn_fs);
        let syntactic_eligible = is_unifiable(&input.syn_fs, req);
        if !syntactic_eligible || root_partial {
            if let Some(recorder) = recorder {
                recorder.record_at(
                    input,
                    Decision::TemplateIneligible {
                        template: tid,
                        clause: if syntactic_eligible {
                            TemplateClause::PartialRoot
                        } else {
                            TemplateClause::Syntactic
                        },
                        analysis: false,
                    },
                );
            }
            continue;
        }
        unique_applicable = if applicable { None } else { Some(tid) };
        applicable = true;
        for w in guided_template_apply(
            g, stratum, tid, input, cache, stats, trace, parent, budget, policy,
        ) {
            let final_flag = w.flags.is_partial() || tmpl.is_final;
            let mut w = w;
            w.flags.is_last_applied_rule_final = Some(final_flag);
            insert_synthesis_word(&mut out, w, recorder);
        }
    }
    // No template output: pass the input through UNLESS it is non-partial AND some template was applicable, else a templateless stratum would skip the mrule recursion below entirely.
    if out.is_empty() {
        if input.flags.is_partial() || !applicable {
            let mut w = input.clone();
            // PORT-CORRESPONDENCE: `SynthesisAffixTemplatesRule.Apply` closes the passthrough only when some template was applicable.
            if applicable {
                w.flags.is_last_applied_rule_final = Some(true);
            }
            out.insert(w);
        } else {
            match trace.mode() {
                crate::trace::TraceMode::Tree => {
                    let node_parent = input.trace.unwrap_or(parent);
                    trace.applicable_templates_not_applied(
                        node_parent,
                        stratum,
                        input,
                        unique_applicable,
                    );
                }
                crate::trace::TraceMode::Observe(recorder) if !budget.search_stopped() => {
                    recorder.record_at(
                        input,
                        Decision::ApplicableTemplatesNotApplied {
                            stratum,
                            template: unique_applicable,
                        },
                    );
                }
                crate::trace::TraceMode::Observe(_) => cut_synthesis(trace, budget, input),
                _ => {}
            }
        }
    }

    match sd.mrule_order {
        MorphRuleOrder::Linear => {}
        MorphRuleOrder::Unordered => {
            // For each changed template output, including the passthrough above when present, also run the mrules on it.
            let templated: Vec<Word> = out.iter().cloned().collect();
            for t in templated {
                if !pg_fst::work::consume() {
                    cut_synthesis(trace, budget, &t);
                    return Vec::new();
                }
                if t.dedup_key() != in_key {
                    for m in synth_apply_mrules(
                        g, stratum, sd, admitted, &t, cache, stats, trace, parent, budget, policy,
                    ) {
                        insert_synthesis_word(&mut out, m, recorder);
                    }
                }
            }
        }
    }

    out.into_vec()
}
