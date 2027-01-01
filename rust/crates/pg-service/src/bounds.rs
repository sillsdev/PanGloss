//! The bounds every request runs under, resolved once by the dispatcher, and the register of requests in flight.
//!
//! Threading model. A request is answered on one thread; what crosses threads is one flag per request, an
//! `Arc<AtomicBool>` inside [`CancelToken`]. [`Inflight`] maps a request `id` to that flag, behind a mutex held only to
//! look an id up. A `cancel` request, which may be answered on any thread, sets the flag; the running search reads it
//! where it reads its clock (every few dozen work steps), so it stops within one poll and answers with
//! [`StopReason::Cancelled`](crate::StopReason::Cancelled). `serve` answers `cancel` lines on its stdin-reader
//! thread while the main thread works; the C ABI answers it on whatever thread calls `hc_service_call`; WASM hands
//! the call a token whose flag the host sets from outside the call.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde::Serialize;

use crate::envelope::{ErrorBody, ErrorCode, Limits};
use crate::session::Session;

/// Per-word matcher work units when the request names none; the server's own work cap is the ceiling.
pub const DEFAULT_MAX_WORK: usize = 50_000_000;
/// Per-word wall clock when neither the request nor `--word-timeout-ms` names one.
pub const DEFAULT_WORD_TIMEOUT_MS: u64 = 10_000;
/// The longest wall clock a request may name when the server sets no ceiling.
pub const MAX_WORD_TIMEOUT_MS: u64 = 600_000;

/// A flag the host trips to say the work behind a request is no longer wanted. Clones share the flag.
#[derive(Debug, Clone, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    /// Whether a cancel was asked for: the shared flag, or a host's polled cancel
    /// ([`with_external_cancel`](pg_fst::work::with_external_cancel), the browser's way to cancel mid-call).
    /// A polled cancel is latched into the flag, so the searches that read only the flag see it too.
    pub fn is_cancelled(&self) -> bool {
        if self.0.load(Ordering::Relaxed) {
            return true;
        }
        if pg_fst::work::external_cancel_tripped() {
            self.0.store(true, Ordering::Relaxed);
            return true;
        }
        false
    }

    /// The shared flag, for a search that reads it.
    pub(crate) fn flag(&self) -> pg_fst::work::CancelFlag {
        Arc::clone(&self.0)
    }
}

/// Runs `f` with a host's polled cancel installed: `probe` answers whether the work behind the call is no longer
/// wanted, and every cancel check the call makes ([`CancelToken::is_cancelled`], the search budgets) asks it. For a
/// single-threaded host, the browser, whose cancel lives in memory the module cannot share a flag with.
pub fn with_external_cancel<R>(probe: impl Fn() -> bool + 'static, f: impl FnOnce() -> R) -> R {
    pg_fst::work::with_external_cancel(probe, f)
}

/// What the caller supplies per call besides the request.
#[derive(Debug, Clone, Copy)]
pub struct CallCtx<'a> {
    pub cancel: &'a CancelToken,
    /// The spelling marks of the service the call arrives on; `None` for a service that holds none. They live with the service, not the session, so services that share one grammar can hold different marks.
    pub marks: Option<&'a crate::SpellingMarks>,
}

/// What became of a `cancel`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum CancelState {
    /// The request is running; its flag is set and it stops at its next poll.
    Running,
    /// No request with that `id` has started. It will answer cancelled the moment it does.
    Pending,
    /// The request already answered; nothing changed.
    Finished,
}

/// How many ids the register remembers on each side.
const REMEMBERED: usize = 1024;

/// The requests of one session that are running, plus the cancels that arrived before their request.
#[derive(Default)]
pub struct Inflight(Mutex<Register>);

#[derive(Default)]
struct Register {
    running: Vec<(String, CancelToken)>,
    pending: VecDeque<String>,
    finished: VecDeque<String>,
}

/// Holds an `id` in the register until the request answers.
pub(crate) struct Flight<'a> {
    owner: &'a Inflight,
    id: String,
}

fn remember(list: &mut VecDeque<String>, id: String) {
    if list.len() == REMEMBERED {
        list.pop_front();
    }
    list.push_back(id);
}

