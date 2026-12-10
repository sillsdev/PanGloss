use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use pg_cascade::{Interrupt, InterruptReason};
use pg_parse::EngineConfig;

use crate::screen::ScreenWaitError;
use crate::Session;

const GRAMMAR: &str = include_str!("../../../tests/data/screen-guess-roots-grammar.xml");

/// What a test sees of the builds, and the gate that holds one open.
#[derive(Default)]
pub(crate) struct Probe {
    pub(crate) started: AtomicUsize,
    pub(crate) finished: AtomicUsize,
    held: AtomicBool,
    pub(crate) panic_build: AtomicBool,
    pub(crate) refuse_spawn: AtomicBool,
}

impl Probe {
    /// Blocks the build at its polls while a test holds it, until the session closes.
    pub(crate) fn hold(&self, closed: &AtomicBool) {
        assert!(!self.panic_build.load(Ordering::SeqCst), "test build panic");
        while self.held.load(Ordering::SeqCst) && !closed.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

fn session(guess: bool, config: EngineConfig) -> Session {
    Session::open_hc_xml(GRAMMAR, config.with_guess(Some(guess))).unwrap()
}

fn within(limit: Duration) -> Interrupt {
    let deadline = Instant::now() + limit;
    Interrupt::from_poll(move || (Instant::now() >= deadline).then_some(InterruptReason::Deadline))
}

fn wait_for(what: &str, done: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !done() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn concurrent_requests_during_one_build_make_exactly_one_build() {
    let session = Arc::new(session(false, EngineConfig::cli()));
    session
        .screen_builds()
        .probe
        .held
        .store(true, Ordering::SeqCst);
    let askers: Vec<_> = (0..8)
        .map(|_| {
            let session = Arc::clone(&session);
            std::thread::spawn(move || session.screen(&Interrupt::never()).is_ok())
        })
        .collect();
    wait_for("the build to start", || {
        session.screen_builds().probe.started.load(Ordering::SeqCst) == 1
    });
    session
        .screen_builds()
        .probe
        .held
        .store(false, Ordering::SeqCst);
    for asker in askers {
        assert!(asker.join().unwrap(), "every waiter gets the screen");
    }
    assert_eq!(
        session.screen_builds().probe.started.load(Ordering::SeqCst),
        1
    );
    session.screen(&Interrupt::never()).unwrap();
    assert_eq!(
        session.screen_builds().probe.started.load(Ordering::SeqCst),
        1
    );
}

#[test]
fn a_request_that_times_out_during_the_build_is_unavailable_and_a_later_one_gets_the_screen() {
    let session = session(false, EngineConfig::cli());
    session
        .screen_builds()
        .probe
        .held
        .store(true, Ordering::SeqCst);
    let timed_out = session.screen(&within(Duration::from_millis(30)));
    assert_eq!(
        timed_out.err(),
        Some(ScreenWaitError::Interrupted(InterruptReason::Deadline))
    );
    assert_eq!(
        session
            .screen_builds()
            .probe
            .finished
            .load(Ordering::SeqCst),
        0
    );
    session
        .screen_builds()
        .probe
        .held
        .store(false, Ordering::SeqCst);
    let screen = session.screen(&Interrupt::never()).unwrap();
    assert!(screen.refusal().is_none());
    assert_eq!(
        session.screen_builds().probe.started.load(Ordering::SeqCst),
        1
    );
}

#[test]
fn closing_the_session_stops_a_build_in_progress() {
    let session = session(false, EngineConfig::cli());
    let screens = Arc::clone(session.screen_builds());
    screens.probe.held.store(true, Ordering::SeqCst);
    assert!(session.screen(&within(Duration::from_millis(30))).is_err());
    wait_for("the build to start", || {
        screens.probe.started.load(Ordering::SeqCst) == 1
    });
    let closed_at = Instant::now();
    drop(session);
    wait_for("the build to stop", || {
        screens.probe.finished.load(Ordering::SeqCst) == 1
    });
    assert!(closed_at.elapsed() < Duration::from_secs(30));
    assert!(
        screens.screen.cell.get().is_none(),
        "a stopped build keeps nothing"
    );
}

#[test]
fn a_refused_build_stays_refused_and_is_never_retried() {
    let session = session(true, EngineConfig::cli());
    for _ in 0..3 {
        let screen = session.screen(&Interrupt::never()).unwrap();
        assert!(
            screen.refusal().is_some(),
            "guessing roots refuses the cascade"
        );
    }
    assert_eq!(
        session.screen_builds().probe.started.load(Ordering::SeqCst),
        1
    );
    let capped = self::session(true, EngineConfig::cli().with_word_mem_cap(Some(1)));
    for _ in 0..3 {
        let screen = capped.check_screen(&Interrupt::never()).unwrap();
        assert_eq!(screen.refusal().unwrap().code, "budget.construction");
    }
    assert_eq!(
        capped.screen_builds().probe.started.load(Ordering::SeqCst),
        1
    );
}

#[test]
fn a_build_that_panics_is_a_kept_internal_failure_and_is_not_retried() {
    let session = session(false, EngineConfig::cli());
    session
        .screen_builds()
        .probe
        .panic_build
        .store(true, Ordering::SeqCst);
    for _ in 0..3 {
        match session.screen(&Interrupt::never()) {
            Err(ScreenWaitError::BuildFailed(why)) => {
                assert!(
                    why.contains("test build panic") && why.contains("not retried"),
                    "{why}"
                )
            }
            other => panic!("expected a failed build, got {:?}", other.map(|_| ())),
        }
    }
    assert_eq!(
        session.screen_builds().probe.started.load(Ordering::SeqCst),
        1
    );
}

#[test]
fn a_thread_that_cannot_start_answers_internal_and_the_next_request_tries_again() {
    let session = session(false, EngineConfig::cli());
    session
        .screen_builds()
        .probe
        .refuse_spawn
        .store(true, Ordering::SeqCst);
    assert!(matches!(
        session.screen(&Interrupt::never()),
        Err(ScreenWaitError::BuildFailed(_))
    ));
    assert!(session
        .screen(&Interrupt::never())
        .unwrap()
        .refusal()
        .is_none());
}
