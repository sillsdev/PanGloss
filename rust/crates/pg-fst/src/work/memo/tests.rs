use super::*;

#[test]
fn two_generation_rollover_keeps_prev_until_next_rollover_and_drops_releases_bytes() {
    let budget = WorkBudget::new(usize::MAX).with_memo_cap(Some(2048 * MEMO_POOL_TABLE_COUNT));
    let mut cache: OptionalGenCache<u32, u32> =
        OptionalGenCache::with_budget(MemoTable::RootAnswers, Some(budget.clone()));
    assert_eq!(cache.cap(), 2048);
    assert_eq!(cache.gen_cap(), 1024);
    assert!(!budget.memo_capped());

    let mut first_rollover_at = None;
    let mut second_rollover_at = None;
    for k in 0u32..500 {
        let before = cache.rollovers();
        assert!(cache.insert(k, k * 10, 128), "insert {k} must fit");
        assert!(
            cache.bytes() <= 2048,
            "bytes {} exceeded cap",
            cache.bytes()
        );
        assert_eq!(budget.optional_bytes(), cache.bytes());
        if cache.rollovers() == before + 1 {
            if first_rollover_at.is_none() {
                first_rollover_at = Some(k);
                assert!(budget.memo_capped());
                assert!(budget.memo_overflow().has(MemoTable::RootAnswers));
                assert!(cache.get(&0).is_some(), "gen 0 stays visible in prev");
            } else if second_rollover_at.is_none() {
                second_rollover_at = Some(k);
                assert!(cache.get(&0).is_none(), "gen 0 evicted on second rollover");
                break;
            }
        }
    }
    let first = first_rollover_at.expect("first rollover happened");
    let second = second_rollover_at.expect("second rollover happened");
    assert!(second > first);
    assert_eq!(cache.get(&second), Some(&(second * 10)));
    assert!(budget.optional_peak() > 0 && budget.optional_peak() <= 2048);

    drop(cache);
    assert_eq!(budget.optional_bytes(), 0);
}

#[test]
fn refused_optional_charge_sets_memo_capped_and_drops_prev_once() {
    // Allow slightly more than one generation so the cache must drop prev when headroom runs out.
    let budget = WorkBudget::new(usize::MAX)
        .with_word_cap(Some(1400))
        .with_memo_cap(Some(2048 * MEMO_POOL_TABLE_COUNT));
    let mut cache: OptionalGenCache<u32, u32> =
        OptionalGenCache::with_budget(MemoTable::RootSearchCache, Some(budget.clone()));
    assert!(cache.insert(1, 10, 300));
    assert!(cache.insert(2, 20, 300));
    // Third insert overflows gen_cap (1024), rolling {1, 2} into prev.
    assert!(cache.insert(3, 30, 300));
    assert!(cache.prev_len() == 2 && cache.current_len() == 1);
    // Fourth insert fits in gen_cap (current <= 1024) but exceeds word_cap (1400), dropping prev.
    assert!(cache.insert(4, 40, 300));
    assert_eq!(cache.prev_len(), 0);
    assert_eq!(cache.get(&1), None);
    assert_eq!(cache.get(&4), Some(&40));
    assert!(budget.memo_overflow().has(MemoTable::RootSearchCache));
    assert!(!budget.word_capped());

    // An insert larger than the entire word_cap is refused without latching word_capped.
    let tiny = WorkBudget::new(usize::MAX)
        .with_word_cap(Some(16))
        .with_memo_cap(Some(2048 * MEMO_POOL_TABLE_COUNT));
    let mut blocked: OptionalGenCache<u32, u32> =
        OptionalGenCache::with_budget(MemoTable::SplitMemo, Some(tiny.clone()));
    assert!(!blocked.insert(1, 1, 64));
    assert!(tiny.memo_capped());
    assert!(tiny.memo_overflow().has(MemoTable::SplitMemo));
    assert!(!tiny.word_capped());
    assert_eq!(tiny.optional_bytes(), 0);

    drop(cache);
    assert_eq!(budget.optional_bytes(), 0);
}

