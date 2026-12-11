//! Per-run word counts and the byte-cap eviction of oldest runs.

use super::*;

fn run_counts(cache: &StatsCache, run_id: i64) -> (i64, i64) {
    cache
        .connection()
        .query_row(
            "SELECT word_count, total_elapsed_ns FROM run WHERE run_id = ?1",
            [run_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap()
}

#[test]
fn a_repeated_form_in_one_run_counts_once() {
    let cache = StatsCache::open_in_memory("hash-a").unwrap().cache;
    let mut writer = cache.into_run(&sample_run()).unwrap();
    let mut first = sample_word("apu");
    first.elapsed_ns = 1_000;
    let mut again = sample_word("apu");
    again.elapsed_ns = 4_000;
    writer.write_word(&first).unwrap();
    writer.write_word(&again).unwrap();
    writer.write_word(&sample_word("beta")).unwrap();
    let (cache, run_id) = writer.finish().unwrap();
    assert_eq!(run_counts(&cache, run_id), (2, 5_000));
}

#[test]
fn a_repeated_form_in_a_flushed_slice_counts_once() {
    let mut cache = StatsCache::open_in_memory("hash-a").unwrap().cache;
    let mut again = sample_word("apu");
    again.elapsed_ns = 4_000;
    let run_id = cache
        .flush(&sample_run(), &[sample_word("apu"), again])
        .unwrap();
    assert_eq!(run_counts(&cache, run_id), (1, 4_000));
}

#[test]
fn a_later_run_taking_over_words_reduces_the_earlier_runs_counts() {
    let mut cache = StatsCache::open_in_memory("hash-a").unwrap().cache;
    let first = cache
        .flush(&sample_run(), &[sample_word("apu"), sample_word("beta")])
        .unwrap();
    assert_eq!(run_counts(&cache, first), (2, 2_000));
    let second = cache.flush(&sample_run(), &[sample_word("apu")]).unwrap();
    assert_eq!(run_counts(&cache, first), (1, 1_000));
    assert_eq!(run_counts(&cache, second), (1, 1_000));
}

fn bulky_word(form: &str) -> WordRecord {
    sample_word(&format!("{form}-{}", "x".repeat(8 * 1024)))
}

fn count_rows(cache: &StatsCache, table: &str) -> i64 {
    cache
        .connection()
        .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
            row.get(0)
        })
        .unwrap()
}

#[test]
fn the_cap_evicts_oldest_runs_first_and_returns_the_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("cache.sqlite");
    let mut cache = StatsCache::open(&path, "hash-a").unwrap().cache;
    for run in 0..6 {
        let words: Vec<_> = (0..10)
            .map(|n| bulky_word(&format!("run{run}-word{n}")))
            .collect();
        cache.flush(&sample_run(), &words).unwrap();
    }
    let full = cache.enforce_cap(u64::MAX).unwrap();
    let peak = {
        cache
            .connection()
            .execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")
            .unwrap();
        std::fs::metadata(&path).unwrap().len()
    };
    assert!(!full.is_notable());
    assert_eq!(count_rows(&cache, "word"), 60);

    let cap = full.bytes_before * 2 / 3;
    let eviction = cache.enforce_cap(cap).unwrap();
    assert!(
        eviction.evicted_runs >= 1 && eviction.evicted_runs < 6,
        "{eviction}"
    );
    assert_eq!(eviction.evicted_words, eviction.evicted_runs * 10);
    assert!(eviction.bytes_after <= cap, "{eviction}");
    assert!(!eviction.newest_run_exceeds_cap);

    let forms: Vec<String> = cache
        .connection()
        .prepare("SELECT form FROM word ORDER BY word_id")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(forms.len() as u64, 60 - eviction.evicted_words);
    assert!(forms.iter().any(|form| form.starts_with("run5-word9-")));
    assert!(!forms.iter().any(|form| form.starts_with("run0-word0-")));
    assert_eq!(count_rows(&cache, "fact"), forms.len() as i64);
    assert_eq!(count_rows(&cache, "run") as u64, 6 - eviction.evicted_runs);
    // The file itself shrank to the live size, not just the page count in use.
    cache.checkpoint_and_close().unwrap();
    let after = std::fs::metadata(&path).unwrap().len();
    assert!(
        after < peak && after <= cap,
        "file {after} did not shrink from {peak} under cap {cap}"
    );
}

#[test]
fn a_cap_the_newest_run_alone_exceeds_keeps_it_and_says_so() {
    let mut cache = StatsCache::open_in_memory("hash-a").unwrap().cache;
    cache
        .flush(&sample_run(), &[bulky_word("old-a"), bulky_word("old-b")])
        .unwrap();
    cache
        .flush(&sample_run(), &[bulky_word("new-a"), bulky_word("new-b")])
        .unwrap();
    let eviction = cache.enforce_cap(1).unwrap();
    assert_eq!(eviction.evicted_runs, 1);
    assert!(eviction.newest_run_exceeds_cap);
    assert!(eviction.to_string().contains("cap is not met"));
    assert_eq!(count_rows(&cache, "word"), 2);
    assert_eq!(count_rows(&cache, "run"), 1);
}
