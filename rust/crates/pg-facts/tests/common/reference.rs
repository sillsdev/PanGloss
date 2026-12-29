use pg_snapshot::feature::{
    ClosedFeature, FeatureStructure, FeatureValue, FeatureValueKind, FeatureValueSymbol,
};
use pg_snapshot::lexicon::{AffixProcess, Allomorph, EntryRef, Msa, RefType, RuleMapping};
use pg_snapshot::morphology::{
    AffixSlot, AffixTemplate, CompoundConstituentRequirement, CompoundOutcome, CompoundRule,
    ExceptionFeature, InflectionClass, MorphType, PartOfSpeech, StemName,
};
use pg_snapshot::phonology::{
    BoundaryMarker, Environment, FeatureConstraint, NaturalClass, PhonContext, PhonologicalRule,
};
use pg_snapshot::Snapshot;
use rusqlite::Connection;

use super::base::*;
use super::entries::*;
use super::environment::*;
use super::gate::*;
use super::rules::*;

pub fn output_for_allomorph(db: &Connection, allomorph: &str) -> i64 {
    db.query_row(
        "SELECT m.output_id FROM compiled_mapping m JOIN compiled_output o USING (output_id) WHERE m.source_kind='allomorph' AND m.source_guid=?1 AND o.kind='allomorph'",
        [allomorph],
        |row| row.get(0),
    )
    .unwrap()
}

pub const ALLO_INFIX: &str = "00000000-0000-0000-0000-0000000001a5";

pub const SLOT_PREFIX: &str = "00000000-0000-0000-0000-0000000001a6";

pub const MSA_DERIVATIONAL: &str = "00000000-0000-0000-0000-0000000001a7";

pub const ENTRY_INFIX: &str = "00000000-0000-0000-0000-0000000001a8";

pub const SENSE_INFIX: &str = "00000000-0000-0000-0000-0000000001a9";

pub const MSA_INFIX: &str = "00000000-0000-0000-0000-0000000001aa";

pub const NC_FEATURES: &str = "00000000-0000-0000-0000-0000000001ab";

pub const FC_VOICE: &str = "00000000-0000-0000-0000-0000000001ac";

pub const REFERENCE_VARIANT_LINK: &str = "00000000-0000-0000-0000-0000000001ad";

pub const VARIANT_TYPE: &str = "00000000-0000-0000-0000-0000000001ae";

pub const ENV_BOUNDARY: &str = "00000000-0000-0000-0000-0000000001af";

pub const REFERENCE_CLITIC_BOUNDARY: &str = "00000000-0000-0000-0000-0000000001b0";

pub const INFL_CLASS_CHILD: &str = "00000000-0000-0000-0000-0000000001b1";

pub const REFERENCE_DANGLING_FEATURE: &str = "00000000-0000-0000-0000-0000000001b2";

