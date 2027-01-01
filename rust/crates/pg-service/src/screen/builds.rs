//! The screen of one session, built once in the background and shared by every request.
//!
//! A build runs under the session's limits (its byte ceiling and the session's own interrupt, which fires when the
//! session closes), never under a request's deadline. A request waits for it up to its own interrupt and answers
//! "unavailable" if that fires first; the build carries on. A refused build is a kept [`ScreenSession`] and is not
//! retried. A build that panics is kept as [`ScreenWaitError::BuildFailed`] and is not retried either; a thread that
//! cannot be spawned is reported to that request and the next request tries again. The second screen, with the template
//! stage, never holds a request up: the plain one answers while it builds and when it failed. Targets without threads (wasm32)
//! build on the first request with no deadline.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use pg_cascade::screen::Screen;
use pg_cascade::{CascadeLayers, Interrupt, InterruptReason};
use pg_grammar::model::Grammar;

#[cfg(not(target_arch = "wasm32"))]
use super::StageStatus;
use super::{BuildLimits, ScreenSession, StageChoice};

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
    bytes: u64,
}

impl Slot {
    fn new(bytes: u64) -> Self {
        Slot {
            cell: OnceLock::new(),
            phase: Mutex::new(Phase::Idle),
            done: Condvar::new(),
            bytes,
        }
    }
}

/// Compiled layers a session is given, with their finished screen tables when it has them.
type Precompiled = (CascadeLayers, Option<Screen>);

/// The session's screen.
pub(crate) struct ScreenBuilds {
    grammar: Arc<Grammar>,
    pub(crate) screen: Slot,
    closed: AtomicBool,
    /// Precompiled cascade layers loaded for runtime screening without `pg-foma`.
    preloaded: Mutex<Option<Precompiled>>,
    has_preloaded: AtomicBool,
    /// The session's `guess` setting, read by each build; set before the first build.
    guess: Mutex<Option<bool>>,
    /// Whether the build adds the template stage; set before the first build, default off.
    #[cfg(not(target_arch = "wasm32"))]
    template_stage: Mutex<StageChoice>,
    /// The second screen, with the template stage for long lists, or why there is none; empty until its one build ends.
    #[cfg(not(target_arch = "wasm32"))]
    staged: OnceLock<Result<ScreenSession, StageStatus>>,
    /// A long list has asked for `staged`.
    #[cfg(not(target_arch = "wasm32"))]
    stage_begun: AtomicBool,
    /// Explicit opt-in disk cache for compiled `CascadeLayers`; set before the first build.
    #[cfg(not(target_arch = "wasm32"))]
    cascade_cache: Mutex<Option<super::CascadeCacheConfig>>,
    /// Why a prebuild could not start its thread; the first request reports it once.
    prebuild_failure: Mutex<Option<String>>,
    #[cfg(test)]
    pub(crate) probe: tests::Probe,
}

/// Lowers the build thread below the request threads; Linux build workers inherit it.
#[cfg(all(unix, not(target_arch = "wasm32")))]
fn lower_priority() {
    // SAFETY: setpriority takes plain integers; who 0 means the calling thread on Linux (a thread is its own task).
    unsafe {
        libc::setpriority(libc::PRIO_PROCESS, 0, 10);
    }
}

#[cfg(windows)]
fn lower_priority() {
    use windows_sys::Win32::System::Threading::{
        GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL,
    };
    // SAFETY: the pseudo-handle of the calling thread is always valid.
    unsafe {
        SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
    }
}

#[cfg(not(any(unix, windows, target_arch = "wasm32")))]
fn lower_priority() {}

