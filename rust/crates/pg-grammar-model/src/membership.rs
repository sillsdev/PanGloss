//! Owns natural-class eligibility and its matching lane independently of phonological values.

use crate::chardef::{CharDef, CharDefId};
use crate::featsys::{FlatIndex, PhonFeatureSystem};
use crate::model::{NaturalClass, NaturalClassKind};
use pg_featstruct::SymbolBits;

pub const DEFINED: u64 = 1;
pub const FEATURELESS: u64 = 2;
pub const PROVISIONAL: u64 = 4;
pub const BOUNDARY: u64 = 8;
pub const ALL: u64 = DEFINED | FEATURELESS | PROVISIONAL | BOUNDARY;

/// Literal constraints preserve phonological values without restricting natural-class eligibility.
pub fn literal_lanes(feature_lanes: &[u64]) -> Vec<u64> {
    let mut lanes = feature_lanes.to_vec();
    lanes.push(ALL);
    lanes
}

/// The feature-by-feature union C# `FeatureStruct.Union` makes of a segment list's members: a feature stays only when every member has it, with every value any of them has, and a union of two or more members that holds all of a feature's values drops the feature.
pub fn shared_features(
    listed: Vec<CharDefId>,
    members: &[&CharDef],
    phon: &PhonFeatureSystem,
) -> NaturalClassKind {
    let pairs = (0..phon.len())
        .map(|f| FlatIndex(f as u32))
        .filter(|&f| members.iter().all(|m| !m.feature_is_defaulted(f)))
        .filter_map(|f| {
            let bits = members
                .iter()
                .fold(0, |bits, m| bits | m.feature_lanes()[f.0 as usize]);
            // A rule writing the class must not overwrite a feature C# dropped.
            (members.len() < 2 || bits != phon.mask(f)).then_some((f, SymbolBits(bits)))
        })
        .collect();
    NaturalClassKind::SharedFeatures { listed, pairs }
}

/// The synthetic Type tag does not require an authored phonological feature value.
pub fn requires_feature_value(class: &NaturalClass, type_feature: FlatIndex) -> bool {
    match &class.kind {
        NaturalClassKind::Feature(pairs) => {
            pairs.iter().any(|(feature, _)| *feature != type_feature)
        }
        NaturalClassKind::SharedFeatures { .. } | NaturalClassKind::Segments(_) => false,
    }
}

pub fn class_bits(class: &NaturalClass, type_feature: FlatIndex) -> u64 {
    match &class.kind {
        NaturalClassKind::SharedFeatures { .. } | NaturalClassKind::Segments(_) => {
            DEFINED | FEATURELESS | BOUNDARY
        }
        NaturalClassKind::Feature(_) if !requires_feature_value(class, type_feature) => {
            DEFINED | FEATURELESS | PROVISIONAL
        }
        NaturalClassKind::Feature(_) => DEFINED,
    }
}

pub fn width(phon: &PhonFeatureSystem) -> usize {
    phon.len() + 1
}

pub fn mask(phon: &PhonFeatureSystem, lane: usize) -> u64 {
    if lane < phon.len() {
        phon.mask(FlatIndex(lane as u32))
    } else {
        assert_eq!(lane, phon.len(), "unrecognized matching lane");
        ALL
    }
}