/// GUID columns that are not statement references, as (table, column, reason); every column is named.
// Owners, provenance, compiled mirrors and unread relations; a sole primary-key GUID needs no entry.
pub const EXEMPT_GUID_COLUMNS: &[(&str, &str, &str)] = &[
    (
        "object_state",
        "subject_guid",
        "derived from load_fact, which already accounts for every subject it names",
    ),
    (
        "category_ancestor",
        "category_guid",
        "closure of the category tree, not a statement reference",
    ),
    (
        "category_ancestor",
        "ancestor_guid",
        "closure of the category tree, not a statement reference",
    ),
    (
        "inflection_class_ancestor",
        "inflection_class_guid",
        "closure of the class tree, not a statement reference",
    ),
    (
        "inflection_class_ancestor",
        "ancestor_guid",
        "closure of the class tree, not a statement reference",
    ),
    (
        "statement_reference",
        "target_guid",
        "the index is not a reference to itself",
    ),
    (
        "statement_reference",
        "referrer_guid",
        "the index is not a reference to itself",
    ),
    (
        "allomorph_form",
        "allomorph_guid",
        "owner: the row's parent owns its own rows",
    ),
    (
        "entry_citation_form",
        "entry_guid",
        "owner: the row's parent owns its own rows",
    ),
    (
        "sense_text",
        "sense_guid",
        "owner: the row's parent owns its own rows",
    ),
    (
        "rewrite_rhs",
        "rule_guid",
        "owner: the row's parent owns its own rows",
    ),
    (
        "rule_stratum",
        "rule_guid",
        "owner: the row's parent owns its own rows",
    ),
    (
        "pattern_root",
        "owner_guid",
        "owner: the row's parent owns its own rows",
    ),
    (
        "affix_process_input",
        "allomorph_guid",
        "owner: the row's parent owns its own rows",
    ),
    (
        "stem_name_region",
        "stem_name_guid",
        "owner: the row's parent owns its own rows",
    ),
    (
        "environment_side",
        "environment_guid",
        "owner: the row's parent owns its own rows",
    ),
    (
        "phoneme_grapheme",
        "phoneme_guid",
        "owner: the row's parent owns its own rows",
    ),
    (
        "boundary_grapheme",
        "boundary_guid",
        "owner: the row's parent owns its own rows",
    ),
    (
        "adhoc_group_text",
        "group_guid",
        "owner: the row's parent owns its own rows",
    ),
    (
        "adhoc_group_member",
        "group_guid",
        "owner: a group owns its members",
    ),
    (
        "adhoc_group_member",
        "member_guid",
        "groups are not read by any compiler path; members are not statements",
    ),
    (
        "phoneme_set",
        "guid",
        "identity of the phoneme-set container, the source GUID of a character table",
    ),
    (
        "compiled_mapping",
        "source_guid",
        "compiled source identity; an allomorph source's segments are published through form_segment",
    ),
    (
        "compiled_allomorph_order",
        "source_entry_guid",
        "compiled order of sources already published through their own references",
    ),
    (
        "compiled_allomorph_order",
        "source_msa_guid",
        "compiled order of sources already published through their own references",
    ),
    (
        "compiled_allomorph_order",
        "source_allomorph_guid",
        "compiled order of sources already published through their own references",
    ),
    (
        "natural_class_effective_member",
        "natural_class_guid",
        "owner: a class owns its effective members",
    ),
    (
        "stats_object_source",
        "source_guid",
        "frozen-run provenance, not a statement reference",
    ),
    (
        "stats_allomorph_source",
        "source_allomorph_guid",
        "frozen-run provenance, not a statement reference",
    ),
    (
        "conversion_item",
        "subject_guid",
        "import and compile provenance records every object, used or not",
    ),
    (
        "conversion_issue",
        "source_guid",
        "import and compile provenance records every object, used or not",
    ),
    (
        "load_fact",
        "subject_guid",
        "import and compile provenance records every object, used or not",
    ),
    (
        "category",
        "parent_guid",
        "tree link: a child category is used through its own references",
    ),
    (
        "inflection_class",
        "owner_category_guid",
        "owner: a class belongs to a category",
    ),
    (
        "inflection_class",
        "parent_guid",
        "containment: a child is used through its own references and through via_ancestor rows",
    ),
    (
        "affix_slot",
        "category_guid",
        "owner: a category lists its slots",
    ),
    (
        "affix_template",
        "category_guid",
        "owner: the category's template reference is published from the category",
    ),
    (
        "template_slot",
        "template_guid",
        "owner: a template owns its slot order",
    ),
    (
        "allomorph",
        "entry_guid",
        "owner: an entry owns its allomorphs",
    ),
    (
        "allomorph_gate",
        "allomorph_guid",
        "owner: an allomorph owns its gates",
    ),
    (
        "allomorph_environment",
        "allomorph_guid",
        "owner: an allomorph owns its environment edges",
    ),
    (
        "affix_process_output",
        "allomorph_guid",
        "owner: a process owns its output steps",
    ),
    ("msa", "entry_guid", "owner: an entry owns its MSAs"),
    (
        "msa_category",
        "msa_guid",
        "owner: an MSA owns its category links",
    ),
    ("msa_slot", "msa_guid", "owner: an MSA owns its slot links"),
    (
        "msa_inflection_class",
        "msa_guid",
        "owner: an MSA owns its class link",
    ),
    (
        "msa_stem_name",
        "msa_guid",
        "owner: an MSA owns its stem-name link",
    ),
    (
        "msa_exception_feature",
        "msa_guid",
        "owner: an MSA owns its exception links",
    ),
    ("sense", "entry_guid", "owner: an entry owns its senses"),
    (
        "entry_ref",
        "entry_guid",
        "owner: the entry that holds the entry ref",
    ),
    (
        "entry_ref",
        "ref_guid",
        "identity of the ref; its counts are published",
    ),
    (
        "entry_variant",
        "variant_entry_guid",
        "owner: the entry that holds the variant link",
    ),
    (
        "entry_variant",
        "ref_guid",
        "identity of the link; its components and types are published",
    ),
    (
        "entry_variant_type",
        "ref_guid",
        "identity of the link; its types are published",
    ),
    (
        "adhoc_other",
        "prohibition_guid",
        "owner: a prohibition owns its other targets",
    ),
    (
        "stem_name",
        "category_guid",
        "owner: a category lists its stem names",
    ),
    (
        "feature",
        "feature_type_guid",
        "the feature type is read by no compiler path",
    ),
    (
        "feature_value",
        "feature_guid",
        "owner: a feature owns its values",
    ),
    (
        "feature_structure",
        "owner_guid",
        "owner: the referencing row publishes the owner's references",
    ),
    (
        "category_feature",
        "category_guid",
        "owner: a category lists its inflectable features",
    ),
    (
        "natural_class_member",
        "natural_class_guid",
        "owner: a class owns its members",
    ),
    (
        "environment_side_member",
        "environment_guid",
        "owner: an environment owns its side members",
    ),
    (
        "environment_natural_class",
        "environment_guid",
        "owner: an environment owns its class tokens",
    ),
    (
        "environment_usage",
        "allomorph_guid",
        "owner: an allomorph owns its environment edges",
    ),
    (
        "environment_usage",
        "resolved_environment_guid",
        "copy of environment_guid when the edge resolved",
    ),
    (
        "phonological_rule_variable",
        "rule_guid",
        "owner: a rule owns its variables",
    ),
    (
        "rewrite_rhs_pos",
        "rule_guid",
        "owner: a rule owns its right-hand sides",
    ),
    (
        "rewrite_rhs_rule_feature",
        "rule_guid",
        "owner: a rule owns its right-hand sides",
    ),
    (
        "compound_rule_side",
        "rule_guid",
        "owner: a compound rule owns its sides",
    ),
    (
        "compound_rule_exception_feature",
        "rule_guid",
        "owner: a compound rule owns its exceptions",
    ),
    (
        "lex_entry_infl_type_slot",
        "infl_type_guid",
        "owner: an inflection type owns its slot order",
    ),
    (
        "source_object",
        "raw_guid",
        "the importer's spelling, kept for provenance",
    ),
    (
        "source_object",
        "canonical_guid",
        "provenance identity of a source object",
    ),
];

