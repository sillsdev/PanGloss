//! Opening, writing back and wiping on identity change.

use super::*;

#[test]
fn create_write_and_read_back_exactly() {
    let mut outcome = StatsCache::open_in_memory("hash-a").unwrap();
    assert!(!outcome.wiped);
    let run = sample_run();
    let words = vec![sample_word("apu")];
    outcome.cache.flush(&run, &words).unwrap();

    let per_word = crate::report::per_word_report(outcome.cache.connection()).unwrap();
    assert_eq!(per_word.len(), 1);
    assert_eq!(per_word[0].form, "apu");
    assert_eq!(per_word[0].work, 37);
    assert_eq!(per_word[0].passes, 1);
    assert!(!per_word[0].capped);
    assert!(!per_word[0].timed_out);

    let per_object = crate::report::per_object_report(
        outcome.cache.connection(),
        &crate::report::PerObjectFilter::default(),
    )
    .unwrap();
    assert_eq!(per_object.len(), 1);
    assert_eq!(per_object[0].label, "Rule A");
    assert_eq!(per_object[0].attempts, 5);
    assert_eq!(per_object[0].work, 20);
    assert_eq!(per_object[0].outputs, 2);
    assert_eq!(per_object[0].not_applied, 1);
    assert_eq!(per_object[0].no_root, 0);
    assert_eq!(per_object[0].uses, 1);
}

