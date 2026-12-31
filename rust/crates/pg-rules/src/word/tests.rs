use super::*;
use pg_shape::ShapeBuilder;

fn w() -> Word {
    Word::new(ShapeBuilder::new().finish(), StratumId(0))
}

#[test]
fn final_template_state_is_a_two_value_copyable_key_component() {
    let mut a = w();
    let mut b = w();
    a.flags.final_template_state = FinalTemplateState::None;
    b.flags.final_template_state = FinalTemplateState::NonTemplate;
    assert_ne!(a.dedup_key(), b.dedup_key());
    assert_eq!(FinalTemplateState::default(), FinalTemplateState::None);
    let copied = FinalTemplateState::NonTemplate;
    assert_eq!(copied, FinalTemplateState::NonTemplate);
}

#[test]
fn diagnostic_enablement_preserves_the_partial_flag_and_word_layout() {
    let mut word = Word::new(pg_shape::ShapeBuilder::new().finish(), StratumId(0));
    for partial in [false, true] {
        word.flags.set_is_partial(partial);
        for enabled in [false, true, false] {
            word.set_collect_partials(enabled);
            assert_eq!(word.collect_partials(), enabled);
            assert_eq!(word.flags.is_partial(), partial);
            word.flags.set_is_partial(!partial);
            assert_eq!(word.collect_partials(), enabled);
            word.flags.set_is_partial(partial);
        }
    }
    assert_eq!(std::mem::size_of::<Word>(), 168);
}

#[test]
fn morph_record_keeps_written_fields_in_its_second_word() {
    use std::mem::{offset_of, size_of};
    assert_eq!(size_of::<MorphRecord>(), 40);
    for field in [
        offset_of!(MorphRecord, order),
        offset_of!(MorphRecord, observation_occurrence),
        offset_of!(MorphRecord, status),
    ] {
        assert!((8..16).contains(&field));
    }
}

#[test]
fn application_ids_run_out_into_a_record_no_other_record_shares() {
    let record = |application: u8| {
        let mut record = MorphRecord::new(AllomorphId(1), MorphemeId(0), 0);
        record.application = application;
        record
    };
    assert_eq!(MorphRecord::next_application(&[]), 1);
    assert_eq!(MorphRecord::next_application(&[record(0), record(3)]), 4);
    assert_eq!(
        MorphRecord::next_application(&[record(254)]),
        NO_APPLICATION
    );
    assert_eq!(
        MorphRecord::next_application(&[record(NO_APPLICATION), record(3)]),
        4
    );
    assert!(record(2).shares_application(&record(2)));
    assert!(!record(2).shares_application(&record(3)));
    assert!(!record(NO_APPLICATION).shares_application(&record(NO_APPLICATION)));
    // A subsumed child carries its host's range, so it neither widens nor is widened: its own environment keeps the per-record range.
    let mut child = record(2);
    child.status = MorphStatus::SubsumedChild;
    assert!(!child.shares_application(&record(2)));
    assert!(!record(2).shares_application(&child));
    assert!(!child.shares_application(&child));
}

#[test]
fn a_subsumed_piece_counts_with_its_application() {
    // An infixed root (application 0) whose first segment a later prefix replaces.
    let record = |allomorph: u32, order: u32, application: u8, status: MorphStatus| {
        let mut record = MorphRecord::new(AllomorphId(allomorph), MorphemeId(allomorph), order);
        record.application = application;
        record.status = status;
        record
    };
    let mut word = w();
    word.morphs = vec![
        record(1, 0, 0, MorphStatus::SubsumedChild),
        record(2, 0, 2, MorphStatus::Real),
        record(3, 1, 1, MorphStatus::Real),
        record(1, 2, 0, MorphStatus::Real),
        record(3, 3, 3, MorphStatus::Real),
    ];
    let listed: Vec<u32> = word
        .applications_in_morph_order()
        .iter()
        .map(|m| m.allomorph.0)
        .collect();
    assert_eq!(listed, [1, 2, 3, 3]);
}
