use super::*;
use crate::verdict::Status;

fn verdict(status: Status, analyses: usize, revision: &Revision) -> Arc<WordVerdict> {
    let mut verdict = not_word(7, 42, revision.clone());
    verdict.status = status;
    verdict.analyses = (0..analyses)
        .map(|index| (format!("m{index}"), "g".repeat(2000)))
        .collect();
    Arc::new(verdict)
}

fn not_word_verdict(revision: &Revision) -> Arc<WordVerdict> {
    verdict(Status::Misspelled, 0, revision)
}

#[test]
fn a_not_word_comes_back_equal_and_costs_little() {
    let revision = Revision::initial();
    let original = not_word_verdict(&revision);
    let mut cache = VerdictCache::default();
    cache.insert("xyz", Arc::clone(&original));
    assert_eq!(cache.get(&revision, "xyz").as_deref(), Some(&*original));
    assert_eq!(cache.get(&revision, "xyz").unwrap().work_steps, 42);
    assert!(cache.bytes() < 160, "a not-word costs {}", cache.bytes());
}

#[test]
fn a_stopped_or_accepted_verdict_is_kept_whole() {
    let revision = Revision::initial();
    let mut stopped = (*verdict(Status::Incomplete, 0, &revision)).clone();
    stopped.capped = true;
    let stopped = Arc::new(stopped);
    let accepted = verdict(Status::Accepted, 2, &revision);
    let mut cache = VerdictCache::default();
    cache.insert("a", Arc::clone(&stopped));
    cache.insert("b", Arc::clone(&accepted));
    assert_eq!(cache.get(&revision, "a").as_deref(), Some(&*stopped));
    assert_eq!(cache.get(&revision, "b").as_deref(), Some(&*accepted));
}

#[test]
fn a_hundred_thousand_not_words_all_stay() {
    let revision = Revision::initial();
    let mut cache = VerdictCache::default();
    for index in 0..100_000 {
        cache.insert(&format!("word{index}"), not_word_verdict(&revision));
    }
    assert_eq!(cache.len(), 100_000);
    assert!(cache.get(&revision, "word0").is_some());
    assert!(cache.bytes() <= MAX_BYTES);
}

#[test]
fn the_entry_cap_holds() {
    let revision = Revision::initial();
    let mut cache = VerdictCache::default();
    for index in 0..MAX_ENTRIES + 500 {
        cache.insert(&format!("w{index}"), not_word_verdict(&revision));
    }
    assert_eq!(cache.len(), MAX_ENTRIES);
    assert!(cache.get(&revision, "w0").is_none(), "the oldest went");
    assert!(cache
        .get(&revision, &format!("w{}", MAX_ENTRIES + 499))
        .is_some());
}

#[test]
fn the_byte_cap_holds_when_verdicts_are_big() {
    let revision = Revision::initial();
    let mut cache = VerdictCache::default();
    for index in 0..20_000 {
        cache.insert(
            &format!("w{index}"),
            verdict(Status::Accepted, 3, &revision),
        );
        assert!(cache.bytes() <= MAX_BYTES);
    }
    assert!(cache.len() < MAX_ENTRIES, "bytes, not entries, bound it");
    assert!(cache.get(&revision, "w19999").is_some());
}

#[test]
fn a_word_hit_since_it_was_passed_over_outlives_its_neighbours() {
    let revision = Revision::initial();
    let mut cache = VerdictCache::default();
    cache.insert("kept", not_word_verdict(&revision));
    for index in 0..MAX_ENTRIES - 1 {
        cache.insert(&format!("w{index}"), not_word_verdict(&revision));
    }
    assert!(cache.get(&revision, "kept").is_some());
    for index in 0..1000 {
        cache.insert(&format!("late{index}"), not_word_verdict(&revision));
    }
    assert!(cache.get(&revision, "kept").is_some(), "recency saved it");
    assert!(
        cache.get(&revision, "w0").is_none(),
        "an untouched word went"
    );
    assert_eq!(cache.len(), MAX_ENTRIES);
}

#[test]
fn a_new_revision_drops_every_old_verdict() {
    let old = Revision::initial();
    let mut cache = VerdictCache::default();
    cache.insert("a", not_word_verdict(&old));
    let new: Revision = serde_json::from_str("\"rev_1\"").expect("a revision");
    cache.insert("b", not_word_verdict(&new));
    assert_eq!(cache.len(), 1);
    assert!(cache.get(&old, "a").is_none());
    assert!(cache.get(&new, "b").is_some());
}

