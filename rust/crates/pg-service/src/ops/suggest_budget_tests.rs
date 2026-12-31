//! Deterministic unit tests for `SuggestWorkBudget`.

use super::{BudgetConfig, ChargeOutcome, StageMask, SuggestStage, SuggestWorkBudget, STAGE_COUNT};

#[test]
fn unbounded_allows_everything_and_still_tracks_snapshot() {
    let mut b = SuggestWorkBudget::unbounded();
    assert_eq!(b.remaining_total(), u64::MAX);
    assert_eq!(
        b.try_charge_parse(SuggestStage::Tier0, 1_000),
        ChargeOutcome::Allowed
    );
    assert_eq!(
        b.try_charge_screen(SuggestStage::Edit2, 5_000),
        ChargeOutcome::Allowed
    );
    let snap = b.snapshot();
    assert_eq!(snap.spent_parses, 1_000);
    assert_eq!(snap.spent_screens, 5_000);
    assert_eq!(snap.total_spent, 1_000);
    assert!(!b.any_exhausted());
}

#[test]
fn tier0_cap_stops_tier0_without_starving_word_split_or_edit1() {
    let mut b = SuggestWorkBudget::new(
        BudgetConfig::default_anytime(Some(500)),
        StageMask::for_request(1, 1, false),
    );
    assert_eq!(
        b.try_charge_parse(SuggestStage::Tier0, 64),
        ChargeOutcome::Allowed
    );
    assert_eq!(
        b.try_charge_parse(SuggestStage::Tier0, 1),
        ChargeOutcome::StageExhausted(SuggestStage::Tier0)
    );
    assert!(b.stage_exhausted(SuggestStage::Tier0));
    assert!(b.remaining_for(SuggestStage::WordSplit) >= 128);
    assert_eq!(
        b.try_charge_parse(SuggestStage::WordSplit, 128),
        ChargeOutcome::Allowed
    );
    assert!(b.remaining_for(SuggestStage::Edit1) >= 256);
    assert_eq!(
        b.try_charge_parse(SuggestStage::Edit1, 256),
        ChargeOutcome::Allowed
    );
}

#[test]
fn ball_screen_charge_cannot_starve_structured_d2_or_root_ngram() {
    let mut b = SuggestWorkBudget::new(
        BudgetConfig::default_anytime(Some(600)),
        StageMask::for_request(2, 2, true),
    );
    assert_eq!(
        b.try_charge_screen(SuggestStage::Edit1, 500),
        ChargeOutcome::StageExhausted(SuggestStage::Edit1)
    );
    assert_eq!(
        b.try_charge_parse(SuggestStage::StructuredD2, 64),
        ChargeOutcome::Allowed
    );
    assert_eq!(
        b.try_charge_parse(SuggestStage::RootNgram, 64),
        ChargeOutcome::Allowed
    );
}

#[test]
fn tiny_limit_normalizes_reserves_in_priority_order_without_overflow() {
    let active = StageMask::for_request(2, 2, true);
    let zero = SuggestWorkBudget::new(BudgetConfig::default_anytime(Some(0)), active);
    assert_eq!(zero.snapshot().effective_reserves, [0; STAGE_COUNT]);

    let tiny = SuggestWorkBudget::new(BudgetConfig::default_anytime(Some(50)), active);
    let eff = tiny.snapshot().effective_reserves;
    assert_eq!(eff[SuggestStage::WordSplit as usize], 50);
    assert_eq!(eff.iter().sum::<u64>(), 50);

    let huge = SuggestWorkBudget::new(
        BudgetConfig::with_screen_weight(Some(u64::MAX), u64::MAX, 1),
        active,
    );
    assert_eq!(huge.remaining_total(), u64::MAX);
}

#[test]
fn unused_early_reserve_rolls_forward_to_edit2() {
    let mut b = SuggestWorkBudget::new(
        BudgetConfig::default_anytime(Some(600)),
        StageMask::for_request(2, 2, false),
    );
    assert_eq!(
        b.try_charge_parse(SuggestStage::WordSplit, 10),
        ChargeOutcome::Allowed
    );
    assert_eq!(b.remaining_for(SuggestStage::Edit2), 590);
}

#[test]
fn inactive_stages_hold_zero_reserve() {
    let m0 = StageMask::for_request(0, 0, false);
    let b0 = SuggestWorkBudget::new(BudgetConfig::default_anytime(Some(500)), m0);
    assert_eq!(b0.remaining_for(SuggestStage::Tier0), 500);
    assert_eq!(b0.snapshot().effective_reserves, [0; STAGE_COUNT]);

    let m1 = StageMask::for_request(1, 1, false);
    let b1 = SuggestWorkBudget::new(BudgetConfig::default_anytime(Some(500)), m1);
    assert_eq!(
        b1.snapshot().effective_reserves[SuggestStage::Edit2 as usize],
        0
    );
}

#[test]
fn parse_only_matches_exact_max_candidates_semantics() {
    let mut b = SuggestWorkBudget::parse_only(Some(3));
    assert_eq!(
        b.try_charge_screen(SuggestStage::Edit1, 10_000),
        ChargeOutcome::Allowed
    );
    assert_eq!(
        b.try_charge_parse(SuggestStage::Edit1, 3),
        ChargeOutcome::Allowed
    );
    assert_eq!(
        b.try_charge_parse(SuggestStage::Edit1, 1),
        ChargeOutcome::BudgetExhausted
    );
}

#[test]
fn same_inputs_produce_identical_snapshots_deterministically() {
    let run = || {
        let mut b = SuggestWorkBudget::new(
            BudgetConfig::default_anytime(Some(500)),
            StageMask::for_request(2, 2, true),
        );
        let _ = b.try_charge_parse(SuggestStage::Tier0, 12);
        let _ = b.try_charge_screen(SuggestStage::WordSplit, 30);
        let _ = b.try_charge_parse(SuggestStage::Edit1, 400);
        let _ = b.try_charge_parse(SuggestStage::StructuredD2, 10);
        b.snapshot()
    };
    assert_eq!(run(), run());
}

#[test]
fn zero_unit_charge_never_exhausts_even_at_limit() {
    let mut b = SuggestWorkBudget::parse_only(Some(0));
    assert_eq!(
        b.try_charge_parse(SuggestStage::Tier0, 0),
        ChargeOutcome::Allowed
    );
    assert_eq!(
        b.try_charge_screen(SuggestStage::Edit2, 100),
        ChargeOutcome::Allowed
    );
    assert!(!b.any_exhausted());
}

#[test]
fn deactivate_root_ngram_releases_reserve_immediately_to_edit2() {
    let mut b = SuggestWorkBudget::new(
        BudgetConfig::default_anytime(Some(600)),
        StageMask::for_request(2, 2, true),
    );
    assert_eq!(
        b.snapshot().effective_reserves[SuggestStage::RootNgram as usize],
        64
    );
    assert_eq!(b.remaining_for(SuggestStage::Edit2), 536);

    b.deactivate(SuggestStage::RootNgram);
    assert_eq!(
        b.snapshot().effective_reserves[SuggestStage::RootNgram as usize],
        0
    );
    assert_eq!(b.remaining_for(SuggestStage::Edit2), 600);
}
