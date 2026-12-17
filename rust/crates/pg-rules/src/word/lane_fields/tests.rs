use super::*;
use crate::word::bytes::estimate_word_bytes;
use crate::word::{MorphRecord, RuntimeRoot};
use pg_grammar_model::model::{AllomorphId, MorphemeId, MprId, StratumId};
use pg_shape::ShapeBuilder;
use std::rc::Rc;

fn w() -> Word {
    Word::new(ShapeBuilder::new().finish(), StratumId(0))
}

fn lane(ordinal: u32, mpr_id: u32) -> Lane {
    let mut mpr = MprSet::EMPTY;
    mpr.insert(MprId(mpr_id));
    Lane {
        ordinal,
        root: ordinal,
        syn_fs: FeatureStruct::EMPTY,
        mpr,
    }
}

fn bundle() -> Word {
    let mut b = w();
    b.set_lanes(Some(Rc::new(LaneSet::new(vec![lane(0, 1), lane(2, 3)]))));
    b
}

#[test]
fn a_plain_word_reads_and_writes_its_fields_through_the_accessors() {
    let mut word = w();
    word.mpr_mut().insert(MprId(7));
    assert!(word.mpr().iter().any(|id| id == MprId(7)));
    word.set_mpr(MprSet::EMPTY);
    assert!(word.mpr().is_empty());
    word.set_syn_fs(FeatureStruct::EMPTY);
    assert_eq!(*word.syn_fs(), FeatureStruct::EMPTY);
    assert!(word.lanes().is_none());
}

#[test]
fn a_lane_set_keeps_its_lanes_in_order() {
    let set = LaneSet::new(vec![lane(0, 1), lane(2, 3)]);
    assert_eq!(set.len(), 2);
    assert!(!set.is_empty());
    assert_eq!(set.lanes()[1].ordinal, 2);
}

#[test]
#[should_panic(expected = "at least one lane")]
fn an_empty_lane_set_is_refused() {
    LaneSet::new(Vec::new());
}

#[test]
#[should_panic(expected = "strictly ascending")]
fn lanes_out_of_order_are_refused() {
    LaneSet::new(vec![lane(2, 1), lane(0, 1)]);
}

#[test]
fn lanes_do_not_change_the_dedup_key() {
    assert_eq!(w().dedup_key(), bundle().dedup_key());
}

#[test]
fn the_byte_estimate_charges_every_lane_once() {
    let plain = w();
    let word = bundle();
    let set = word.lanes().expect("bundle has lanes").estimated_bytes();
    assert!(set >= 2 * std::mem::size_of::<Lane>());
    assert_eq!(
        estimate_word_bytes(&word) - estimate_word_bytes(&plain),
        set
    );
    // Cloning shares the set, and each owner is still charged the full set, as for `alternatives`.
    assert_eq!(
        estimate_word_bytes(&word.clone()),
        estimate_word_bytes(&word)
    );
    let mut one = w();
    one.set_lanes(Some(Rc::new(LaneSet::new(vec![lane(0, 1)]))));
    assert!(estimate_word_bytes(&one) < estimate_word_bytes(&word));
}

#[test]
fn a_placeholder_payload_has_its_own_key_identity() {
    let mut with = w();
    let record = MorphRecord::new(AllomorphId::GUESSED, MorphemeId(0), 0)
        .with_runtime_root(RuntimeRoot::Placeholder);
    with.morphs = vec![record];
    let mut without = w();
    without.morphs = vec![MorphRecord::new(AllomorphId::GUESSED, MorphemeId(0), 0)];
    assert_ne!(with.dedup_key(), without.dedup_key());
    assert_eq!(with.dedup_key(), with.clone().dedup_key());
}

#[test]
fn the_skeleton_accessors_and_readers_see_a_bundle_without_the_guard() {
    let word = bundle();
    assert_eq!(*word.skeleton_fields().0, FeatureStruct::EMPTY);
    assert!(word.skeleton_fields().1.is_empty());
    assert_eq!(word.root_runtime_id_or_lanes(), None);
}

#[cfg(feature = "lane-checks")]
mod guards {
    use super::*;

    #[test]
    #[should_panic(expected = "lane-unaware reader")]
    fn syn_fs_refuses_a_bundle() {
        let _ = bundle().syn_fs();
    }

    #[test]
    #[should_panic(expected = "lane-unaware reader")]
    fn mpr_refuses_a_bundle() {
        let _ = bundle().mpr();
    }

    #[test]
    #[should_panic(expected = "lane-unaware reader")]
    fn a_setter_refuses_a_bundle() {
        bundle().set_syn_fs(FeatureStruct::EMPTY);
    }

    #[test]
    #[should_panic(expected = "lane-unaware reader")]
    fn root_runtime_id_refuses_a_bundle() {
        let _ = bundle().root_runtime_id();
    }

    #[test]
    #[should_panic(expected = "placeholder root payload")]
    fn runtime_root_refuses_a_placeholder() {
        let record = MorphRecord::new(AllomorphId::GUESSED, MorphemeId(0), 0)
            .with_runtime_root(RuntimeRoot::Placeholder);
        let _ = record.runtime_root();
    }

    #[test]
    fn a_plain_word_passes_every_guard() {
        let word = w();
        let _ = (word.syn_fs(), word.mpr(), word.root_runtime_id());
    }
}