impl Inflight {
    fn lock(&self) -> MutexGuard<'_, Register> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Registers a request as running. `None` when that `id` is already running. A cancel that arrived first trips
    /// `token` before this returns.
    pub(crate) fn begin(&self, id: &str, token: &CancelToken) -> Option<Flight<'_>> {
        let mut register = self.lock();
        if register.running.iter().any(|(running, _)| running == id) {
            return None;
        }
        if let Some(at) = register.pending.iter().position(|p| p == id) {
            register.pending.remove(at);
            token.cancel();
        }
        register.finished.retain(|f| f != id);
        register.running.push((id.to_string(), token.clone()));
        Some(Flight {
            owner: self,
            id: id.to_string(),
        })
    }

    /// Sets the flag of the running request named `target`; otherwise remembers the cancel for a request that has
    /// not started yet, unless `target` already answered.
    pub fn cancel(&self, target: &str) -> CancelState {
        let mut register = self.lock();
        if let Some((_, token)) = register.running.iter().find(|(id, _)| id == target) {
            token.cancel();
            return CancelState::Running;
        }
        if register.finished.iter().any(|f| f == target) {
            return CancelState::Finished;
        }
        if !register.pending.iter().any(|p| p == target) {
            remember(&mut register.pending, target.to_string());
        }
        CancelState::Pending
    }
}

impl Drop for Flight<'_> {
    fn drop(&mut self) {
        let mut register = self.owner.lock();
        register.running.retain(|(id, _)| *id != self.id);
        remember(&mut register.finished, std::mem::take(&mut self.id));
    }
}

/// One request's bounds, validated against the session's ceilings and the op's own work ceiling.
#[derive(Debug, Clone)]
pub struct Bounds {
    work_steps: Option<usize>,
    time: Option<Duration>,
    mem_bytes: Option<usize>,
    /// What the server's ceilings are, for an op whose default sits below them.
    server_work: Option<usize>,
    server_time: Option<Duration>,
    cancel: CancelToken,
    started: web_time::Instant,
    /// The marks of the service this request arrived on, empty when it holds none.
    marks: crate::SpellingMarks,
    /// The word lists as they were when the request began: the one snapshot a cache key and the search both read.
    lists: crate::HeldWordLists,
    /// The effective text policy snapshot for slot 0 (or default) as it was when the request began.
    text_policy: Arc<crate::text_policy::TextPolicySnapshot>,
    /// Per-grammar effective text policy snapshots captured when the request began.
    text_policies: Vec<Arc<crate::text_policy::TextPolicySnapshot>>,
    /// True once a caller explicitly attached a text policy snapshot via `with_text_policy` or `with_text_policies`.
    text_policy_attached: bool,
    /// Where an op sends a `partial` frame, when the call has a sink; `None` means the op sends none.
    partial: Option<PartialSink>,
}

/// The frame sink of one call: an op hands it the answer-so-far and the adapter writes it as a `partial` frame. It is
/// the one place a frame leaves the core before the final response; serve, WASM and the C ABI differ only in what they pass.
#[derive(Clone)]
pub struct PartialSink(std::sync::Arc<dyn Fn(crate::AnswerBody) + Send + Sync>);

impl PartialSink {
    pub(crate) fn new(send: impl Fn(crate::AnswerBody) + Send + Sync + 'static) -> Self {
        Self(std::sync::Arc::new(send))
    }

    pub(crate) fn send(&self, body: crate::AnswerBody) {
        (self.0)(body);
    }
}

impl std::fmt::Debug for PartialSink {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str("PartialSink")
    }
}

fn out_of_range(field: &str, least: u64, hard: Option<u64>) -> ErrorBody {
    let range = match hard {
        Some(hard) => format!("from {least} to {hard}"),
        None => format!("of at least {least}"),
    };
    ErrorBody::new(
        ErrorCode::BadRequest,
        format!("\"{field}\" must be an integer {range}"),
    )
}

