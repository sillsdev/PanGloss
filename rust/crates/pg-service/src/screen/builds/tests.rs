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
    pub(crate) stage_started: AtomicUsize,
    pub(crate) stage_finished: AtomicUsize,
    held: AtomicBool,
    pub(crate) panic_build: AtomicBool,
    pub(crate) refuse_spawn: AtomicBool,
}

impl Probe {
    /// Holds (or releases) the build at its polls, for a test outside this module.
    pub(crate) fn hold_build(&self, on: bool) {
        self.held.store(on, Ordering::SeqCst);
    }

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
    let pattern = include_str!("../../../tests/data/screen-refused-pattern-grammar.xml");
    let session =
        Session::open_hc_xml(pattern, EngineConfig::cli().with_guess(Some(true))).unwrap();
    for _ in 0..3 {
        let screen = session.screen(&Interrupt::never()).unwrap();
        assert_eq!(
            screen.refusal().unwrap().code,
            "construct.several-character-tables"
        );
    }
    assert_eq!(
        session.screen_builds().probe.started.load(Ordering::SeqCst),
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

#[test]
fn prebuild_starts_the_one_build_without_waiting_and_a_request_shares_it() {
    let session = session(false, EngineConfig::cli());
    let screens = Arc::clone(session.screen_builds());
    screens.probe.held.store(true, Ordering::SeqCst);
    let before = Instant::now();
    session.prebuild_screen();
    assert!(
        before.elapsed() < Duration::from_secs(5),
        "prebuild must not wait"
    );
    wait_for("the build to start", || {
        screens.probe.started.load(Ordering::SeqCst) == 1
    });
    assert_eq!(screens.probe.finished.load(Ordering::SeqCst), 0);
    // A second prebuild and a request join the build in flight.
    session.prebuild_screen();
    assert!(session.screen(&within(Duration::from_millis(30))).is_err());
    screens.probe.held.store(false, Ordering::SeqCst);
    let screen = session.screen(&Interrupt::never()).unwrap();
    assert!(screen.refusal().is_none());
    assert_eq!(screens.probe.started.load(Ordering::SeqCst), 1);
}

#[test]
fn a_prebuilt_screen_gives_the_rows_a_lazy_one_does() {
    let lazy = session(false, EngineConfig::cli());
    let warm = session(false, EngineConfig::cli());
    warm.prebuild_screen();
    wait_for("the prebuild to finish", || {
        warm.screen_builds().screen.cell.get().is_some()
    });
    let words = ["kitabu", "kitab", "zzzz", "ab"];
    let rows = |screen: &crate::screen::ScreenSession| {
        let list: Vec<crate::screen::Word> = words
            .iter()
            .enumerate()
            .map(|(index, w)| crate::screen::Word {
                index,
                wordform: (*w).to_string(),
                count: 1,
            })
            .collect();
        let mut out = Vec::new();
        screen
            .run(
                &list,
                &[],
                1,
                None,
                |_| false,
                |row| {
                    out.push(format!("{:?} {:?}", row.outcome, row.reason));
                    Ok(())
                },
            )
            .unwrap();
        out
    };
    let expected = rows(lazy.screen(&Interrupt::never()).unwrap());
    assert_eq!(expected.len(), words.len());
    assert_eq!(rows(warm.screen(&Interrupt::never()).unwrap()), expected);
}

#[test]
fn a_prebuilt_refusal_is_reported_by_the_first_request_and_not_retried() {
    let pattern = include_str!("../../../tests/data/screen-refused-pattern-grammar.xml");
    let session =
        Session::open_hc_xml(pattern, EngineConfig::cli().with_guess(Some(true))).unwrap();
    session.prebuild_screen();
    wait_for("the prebuild to finish", || {
        session.screen_builds().screen.cell.get().is_some()
    });
    let screen = session.screen(&Interrupt::never()).unwrap();
    assert_eq!(
        screen.refusal().unwrap().code,
        "construct.several-character-tables"
    );
    assert_eq!(
        session.screen_builds().probe.started.load(Ordering::SeqCst),
        1
    );
}

#[test]
fn a_prebuild_that_cannot_start_is_reported_once_by_the_first_request_then_retried() {
    let session = session(false, EngineConfig::cli());
    session
        .screen_builds()
        .probe
        .refuse_spawn
        .store(true, Ordering::SeqCst);
    session.prebuild_screen();
    assert_eq!(
        session.screen_builds().probe.started.load(Ordering::SeqCst),
        0
    );
    match session.screen(&Interrupt::never()) {
        Err(ScreenWaitError::BuildFailed(why)) => assert!(why.contains("test refusal"), "{why}"),
        other => panic!("expected the kept failure, got {:?}", other.map(|_| ())),
    }
    assert!(session
        .screen(&Interrupt::never())
        .unwrap()
        .refusal()
        .is_none());
}

#[test]
fn a_prebuild_racing_first_requests_makes_one_build() {
    let session = Arc::new(session(false, EngineConfig::cli()));
    let askers: Vec<_> = (0..8)
        .map(|_| {
            let session = Arc::clone(&session);
            std::thread::spawn(move || session.screen(&Interrupt::never()).is_ok())
        })
        .collect();
    session.prebuild_screen();
    for asker in askers {
        assert!(asker.join().unwrap());
    }
    assert_eq!(
        session.screen_builds().probe.started.load(Ordering::SeqCst),
        1
    );
}

#[test]
fn closing_the_session_during_a_prebuild_stops_it() {
    let session = session(false, EngineConfig::cli());
    let screens = Arc::clone(session.screen_builds());
    screens.probe.held.store(true, Ordering::SeqCst);
    session.prebuild_screen();
    wait_for("the build to start", || {
        screens.probe.started.load(Ordering::SeqCst) == 1
    });
    let closed_at = Instant::now();
    drop(session);
    wait_for("the build to stop", || {
        screens.probe.finished.load(Ordering::SeqCst) == 1
    });
    assert!(closed_at.elapsed() < Duration::from_secs(30));
    assert!(screens.screen.cell.get().is_none());
}

#[test]
fn prebuild_sequential_marks_queued_slots_building_before_spawn() {
    let s0 = session(false, EngineConfig::cli());
    let s1 = session(false, EngineConfig::cli());
    let b0 = Arc::clone(s0.screen_builds());
    let b1 = Arc::clone(s1.screen_builds());
    b0.probe.hold_build(true);
    super::ScreenBuilds::prebuild_sequential(vec![Arc::clone(&b0), Arc::clone(&b1)]);
    wait_for("slot 0 to start", || {
        b0.probe.started.load(Ordering::SeqCst) == 1
    });

    // Slot 1 is queued: peek() must return Ok(None) immediately without spawning a concurrent thread.
    assert!(b1.peek().unwrap().is_none());
    assert_eq!(b1.probe.started.load(Ordering::SeqCst), 0);

    // Release slot 0; the single worker thread advances to slot 1 and finishes both.
    b0.probe.hold_build(false);
    wait_for("slot 1 to finish", || {
        b1.probe.finished.load(Ordering::SeqCst) == 1
    });
    assert_eq!(b0.probe.started.load(Ordering::SeqCst), 1);
    assert_eq!(b1.probe.started.load(Ordering::SeqCst), 1);
    assert!(b0.peek().unwrap().is_some());
    assert!(b1.peek().unwrap().is_some());
}

#[test]
fn prebuild_sequential_spawn_failure_records_error_on_all_queued_slots() {
    let s0 = session(false, EngineConfig::cli());
    let s1 = session(false, EngineConfig::cli());
    let b0 = Arc::clone(s0.screen_builds());
    let b1 = Arc::clone(s1.screen_builds());
    b0.probe.refuse_spawn.store(true, Ordering::SeqCst);
    super::ScreenBuilds::prebuild_sequential(vec![Arc::clone(&b0), Arc::clone(&b1)]);

    assert!(matches!(
        b0.get(&Interrupt::never()),
        Err(ScreenWaitError::BuildFailed(_))
    ));
    assert!(matches!(
        b1.get(&Interrupt::never()),
        Err(ScreenWaitError::BuildFailed(_))
    ));
    // Both reset to Idle, so a subsequent request retries cleanly.
    assert!(b0.get(&Interrupt::never()).is_ok());
    assert!(b1.get(&Interrupt::never()).is_ok());
}