#[test]
fn inserting_a_key_again_changes_nothing() {
    let revision = Revision::initial();
    let mut cache = VerdictCache::default();
    cache.insert("a", not_word_verdict(&revision));
    let bytes = cache.bytes();
    cache.insert("a", verdict(Status::Accepted, 2, &revision));
    assert_eq!(cache.len(), 1);
    assert_eq!(cache.bytes(), bytes);
    assert_eq!(
        cache.get(&revision, "a").unwrap().status,
        Status::Misspelled
    );
}

#[test]
fn eviction_ends_and_removes_one_when_every_word_was_hit() {
    let revision = Revision::initial();
    let mut cache = VerdictCache::default();
    for index in 0..MAX_ENTRIES {
        cache.insert(&format!("w{index}"), not_word_verdict(&revision));
    }
    for index in 0..MAX_ENTRIES {
        assert!(cache.get(&revision, &format!("w{index}")).is_some());
    }
    cache.insert("new", not_word_verdict(&revision));
    assert_eq!(cache.len(), MAX_ENTRIES);
    assert!(cache.get(&revision, "new").is_some());
}

#[test]
fn an_entry_larger_than_the_whole_byte_cap_is_refused() {
    let revision = Revision::initial();
    let mut huge = (*verdict(Status::Accepted, 1, &revision)).clone();
    huge.analyses = vec![("m".repeat(MAX_BYTES + 1), String::new())];
    let mut cache = VerdictCache::default();
    cache.insert("kept", not_word_verdict(&revision));
    cache.insert("huge", Arc::new(huge));
    assert_eq!(cache.len(), 1, "the oversize entry was not stored");
    assert!(cache.get(&revision, "huge").is_none());
    assert!(
        cache.get(&revision, "kept").is_some(),
        "and nothing was evicted for it"
    );
}

#[test]
fn under_the_byte_cap_a_word_that_was_hit_outlives_unhit_ones() {
    let revision = Revision::initial();
    let mut cache = VerdictCache::default();
    cache.insert("hit", verdict(Status::Accepted, 3, &revision));
    for index in 0..20_000 {
        cache.insert(
            &format!("w{index}"),
            verdict(Status::Accepted, 3, &revision),
        );
        if index % 100 == 0 {
            assert!(cache.get(&revision, "hit").is_some());
        }
    }
    assert!(cache.get(&revision, "hit").is_some());
    assert!(cache.get(&revision, "w0").is_none());
}

#[test]
fn revision_change_on_one_slot_keeps_other_slot_entries() {
    let r0 = Revision::initial();
    let r1: Revision = serde_json::from_str("\"rev_1\"").expect("a revision");
    let mut cache = VerdictCache::default();
    cache.insert_for(0, "shared", verdict(Status::Accepted, 1, &r0));
    cache.insert_for(1, "shared", verdict(Status::Accepted, 1, &r0));
    assert_eq!(cache.len(), 2);

    // Updating slot 0's revision clears slot 0 only.
    cache.insert_for(0, "shared", verdict(Status::Accepted, 1, &r1));
    assert!(cache.get_for(0, &r0, "shared").is_none());
    assert!(cache.get_for(0, &r1, "shared").is_some());
    assert!(cache.get_for(1, &r0, "shared").is_some());
    assert_eq!(cache.len(), 2);
}

#[test]
fn profile_limits_and_stats_track_hits_misses_evictions_and_invalidations() {
    let r0 = Revision::initial();
    let r1: Revision = serde_json::from_str("\"rev_1\"").expect("a revision");
    let low = ResourceProfile::LowMemory.verdict_cache_limits();
    let mut cache = VerdictCache::with_limits(low);
    assert_eq!(cache.limits(), low);
    cache.set_limits(CacheLimits::new(2, 1024));
    assert_eq!(cache.limits(), CacheLimits::new(2, 1024));

    cache.insert_for(0, "a", not_word_verdict(&r0));
    cache.insert_for(0, "b", not_word_verdict(&r0));
    assert!(cache.get_for(0, &r0, "a").is_some());
    assert!(cache.get_for(0, &r0, "missing").is_none());
    cache.insert_for(0, "c", not_word_verdict(&r0));
    assert_eq!(cache.len(), 2);
    assert!(cache.get_for(0, &r0, "b").is_none());
    assert!(cache.get_for(0, &r0, "a").is_some());

    // Bumping the revision invalidates all entries in that slot.
    cache.insert_for(0, "d", not_word_verdict(&r1));
    assert_eq!(cache.len(), 1);
    assert!(cache.get_for(0, &r0, "a").is_none());

    let stats = cache.stats();
    assert_eq!(stats.insertions, 4);
    assert_eq!(stats.evictions, 1);
    assert_eq!(stats.hits, 2);
    assert_eq!(stats.misses, 3);
    assert_eq!(stats.invalidations, 2);
}
