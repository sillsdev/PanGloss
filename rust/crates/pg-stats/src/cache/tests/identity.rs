//! Engine, grammar-hash and work-cap identity checks, stale handles and counter limits.

use super::*;

#[test]
fn huge_counter_round_trips_and_overflow_is_rejected() {
    let mut outcome = StatsCache::open_in_memory("hash-a").unwrap();
    let mut word = sample_word("apu");
    word.facts[0].work = i64::MAX as u64;
    outcome.cache.flush(&sample_run(), &[word]).unwrap();

    let per_object = crate::report::per_object_report(
        outcome.cache.connection(),
        &crate::report::PerObjectFilter::default(),
    )
    .unwrap();
    assert_eq!(per_object[0].work, i64::MAX);

    let mut overflowing = sample_word("beta");
    overflowing.facts[0].work = i64::MAX as u64 + 1;
    let err = outcome
        .cache
        .flush(&sample_run(), &[overflowing])
        .unwrap_err();
    assert!(matches!(
        err,
        StatsError::CounterOverflow {
            counter: "work",
            ..
        }
    ));
}

#[test]
fn flush_rejects_a_different_engine_after_the_first_run() {
    let mut outcome = StatsCache::open_in_memory("hash-a").unwrap();
    outcome
        .cache
        .flush(&sample_run(), &[sample_word("apu")])
        .unwrap();
    let mut other = sample_run();
    other.engine = "foma".to_string();
    let err = outcome
        .cache
        .flush(&other, &[sample_word("beta")])
        .expect_err("one cache must not accept facts from two engines");
    assert!(matches!(
        err,
        StatsError::EngineMismatch {
            existing,
            requested
        } if existing == "hc" && requested == "foma"
    ));
    let run_count: i64 = outcome
        .cache
        .connection()
        .query_row("SELECT COUNT(*) FROM run", [], |row| row.get(0))
        .unwrap();
    assert_eq!(run_count, 1, "a rejected flush must write nothing");
}

