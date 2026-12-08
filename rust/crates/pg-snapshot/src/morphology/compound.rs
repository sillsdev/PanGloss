//! Compound-rule accessors: head side, referenced GUIDs by role, which parts a stage may ignore.

use super::{CompoundConstituentRequirement, CompoundOutcome, CompoundRule};
use crate::common::Guid;
use crate::feature::FeatureStructure;

/// One of a compound rule's two constituents, in surface order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompoundSide {
    Left,
    Right,
}

impl CompoundSide {
    pub fn other(self) -> Self {
        match self {
            CompoundSide::Left => CompoundSide::Right,
            CompoundSide::Right => CompoundSide::Left,
        }
    }
}

/// The part of a compound rule a referenced GUID sits in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompoundRole {
    /// A constituent's required part of speech.
    Category(CompoundSide),
    /// A constituent's exception (productivity restriction) feature.
    ExceptionFeature(CompoundSide),
    /// The part of speech the whole compound gets.
    OutcomeCategory,
    /// The inflection class the whole compound gets.
    OutcomeClass,
}

/// Every field of a compound rule, read by one exhaustive match so a new field is decided here.
struct Parts<'a> {
    guid: &'a str,
    name: &'a str,
    disabled: bool,
    head_last: Option<bool>,
    left: &'a CompoundConstituentRequirement,
    right: &'a CompoundConstituentRequirement,
    outcome: &'a CompoundOutcome,
    outcome_field: &'static str,
}

