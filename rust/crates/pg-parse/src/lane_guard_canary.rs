//! Goes red in the required test job if the `lane-checks` wiring is lost: without the feature the guard does not assert.

use pg_featstruct::FeatureStruct;
use pg_grammar_model::model::{MprSet, StratumId};
use pg_rules::word::{Lane, LaneSet, Word};
use pg_shape::ShapeBuilder;
use std::rc::Rc;

#[test]
#[should_panic(expected = "lane-unaware reader")]
fn lane_guard_canary() {
    let mut bundle = Word::new(ShapeBuilder::new().finish(), StratumId(0));
    bundle.set_lanes(Some(Rc::new(LaneSet::new(vec![Lane {
        ordinal: 0,
        root: 0,
        syn_fs: FeatureStruct::EMPTY,
        mpr: MprSet::EMPTY,
    }]))));
    let _ = bundle.syn_fs();
}