#[test]
fn oversized_entry_and_zero_cap_do_not_evict_or_panic() {
    let budget = WorkBudget::new(usize::MAX).with_memo_cap(Some(1024 * MEMO_POOL_TABLE_COUNT));
    let mut cache: OptionalGenCache<u32, u32> =
        OptionalGenCache::with_budget(MemoTable::RootAnswers, Some(budget.clone()));
    assert!(cache.insert(7, 70, 64));
    assert!(!cache.insert(8, 80, 1024));
    assert_eq!(cache.get(&7), Some(&70));
    assert_eq!(cache.get(&8), None);
    assert!(budget.memo_capped());
    assert!(budget.memo_overflow().has(MemoTable::RootAnswers));
    drop(cache);
    assert_eq!(budget.optional_bytes(), 0);

    let zero_budget = WorkBudget::new(usize::MAX).with_memo_cap(Some(0));
    let mut zero_cache: OptionalGenCache<u32, u32> =
        OptionalGenCache::with_budget(MemoTable::AffixedMemo, Some(zero_budget.clone()));
    assert!(!zero_cache.insert(1, 1, 0));
    assert!(zero_budget.memo_capped());
    assert!(zero_budget.memo_overflow().has(MemoTable::AffixedMemo));
    assert_eq!(zero_budget.optional_bytes(), 0);
}

#[test]
fn table_byte_accounting_matches_hashbrown_growth() {
    let budget = WorkBudget::new(usize::MAX).with_memo_cap(Some((1 << 20) * MEMO_POOL_TABLE_COUNT));
    let mut cache: OptionalGenCache<u64, u64> =
        OptionalGenCache::with_budget(MemoTable::RootSearchCache, Some(budget.clone()));
    let slot = std::mem::size_of::<(u64, GenEntry<u64>)>();
    for i in 0u64..2000 {
        assert!(cache.insert(i, i ^ 0x55, 8));
        assert_eq!(
            cache.current_table_bytes,
            table_bytes(buckets_of(cache.current.capacity()), slot)
        );
        assert_eq!(budget.optional_bytes(), cache.bytes());
    }
    assert_eq!(cache.rollovers(), 0);
    assert!(!budget.memo_capped());
    drop(cache);
    assert_eq!(budget.optional_bytes(), 0);
}

#[test]
fn rollover_is_deterministic_across_runs() {
    let run = || {
        let budget = WorkBudget::new(usize::MAX).with_memo_cap(Some(1024 * MEMO_POOL_TABLE_COUNT));
        let mut cache: OptionalGenCache<u32, u32> =
            OptionalGenCache::with_budget(MemoTable::RootAnswers, Some(budget.clone()));
        for i in 0u32..80 {
            cache.insert(i, i * 3, 64);
        }
        let present: Vec<u32> = (0u32..80).filter(|k| cache.contains_key(k)).collect();
        (
            present,
            cache.rollovers(),
            cache.bytes(),
            budget.memo_overflow(),
        )
    };
    assert_eq!(run(), run());
}

#[test]
fn overwriting_in_current_adjusts_accounted_bytes() {
    let budget = WorkBudget::new(usize::MAX).with_memo_cap(Some(4096 * MEMO_POOL_TABLE_COUNT));
    let mut cache: OptionalGenCache<u32, u32> =
        OptionalGenCache::with_budget(MemoTable::RootAnswers, Some(budget.clone()));
    assert!(cache.insert(1, 10, 200));
    let after_first = budget.optional_bytes();
    assert!(cache.insert(1, 20, 50));
    assert_eq!(budget.optional_bytes(), after_first - 150);
    assert_eq!(cache.get(&1), Some(&20));
    assert!(cache.insert(1, 30, 300));
    assert_eq!(budget.optional_bytes(), after_first + 100);
    assert_eq!(cache.get(&1), Some(&30));
    drop(cache);
    assert_eq!(budget.optional_bytes(), 0);
}

