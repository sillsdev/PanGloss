//! Interning of strata, allomorphs and morphemes across calls, reopen and connections.

use super::*;

#[test]
fn interning_is_stable_across_calls_and_reopen() {
    let path = TempDir::new("pg-stats-intern");
    let cache_path = path.path().join("cache.sqlite3");

    let first = StatsCache::open(&cache_path, "hash-a").unwrap();
    let id_a = first
        .cache
        .intern_object(
            "rule-a",
            ObjectKind::MorphRule,
            "Rule A",
            IdentityQuality::Authored,
            None,
        )
        .unwrap();
    let id_a_again = first
        .cache
        .intern_object(
            "rule-a",
            ObjectKind::MorphRule,
            "Rule A",
            IdentityQuality::Authored,
            None,
        )
        .unwrap();
    assert_eq!(id_a, id_a_again);
    drop(first);

    let second = StatsCache::open(&cache_path, "hash-a").unwrap();
    let id_a_reopened = second
        .cache
        .intern_object(
            "rule-a",
            ObjectKind::MorphRule,
            "Rule A",
            IdentityQuality::Authored,
            None,
        )
        .unwrap();
    assert_eq!(id_a, id_a_reopened);

    let stratum_a = second
        .cache
        .intern_stratum(&StructuralLocator::new("0:Root", "Root"))
        .unwrap();
    let stratum_a_again = second
        .cache
        .intern_stratum(&StructuralLocator::new("0:Root", "Root"))
        .unwrap();
    assert_eq!(stratum_a, stratum_a_again);
}

#[test]
fn stratum_interning_converges_across_separate_connections_to_same_file() {
    let path = TempDir::new("pg-stats-stratum-cross-conn");
    let cache_path = path.path().join("cache.sqlite3");
    let locator = StructuralLocator::new("0:Root", "Root");

    let handle_a = StatsCache::open(&cache_path, "hash-a").unwrap().cache;
    let handle_b = StatsCache::open(&cache_path, "hash-a").unwrap().cache;

    let id_from_a = handle_a.intern_stratum(&locator).unwrap();
    let id_from_b = handle_b.intern_stratum(&locator).unwrap();
    assert_eq!(id_from_a, id_from_b);
}

#[test]
fn allomorph_interning_converges_across_separate_connections_to_same_file() {
    let path = TempDir::new("pg-stats-allomorph-cross-conn");
    let cache_path = path.path().join("cache.sqlite3");
    let locator = StructuralLocator::new("allo-a", "Allo A");

    let handle_a = StatsCache::open(&cache_path, "hash-a").unwrap().cache;
    let handle_b = StatsCache::open(&cache_path, "hash-a").unwrap().cache;

    let id_from_a = handle_a.intern_allomorph(&locator).unwrap();
    let id_from_b = handle_b.intern_allomorph(&locator).unwrap();
    assert_eq!(id_from_a, id_from_b);
}
