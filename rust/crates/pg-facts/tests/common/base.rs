use pg_facts::{FactsError, ProducerIdentity};
use pg_snapshot::feature::FeatureSystems;
use pg_snapshot::lexicon::{Allomorph, LexEntry, Lexicon, Msa, Sense};
use pg_snapshot::morphology::{
    AdhocProhibition, Adjacency, AffixSlot, AffixTemplate, MorphType, Morphology, PartOfSpeech,
};
use pg_snapshot::phonology::{BoundaryMarker, Phoneme, Phonology};
use pg_snapshot::project::Project;
use pg_snapshot::{Snapshot, WsForm};
use std::path::Path;

pub const POS: &str = "00000000-0000-0000-0000-000000000001";

pub const SLOT: &str = "00000000-0000-0000-0000-000000000002";

pub const TEMPLATE: &str = "00000000-0000-0000-0000-000000000003";

pub const SLOT_TWO: &str = "00000000-0000-0000-0000-000000000004";

pub const SLOT_EMPTY: &str = "00000000-0000-0000-0000-000000000006";

pub const TEMPLATE_DISABLED: &str = "00000000-0000-0000-0000-000000000007";

pub const ENTRY_ROOT: &str = "00000000-0000-0000-0000-000000000010";

pub const ENTRY_ROOT_TWO: &str = "00000000-0000-0000-0000-000000000011";

pub const ENTRY_SUFFIX: &str = "00000000-0000-0000-0000-000000000012";

pub const SENSE_ROOT: &str = "00000000-0000-0000-0000-000000000013";

pub const SENSE_ROOT_TWO: &str = "00000000-0000-0000-0000-000000000014";

pub const SENSE_SUFFIX: &str = "00000000-0000-0000-0000-000000000015";

pub const MSA_ROOT: &str = "00000000-0000-0000-0000-000000000020";

pub const MSA_ROOT_TWO: &str = "00000000-0000-0000-0000-000000000021";

pub const MSA_SUFFIX: &str = "00000000-0000-0000-0000-000000000022";

pub const MSA_UNSLOTTED: &str = "00000000-0000-0000-0000-000000000023";

pub const ALLO_ROOT: &str = "00000000-0000-0000-0000-000000000030";

pub const ALLO_ROOT_TWO: &str = "00000000-0000-0000-0000-000000000031";

pub const ALLO_SUFFIX: &str = "00000000-0000-0000-0000-000000000032";

pub const ALLO_ROOT_ALT: &str = "00000000-0000-0000-0000-000000000033";

pub const POS_VERB: &str = "00000000-0000-0000-0000-000000000050";

pub const T2_SLOT_CLASS: &str = "00000000-0000-0000-0000-000000000051";

pub const T2_SLOT_NUMBER: &str = "00000000-0000-0000-0000-000000000052";

pub const T2_SLOT_CASE: &str = "00000000-0000-0000-0000-000000000053";

pub const T2_SLOT_TENSE: &str = "00000000-0000-0000-0000-000000000054";

pub const T2_SLOT_PERSON: &str = "00000000-0000-0000-0000-000000000055";

pub const T2_TEMPLATE_NOUN: &str = "00000000-0000-0000-0000-000000000056";

pub const T2_TEMPLATE_VERB: &str = "00000000-0000-0000-0000-000000000057";

pub const T2_ENTRY_NOUN_ROOT: &str = "00000000-0000-0000-0000-000000000058";

pub const T2_ENTRY_VERB_ROOT: &str = "00000000-0000-0000-0000-000000000059";

pub const T2_ENTRY_CLASS: &str = "00000000-0000-0000-0000-000000000060";

pub const T2_ENTRY_NUMBER: &str = "00000000-0000-0000-0000-000000000061";

pub const T2_ENTRY_CASE: &str = "00000000-0000-0000-0000-000000000062";

pub const T2_ENTRY_TENSE: &str = "00000000-0000-0000-0000-000000000063";

pub const T2_ENTRY_PERSON: &str = "00000000-0000-0000-0000-000000000064";

pub const T2_MSA_CLASS: &str = "00000000-0000-0000-0000-000000000065";

pub const T2_MSA_NUMBER: &str = "00000000-0000-0000-0000-000000000066";

pub const T2_MSA_CASE: &str = "00000000-0000-0000-0000-000000000067";

pub const T2_MSA_TENSE: &str = "00000000-0000-0000-0000-000000000068";

pub const T2_MSA_PERSON: &str = "00000000-0000-0000-0000-000000000069";

pub const T2_ALLO_CLASS_A: &str = "00000000-0000-0000-0000-000000000070";

pub const T2_ALLO_CLASS_B: &str = "00000000-0000-0000-0000-000000000071";