#[test]
fn doomed_insert_does_not_evict_existing_generations() {
    let budget = WorkBudget::new(usize::MAX)
        .with_word_cap(Some(800))
        .with_memo_cap(Some(1024 * MEMO_POOL_TABLE_COUNT));
    assert!(budget.charge_word(500));
    let mut cache: OptionalGenCache<u32, u32> =
        OptionalGenCache::with_budget(MemoTable::RootAnswers, Some(budget.clone()));
    // First insert fits under the remaining 300 bytes of headroom.
    assert!(cache.insert(1, 10, 40));
    let initial_bytes = cache.bytes();
    assert!(initial_bytes > 0 && initial_bytes <= 300);
    // An insert that exceeds remaining headroom even with prev empty must leave current intact.
    assert!(!cache.insert(2, 20, 350));
    assert_eq!(cache.current_len(), 1);
    assert_eq!(cache.get(&1), Some(&10));
    assert_eq!(cache.rollovers(), 0);
    assert!(budget.memo_capped());
    assert!(budget.memo_overflow().has(MemoTable::RootAnswers));
    assert_eq!(budget.optional_bytes(), initial_bytes);

    // When both current and prev exist and headroom cannot fit the new entry even after dropping prev, neither generation is evicted.
    let both = WorkBudget::new(usize::MAX)
        .with_word_cap(Some(2000))
        .with_memo_cap(Some(2048 * MEMO_POOL_TABLE_COUNT));
    assert!(both.charge_word(200));
    let mut cache2: OptionalGenCache<u32, u32> =
        OptionalGenCache::with_budget(MemoTable::RootSearchCache, Some(both.clone()));
    assert!(cache2.insert(1, 10, 300));
    assert!(cache2.insert(2, 20, 300));
    // Third insert exceeds gen_cap (1024), rolling {1, 2} into prev and putting 3 in current.
    let prev_bytes_before = cache2.current_bytes();
    assert!(cache2.insert(3, 30, 300));
    assert_eq!(cache2.prev_bytes(), prev_bytes_before);
    assert_eq!(cache2.prev_len(), 2);
    assert_eq!(cache2.current_len(), 1);
    // Exhaust free headroom so even dropping prev cannot cover fresh_needed (table + 700 = 828 <= gen_cap).
    let held_now = both.optional_bytes();
    assert!(both.charge_word(2000 - 200 - held_now));
    let prev_before = cache2.prev_len();
    let cur_before = cache2.current_len();
    let bytes_before = cache2.bytes();
    let rollovers_before = cache2.rollovers();
    assert!(!cache2.insert(4, 40, 700));
    assert_eq!(cache2.rollovers(), rollovers_before);
    assert_eq!(cache2.prev_len(), prev_before);
    assert_eq!(cache2.current_len(), cur_before);
    assert_eq!(cache2.bytes(), bytes_before);
    assert_eq!(cache2.get(&1), Some(&10));
    assert_eq!(cache2.get(&3), Some(&30));

    // A word_capped budget also refuses without evicting.
    let capped = WorkBudget::new(usize::MAX)
        .with_word_cap(Some(1024))
        .with_memo_cap(Some(1024 * MEMO_POOL_TABLE_COUNT));
    let mut cache3: OptionalGenCache<u32, u32> =
        OptionalGenCache::with_budget(MemoTable::SplitMemo, Some(capped.clone()));
    assert!(cache3.insert(1, 10, 128));
    assert!(!capped.charge_word(2000));
    assert!(capped.word_capped());
    assert!(!cache3.insert(2, 20, 128));
    assert_eq!(cache3.get(&1), Some(&10));
    assert_eq!(cache3.rollovers(), 0);

    drop(cache);
    drop(cache2);
    drop(cache3);
    assert_eq!(budget.optional_bytes(), 0);
    assert_eq!(both.optional_bytes(), 0);
    assert_eq!(capped.optional_bytes(), 0);
}

