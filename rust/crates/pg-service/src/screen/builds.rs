//! The screens of one session, each built once in the background and shared by every request.
//!
//! A build runs under the session's limits (its byte ceiling and the session's own interrupt, which fires when the
//! session closes), never under a request's deadline. A request waits for it up to its own interrupt and answers
//! "unavailable" if that fires first; the build carries on. A refused build is a kept [`ScreenSession`] and is not
//! retried. A build that panics is kept as [`ScreenWaitError::BuildFailed`] and is not retried either; a thread that
//! cannot be spawned is reported to that request and the next request tries again. Targets without threads (wasm32)
//! build on the first request with no deadline.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use pg_cascade::{Interrupt, InterruptReason};
use pg_grammar::model::Grammar;

use super::{BuildLimits, ScreenSession};

/// How often a waiting request looks at its own interrupt; the end of a build wakes it at once.
const POLL: Duration = Duration::from_millis(5);

/// Why a request got no screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScreenWaitError {
    /// The request's own interrupt fired, or the session closed; the build, if one runs, goes on.
    Interrupted(InterruptReason),
    /// The build panicked or its thread could not start: an internal error, with the reason.
    BuildFailed(String),
}

/// How a slot's build stands. A built screen is in the slot's cell, not here.
#[derive(Clone)]
enum Phase {
    Idle,
    Building,
    Built,
    /// Stopped by the session's interrupt, so the session is closing.
    Stopped(InterruptReason),
    /// The build panicked. Kept, not retried: the same grammar would panic again.
    Failed(String),
}

/// One screen: the cell a build fills, what the build is built with, and where its waiters sleep.
pub(crate) struct Slot {
    pub(crate) cell: OnceLock<ScreenSession>,
    phase: Mutex<Phase>,
    done: Condvar,
    guess_roots: bool,
    bytes: u64,
}

impl Slot {
    fn new(guess_roots: bool, bytes: u64) -> Self {
        Slot {
            cell: OnceLock::new(),
            phase: Mutex::new(Phase::Idle),
            done: Condvar::new(),
            guess_roots,
            bytes,
        }
    }
}

/// Which of the session's two screens.
#[derive(Clone, Copy)]
pub(crate) enum Which {
    /// The `screen` op's, built with the session's `GuessRoots`.
    Screen,
    /// The one `check` parses by, built without guessing.
    Check,
}