pub const T2_ALLO_NUMBER: &str = "00000000-0000-0000-0000-000000000072";

pub const T2_ALLO_CASE: &str = "00000000-0000-0000-0000-000000000073";

pub const T2_ALLO_TENSE_VOWEL: &str = "00000000-0000-0000-0000-000000000074";

pub const T2_ALLO_TENSE_CONSONANT: &str = "00000000-0000-0000-0000-000000000075";

pub const T2_ALLO_PERSON: &str = "00000000-0000-0000-0000-000000000076";

pub const PROHIBITION_MORPHEME: &str = "00000000-0000-0000-0000-000000000040";

pub const PROHIBITION_ALLOMORPH: &str = "00000000-0000-0000-0000-000000000041";

pub const PROHIBITION_DISABLED: &str = "00000000-0000-0000-0000-000000000042";

pub const PROHIBITION_COMPACTED_TARGET: &str = "00000000-0000-0000-0000-00000000004a";

pub const ENTRY_ORPHAN: &str = "00000000-0000-0000-0000-00000000004b";

pub const SENSE_ORPHAN: &str = "00000000-0000-0000-0000-00000000004c";

pub const MSA_ORPHAN: &str = "00000000-0000-0000-0000-00000000004d";

pub const ALLO_ORPHAN: &str = "00000000-0000-0000-0000-00000000004e";

pub const ENV_VALID: &str = "00000000-0000-0000-0000-000000000090";

pub const ENV_REPEAT: &str = "00000000-0000-0000-0000-000000000091";

pub const ENV_INVALID: &str = "00000000-0000-0000-0000-000000000092";

pub const ENV_UNUSED: &str = "00000000-0000-0000-0000-000000000093";

pub const ENV_RIGHT_ANCHOR: &str = "00000000-0000-0000-0000-000000000100";

pub const NC_C: &str = "00000000-0000-0000-0000-000000000095";

pub const NC_C_DUP: &str = "00000000-0000-0000-0000-000000000096";

pub const NC_VOICED: &str = "00000000-0000-0000-0000-000000000097";

pub const FEATURE_VOICE: &str = "00000000-0000-0000-0000-000000000098";

pub const VALUE_PLUS: &str = "00000000-0000-0000-0000-000000000099";

pub const VALUE_MINUS: &str = "00000000-0000-0000-0000-00000000009a";

pub const RULE_REWRITE: &str = "00000000-0000-0000-0000-00000000009f";

pub fn ws(ws: &str, form: &str) -> WsForm {
    WsForm {
        ws: ws.into(),
        form: form.into(),
    }
}

pub fn allomorph(guid: &str, morph_type: MorphType, form: &str) -> Allomorph {
    Allomorph {
        guid: guid.into(),
        morph_type,
        is_abstract: false,
        forms: vec![ws("qaa", form)],
        environments: Vec::new(),
        positions: Vec::new(),
        stem_name: None,
        inflection_classes: Vec::new(),
        ms_env_features: None,
        ms_env_part_of_speech: None,
        process: None,
    }
}

pub fn entry(guid: &str, sense_guid: &str, allo: Allomorph, msa: Msa, gloss: &str) -> LexEntry {
    let msa_guid = msa.guid().to_string();
    LexEntry {
        guid: guid.into(),
        citation_form: Vec::new(),
        lexeme_morph_type: allo.morph_type,
        allomorphs: vec![allo],
        msas: vec![msa],
        senses: vec![Sense {
            guid: sense_guid.into(),
            gloss: vec![ws("en", gloss)],
            definition: Vec::new(),
            msa: Some(msa_guid),
        }],
        entry_refs: Vec::new(),
    }
}