#[test]
fn saturating_size_estimators_do_not_overflow() {
    assert_eq!(chunk(usize::MAX), usize::MAX);
    assert_eq!(chunk(usize::MAX - 1), usize::MAX);
    assert_eq!(grown_buckets(usize::MAX), usize::MAX);
    assert_eq!(buckets_of(usize::MAX), (usize::MAX / 7).saturating_mul(8));
    assert_eq!(table_bytes(usize::MAX, usize::MAX), usize::MAX);
}

#[test]
fn reconcile_shrunk_table_keeps_budget_exact_above_charged_table() {
    // Branch 1: shrunk_table < charged_table refunds both table excess and entry_bytes.
    let budget = WorkBudget::new(usize::MAX)
        .with_word_cap(Some(500))
        .with_memo_cap(Some(2048 * MEMO_POOL_TABLE_COUNT));
    assert!(budget.try_charge_memo_table(MemoTable::RootAnswers, 200 + 80));
    let mut cache: OptionalGenCache<u32, u32> =
        OptionalGenCache::with_budget(MemoTable::RootAnswers, Some(budget.clone()));
    cache.current_table_bytes = 200;
    cache.reconcile_shrunk_table(200, 80, 128);
    assert_eq!(cache.current_table_bytes, 128);
    assert_eq!(budget.optional_bytes(), cache.bytes());
    drop(cache);
    assert_eq!(budget.optional_bytes(), 0);
    assert_eq!(budget.memo_optional_bytes(), 0);
    assert_eq!(budget.memo_table_bytes(MemoTable::RootAnswers), 0);

    // Branch 2: charged_table < shrunk_table <= charged_table + entry_bytes keeps only the delta.
    let budget = WorkBudget::new(usize::MAX)
        .with_word_cap(Some(500))
        .with_memo_cap(Some(2048 * MEMO_POOL_TABLE_COUNT));
    assert!(budget.try_charge_memo_table(MemoTable::RootAnswers, 128 + 80));
    let mut cache: OptionalGenCache<u32, u32> =
        OptionalGenCache::with_budget(MemoTable::RootAnswers, Some(budget.clone()));
    cache.current_table_bytes = 128;
    cache.reconcile_shrunk_table(128, 80, 160);
    assert_eq!(cache.current_table_bytes, 160);
    assert_eq!(budget.optional_bytes(), 160);
    assert_eq!(budget.optional_bytes(), cache.bytes());
    drop(cache);
    assert_eq!(budget.optional_bytes(), 0);
    assert_eq!(budget.memo_optional_bytes(), 0);
    assert_eq!(budget.memo_table_bytes(MemoTable::RootAnswers), 0);

    // Branch 3a: shrunk_table > credit with headroom charges the extra bytes.
    let budget = WorkBudget::new(usize::MAX)
        .with_word_cap(Some(500))
        .with_memo_cap(Some(2048 * MEMO_POOL_TABLE_COUNT));
    assert!(budget.try_charge_memo_table(MemoTable::RootAnswers, 128 + 32));
    let mut cache: OptionalGenCache<u32, u32> =
        OptionalGenCache::with_budget(MemoTable::RootAnswers, Some(budget.clone()));
    cache.current_table_bytes = 128;
    cache.reconcile_shrunk_table(128, 32, 224);
    assert_eq!(cache.current_table_bytes, 224);
    assert_eq!(budget.optional_bytes(), 224);
    assert_eq!(budget.optional_bytes(), cache.bytes());
    drop(cache);
    assert_eq!(budget.optional_bytes(), 0);
    assert_eq!(budget.memo_optional_bytes(), 0);
    assert_eq!(budget.memo_table_bytes(MemoTable::RootAnswers), 0);

    // Branch 3b: shrunk_table > credit without headroom caps accounted bytes to credit so drop never panics.
    let budget = WorkBudget::new(usize::MAX)
        .with_word_cap(Some(180))
        .with_memo_cap(Some(2048 * MEMO_POOL_TABLE_COUNT));
    assert!(budget.try_charge_memo_table(MemoTable::RootAnswers, 128 + 32));
    let mut cache: OptionalGenCache<u32, u32> =
        OptionalGenCache::with_budget(MemoTable::RootAnswers, Some(budget.clone()));
    cache.current_table_bytes = 128;
    cache.reconcile_shrunk_table(128, 32, 224);
    assert_eq!(cache.current_table_bytes, 160);
    assert_eq!(budget.optional_bytes(), 160);
    assert_eq!(budget.optional_bytes(), cache.bytes());
    drop(cache);
    assert_eq!(budget.optional_bytes(), 0);
    assert_eq!(budget.memo_optional_bytes(), 0);
    assert_eq!(budget.memo_table_bytes(MemoTable::RootAnswers), 0);
}