impl CompoundRule {
    fn parts(&self) -> Parts<'_> {
        match self {
            CompoundRule::Endocentric {
                guid,
                name,
                disabled,
                head_last,
                left,
                right,
                overriding,
            } => Parts {
                guid,
                name,
                disabled: *disabled,
                head_last: Some(*head_last),
                left,
                right,
                outcome: overriding,
                outcome_field: "OverridingMsaOA",
            },
            CompoundRule::Exocentric {
                guid,
                name,
                disabled,
                left,
                right,
                to,
            } => Parts {
                guid,
                name,
                disabled: *disabled,
                head_last: None,
                left,
                right,
                outcome: to,
                outcome_field: "ToMsaOA",
            },
        }
    }

    pub fn guid(&self) -> &str {
        self.parts().guid
    }

    pub fn name(&self) -> &str {
        self.parts().name
    }

    pub fn disabled(&self) -> bool {
        self.parts().disabled
    }

    /// The constituent requirement on one side.
    pub fn requirement(&self, side: CompoundSide) -> &CompoundConstituentRequirement {
        let parts = self.parts();
        match side {
            CompoundSide::Left => parts.left,
            CompoundSide::Right => parts.right,
        }
    }

    /// The whole compound's outcome: the overriding MSA of an endocentric rule, the target MSA of an exocentric one.
    pub fn outcome(&self) -> &CompoundOutcome {
        self.parts().outcome
    }

    /// The FieldWorks field that holds the outcome, for messages.
    pub fn outcome_field(&self) -> &'static str {
        self.parts().outcome_field
    }

    /// The head's side; an exocentric rule has no head.
    pub fn head_side(&self) -> Option<CompoundSide> {
        self.parts().head_last.map(|head_last| {
            if head_last {
                CompoundSide::Right
            } else {
                CompoundSide::Left
            }
        })
    }

    /// The non-head's side; an exocentric rule has none.
    pub fn non_head_side(&self) -> Option<CompoundSide> {
        self.head_side().map(CompoundSide::other)
    }

    /// The non-head's requirement; the only one whose stated member features the engine uses (divergence 142).
    pub fn non_head(&self) -> Option<&CompoundConstituentRequirement> {
        self.non_head_side().map(|side| self.requirement(side))
    }

    /// Whether the rule's engine reads a side's stated member features: only the non-head of an endocentric rule.
    pub fn uses_member_features(&self, side: CompoundSide) -> bool {
        self.non_head_side() == Some(side)
    }

    /// Both constituents' stated member features, with the side each sits on.
    pub fn member_features(&self) -> impl Iterator<Item = (CompoundSide, &FeatureStructure)> {
        [CompoundSide::Left, CompoundSide::Right]
            .into_iter()
            .filter_map(|side| {
                let CompoundConstituentRequirement {
                    part_of_speech: _,
                    exception_features: _,
                    features,
                } = self.requirement(side);
                Some((side, features.as_ref()?))
            })
    }

    /// Every GUID the rule names directly, by the part it sits in. Member features are structures, read with [`Self::member_features`].
    pub fn references(&self) -> Vec<(CompoundRole, &Guid)> {
        let mut found = Vec::new();
        for side in [CompoundSide::Left, CompoundSide::Right] {
            let CompoundConstituentRequirement {
                part_of_speech,
                exception_features,
                features: _,
            } = self.requirement(side);
            found.extend(
                part_of_speech
                    .iter()
                    .map(|guid| (CompoundRole::Category(side), guid)),
            );
            found.extend(
                exception_features
                    .iter()
                    .map(|guid| (CompoundRole::ExceptionFeature(side), guid)),
            );
        }
        let CompoundOutcome {
            part_of_speech,
            inflection_class,
        } = self.outcome();
        found.extend(
            part_of_speech
                .iter()
                .map(|guid| (CompoundRole::OutcomeCategory, guid)),
        );
        found.extend(
            inflection_class
                .iter()
                .map(|guid| (CompoundRole::OutcomeClass, guid)),
        );
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::feature::{FeatureValue, FeatureValueKind};

    fn side(pos: &str, exception: &[&str], features: bool) -> CompoundConstituentRequirement {
        CompoundConstituentRequirement {
            part_of_speech: Some(pos.into()),
            exception_features: exception.iter().map(|g| g.to_string()).collect(),
            features: features.then(|| FeatureStructure {
                values: vec![FeatureValue {
                    feature: "f".into(),
                    value: FeatureValueKind::Closed { value: "v".into() },
                }],
            }),
        }
    }

    fn endo(head_last: bool) -> CompoundRule {
        CompoundRule::Endocentric {
            guid: "r".into(),
            name: "Endo".into(),
            disabled: true,
            head_last,
            left: side("lp", &["lx"], true),
            right: side("rp", &[], true),
            overriding: CompoundOutcome {
                part_of_speech: Some("op".into()),
                inflection_class: Some("oc".into()),
            },
        }
    }

    fn exo() -> CompoundRule {
        CompoundRule::Exocentric {
            guid: "e".into(),
            name: "Exo".into(),
            disabled: false,
            left: side("lp", &[], true),
            right: side("rp", &[], false),
            to: CompoundOutcome::default(),
        }
    }

    #[test]
    fn head_last_puts_the_head_on_the_right() {
        let rule = endo(true);
        assert_eq!(rule.head_side(), Some(CompoundSide::Right));
        assert_eq!(rule.non_head_side(), Some(CompoundSide::Left));
        assert_eq!(
            rule.non_head().unwrap().part_of_speech.as_deref(),
            Some("lp")
        );
    }

    #[test]
    fn head_first_puts_the_head_on_the_left() {
        let rule = endo(false);
        assert_eq!(rule.head_side(), Some(CompoundSide::Left));
        assert_eq!(rule.non_head_side(), Some(CompoundSide::Right));
        assert_eq!(
            rule.non_head().unwrap().part_of_speech.as_deref(),
            Some("rp")
        );
    }

    #[test]
    fn an_exocentric_rule_has_no_head_and_uses_no_member_features() {
        let rule = exo();
        assert_eq!(rule.head_side(), None);
        assert!(rule.non_head().is_none());
        assert!(!rule.uses_member_features(CompoundSide::Left));
        assert!(!rule.uses_member_features(CompoundSide::Right));
        assert_eq!(rule.outcome_field(), "ToMsaOA");
    }

    #[test]
    fn only_an_endocentric_non_head_uses_its_member_features() {
        let rule = endo(true);
        assert!(rule.uses_member_features(CompoundSide::Left));
        assert!(!rule.uses_member_features(CompoundSide::Right));
        assert_eq!(rule.outcome_field(), "OverridingMsaOA");
    }

    #[test]
    fn member_features_name_the_side_that_states_them() {
        let sides: Vec<CompoundSide> = exo().member_features().map(|(side, _)| side).collect();
        assert_eq!(sides, vec![CompoundSide::Left]);
    }

    #[test]
    fn references_list_each_named_guid_by_role() {
        let rule = endo(true);
        let found: Vec<(CompoundRole, &str)> = rule
            .references()
            .into_iter()
            .map(|(role, guid)| (role, guid.as_str()))
            .collect();
        assert_eq!(
            found,
            vec![
                (CompoundRole::Category(CompoundSide::Left), "lp"),
                (CompoundRole::ExceptionFeature(CompoundSide::Left), "lx"),
                (CompoundRole::Category(CompoundSide::Right), "rp"),
                (CompoundRole::OutcomeCategory, "op"),
                (CompoundRole::OutcomeClass, "oc"),
            ]
        );
    }

    #[test]
    fn identity_accessors_read_either_kind() {
        assert_eq!(
            (endo(true).guid(), endo(true).name(), endo(true).disabled()),
            ("r", "Endo", true)
        );
        assert_eq!(
            (exo().guid(), exo().name(), exo().disabled()),
            ("e", "Exo", false)
        );
    }
}