pub fn snapshot() -> Snapshot {
    let pos = PartOfSpeech {
        guid: POS.into(),
        name: "Noun".into(),
        abbreviation: "n".into(),
        children: Vec::new(),
        inflection_classes: Vec::new(),
        default_inflection_class: None,
        inflectable_features: Vec::new(),
        stem_names: Vec::new(),
        affix_slots: vec![AffixSlot {
            guid: SLOT.into(),
            name: "Plural".into(),
            optional: false,
        }],
        catalog_source_id: None,
        affix_templates: vec![AffixTemplate {
            guid: TEMPLATE.into(),
            name: "Noun template".into(),
            disabled: false,
            prefix_slots: Vec::new(),
            suffix_slots: vec![SLOT.into()],
            is_final: true,
        }],
    };
    let root_msa = Msa::Stem {
        guid: MSA_ROOT.into(),
        part_of_speech: Some(POS.into()),
        inflection_class: None,
        features: None,
        exception_features: Vec::new(),
        from_parts_of_speech: Vec::new(),
        slots: Vec::new(),
    };
    let root_two_msa = Msa::Stem {
        guid: MSA_ROOT_TWO.into(),
        part_of_speech: Some(POS.into()),
        inflection_class: None,
        features: None,
        exception_features: Vec::new(),
        from_parts_of_speech: Vec::new(),
        slots: Vec::new(),
    };
    let suffix_msa = Msa::Inflectional {
        guid: MSA_SUFFIX.into(),
        part_of_speech: Some(POS.into()),
        slots: vec![SLOT.into()],
        features: None,
        exception_features: Vec::new(),
    };
    let unslotted_msa = Msa::Inflectional {
        guid: MSA_UNSLOTTED.into(),
        part_of_speech: Some(POS.into()),
        slots: Vec::new(),
        features: None,
        exception_features: Vec::new(),
    };
    let mut suffix_entry = entry(
        ENTRY_SUFFIX,
        SENSE_SUFFIX,
        allomorph(ALLO_SUFFIX, MorphType::Suffix, "ta"),
        suffix_msa,
        "plural",
    );
    suffix_entry.msas.push(unslotted_msa);
    let mut root_entry = entry(
        ENTRY_ROOT,
        SENSE_ROOT,
        allomorph(ALLO_ROOT, MorphType::Root, "kuma"),
        root_msa,
        "root one",
    );
    root_entry.citation_form = vec![ws("qaa", "kuma")];
    let mut morphology = Morphology {
        parts_of_speech: vec![pos],
        adhoc_prohibitions: vec![
            AdhocProhibition::Morpheme {
                guid: PROHIBITION_MORPHEME.into(),
                disabled: false,
                primary: MSA_ROOT.into(),
                others: vec![MSA_ROOT_TWO.into(), MSA_SUFFIX.into()],
                adjacency: Adjacency::SomewhereToRight,
            },
            AdhocProhibition::Allomorph {
                guid: PROHIBITION_ALLOMORPH.into(),
                disabled: false,
                primary: ALLO_ROOT.into(),
                others: vec![ALLO_ROOT_TWO.into(), ALLO_SUFFIX.into()],
                adjacency: Adjacency::AdjacentToLeft,
            },
            AdhocProhibition::Morpheme {
                guid: PROHIBITION_DISABLED.into(),
                disabled: true,
                primary: MSA_ROOT.into(),
                others: Vec::new(),
                adjacency: Adjacency::Anywhere,
            },
        ],
        ..Morphology::default()
    };
    morphology.parser_parameters.active_parser = pg_snapshot::ActiveParser::Hc;

    Snapshot::new(
        Project {
            name: "Facts fixture".into(),
            vernacular_writing_systems: vec!["qaa".into()],
            analysis_writing_systems: vec!["en".into()],
            exemplar_characters: Vec::new(),
            writing_systems: Vec::new(),
        },
        FeatureSystems::default(),
        Phonology {
            phonemes: ["k", "u", "m", "a", "s", "t"]
                .into_iter()
                .enumerate()
                .map(|(i, rep)| Phoneme {
                    guid: format!("00000000-0000-0000-0000-0000000001{:02}", i + 1),
                    name: rep.into(),
                    representations: vec![ws("qaa", rep)],
                    features: None,
                    basic_ipa_symbol: None,
                })
                .collect(),
            boundary_markers: vec![BoundaryMarker {
                guid: "00000000-0000-0000-0000-000000000109".into(),
                name: "Morpheme boundary".into(),
                representations: vec![ws("qaa", "+")],
            }],
            ..Phonology::default()
        },
        morphology,
        Lexicon {
            msa_equality: Some(Vec::new()),
            homograph_numbers: Default::default(),
            missing_lexeme_forms: Default::default(),
            entries: vec![
                root_entry,
                entry(
                    ENTRY_ROOT_TWO,
                    SENSE_ROOT_TWO,
                    allomorph(ALLO_ROOT_TWO, MorphType::Root, "suma"),
                    root_two_msa,
                    "root two",
                ),
                suffix_entry,
            ],
        },
    )
}

pub fn context() -> &'static [u8] {
    br#"{"schema":"pangloss.facts-context","schemaVersion":1,"baselineToken":{"id":"baseline-1"},"inputKind":"baseline","dryRunDigest":null}"#
}

pub fn producer() -> ProducerIdentity<'static> {
    ProducerIdentity {
        compiler_version: "0.6.1",
        source_revision: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        build_identity: "pangloss/0.6.1+aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
    }
}

pub fn build(
    path: &Path,
    source: &[u8],
    context: &[u8],
) -> Result<pg_facts::FactsResult, FactsError> {
    pg_facts::write_facts(source, context, path, producer())
}