impl Bounds {
    /// Checks `requested` against `ceilings` (the session's, from `ready.limits`) and `work_ceiling` (the most work
    /// steps this op may be given; `None` means no ceiling). `workSteps` and `memMib` below 1, and any value above its
    /// ceiling, are `bad_request`; `wordTimeoutMs` 0 means the server's default, as it always has.
    pub fn new(
        requested: Option<&Limits>,
        ceilings: &Limits,
        work_ceiling: Option<u64>,
        cancel: &CancelToken,
    ) -> Result<Self, ErrorBody> {
        let requested = requested.copied().unwrap_or_default();
        let check = |field: &str, value: Option<u64>, least: u64, hard: Option<u64>| match value {
            None => Ok(None),
            Some(n) if n >= least && hard.is_none_or(|hard| n <= hard) => Ok(Some(n)),
            Some(_) => Err(out_of_range(field, least, hard)),
        };
        let work_steps = check("maxWork", requested.work_steps, 1, work_ceiling)?;
        let time_ms = check(
            "wordTimeoutMs",
            requested.time_ms,
            0,
            Some(MAX_WORD_TIMEOUT_MS),
        )?;
        let mem_mib = check("maxMemMib", requested.mem_mib, 1, ceilings.mem_mib)?;
        Ok(Self {
            work_steps: work_steps.map(|n| n as usize),
            time: time_ms.filter(|ms| *ms != 0).map(Duration::from_millis),
            mem_bytes: mem_mib.map(|n| (n as usize).saturating_mul(1024 * 1024)),
            server_work: ceilings.work_steps.map(|n| n as usize),
            server_time: ceilings.time_ms.map(Duration::from_millis),
            cancel: cancel.clone(),
            started: web_time::Instant::now(),
            marks: crate::SpellingMarks::default(),
            lists: crate::HeldWordLists::default(),
            text_policy: Arc::new(crate::text_policy::TextPolicySnapshot::default()),
            text_policies: Vec::new(),
            text_policy_attached: false,
            partial: None,
        })
    }

    /// These bounds, with the sink the call's partial frames go to.
    pub(crate) fn with_partial(mut self, sink: Option<PartialSink>) -> Self {
        self.partial = sink;
        self
    }

    /// The sink for this call's partial frames, when its caller takes them.
    pub(crate) fn partial(&self) -> Option<&PartialSink> {
        self.partial.as_ref()
    }

    /// These bounds, carrying the marks of the service the request arrived on.
    pub(crate) fn with_marks(mut self, marks: Option<&crate::SpellingMarks>) -> Self {
        if let Some(marks) = marks {
            self.marks = marks.clone();
        }
        self
    }

    /// These bounds, carrying the one word-list snapshot the request reads.
    pub(crate) fn with_lists(mut self, lists: crate::HeldWordLists) -> Self {
        self.lists = lists;
        self
    }

    /// These bounds, carrying the one text-policy snapshot the request reads (slot 0).
    pub(crate) fn with_text_policy(
        mut self,
        text_policy: Arc<crate::text_policy::TextPolicySnapshot>,
    ) -> Self {
        self.text_policy = Arc::clone(&text_policy);
        self.text_policies = vec![text_policy];
        self.text_policy_attached = true;
        self
    }

    /// These bounds, carrying one text-policy snapshot per grammar slot.
    pub(crate) fn with_text_policies(
        mut self,
        text_policies: Vec<Arc<crate::text_policy::TextPolicySnapshot>>,
    ) -> Self {
        if let Some(first) = text_policies.first() {
            self.text_policy = Arc::clone(first);
        }
        self.text_policies = text_policies;
        self.text_policy_attached = true;
        self
    }

    /// The word lists as they were when the request began.
    pub(crate) fn lists(&self) -> &crate::HeldWordLists {
        &self.lists
    }

    /// The effective text policy snapshot for slot 0 as it was when the request began.
    pub(crate) fn text_policy(&self) -> &crate::text_policy::TextPolicySnapshot {
        &self.text_policy
    }

    /// The effective text policy snapshot for grammar slot `slot_idx`.
    pub(crate) fn text_policy_of(
        &self,
        slot_idx: usize,
    ) -> &crate::text_policy::TextPolicySnapshot {
        if self.text_policies.is_empty() {
            assert_eq!(
                slot_idx, 0,
                "no per-slot text policies attached for slot {slot_idx}"
            );
            return &self.text_policy;
        }
        self.text_policies
            .get(slot_idx)
            .unwrap_or_else(|| {
                panic!(
                    "missing text policy snapshot for grammar slot {slot_idx} (have {})",
                    self.text_policies.len()
                )
            })
            .as_ref()
    }