#[test]
fn table_a_filling_its_share_never_starves_sibling_table_b() {
    let pool_cap = 8 * 1024;
    let budget = WorkBudget::new(usize::MAX).with_memo_cap(Some(pool_cap));
    let mut a: OptionalGenCache<u32, u32> =
        OptionalGenCache::with_budget(MemoTable::RootAnswers, Some(budget.clone()));
    let mut b: OptionalGenCache<u32, u32> =
        OptionalGenCache::with_budget(MemoTable::RootSearchCache, Some(budget.clone()));

    for k in 0u32..200 {
        assert!(a.insert(k, k, 128));
    }
    assert!(a.rollovers() >= 2);
    assert!(a.bytes() <= pool_cap / MEMO_POOL_TABLE_COUNT);
    assert_eq!(budget.memo_table_bytes(MemoTable::RootSearchCache), 0);

    for k in 0u32..200 {
        assert!(
            b.insert(k, k * 2, 128),
            "sibling insert {k} must not starve"
        );
    }
    assert!(b.rollovers() >= 2);
    assert_eq!(b.get(&199), Some(&398));
    assert_eq!(b.get(&0), None);
    assert_eq!(budget.memo_optional_bytes(), a.bytes() + b.bytes());
    assert!(budget.memo_optional_bytes() <= pool_cap);

    drop(b);
    drop(a);
    assert_eq!(budget.memo_optional_bytes(), 0);
    assert_eq!(budget.optional_bytes(), 0);
}

#[test]
fn two_tables_filling_half_cap_rotate_without_freezing() {
    let pool_cap = 8 * 1024;
    let budget = WorkBudget::new(usize::MAX).with_memo_cap(Some(pool_cap));
    let mut a: OptionalGenCache<u32, u32> =
        OptionalGenCache::with_budget(MemoTable::RootAnswers, Some(budget.clone()));
    let mut b: OptionalGenCache<u32, u32> =
        OptionalGenCache::with_budget(MemoTable::AffixedMemo, Some(budget.clone()));

    for k in 0u32..200 {
        assert!(a.insert(k, k, 128));
        assert!(b.insert(k, k + 1000, 128));
        let sum = a.bytes() + b.bytes();
        assert_eq!(budget.memo_optional_bytes(), sum);
        assert!(sum <= pool_cap);
    }
    assert!(a.rollovers() >= 2 && b.rollovers() >= 2);
    assert_eq!(a.get(&0), None);
    assert_eq!(b.get(&0), None);
    assert_eq!(a.get(&199), Some(&199));
    assert_eq!(b.get(&199), Some(&1199));

    drop(b);
    drop(a);
    assert_eq!(budget.memo_optional_bytes(), 0);
    assert_eq!(budget.optional_bytes(), 0);
}

