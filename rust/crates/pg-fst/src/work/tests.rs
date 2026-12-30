use super::*;

#[test]
fn word_memory_is_released_with_its_owner_and_the_stop_is_latched() {
    let budget = WorkBudget::new(100).with_word_cap(Some(10));
    let _scope = budget.enter();
    let mut first = WordMemory::active();
    assert!(first.charge(6));
    {
        let mut second = WordMemory::active();
        assert!(second.charge(4));
    }
    assert!(first.charge(4));
    assert!(!first.charge(1));
    assert!(budget.capped() && budget.word_capped());
    drop(first);
    let mut later = WordMemory::active();
    assert!(!later.charge(1));
    assert_eq!(budget.used(), 0);
}

#[test]
fn reservations_stop_at_the_exact_cap_and_remain_stopped() {
    let budget = WorkBudget::new(3);
    for _ in 0..3 {
        assert!(budget.consume());
    }
    for _ in 0..3 {
        assert!(!budget.consume());
    }
    assert_eq!(budget.used(), 3);
    assert!(budget.capped());
    assert!(!budget.timed_out());
}

#[test]
fn nested_scopes_restore_the_callers_meter_on_unwind() {
    let outer = WorkBudget::new(3);
    let _outer_scope = outer.enter();
    let outer_key = active_budget_key();
    assert_ne!(outer_key, 0);
    assert!(consume());
    let inner = WorkBudget::new(1);
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _inner_scope = inner.enter();
        assert_ne!(active_budget_key(), outer_key);
        assert!(consume());
        assert!(!consume());
        panic!("exercise scope unwinding");
    }));
    assert!(result.is_err());
    assert_eq!(active_budget_key(), outer_key);
    assert!(consume());
    assert_eq!(outer.used(), 2);
    assert_eq!(inner.used(), 1);
    assert!(!outer.capped());
    assert!(inner.capped());
}

#[test]
fn a_word_meter_is_not_inherited_by_another_thread() {
    let budget = WorkBudget::new(0);
    let _scope = budget.enter();
    assert!(std::thread::spawn(consume).join().unwrap());
    assert!(!consume());
    assert!(budget.capped());
}

#[test]
fn zero_deadline_refuses_inner_search_work_without_a_step() {
    let budget = WorkBudget::new(100).with_timeout(Some(Duration::ZERO));
    let _scope = budget.enter();
    assert!(!consume());
    assert_eq!(budget.used(), 0);
    assert!(budget.timed_out());
    assert!(!budget.capped());
}

fn budget_past_its_deadline_mid_interval() -> WorkBudget {
    let budget = WorkBudget::new(1_000).with_timeout(Some(Duration::from_millis(200)));
    assert!(budget.consume());
    std::thread::sleep(std::time::Duration::from_millis(250));
    budget
}

#[test]
fn a_deadline_stops_reservations_within_one_poll_interval() {
    let budget = budget_past_its_deadline_mid_interval();
    let granted = (0..DEADLINE_POLL_INTERVAL)
        .take_while(|_| budget.consume())
        .count();
    assert_eq!(granted, DEADLINE_POLL_INTERVAL - 1);
    assert!(budget.timed_out());
    assert!(!budget.capped());
}

#[test]
fn a_poll_observes_the_deadline_between_reservation_polls() {
    let budget = budget_past_its_deadline_mid_interval();
    assert!(budget.stopped());
    assert!(budget.timed_out());
    assert_eq!(budget.used(), 1);
}

#[test]
fn the_cap_is_exact_between_clock_reads() {
    let budget =
        WorkBudget::new(DEADLINE_POLL_INTERVAL + 3).with_timeout(Some(Duration::from_secs(3600)));
    let granted = (0..DEADLINE_POLL_INTERVAL * 2)
        .take_while(|_| budget.consume())
        .count();
    assert_eq!(granted, DEADLINE_POLL_INTERVAL + 3);
    assert!(budget.capped());
}

#[test]
fn suspended_reservations_check_the_stops_but_spend_nothing_until_the_guard_drops() {
    let budget = WorkBudget::new(3);
    assert!(budget.consume());
    {
        let _suspended = budget.suspend();
        for _ in 0..4 {
            assert!(budget.consume());
        }
        assert_eq!(budget.used(), 1);
    }
    assert!(budget.consume());
    assert!(budget.consume());
    assert!(!budget.consume());
    assert_eq!(budget.used(), 3);
}

#[test]
fn plain_suspended_work_is_not_counted_against_the_bound() {
    let budget = WorkBudget::new(10);
    {
        let _suspended = budget.suspend();
        assert!((0..1000).all(|_| budget.consume()));
    }
    assert_eq!(budget.counted_free(), 0);
    assert_eq!((0..100).take_while(|_| budget.consume()).count(), 10);
}