#[test]
fn concurrent_first_writers_cannot_mix_engines() {
    let dir = TempDir::new("pg-stats-engine-race");
    let cache_path = dir.path().join("cache.sqlite3");
    drop(StatsCache::open(&cache_path, "hash-a").unwrap());

    let barrier = Arc::new(Barrier::new(2));
    let spawn_writer = |engine: &'static str, form: &'static str| {
        let cache_path = cache_path.clone();
        let barrier = Arc::clone(&barrier);
        thread::spawn(move || {
            let mut cache = StatsCache::open(&cache_path, "hash-a").unwrap().cache;
            let mut run = sample_run();
            run.engine = engine.to_string();
            barrier.wait();
            cache.flush(&run, &[sample_word(form)])
        })
    };
    let hc = spawn_writer("hc", "apu");
    let foma = spawn_writer("foma", "beta");
    let results = [hc.join().unwrap(), foma.join().unwrap()];

    assert_eq!(
        results.iter().filter(|result| result.is_ok()).count(),
        1,
        "flush outcomes: {results:?}"
    );
    assert_eq!(
        results
            .iter()
            .filter(|result| matches!(result, Err(StatsError::EngineMismatch { .. })))
            .count(),
        1
    );
    let cache = StatsCache::open(&cache_path, "hash-a").unwrap().cache;
    let engines: i64 = cache
        .connection()
        .query_row("SELECT COUNT(DISTINCT engine) FROM run", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(engines, 1);
}

#[test]
fn stale_handle_cannot_append_after_another_grammar_recreates_the_cache() {
    let dir = TempDir::new("pg-stats-stale-grammar");
    let cache_path = dir.path().join("cache.sqlite3");
    let mut stale = StatsCache::open(&cache_path, "hash-a").unwrap().cache;
    stale.flush(&sample_run(), &[sample_word("apu")]).unwrap();

    let mut fresh = StatsCache::open(&cache_path, "hash-b").unwrap();
    assert!(fresh.wiped);
    let mut fresh_run = sample_run();
    fresh_run.grammar_hash = "hash-b".to_string();
    fresh
        .cache
        .flush(&fresh_run, &[sample_word("beta")])
        .unwrap();

    let err = stale
        .flush(&sample_run(), &[sample_word("gamma")])
        .expect_err("a stale handle must not append its old grammar after recreation");
    assert!(matches!(err, StatsError::GrammarMismatch { .. }), "{err}");
    let distinct_hashes: i64 = fresh
        .cache
        .connection()
        .query_row("SELECT COUNT(DISTINCT grammar_hash) FROM run", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(distinct_hashes, 1);
}

#[test]
fn concurrent_first_writers_cannot_mix_grammar_hashes() {
    let dir = TempDir::new("pg-stats-grammar-race");
    let cache_path = dir.path().join("cache.sqlite3");
    let cache_a = StatsCache::open(&cache_path, "hash-a").unwrap().cache;
    let cache_b = StatsCache::open(&cache_path, "hash-b").unwrap().cache;
    let barrier = Arc::new(Barrier::new(2));
    let spawn_writer =
        |mut cache: StatsCache, hash: &'static str, form: &'static str, barrier: Arc<Barrier>| {
            thread::spawn(move || {
                let mut run = sample_run();
                run.grammar_hash = hash.to_string();
                barrier.wait();
                cache.flush(&run, &[sample_word(form)])
            })
        };
    let a = spawn_writer(cache_a, "hash-a", "apu", Arc::clone(&barrier));
    let b = spawn_writer(cache_b, "hash-b", "beta", Arc::clone(&barrier));
    let results = [a.join().unwrap(), b.join().unwrap()];
    assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);

    let cache = StatsCache::open(&cache_path, "hash-b").unwrap().cache;
    let distinct_hashes: i64 = cache
        .connection()
        .query_row("SELECT COUNT(DISTINCT grammar_hash) FROM run", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(distinct_hashes, 1);
}

#[test]
fn reopening_at_a_different_work_cap_is_refused_before_any_word_is_skipped() {
    let dir = TempDir::new("pg-stats-work-cap-mismatch");
    let cache_path = dir.path().join("cache.sqlite3");

    let mut first = StatsCache::open(&cache_path, "hash-a").unwrap();
    let mut run_a = sample_run();
    run_a.work_cap = Some(finite(100));
    first.cache.flush(&run_a, &[sample_word("apu")]).unwrap();
    drop(first);

    let mut second = StatsCache::open(&cache_path, "hash-a").unwrap().cache;
    let err = second
        .refuse_if_work_cap_differs(finite(200))
        .expect_err("a cache holding a run at work cap 100 must refuse a work cap 200 report");
    assert!(matches!(err, StatsError::WorkCapMismatch { .. }), "{err}");
    assert!(
        err.to_string().contains("100") && err.to_string().contains("200"),
        "{err}"
    );

    // The same value must never be refused, or every ordinary re-run of `--stats` would break.
    second
        .refuse_if_work_cap_differs(finite(100))
        .expect("the same work cap must not be refused");

    // flush() itself must also refuse, not only the early pg-cli-side check.
    let mut run_b = sample_run();
    run_b.work_cap = Some(finite(200));
    let flush_err = second
        .flush(&run_b, &[sample_word("beta")])
        .expect_err("flush() itself must also refuse a conflicting work cap");
    assert!(
        matches!(flush_err, StatsError::WorkCapMismatch { .. }),
        "{flush_err}"
    );
}

#[test]
fn a_run_that_records_no_work_cap_never_conflicts() {
    let mut outcome = StatsCache::open_in_memory("hash-a").unwrap();
    let mut hc_run = sample_run();
    hc_run.work_cap = Some(finite(100));
    outcome.cache.flush(&hc_run, &[sample_word("apu")]).unwrap();

    // A run recording no work cap (e.g. an engine with no such concept) is never a conflict.
    let mut no_cap_run = sample_run();
    no_cap_run.work_cap = None;
    outcome
        .cache
        .flush(&no_cap_run, &[sample_word("beta")])
        .expect("a run recording no work cap must never conflict with one that does");

    outcome
        .cache
        .refuse_if_work_cap_differs(finite(100))
        .expect("a NULL-recording run must not poison the compatibility check");
}

#[test]
fn unbounded_work_cap_round_trips_through_storage() {
    let mut outcome = StatsCache::open_in_memory("hash-a").unwrap();
    let mut run = sample_run();
    run.work_cap = Some(WorkCap::Unbounded);
    outcome.cache.flush(&run, &[sample_word("apu")]).unwrap();

    outcome
        .cache
        .refuse_if_work_cap_differs(WorkCap::Unbounded)
        .expect("the same unbounded cap must round-trip and not be refused");
    let err = outcome
        .cache
        .refuse_if_work_cap_differs(finite(100))
        .expect_err("unbounded must still be distinguishable from a finite cap");
    assert!(err.to_string().contains("unbounded"), "{err}");
}

#[test]
fn replacing_word_replaces_all_facts_and_failure_rolls_back() {
    let mut opened = StatsCache::open_in_memory("hash-a").unwrap();
    let mut word = sample_word("apu");
    let mut second = word.facts[0].clone();
    second.object_key = "rule-b".into();
    second.object_label = "Rule B".into();
    word.facts.push(second);
    opened.cache.flush(&sample_run(), &[word.clone()]).unwrap();
    let count = |cache: &StatsCache| {
        cache
            .connection()
            .query_row("SELECT COUNT(*) FROM fact", [], |row| row.get::<_, i64>(0))
            .unwrap()
    };
    assert_eq!(count(&opened.cache), 2);
    word.facts.truncate(1);
    opened.cache.flush(&sample_run(), &[word.clone()]).unwrap();
    assert_eq!(
        count(&opened.cache),
        1,
        "superseded facts must not survive the replacement observation"
    );
    word.facts[0].attempts = u64::MAX;
    assert!(opened.cache.flush(&sample_run(), &[word.clone()]).is_err());
    assert_eq!(
        count(&opened.cache),
        1,
        "failed replacement must restore the prior complete observation"
    );
    word.facts.clear();
    opened.cache.flush(&sample_run(), &[word]).unwrap();
    assert_eq!(
        count(&opened.cache),
        0,
        "an observation with no facts must remove all previous facts"
    );
}