    /// Per-slot policy stamp hashes (`stamp_sha256`) matching the attached snapshots.
    pub(crate) fn text_policy_stamps(&self) -> Vec<Option<&str>> {
        if self.text_policies.is_empty() {
            return vec![self.text_policy.stamp_sha256.as_deref()];
        }
        self.text_policies
            .iter()
            .map(|p| p.stamp_sha256.as_deref())
            .collect()
    }

    /// The attached text policy snapshot for `slot_idx`, or `session`'s current policy for that slot when none was attached.
    pub(crate) fn text_policy_or_session_of(
        &self,
        session: &Session,
        slot_idx: usize,
    ) -> Arc<crate::text_policy::TextPolicySnapshot> {
        if self.text_policy_attached {
            if self.text_policies.is_empty() {
                assert_eq!(
                    slot_idx, 0,
                    "no per-slot text policies attached for slot {slot_idx}"
                );
                return Arc::clone(&self.text_policy);
            }
            Arc::clone(self.text_policies.get(slot_idx).unwrap_or_else(|| {
                panic!(
                    "missing text policy snapshot for grammar slot {slot_idx} (have {})",
                    self.text_policies.len()
                )
            }))
        } else {
            session.text_policy_of(slot_idx)
        }
    }

    /// The spelling marks the request's service holds.
    pub(crate) fn marks(&self) -> &crate::SpellingMarks {
        &self.marks
    }

    /// The bounds of a request that names none, under no ceilings.
    pub fn unbounded(cancel: &CancelToken) -> Self {
        Self::new(None, &Limits::default(), None, cancel).expect("no limits is always valid")
    }

    /// `ceilings` for a session: what `ready.limits` shows.
    pub(crate) fn of_session(
        session: &Session,
        requested: Option<&Limits>,
        work_ceiling: Option<u64>,
        cancel: &CancelToken,
    ) -> Result<Self, ErrorBody> {
        let ceilings = session.ceilings();
        Self::new(
            requested,
            ceilings,
            work_ceiling.or(ceilings.work_steps),
            cancel,
        )
    }

    /// Why an op that does its own counting should stop now, given `steps` it has used: a cancel, the request's
    /// deadline or its work bound. For ops whose work the engine does not meter.
    pub fn stop_now(&self, steps: usize) -> Option<crate::StopReason> {
        if self.cancel.is_cancelled() {
            Some(crate::StopReason::Cancelled)
        } else if self
            .time
            .is_some_and(|t| deadline_forced() || self.started.elapsed() >= t)
        {
            Some(crate::StopReason::Deadline)
        } else if self.work_steps.is_some_and(|w| steps > w) {
            Some(crate::StopReason::WorkLimit)
        } else {
            None
        }
    }

    /// What a construction asks between its operations: a cancel, or the request's own deadline (not the server's,
    /// which bounds a word's work, not a build). Counted from when the request began.
    pub fn interrupt(&self) -> pg_cascade::Interrupt {
        self.interrupt_at(self.time.and_then(|t| self.started.checked_add(t)))
    }

    /// [`Self::interrupt`] for an op that keeps its own clock: a cancel, or `limit` from now.
    /// An overflowing `limit` (such as `Duration::MAX`) leaves the interrupt unbounded by time.
    pub fn interrupt_within(&self, limit: Duration) -> pg_cascade::Interrupt {
        self.interrupt_at(web_time::Instant::now().checked_add(limit))
    }

    fn interrupt_at(&self, deadline: Option<web_time::Instant>) -> pg_cascade::Interrupt {
        let cancel = self.cancel.clone();
        let forced = deadline.is_some() && deadline_forced();
        pg_cascade::Interrupt::from_poll(move || {
            if cancel.is_cancelled() {
                Some(pg_cascade::InterruptReason::Cancelled)
            } else if forced || deadline.is_some_and(|d| web_time::Instant::now() >= d) {
                Some(pg_cascade::InterruptReason::Deadline)
            } else {
                None
            }
        })
    }