#[test]
fn suspended_work_stops_as_capped_when_it_and_the_spent_work_reach_twice_the_cap() {
    let budget = WorkBudget::new(10);
    for _ in 0..4 {
        assert!(budget.consume());
    }
    let granted = {
        let _suspended = budget.suspend_counted();
        (0..100).take_while(|_| budget.consume()).count()
    };
    assert_eq!(granted, 16);
    assert!(budget.capped());
    assert_eq!(budget.used(), 4);
    assert_eq!(budget.counted_free(), 16);
}

#[test]
fn nested_suspensions_share_one_per_word_bound() {
    let budget = WorkBudget::new(10);
    assert!(budget.consume());
    assert!(budget.consume());
    let outer = budget.suspend_counted();
    let mut granted = (0..6).take_while(|_| budget.consume()).count();
    {
        let _inner = budget.suspend_counted();
        granted += (0..100).take_while(|_| budget.consume()).count();
    }
    drop(outer);
    assert_eq!(granted, 18);
    assert!(budget.capped());
    assert_eq!(budget.used(), 2);
}

#[test]
fn a_deadline_stops_suspended_reservations() {
    let budget = budget_past_its_deadline_mid_interval();
    let _suspended = budget.suspend();
    let granted = (0..DEADLINE_POLL_INTERVAL * 2)
        .take_while(|_| budget.consume())
        .count();
    assert!(granted <= DEADLINE_POLL_INTERVAL, "granted {granted}");
    assert!(budget.timed_out());
}

#[test]
fn a_cancel_flag_stops_suspended_reservations() {
    let budget = WorkBudget::new(1_000_000);
    let flag: CancelFlag = Arc::new(AtomicBool::new(false));
    let budget = budget.with_cancel(Some(flag.clone()));
    let _suspended = budget.suspend_counted();
    assert!((0..200).all(|_| budget.consume()));
    flag.store(true, Ordering::Relaxed);
    let granted = (0..DEADLINE_POLL_INTERVAL * 2)
        .take_while(|_| budget.consume())
        .count();
    assert!(granted <= DEADLINE_POLL_INTERVAL, "granted {granted}");
    assert!(budget.cancelled());
}

#[test]
fn free_work_leaves_spent_work_only_the_room_up_to_twice_the_cap() {
    let budget = WorkBudget::new(10);
    {
        let _suspended = budget.suspend_counted();
        assert!((0..15).all(|_| budget.consume()));
    }
    let granted = (0..100).take_while(|_| budget.consume()).count();
    assert_eq!(granted, 5);
    assert!(budget.capped());
    assert_eq!(budget.used() + budget.counted_free(), 20);
}

#[test]
fn an_ordinary_suspension_inside_a_counted_one_is_not_counted() {
    let budget = WorkBudget::new(10);
    let _outer = budget.suspend_counted();
    assert!((0..5).all(|_| budget.consume()));
    {
        let _plain = budget.suspend();
        assert!((0..1000).all(|_| budget.consume()));
    }
    assert!((0..5).all(|_| budget.consume()));
    assert_eq!(budget.counted_free(), 10);
}

#[test]
fn a_counted_suspension_inside_an_ordinary_one_is_not_counted() {
    let budget = WorkBudget::new(10);
    {
        let _plain = budget.suspend();
        let _inner = budget.suspend_counted();
        assert!((0..100).all(|_| budget.consume()));
    }
    assert_eq!(budget.counted_free(), 0);
    let granted = (0..20).take_while(|_| budget.consume()).count();
    assert_eq!(granted, 10);
}

#[test]
fn a_polled_external_cancel_stops_a_budget_that_carries_a_flag() {
    use std::cell::Cell;
    use std::rc::Rc;
    let polls = Rc::new(Cell::new(0usize));
    let seen = Rc::clone(&polls);
    let flagged = WorkBudget::new(1_000_000).with_cancel(Some(Arc::new(AtomicBool::new(false))));
    let unflagged = WorkBudget::new(1_000_000);
    let granted = with_external_cancel(
        move || {
            seen.set(seen.get() + 1);
            seen.get() >= 3
        },
        || {
            assert!((0..1000).all(|_| unflagged.consume()), "no flag, no probe");
            (0..100_000).take_while(|_| flagged.consume()).count()
        },
    );
    assert!(flagged.cancelled() && flagged.capped());
    assert!(!unflagged.cancelled());
    assert_eq!(polls.get(), 3, "latched after the first yes");
    assert!(granted <= 3 * DEADLINE_POLL_INTERVAL, "granted {granted}");
    assert!(
        !external_cancel_tripped(),
        "the probe is gone with its scope"
    );
}

#[test]
fn external_cancel_scopes_nest_and_restore_after_a_panic() {
    with_external_cancel(
        || false,
        || {
            assert!(with_external_cancel(|| true, external_cancel_tripped));
            assert!(!external_cancel_tripped(), "the outer probe is back");
        },
    );
    let panicked = std::panic::catch_unwind(|| with_external_cancel(|| true, || panic!("boom")));
    assert!(panicked.is_err());
    assert!(!external_cancel_tripped(), "unwinding restored the caller");
}