#[test]
fn duplicate_fact_keys_replace_all_counters() {
    let mut outcome = StatsCache::open_in_memory("hash-a").unwrap();
    let mut word = sample_word("apu");
    word.facts[0].work_steps = 11;
    let mut replacement = word.facts[0].clone();
    replacement.attempts = 7;
    replacement.work_steps = 19;
    word.facts.push(replacement);
    outcome.cache.flush(&sample_run(), &[word]).unwrap();

    let counters: (i64, i64, i64) = outcome
        .cache
        .connection()
        .query_row(
            "SELECT COUNT(*), MAX(attempts), MAX(work_steps) FROM fact",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(counters, (1, 7, 19));
}

#[test]
fn wipes_on_grammar_hash_change_and_reports_it() {
    let path = TempDir::new("pg-stats-wipe");
    let cache_path = path.path().join("cache.sqlite3");

    let mut first = StatsCache::open(&cache_path, "hash-a").unwrap();
    assert!(!first.wiped);
    first
        .cache
        .flush(&sample_run(), &[sample_word("apu")])
        .unwrap();

    let second = StatsCache::open(&cache_path, "hash-b").unwrap();
    assert!(
        second.wiped,
        "opening with a different grammar hash must wipe"
    );

    let per_word = crate::report::per_word_report(second.cache.connection()).unwrap();
    assert!(per_word.is_empty(), "old rows must be gone after a wipe");
}

/// A version-8 cache has no `word.work`; opening it recreates the schema rather than migrating.
#[test]
fn wipes_a_version_eight_cache_whose_word_table_lacks_work() {
    let path = TempDir::new("pg-stats-v8");
    let cache_path = path.path().join("cache.sqlite3");
    let mut first = StatsCache::open(&cache_path, "hash-a").unwrap();
    first
        .cache
        .flush(&sample_run(), &[sample_word("apu")])
        .unwrap();
    drop(first);
    let legacy = Connection::open(&cache_path).unwrap();
    legacy
        .execute_batch(
            "ALTER TABLE word DROP COLUMN work;
             UPDATE cache_identity SET schema_version = 8 WHERE cache_id = 1;
             UPDATE run SET schema_version = 8;",
        )
        .unwrap();
    drop(legacy);

    let mut outcome = StatsCache::open(&cache_path, "hash-a").unwrap();
    assert!(outcome.wiped, "a version-8 cache must be recreated");
    outcome
        .cache
        .flush(&sample_run(), &[sample_word("apu")])
        .unwrap();
    let per_word = crate::report::per_word_report(outcome.cache.connection()).unwrap();
    assert_eq!(per_word.len(), 1);
    assert_eq!(per_word[0].work, 37);
}

#[test]
fn wipes_a_version_seven_cache_whose_stats_keys_predate_compiled_output() {
    let path = TempDir::new("pg-stats-v7");
    let cache_path = path.path().join("cache.sqlite3");
    let first = StatsCache::open(&cache_path, "hash-a").unwrap();
    drop(first);
    let legacy = Connection::open(&cache_path).unwrap();
    legacy
        .execute(
            "UPDATE cache_identity SET schema_version = 7 WHERE cache_id = 1",
            [],
        )
        .unwrap();
    drop(legacy);

    let outcome = StatsCache::open(&cache_path, "hash-a").unwrap();
    assert!(
        outcome.wiped,
        "a version-7 cache must be recreated, not reused under version-8 keys"
    );
    let version: i64 = outcome
        .cache
        .connection()
        .query_row(
            "SELECT schema_version FROM cache_identity WHERE cache_id = 1",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(version, crate::schema::SCHEMA_VERSION);
}

/// Schema 10 is the last that stored `run.step_cap` and `word.attempts`; the literal versions are pinned so a bump is a decision.
#[test]
fn a_cache_written_by_schema_ten_is_wiped_not_read() {
    assert_eq!(crate::schema::SCHEMA_VERSION, 13);
    let path = TempDir::new("pg-stats-schema-ten");
    let cache_path = path.path().join("cache.sqlite3");
    let old = Connection::open(&cache_path).unwrap();
    old.execute_batch(
        "CREATE TABLE cache_identity (cache_id INTEGER PRIMARY KEY CHECK (cache_id = 1), schema_version INTEGER NOT NULL, grammar_hash TEXT NOT NULL, engine TEXT);
         CREATE TABLE run (run_id INTEGER PRIMARY KEY, schema_version INTEGER NOT NULL, counter_semantics INTEGER NOT NULL, build_info TEXT NOT NULL, fwdata_path TEXT NOT NULL, grammar_hash TEXT NOT NULL, engine TEXT NOT NULL, options_hash TEXT NOT NULL, options_json TEXT NOT NULL, created_utc TEXT NOT NULL, word_count INTEGER NOT NULL, total_elapsed_ns INTEGER NOT NULL, step_cap INTEGER);
         CREATE TABLE word (word_id INTEGER PRIMARY KEY, run_id INTEGER NOT NULL, form TEXT NOT NULL, elapsed_ns INTEGER NOT NULL, attempts INTEGER NOT NULL, work INTEGER NOT NULL, passes INTEGER NOT NULL, capped INTEGER NOT NULL, timed_out INTEGER NOT NULL, invalid_shape INTEGER NOT NULL);
         INSERT INTO cache_identity VALUES (1, 10, 'hash-a', 'hc');
         INSERT INTO run VALUES (1, 10, 8, 'old', 'f.xml', 'hash-a', 'hc', 'o', '{}', 'unix:0', 1, 1, 200000);
         INSERT INTO word VALUES (1, 1, 'apu', 1, 9, 37, 1, 0, 0, 0);",
    )
    .unwrap();
    drop(old);

    let outcome = StatsCache::open(&cache_path, "hash-a").unwrap();
    assert!(outcome.wiped, "a schema-10 cache must be recreated");
    let words: i64 = outcome
        .cache
        .connection()
        .query_row("SELECT COUNT(*) FROM word", [], |row| row.get(0))
        .unwrap();
    assert_eq!(words, 0);
    let attempts_column = outcome
        .cache
        .connection()
        .prepare("SELECT attempts FROM word")
        .is_ok();
    assert!(
        !attempts_column,
        "the new word table has no attempts column"
    );
}
#[test]
fn wipes_an_empty_legacy_cache_before_claiming_current_identity() {
    let path = TempDir::new("pg-stats-empty-legacy");
    let cache_path = path.path().join("cache.sqlite3");
    let legacy = Connection::open(&cache_path).unwrap();
    legacy
        .execute_batch("CREATE TABLE run (run_id INTEGER PRIMARY KEY);")
        .unwrap();
    drop(legacy);

    let outcome = StatsCache::open(&cache_path, "hash-a").unwrap();
    assert!(
        outcome.wiped,
        "an unversioned legacy schema must be replaced"
    );
    let grammar_hash: String = outcome
        .cache
        .connection()
        .query_row(
            "SELECT grammar_hash FROM cache_identity WHERE cache_id = 1",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(grammar_hash, "hash-a");
}

#[test]
fn no_wipe_on_same_hash_and_accumulates_new_words_only() {
    let path = TempDir::new("pg-stats-accumulate");
    let cache_path = path.path().join("cache.sqlite3");

    let mut first = StatsCache::open(&cache_path, "hash-a").unwrap();
    first
        .cache
        .flush(&sample_run(), &[sample_word("apu")])
        .unwrap();
    drop(first);

    let mut second = StatsCache::open(&cache_path, "hash-a").unwrap();
    assert!(!second.wiped, "same grammar hash must not wipe");

    let already = second.cache.existing_words(&["apu", "beta"]).unwrap();
    assert!(already.contains("apu"));
    assert!(!already.contains("beta"));

    second
        .cache
        .flush(&sample_run(), &[sample_word("beta")])
        .unwrap();

    let per_word = crate::report::per_word_report(second.cache.connection()).unwrap();
    assert_eq!(
        per_word.len(),
        2,
        "both words must be present after accumulation"
    );
    let forms: HashSet<_> = per_word.iter().map(|r| r.form.clone()).collect();
    assert!(forms.contains("apu"));
    assert!(forms.contains("beta"));
}

#[test]
fn mixed_options_hash_is_detected() {
    let mut outcome = StatsCache::open_in_memory("hash-a").unwrap();
    let mut run_a = sample_run();
    run_a.options_hash = "opts-a".to_string();
    outcome.cache.flush(&run_a, &[sample_word("apu")]).unwrap();

    let clean = crate::report::mixed_settings(outcome.cache.connection()).unwrap();
    assert!(!clean.is_mixed());

    let mut run_b = sample_run();
    run_b.options_hash = "opts-b".to_string();
    outcome.cache.flush(&run_b, &[sample_word("beta")]).unwrap();

    let mixed = crate::report::mixed_settings(outcome.cache.connection()).unwrap();
    assert!(mixed.is_mixed());
}