/// The session's screens and the one lock that makes their builds take turns.
pub(crate) struct ScreenBuilds {
    grammar: Arc<Grammar>,
    pub(crate) screen: Slot,
    check: Slot,
    /// Held for the length of a build, so the two screens never build at once.
    build: Mutex<()>,
    closed: AtomicBool,
    #[cfg(test)]
    pub(crate) probe: tests::Probe,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl ScreenBuilds {
    pub(crate) fn new(
        grammar: Arc<Grammar>,
        guess_roots: bool,
        screen_bytes: u64,
        check_bytes: u64,
    ) -> Arc<Self> {
        Arc::new(ScreenBuilds {
            grammar,
            screen: Slot::new(guess_roots, screen_bytes),
            check: Slot::new(false, check_bytes),
            build: Mutex::new(()),
            closed: AtomicBool::new(false),
            #[cfg(test)]
            probe: tests::Probe::default(),
        })
    }

    /// Stops every build in progress at its next poll; nothing starts after.
    pub(crate) fn close(&self) {
        self.closed.store(true, Ordering::Relaxed);
    }

    fn slot(&self, which: Which) -> &Slot {
        match which {
            Which::Screen => &self.screen,
            Which::Check => &self.check,
        }
    }

    /// The screen, starting its build if none has started. Waits while it builds, until `interrupt` names a reason:
    /// that is this request's, and the build goes on.
    pub(crate) fn get<'a>(
        self: &'a Arc<Self>,
        which: Which,
        interrupt: &Interrupt,
    ) -> Result<&'a ScreenSession, ScreenWaitError> {
        let slot = self.slot(which);
        if let Some(built) = slot.cell.get() {
            return Ok(built);
        }
        let mut phase = lock(&slot.phase);
        loop {
            if let Some(built) = slot.cell.get() {
                return Ok(built);
            }
            match phase.clone() {
                Phase::Idle => {
                    *phase = Phase::Building;
                    drop(phase);
                    if let Err(why) = self.start(which) {
                        *lock(&slot.phase) = Phase::Idle;
                        return Err(ScreenWaitError::BuildFailed(why));
                    }
                    // A request already out of time does not wait on the build it just started.
                    if let Some(reason) = interrupt.why() {
                        return Err(ScreenWaitError::Interrupted(reason));
                    }
                    phase = lock(&slot.phase);
                    continue;
                }
                Phase::Stopped(reason) => return Err(ScreenWaitError::Interrupted(reason)),
                Phase::Failed(why) => return Err(ScreenWaitError::BuildFailed(why)),
                Phase::Building | Phase::Built => {}
            }
            if let Some(reason) = interrupt.why() {
                return Err(ScreenWaitError::Interrupted(reason));
            }
            phase = slot
                .done
                .wait_timeout(phase, POLL)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    /// What the build asks between its operations: only that the session is still open.
    fn session_interrupt(self: &Arc<Self>) -> Interrupt {
        let builds = Arc::clone(self);
        Interrupt::from_poll(move || {
            #[cfg(test)]
            builds.probe.hold(&builds.closed);
            builds
                .closed
                .load(Ordering::Relaxed)
                .then_some(InterruptReason::Cancelled)
        })
    }

    /// Builds `which` and wakes its waiters; the stop of a build is kept only as a closing session.
    fn build_slot(self: &Arc<Self>, which: Which) {
        let slot = self.slot(which);
        let _turn = lock(&self.build);
        #[cfg(test)]
        self.probe.started.fetch_add(1, Ordering::SeqCst);
        let built = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            ScreenSession::build_within(
                Arc::clone(&self.grammar),
                slot.guess_roots,
                BuildLimits {
                    bytes: slot.bytes,
                    interrupt: self.session_interrupt(),
                },
            )
        }));
        #[cfg(test)]
        self.probe.finished.fetch_add(1, Ordering::SeqCst);
        let mut phase = lock(&slot.phase);
        match built {
            Ok(Ok(built)) => {
                let _ = slot.cell.set(built);
                *phase = Phase::Built;
            }
            Ok(Err(reason)) => *phase = Phase::Stopped(reason),
            Err(payload) => {
                let what = payload
                    .downcast_ref::<&str>()
                    .map(|m| (*m).to_string())
                    .or_else(|| payload.downcast_ref::<String>().cloned())
                    .unwrap_or_else(|| "no message".to_string());
                *phase = Phase::Failed(format!(
                    "the screen build panicked ({what}); it is not retried"
                ));
            }
        }
        slot.done.notify_all();
    }

    /// The build thread gets the stack the CLI's worker gets: the cascade recurses deeply on heavy grammars, and an
    /// overflow aborts the whole process.
    #[cfg(not(target_arch = "wasm32"))]
    fn start(self: &Arc<Self>, which: Which) -> Result<(), String> {
        #[cfg(test)]
        if self.probe.refuse_spawn.swap(false, Ordering::SeqCst) {
            return Err("could not start the screen build thread: test refusal".to_string());
        }
        let builds = Arc::clone(self);
        std::thread::Builder::new()
            .name("pg-screen-build".into())
            .stack_size(crate::WORKER_STACK_BYTES)
            .spawn(move || builds.build_slot(which))
            .map(drop)
            .map_err(|e| format!("could not start the screen build thread: {e}"))
    }

    /// No threads: the first request builds, and waits as long as it takes.
    #[cfg(target_arch = "wasm32")]
    fn start(self: &Arc<Self>, which: Which) -> Result<(), String> {
        self.build_slot(which);
        Ok(())
    }
}

#[cfg(test)]
mod tests;
