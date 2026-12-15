//! The `Word` fields that differ between the eligible classes of one wildcard analysis word, and the lane set that carries them when one `Word` stands for several classes.
//!
//! `syn_fs` and `mpr` live in `LaneFields`, whose fields only this file can reach, so no other module reads them raw. Every read goes through an accessor that, in a `lane-checks` build, asserts the word has no lanes: a `Word` with a `LaneSet` holds placeholder values there, and a reader that has not been taught about lanes would silently take the wrong class's answer.

use std::rc::Rc;

use pg_featstruct::FeatureStruct;
use pg_grammar_model::model::MprSet;

use super::Word;

/// Whether the lane guards assert. True only in a build with the `lane-checks` feature. The guard is `if LANE_CHECKS { assert!(..) }` because CI runs tests in a release-derived profile, where `debug_assert!` compiles out.
pub const LANE_CHECKS: bool = cfg!(feature = "lane-checks");

/// The class-dependent state of one word: its syntactic feature structure and MPR set.
#[derive(Clone, Debug, Default)]
pub struct LaneFields {
    syn_fs: FeatureStruct,
    mpr: MprSet,
}

impl LaneFields {
    pub fn new(syn_fs: FeatureStruct, mpr: MprSet) -> Self {
        LaneFields { syn_fs, mpr }
    }

    pub fn into_parts(self) -> (FeatureStruct, MprSet) {
        (self.syn_fs, self.mpr)
    }
}

/// One eligible class of a wildcard analysis word.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lane {
    /// The class's place in the eligible-class order.
    pub ordinal: u32,
    /// The index of the class's root in the wildcard roots. A lane holds no `Rc`: the morpher is shared across threads and the roots are stored by value.
    pub root: u32,
    /// The class's current syntactic feature structure; changes as rules apply.
    pub syn_fs: FeatureStruct,
    /// The class's current MPR set; changes as rules apply.
    pub mpr: MprSet,
}

/// The lanes of a bundle: strictly ascending by `ordinal`, never empty.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaneSet {
    lanes: Vec<Lane>,
}

impl LaneSet {
    /// `lanes` must be non-empty and strictly ascending by `ordinal`.
    pub fn new(lanes: Vec<Lane>) -> Self {
        assert!(!lanes.is_empty(), "a lane set holds at least one lane");
        assert!(
            lanes.windows(2).all(|w| w[0].ordinal < w[1].ordinal),
            "lane ordinals must be strictly ascending"
        );
        LaneSet { lanes }
    }

    pub fn lanes(&self) -> &[Lane] {
        &self.lanes
    }

    pub fn len(&self) -> usize {
        self.lanes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.lanes.is_empty()
    }

    /// Approximate bytes of the set: its own size, each lane's size, and each lane's feature structure and MPR growth.
    pub(crate) fn estimated_bytes(&self) -> usize {
        std::mem::size_of::<LaneSet>()
            + self
                .lanes
                .iter()
                .map(|lane| {
                    std::mem::size_of::<Lane>()
                        + super::bytes::estimate_fs_bytes(&lane.syn_fs)
                        + lane.mpr.heap_bytes()
                })
                .sum::<usize>()
    }
}

impl Word {
    /// The word's lanes, `None` on every ordinary word.
    pub fn lanes(&self) -> Option<&LaneSet> {
        self.extras.lanes()
    }

    /// Makes this word a bundle over `lanes`, or an ordinary word again with `None`. A bundle's own `syn_fs` and `mpr` are placeholders no lane-unaware reader may use.
    pub fn set_lanes(&mut self, lanes: Option<Rc<LaneSet>>) {
        self.extras.set_lanes(lanes);
    }

    #[inline]
    fn guard_no_lanes(&self) {
        if LANE_CHECKS {
            assert!(
                self.lanes().is_none(),
                "a lane-unaware reader reached the syn_fs or mpr of a word that holds lanes"
            );
        }
    }

    pub fn syn_fs(&self) -> &FeatureStruct {
        self.guard_no_lanes();
        &self.lane_fields.syn_fs
    }

    pub fn syn_fs_mut(&mut self) -> &mut FeatureStruct {
        self.guard_no_lanes();
        &mut self.lane_fields.syn_fs
    }

    pub fn set_syn_fs(&mut self, fs: FeatureStruct) {
        self.guard_no_lanes();
        self.lane_fields.syn_fs = fs;
    }

    pub fn mpr(&self) -> &MprSet {
        self.guard_no_lanes();
        &self.lane_fields.mpr
    }

    pub fn mpr_mut(&mut self) -> &mut MprSet {
        self.guard_no_lanes();
        &mut self.lane_fields.mpr
    }

    pub fn set_mpr(&mut self, mpr: MprSet) {
        self.guard_no_lanes();
        self.lane_fields.mpr = mpr;
    }

    /// Both fields at once, for a caller that needs them together without a second borrow.
    pub fn syn_fs_and_mpr_mut(&mut self) -> (&mut FeatureStruct, &mut MprSet) {
        self.guard_no_lanes();
        (&mut self.lane_fields.syn_fs, &mut self.lane_fields.mpr)
    }

    /// The skeleton's own `syn_fs` and `mpr`, unguarded: only for the lane-aware byte estimate, which charges the placeholders and the lanes separately.
    pub(crate) fn skeleton_fields(&self) -> (&FeatureStruct, &MprSet) {
        (&self.lane_fields.syn_fs, &self.lane_fields.mpr)
    }
}

#[cfg(test)]
mod tests;
