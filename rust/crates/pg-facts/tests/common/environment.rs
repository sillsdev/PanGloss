use pg_snapshot::feature::{
    ClosedFeature, FeatureStructure, FeatureValue, FeatureValueKind, FeatureValueSymbol,
};
use pg_snapshot::phonology::{
    Environment, NaturalClass, PhonContext, Phoneme, PhonologicalRule, RewriteRhs, RewriteRule,
    RuleDirection,
};
use pg_snapshot::Snapshot;

use super::base::*;

pub const PHONEME_K: &str = "00000000-0000-0000-0000-000000000101";

pub const PHONEME_M: &str = "00000000-0000-0000-0000-000000000103";

pub const PHONEME_S: &str = "00000000-0000-0000-0000-000000000105";

pub const PHONEME_T: &str = "00000000-0000-0000-0000-000000000106";

pub const PHONEME_TS: &str = "00000000-0000-0000-0000-000000000110";

pub const BOUNDARY_PLUS: &str = "00000000-0000-0000-0000-000000000109";

pub fn environment_snapshot() -> Snapshot {
    let mut authored = snapshot();
    authored.feature_systems.phonological.closed_features = vec![ClosedFeature {
        guid: FEATURE_VOICE.into(),
        name: "Voicing".into(),
        abbreviation: "voi".into(),
        values: vec![
            FeatureValueSymbol {
                guid: VALUE_PLUS.into(),
                name: "Voiced".into(),
                abbreviation: "+".into(),
                catalog_source_id: None,
                gloss_abbreviation: String::new(),
            },
            FeatureValueSymbol {
                guid: VALUE_MINUS.into(),
                name: "Voiceless".into(),
                abbreviation: "-".into(),
                catalog_source_id: None,
                gloss_abbreviation: String::new(),
            },
        ],
        catalog_source_id: None,
        gloss_abbreviation: String::new(),
    }];
    for phoneme in &mut authored.phonology.phonemes {
        let value = if phoneme.guid == PHONEME_K {
            VALUE_PLUS
        } else {
            VALUE_MINUS
        };
        phoneme.features = Some(FeatureStructure {
            values: vec![FeatureValue {
                feature: FEATURE_VOICE.into(),
                value: FeatureValueKind::Closed {
                    value: value.into(),
                },
            }],
        });
    }
    authored.phonology.phonemes.push(Phoneme {
        guid: PHONEME_TS.into(),
        name: "ts".into(),
        representations: vec![ws("qaa", "ts")],
        features: None,
        basic_ipa_symbol: None,
    });
    authored.phonology.natural_classes = vec![
        NaturalClass::Segments {
            guid: NC_C.into(),
            name: "C".into(),
            display_name: Some("First C".into()),
            phonemes: vec![PHONEME_K.into(), PHONEME_M.into()],
        },
        NaturalClass::Segments {
            guid: NC_C_DUP.into(),
            name: "C".into(),
            display_name: Some("Second C".into()),
            phonemes: vec![PHONEME_S.into(), PHONEME_T.into()],
        },
        NaturalClass::Features {
            guid: NC_VOICED.into(),
            name: "V".into(),
            display_name: Some("Voiced".into()),
            features: FeatureStructure {
                values: vec![FeatureValue {
                    feature: FEATURE_VOICE.into(),
                    value: FeatureValueKind::Closed {
                        value: VALUE_PLUS.into(),
                    },
                }],
            },
        },
    ];
    authored.phonology.environments = vec![
        Environment {
            guid: ENV_VALID.into(),
            name: "Anchored".into(),
            representation: "/#_".into(),
        },
        Environment {
            guid: ENV_REPEAT.into(),
            name: "Repeated optional class".into(),
            representation: "/([C][C])_".into(),
        },
        Environment {
            guid: ENV_INVALID.into(),
            name: "Invalid on right".into(),
            representation: "/[C]_[Missing]".into(),
        },
        Environment {
            guid: ENV_UNUSED.into(),
            name: "Unused".into(),
            representation: "/_[C]".into(),
        },
        Environment {
            guid: ENV_RIGHT_ANCHOR.into(),
            name: "Empty left, multigraph and right anchor".into(),
            representation: "/_ts#".into(),
        },
    ];
    authored.lexicon.entries[0].allomorphs[0].environments = vec![ENV_VALID.into()];
    authored.lexicon.entries[1].allomorphs[0].environments = vec![ENV_RIGHT_ANCHOR.into()];
    authored.lexicon.entries[2].allomorphs[0].environments = vec![ENV_VALID.into()];
    authored.lexicon.entries[2].allomorphs[0].positions = vec![ENV_REPEAT.into()];
    authored
        .phonology
        .rules
        .push(PhonologicalRule::Rewrite(RewriteRule {
            guid: RULE_REWRITE.into(),
            name: "k to m before V".into(),
            direction: RuleDirection::LeftToRight,
            structural_description: vec![PhonContext::Segment {
                phoneme: PHONEME_K.into(),
            }],
            feature_constraint_variables: Vec::new(),
            right_hand_sides: vec![RewriteRhs {
                structural_change: vec![PhonContext::Segment {
                    phoneme: PHONEME_M.into(),
                }],
                left_context: None,
                right_context: Some(PhonContext::Sequence {
                    members: vec![
                        PhonContext::NaturalClass {
                            natural_class: NC_VOICED.into(),
                            plus_variables: Vec::new(),
                            minus_variables: Vec::new(),
                        },
                        PhonContext::Boundary {
                            marker: BOUNDARY_PLUS.into(),
                        },
                    ],
                }),
                required_parts_of_speech: Vec::new(),
                required_rule_features: Vec::new(),
                excluded_rule_features: Vec::new(),
            }],
        }));
    authored
}

pub const ENV_SIDE_C_RIGHT: &str = "00000000-0000-0000-0000-0000000000b1";

pub const ENV_SIDE_CONSONANT_RIGHT: &str = "00000000-0000-0000-0000-0000000000b2";

pub const ENV_SIDE_V_SPACED: &str = "00000000-0000-0000-0000-0000000000b3";

pub const ENV_SIDE_V_COMPACT: &str = "00000000-0000-0000-0000-0000000000b4";

pub const ENV_SIDE_MULTI: &str = "00000000-0000-0000-0000-0000000000b5";

pub const NC_CONSONANT: &str = "00000000-0000-0000-0000-0000000000b6";

/// `environment_snapshot` plus side-shape environments, referenced from a valid root allomorph.
pub fn side_snapshot() -> Snapshot {
    let mut authored = environment_snapshot();
    authored
        .phonology
        .natural_classes
        .push(NaturalClass::Segments {
            guid: NC_CONSONANT.into(),
            name: "Consonant".into(),
            display_name: None,
            phonemes: vec![PHONEME_M.into(), PHONEME_K.into()],
        });
    for (guid, name, representation) in [
        (ENV_SIDE_C_RIGHT, "Single class", "/_[C]"),
        (ENV_SIDE_CONSONANT_RIGHT, "Same members", "/_[Consonant]"),
        (ENV_SIDE_V_SPACED, "Spaced", "/ [V] _"),
        (ENV_SIDE_V_COMPACT, "Compact", "/[V]_"),
        (ENV_SIDE_MULTI, "Two classes", "/[C][V]_"),
    ] {
        authored.phonology.environments.push(Environment {
            guid: guid.into(),
            name: name.into(),
            representation: representation.into(),
        });
        authored.lexicon.entries[0].allomorphs[0]
            .environments
            .push(guid.into());
    }
    authored
}