/// What a request is told of a build that panicked.
fn panic_text(payload: &(dyn std::any::Any + Send)) -> String {
    let what = payload
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("no message");
    format!("the screen build panicked ({what}); it is not retried")
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl ScreenBuilds {
    pub(crate) fn new(grammar: Arc<Grammar>, screen_bytes: u64) -> Arc<Self> {
        Self::with_preloaded(grammar, None, screen_bytes)
    }

    /// Constructs a `ScreenBuilds` slot backed by precompiled `layers` (no `pg-foma` compiler needed).
    pub(crate) fn from_layers(
        grammar: Arc<Grammar>,
        layers: CascadeLayers,
        screen: Option<Screen>,
        screen_bytes: u64,
    ) -> Arc<Self> {
        Self::with_preloaded(grammar, Some((layers, screen)), screen_bytes)
    }

    fn with_preloaded(
        grammar: Arc<Grammar>,
        preloaded: Option<Precompiled>,
        screen_bytes: u64,
    ) -> Arc<Self> {
        let has_preloaded = preloaded.is_some();
        Arc::new(ScreenBuilds {
            grammar,
            screen: Slot::new(screen_bytes),
            closed: AtomicBool::new(false),
            preloaded: Mutex::new(preloaded),
            has_preloaded: AtomicBool::new(has_preloaded),
            guess: Mutex::new(None),
            #[cfg(not(target_arch = "wasm32"))]
            template_stage: Mutex::new(StageChoice::Off),
            #[cfg(not(target_arch = "wasm32"))]
            staged: OnceLock::new(),
            #[cfg(not(target_arch = "wasm32"))]
            stage_begun: AtomicBool::new(false),
            #[cfg(not(target_arch = "wasm32"))]
            cascade_cache: Mutex::new(None),
            prebuild_failure: Mutex::new(None),
            #[cfg(test)]
            probe: tests::Probe::default(),
        })
    }

    /// Rebuilds the slot with `screen_bytes` while preserving any unconsumed precompiled layers.
    pub(crate) fn with_bytes(&self, grammar: Arc<Grammar>, screen_bytes: u64) -> Arc<Self> {
        let preloaded = lock(&self.preloaded).take();
        if preloaded.is_some() {
            self.has_preloaded.store(false, Ordering::Relaxed);
        }
        let builds = Self::with_preloaded(grammar, preloaded, screen_bytes);
        builds.use_guess(self.guess());
        builds
    }

    /// Tells the next build whether roots are guessed (`None`: the grammar's setting); a build already started is unchanged.
    pub(crate) fn use_guess(&self, guess: Option<bool>) {
        *lock(&self.guess) = guess;
    }

    pub(crate) fn guess(&self) -> Option<bool> {
        *lock(&self.guess)
    }

    /// True when this slot can produce a screen (either via `pg-foma` or preloaded `CascadeLayers`).
    pub(crate) fn has_source(&self) -> bool {
        cfg!(not(target_arch = "wasm32")) || self.has_preloaded.load(Ordering::Relaxed)
    }

    /// The byte ceiling configured for this slot's build.
    pub(crate) fn screen_bytes(&self) -> u64 {
        self.screen.bytes
    }

    /// Tells the next build whether to add the template stage; a build already started is unchanged.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn use_template_stage(&self, choice: StageChoice) {
        *lock(&self.template_stage) = choice;
    }

    /// Enables explicit opt-in disk caching of compiled `CascadeLayers`; a build already started is unchanged.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn use_cascade_cache(&self, cache: super::CascadeCacheConfig) {
        *lock(&self.cascade_cache) = Some(cache);
    }

    /// Stops every build in progress at its next poll; nothing starts after.
    pub(crate) fn close(&self) {
        self.closed.store(true, Ordering::Relaxed);
    }

    /// The screen for `words` words and how the stage stands. A long list starts the second screen, which has the
    /// template stage; the plain one answers until that is ready, and for good when there is none.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn get_for_words<'a>(
        self: &'a Arc<Self>,
        words: usize,
        interrupt: &Interrupt,
    ) -> Result<(&'a ScreenSession, StageStatus), ScreenWaitError> {
        let plain = self.get(interrupt)?;
        if plain.guess_overlay {
            return Ok((plain, plain.template_stage().clone()));
        }
        let (StageStatus::Off, None, false, Some(_)) = (
            plain.template_stage(),
            plain.refusal(),
            self.has_preloaded.load(Ordering::Relaxed),
            plain.char_ids.as_ref(),
        ) else {
            return Ok((plain, plain.template_stage().clone()));
        };
        if !StageChoice::ForWords(words).pays() {
            return Ok((plain, StageStatus::FewWords));
        }
        if !self.stage_begun.swap(true, Ordering::SeqCst) {
            self.start_stage(plain.analyzer.get().cloned(), plain.cache_config.clone());
        }
        Ok(match self.staged.get() {
            None => (plain, StageStatus::Building),
            Some(Ok(staged)) => (staged, staged.template_stage().clone()),
            Some(Err(why)) => (plain, why.clone()),
        })
    }

    /// Starts the one build of the stage, reusing `analyzer` if already loaded; a failure to start is kept like any other.
    #[cfg(not(target_arch = "wasm32"))]
    fn start_stage(
        self: &Arc<Self>,
        analyzer: Option<Arc<CascadeLayers>>,
        cache_config: Option<super::CascadeCacheConfig>,
    ) {
        let builds = Arc::clone(self);
        if let Err(why) = self.spawn(move || builds.build_stage_slot(analyzer, cache_config)) {
            let _ = self.staged.set(Err(StageStatus::Failed(why)));
        }
    }

    /// Builds the second screen, or keeps why there is none.
    #[cfg(not(target_arch = "wasm32"))]
    fn build_stage_slot(
        self: &Arc<Self>,
        analyzer: Option<Arc<CascadeLayers>>,
        cache_config: Option<super::CascadeCacheConfig>,
    ) {
        #[cfg(test)]
        self.probe.stage_started.fetch_add(1, Ordering::SeqCst);
        let built = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let limits = BuildLimits {
                bytes: self.screen.bytes,
                interrupt: self.session_interrupt(),
                template_stage: StageChoice::On,
                guess: None,
                cache: None,
            };
            ScreenSession::build_stage_over(
                Arc::clone(&self.grammar),
                analyzer,
                cache_config,
                limits,
            )
        }));
        let built = match built {
            Ok(Ok(built)) => built,
            Ok(Err(_)) => Err(StageStatus::Failed("the session closed".into())),
            Err(payload) => Err(StageStatus::Failed(panic_text(payload.as_ref()))),
        };
        let _ = self.staged.set(built);
        #[cfg(test)]
        self.probe.stage_finished.fetch_add(1, Ordering::SeqCst);
    }

    /// Starts the build now if none has started, and does not wait for it. A host calls this when it opens a grammar so
    /// the first request finds the screen built or building. It is the same build in the same slot as a request's, so a
    /// request that follows waits on it and nothing is built twice. A refusal or panic of the build is kept and reported
    /// to the first request that needs the screen, never here. A thread that cannot start is kept, and the first request
    /// reports it as `BuildFailed` once; the slot stays idle, so the request after that starts the build again.
    /// Targets without threads do nothing: building there would block the caller.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn prebuild(self: &Arc<Self>) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            if !self.has_source() {
                return;
            }
            let slot = &self.screen;
            let mut phase = lock(&slot.phase);
            if !matches!(*phase, Phase::Idle) || self.closed.load(Ordering::Relaxed) {
                return;
            }
            *phase = Phase::Building;
            drop(phase);
            if let Err(why) = self.start() {
                *lock(&self.prebuild_failure) = Some(why);
                *lock(&slot.phase) = Phase::Idle;
            }
        }
    }

    /// Warms `builds` sequentially on a single nice-10 background worker thread, avoiding concurrent N-grammar startup contention.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn prebuild_sequential(builds: Vec<Arc<Self>>) {
        if builds.len() <= 1 {
            if let Some(first) = builds.first() {
                first.prebuild();
            }
            return;
        }
        let mut queued: Vec<Arc<Self>> = Vec::new();
        for build in builds {
            if !build.has_source() || build.closed.load(Ordering::Relaxed) {
                continue;
            }
            let mut phase = lock(&build.screen.phase);
            if !matches!(*phase, Phase::Idle) {
                continue;
            }
            // Reserve every queued slot before spawning so `peek()` returns `Building` instead of spawning concurrently.
            *phase = Phase::Building;
            drop(phase);
            queued.push(build);
        }
        if queued.is_empty() {
            return;
        }
        let on_err: Vec<Arc<Self>> = queued.iter().map(Arc::clone).collect();
        #[cfg(test)]
        let spawned = if on_err[0].probe.refuse_spawn.swap(false, Ordering::SeqCst) {
            Err(std::io::Error::other("test refusal"))
        } else {
            std::thread::Builder::new()
                .name("pg-screen-build".into())
                .stack_size(crate::WORKER_STACK_BYTES)
                .spawn(move || {
                    lower_priority();
                    let mut iter = queued.into_iter();
                    while let Some(build) = iter.next() {
                        if build.closed.load(Ordering::Relaxed) {
                            for rest in std::iter::once(build).chain(iter) {
                                *lock(&rest.screen.phase) =
                                    Phase::Stopped(InterruptReason::Cancelled);
                                rest.screen.done.notify_all();
                            }
                            break;
                        }
                        build.build_slot();
                    }
                })
        };
        #[cfg(not(test))]
        let spawned = std::thread::Builder::new()
            .name("pg-screen-build".into())
            .stack_size(crate::WORKER_STACK_BYTES)
            .spawn(move || {
                lower_priority();
                let mut iter = queued.into_iter();
                while let Some(build) = iter.next() {
                    if build.closed.load(Ordering::Relaxed) {
                        for rest in std::iter::once(build).chain(iter) {
                            *lock(&rest.screen.phase) = Phase::Stopped(InterruptReason::Cancelled);
                            rest.screen.done.notify_all();
                        }
                        break;
                    }
                    build.build_slot();
                }
            });
        if let Err(e) = spawned {
            let why = format!("could not start the screen build thread: {e}");
            for build in on_err {
                *lock(&build.prebuild_failure) = Some(why.clone());
                *lock(&build.screen.phase) = Phase::Idle;
                build.screen.done.notify_all();
            }
        }
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) fn prebuild_sequential(_builds: Vec<Arc<Self>>) {}

    /// Returns the screen only if it has already finished building; never starts or waits for a build.
    pub(crate) fn built(&self) -> Option<&ScreenSession> {
        self.screen.cell.get()
    }

    /// The screen if built, `None` while a warm-up already under way builds it; never waits for that warm-up. A host that
    /// started no warm-up (`ScreenBuilds::prebuild`: the C ABI, a browser session, a test) builds here, as wasm always does,
    /// so the answer is `Used` or `Refused` and never `Building`: with nothing building, a later ask would find nothing new.
    pub(crate) fn peek(self: &Arc<Self>) -> Result<Option<&ScreenSession>, ScreenWaitError> {
        #[cfg(target_arch = "wasm32")]
        return self.get(&Interrupt::never()).map(Some);
        #[cfg(not(target_arch = "wasm32"))]
        {
            if let Some(built) = self.screen.cell.get() {
                return Ok(Some(built));
            }
            let phase = lock(&self.screen.phase).clone();
            match phase {
                Phase::Idle => self.get(&Interrupt::never()).map(Some),
                Phase::Building | Phase::Built => Ok(self.screen.cell.get()),
                Phase::Stopped(reason) => Err(ScreenWaitError::Interrupted(reason)),
                Phase::Failed(why) => Err(ScreenWaitError::BuildFailed(why)),
            }
        }
    }

    /// The screen, starting its build if none has started. Waits while it builds, until `interrupt` names a reason:
    /// that is this request's, and the build goes on.
    pub(crate) fn get<'a>(
        self: &'a Arc<Self>,
        interrupt: &Interrupt,
    ) -> Result<&'a ScreenSession, ScreenWaitError> {
        let slot = &self.screen;
        if let Some(built) = slot.cell.get() {
            return Ok(built);
        }
        if !self.has_source() {
            return Err(ScreenWaitError::BuildFailed(
                "screen compiler is not enabled and no precompiled cascade layers were loaded"
                    .to_string(),
            ));
        }
        let mut phase = lock(&slot.phase);
        loop {
            if let Some(built) = slot.cell.get() {
                return Ok(built);
            }
            match phase.clone() {
                Phase::Idle => {
                    if let Some(why) = lock(&self.prebuild_failure).take() {
                        return Err(ScreenWaitError::BuildFailed(why));
                    }
                    *phase = Phase::Building;
                    drop(phase);
                    if let Err(why) = self.start() {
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

    #[cfg(not(target_arch = "wasm32"))]
    fn build_grammar_session(
        &self,
        bytes: u64,
        interrupt: Interrupt,
    ) -> Result<ScreenSession, InterruptReason> {
        #[cfg(not(target_arch = "wasm32"))]
        let cache = lock(&self.cascade_cache).clone();
        let limits = BuildLimits {
            bytes,
            interrupt,
            template_stage: *lock(&self.template_stage),
            guess: self.guess(),
            #[cfg(not(target_arch = "wasm32"))]
            cache,
        };
        ScreenSession::build_within(Arc::clone(&self.grammar), limits)
    }

    #[cfg(target_arch = "wasm32")]
    fn build_grammar_session(
        &self,
        _bytes: u64,
        _interrupt: Interrupt,
    ) -> Result<ScreenSession, InterruptReason> {
        panic!("screen compiler is not enabled and no precompiled cascade layers were loaded")
    }

    /// Builds `which` and wakes its waiters; the stop of a build is kept only as a closing session.
    fn build_slot(self: &Arc<Self>) {
        let slot = &self.screen;
        #[cfg(test)]
        self.probe.started.fetch_add(1, Ordering::SeqCst);
        let preloaded = lock(&self.preloaded).take();
        let built = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let interrupt = self.session_interrupt();
            if let Some((layers, screen)) = preloaded {
                ScreenSession::from_precompiled(
                    Arc::clone(&self.grammar),
                    layers,
                    screen,
                    BuildLimits {
                        bytes: slot.bytes,
                        interrupt,
                        template_stage: StageChoice::Off,
                        guess: self.guess(),
                        #[cfg(not(target_arch = "wasm32"))]
                        cache: None,
                    },
                )
            } else {
                self.build_grammar_session(slot.bytes, interrupt)
            }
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
            Err(payload) => *phase = Phase::Failed(panic_text(payload.as_ref())),
        }
        slot.done.notify_all();
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn start(self: &Arc<Self>) -> Result<(), String> {
        let builds = Arc::clone(self);
        self.spawn(move || builds.build_slot())
    }

    /// The build thread gets the CLI worker's stack: an overflow in the deep cascade aborts the process.
    #[cfg(not(target_arch = "wasm32"))]
    fn spawn(&self, build: impl FnOnce() + Send + 'static) -> Result<(), String> {
        #[cfg(test)]
        if self.probe.refuse_spawn.swap(false, Ordering::SeqCst) {
            return Err("could not start the screen build thread: test refusal".to_string());
        }
        std::thread::Builder::new()
            .name("pg-screen-build".into())
            .stack_size(crate::WORKER_STACK_BYTES)
            .spawn(move || {
                lower_priority();
                build()
            })
            .map(drop)
            .map_err(|e| format!("could not start the screen build thread: {e}"))
    }

    /// No threads: the first request builds, and waits as long as it takes.
    #[cfg(target_arch = "wasm32")]
    fn start(self: &Arc<Self>) -> Result<(), String> {
        self.build_slot();
        Ok(())
    }
}

#[cfg(test)]
mod tests;