pub fn text_column(db: &Connection, sql: &str) -> Vec<String> {
    db.prepare(sql)
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// A snapshot in which every GUID-bearing column outside `EXEMPT_GUID_COLUMNS` holds at least one row.
pub fn reference_snapshot() -> Snapshot {
    let mut source = environment_snapshot();
    source.feature_systems.morphosyntactic.closed_features = vec![ClosedFeature {
        guid: MS_NUMBER.into(),
        name: "Number".into(),
        abbreviation: "num".into(),
        values: vec![
            FeatureValueSymbol {
                guid: MS_SINGULAR.into(),
                name: "singular".into(),
                abbreviation: "sg".into(),
                catalog_source_id: None,
                gloss_abbreviation: String::new(),
            },
            FeatureValueSymbol {
                guid: MS_PLURAL.into(),
                name: "plural".into(),
                abbreviation: "pl".into(),
                catalog_source_id: None,
                gloss_abbreviation: String::new(),
            },
        ],
        catalog_source_id: None,
        gloss_abbreviation: String::new(),
    }];
    source.morphology.exception_features = vec![ExceptionFeature {
        guid: COMPOUND_EXCEPTION.into(),
        name: "Exception".into(),
        abbreviation: "exc".into(),
    }];
    source.morphology.lex_entry_infl_types = vec![infl_type(
        vec![SLOT.into()],
        Some(closed_structure(MS_NUMBER, MS_SINGULAR)),
    )];
    let pos = &mut source.morphology.parts_of_speech[0];
    pos.inflection_classes = vec![InflectionClass {
        guid: INFL_CLASS.into(),
        name: "Class".into(),
        abbreviation: "cls".into(),
        children: vec![InflectionClass {
            guid: INFL_CLASS_CHILD.into(),
            name: "Child class".into(),
            abbreviation: "child".into(),
            children: Vec::new(),
        }],
    }];
    pos.default_inflection_class = Some(INFL_CLASS.into());
    pos.inflectable_features = vec![MS_NUMBER.into()];
    pos.stem_names = vec![StemName {
        guid: STEM_NAME.into(),
        name: "Region".into(),
        abbreviation: None,
        regions: vec![closed_structure(MS_NUMBER, MS_SINGULAR)],
    }];
    pos.affix_slots.push(AffixSlot {
        guid: SLOT_PREFIX.into(),
        name: "Prefix".into(),
        optional: true,
    });
    pos.affix_templates[0].prefix_slots = vec![SLOT_PREFIX.into()];
    pos.affix_templates.push(AffixTemplate {
        guid: TEMPLATE_DISABLED.into(),
        name: "Disabled template".into(),
        disabled: true,
        prefix_slots: Vec::new(),
        suffix_slots: vec![SLOT_PREFIX.into()],
        is_final: false,
    });
    allomorph_mut(&mut source, ALLO_ROOT).inflection_classes = vec![INFL_CLASS.into()];
    allomorph_mut(&mut source, ALLO_ROOT).stem_name = Some(STEM_NAME.into());
    allomorph_mut(&mut source, ALLO_SUFFIX).ms_env_part_of_speech = Some(POS.into());
    allomorph_mut(&mut source, ALLO_SUFFIX).ms_env_features =
        Some(closed_structure(MS_NUMBER, MS_PLURAL));
    source.phonology.environments.push(Environment {
        guid: ENV_BOUNDARY.into(),
        name: "Boundary position".into(),
        representation: "/_+".into(),
    });
    allomorph_mut(&mut source, ALLO_SUFFIX)
        .positions
        .push(ENV_BOUNDARY.into());
    entry_mut(&mut source, ENTRY_SUFFIX)
        .allomorphs
        .push(Allomorph {
            process: Some(AffixProcess {
                input: vec![
                    PhonContext::NaturalClass {
                        natural_class: NC_C.into(),
                        plus_variables: Vec::new(),
                        minus_variables: Vec::new(),
                    },
                    PhonContext::Variable,
                ],
                output: vec![
                    RuleMapping::InsertNaturalClass {
                        natural_class: NC_VOICED.into(),
                    },
                    RuleMapping::CopyFromInput { part: 2 },
                ],
            }),
            ..allomorph(PROCESS_NC_ALLO, MorphType::Suffix, "")
        });
    source.lexicon.entries[1].msas = vec![Msa::Stem {
        guid: MSA_ROOT_TWO.into(),
        part_of_speech: Some(POS.into()),
        inflection_class: Some(INFL_CLASS.into()),
        features: Some(closed_structure(MS_NUMBER, MS_SINGULAR)),
        exception_features: vec![COMPOUND_EXCEPTION.into()],
        from_parts_of_speech: vec![POS.into()],
        slots: vec![SLOT_PREFIX.into()],
    }];
    source.lexicon.entries[1].entry_refs = vec![EntryRef::Variant {
        ref_type: RefType::Variant,
        guid: REFERENCE_VARIANT_LINK.into(),
        component_lexemes: vec![ENTRY_ROOT.into(), SENSE_ROOT.into()],
        variant_entry_types: vec![INFL_TYPE.into(), VARIANT_TYPE.into()],
    }];
    entry_mut(&mut source, ENTRY_SUFFIX)
        .msas
        .push(Msa::Derivational {
            guid: MSA_DERIVATIONAL.into(),
            from_part_of_speech: Some(POS.into()),
            to_part_of_speech: Some(POS_VERB.into()),
            from_features: Some(closed_structure(MS_NUMBER, MS_SINGULAR)),
            to_features: None,
            from_inflection_class: Some(INFL_CLASS.into()),
            to_inflection_class: None,
            from_exception_features: vec![COMPOUND_EXCEPTION.into()],
            to_exception_features: Vec::new(),
            from_stem_name: Some(STEM_NAME.into()),
        });
    // A source boundary marker inside a root's form puts a boundary GUID into its compiled shape.
    source.phonology.boundary_markers.push(BoundaryMarker {
        guid: REFERENCE_CLITIC_BOUNDARY.into(),
        name: "Clitic boundary".into(),
        representations: vec![ws("qaa", "=")],
    });
    allomorph_mut(&mut source, ALLO_ROOT_TWO).forms = vec![ws("qaa", "su=ma")];
    // An infix lexeme with no slot is rejected by the compiler, so its MSA is an unloaded owner.
    source.lexicon.entries.push(entry(
        ENTRY_INFIX,
        SENSE_INFIX,
        allomorph(ALLO_INFIX, MorphType::Infix, "ku"),
        Msa::Inflectional {
            guid: MSA_INFIX.into(),
            part_of_speech: Some(POS.into()),
            slots: Vec::new(),
            features: None,
            exception_features: Vec::new(),
        },
        "infix",
    ));
    source.morphology.compound_rules = vec![
        CompoundRule::Endocentric {
            guid: COMPOUND_ENDO.into(),
            name: "Endo rule".into(),
            disabled: false,
            head_last: true,
            left: CompoundConstituentRequirement {
                part_of_speech: Some(POS.into()),
                exception_features: vec![COMPOUND_EXCEPTION.into()],
                features: None,
            },
            right: CompoundConstituentRequirement {
                part_of_speech: Some(POS_VERB.into()),
                exception_features: Vec::new(),
                features: None,
            },
            overriding: CompoundOutcome {
                part_of_speech: Some(POS.into()),
                inflection_class: Some(INFL_CLASS.into()),
            },
        },
        CompoundRule::Exocentric {
            guid: COMPOUND_EXO.into(),
            name: "Exo rule".into(),
            disabled: true,
            left: Default::default(),
            right: Default::default(),
            to: CompoundOutcome {
                part_of_speech: Some(POS.into()),
                inflection_class: None,
            },
        },
    ];
    source.phonology.feature_constraints = vec![FeatureConstraint {
        guid: FC_VOICE.into(),
        feature: FEATURE_VOICE.into(),
    }];
    source
        .phonology
        .natural_classes
        .push(NaturalClass::Features {
            guid: NC_FEATURES.into(),
            name: "Voiced".into(),
            display_name: None,
            features: closed_structure(FEATURE_VOICE, VALUE_PLUS),
        });
    let Some(PhonologicalRule::Rewrite(rule)) = source.phonology.rules.last_mut() else {
        panic!("environment snapshot ends with the rewrite rule");
    };
    rule.feature_constraint_variables = vec![FC_VOICE.into()];
    let rhs = &mut rule.right_hand_sides[0];
    rhs.right_context = Some(PhonContext::Sequence {
        members: vec![
            PhonContext::NaturalClass {
                natural_class: NC_VOICED.into(),
                plus_variables: vec![FC_VOICE.into()],
                minus_variables: Vec::new(),
            },
            PhonContext::Boundary {
                marker: BOUNDARY_PLUS.into(),
            },
        ],
    });
    rhs.required_parts_of_speech = vec![POS.into()];
    rhs.required_rule_features = vec![
        INFL_CLASS.into(),
        COMPOUND_EXCEPTION.into(),
        VALUE_PLUS.into(),
        REFERENCE_DANGLING_FEATURE.into(),
    ];
    rhs.excluded_rule_features = vec![VALUE_MINUS.into()];
    source
}

pub fn closed_structure(feature: &str, value: &str) -> FeatureStructure {
    FeatureStructure {
        values: vec![FeatureValue {
            feature: feature.into(),
            value: FeatureValueKind::Closed {
                value: value.into(),
            },
        }],
    }
}

pub const CATEGORY_CHILD: &str = "00000000-0000-0000-0000-0000000000c1";

pub const CATEGORY_GRANDCHILD: &str = "00000000-0000-0000-0000-0000000000c2";

pub const CLASS_ROOT: &str = "00000000-0000-0000-0000-0000000000c3";

pub const CLASS_MID: &str = "00000000-0000-0000-0000-0000000000c4";

pub const CLASS_LEAF: &str = "00000000-0000-0000-0000-0000000000c5";

pub fn closure_snapshot() -> Snapshot {
    let mut source = snapshot();
    let empty_category = |guid: &str, name: &str| PartOfSpeech {
        guid: guid.into(),
        name: name.into(),
        abbreviation: name.chars().take(2).collect(),
        children: Vec::new(),
        inflection_classes: Vec::new(),
        default_inflection_class: None,
        inflectable_features: Vec::new(),
        stem_names: Vec::new(),
        affix_slots: Vec::new(),
        catalog_source_id: None,
        affix_templates: Vec::new(),
    };
    let mut child = empty_category(CATEGORY_CHILD, "Child");
    child
        .children
        .push(empty_category(CATEGORY_GRANDCHILD, "Grandchild"));
    let pos = &mut source.morphology.parts_of_speech[0];
    pos.children.push(child);
    pos.inflection_classes = vec![InflectionClass {
        guid: CLASS_ROOT.into(),
        name: "Root class".into(),
        abbreviation: "R".into(),
        children: vec![InflectionClass {
            guid: CLASS_MID.into(),
            name: "Mid class".into(),
            abbreviation: "M".into(),
            children: vec![InflectionClass {
                guid: CLASS_LEAF.into(),
                name: "Leaf class".into(),
                abbreviation: "L".into(),
                children: Vec::new(),
            }],
        }],
    }];
    source
}
