//! Group-aware MPR feature matching: the required, excluded and output gates over `MprGroup`s.

use super::*;

#[derive(Copy, Clone, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub enum MprGroupMatchType {
    All,
    Any,
}

#[derive(Copy, Clone, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub enum MprGroupOutput {
    Overwrite,
    Append,
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct MprGroup {
    pub name: Option<String>,
    pub match_type: MprGroupMatchType,
    pub output: MprGroupOutput,
    pub members: MprSet,
}

// See `docs/research/mpr-group-bucket-partition.md` for ordering and first-group ownership.
fn mpr_group_buckets<'a>(
    groups: &'a [MprGroup],
    test: &'a MprSet,
) -> (
    MprSet,
    impl Iterator<Item = (usize, MprGroupMatchType, MprSet)> + 'a,
) {
    let ungrouped = groups.iter().fold(test.clone(), |remaining, group| {
        remaining.difference(&group.members)
    });
    let mut owned = MprSet::EMPTY;
    let buckets = groups.iter().enumerate().filter_map(move |(index, group)| {
        let bucket = test.intersection(&group.members).difference(&owned);
        if bucket.is_empty() {
            None
        } else {
            owned = owned.union(&bucket);
            Some((index, group.match_type, bucket))
        }
    });
    (ungrouped, buckets)
}

/// C# `MprFeatureSet.IsMatchRequired` (`MprFeatureSet.cs:46-70`): `required` is a rule's declared
/// `RequiredMprFeatures`, `have` is the candidate word's current `MprFeatures`. Ungrouped features
/// and members of an `All`-type group must ALL be present; an `Any`-type group needs only one
/// member present. Every bucket (there is always at most one "ungrouped" bucket plus one per
/// distinct group actually referenced) is ANDed together, matching C#'s `foreach` loop returning
/// `false` on the first failing group.
pub fn mpr_required_ok(groups: &[MprGroup], required: &MprSet, have: &MprSet) -> bool {
    mpr_match(
        groups,
        required,
        have,
        false,
        None::<fn(Option<usize>, MprSet, MprSet)>,
    )
}

/// `MprFeatureSet.IsMatchExcluded` (`MprFeatureSet.cs:72-96`) as FieldWorks means it: "none of
/// these". Ungrouped features and members of every group, `All` or `Any`, must ALL be absent. The
/// reference excludes from an `Any` group only a word carrying EVERY excluded member
/// (`group.All`, sillsdev/machine#668), which a stem with one inflection class never does;
/// PanGloss gives the answer fixed Machine gives (`group.Any`), `docs/divergences/139-*`.
pub fn mpr_excluded_ok(groups: &[MprGroup], excluded: &MprSet, have: &MprSet) -> bool {
    mpr_match(
        groups,
        excluded,
        have,
        true,
        None::<fn(Option<usize>, MprSet, MprSet)>,
    )
}

/// Observe only evaluated buckets. For an All bucket, `blocked` contains the failing members;
/// for a required Any bucket, every member shares the collective decision. The callback never decides admission.
pub fn mpr_match_observed(
    groups: &[MprGroup],
    test: &MprSet,
    have: &MprSet,
    excluded: bool,
    mut observe: impl FnMut(MprSet, MprSet),
) -> bool {
    mpr_match_grouped_observed(groups, test, have, excluded, |_, bucket, blocked| {
        observe(bucket, blocked);
    })
}

/// Report each evaluated bucket with the index of its owning group, or `None` for ungrouped features.
pub fn mpr_match_grouped_observed(
    groups: &[MprGroup],
    test: &MprSet,
    have: &MprSet,
    excluded: bool,
    observe: impl FnMut(Option<usize>, MprSet, MprSet),
) -> bool {
    mpr_match(groups, test, have, excluded, Some(observe))
}

fn mpr_match(
    groups: &[MprGroup],
    test: &MprSet,
    have: &MprSet,
    excluded: bool,
    mut observe: Option<impl FnMut(Option<usize>, MprSet, MprSet)>,
) -> bool {
    if test.is_empty() {
        return true;
    }
    let (ungrouped, mut buckets) = mpr_group_buckets(groups, test);
    let mut evaluate = |group, mt, bucket: MprSet| {
        let passed = match (mt, excluded) {
            (MprGroupMatchType::All, false) => bucket.is_subset_of(have),
            (MprGroupMatchType::All, true) => !bucket.overlaps(have),
            (MprGroupMatchType::Any, false) => bucket.overlaps(have),
            (MprGroupMatchType::Any, true) => !bucket.overlaps(have),
        };
        if let Some(observe) = observe.as_mut() {
            let blocked = if passed {
                MprSet::EMPTY
            } else {
                match (mt, excluded) {
                    (MprGroupMatchType::All, false) => bucket.difference(have),
                    (MprGroupMatchType::All | MprGroupMatchType::Any, true) => {
                        bucket.intersection(have)
                    }
                    (MprGroupMatchType::Any, false) => bucket.clone(),
                }
            };
            observe(group, bucket, blocked);
        }
        passed
    };
    if !evaluate(None, MprGroupMatchType::All, ungrouped) {
        return false;
    }
    buckets.all(|(index, mt, bucket)| evaluate(Some(index), mt, bucket))
}

/// C# `MprFeatureSet.AddOutput` (`MprFeatureSet.cs:29-44`): group-aware MPR output accumulation.
/// For every `MprGroup` `output` touches (`group.members` overlaps `output`) whose policy is
/// `MprGroupOutput::Overwrite`, every member of that group NOT itself in `output` is dropped from
/// `current` first; only then is `output` unioned in. `Append`-policy groups (and any group
/// `output` doesn't touch at all) are pure union, same as ungrouped features — matching every
/// reference-grammar allomorph today (singleton groups, so Overwrite-vs-Append is unobservable
/// there).
pub fn mpr_add_output(groups: &[MprGroup], current: &MprSet, output: &MprSet) -> MprSet {
    if output.is_empty() {
        return current.clone();
    }
    let mut result = current.clone();
    for group in groups {
        if group.output == MprGroupOutput::Overwrite && group.members.overlaps(output) {
            let to_remove = group.members.difference(output);
            result = result.difference(&to_remove);
        }
    }
    result.union(output)
}

impl Grammar {
    /// Combined required+excluded gate — the group-aware replacement for every allomorph/subrule
    /// `requiredMPRFeatures`/`excludedMPRFeatures` check (`AffixProcessAllomorph`,
    /// `CompoundingSubrule`, `RewriteSubrule` — every C# call site that dispatches through
    /// `IsMatchRequired`/`IsMatchExcluded`, never `CompoundMprFeaturesMatch`).
    pub fn mpr_group_ok(&self, required: &MprSet, excluded: &MprSet, have: &MprSet) -> bool {
        mpr_required_ok(&self.mpr_groups, required, have)
            && mpr_excluded_ok(&self.mpr_groups, excluded, have)
    }

    /// See the free function `mpr_add_output` (this grammar's own `mpr_groups`).
    pub fn mpr_add_output(&self, current: &MprSet, output: &MprSet) -> MprSet {
        mpr_add_output(&self.mpr_groups, current, output)
    }
}

#[cfg(test)]
mod tests;