    /// Whether the request named a work, time or memory bound of its own.
    pub fn names_a_bound(&self) -> bool {
        self.work_steps.is_some() || self.time.is_some() || self.mem_bytes.is_some()
    }

    /// Whether a cancel has been asked for, before or while the op runs.
    pub fn is_cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }

    /// The bounds as a parse takes them: what the request named replaces the parser's own, the rest stays.
    pub fn run_bounds(&self) -> pg_parse::bounded::RunBounds {
        pg_parse::bounded::RunBounds {
            work_steps: self.work_steps,
            timeout: self
                .time
                .map(|t| if deadline_forced() { Duration::ZERO } else { t }),
            word_mem_cap: self.mem_bytes,
            cancel: Some(self.cancel.flag()),
        }
    }

    /// The work steps a matcher scan may use: the request's, else `default` under the server's cap.
    pub fn work_or(&self, default: usize) -> usize {
        self.work_steps
            .unwrap_or_else(|| default.min(self.server_work.unwrap_or(usize::MAX).max(1)))
    }

    /// The wall clock a scan may use: the request's, else the server's, else `default_ms`.
    pub fn time_or(&self, default_ms: u64) -> Duration {
        self.time
            .or(self.server_time)
            .unwrap_or(Duration::from_millis(default_ms))
    }

    /// These bounds with the wall clock of one step cut to `remaining`: the step's own limit (the request's, else the
    /// server's) still applies when it is shorter. For an op that spends one total deadline over many parses.
    pub fn within(&self, remaining: Duration) -> Bounds {
        if remaining == Duration::MAX {
            return self.clone();
        }
        let own = self.time.or(self.server_time);
        let mut narrowed = self.clone();
        narrowed.time = Some(own.map_or(remaining, |t| t.min(remaining)));
        narrowed
    }

    /// Like [`Self::within`], but anchors the narrowed clock at `now` so an already-remaining duration is not double-subtracted.
    pub fn within_from_now(&self, remaining: Duration) -> Bounds {
        if remaining == Duration::MAX {
            return self.clone();
        }
        let own = self.remaining_time();
        let mut narrowed = self.clone();
        narrowed.started = web_time::Instant::now();
        narrowed.time = Some(own.map_or(remaining, |t| t.min(remaining)));
        narrowed
    }

    /// The shared cancel flag, for a scan that reads it itself.
    pub fn cancel_flag(&self) -> pg_fst::work::CancelFlag {
        self.cancel.flag()
    }

    /// Remaining wall-clock allowance for this request (request timeout, else server word timeout), counted from when the request began.
    pub fn remaining_time(&self) -> Option<Duration> {
        self.time
            .or(self.server_time)
            .map(|t| t.saturating_sub(self.started.elapsed()))
    }

    /// The memory bound the request named, in bytes.
    pub fn mem_bytes(&self) -> Option<usize> {
        self.mem_bytes
    }

    /// The work steps the request named, if it named any.
    pub fn requested_work(&self) -> Option<usize> {
        self.work_steps
    }

    /// The wall clock the request named, if it named any.
    pub fn requested_time(&self) -> Option<Duration> {
        self.time
    }

    /// A matcher budget under these bounds: `work` steps, `time`, the memory bound if one was named, and the cancel flag.
    pub fn matcher_budget(&self, work: usize, time: Duration) -> pg_fst::work::WorkBudget {
        let budget = pg_fst::work::WorkBudget::new(work)
            .with_timeout(Some(time))
            .with_cancel(Some(self.cancel.flag()));
        match self.mem_bytes {
            Some(bytes) => budget.with_retained_cap(Some(bytes)),
            None => budget,
        }
    }
}