#[test]
fn four_tables_filling_quarter_cap_all_roll_over_within_pool_cap() {
    let pool_cap = 8 * 1024;
    let budget = WorkBudget::new(usize::MAX).with_memo_cap(Some(pool_cap));
    let mut first: OptionalGenCache<u32, u32> =
        OptionalGenCache::with_budget(MemoTable::RootAnswers, Some(budget.clone()));
    let mut second: OptionalGenCache<u32, u32> =
        OptionalGenCache::with_budget(MemoTable::RootSearchCache, Some(budget.clone()));
    let mut third: OptionalGenCache<u32, u32> =
        OptionalGenCache::with_budget(MemoTable::AffixedMemo, Some(budget.clone()));
    let mut fourth: OptionalGenCache<u32, u32> =
        OptionalGenCache::with_budget(MemoTable::SplitMemo, Some(budget.clone()));

    for k in 0u32..200 {
        assert!(first.insert(k, k, 128));
        assert!(second.insert(k, k, 128));
        assert!(third.insert(k, k, 128));
        assert!(fourth.insert(k, k, 128));
        let sum = first.bytes() + second.bytes() + third.bytes() + fourth.bytes();
        assert_eq!(budget.memo_optional_bytes(), sum);
        assert_eq!(budget.optional_bytes(), sum);
        assert!(sum <= pool_cap, "combined {sum} exceeded {pool_cap}");
    }
    assert!(first.rollovers() >= 2);
    assert!(second.rollovers() >= 2);
    assert!(third.rollovers() >= 2);
    assert!(fourth.rollovers() >= 2);
    assert_eq!(first.get(&0), None);
    assert_eq!(second.get(&0), None);
    assert_eq!(third.get(&0), None);
    assert_eq!(fourth.get(&0), None);
    assert_eq!(first.get(&199), Some(&199));
    assert_eq!(fourth.get(&199), Some(&199));
    assert!(budget.memo_optional_peak() <= pool_cap);
    assert!(budget.memo_capped());
    assert!(budget.memo_overflow().has(MemoTable::RootAnswers));
    assert!(budget.memo_overflow().has(MemoTable::RootSearchCache));
    assert!(budget.memo_overflow().has(MemoTable::AffixedMemo));
    assert!(budget.memo_overflow().has(MemoTable::SplitMemo));

    drop(fourth);
    drop(third);
    drop(second);
    drop(first);
    assert_eq!(budget.memo_optional_bytes(), 0);
    assert_eq!(budget.optional_bytes(), 0);
}

#[test]
fn explicit_cap_larger_than_fair_share_is_clamped_to_fair_share() {
    let pool_cap = 8 * 1024;
    let budget = WorkBudget::new(usize::MAX).with_memo_cap(Some(pool_cap));
    let mut a: OptionalGenCache<u32, u32> =
        OptionalGenCache::new(MemoTable::RootAnswers, pool_cap, Some(budget.clone()));
    assert_eq!(a.cap(), pool_cap / MEMO_POOL_TABLE_COUNT);
    assert_eq!(a.gen_cap(), pool_cap / MEMO_POOL_TABLE_COUNT / 2);
    for k in 0u32..100 {
        assert!(a.insert(k, k, 128));
    }
    assert!(a.bytes() <= pool_cap / MEMO_POOL_TABLE_COUNT);
    drop(a);
    assert_eq!(budget.memo_optional_bytes(), 0);
}

#[test]
fn memo_overflow_peak_excludes_non_memo_optional_charges() {
    let pool_cap = 8 * 1024;
    let budget = WorkBudget::new(usize::MAX)
        .with_word_cap(Some(16 * 1024))
        .with_memo_cap(Some(pool_cap));
    assert!(budget.try_charge_optional(6 * 1024));
    let mut cache: OptionalGenCache<u32, u32> =
        OptionalGenCache::with_budget(MemoTable::RootAnswers, Some(budget.clone()));
    for k in 0u32..100 {
        assert!(cache.insert(k, k, 128));
    }
    let memo_peak = budget.memo_optional_peak();
    assert!(memo_peak > 0 && memo_peak <= pool_cap / MEMO_POOL_TABLE_COUNT);
    assert_eq!(budget.memo_overflow().peak_optional_bytes, memo_peak);
    assert!(budget.optional_peak() >= 6 * 1024 + memo_peak);
    budget.release_optional(6 * 1024);
    drop(cache);
    assert_eq!(budget.memo_optional_bytes(), 0);
    assert_eq!(budget.optional_bytes(), 0);
}