#[cfg(test)]
thread_local! {
    static DEADLINE_FORCED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
fn deadline_forced() -> bool {
    DEADLINE_FORCED.get()
}

#[cfg(not(test))]
const fn deadline_forced() -> bool {
    false
}

/// Runs `f` on this thread as if every time bound a request names had already passed.
#[cfg(test)]
pub(crate) fn with_deadline_passed<R>(f: impl FnOnce() -> R) -> R {
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            DEADLINE_FORCED.set(false);
        }
    }
    DEADLINE_FORCED.set(true);
    let _reset = Reset;
    f()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cancel_before_its_request_trips_it_at_start_once() {
        let register = Inflight::default();
        assert_eq!(register.cancel("p1"), CancelState::Pending);
        let token = CancelToken::new();
        let flight = register.begin("p1", &token).unwrap();
        assert!(token.is_cancelled());
        assert_eq!(register.cancel("p1"), CancelState::Running);
        drop(flight);
        assert_eq!(register.cancel("p1"), CancelState::Finished);
        let again = CancelToken::new();
        let _flight = register.begin("p1", &again).unwrap();
        assert!(
            !again.is_cancelled(),
            "a finished id is not cancelled again"
        );
    }

    #[test]
    fn a_polled_external_cancel_trips_the_token_and_latches_its_flag() {
        let token = CancelToken::new();
        assert!(!token.is_cancelled());
        let polls = std::rc::Rc::new(std::cell::Cell::new(0));
        let seen = std::rc::Rc::clone(&polls);
        with_external_cancel(
            move || {
                seen.set(seen.get() + 1);
                seen.get() > 1
            },
            || {
                assert!(!token.is_cancelled(), "the probe has not said yes yet");
                assert!(token.is_cancelled());
            },
        );
        assert!(
            token.flag().load(Ordering::Relaxed),
            "latched into the flag the searches read"
        );
        assert!(
            token.is_cancelled(),
            "and it stays cancelled outside the scope"
        );
        assert!(!CancelToken::new().is_cancelled());
    }

    #[test]
    fn an_id_already_running_is_refused() {
        let register = Inflight::default();
        let token = CancelToken::new();
        let _first = register.begin("p1", &token).unwrap();
        assert!(register.begin("p1", &CancelToken::new()).is_none());
    }

    #[test]
    fn limits_above_a_ceiling_or_below_one_are_bad_requests() {
        let ceilings = Limits {
            work_steps: Some(100),
            time_ms: Some(50),
            mem_mib: Some(8),
        };
        let cancel = CancelToken::new();
        let ask = |limits: Limits| Bounds::new(Some(&limits), &ceilings, Some(100), &cancel);
        assert!(ask(Limits {
            work_steps: Some(100),
            time_ms: Some(50),
            mem_mib: Some(8)
        })
        .is_ok());
        for bad in [
            Limits {
                work_steps: Some(0),
                ..Limits::default()
            },
            Limits {
                work_steps: Some(101),
                ..Limits::default()
            },
            Limits {
                time_ms: Some(MAX_WORD_TIMEOUT_MS + 1),
                ..Limits::default()
            },
            Limits {
                mem_mib: Some(9),
                ..Limits::default()
            },
        ] {
            assert_eq!(ask(bad).unwrap_err().code, ErrorCode::BadRequest);
        }
    }

    #[test]
    fn interrupt_within_duration_max_does_not_panic_or_stop() {
        let cancel = CancelToken::new();
        let bounds = Bounds::unbounded(&cancel);
        let interrupt = bounds.interrupt_within(Duration::MAX);
        assert_eq!(interrupt.why(), None);
        cancel.cancel();
        assert_eq!(
            interrupt.why(),
            Some(pg_cascade::InterruptReason::Cancelled)
        );
    }

    #[test]
    fn within_from_now_anchors_clock_at_now() {
        let cancel = CancelToken::new();
        let mut bounds = Bounds::unbounded(&cancel);
        bounds.started = web_time::Instant::now() - Duration::from_millis(1200);
        bounds.time = Some(Duration::from_millis(2000));

        let remaining = Duration::from_millis(800);
        let old = bounds.within(remaining);
        assert!(
            old.remaining_time().is_some_and(|r| r.is_zero()),
            "within double-subtracts elapsed time from already-remaining durations"
        );

        let fresh = bounds.within_from_now(remaining);
        let fresh_rem = fresh.remaining_time().expect("bounded");
        assert!(
            fresh_rem > Duration::from_millis(600) && fresh_rem <= remaining,
            "within_from_now should preserve ~800ms remaining, got {fresh_rem:?}"
        );

        let zero = bounds.within(Duration::ZERO);
        assert_eq!(
            zero.within_from_now(remaining).remaining_time(),
            Some(Duration::ZERO),
            "within_from_now must never extend an already-exhausted bound"
        );
    }
}
