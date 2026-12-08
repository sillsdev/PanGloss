use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use pg_facts::{FactsError, ProducerIdentity};
use pg_snapshot::feature::{
    ClosedFeature, FeatureStructure, FeatureSystems, FeatureValue, FeatureValueKind,
    FeatureValueSymbol,
};
use pg_snapshot::lexicon::{
    AffixProcess, Allomorph, EntryRef, LexEntry, Lexicon, Msa, RefType, RuleMapping, Sense,
};
use pg_snapshot::morphology::{
    AdhocProhibition, Adjacency, AffixSlot, AffixTemplate, CompoundConstituentRequirement,
    CompoundOutcome, CompoundRule, CompoundRuleMaxApplications, ExceptionFeature, InflectionClass,
    LexEntryInflType, MorphType, Morphology, PartOfSpeech, StemName,
};
use pg_snapshot::phonology::{
    BoundaryMarker, Environment, FeatureConstraint, NaturalClass, PhonContext, Phoneme,
    PhonologicalRule, Phonology, RewriteRhs, RewriteRule, RuleDirection,
};
use pg_snapshot::project::Project;
use pg_snapshot::{Snapshot, WsForm};
use pg_stats::{
    FactRecord, IdentityQuality, ObjectKind, RunMetadata, StatsCache, StructuralLocator,
    WordRecord, WorkCap,
};
use rusqlite::Connection;

const POS: &str = "00000000-0000-0000-0000-000000000001";
const SLOT: &str = "00000000-0000-0000-0000-000000000002";
const TEMPLATE: &str = "00000000-0000-0000-0000-000000000003";
const SLOT_TWO: &str = "00000000-0000-0000-0000-000000000004";
const SLOT_THREE: &str = "00000000-0000-0000-0000-000000000005";
const SLOT_EMPTY: &str = "00000000-0000-0000-0000-000000000006";
const TEMPLATE_DISABLED: &str = "00000000-0000-0000-0000-000000000007";
const TEMPLATE_EMPTY: &str = "00000000-0000-0000-0000-000000000008";
const TEMPLATE_NO_RULES: &str = "00000000-0000-0000-0000-000000000009";
const TEMPLATE_SHARED: &str = "00000000-0000-0000-0000-000000000016";
const ENTRY_ROOT: &str = "00000000-0000-0000-0000-000000000010";
const ENTRY_ROOT_TWO: &str = "00000000-0000-0000-0000-000000000011";
const ENTRY_SUFFIX: &str = "00000000-0000-0000-0000-000000000012";
const SENSE_ROOT: &str = "00000000-0000-0000-0000-000000000013";
const SENSE_ROOT_TWO: &str = "00000000-0000-0000-0000-000000000014";
const SENSE_SUFFIX: &str = "00000000-0000-0000-0000-000000000015";
const MSA_ROOT: &str = "00000000-0000-0000-0000-000000000020";
const MSA_ROOT_TWO: &str = "00000000-0000-0000-0000-000000000021";
const MSA_SUFFIX: &str = "00000000-0000-0000-0000-000000000022";
const MSA_UNSLOTTED: &str = "00000000-0000-0000-0000-000000000023";
const ALLO_ROOT: &str = "00000000-0000-0000-0000-000000000030";
const ALLO_ROOT_TWO: &str = "00000000-0000-0000-0000-000000000031";
const ALLO_SUFFIX: &str = "00000000-0000-0000-0000-000000000032";
const ALLO_ROOT_ALT: &str = "00000000-0000-0000-0000-000000000033";
const ALLO_ROOT_ABSTRACT: &str = "00000000-0000-0000-0000-000000000034";
const ALLO_ROOT_EMPTY: &str = "00000000-0000-0000-0000-000000000035";
const ENTRY_CIRCUMFIX: &str = "00000000-0000-0000-0000-0000000000a1";
const MSA_CIRCUMFIX: &str = "00000000-0000-0000-0000-0000000000a2";
const ALLO_CIRCUMFIX_PREFIX: &str = "00000000-0000-0000-0000-0000000000a3";
const ALLO_CIRCUMFIX_SUFFIX: &str = "00000000-0000-0000-0000-0000000000a4";
const COMPOUND_RULE: &str = "00000000-0000-0000-0000-0000000000a5";
const POS_VERB: &str = "00000000-0000-0000-0000-000000000050";
const T2_SLOT_CLASS: &str = "00000000-0000-0000-0000-000000000051";
const T2_SLOT_NUMBER: &str = "00000000-0000-0000-0000-000000000052";
const T2_SLOT_CASE: &str = "00000000-0000-0000-0000-000000000053";
const T2_SLOT_TENSE: &str = "00000000-0000-0000-0000-000000000054";
const T2_SLOT_PERSON: &str = "00000000-0000-0000-0000-000000000055";
const T2_TEMPLATE_NOUN: &str = "00000000-0000-0000-0000-000000000056";
const T2_TEMPLATE_VERB: &str = "00000000-0000-0000-0000-000000000057";
const T2_ENTRY_NOUN_ROOT: &str = "00000000-0000-0000-0000-000000000058";
const T2_ENTRY_VERB_ROOT: &str = "00000000-0000-0000-0000-000000000059";
const T2_ENTRY_CLASS: &str = "00000000-0000-0000-0000-000000000060";
const T2_ENTRY_NUMBER: &str = "00000000-0000-0000-0000-000000000061";
const T2_ENTRY_CASE: &str = "00000000-0000-0000-0000-000000000062";
const T2_ENTRY_TENSE: &str = "00000000-0000-0000-0000-000000000063";
const T2_ENTRY_PERSON: &str = "00000000-0000-0000-0000-000000000064";
const T2_MSA_CLASS: &str = "00000000-0000-0000-0000-000000000065";
const T2_MSA_NUMBER: &str = "00000000-0000-0000-0000-000000000066";
const T2_MSA_CASE: &str = "00000000-0000-0000-0000-000000000067";
const T2_MSA_TENSE: &str = "00000000-0000-0000-0000-000000000068";
const T2_MSA_PERSON: &str = "00000000-0000-0000-0000-000000000069";
const T2_ALLO_CLASS_A: &str = "00000000-0000-0000-0000-000000000070";
const T2_ALLO_CLASS_B: &str = "00000000-0000-0000-0000-000000000071";
const T2_ALLO_NUMBER: &str = "00000000-0000-0000-0000-000000000072";
const T2_ALLO_CASE: &str = "00000000-0000-0000-0000-000000000073";
const T2_ALLO_TENSE_VOWEL: &str = "00000000-0000-0000-0000-000000000074";
const T2_ALLO_TENSE_CONSONANT: &str = "00000000-0000-0000-0000-000000000075";
const T2_ALLO_PERSON: &str = "00000000-0000-0000-0000-000000000076";
const PROHIBITION_MORPHEME: &str = "00000000-0000-0000-0000-000000000040";
const PROHIBITION_ALLOMORPH: &str = "00000000-0000-0000-0000-000000000041";
const PROHIBITION_DISABLED: &str = "00000000-0000-0000-0000-000000000042";
const PROHIBITION_COMPACTED_TARGET: &str = "00000000-0000-0000-0000-00000000004a";
const ENTRY_ORPHAN: &str = "00000000-0000-0000-0000-00000000004b";
const SENSE_ORPHAN: &str = "00000000-0000-0000-0000-00000000004c";
const MSA_ORPHAN: &str = "00000000-0000-0000-0000-00000000004d";
const ALLO_ORPHAN: &str = "00000000-0000-0000-0000-00000000004e";
const ENV_VALID: &str = "00000000-0000-0000-0000-000000000090";
const ENV_REPEAT: &str = "00000000-0000-0000-0000-000000000091";
const ENV_INVALID: &str = "00000000-0000-0000-0000-000000000092";
const ENV_UNUSED: &str = "00000000-0000-0000-0000-000000000093";
const ENV_DANGLING: &str = "00000000-0000-0000-0000-000000000094";
const ENV_RIGHT_ANCHOR: &str = "00000000-0000-0000-0000-000000000100";
const NC_C: &str = "00000000-0000-0000-0000-000000000095";
const NC_C_DUP: &str = "00000000-0000-0000-0000-000000000096";
const NC_VOICED: &str = "00000000-0000-0000-0000-000000000097";
const FEATURE_VOICE: &str = "00000000-0000-0000-0000-000000000098";
const VALUE_PLUS: &str = "00000000-0000-0000-0000-000000000099";
const VALUE_MINUS: &str = "00000000-0000-0000-0000-00000000009a";
const ALLO_OWNER_REJECTED: &str = "00000000-0000-0000-0000-00000000009b";
const ENTRY_OWNER_REJECTED: &str = "00000000-0000-0000-0000-00000000009c";
const MSA_OWNER_REJECTED: &str = "00000000-0000-0000-0000-00000000009d";
const SENSE_OWNER_REJECTED: &str = "00000000-0000-0000-0000-00000000009e";
const RULE_REWRITE: &str = "00000000-0000-0000-0000-00000000009f";

fn ws(ws: &str, form: &str) -> WsForm {
    WsForm {
        ws: ws.into(),
        form: form.into(),
    }
}

fn allomorph(guid: &str, morph_type: MorphType, form: &str) -> Allomorph {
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

fn entry(guid: &str, sense_guid: &str, allo: Allomorph, msa: Msa, gloss: &str) -> LexEntry {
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

fn t2_snapshot() -> Snapshot {
    // Mirrors the T2 lomi gold's ordinary suffix slots and affix forms.
    let mut source = snapshot();
    let slots = |category_guid: &str, values: &[(&str, &str, bool)]| PartOfSpeech {
        guid: category_guid.into(),
        name: if category_guid == POS { "Noun" } else { "Verb" }.into(),
        abbreviation: if category_guid == POS { "n" } else { "v" }.into(),
        children: Vec::new(),
        inflection_classes: Vec::new(),
        default_inflection_class: None,
        inflectable_features: Vec::new(),
        stem_names: Vec::new(),
        affix_slots: values
            .iter()
            .map(|(guid, name, optional)| AffixSlot {
                guid: (*guid).into(),
                name: (*name).into(),
                optional: *optional,
            })
            .collect(),
        affix_templates: Vec::new(),
    };
    let mut noun = slots(
        POS,
        &[
            (T2_SLOT_CLASS, "Noun class", false),
            (T2_SLOT_NUMBER, "Number", true),
            (T2_SLOT_CASE, "Case", true),
        ],
    );
    noun.affix_templates.push(AffixTemplate {
        guid: T2_TEMPLATE_NOUN.into(),
        name: "Noun suffixes".into(),
        disabled: false,
        prefix_slots: Vec::new(),
        suffix_slots: vec![
            T2_SLOT_CLASS.into(),
            T2_SLOT_NUMBER.into(),
            T2_SLOT_CASE.into(),
        ],
        is_final: true,
    });
    let mut verb = slots(
        POS_VERB,
        &[
            (T2_SLOT_TENSE, "Tense", true),
            (T2_SLOT_PERSON, "Person", true),
        ],
    );
    verb.affix_templates.push(AffixTemplate {
        guid: T2_TEMPLATE_VERB.into(),
        name: "Verb suffixes".into(),
        disabled: false,
        prefix_slots: Vec::new(),
        suffix_slots: vec![T2_SLOT_TENSE.into(), T2_SLOT_PERSON.into()],
        is_final: true,
    });
    source.morphology.parts_of_speech = vec![noun, verb];
    source.morphology.adhoc_prohibitions.clear();

    let msa = |guid: &str, category: &str, slot: &str| Msa::Inflectional {
        guid: guid.into(),
        part_of_speech: Some(category.into()),
        slots: vec![slot.into()],
        features: None,
        exception_features: Vec::new(),
    };
    let mut class_marker = entry(
        T2_ENTRY_CLASS,
        "00000000-0000-0000-0000-000000000077",
        allomorph(T2_ALLO_CLASS_A, MorphType::Suffix, "na"),
        msa(T2_MSA_CLASS, POS, T2_SLOT_CLASS),
        "NCL",
    );
    class_marker
        .allomorphs
        .push(allomorph(T2_ALLO_CLASS_B, MorphType::Suffix, "ta"));
    let mut tense = entry(
        T2_ENTRY_TENSE,
        "00000000-0000-0000-0000-000000000078",
        allomorph(T2_ALLO_TENSE_VOWEL, MorphType::Suffix, "ka"),
        msa(T2_MSA_TENSE, POS_VERB, T2_SLOT_TENSE),
        "PST",
    );
    tense
        .allomorphs
        .push(allomorph(T2_ALLO_TENSE_CONSONANT, MorphType::Suffix, "uka"));
    source.lexicon.entries = vec![
        entry(
            T2_ENTRY_NOUN_ROOT,
            "00000000-0000-0000-0000-000000000079",
            allomorph(
                "00000000-0000-0000-0000-000000000080",
                MorphType::Root,
                "kuma",
            ),
            Msa::Stem {
                guid: "00000000-0000-0000-0000-000000000081".into(),
                part_of_speech: Some(POS.into()),
                inflection_class: None,
                features: None,
                exception_features: Vec::new(),
                from_parts_of_speech: Vec::new(),
                slots: Vec::new(),
            },
            "sandal",
        ),
        entry(
            T2_ENTRY_VERB_ROOT,
            "00000000-0000-0000-0000-000000000082",
            allomorph(
                "00000000-0000-0000-0000-000000000083",
                MorphType::Root,
                "aga",
            ),
            Msa::Stem {
                guid: "00000000-0000-0000-0000-000000000084".into(),
                part_of_speech: Some(POS_VERB.into()),
                inflection_class: None,
                features: None,
                exception_features: Vec::new(),
                from_parts_of_speech: Vec::new(),
                slots: Vec::new(),
            },
            "to swim",
        ),
        class_marker,
        entry(
            T2_ENTRY_NUMBER,
            "00000000-0000-0000-0000-000000000085",
            allomorph(T2_ALLO_NUMBER, MorphType::Suffix, "ri"),
            msa(T2_MSA_NUMBER, POS, T2_SLOT_NUMBER),
            "PL",
        ),
        entry(
            T2_ENTRY_CASE,
            "00000000-0000-0000-0000-000000000086",
            allomorph(T2_ALLO_CASE, MorphType::Suffix, "de"),
            msa(T2_MSA_CASE, POS, T2_SLOT_CASE),
            "LOC",
        ),
        tense,
        entry(
            T2_ENTRY_PERSON,
            "00000000-0000-0000-0000-000000000087",
            allomorph(T2_ALLO_PERSON, MorphType::Suffix, "mi"),
            msa(T2_MSA_PERSON, POS_VERB, T2_SLOT_PERSON),
            "1SG",
        ),
    ];
    for entry in &mut source.lexicon.entries {
        for allomorph in &mut entry.allomorphs {
            for form in &mut allomorph.forms {
                form.ws = "qac".into();
            }
        }
    }
    source.phonology.phonemes = ["a", "d", "e", "g", "i", "k", "m", "n", "r", "t", "u"]
        .into_iter()
        .enumerate()
        .map(|(index, representation)| Phoneme {
            guid: format!("00000000-0000-0000-0000-0000000001{:02}", index + 20),
            name: representation.into(),
            representations: vec![ws("qac", representation)],
            features: None,
            basic_ipa_symbol: None,
        })
        .collect();
    source.project.vernacular_writing_systems = vec!["qac".into()];
    source.project.name = "T2 lomi projection fixture".into();
    source
}

fn t2_parse_signatures(snapshot: &Snapshot) -> BTreeMap<String, String> {
    let (grammar, _) = pg_grammar::compile_project(snapshot).expect("T2 snapshot compiles");
    let morpher = pg_parse::Morpher::new(&grammar, usize::MAX);
    [
        "kuma",
        "kumana",
        "kumanari",
        "kumanade",
        "kumanaride",
        "agaka",
        "agami",
        "agakami",
        "agukami",
    ]
    .into_iter()
    .map(|word| (word.into(), morpher.parse_word(word).signature()))
    .collect()
}

fn snapshot() -> Snapshot {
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

fn context() -> &'static [u8] {
    br#"{"schema":"pangloss.facts-context","schemaVersion":1,"baselineToken":{"id":"baseline-1"},"inputKind":"baseline","dryRunDigest":null}"#
}

fn producer() -> ProducerIdentity<'static> {
    ProducerIdentity {
        compiler_version: "0.6.1",
        source_revision: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        build_identity: "pangloss/0.6.1+aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
    }
}

fn build(path: &Path, source: &[u8], context: &[u8]) -> Result<pg_facts::FactsResult, FactsError> {
    pg_facts::write_facts(source, context, path, producer())
}

#[test]
fn exports_authored_msa_references_flat_prohibitions_and_load_outcomes() {
    let temp = tempfile::tempdir().unwrap();
    let output = temp.path().join("grammar-facts.sqlite");
    let source = snapshot().to_json().into_bytes();

    let result = build(&output, &source, context()).unwrap();
    assert_eq!(result.compile_status, "completed");
    assert_eq!(result.application_id, 1_346_848_321);
    assert_eq!(result.schema_version, 10);
    assert!(result.output_bytes > 0);
    assert_eq!(result.output_sha256.len(), 71);
    assert_eq!(result.source_sha256, pg_assess::source_sha256(&source));
    assert_eq!(result.grammar_hash, snapshot().grammar_hash());

    let db = Connection::open(output).unwrap();
    let application_id: i64 = db
        .query_row("PRAGMA application_id", [], |row| row.get(0))
        .unwrap();
    let user_version: i64 = db
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    let encoding: String = db
        .query_row("PRAGMA encoding", [], |row| row.get(0))
        .unwrap();
    let complete: i64 = db
        .query_row(
            "SELECT complete FROM artifact_meta WHERE singleton=1",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(application_id, 1_346_848_321);
    assert_eq!(user_version, 10);
    assert_eq!(encoding, "UTF-8");
    assert_eq!(complete, 1);

    let compiled_allomorph: (String, String) = db
        .query_row(
            "SELECT o.key, m.identity_quality FROM compiled_mapping m \
             JOIN compiled_output o USING (output_id) \
             WHERE m.source_kind='allomorph' AND m.source_guid=?1 AND o.kind='allomorph'",
            [ALLO_ROOT],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert!(compiled_allomorph.0.contains("#allo0"));
    assert_eq!(compiled_allomorph.1, "structural");
    let compiled_order: (String, i64) = db
        .query_row(
            "SELECT o.bucket, c.compiled_order FROM compiled_allomorph_order c \
             JOIN compiled_output o ON o.output_id = c.owner_output_id \
             WHERE c.source_entry_guid=?1 AND c.source_msa_guid=?2 \
             AND c.source_allomorph_guid=?3 AND o.bucket='Morphology'",
            [ENTRY_ROOT, MSA_ROOT, ALLO_ROOT],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(compiled_order, ("Morphology".into(), 0));
    assert_eq!(
        db.query_row(
            "SELECT status FROM artifact_section WHERE section='compiled_mappings'",
            [],
            |row| row.get::<_, String>(0),
        )
        .unwrap(),
        "complete"
    );
    assert_eq!(
        db.query_row("SELECT COUNT(*) FROM parser_config", [], |row| row
            .get::<_, i64>(0),)
            .unwrap(),
        4
    );

    let (msa_kind, entry_guid): (String, String) = db
        .query_row(
            "SELECT kind, entry_guid FROM msa WHERE msa_guid=?1",
            [MSA_SUFFIX],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(msa_kind, "inflectional");
    assert_eq!(entry_guid, ENTRY_SUFFIX);
    let citation_form: (String, String) = db
        .query_row(
            "SELECT writing_system, form FROM entry_citation_form WHERE entry_guid=?1 AND ordinal=0",
            [ENTRY_ROOT],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(citation_form, ("qaa".into(), "kuma".into()));

    let slot_guid: String = db
        .query_row(
            "SELECT slot_guid FROM msa_slot WHERE msa_guid=?1 AND ordinal=0",
            [MSA_SUFFIX],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(slot_guid, SLOT);
    let unslotted_count: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM msa_slot WHERE msa_guid=?1",
            [MSA_UNSLOTTED],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(unslotted_count, 0);
    let unslotted_loaded: i64 = db
        .query_row(
            "SELECT loaded FROM load_fact WHERE subject_guid=?1 \
             AND pipeline_stage='compile' AND reason_code='represented' LIMIT 1",
            [MSA_UNSLOTTED],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(unslotted_loaded, 1);
    let pos_guid: String = db
        .query_row(
            "SELECT category_guid FROM msa_category WHERE msa_guid=?1 AND role='pos'",
            [MSA_SUFFIX],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(pos_guid, POS);

    let others = db
        .prepare("SELECT target_guid FROM adhoc_other WHERE prohibition_guid=?1 ORDER BY ordinal")
        .unwrap()
        .query_map([PROHIBITION_MORPHEME], |row| row.get::<_, String>(0))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(
        others,
        vec![MSA_ROOT_TWO.to_string(), MSA_SUFFIX.to_string()]
    );
    let allomorph_others = db
        .prepare("SELECT target_guid FROM adhoc_other WHERE prohibition_guid=?1 ORDER BY ordinal")
        .unwrap()
        .query_map([PROHIBITION_ALLOMORPH], |row| row.get::<_, String>(0))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(
        allomorph_others,
        vec![ALLO_ROOT_TWO.to_string(), ALLO_SUFFIX.to_string()]
    );

    let disabled: i64 = db
        .query_row(
            "SELECT disabled FROM adhoc_prohibition WHERE prohibition_guid=?1",
            [PROHIBITION_DISABLED],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(disabled, 1);

    let loaded: i64 = db
        .query_row(
            "SELECT loaded FROM load_fact WHERE subject_guid=?1 AND reason_code='represented' LIMIT 1",
            [PROHIBITION_MORPHEME],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(loaded, 1);
    let (disabled_disposition, disabled_loaded, disabled_reason): (String, Option<i64>, String) =
        db.query_row(
            "SELECT disposition, loaded, reason_code FROM load_fact WHERE subject_guid=?1",
            [PROHIBITION_DISABLED],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(disabled_disposition, "not_considered");
    assert_eq!(disabled_loaded, None);
    assert_eq!(disabled_reason, "disabled");
    let enabled_loaded: i64 = db
        .query_row(
            "SELECT loaded FROM load_fact WHERE subject_guid=?1 AND reason_code='represented'",
            [PROHIBITION_ALLOMORPH],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(enabled_loaded, 1);

    let template_section = result
        .sections
        .iter()
        .find(|section| section.section == "templates")
        .unwrap();
    assert_eq!(template_section.status, "complete");
    assert_eq!(
        db.query_row(
            "SELECT status FROM artifact_section WHERE section='adhoc_groups'",
            [],
            |row| row.get::<_, String>(0),
        )
        .unwrap(),
        "unavailable"
    );
    assert_eq!(
        db.query_row(
            "SELECT status FROM artifact_section WHERE section='stats'",
            [],
            |row| row.get::<_, String>(0),
        )
        .unwrap(),
        "not_requested"
    );
    assert_eq!(
        db.query_row("SELECT COUNT(*) FROM stats_run", [], |row| row
            .get::<_, i64>(0))
            .unwrap(),
        0,
        "static facts contain no run rows without the paired stats flags"
    );
    assert_eq!(
        db.query_row(
            "SELECT support FROM stats_counter_support WHERE object_kind='phon_rule' AND counter='uses' AND direction='both'",
            [],
            |row| row.get::<_, String>(0),
        )
        .unwrap(),
        "measured",
        "the support catalog is available even when run stats were not requested"
    );
}

#[test]
fn exports_source_occurrences_only_when_import_provenance_can_establish_them() {
    let temp = tempfile::tempdir().unwrap();
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../pg-fwdata/tests/data/fixture.fwdata");
    let source = std::fs::read_to_string(&fixture).unwrap();
    let injected = "<rt class=\"LexEntry\"/><rt class=\"LexEntry\" guid=\"00000000-0000-0000-0000-000000000050\"/><rt class=\"ZzUnknown\" guid=\"00000000-0000-0000-0000-0000000000zz\"></rt>";
    let variant = source.replacen(
        "</languageproject>",
        &format!("{injected}</languageproject>"),
        1,
    );
    let variant_path = temp.path().join("source.fwdata");
    std::fs::write(&variant_path, variant).unwrap();
    let (imported, _) = pg_fwdata::import_file(&variant_path).unwrap();
    let expected_grammar_objects = imported
        .conversion_provenance
        .source_objects
        .iter()
        .filter(|object| object.inventory_kind.is_some())
        .count() as i64;
    let imported_path = temp.path().join("imported.sqlite");
    build(&imported_path, imported.to_json().as_bytes(), context()).unwrap();
    let imported_db = Connection::open(imported_path).unwrap();
    let (source_status, census_status, source_count, import_facts, load_status): (
        String,
        String,
        i64,
        i64,
        String,
    ) = imported_db
        .query_row(
            "SELECT m.source_inventory_status, \
                    (SELECT status FROM artifact_section WHERE section='source_census'), \
                    (SELECT COUNT(*) FROM source_object), \
                    (SELECT COUNT(*) FROM load_fact WHERE pipeline_stage='import'), \
                    (SELECT status FROM artifact_section WHERE section='load_accounting') \
             FROM artifact_meta m WHERE singleton=1",
            [],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            },
        )
        .unwrap();
    assert_eq!(source_status, "importedWithFatalIssues");
    assert_eq!(census_status, "complete");
    assert_eq!(source_count, expected_grammar_objects);
    assert!(import_facts > 0);
    assert_eq!(load_status, "partial");
    let source_occurrence_reasons: i64 = imported_db
        .query_row(
            "SELECT COUNT(*) FROM load_fact WHERE subject_kind='sourceObject' \
             AND pipeline_stage='import' AND reason_code IN ('missing_guid', 'duplicate_header')",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(source_occurrence_reasons, 2);
    let unknown_class_reason: i64 = imported_db
        .query_row(
            "SELECT COUNT(*) FROM load_fact WHERE subject_kind='sourceObject' \
             AND pipeline_stage='import' AND disposition='not_considered' \
             AND reason_code='unknown_class'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(unknown_class_reason, 0);
    let unknown_class_count: i64 = imported_db
        .query_row(
            "SELECT COUNT(*) FROM source_object WHERE class_name='ZzUnknown'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(unknown_class_count, 0);
    let unknown_class_occurrences: i64 = imported_db
        .query_row(
            "SELECT occurrences FROM source_class_count WHERE class_name='ZzUnknown'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(unknown_class_occurrences, 1);

    let mut synthetic = snapshot();
    let synthetic_path = temp.path().join("synthetic.sqlite");
    build(&synthetic_path, synthetic.to_json().as_bytes(), context()).unwrap();
    let synthetic_db = Connection::open(synthetic_path).unwrap();
    let (status, section, rows): (String, String, i64) = synthetic_db
        .query_row(
            "SELECT m.source_inventory_status, \
                    (SELECT status FROM artifact_section WHERE section='source_census'), \
                    (SELECT COUNT(*) FROM source_object) \
             FROM artifact_meta m WHERE singleton=1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(status, "synthetic");
    assert_eq!(section, "unavailable");
    assert_eq!(rows, 0);

    synthetic.conversion_provenance = Default::default();
    let unknown_path = temp.path().join("unknown.sqlite");
    build(&unknown_path, synthetic.to_json().as_bytes(), context()).unwrap();
    let unknown_db = Connection::open(unknown_path).unwrap();
    let (status, section, rows): (String, String, i64) = unknown_db
        .query_row(
            "SELECT m.source_inventory_status, \
                    (SELECT status FROM artifact_section WHERE section='source_census'), \
                    (SELECT COUNT(*) FROM source_object) \
             FROM artifact_meta m WHERE singleton=1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(status, "unknown");
    assert_eq!(section, "unavailable");
    assert_eq!(rows, 0);
}

/// A fixture whose allomorph prohibition compacts an orphan target, so a compact load decision exists.
fn compacted_snapshot() -> Snapshot {
    let mut authored = snapshot();
    authored.morphology.parts_of_speech[0]
        .affix_slots
        .push(AffixSlot {
            guid: SLOT_EMPTY.into(),
            name: "Unreachable".into(),
            optional: false,
        });
    authored.lexicon.entries.push(entry(
        ENTRY_ORPHAN,
        SENSE_ORPHAN,
        allomorph(ALLO_ORPHAN, MorphType::Suffix, "ka"),
        Msa::Inflectional {
            guid: MSA_ORPHAN.into(),
            part_of_speech: Some(POS.into()),
            slots: vec![SLOT_EMPTY.into()],
            features: None,
            exception_features: Vec::new(),
        },
        "orphan affix",
    ));
    authored
        .morphology
        .adhoc_prohibitions
        .push(AdhocProhibition::Allomorph {
            guid: PROHIBITION_COMPACTED_TARGET.into(),
            disabled: false,
            primary: ALLO_SUFFIX.into(),
            others: vec![ALLO_ORPHAN.into()],
            adjacency: Adjacency::Anywhere,
        });
    authored
}

#[test]
fn exports_adhoc_signatures_group_rationale_and_loader_outcomes() {
    const PROHIBITION_DUPLICATE: &str = "00000000-0000-0000-0000-000000000043";
    const PROHIBITION_FIRST_TARGET: &str = "00000000-0000-0000-0000-000000000044";
    const PROHIBITION_SECOND_TARGET: &str = "00000000-0000-0000-0000-000000000045";
    const PROHIBITION_EMPTY: &str = "00000000-0000-0000-0000-000000000046";
    const PROHIBITION_UNRESOLVED: &str = "00000000-0000-0000-0000-000000000047";
    const PROHIBITION_WRONG_KIND: &str = "00000000-0000-0000-0000-000000000048";
    const GROUP: &str = "00000000-0000-0000-0000-000000000060";

    let authored = compacted_snapshot();
    let mut source = serde_json::to_value(authored).unwrap();
    let rules = source["morphology"]["adhocProhibitions"]
        .as_array_mut()
        .unwrap();
    let original = rules[0].clone();
    let mut duplicate = original.clone();
    duplicate["guid"] = PROHIBITION_DUPLICATE.into();
    rules.push(duplicate);
    let mut first_target = original.clone();
    first_target["guid"] = PROHIBITION_FIRST_TARGET.into();
    first_target["others"] = serde_json::json!([MSA_ROOT_TWO]);
    rules.push(first_target);
    let mut second_target = original.clone();
    second_target["guid"] = PROHIBITION_SECOND_TARGET.into();
    second_target["others"] = serde_json::json!([MSA_SUFFIX]);
    rules.push(second_target);
    rules.push(serde_json::json!({
        "kind": "morpheme",
        "guid": PROHIBITION_EMPTY,
        "disabled": false,
        "primary": MSA_ROOT,
        "others": [],
        "adjacency": "anywhere"
    }));
    rules.push(serde_json::json!({
        "kind": "morpheme",
        "guid": PROHIBITION_UNRESOLVED,
        "disabled": false,
        "primary": "00000000-0000-0000-0000-000000000049",
        "others": [MSA_SUFFIX],
        "adjacency": "anywhere"
    }));
    rules.push(serde_json::json!({
        "kind": "allomorph",
        "guid": PROHIBITION_WRONG_KIND,
        "disabled": false,
        "primary": MSA_ROOT,
        "others": [ALLO_SUFFIX],
        "adjacency": "anywhere"
    }));
    source["morphology"]["adhocProhibitionGroups"] = serde_json::json!([{
        "guid": GROUP,
        "name": [
            {"ws": "en", "form": "Grouped restriction"},
            {"ws": "qaa", "form": "Restriction rationale"}
        ],
        "description": [
            {"ws": "en", "form": "These rules express a missing generalization."},
            {"ws": "qaa", "form": "The authored explanation."}
        ],
        "members": [PROHIBITION_ALLOMORPH, PROHIBITION_MORPHEME]
    }]);
    let source = serde_json::to_vec(&source).unwrap();

    let temp = tempfile::tempdir().unwrap();
    let output = temp.path().join("grammar-facts.sqlite");
    build(&output, &source, context()).unwrap();
    let db = Connection::open(output).unwrap();

    let mut signatures = db
        .prepare(
            "SELECT p.kind, p.primary_guid, \
             (SELECT json_group_array(target_guid) FROM (SELECT target_guid FROM adhoc_other o \
              WHERE o.prohibition_guid=p.prohibition_guid ORDER BY ordinal)), \
             p.adjacency, p.disabled=0, f.disposition, f.loaded, f.reason_code, f.pipeline_stage \
             FROM adhoc_prohibition p LEFT JOIN load_fact f \
             ON f.subject_guid=p.prohibition_guid \
             AND f.subject_kind=CASE p.kind WHEN 'allomorph' THEN 'allomorphCoOccurrence' \
                  ELSE 'morphemeCoOccurrence' END \
             AND f.pipeline_stage=CASE WHEN EXISTS (SELECT 1 FROM load_fact c \
                  WHERE c.subject_guid=p.prohibition_guid AND c.subject_kind=f.subject_kind \
                    AND c.pipeline_stage='compact') THEN 'compact' ELSE 'compile' END \
             WHERE p.prohibition_guid=?1",
        )
        .unwrap();
    let mut signature = |guid: &str| {
        signatures
            .query_row([guid], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, i64>(4)?,
                    row.get::<_, Option<String>>(5)?,
                    row.get::<_, Option<i64>>(6)?,
                    row.get::<_, Option<String>>(7)?,
                    row.get::<_, Option<String>>(8)?,
                ))
            })
            .unwrap()
    };
    let original_signature = signature(PROHIBITION_MORPHEME);
    let duplicate_signature = signature(PROHIBITION_DUPLICATE);
    assert_eq!(
        (
            &original_signature.0,
            &original_signature.1,
            &original_signature.2,
            &original_signature.3,
        ),
        (
            &duplicate_signature.0,
            &duplicate_signature.1,
            &duplicate_signature.2,
            &duplicate_signature.3,
        ),
        "the two rules must retain the same ordered signature"
    );
    assert_eq!(original_signature.0, "morpheme");
    assert_eq!(original_signature.1, MSA_ROOT);
    assert_eq!(
        original_signature.2,
        format!("[\"{MSA_ROOT_TWO}\",\"{MSA_SUFFIX}\"]")
    );
    assert_eq!(original_signature.3, "somewhereToRight");
    assert_eq!(original_signature.4, 1);
    assert_eq!(
        signature(PROHIBITION_FIRST_TARGET).2,
        format!("[\"{MSA_ROOT_TWO}\"]")
    );
    assert_eq!(
        signature(PROHIBITION_SECOND_TARGET).2,
        format!("[\"{MSA_SUFFIX}\"]")
    );
    assert_eq!(original_signature.5.as_deref(), Some("represented"));
    assert_eq!(original_signature.6, Some(1));
    assert_eq!(original_signature.8.as_deref(), Some("compile"));

    let empty = signature(PROHIBITION_EMPTY);
    assert_eq!(empty.5.as_deref(), Some("rejected"));
    assert_eq!(empty.6, Some(0));
    let unresolved = signature(PROHIBITION_UNRESOLVED);
    assert_eq!(unresolved.5.as_deref(), Some("rejected"));
    let wrong_kind = signature(PROHIBITION_WRONG_KIND);
    assert_eq!(wrong_kind.0, "allomorph");
    assert_eq!(
        wrong_kind.1, MSA_ROOT,
        "the source MSA GUID must not be relabeled"
    );
    assert_eq!(wrong_kind.5.as_deref(), Some("rejected"));
    let disabled = signature(PROHIBITION_DISABLED);
    assert_eq!(disabled.4, 0);
    assert_eq!(disabled.5.as_deref(), Some("not_considered"));
    assert_eq!(disabled.6, None);
    assert_eq!(disabled.7.as_deref(), Some("disabled"));
    assert_eq!(disabled.8.as_deref(), Some("compile"));
    let compacted_rule = signature(PROHIBITION_COMPACTED_TARGET);
    assert_eq!(compacted_rule.5.as_deref(), Some("compacted"));
    assert_eq!(compacted_rule.6, Some(0));
    assert_eq!(compacted_rule.8.as_deref(), Some("compact"));
    let compacted: (String, String, Option<i64>, String) = db
        .query_row(
            "SELECT pipeline_stage, disposition, loaded, reason_code FROM load_fact \
             WHERE subject_guid=?1 AND pipeline_stage='compact'",
            [PROHIBITION_COMPACTED_TARGET],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .unwrap();
    assert_eq!(compacted.0, "compact");
    assert_eq!(compacted.1, "compacted");
    assert_eq!(compacted.2, Some(0));
    let compacted_target: String = db
        .query_row(
            "SELECT inventory_stage FROM conversion_item WHERE subject_guid=?1 \
             AND pipeline_stage='compact'",
            [ALLO_ORPHAN],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(compacted_target, "rejected");

    let group_text = db
        .prepare(
            "SELECT field, writing_system, text FROM adhoc_group_text \
             WHERE group_guid=?1 ORDER BY field, writing_system",
        )
        .unwrap()
        .query_map([GROUP], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(group_text.len(), 4);
    assert!(group_text.contains(&(
        "description".into(),
        "en".into(),
        "These rules express a missing generalization.".into()
    )));
    assert!(group_text.contains(&(
        "description".into(),
        "qaa".into(),
        "The authored explanation.".into()
    )));
    assert!(group_text.contains(&("name".into(), "en".into(), "Grouped restriction".into())));
    assert!(group_text.contains(&("name".into(), "qaa".into(), "Restriction rationale".into())));
    let members = db
        .prepare(
            "SELECT member_guid FROM adhoc_group_member WHERE group_guid=?1 ORDER BY member_guid",
        )
        .unwrap()
        .query_map([GROUP], |row| row.get::<_, String>(0))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(
        members,
        vec![
            PROHIBITION_MORPHEME.to_string(),
            PROHIBITION_ALLOMORPH.to_string()
        ]
    );
    let group_section: String = db
        .query_row(
            "SELECT status FROM artifact_section WHERE section='adhoc_groups'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(group_section, "complete");

    let mut reordered: serde_json::Value = serde_json::from_slice(&source).unwrap();
    reordered["morphology"]["adhocProhibitionGroups"][0]["members"]
        .as_array_mut()
        .unwrap()
        .reverse();
    let reordered_source = serde_json::to_vec(&reordered).unwrap();
    let reordered_output = temp.path().join("reordered-facts.sqlite");
    build(&reordered_output, &reordered_source, context()).unwrap();
    let reordered_db = Connection::open(reordered_output).unwrap();
    let reordered_members = reordered_db
        .prepare(
            "SELECT member_guid FROM adhoc_group_member WHERE group_guid=?1 ORDER BY member_guid",
        )
        .unwrap()
        .query_map([GROUP], |row| row.get::<_, String>(0))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(reordered_members, members);
}

#[test]
fn projects_template_order_allomorph_order_and_every_form_writing_system() {
    let temp = tempfile::tempdir().unwrap();
    let output = temp.path().join("grammar-facts.sqlite");
    let mut source = snapshot();
    let pos = &mut source.morphology.parts_of_speech[0];
    pos.affix_slots.extend([
        AffixSlot {
            guid: SLOT_TWO.into(),
            name: "Number".into(),
            optional: true,
        },
        AffixSlot {
            guid: SLOT_THREE.into(),
            name: "Case".into(),
            optional: false,
        },
    ]);
    pos.affix_templates[0].suffix_slots = vec![SLOT.into(), SLOT_TWO.into()];
    pos.affix_templates[0].prefix_slots = vec![SLOT_THREE.into(), SLOT.into()];
    let suffix = source
        .lexicon
        .entries
        .iter_mut()
        .find(|entry| entry.guid == ENTRY_SUFFIX)
        .unwrap();
    if let Msa::Inflectional { slots, .. } = &mut suffix.msas[0] {
        *slots = vec![SLOT.into(), SLOT_TWO.into(), SLOT_THREE.into()];
    } else {
        panic!("suffix fixture must have an inflectional MSA");
    }
    let root = source
        .lexicon
        .entries
        .iter_mut()
        .find(|entry| entry.guid == ENTRY_ROOT)
        .unwrap();
    root.citation_form.push(ws("en", "Kuma"));
    let mut alternate = allomorph(ALLO_ROOT_ALT, MorphType::Root, "suma");
    alternate.forms.push(ws("en", "alternate root"));
    let mut abstract_form = allomorph(ALLO_ROOT_ABSTRACT, MorphType::Root, "kuma");
    abstract_form.is_abstract = true;
    let empty_form = allomorph(ALLO_ROOT_EMPTY, MorphType::Root, "");
    root.allomorphs
        .splice(0..0, [alternate, abstract_form, empty_form]);
    root.allomorphs[3].forms.push(ws("en", "root in English"));

    let source_bytes = serde_json::to_vec(&source).unwrap();
    build(&output, &source_bytes, context()).unwrap();
    let db = Connection::open(output).unwrap();

    let template_slots = {
        let mut statement = db
            .prepare(
                "SELECT side, ordinal, slot_guid, compiled_order FROM template_slot \
                 WHERE template_guid=?1 ORDER BY side, ordinal",
            )
            .unwrap();
        statement
            .query_map([TEMPLATE], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<i64>>(3)?,
                ))
            })
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap()
    };
    assert_eq!(
        template_slots,
        vec![
            ("prefix".into(), 0, SLOT_THREE.into(), Some(3)),
            ("prefix".into(), 1, SLOT.into(), Some(2)),
            ("suffix".into(), 0, SLOT.into(), Some(0)),
            ("suffix".into(), 1, SLOT_TWO.into(), Some(1)),
        ]
    );

    let root_order = {
        let mut statement = db
            .prepare("SELECT guid FROM allomorph WHERE entry_guid=?1 ORDER BY ordinal")
            .unwrap();
        statement
            .query_map([ENTRY_ROOT], |row| row.get::<_, String>(0))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap()
    };
    assert_eq!(
        root_order,
        vec![
            ALLO_ROOT_ALT,
            ALLO_ROOT_ABSTRACT,
            ALLO_ROOT_EMPTY,
            ALLO_ROOT
        ]
    );
    let filtered_root_order = {
        let mut statement = db
            .prepare(
                "SELECT source_allomorph_guid, compiled_order \
                 FROM compiled_allomorph_order WHERE source_entry_guid=?1 AND source_msa_guid=?2 \
                   AND source_allomorph_guid IN (?3, ?4) \
                 ORDER BY source_allomorph_guid",
            )
            .unwrap();
        statement
            .query_map(
                [ENTRY_ROOT, MSA_ROOT, ALLO_ROOT_ABSTRACT, ALLO_ROOT_EMPTY],
                |row| {
                    Ok((
                        row.get::<_, Option<String>>(0)?,
                        row.get::<_, Option<i64>>(1)?,
                    ))
                },
            )
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap()
    };
    assert_eq!(
        filtered_root_order,
        vec![
            (Some(ALLO_ROOT_ABSTRACT.into()), None),
            (Some(ALLO_ROOT_EMPTY.into()), None),
        ],
        "compiler-filtered forms retain source identity without invented final order"
    );
    let suffix_order = {
        let mut statement = db
            .prepare(
                "SELECT c.source_entry_guid, c.source_msa_guid, o.bucket, c.source_allomorph_guid, \
                 c.compiled_order FROM compiled_allomorph_order c \
                 JOIN compiled_output o ON o.output_id = c.owner_output_id \
                 WHERE c.source_entry_guid=?1 AND c.source_msa_guid=?2 AND o.bucket='Morphology' \
                 ORDER BY c.compiled_order, c.source_allomorph_guid",
            )
            .unwrap();
        statement
            .query_map([ENTRY_SUFFIX, MSA_SUFFIX], |row| {
                Ok((
                    row.get::<_, Option<String>>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, Option<i64>>(4)?,
                ))
            })
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap()
    };
    assert_eq!(
        suffix_order,
        vec![(
            Some(ENTRY_SUFFIX.into()),
            Some(MSA_SUFFIX.into()),
            "Morphology".into(),
            Some(ALLO_SUFFIX.into()),
            Some(0),
        )]
    );
    let abstract_flag: i64 = db
        .query_row(
            "SELECT is_abstract FROM allomorph WHERE guid=?1",
            [ALLO_ROOT_ABSTRACT],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(abstract_flag, 1);
    let retained_empty_form: String = db
        .query_row(
            "SELECT form FROM allomorph_form WHERE allomorph_guid=?1 AND ordinal=0",
            [ALLO_ROOT_EMPTY],
            |row| row.get(0),
        )
        .unwrap();
    assert!(retained_empty_form.is_empty());
    let citation_forms = {
        let mut statement = db
            .prepare(
                "SELECT writing_system, form FROM entry_citation_form \
                 WHERE entry_guid=?1 ORDER BY ordinal",
            )
            .unwrap();
        statement
            .query_map([ENTRY_ROOT], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap()
    };
    assert_eq!(
        citation_forms,
        vec![("qaa".into(), "kuma".into()), ("en".into(), "Kuma".into())]
    );
    let root_forms = {
        let mut statement = db
            .prepare(
                "SELECT writing_system, form FROM allomorph_form \
                 WHERE allomorph_guid=?1 ORDER BY ordinal",
            )
            .unwrap();
        statement
            .query_map([ALLO_ROOT_ALT], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap()
    };
    assert_eq!(
        root_forms,
        vec![
            ("qaa".into(), "suma".into()),
            ("en".into(), "alternate root".into())
        ]
    );
    let root_msa_slots: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM msa_slot WHERE msa_guid=?1 AND role='slot'",
            [MSA_SUFFIX],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(root_msa_slots, 3);
    for (guid, reason) in [
        (ALLO_ROOT_ABSTRACT, "abstract"),
        (ALLO_ROOT_EMPTY, "emptyForm"),
    ] {
        let recorded_reason: String = db
            .query_row(
                "SELECT reason_code FROM load_fact \
                 WHERE subject_kind='allomorph' AND subject_guid=?1 \
                   AND pipeline_stage='compile' AND context_key='lexEntryForm:morphology'",
                [guid],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(recorded_reason, reason);
    }
}

#[test]
fn retains_disabled_empty_and_pruned_templates_with_owner_reasons() {
    let temp = tempfile::tempdir().unwrap();
    let output = temp.path().join("grammar-facts.sqlite");
    let mut source = snapshot();
    let pos = &mut source.morphology.parts_of_speech[0];
    pos.affix_slots.push(AffixSlot {
        guid: SLOT_EMPTY.into(),
        name: "Unused".into(),
        optional: false,
    });
    pos.affix_templates.extend([
        AffixTemplate {
            guid: TEMPLATE_DISABLED.into(),
            name: "Disabled template".into(),
            disabled: true,
            prefix_slots: Vec::new(),
            suffix_slots: vec![SLOT.into()],
            is_final: false,
        },
        AffixTemplate {
            guid: TEMPLATE_EMPTY.into(),
            name: "Empty template".into(),
            disabled: false,
            prefix_slots: Vec::new(),
            suffix_slots: Vec::new(),
            is_final: false,
        },
        AffixTemplate {
            guid: TEMPLATE_NO_RULES.into(),
            name: "Unused slot template".into(),
            disabled: false,
            prefix_slots: Vec::new(),
            suffix_slots: vec![SLOT_EMPTY.into(), SLOT.into()],
            is_final: false,
        },
        AffixTemplate {
            guid: TEMPLATE_SHARED.into(),
            name: "Shared slot template".into(),
            disabled: false,
            prefix_slots: Vec::new(),
            suffix_slots: vec![SLOT.into()],
            is_final: false,
        },
    ]);
    build(&output, &serde_json::to_vec(&source).unwrap(), context()).unwrap();
    let db = Connection::open(output).unwrap();

    let (disabled, final_template): (i64, i64) = db
        .query_row(
            "SELECT disabled, is_final FROM affix_template WHERE guid=?1",
            [TEMPLATE_DISABLED],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!((disabled, final_template), (1, 0));
    let disabled_slot_order: Option<i64> = db
        .query_row(
            "SELECT compiled_order FROM template_slot \
             WHERE template_guid=?1 AND side='suffix' AND ordinal=0",
            [TEMPLATE_DISABLED],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(disabled_slot_order, None);
    let empty_template_reason: String = db
        .query_row(
            "SELECT reason_code FROM load_fact \
             WHERE subject_kind='template' AND subject_guid=?1 \
               AND pipeline_stage='compile'",
            [TEMPLATE_EMPTY],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(empty_template_reason, "grammar.template.no-slots");
    let disabled_template_reason: (String, Option<i64>) = db
        .query_row(
            "SELECT reason_code, loaded FROM load_fact \
             WHERE subject_kind='template' AND subject_guid=?1 \
               AND pipeline_stage='compile'",
            [TEMPLATE_DISABLED],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(disabled_template_reason, ("disabled".into(), None));
    let dropped_slot: Option<i64> = db
        .query_row(
            "SELECT compiled_order FROM template_slot \
             WHERE template_guid=?1 AND side='suffix' AND ordinal=0",
            [TEMPLATE_NO_RULES],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(dropped_slot, None);
    let shifted_slot: Option<i64> = db
        .query_row(
            "SELECT compiled_order FROM template_slot \
             WHERE template_guid=?1 AND side='suffix' AND ordinal=1",
            [TEMPLATE_NO_RULES],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(shifted_slot, Some(0));
    let dropped_slot_reason: String = db
        .query_row(
            "SELECT reason_code FROM load_fact WHERE subject_guid=?1 \
             AND pipeline_stage='compile' AND reason_code='grammar.template.slot-no-rules' \
             LIMIT 1",
            [SLOT_EMPTY],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(dropped_slot_reason, "grammar.template.slot-no-rules");
    let shared_orders = db
        .prepare(
            "SELECT template_guid, compiled_order FROM template_slot \
             WHERE slot_guid=?1 AND compiled_order IS NOT NULL ORDER BY template_guid",
        )
        .unwrap()
        .query_map([SLOT], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(
        shared_orders,
        vec![
            (TEMPLATE.to_string(), 0),
            (TEMPLATE_NO_RULES.to_string(), 0),
            (TEMPLATE_SHARED.to_string(), 0)
        ]
    );
    let slot_drop_reason_count: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM load_fact \
             WHERE pipeline_stage='compile' AND reason_code='grammar.template.slot-no-rules'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(slot_drop_reason_count >= 1);
    let status: String = db
        .query_row(
            "SELECT status FROM artifact_section WHERE section='templates'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(status, "complete");
}

#[test]
fn dangling_template_slot_and_category_references_remain_authored() {
    let temp = tempfile::tempdir().unwrap();
    let output = temp.path().join("grammar-facts.sqlite");
    let mut source = snapshot();
    let missing_slot = "00000000-0000-0000-0000-000000000099";
    let missing_category = "00000000-0000-0000-0000-000000000098";
    source.morphology.parts_of_speech[0].affix_templates[0]
        .suffix_slots
        .push(missing_slot.into());
    if let Msa::Inflectional { part_of_speech, .. } = &mut source.lexicon.entries[2].msas[0] {
        *part_of_speech = Some(missing_category.into());
    } else {
        panic!("suffix fixture must have an inflectional MSA");
    }
    build(&output, &serde_json::to_vec(&source).unwrap(), context()).unwrap();
    let db = Connection::open(output).unwrap();

    let authored_slot: String = db
        .query_row(
            "SELECT slot_guid FROM template_slot \
             WHERE template_guid=?1 AND side='suffix' AND ordinal=1",
            [TEMPLATE],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(authored_slot, missing_slot);
    let authored_category: String = db
        .query_row(
            "SELECT category_guid FROM msa_category \
             WHERE msa_guid=?1 AND role='pos' AND ordinal=0",
            [MSA_SUFFIX],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(authored_category, missing_category);
}

#[test]
fn t2_lomi_gold_queries_preserve_slot_order_allomorphs_and_parse_outcomes() {
    let temp = tempfile::tempdir().unwrap();
    let output = temp.path().join("t2-facts.sqlite");
    let source = t2_snapshot();
    let parses_without_facts: BTreeSet<_> = t2_parse_signatures(&source).into_iter().collect();
    assert!(
        parses_without_facts
            .iter()
            .any(|(word, signature)| word == "kumanaride" && signature != "-"),
        "T2 noun order witness must parse"
    );
    assert!(
        parses_without_facts
            .iter()
            .any(|(word, signature)| word == "agakami" && signature != "-"),
        "T2 verb order witness must parse"
    );
    build(&output, &serde_json::to_vec(&source).unwrap(), context()).unwrap();
    let db = Connection::open(output).unwrap();

    let template_slots = {
        let mut statement = db
            .prepare(
                "SELECT t.guid, s.name, s.optional, ts.side, ts.ordinal, ts.compiled_order \
                 FROM template_slot ts \
                 JOIN affix_template t ON t.guid=ts.template_guid \
                 JOIN affix_slot s ON s.guid=ts.slot_guid \
                 ORDER BY t.guid, ts.ordinal",
            )
            .unwrap();
        statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, i64>(4)?,
                    row.get::<_, Option<i64>>(5)?,
                ))
            })
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap()
    };
    assert_eq!(
        template_slots,
        vec![
            (
                T2_TEMPLATE_NOUN.into(),
                "Noun class".into(),
                0,
                "suffix".into(),
                0,
                Some(0)
            ),
            (
                T2_TEMPLATE_NOUN.into(),
                "Number".into(),
                1,
                "suffix".into(),
                1,
                Some(1)
            ),
            (
                T2_TEMPLATE_NOUN.into(),
                "Case".into(),
                1,
                "suffix".into(),
                2,
                Some(2)
            ),
            (
                T2_TEMPLATE_VERB.into(),
                "Tense".into(),
                1,
                "suffix".into(),
                0,
                Some(0)
            ),
            (
                T2_TEMPLATE_VERB.into(),
                "Person".into(),
                1,
                "suffix".into(),
                1,
                Some(1)
            ),
        ]
    );
    let class_marker_forms = {
        let mut statement = db
            .prepare(
                "SELECT a.guid, f.form FROM allomorph a \
                 JOIN allomorph_form f ON f.allomorph_guid=a.guid \
                 WHERE a.entry_guid=?1 ORDER BY a.ordinal, f.ordinal",
            )
            .unwrap();
        statement
            .query_map([T2_ENTRY_CLASS], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap()
    };
    assert_eq!(
        class_marker_forms,
        vec![
            (T2_ALLO_CLASS_A.into(), "na".into()),
            (T2_ALLO_CLASS_B.into(), "ta".into())
        ]
    );
    let class_marker_gloss: String = db
        .query_row(
            "SELECT text FROM sense_text st \
             JOIN sense s ON s.sense_guid=st.sense_guid \
             WHERE s.entry_guid=?1 AND st.kind='gloss' ORDER BY st.ordinal LIMIT 1",
            [T2_ENTRY_CLASS],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(class_marker_gloss, "NCL");
    let (class_msa_count, class_allomorph_count): (i64, i64) = db
        .query_row(
            "SELECT (SELECT COUNT(*) FROM msa WHERE entry_guid=?1), \
                    (SELECT COUNT(*) FROM allomorph WHERE entry_guid=?1)",
            [T2_ENTRY_CLASS],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!((class_msa_count, class_allomorph_count), (1, 2));
    let tense_allomorph_order = {
        let mut statement = db
            .prepare("SELECT guid FROM allomorph WHERE entry_guid=?1 ORDER BY ordinal")
            .unwrap();
        statement
            .query_map([T2_ENTRY_TENSE], |row| row.get::<_, String>(0))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap()
    };
    assert_eq!(
        tense_allomorph_order,
        vec![T2_ALLO_TENSE_VOWEL, T2_ALLO_TENSE_CONSONANT]
    );
    for section in ["templates", "allomorphs"] {
        let status: String = db
            .query_row(
                "SELECT status FROM artifact_section WHERE section=?1",
                [section],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(status, "complete", "{section} section status");
    }

    let parses_with_facts: BTreeSet<_> = t2_parse_signatures(&source).into_iter().collect();
    let facts_only: Vec<_> = parses_with_facts
        .difference(&parses_without_facts)
        .cloned()
        .collect();
    let facts_off_only: Vec<_> = parses_without_facts
        .difference(&parses_with_facts)
        .cloned()
        .collect();
    assert!(
        facts_only.is_empty(),
        "facts-on-only parses: {facts_only:?}"
    );
    assert!(
        facts_off_only.is_empty(),
        "facts-off-only parses: {facts_off_only:?}"
    );
}

#[test]
fn repeated_export_is_byte_deterministic_and_does_not_replace_an_existing_file() {
    let temp = tempfile::tempdir().unwrap();
    let first = temp.path().join("first.sqlite");
    let second = temp.path().join("second.sqlite");
    let source = snapshot().to_json().into_bytes();

    let first_result = build(&first, &source, context()).unwrap();
    let second_result = build(&second, &source, context()).unwrap();
    let first_bytes = std::fs::read(&first).unwrap();
    assert_eq!(first_bytes, std::fs::read(second).unwrap());
    assert_eq!(first_result.output_sha256, second_result.output_sha256);

    let error = build(&first, &source, context()).unwrap_err();
    assert!(matches!(error, FactsError::OutputExists));
    assert_eq!(first_bytes, std::fs::read(&first).unwrap());
}

#[test]
fn malformed_or_mismatched_context_publishes_nothing() {
    let temp = tempfile::tempdir().unwrap();
    let source = snapshot().to_json().into_bytes();
    let bad_context = br#"{"schema":"pangloss.facts-context","schemaVersion":1,"baselineToken":{},"inputKind":"proposal-dry-run","dryRunDigest":null}"#;
    let output = temp.path().join("facts.sqlite");
    assert!(matches!(
        build(&output, &source, bad_context),
        Err(FactsError::InvalidContext(_))
    ));
    assert!(!output.exists());

    let mismatch = br#"{"schema":"pangloss.facts-context","schemaVersion":1,"baselineToken":{},"inputKind":"baseline","dryRunDigest":null,"expectedModelFingerprint":"sha256:0000000000000000000000000000000000000000000000000000000000000000"}"#;
    assert!(matches!(
        build(&output, &source, mismatch),
        Err(FactsError::ModelMismatch { .. })
    ));
    assert!(!output.exists());
}

#[test]
fn context_rejects_unknown_properties_and_invalid_dry_run_scope() {
    let temp = tempfile::tempdir().unwrap();
    let source = snapshot().to_json().into_bytes();
    let output = temp.path().join("facts.sqlite");
    let unknown = br#"{"schema":"pangloss.facts-context","schemaVersion":1,"baselineToken":{},"inputKind":"baseline","dryRunDigest":null,"extra":true}"#;
    assert!(matches!(
        build(&output, &source, unknown),
        Err(FactsError::InvalidContext(_))
    ));
    let dry_run_without_digest = br#"{"schema":"pangloss.facts-context","schemaVersion":1,"baselineToken":{},"inputKind":"proposal-dry-run","dryRunDigest":null}"#;
    assert!(matches!(
        build(&output, &source, dry_run_without_digest),
        Err(FactsError::InvalidContext(_))
    ));
    assert!(!output.exists());
}

#[test]
fn proposal_dry_run_identity_is_preserved_in_the_result_and_metadata() {
    let temp = tempfile::tempdir().unwrap();
    let source = snapshot().to_json().into_bytes();
    let output = temp.path().join("proposal-facts.sqlite");
    let context = br#"{
        "schema":"pangloss.facts-context",
        "schemaVersion":1,
        "baselineToken":{"id":"baseline-1"},
        "inputKind":"proposal-dry-run",
        "dryRunDigest":"sha256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"
    }"#;

    let result = build(&output, &source, context).unwrap();
    assert_eq!(result.input_kind, "proposal-dry-run");
    assert_eq!(
        result.dry_run_digest.as_deref(),
        Some("sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
    );
    let db = Connection::open(output).unwrap();
    let (input_kind, dry_run_digest): (String, String) = db
        .query_row(
            "SELECT input_kind, dry_run_digest FROM artifact_meta WHERE singleton=1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(input_kind, "proposal-dry-run");
    assert_eq!(
        dry_run_digest,
        "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
    );
}

#[test]
fn unsupported_context_and_snapshot_versions_publish_nothing() {
    let temp = tempfile::tempdir().unwrap();
    let source = snapshot().to_json().into_bytes();
    let output = temp.path().join("facts.sqlite");
    let context_v2 = br#"{"schema":"pangloss.facts-context","schemaVersion":2,"baselineToken":{},"inputKind":"baseline","dryRunDigest":null}"#;
    assert!(matches!(
        build(&output, &source, context_v2),
        Err(FactsError::UnsupportedContextVersion(2))
    ));
    let mut snapshot_v2: serde_json::Value = serde_json::from_slice(&source).unwrap();
    snapshot_v2["schemaVersion"] = serde_json::json!(4);
    let snapshot_v2 = serde_json::to_vec(&snapshot_v2).unwrap();
    assert!(matches!(
        build(&output, &snapshot_v2, context()),
        Err(FactsError::UnsupportedSnapshotVersion(4))
    ));
    assert!(!output.exists());
}

#[test]
fn non_snapshot_json_is_rejected_before_publication() {
    let temp = tempfile::tempdir().unwrap();
    let output = temp.path().join("facts.sqlite");
    let mut wrong_format: serde_json::Value =
        serde_json::from_slice(&snapshot().to_json().into_bytes()).unwrap();
    wrong_format["schema"] = serde_json::json!("other");
    let wrong_format = serde_json::to_vec(&wrong_format).unwrap();
    assert!(matches!(
        build(&output, &wrong_format, context()),
        Err(FactsError::UnsupportedFactsSource(_))
    ));
    assert!(!output.exists());
}

#[test]
fn structured_compile_refusal_publishes_authored_facts_and_marks_effective_sections_unavailable() {
    let temp = tempfile::tempdir().unwrap();
    let output = temp.path().join("refused.sqlite");
    let mut input = snapshot();
    input.conversion_provenance = Default::default();

    let result = build(&output, input.to_json().as_bytes(), context()).unwrap();
    assert_eq!(result.compile_status, "refused");
    let db = Connection::open(output).unwrap();
    let (compile_status, complete): (String, i64) = db
        .query_row(
            "SELECT compile_status, complete FROM artifact_meta WHERE singleton=1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(compile_status, "refused");
    assert_eq!(complete, 1);
    assert_eq!(
        db.query_row(
            "SELECT status FROM artifact_section WHERE section='effective_grammar'",
            [],
            |row| row.get::<_, String>(0),
        )
        .unwrap(),
        "unavailable"
    );
    assert_eq!(
        db.query_row("SELECT COUNT(*) FROM lex_entry", [], |row| row
            .get::<_, i64>(0))
            .unwrap(),
        3
    );
}

#[test]
fn refused_compile_does_not_mark_environment_sides_complete() {
    let temp = tempfile::tempdir().unwrap();
    let output = temp.path().join("refused-sides.sqlite");
    let mut input = side_snapshot();
    input.conversion_provenance = Default::default();

    let result = build(&output, input.to_json().as_bytes(), context()).unwrap();
    assert_eq!(result.compile_status, "refused");
    let db = Connection::open(output).unwrap();
    let (status, reason): (String, Option<String>) = db
        .query_row(
            "SELECT status, reason_code FROM artifact_section WHERE section='environments'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_ne!(
        status, "complete",
        "a refused compile publishes no environment sides"
    );
    assert_eq!(reason.as_deref(), Some("compile_refused"));
    assert_eq!(
        db.query_row("SELECT COUNT(*) FROM environment_side", [], |row| row
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
}

const PHONEME_K: &str = "00000000-0000-0000-0000-000000000101";
const PHONEME_M: &str = "00000000-0000-0000-0000-000000000103";
const PHONEME_S: &str = "00000000-0000-0000-0000-000000000105";
const PHONEME_T: &str = "00000000-0000-0000-0000-000000000106";
const PHONEME_TS: &str = "00000000-0000-0000-0000-000000000110";
const BOUNDARY_PLUS: &str = "00000000-0000-0000-0000-000000000109";

fn environment_snapshot() -> Snapshot {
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
            },
            FeatureValueSymbol {
                guid: VALUE_MINUS.into(),
                name: "Voiceless".into(),
                abbreviation: "-".into(),
            },
        ],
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

#[test]
fn exports_environment_resolution_feature_extensions_and_rewrite_patterns() {
    let authored = environment_snapshot();
    let temp = tempfile::tempdir().unwrap();
    let output = temp.path().join("grammar-facts.sqlite");
    let result = build(&output, authored.to_json().as_bytes(), context()).unwrap();
    assert_eq!(result.compile_status, "completed");
    assert_eq!(result.schema_version, 10);
    let db = Connection::open(output).unwrap();

    assert_eq!(
        db.query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))
            .unwrap(),
        10
    );
    assert_eq!(
        db.query_row(
            "SELECT parse_status FROM environment WHERE guid=?1",
            [ENV_VALID],
            |row| row.get::<_, String>(0),
        )
        .unwrap(),
        "valid"
    );
    assert_eq!(
        db.query_row(
            "SELECT parse_status FROM environment WHERE guid=?1",
            [ENV_UNUSED],
            |row| row.get::<_, String>(0),
        )
        .unwrap(),
        "not_attempted"
    );
    assert_eq!(
        db.query_row(
            "SELECT COUNT(*) FROM environment_natural_class WHERE environment_guid=?1 AND result='resolved' AND natural_class_guid=?2",
            rusqlite::params![ENV_REPEAT, NC_C],
            |row| row.get::<_, i64>(0),
        )
        .unwrap(),
        2
    );
    assert_eq!(
        db.query_row(
            "SELECT COUNT(*) FROM environment_natural_class WHERE environment_guid=?1 AND natural_class_guid=?2",
            rusqlite::params![ENV_REPEAT, NC_C_DUP],
            |row| row.get::<_, i64>(0),
        )
        .unwrap(),
        0,
        "duplicate abbreviations resolve to the compiler's first-declared winner"
    );
    assert_eq!(
        db.query_row(
            "SELECT COUNT(*) FROM pattern_node WHERE root_id=(SELECT root_id FROM pattern_root WHERE owner_guid=?1 AND role='environment_left') AND kind='quantifier' AND min=0 AND max=1",
            [ENV_REPEAT],
            |row| row.get::<_, i64>(0),
        )
        .unwrap(),
        1
    );
    assert_eq!(
        db.query_row(
            "SELECT COUNT(*) FROM natural_class_effective_member WHERE natural_class_guid=?1 AND phoneme_guid=?2",
            rusqlite::params![NC_VOICED, PHONEME_M],
            |row| row.get::<_, i64>(0),
        )
        .unwrap(),
        0,
        "the feature extension differs from the explicit segment list that contains M"
    );
    assert_eq!(
        db.query_row(
            "SELECT json_extract(member_key, '$.kind') FROM natural_class_effective_member WHERE natural_class_guid=?1 AND phoneme_guid=?2",
            rusqlite::params![NC_VOICED, PHONEME_K],
            |row| row.get::<_, String>(0),
        )
        .unwrap(),
        "object"
    );
    assert_eq!(
        db.query_row(
            "SELECT COUNT(*) FROM pattern_root WHERE owner_guid=?1 AND role='environment_right'",
            [ENV_REPEAT],
            |row| row.get::<_, i64>(0),
        )
        .unwrap(),
        0,
        "the empty right side is preserved as an absent pattern root"
    );
    assert_eq!(
        db.query_row(
            "SELECT COUNT(*) FROM pattern_root WHERE owner_guid=?1 AND role='environment_left'",
            [ENV_RIGHT_ANCHOR],
            |row| row.get::<_, i64>(0),
        )
        .unwrap(),
        0,
        "the empty left side is preserved as an absent pattern root"
    );
    assert_eq!(
        db.query_row(
            "SELECT COUNT(*) FROM pattern_node WHERE root_id=(SELECT root_id FROM pattern_root WHERE owner_guid=?1 AND role='environment_left') AND kind='leftAnchor'",
            [ENV_VALID],
            |row| row.get::<_, i64>(0),
        )
        .unwrap(),
        1
    );
    assert_eq!(
        db.query_row(
            "SELECT COUNT(*) FROM pattern_node WHERE root_id=(SELECT root_id FROM pattern_root WHERE owner_guid=?1 AND role='environment_right') AND kind='rightAnchor'",
            [ENV_RIGHT_ANCHOR],
            |row| row.get::<_, i64>(0),
        )
        .unwrap(),
        1
    );
    assert_eq!(
        db.query_row(
            "SELECT COUNT(*) FROM pattern_node WHERE root_id=(SELECT root_id FROM pattern_root WHERE owner_guid=?1 AND role='environment_right') AND kind='literalSegments' AND token_text='ts'",
            [ENV_RIGHT_ANCHOR],
            |row| row.get::<_, i64>(0),
        )
        .unwrap(),
        1
    );
    assert_eq!(
        db.query_row(
            "SELECT COUNT(*) FROM pattern_node AS child JOIN pattern_node AS parent ON parent.node_id=child.parent_node_id WHERE parent.root_id=(SELECT root_id FROM pattern_root WHERE owner_guid=?1 AND role='environment_right') AND parent.token_text='ts' AND child.kind='phoneme' AND child.phoneme_guid=?2",
            rusqlite::params![ENV_RIGHT_ANCHOR, PHONEME_TS],
            |row| row.get::<_, i64>(0),
        )
        .unwrap(),
        1,
        "multigraph literal text points to its compiled source phoneme"
    );
    assert_eq!(
        db.query_row(
            "SELECT COUNT(DISTINCT role) FROM allomorph_environment WHERE allomorph_guid=?1",
            [ALLO_SUFFIX],
            |row| row.get::<_, i64>(0),
        )
        .unwrap(),
        2
    );
    assert_eq!(
        db.query_row(
            "SELECT phoneme_guid FROM natural_class_effective_member WHERE natural_class_guid=?1 AND phoneme_guid IS NOT NULL ORDER BY phoneme_guid LIMIT 1",
            [NC_VOICED],
            |row| row.get::<_, String>(0),
        )
        .unwrap(),
        PHONEME_K
    );
    assert_eq!(
        db.query_row(
            "SELECT COUNT(*) FROM natural_class_member WHERE natural_class_guid=?1",
            [NC_C],
            |row| row.get::<_, i64>(0),
        )
        .unwrap(),
        2
    );
    assert_eq!(
        db.query_row(
            "SELECT COUNT(*) FROM natural_class_effective_member WHERE natural_class_guid=?1",
            [NC_VOICED],
            |row| row.get::<_, i64>(0),
        )
        .unwrap(),
        // PORT-DIVERGENCE: featureless ts cannot meet a feature constraint; retired divergence 074 (docs/divergences/README.md, Retired entries).
        1
    );
    assert_eq!(
        db.query_row(
            "SELECT COUNT(*) FROM feature_assignment AS a JOIN feature_structure AS fs USING (fs_id) WHERE fs.owner_kind='phoneme' AND fs.owner_guid=?1",
            [PHONEME_TS],
            |row| row.get::<_, i64>(0),
        )
        .unwrap(),
        0,
        "phonemes without authored feature assignments remain unassigned"
    );
    assert_eq!(
        db.query_row(
            "SELECT COUNT(*) FROM pattern_node WHERE root_id IN (SELECT root_id FROM pattern_root WHERE owner_guid=?1) AND kind='boundary' AND boundary_guid=?2",
            rusqlite::params![RULE_REWRITE, BOUNDARY_PLUS],
            |row| row.get::<_, i64>(0),
        )
        .unwrap(),
        1
    );
    assert_eq!(
        db.query_row(
            "SELECT status FROM artifact_section WHERE section='patterns'",
            [],
            |row| row.get::<_, String>(0),
        )
        .unwrap(),
        "complete"
    );
    assert_eq!(
        db.query_row(
            "SELECT COUNT(*) FROM environment_usage WHERE compiled=1 AND result<>'represented'",
            [],
            |row| row.get::<_, i64>(0),
        )
        .unwrap(),
        0
    );
    assert!(
        db.query_row(
            "SELECT COUNT(*) FROM pattern_root WHERE owner_guid=?1 AND role='rewrite_lhs'",
            [RULE_REWRITE],
            |row| row.get::<_, i64>(0),
        )
        .unwrap()
            > 0
    );
}

#[test]
fn preserves_invalid_dangling_and_owner_unreached_environment_facts() {
    const PHONEME_K: &str = "00000000-0000-0000-0000-000000000101";
    const PHONEME_M: &str = "00000000-0000-0000-0000-000000000103";

    let mut authored = snapshot();
    authored.phonology.natural_classes = vec![NaturalClass::Segments {
        guid: NC_C.into(),
        name: "C".into(),
        display_name: None,
        phonemes: vec![PHONEME_K.into(), PHONEME_M.into()],
    }];
    authored.phonology.environments = vec![
        Environment {
            guid: ENV_VALID.into(),
            name: "Valid but owner rejected first".into(),
            representation: "/#_".into(),
        },
        Environment {
            guid: ENV_REPEAT.into(),
            name: "Position".into(),
            representation: "/([C][C])_".into(),
        },
        Environment {
            guid: ENV_INVALID.into(),
            name: "Unknown class on right".into(),
            representation: "/[C]_[Missing]".into(),
        },
    ];
    authored.lexicon.entries[2].allomorphs[0].environments =
        vec![ENV_INVALID.into(), ENV_DANGLING.into()];
    authored.lexicon.entries[2].allomorphs[0].positions = vec![ENV_REPEAT.into()];
    authored.lexicon.entries.push(entry(
        ENTRY_OWNER_REJECTED,
        SENSE_OWNER_REJECTED,
        {
            // A simulfix written as literal text is no rule form (HCLoader loads it only as an affix process), so the compiler rejects it before resolving its conditions. (A bracket-pattern form such as `[pattern]` used here until #148, but is now a loadable reduplication form.)
            let mut allo = allomorph(ALLO_OWNER_REJECTED, MorphType::Simulfix, "pattern");
            allo.environments = vec![ENV_VALID.into()];
            allo
        },
        Msa::Inflectional {
            guid: MSA_OWNER_REJECTED.into(),
            part_of_speech: Some(POS.into()),
            slots: vec![SLOT.into()],
            features: None,
            exception_features: Vec::new(),
        },
        "rejected owner",
    ));

    let temp = tempfile::tempdir().unwrap();
    let output = temp.path().join("refused-environment-facts.sqlite");
    let result = build(&output, authored.to_json().as_bytes(), context()).unwrap();
    // ADR 0018: the dangling environment is dropped with a warning, so the compile completes.
    assert_eq!(result.compile_status, "completed");
    let db = Connection::open(output).unwrap();
    assert_eq!(
        db.query_row(
            "SELECT parse_status FROM environment WHERE guid=?1",
            [ENV_INVALID],
            |row| row.get::<_, String>(0),
        )
        .unwrap(),
        "invalid"
    );
    assert_eq!(
        db.query_row(
            "SELECT parse_error_code FROM environment WHERE guid=?1",
            [ENV_INVALID],
            |row| row.get::<_, String>(0),
        )
        .unwrap(),
        "invalid_environment"
    );
    assert_eq!(
        db.query_row(
            "SELECT result || ':' || natural_class_guid FROM environment_natural_class WHERE environment_guid=?1 AND token_text='[C]'",
            [ENV_INVALID],
            |row| row.get::<_, String>(0),
        )
        .unwrap(),
        format!("resolved:{NC_C}"),
        "the left class token stays resolved when the right side invalidates the expression"
    );
    assert_eq!(
        db.query_row(
            "SELECT result FROM environment_natural_class WHERE environment_guid=?1 AND token_text='[Missing]'",
            [ENV_INVALID],
            |row| row.get::<_, String>(0),
        )
        .unwrap(),
        "unresolved"
    );
    assert_eq!(
        db.query_row(
            "SELECT COUNT(*) FROM pattern_root WHERE owner_kind='environment' AND owner_guid=?1",
            [ENV_INVALID],
            |row| row.get::<_, i64>(0),
        )
        .unwrap(),
        0,
        "the invalid whole expression yields no partial pattern roots"
    );
    assert_eq!(
        db.query_row(
            "SELECT result FROM environment_usage WHERE allomorph_guid=?1 AND environment_guid=?2",
            rusqlite::params![ALLO_SUFFIX, ENV_DANGLING],
            |row| row.get::<_, String>(0),
        )
        .unwrap(),
        "unresolved"
    );
    assert_eq!(
        db.query_row(
            "SELECT COUNT(DISTINCT role) FROM allomorph_environment WHERE allomorph_guid=?1",
            [ALLO_SUFFIX],
            |row| row.get::<_, i64>(0),
        )
        .unwrap(),
        2
    );
    assert_eq!(
        db.query_row(
            "SELECT result FROM environment_usage WHERE allomorph_guid=?1 AND environment_guid=?2",
            rusqlite::params![ALLO_OWNER_REJECTED, ENV_VALID],
            |row| row.get::<_, String>(0),
        )
        .unwrap(),
        "owner_not_loaded"
    );
    assert_eq!(
        db.query_row(
            "SELECT parse_status FROM environment WHERE guid=?1",
            [ENV_VALID],
            |row| row.get::<_, String>(0),
        )
        .unwrap(),
        "not_attempted",
        "an owner rejected before condition resolution must not claim a parse result"
    );
    assert_eq!(
        db.query_row(
            "SELECT status FROM artifact_section WHERE section='patterns'",
            [],
            |row| row.get::<_, String>(0),
        )
        .unwrap(),
        "complete",
        "the dangling environment is dropped with a warning, so the compile and its pattern section complete"
    );
}

/// The stats run the export tests read: the written artifact, its inputs, and the identities they check.
struct ExportedStatsRun {
    temp: tempfile::TempDir,
    output: std::path::PathBuf,
    source: Vec<u8>,
    cache_path: std::path::PathBuf,
    manifest_path: std::path::PathBuf,
    circumfix_rule: pg_grammar::stats_identity::ObjectIdentity,
    compound_rule: pg_grammar::stats_identity::ObjectIdentity,
}

fn write_exported_stats_run() -> ExportedStatsRun {
    write_exported_stats_run_mode(false)
}

fn write_exported_stats_run_mode(compact: bool) -> ExportedStatsRun {
    let temp = tempfile::tempdir().unwrap();
    let mut snapshot = snapshot();
    snapshot
        .lexicon
        .entries
        .iter_mut()
        .find(|entry| entry.guid == ENTRY_ROOT)
        .unwrap()
        .allomorphs
        .insert(0, allomorph(ALLO_ROOT_ALT, MorphType::Root, "suma"));
    snapshot.lexicon.entries.push(LexEntry {
        guid: ENTRY_CIRCUMFIX.into(),
        citation_form: vec![ws("qaa", "ka-...-ta")],
        lexeme_morph_type: MorphType::Circumfix,
        allomorphs: vec![
            allomorph(ALLO_CIRCUMFIX_PREFIX, MorphType::Prefix, "ka"),
            allomorph(ALLO_CIRCUMFIX_SUFFIX, MorphType::Suffix, "ta"),
        ],
        msas: vec![Msa::Inflectional {
            guid: MSA_CIRCUMFIX.into(),
            part_of_speech: Some(POS.into()),
            slots: Vec::new(),
            features: None,
            exception_features: Vec::new(),
        }],
        senses: Vec::new(),
        entry_refs: Vec::new(),
    });
    snapshot
        .morphology
        .compound_rules
        .push(CompoundRule::Endocentric {
            guid: COMPOUND_RULE.into(),
            name: "Fixture compound".into(),
            disabled: false,
            head_last: false,
            left: Default::default(),
            right: Default::default(),
            overriding: CompoundOutcome::default(),
        });
    let source = snapshot.to_json().into_bytes();
    let output = temp.path().join("facts.sqlite");
    let cache_path = temp.path().join("stats.sqlite");
    let manifest_path = temp.path().join("stats.json");
    let (grammar, _) = pg_grammar::compile_project(&snapshot).unwrap();
    let work_cap = "20000000".parse::<WorkCap>().unwrap();
    let options = serde_json::json!({
        "engine": "hc",
        "work_cap": work_cap,
        "search_budget_semantics": 3,
        "word_timeout_ms": null,
        "guess": false,
        "always_enforce_final_templates": false,
    });
    let options_json = serde_json::to_string(&options).unwrap();
    let options_hash = pg_assess::source_sha256(options_json.as_bytes())
        .strip_prefix("sha256:")
        .unwrap()
        .to_string();
    let open = if compact {
        StatsCache::open_compact
    } else {
        StatsCache::open
    };
    let cache = open(&cache_path, &snapshot.grammar_hash()).unwrap();
    let mut cache = cache.cache;
    let entry_index = grammar
        .entries
        .iter()
        .position(|entry| entry.authored_id == ENTRY_ROOT)
        .unwrap();
    let entry_id = pg_grammar::model::LexEntryId(entry_index as u32);
    let object = pg_grammar::stats_identity::StatsIdentityCatalog::new(&grammar)
        .lex_entry(entry_id)
        .clone();
    let entry_def = &grammar.entries[entry_index];
    let morpheme = pg_grammar::stats_identity::morpheme_identity(&grammar, entry_def.morpheme);
    let stratum = pg_grammar::stats_identity::stratum_identity(
        &grammar,
        morpheme_stratum(&grammar, entry_def.morpheme),
    );
    let allomorph_id = entry_def.allomorphs[0].id;
    let allomorph =
        pg_grammar::stats_identity::StatsIdentityCatalog::new(&grammar).allomorph(allomorph_id);
    let circumfix_rule_index = grammar
        .mrules
        .iter()
        .position(|rule| match rule {
            pg_grammar::model::MorphRuleDef::AffixProcess(def) => {
                grammar.morphemes[def.morpheme.0 as usize]
                    .source_msa_guid
                    .as_deref()
                    == Some(MSA_CIRCUMFIX)
            }
            _ => false,
        })
        .unwrap();
    let circumfix_rule_id = pg_grammar::model::MRuleId(circumfix_rule_index as u32);
    let circumfix_rule = pg_grammar::stats_identity::StatsIdentityCatalog::new(&grammar)
        .morph_rule(circumfix_rule_id)
        .clone();
    let pg_grammar::model::MorphRuleDef::AffixProcess(circumfix_def) =
        &grammar.mrules[circumfix_rule_index]
    else {
        panic!("the circumfix MSA must compile to an affix-process rule");
    };
    assert_eq!(circumfix_def.allomorphs.len(), 1);
    let circumfix_stratum = pg_grammar::stats_identity::stratum_identity(
        &grammar,
        morpheme_stratum(&grammar, circumfix_def.morpheme),
    );
    let circumfix_allomorph = pg_grammar::stats_identity::StatsIdentityCatalog::new(&grammar)
        .allomorph(circumfix_def.allomorphs[0].id);
    let compound_rule_index = grammar
        .mrules
        .iter()
        .position(|rule| match rule {
            pg_grammar::model::MorphRuleDef::Compounding(def) => {
                def.source_guid.as_deref() == Some(COMPOUND_RULE)
            }
            _ => false,
        })
        .unwrap();
    let compound_rule = pg_grammar::stats_identity::StatsIdentityCatalog::new(&grammar)
        .morph_rule(pg_grammar::model::MRuleId(compound_rule_index as u32))
        .clone();
    let guesser = pg_grammar::stats_identity::guesser_identity(&grammar);
    let run_id = cache
        .flush(
            &RunMetadata {
                build_info: producer().build_identity.into(),
                fwdata_path: "fixture.fwdata".into(),
                grammar_hash: snapshot.grammar_hash(),
                engine: "hc".into(),
                options_hash: options_hash.clone(),
                options_json: options_json.clone(),
                created_utc: "unix:1".into(),
                work_cap: Some(work_cap),
            },
            &[
                WordRecord {
                    gates: None,
                    form: "kuma".into(),
                    elapsed_ns: 23,
                    work: 0,
                    passes: 1,
                    capped: false,
                    timed_out: false,
                    invalid_shape: false,
                    facts: vec![
                        FactRecord {
                            object_key: object.key,
                            object_kind: ObjectKind::LexEntry,
                            object_label: object.label,
                            identity_quality: IdentityQuality::Authored,
                            stratum: Some(StructuralLocator::new(stratum.key, stratum.label)),
                            allomorph: Some(StructuralLocator::new(
                                allomorph.key.clone(),
                                allomorph.label.clone(),
                            )),
                            morpheme: Some(StructuralLocator::new(morpheme.key, morpheme.label)),
                            direction: pg_stats::Direction::Analysis,
                            attempts: 1,
                            work: 2,
                            work_steps: 0,
                            outputs: 0,
                            not_applied: 0,
                            no_root: 0,
                            surface_mismatch: 0,
                            uses: 0,
                            self_time_ns: 5,
                        },
                        FactRecord {
                            object_key: circumfix_rule.key.clone(),
                            object_kind: ObjectKind::MorphRule,
                            object_label: circumfix_rule.label.clone(),
                            identity_quality: IdentityQuality::Authored,
                            stratum: Some(StructuralLocator::new(
                                circumfix_stratum.key,
                                circumfix_stratum.label,
                            )),
                            allomorph: Some(StructuralLocator::new(
                                circumfix_allomorph.key,
                                circumfix_allomorph.label,
                            )),
                            morpheme: None,
                            direction: pg_stats::Direction::Analysis,
                            attempts: 2,
                            work: 9,
                            work_steps: 0,
                            outputs: 1,
                            not_applied: 0,
                            no_root: 0,
                            surface_mismatch: 0,
                            uses: 1,
                            self_time_ns: 7,
                        },
                        FactRecord {
                            object_key: compound_rule.key.clone(),
                            object_kind: ObjectKind::MorphRule,
                            object_label: compound_rule.label.clone(),
                            identity_quality: IdentityQuality::Authored,
                            stratum: None,
                            allomorph: None,
                            morpheme: None,
                            direction: pg_stats::Direction::Analysis,
                            attempts: 1,
                            work: 3,
                            work_steps: 0,
                            outputs: 1,
                            not_applied: 0,
                            no_root: 0,
                            surface_mismatch: 0,
                            uses: 1,
                            self_time_ns: 2,
                        },
                        FactRecord {
                            object_key: guesser.key.clone(),
                            object_kind: ObjectKind::Guesser,
                            object_label: guesser.label.clone(),
                            identity_quality: IdentityQuality::Synthetic,
                            stratum: None,
                            allomorph: None,
                            morpheme: None,
                            direction: pg_stats::Direction::Analysis,
                            attempts: 1,
                            work: 1,
                            work_steps: 0,
                            outputs: 1,
                            not_applied: 0,
                            no_root: 0,
                            surface_mismatch: 0,
                            uses: 1,
                            self_time_ns: 1,
                        },
                        FactRecord {
                            object_key: "parser:surface_match".into(),
                            object_kind: ObjectKind::Parser,
                            object_label: "parser: surface_match".into(),
                            identity_quality: IdentityQuality::Synthetic,
                            stratum: None,
                            allomorph: None,
                            morpheme: None,
                            direction: pg_stats::Direction::Synthesis,
                            attempts: 0,
                            work: 0,
                            work_steps: 3,
                            outputs: 0,
                            not_applied: 0,
                            no_root: 0,
                            surface_mismatch: 0,
                            uses: 0,
                            self_time_ns: 1,
                        },
                        FactRecord {
                            object_key: "unattributed".into(),
                            object_kind: ObjectKind::Unattributed,
                            object_label: "Unattributed".into(),
                            identity_quality: IdentityQuality::Synthetic,
                            stratum: None,
                            allomorph: None,
                            morpheme: None,
                            direction: pg_stats::Direction::Unattributed,
                            attempts: 0,
                            work: 0,
                            work_steps: 5,
                            outputs: 0,
                            not_applied: 0,
                            no_root: 0,
                            surface_mismatch: 0,
                            uses: 0,
                            self_time_ns: 0,
                        },
                    ],
                },
                WordRecord {
                    gates: None,
                    form: "capped-form".into(),
                    elapsed_ns: 30,
                    work: 0,
                    passes: 2,
                    capped: true,
                    timed_out: false,
                    invalid_shape: false,
                    facts: Vec::new(),
                },
                WordRecord {
                    gates: None,
                    form: "timed-out-form".into(),
                    elapsed_ns: 40,
                    work: 0,
                    passes: 3,
                    capped: false,
                    timed_out: true,
                    invalid_shape: false,
                    facts: Vec::new(),
                },
                WordRecord {
                    gates: None,
                    form: "invalid-shape-form".into(),
                    elapsed_ns: 10,
                    work: 0,
                    passes: 0,
                    capped: false,
                    timed_out: false,
                    invalid_shape: true,
                    facts: Vec::new(),
                },
            ],
        )
        .unwrap();
    cache.checkpoint_and_close().unwrap();

    let compile_options = pg_grammar::compile::CompileOptions::default();
    let compile_options_json = compile_options.canonical_projection_json();
    let fingerprint = pg_assess::model_fingerprint(
        pg_assess::SourceKind::Snapshot,
        std::str::from_utf8(&source).unwrap(),
        producer().compiler_version,
    )
    .unwrap();
    let cache_bytes = std::fs::read(&cache_path).unwrap();
    let words = vec![
        "kuma".to_string(),
        "capped-form".to_string(),
        "timed-out-form".to_string(),
        "invalid-shape-form".to_string(),
        "missing-form".to_string(),
    ];
    let word_bytes = serde_json::to_vec(&words).unwrap();
    let manifest = serde_json::json!({
        "schema": "pangloss.batch-stats-manifest",
        "schemaVersion": 3,
        "source": {
            "kind": "snapshot",
            "source_sha256": pg_assess::source_sha256(&source),
            "grammar_hash": snapshot.grammar_hash(),
            "model_fingerprint": fingerprint,
            "compile_options_json": compile_options_json,
        },
        "compiler": {
            "version": producer().compiler_version,
            "build_identity": producer().build_identity,
        },
        "cache": {
            "sha256": pg_assess::source_sha256(&cache_bytes),
            "bytes": cache_bytes.len(),
            "schema_version": if compact { pg_stats::COMPACT_SCHEMA_VERSION } else { pg_stats::SCHEMA_VERSION },
            "counter_semantics_version": pg_stats::COUNTER_SEMANTICS_VERSION,
        },
        "run": {
            "id": run_id,
            "engine": "hc",
            "grammar_hash": snapshot.grammar_hash(),
            "options_hash": options_hash,
            "options_json": options_json,
        },
        "batch": {
            "engine": "hc",
            "threads": 1,
            "work_cap": "20000000",
            "search_budget_semantics": 3,
            "word_timeout_ms": null,
            "guess": false,
            "always_enforce_final_templates": false,
            "start": 0,
            "analyses_requested": false,
        },
        "input": {
            "word_count": words.len(),
            "word_list_sha256": pg_assess::source_sha256(&word_bytes),
            "words": words,
        },
        "completion": {
            "requested": words.len(),
            "complete": 1,
            "incomplete": 2,
            "invalid_shape": 1,
            "missing": 1,
            "words": [{
                "index": 0,
                "form": "kuma",
                "status": "complete",
                "capped": false,
                "timed_out": false,
                "invalid_shape": false,
            }, {
                "index": 1,
                "form": "capped-form",
                "status": "incomplete",
                "capped": true,
                "timed_out": false,
                "invalid_shape": false,
            }, {
                "index": 2,
                "form": "timed-out-form",
                "status": "incomplete",
                "capped": false,
                "timed_out": true,
                "invalid_shape": false,
            }, {
                "index": 3,
                "form": "invalid-shape-form",
                "status": "invalid_shape",
                "capped": false,
                "timed_out": false,
                "invalid_shape": true,
            }, {
                "index": 4,
                "form": "missing-form",
                "status": "missing",
                "capped": false,
                "timed_out": false,
                "invalid_shape": false,
            }],
        },
    });
    std::fs::write(
        &manifest_path,
        serde_json::to_vec_pretty(&manifest).unwrap(),
    )
    .unwrap();

    let result = pg_facts::write_facts_with_stats(
        &source,
        context(),
        &output,
        producer(),
        pg_facts::StatsInput::new(&cache_path, &manifest_path),
    )
    .unwrap();
    assert_eq!(result.schema_version, 10);
    assert_eq!(
        result
            .sections
            .iter()
            .find(|s| s.section == "stats")
            .unwrap()
            .status,
        "complete"
    );
    ExportedStatsRun {
        temp,
        output,
        source,
        cache_path,
        manifest_path,
        circumfix_rule,
        compound_rule,
    }
}

#[test]
fn stats_objects_join_compiled_output() {
    let run = write_exported_stats_run();
    let db = Connection::open(&run.output).unwrap();
    // Compiled kinds join to compiled_output by the shared key; pseudo-objects join to nothing.
    let unjoined_objects: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM stats_object WHERE kind IN ('morph_rule', 'phon_rule', 'lex_entry') AND output_id IS NULL",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(unjoined_objects, 0);
    let key_mismatches: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM stats_object o JOIN compiled_output c USING (output_id) WHERE o.key <> c.key",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(key_mismatches, 0);
    let joined_pseudo: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM stats_object WHERE kind IN ('guesser', 'overlay', 'root_index') AND output_id IS NOT NULL",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(joined_pseudo, 0);
    let unjoined_allomorphs: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM stats_allomorph WHERE allomorph_id > 0 AND key <> 'guesser#allo' AND output_id IS NULL",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(unjoined_allomorphs, 0);
    // Every compiled slot carries a surface ordinal on its own side of the stem.
    let surface_violations: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM template_slot WHERE compiled_order IS NOT NULL AND (surface_ordinal IS NULL OR (side='prefix' AND surface_ordinal >= 0) OR (side='suffix' AND surface_ordinal <= 0))",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(surface_violations, 0);
}

#[test]
fn exports_one_validated_frozen_stats_run_with_support_and_source_bridges() {
    let ExportedStatsRun {
        temp,
        output,
        source,
        cache_path,
        manifest_path,
        circumfix_rule,
        compound_rule,
        ..
    } = write_exported_stats_run();
    let db = Connection::open(&output).unwrap();
    assert_eq!(
        db.query_row(
            "SELECT COUNT(*) FROM stats_object WHERE kind='parser'",
            [],
            |row| row.get::<_, i64>(0)
        )
        .unwrap(),
        0,
        "parser work remains in the cache, outside the grammar-object projection"
    );
    assert_eq!(
        db.query_row(
            "SELECT f.uses FROM stats_fact f JOIN stats_object o USING (object_id) WHERE o.kind='lex_entry'",
            [],
            |row| row.get::<_, i64>(0),
        )
            .unwrap(),
        0,
        "a measured zero remains a numeric zero"
    );
    assert_eq!(
        db.query_row(
            "SELECT support FROM stats_counter_support WHERE object_kind='lex_entry' AND counter='uses' AND direction='both'",
            [],
            |row| row.get::<_, String>(0),
        )
        .unwrap(),
        "measured"
    );
    assert_eq!(
        db.query_row(
            "SELECT support FROM stats_counter_support WHERE object_kind='phon_rule' AND counter='uses' AND direction='both'",
            [],
            |row| row.get::<_, String>(0),
        )
        .unwrap(),
        "measured",
        "this frozen run records semantics with phonological uses instrumentation"
    );
    assert_eq!(
        db.query_row(
            "SELECT s.source_guid FROM stats_object_source s JOIN stats_object o USING (object_id) WHERE o.kind='lex_entry' AND s.source_kind='entry' AND s.role='owner_entry'",
            [],
            |row| row.get::<_, String>(0),
        )
        .unwrap(),
        ENTRY_ROOT
    );
    assert_eq!(
        db.query_row("SELECT COUNT(*) FROM stats_fact", [], |row| row
            .get::<_, i64>(0))
            .unwrap(),
        4,
        "each cache fact must be projected exactly once"
    );
    let word_statuses: Vec<(String, String)> = db
        .prepare("SELECT form, status FROM stats_word ORDER BY word_id")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        word_statuses,
        vec![
            ("kuma".into(), "complete".into()),
            ("capped-form".into(), "incomplete".into()),
            ("timed-out-form".into(), "incomplete".into()),
            ("invalid-shape-form".into(), "invalid_shape".into()),
            ("missing-form".into(), "not_attempted".into()),
        ],
        "cap, timeout, invalid-shape and missing states remain distinct"
    );
    assert_eq!(
        db.query_row(
            "SELECT COUNT(*) FROM stats_fact f JOIN stats_word w USING (word_id) WHERE w.status <> 'complete'",
            [],
            |row| row.get::<_, i64>(0),
        )
        .unwrap(),
        0,
        "no counter row should make an incomplete, invalid, or missing word look measured"
    );
    let (missing_status, missing_elapsed, missing_passes): (String, Option<i64>, Option<i64>) = db
        .query_row(
            "SELECT status, elapsed_ns, passes FROM stats_word WHERE form='missing-form'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(missing_status, "not_attempted");
    assert_eq!((missing_elapsed, missing_passes), (None, None));
    let msa_roles: Vec<String> = db
        .prepare("SELECT role FROM stats_object_source WHERE source_kind='msa' AND source_guid=?1 ORDER BY role")
        .unwrap()
        .query_map([MSA_CIRCUMFIX], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(msa_roles, vec!["morpheme_msa"]);
    let entry_roles: Vec<String> = db
        .prepare("SELECT role FROM stats_object_source WHERE object_id=(SELECT object_id FROM stats_object WHERE key=?1 AND kind='morph_rule') AND source_kind='entry' AND source_guid=?2 ORDER BY role")
        .unwrap()
        .query_map([circumfix_rule.key.as_str(), ENTRY_CIRCUMFIX], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        entry_roles,
        vec!["msa_owner_entry", "source_form_owner_entry"]
    );
    let root_entry_key: String = db
        .query_row(
            "SELECT key FROM compiled_output WHERE kind='lex_entry' AND key LIKE ?1",
            [format!("lex_entry:{MSA_ROOT}#{ENTRY_ROOT}@%")],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        db.query_row(
            "SELECT s.source_allomorph_guid FROM stats_fact f JOIN stats_object o USING (object_id) JOIN stats_allomorph_source s USING (allomorph_id) WHERE o.kind='lex_entry' AND o.key=?1 AND s.source_ordinal=0",
            [root_entry_key.as_str()],
            |row| row.get::<_, String>(0),
        )
        .unwrap(),
        ALLO_ROOT_ALT,
        "a reordered authored allomorph retains its exact source GUID at the compiled order"
    );
    let compound_source: (String, String, String) = db
        .query_row(
            "SELECT s.source_kind, s.source_guid, s.role FROM stats_object_source s JOIN stats_object o USING (object_id) WHERE o.key=?1 AND o.kind='morph_rule'",
            [compound_rule.key.as_str()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(
        compound_source,
        (
            "compoundRule".into(),
            COMPOUND_RULE.into(),
            "compound_rule".into(),
        ),
        "an authored compound rule keeps its exact typed source bridge"
    );
    assert_eq!(
        db.query_row(
            "SELECT identity_quality FROM stats_object WHERE key='guesser'",
            [],
            |row| row.get::<_, String>(0),
        )
        .unwrap(),
        "synthetic"
    );
    let (guess_stratum, guess_allomorph, guess_morpheme): (i64, i64, i64) = db
        .query_row(
            "SELECT f.stratum_id, f.allomorph_id, o.morpheme_id FROM stats_fact f JOIN stats_object o USING (object_id) WHERE o.key='guesser'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(
        (guess_stratum, guess_allomorph, guess_morpheme),
        (0, 0, 0),
        "synthetic guesser facts use explicit not-applicable dimension sentinels"
    );
    assert_eq!(
        db.query_row(
            "SELECT COUNT(*) FROM stats_allomorph WHERE allomorph_id=0 AND key IS NULL AND identity_quality IS NULL",
            [],
            |row| row.get::<_, i64>(0),
        )
        .unwrap(),
        1
    );
    let circumfix_sources: Vec<(i64, String, String)> = db
        .prepare("SELECT s.source_ordinal, s.source_allomorph_guid, s.role FROM stats_fact f JOIN stats_object o USING (object_id) JOIN stats_allomorph_source s USING (allomorph_id) WHERE o.kind='morph_rule' AND o.key=?1 ORDER BY s.source_ordinal")
        .unwrap()
        .query_map([circumfix_rule.key.as_str()], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        circumfix_sources,
        vec![
            (0, ALLO_CIRCUMFIX_PREFIX.into(), "prefix".into()),
            (1, ALLO_CIRCUMFIX_SUFFIX.into(), "suffix".into()),
        ],
        "a compiled circumfix product retains both typed source halves"
    );
    assert_eq!(
        db.query_row(
            "SELECT SUM(f.work) FROM stats_fact f JOIN stats_object o USING (object_id) WHERE o.key=?1 AND EXISTS (SELECT 1 FROM stats_allomorph_source s WHERE s.allomorph_id=f.allomorph_id AND s.source_allomorph_guid IN (?2, ?3))",
            [circumfix_rule.key.as_str(), ALLO_CIRCUMFIX_PREFIX, ALLO_CIRCUMFIX_SUFFIX],
            |row| row.get::<_, i64>(0),
        )
        .unwrap(),
        9,
        "joining the two circumfix halves must not double its work"
    );
    let manifest_digest: String = db
        .query_row("SELECT run_manifest_sha256 FROM artifact_meta", [], |row| {
            row.get(0)
        })
        .unwrap();
    let manifest_bytes = std::fs::read(&manifest_path).unwrap();
    assert_eq!(manifest_digest, pg_assess::source_sha256(&manifest_bytes));

    let repeated_output = temp.path().join("facts-repeat.sqlite");
    pg_facts::write_facts_with_stats(
        &source,
        context(),
        &repeated_output,
        producer(),
        pg_facts::StatsInput::new(&cache_path, &manifest_path),
    )
    .unwrap();
    assert_eq!(
        std::fs::read(&output).unwrap(),
        std::fs::read(&repeated_output).unwrap(),
        "identical frozen input and producer identity must produce identical database bytes"
    );

    drop(db);
    Connection::open(&cache_path)
        .unwrap()
        .execute("UPDATE run SET counter_semantics=3", [])
        .unwrap();
    let legacy_bytes = std::fs::read(&cache_path).unwrap();
    let mut legacy_manifest: serde_json::Value = serde_json::from_slice(&manifest_bytes).unwrap();
    legacy_manifest["cache"]["counter_semantics_version"] = serde_json::json!(3);
    legacy_manifest["cache"]["bytes"] = serde_json::json!(legacy_bytes.len());
    legacy_manifest["cache"]["sha256"] = serde_json::json!(pg_assess::source_sha256(&legacy_bytes));
    std::fs::write(
        &manifest_path,
        serde_json::to_vec(&legacy_manifest).unwrap(),
    )
    .unwrap();
    let legacy_output = temp.path().join("legacy-facts.sqlite");
    pg_facts::write_facts_with_stats(
        &source,
        context(),
        &legacy_output,
        producer(),
        pg_facts::StatsInput::new(&cache_path, &manifest_path),
    )
    .unwrap();
    let legacy = Connection::open(legacy_output).unwrap();
    let support: (i64, String) = legacy.query_row(
        "SELECT counter_semantics, support FROM stats_counter_support WHERE object_kind='phon_rule' AND counter='uses' AND direction='both'",
        [], |row| Ok((row.get(0)?, row.get(1)?)),
    ).unwrap();
    assert_eq!(
        support,
        (3, "not_wired".into()),
        "legacy support belongs to the frozen run"
    );
}

fn morpheme_stratum(
    grammar: &pg_grammar::model::Grammar,
    id: pg_grammar::model::MorphemeId,
) -> pg_grammar::model::StratumId {
    grammar.morphemes[id.0 as usize].stratum
}

#[test]
fn facts_schema_version_is_10() {
    let temp = tempfile::tempdir().unwrap();
    let output = temp.path().join("grammar-facts.sqlite");
    let result = build(&output, snapshot().to_json().as_bytes(), context()).unwrap();
    assert_eq!(result.schema_version, 10);
    let db = Connection::open(output).unwrap();
    let user_version: i64 = db
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    assert_eq!(user_version, 10);
    let meta_version: i64 = db
        .query_row(
            "SELECT schema_version FROM artifact_meta WHERE singleton=1",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(meta_version, 10);
}

#[test]
fn facts_hold_no_non_grammar_objects() {
    let temp = tempfile::tempdir().unwrap();
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../pg-fwdata/tests/data/fixture.fwdata");
    let source = std::fs::read_to_string(&fixture).unwrap();
    let text_guid = "00000000-0000-0000-0000-0000000000e1";
    let wordform_guid = "00000000-0000-0000-0000-0000000000e2";
    let injected = format!(
        "<rt class=\"Text\" guid=\"{text_guid}\"/><rt class=\"WfiWordform\" guid=\"{wordform_guid}\"/>"
    );
    let variant = source.replacen(
        "</languageproject>",
        &format!("{injected}</languageproject>"),
        1,
    );
    let variant_path = temp.path().join("source.fwdata");
    std::fs::write(&variant_path, variant).unwrap();
    let (imported, _) = pg_fwdata::import_file(&variant_path).unwrap();
    let provenance = &imported.conversion_provenance;
    let grammar_objects = provenance
        .source_objects
        .iter()
        .filter(|object| object.inventory_kind.is_some())
        .count() as i64;
    assert!(provenance.source_objects.len() as i64 > grammar_objects);
    let text_occurrences = provenance
        .source_census
        .class_occurrences
        .get("Text")
        .copied()
        .unwrap_or_default() as i64;
    assert_eq!(text_occurrences, 1);
    let total_occurrences = provenance.source_census.total_occurrences as i64;

    let imported_path = temp.path().join("imported.sqlite");
    build(&imported_path, imported.to_json().as_bytes(), context()).unwrap();
    let db = Connection::open(imported_path).unwrap();
    let rows: i64 = db
        .query_row("SELECT COUNT(*) FROM source_object", [], |row| row.get(0))
        .unwrap();
    assert_eq!(rows, grammar_objects);
    let non_grammar_rows: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM source_object WHERE canonical_guid IN (?1, ?2)",
            [text_guid, wordform_guid],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(non_grammar_rows, 0);
    let non_grammar_facts: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM load_fact WHERE subject_kind='sourceObject' \
             AND subject_guid IN (?1, ?2)",
            [text_guid, wordform_guid],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(non_grammar_facts, 0);
    let census_total: i64 = db
        .query_row(
            "SELECT total_occurrences FROM source_census WHERE singleton=1",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(census_total, total_occurrences);
    let text_class_count: i64 = db
        .query_row(
            "SELECT occurrences FROM source_class_count WHERE class_name='Text'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(text_class_count, text_occurrences);
}

fn uppercase_guids(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::String(text) => {
            if pg_snapshot::canonical_guid(text).is_some() {
                *text = text.to_ascii_uppercase();
            }
        }
        serde_json::Value::Array(items) => items.iter_mut().for_each(uppercase_guids),
        serde_json::Value::Object(map) => map.values_mut().for_each(uppercase_guids),
        _ => {}
    }
}

fn table_rows(db: &Connection, table: &str) -> Vec<String> {
    let mut statement = db.prepare(&format!("SELECT * FROM \"{table}\"")).unwrap();
    let columns = statement.column_count();
    let mut rows: Vec<String> = statement
        .query_map([], |row| {
            let values: Vec<rusqlite::types::Value> =
                (0..columns).map(|index| row.get(index).unwrap()).collect();
            Ok(format!("{values:?}"))
        })
        .unwrap()
        .map(Result::unwrap)
        .collect();
    rows.sort();
    rows
}

#[test]
fn uppercase_guids_keep_features_and_joins() {
    let temp = tempfile::tempdir().unwrap();
    let lower_json = environment_snapshot().to_json();
    let mut value: serde_json::Value = serde_json::from_str(&lower_json).unwrap();
    uppercase_guids(&mut value);
    let upper_json = value.to_string();
    assert_ne!(upper_json, lower_json);

    let lower_path = temp.path().join("lower.sqlite");
    let upper_path = temp.path().join("upper.sqlite");
    build(&lower_path, lower_json.as_bytes(), context()).unwrap();
    let result = build(&upper_path, upper_json.as_bytes(), context()).unwrap();
    assert_eq!(result.compile_status, "completed");
    let db = Connection::open(&upper_path).unwrap();

    for guid in [NC_VOICED, PHONEME_K] {
        let features: i64 = db
            .query_row(
                "SELECT COUNT(*) FROM feature_structure WHERE owner_guid=?1",
                [guid],
                |row| row.get(0),
            )
            .unwrap();
        assert!(features > 0, "no feature structure for {guid}");
    }
    let parse_status: String = db
        .query_row(
            "SELECT parse_status FROM environment WHERE guid=?1",
            [ENV_VALID],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(parse_status, "valid");

    let mut statement = db
        .prepare(
            "SELECT m.name, p.name FROM sqlite_master AS m, pragma_table_info(m.name) AS p \
             WHERE m.type='table' AND p.name LIKE '%guid'",
        )
        .unwrap();
    let guid_columns: Vec<(String, String)> = statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert!(!guid_columns.is_empty());
    for (table, column) in &guid_columns {
        let upper: i64 = db
            .query_row(
                &format!(
                    "SELECT COUNT(*) FROM \"{table}\" WHERE \"{column}\" <> lower(\"{column}\")"
                ),
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(upper, 0, "{table}.{column} holds uppercase GUIDs");
    }

    let lower_db = Connection::open(&lower_path).unwrap();
    let mut tables = statement_tables(&lower_db);
    tables.retain(|table| table != "artifact_meta");
    for table in tables {
        assert_eq!(
            table_rows(&db, &table),
            table_rows(&lower_db, &table),
            "{table} differs between uppercase and lowercase input"
        );
    }
}

fn statement_tables(db: &Connection) -> Vec<String> {
    let mut statement = db
        .prepare("SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'")
        .unwrap();
    statement
        .query_map([], |row| row.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

/// Morph-type GUIDs that pg-fwdata matches case-sensitively, so they stay lowercase in both variants.
fn importer_matches_lowercase_only(window: &str) -> bool {
    window.starts_with("d7f713")
        || matches!(
            window,
            "c2d140e5-7ca9-41f4-a69a-22fc7049dd2c"
                | "56db04bf-3d58-44cc-b292-4c8aa68538f4"
                | "a23b6faa-1052-4f4d-984b-4b338bdaf95f"
                | "0cc8c35a-cee9-434d-be58-5d29130fba5b"
                | "af6537b0-7175-4387-ba6a-36547d37fb13"
                | "18d9b1c3-b5b6-4c07-b92c-2fe1d2281bd4"
                | "3433683d-08a9-4bae-ae53-2a7798f64068"
        )
}

fn recase_guid_text(text: &str, upper: bool) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(character) = rest.chars().next() {
        match rest.get(..36) {
            Some(window) if pg_snapshot::canonical_guid(window).is_some() => {
                let cased = if upper && !importer_matches_lowercase_only(window) {
                    window.to_ascii_uppercase()
                } else {
                    window.to_ascii_lowercase()
                };
                out.push_str(&cased);
                rest = &rest[36..];
            }
            _ => {
                out.push(character);
                rest = &rest[character.len_utf8()..];
            }
        }
    }
    out
}

fn has_uppercase_guid(text: &str) -> bool {
    text.char_indices().any(|(index, _)| {
        text.get(index..)
            .and_then(|rest| rest.get(..36))
            .is_some_and(|window| {
                pg_snapshot::canonical_guid(window).is_some()
                    && window.bytes().any(|byte| byte.is_ascii_uppercase())
            })
    })
}

fn table_rows_except(db: &Connection, table: &str, excluded: &[&str]) -> Vec<String> {
    let mut names = db
        .prepare("SELECT name FROM pragma_table_info(?1)")
        .unwrap();
    let columns: Vec<String> = names
        .query_map([table], |row| row.get(0))
        .unwrap()
        .map(Result::unwrap)
        .filter(|name: &String| !excluded.contains(&name.as_str()))
        .collect();
    let select = columns
        .iter()
        .map(|name| format!("\"{name}\""))
        .collect::<Vec<_>>()
        .join(", ");
    let mut statement = db
        .prepare(&format!("SELECT {select} FROM \"{table}\""))
        .unwrap();
    let mut rows: Vec<String> = statement
        .query_map([], |row| {
            let values: Vec<rusqlite::types::Value> = (0..columns.len())
                .map(|index| row.get(index).unwrap())
                .collect();
            Ok(format!("{values:?}"))
        })
        .unwrap()
        .map(Result::unwrap)
        .collect();
    rows.sort();
    rows
}

#[test]
fn uppercase_guid_snapshot_compiles_like_the_parser() {
    let temp = tempfile::tempdir().unwrap();
    let mut value: serde_json::Value =
        serde_json::from_str(&environment_snapshot().to_json()).unwrap();
    uppercase_guids(&mut value);
    let upper_json = value.to_string();
    let parsed = Snapshot::from_json(&upper_json).unwrap();
    let output = temp.path().join("facts.sqlite");
    let result = build(&output, upper_json.as_bytes(), context()).unwrap();
    assert_eq!(result.compile_status, "completed");
    assert_eq!(result.grammar_hash, parsed.grammar_hash());

    let compiled = pg_grammar::compile_project_with(&parsed, Default::default()).unwrap();
    let mut expected: Vec<(String, String)> = compiled
        .compiled_mappings
        .iter()
        .map(|mapping| {
            (
                recase_guid_text(&mapping.source_key, false),
                recase_guid_text(
                    &compiled.compiled_outputs[mapping.output_id as usize - 1].key,
                    false,
                ),
            )
        })
        .collect();
    expected.sort();
    assert!(!expected.is_empty());
    let db = Connection::open(output).unwrap();
    let mut statement = db
        .prepare("SELECT m.source_key, o.key FROM compiled_mapping m JOIN compiled_output o USING (output_id) ORDER BY 1, 2")
        .unwrap();
    let stored: Vec<(String, String)> = statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(stored, expected);
}

#[test]
fn uppercase_source_headers_publish_lowercase_facts() {
    let temp = tempfile::tempdir().unwrap();
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../pg-fwdata/tests/data/fixture.fwdata");
    // The importer resolves this dangling reference only in uppercase; dropping it keeps both spellings equal.
    let source = std::fs::read_to_string(&fixture).unwrap().replace(
        "<objsur guid=\"00000000-0000-0000-0000-0000000000ff\" t=\"r\" />",
        "",
    );
    // Same file name in both directories: the project name is derived from it.
    std::fs::create_dir(temp.path().join("upper")).unwrap();
    std::fs::create_dir(temp.path().join("lower")).unwrap();
    let upper_path = temp.path().join("upper").join("fixture.fwdata");
    let lower_path = temp.path().join("lower").join("fixture.fwdata");
    std::fs::write(&upper_path, recase_guid_text(&source, true)).unwrap();
    std::fs::write(&lower_path, recase_guid_text(&source, false)).unwrap();
    let (upper, _) = pg_fwdata::import_file(&upper_path).unwrap();
    let (lower, _) = pg_fwdata::import_file(&lower_path).unwrap();
    assert!(upper
        .conversion_provenance
        .source_objects
        .iter()
        .any(|object| has_uppercase_guid(&object.raw_guid)));

    let upper_db_path = temp.path().join("upper.sqlite");
    let lower_db_path = temp.path().join("lower.sqlite");
    build(&upper_db_path, upper.to_json().as_bytes(), context()).unwrap();
    build(&lower_db_path, lower.to_json().as_bytes(), context()).unwrap();
    let upper_db = Connection::open(upper_db_path).unwrap();
    let lower_db = Connection::open(lower_db_path).unwrap();

    let uppercase_raw: i64 = upper_db
        .query_row(
            "SELECT COUNT(*) FROM source_object WHERE raw_guid <> lower(raw_guid)",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(uppercase_raw > 0);

    for table in statement_tables(&upper_db) {
        if table == "artifact_meta" {
            continue;
        }
        let mut statement = upper_db
            .prepare(&format!("SELECT * FROM \"{table}\""))
            .unwrap();
        let columns = statement.column_count();
        let names: Vec<String> = (0..columns)
            .map(|index| statement.column_name(index).unwrap().to_string())
            .collect();
        let rows: Vec<Vec<rusqlite::types::Value>> = statement
            .query_map([], |row| (0..columns).map(|index| row.get(index)).collect())
            .unwrap()
            .map(Result::unwrap)
            .collect();
        for row in &rows {
            for (name, value) in names.iter().zip(row) {
                if name == "raw_guid" || name.ends_with("_json") {
                    continue;
                }
                if let rusqlite::types::Value::Text(text) = value {
                    assert!(
                        !has_uppercase_guid(text),
                        "{table}.{name} stores an uppercase GUID: {text}"
                    );
                }
            }
        }
    }

    for table in statement_tables(&lower_db) {
        if table == "artifact_meta" {
            continue;
        }
        let excluded: &[&str] = match table.as_str() {
            "source_census" => &["raw_guid", "ordered_header_sha256"],
            "load_fact" => &["effective_value_json"],
            "parser_config" => &["source_value_json", "effective_value_json"],
            _ => &["raw_guid"],
        };
        assert_eq!(
            table_rows_except(&upper_db, &table, excluded),
            table_rows_except(&lower_db, &table, excluded),
            "{table} differs between uppercase and lowercase source headers"
        );
    }
}

const MS_NUMBER: &str = "00000000-0000-0000-0000-0000000000b1";
const MS_SINGULAR: &str = "00000000-0000-0000-0000-0000000000b2";
const MS_PLURAL: &str = "00000000-0000-0000-0000-0000000000b3";
const INFL_CLASS: &str = "00000000-0000-0000-0000-0000000000b4";
const INFL_CLASS_UNDEFINED: &str = "00000000-0000-0000-0000-0000000000b5";
const STEM_NAME: &str = "00000000-0000-0000-0000-0000000000b6";
const STEM_NAME_UNDEFINED: &str = "00000000-0000-0000-0000-0000000000b7";
const ALLO_PROCESS: &str = "00000000-0000-0000-0000-0000000000b8";
const ALLO_DERIVED: &str = "00000000-0000-0000-0000-0000000000b9";
const MSA_DERIVED: &str = "00000000-0000-0000-0000-0000000000ba";
const ENTRY_DERIVED: &str = "00000000-0000-0000-0000-0000000000bb";
const SENSE_DERIVED: &str = "00000000-0000-0000-0000-0000000000bc";
const ENTRY_GATED_ORPHAN: &str = "00000000-0000-0000-0000-0000000000bd";
const SENSE_GATED_ORPHAN: &str = "00000000-0000-0000-0000-0000000000be";
const ALLO_GATED_ORPHAN: &str = "00000000-0000-0000-0000-0000000000bf";
const MSA_GATED_ORPHAN: &str = "00000000-0000-0000-0000-0000000000c0";

fn entry_mut<'a>(source: &'a mut Snapshot, guid: &str) -> &'a mut LexEntry {
    source
        .lexicon
        .entries
        .iter_mut()
        .find(|entry| entry.guid == guid)
        .unwrap()
}

fn allomorph_mut<'a>(source: &'a mut Snapshot, guid: &str) -> &'a mut Allomorph {
    source
        .lexicon
        .entries
        .iter_mut()
        .flat_map(|entry| entry.allomorphs.iter_mut())
        .find(|allomorph| allomorph.guid == guid)
        .unwrap()
}

/// The base fixture plus morphosyntactic features, an inflection class and a stem name.
fn gate_snapshot() -> Snapshot {
    let mut source = snapshot();
    source.feature_systems.morphosyntactic.closed_features = vec![ClosedFeature {
        guid: MS_NUMBER.into(),
        name: "Number".into(),
        abbreviation: "num".into(),
        values: vec![
            FeatureValueSymbol {
                guid: MS_SINGULAR.into(),
                name: "singular".into(),
                abbreviation: "sg".into(),
            },
            FeatureValueSymbol {
                guid: MS_PLURAL.into(),
                name: "plural".into(),
                abbreviation: "pl".into(),
            },
        ],
    }];
    let pos = &mut source.morphology.parts_of_speech[0];
    pos.inflection_classes = vec![InflectionClass {
        guid: INFL_CLASS.into(),
        name: "Class A".into(),
        abbreviation: "A".into(),
        children: Vec::new(),
    }];
    pos.stem_names = vec![StemName {
        guid: STEM_NAME.into(),
        name: "Region".into(),
        abbreviation: None,
        regions: vec![FeatureStructure {
            values: vec![FeatureValue {
                feature: MS_NUMBER.into(),
                value: FeatureValueKind::Closed {
                    value: MS_SINGULAR.into(),
                },
            }],
        }],
    }];
    let suffix = entry_mut(&mut source, ENTRY_SUFFIX);
    suffix.allomorphs.push(Allomorph {
        process: Some(AffixProcess {
            input: vec![PhonContext::Variable, PhonContext::Variable],
            output: vec![
                RuleMapping::CopyFromInput { part: 1 },
                RuleMapping::CopyFromInput { part: 2 },
            ],
        }),
        ..allomorph(ALLO_PROCESS, MorphType::Suffix, "")
    });
    source
}

type GateRow = (String, i64, Option<String>, String, Option<String>);

/// The authored gate rows of one allomorph: kind, ordinal, target, parser effect and reason.
fn gate_rows(db: &Connection, allomorph: &str) -> Vec<GateRow> {
    let mut statement = db
        .prepare(
            "SELECT gate_kind, ordinal, target_guid, parser_effect, reason_code FROM allomorph_gate \
             WHERE allomorph_guid = ?1 ORDER BY gate_kind, ordinal",
        )
        .unwrap();
    statement
        .query_map([allomorph], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
            ))
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

fn gate(
    kind: &str,
    ordinal: i64,
    target: Option<&str>,
    effect: &str,
    reason: Option<&str>,
) -> GateRow {
    (
        kind.into(),
        ordinal,
        target.map(str::to_owned),
        effect.into(),
        reason.map(str::to_owned),
    )
}

fn publish_gates(source: &Snapshot, name: &str) -> Connection {
    let temp = tempfile::tempdir().unwrap();
    let output = temp.path().join(name);
    build(
        &output,
        serde_json::to_vec(source).unwrap().as_slice(),
        context(),
    )
    .unwrap();
    Connection::open(output).unwrap()
}

#[test]
fn guid_shaped_stem_names_remain_verbatim_and_distinct_in_gate_signatures() {
    let mut source = gate_snapshot();
    let upper = "D7F71344-6E6E-4E5B-8E2A-0A1B2C3D4E5F";
    let lower = upper.to_ascii_lowercase();
    let stems = &mut source.morphology.parts_of_speech[0].stem_names;
    stems[0].name = upper.into();
    let mut second = stems[0].clone();
    second.guid = STEM_NAME_UNDEFINED.into();
    second.name = lower.clone();
    stems.push(second);
    allomorph_mut(&mut source, ALLO_ROOT).stem_name = Some(STEM_NAME.into());
    allomorph_mut(&mut source, ALLO_ROOT_TWO).stem_name = Some(STEM_NAME_UNDEFINED.into());
    let db = publish_gates(&source, "guid-stem-names.sqlite");
    let signature = |allomorph: &str| -> String {
        db.query_row(
            "SELECT gate_signature FROM compiled_output WHERE output_id=?1",
            [output_for_allomorph(&db, allomorph)],
            |row| row.get(0),
        )
        .unwrap()
    };
    let upper_signature = signature(ALLO_ROOT);
    let lower_signature = signature(ALLO_ROOT_TWO);
    assert_ne!(upper_signature, lower_signature);
    for (stem, name, signature) in [
        (STEM_NAME, upper, upper_signature),
        (STEM_NAME_UNDEFINED, lower.as_str(), lower_signature),
    ] {
        assert_eq!(signature, format!("mpr=;xmpr=;fs=[];stem={name}"));
        assert_eq!(
            db.query_row("SELECT name FROM stem_name WHERE guid=?1", [stem], |row| {
                row.get::<_, String>(0)
            })
            .unwrap(),
            name
        );
    }
}

#[test]
fn allomorph_form_class_matches_source_class() {
    let db = publish_gates(&gate_snapshot(), "form-class.sqlite");
    let class_of = |guid: &str| -> String {
        db.query_row(
            "SELECT form_class FROM allomorph WHERE guid = ?1",
            [guid],
            |row| row.get(0),
        )
        .unwrap()
    };
    assert_eq!(class_of(ALLO_ROOT), "stem");
    assert_eq!(class_of(ALLO_SUFFIX), "affix");
    assert_eq!(class_of(ALLO_PROCESS), "process");
}

#[test]
fn ms_env_part_of_speech_is_an_ignored_gate() {
    let mut source = gate_snapshot();
    allomorph_mut(&mut source, ALLO_SUFFIX).ms_env_part_of_speech = Some(POS.into());
    let db = publish_gates(&source, "part-of-speech.sqlite");
    assert_eq!(
        gate_rows(&db, ALLO_SUFFIX),
        vec![gate(
            "required_category",
            0,
            Some(POS),
            "ignored",
            Some("msEnvPartOfSpeechNotRead"),
        )]
    );
}

#[test]
fn inflection_classes_on_inflectional_affix_are_applied_and_derivational_are_ignored() {
    let mut source = gate_snapshot();
    allomorph_mut(&mut source, ALLO_SUFFIX).inflection_classes = vec![INFL_CLASS.into()];
    let mut derived = allomorph(ALLO_DERIVED, MorphType::Suffix, "ka");
    derived.inflection_classes = vec![INFL_CLASS.into()];
    source.lexicon.entries.push(entry(
        ENTRY_DERIVED,
        SENSE_DERIVED,
        derived,
        Msa::Derivational {
            guid: MSA_DERIVED.into(),
            from_part_of_speech: Some(POS.into()),
            to_part_of_speech: Some(POS.into()),
            from_features: None,
            to_features: None,
            from_inflection_class: None,
            to_inflection_class: None,
            from_exception_features: Vec::new(),
            to_exception_features: Vec::new(),
            from_stem_name: None,
        },
        "derived",
    ));
    let db = publish_gates(&source, "inflection-applied.sqlite");
    assert_eq!(
        gate_rows(&db, ALLO_SUFFIX),
        vec![gate(
            "inflection_class",
            0,
            Some(INFL_CLASS),
            "applied",
            None
        )]
    );
    assert_eq!(
        gate_rows(&db, ALLO_DERIVED),
        vec![gate(
            "inflection_class",
            0,
            Some(INFL_CLASS),
            "ignored",
            Some("derivationalMsaIgnoresAlloClasses"),
        )]
    );
}

#[test]
fn process_allomorph_inflection_classes_are_applied() {
    let mut source = gate_snapshot();
    allomorph_mut(&mut source, ALLO_PROCESS).inflection_classes = vec![INFL_CLASS.into()];
    let db = publish_gates(&source, "process-classes.sqlite");
    assert_eq!(
        gate_rows(&db, ALLO_PROCESS),
        vec![gate(
            "inflection_class",
            0,
            Some(INFL_CLASS),
            "applied",
            None
        )]
    );
}

#[test]
fn unresolved_inflection_class_gate_is_unresolved() {
    let mut source = gate_snapshot();
    allomorph_mut(&mut source, ALLO_SUFFIX).inflection_classes = vec![INFL_CLASS_UNDEFINED.into()];
    let db = publish_gates(&source, "unresolved-class.sqlite");
    assert_eq!(
        gate_rows(&db, ALLO_SUFFIX),
        vec![gate(
            "inflection_class",
            0,
            Some(INFL_CLASS_UNDEFINED),
            "unresolved",
            None,
        )]
    );
}

#[test]
fn required_features_gate_points_at_a_feature_structure() {
    let mut source = gate_snapshot();
    allomorph_mut(&mut source, ALLO_SUFFIX).ms_env_features = Some(FeatureStructure {
        values: vec![FeatureValue {
            feature: MS_NUMBER.into(),
            value: FeatureValueKind::Closed {
                value: MS_PLURAL.into(),
            },
        }],
    });
    let db = publish_gates(&source, "required-features.sqlite");
    assert_eq!(
        gate_rows(&db, ALLO_SUFFIX),
        vec![gate("required_features", 0, None, "applied", None)]
    );
    let (owner_kind, owner_guid, role, value): (String, String, String, String) = db
        .query_row(
            "SELECT fs.owner_kind, fs.owner_guid, fs.role, fa.value_guid \
             FROM allomorph_gate g JOIN feature_structure fs ON fs.fs_id = g.fs_id \
             JOIN feature_assignment fa ON fa.fs_id = fs.fs_id \
             WHERE g.allomorph_guid = ?1 AND g.gate_kind = 'required_features'",
            [ALLO_SUFFIX],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .unwrap();
    assert_eq!(
        (
            owner_kind.as_str(),
            owner_guid.as_str(),
            role.as_str(),
            value.as_str()
        ),
        ("allomorph", ALLO_SUFFIX, "required_features", MS_PLURAL)
    );
}

#[test]
fn stem_name_gate_is_applied_when_it_resolves_and_unresolved_otherwise() {
    let mut source = gate_snapshot();
    allomorph_mut(&mut source, ALLO_ROOT).stem_name = Some(STEM_NAME.into());
    allomorph_mut(&mut source, ALLO_ROOT_TWO).stem_name = Some(STEM_NAME_UNDEFINED.into());
    let db = publish_gates(&source, "stem-name.sqlite");
    assert_eq!(
        gate_rows(&db, ALLO_ROOT),
        vec![gate("stem_name", 0, Some(STEM_NAME), "applied", None)]
    );
    assert_eq!(
        gate_rows(&db, ALLO_ROOT_TWO),
        vec![gate(
            "stem_name",
            0,
            Some(STEM_NAME_UNDEFINED),
            "unresolved",
            None,
        )]
    );
}

#[test]
fn gate_of_an_owner_the_compiler_never_loaded_is_owner_not_loaded() {
    let mut source = gate_snapshot();
    let mut orphan = entry(
        ENTRY_GATED_ORPHAN,
        SENSE_GATED_ORPHAN,
        allomorph(ALLO_GATED_ORPHAN, MorphType::Suffix, "ni"),
        Msa::Inflectional {
            guid: MSA_GATED_ORPHAN.into(),
            part_of_speech: Some(POS.into()),
            slots: Vec::new(),
            features: None,
            exception_features: Vec::new(),
        },
        "orphan",
    );
    orphan.msas.clear();
    orphan.senses[0].msa = None;
    orphan.allomorphs[0].inflection_classes = vec![INFL_CLASS.into()];
    source.lexicon.entries.push(orphan);
    let db = publish_gates(&source, "owner-not-loaded.sqlite");
    assert_eq!(
        gate_rows(&db, ALLO_GATED_ORPHAN),
        vec![gate(
            "inflection_class",
            0,
            Some(INFL_CLASS),
            "owner_not_loaded",
            None,
        )]
    );
}

#[test]
fn msa_features_are_normalized_rows() {
    let mut source = gate_snapshot();
    if let Msa::Inflectional { features, .. } = &mut entry_mut(&mut source, ENTRY_SUFFIX).msas[0] {
        *features = Some(FeatureStructure {
            values: vec![FeatureValue {
                feature: MS_NUMBER.into(),
                value: FeatureValueKind::Closed {
                    value: MS_PLURAL.into(),
                },
            }],
        });
    } else {
        panic!("suffix fixture must have an inflectional MSA");
    }
    let db = publish_gates(&source, "msa-features.sqlite");
    let json_columns: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master m, pragma_table_info(m.name) p \
             WHERE m.type = 'table' AND p.name LIKE '%structure%' AND p.name LIKE '%json%'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(json_columns, 0);
    let legacy_table: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE name = 'msa_feature_structure'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(legacy_table, 0);
    let (fs_id, role): (i64, String) = db
        .query_row(
            "SELECT fs_id, role FROM feature_structure WHERE owner_kind = 'msa' AND owner_guid = ?1",
            [MSA_SUFFIX],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(role, "features");
    let value: String = db
        .query_row(
            "SELECT value_guid FROM feature_assignment WHERE fs_id = ?1",
            [fs_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(value, MS_PLURAL);
}

const ENTRY_GATE_CIRCUMFIX: &str = "00000000-0000-0000-0000-0000000000c1";
const SENSE_GATE_CIRCUMFIX: &str = "00000000-0000-0000-0000-0000000000c2";
const MSA_GATE_CIRCUMFIX: &str = "00000000-0000-0000-0000-0000000000c3";
const ALLO_GATE_PREFIX: &str = "00000000-0000-0000-0000-0000000000c4";
const ALLO_GATE_SUFFIX: &str = "00000000-0000-0000-0000-0000000000c5";

fn plural_number() -> FeatureStructure {
    FeatureStructure {
        values: vec![FeatureValue {
            feature: MS_NUMBER.into(),
            value: FeatureValueKind::Closed {
                value: MS_PLURAL.into(),
            },
        }],
    }
}

#[test]
fn circumfix_halves_publish_prefix_classes_applied_and_suffix_gates_ignored() {
    let mut source = gate_snapshot();
    let mut prefix = allomorph(ALLO_GATE_PREFIX, MorphType::Prefix, "ma");
    prefix.inflection_classes = vec![INFL_CLASS.into()];
    let mut suffix = allomorph(ALLO_GATE_SUFFIX, MorphType::Suffix, "u");
    suffix.inflection_classes = vec![INFL_CLASS.into()];
    suffix.ms_env_features = Some(plural_number());
    let mut circumfix = entry(
        ENTRY_GATE_CIRCUMFIX,
        SENSE_GATE_CIRCUMFIX,
        prefix,
        Msa::Inflectional {
            guid: MSA_GATE_CIRCUMFIX.into(),
            part_of_speech: Some(POS.into()),
            slots: Vec::new(),
            features: None,
            exception_features: Vec::new(),
        },
        "circumfix",
    );
    circumfix.lexeme_morph_type = MorphType::Circumfix;
    circumfix.allomorphs.push(suffix);
    source.lexicon.entries.push(circumfix);
    let db = publish_gates(&source, "circumfix-gates.sqlite");
    assert_eq!(
        gate_rows(&db, ALLO_GATE_PREFIX),
        vec![gate(
            "inflection_class",
            0,
            Some(INFL_CLASS),
            "applied",
            None
        )]
    );
    assert_eq!(
        gate_rows(&db, ALLO_GATE_SUFFIX),
        vec![
            gate(
                "inflection_class",
                0,
                Some(INFL_CLASS),
                "ignored",
                Some("circumfixSuffixClassesNotRead"),
            ),
            gate(
                "required_features",
                0,
                None,
                "ignored",
                Some("circumfixIgnoresAllomorphGates"),
            ),
        ]
    );
}

#[test]
fn uppercase_allomorph_guid_with_required_features_publishes_its_gate() {
    let mut source = gate_snapshot();
    let suffix = allomorph_mut(&mut source, ALLO_SUFFIX);
    suffix.guid = ALLO_SUFFIX.to_uppercase();
    suffix.ms_env_features = Some(plural_number());
    let db = publish_gates(&source, "uppercase-features.sqlite");
    assert_eq!(
        gate_rows(&db, ALLO_SUFFIX),
        vec![gate("required_features", 0, None, "applied", None)]
    );
}

#[test]
fn process_allomorph_required_features_is_not_attempted() {
    let mut source = gate_snapshot();
    allomorph_mut(&mut source, ALLO_PROCESS).ms_env_features = Some(plural_number());
    let db = publish_gates(&source, "process-features.sqlite");
    assert_eq!(
        gate_rows(&db, ALLO_PROCESS),
        vec![gate(
            "required_features",
            0,
            None,
            "not_attempted",
            Some("notAnAffixAllomorph"),
        )]
    );
}

type ProcessInputPatternRow = (
    i64,
    i64,
    Option<String>,
    Option<String>,
    Option<i64>,
    Option<String>,
    Option<String>,
);
type ProcessOutputRow = (i64, String, Option<i64>, Option<String>, Option<String>);
type CompoundRuleRow = (String, String, String, i64, Option<i64>, Option<i64>);
type CompoundSideRow = (String, String, Option<String>, Option<String>);

const PROCESS_ALLO: &str = "00000000-0000-0000-0000-0000000000d1";
const PROCESS_NC_ALLO: &str = "00000000-0000-0000-0000-0000000000d2";
const COMPOUND_ENDO: &str = "00000000-0000-0000-0000-0000000000d3";
const COMPOUND_EXO: &str = "00000000-0000-0000-0000-0000000000d4";
const COMPOUND_EXCEPTION: &str = "00000000-0000-0000-0000-0000000000d5";

fn process_snapshot(guid: &str, input: Vec<PhonContext>, output: Vec<RuleMapping>) -> Snapshot {
    let mut source = snapshot();
    entry_mut(&mut source, ENTRY_SUFFIX)
        .allomorphs
        .push(Allomorph {
            process: Some(AffixProcess { input, output }),
            ..allomorph(guid, MorphType::Suffix, "")
        });
    source
}

fn rewrite_snapshot() -> Snapshot {
    let mut source = snapshot();
    source.phonology.rules = vec![PhonologicalRule::Rewrite(RewriteRule {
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
            left_context: Some(PhonContext::Segment {
                phoneme: PHONEME_K.into(),
            }),
            right_context: Some(PhonContext::Boundary {
                marker: BOUNDARY_PLUS.into(),
            }),
            required_parts_of_speech: Vec::new(),
            required_rule_features: Vec::new(),
            excluded_rule_features: Vec::new(),
        }],
    })];
    source
}

#[test]
fn affix_process_parts_and_outputs_are_published() {
    let source = process_snapshot(
        PROCESS_ALLO,
        vec![PhonContext::Variable],
        vec![
            RuleMapping::CopyFromInput { part: 1 },
            RuleMapping::InsertSegments { text: "u".into() },
        ],
    );
    let db = publish_gates(&source, "process-parts.sqlite");
    let inputs: Vec<(i64, i64, Option<i64>)> = db
        .prepare("SELECT part, is_variable, pattern_root_id FROM affix_process_input WHERE allomorph_guid = ?1 ORDER BY part")
        .unwrap()
        .query_map([PROCESS_ALLO], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(inputs, vec![(1, 1, None)]);
    let outputs: Vec<ProcessOutputRow> = db
        .prepare("SELECT ordinal, kind, part, natural_class_guid, text FROM affix_process_output WHERE allomorph_guid = ?1 ORDER BY ordinal")
        .unwrap()
        .query_map([PROCESS_ALLO], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?))
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        outputs,
        vec![
            (0, "copy".into(), Some(1), None, None),
            (1, "insert_segments".into(), None, None, Some("u".into())),
        ]
    );
}

#[test]
fn natural_class_in_a_process_input_has_a_pattern_root() {
    let mut source = process_snapshot(
        PROCESS_NC_ALLO,
        vec![
            PhonContext::NaturalClass {
                natural_class: NC_C.into(),
                plus_variables: Vec::new(),
                minus_variables: Vec::new(),
            },
            PhonContext::Variable,
        ],
        vec![
            RuleMapping::InsertNaturalClass {
                natural_class: NC_C.into(),
            },
            RuleMapping::CopyFromInput { part: 2 },
        ],
    );
    source.phonology.natural_classes = vec![NaturalClass::Segments {
        guid: NC_C.into(),
        name: "C".into(),
        display_name: None,
        phonemes: vec![PHONEME_K.into()],
    }];
    let db = publish_gates(&source, "process-pattern-root.sqlite");
    let inputs: Vec<ProcessInputPatternRow> = db
        .prepare(
            "SELECT i.part, i.is_variable, r.owner_kind, r.role, r.ordinal, n.kind, n.natural_class_guid \
             FROM affix_process_input i \
             LEFT JOIN pattern_root r ON r.root_id = i.pattern_root_id \
             LEFT JOIN pattern_node n ON n.root_id = r.root_id AND n.parent_node_id IS NULL \
             WHERE i.allomorph_guid = ?1 ORDER BY i.part",
        )
        .unwrap()
        .query_map([PROCESS_NC_ALLO], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
                row.get(6)?,
            ))
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let root = |kind: &str| Some(kind.to_string());
    assert_eq!(
        inputs,
        vec![
            (
                1,
                0,
                root("affixProcess"),
                root("process_input"),
                Some(0),
                root("naturalClass"),
                Some(NC_C.into()),
            ),
            (2, 1, None, None, None, None, None),
        ]
    );
    let output_kind: String = db
        .query_row(
            "SELECT kind FROM affix_process_output WHERE allomorph_guid = ?1 AND ordinal = 0",
            [PROCESS_NC_ALLO],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(output_kind, "insert_class");
}

#[test]
fn compound_rules_publish_sides_and_head() {
    let mut source = snapshot();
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
                part_of_speech: Some(POS_VERB.into()),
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
    source
        .morphology
        .parser_parameters
        .compound_rule_max_applications = vec![CompoundRuleMaxApplications {
        compound_rule: COMPOUND_ENDO.into(),
        max_applications: 3,
    }];
    let db = publish_gates(&source, "compound-rules.sqlite");
    let rules: Vec<CompoundRuleRow> = db
        .prepare("SELECT guid, kind, name, disabled, head_last, max_applications FROM compound_rule ORDER BY guid")
        .unwrap()
        .query_map([], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?, row.get(5)?))
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        rules,
        vec![
            (
                COMPOUND_ENDO.into(),
                "endocentric".into(),
                "Endo rule".into(),
                0,
                Some(1),
                Some(3)
            ),
            (
                COMPOUND_EXO.into(),
                "exocentric".into(),
                "Exo rule".into(),
                1,
                None,
                None
            ),
        ]
    );
    let sides: Vec<CompoundSideRow> = db
        .prepare("SELECT rule_guid, side, category_guid, inflection_class_guid FROM compound_rule_side ORDER BY rule_guid, side")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let endo = |side: &str, category: Option<&str>, class: Option<&str>| {
        (
            COMPOUND_ENDO.to_string(),
            side.to_string(),
            category.map(str::to_owned),
            class.map(str::to_owned),
        )
    };
    let exo = |side: &str, category: Option<&str>| {
        (
            COMPOUND_EXO.to_string(),
            side.to_string(),
            category.map(str::to_owned),
            None,
        )
    };
    assert_eq!(
        sides,
        vec![
            endo("left", Some(POS), None),
            endo("outcome", Some(POS_VERB), Some(INFL_CLASS)),
            endo("right", Some(POS_VERB), None),
            exo("left", None),
            exo("outcome", Some(POS)),
            exo("right", None),
        ]
    );
    let exceptions: Vec<(String, String, i64, String)> = db
        .prepare("SELECT rule_guid, side, ordinal, target_guid FROM compound_rule_exception_feature ORDER BY rule_guid, side, ordinal")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        exceptions,
        vec![(
            COMPOUND_ENDO.into(),
            "left".into(),
            0,
            COMPOUND_EXCEPTION.into()
        )]
    );
}

#[test]
fn rewrite_rhs_links_its_change_and_context_roots() {
    let db = publish_gates(&rewrite_snapshot(), "rewrite-roots.sqlite");
    let roots: (Option<i64>, Option<i64>, Option<i64>) = db
        .query_row(
            "SELECT change_root_id, left_context_root_id, right_context_root_id FROM rewrite_rhs WHERE rule_guid = ?1 AND ordinal = 0",
            [RULE_REWRITE],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    let role_of = |root: Option<i64>| -> Option<(String, String, String, i64)> {
        root.map(|id| {
            db.query_row(
                "SELECT owner_kind, owner_guid, role, ordinal FROM pattern_root WHERE root_id = ?1",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .unwrap()
        })
    };
    let owner = |role: &str| {
        Some((
            "phonologicalRule".to_string(),
            RULE_REWRITE.to_string(),
            role.to_string(),
            0,
        ))
    };
    assert_eq!(
        (role_of(roots.0), role_of(roots.1), role_of(roots.2)),
        (
            owner("rewrite_sc"),
            owner("rewrite_left_context"),
            owner("rewrite_right_context")
        )
    );
}

#[test]
fn phonological_rules_have_names() {
    let db = publish_gates(&rewrite_snapshot(), "rule-names.sqlite");
    let name: String = db
        .query_row(
            "SELECT name FROM phonological_rule WHERE guid = ?1",
            [RULE_REWRITE],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(name, "k to m before V");
}

const STEM_NAME_EMPTY: &str = "00000000-0000-0000-0000-0000000000d1";
const EXCEPTION_FEATURE: &str = "00000000-0000-0000-0000-0000000000d2";
const INFL_TYPE: &str = "00000000-0000-0000-0000-0000000000d3";
const PLAIN_VARIANT_TYPE: &str = "00000000-0000-0000-0000-0000000000d4";
const VARIANT_REF: &str = "00000000-0000-0000-0000-0000000000d5";
const UNRESOLVED_COMPONENT: &str = "00000000-0000-0000-0000-0000000000d6";

fn infl_type(
    slots: Vec<String>,
    inflection_features: Option<FeatureStructure>,
) -> LexEntryInflType {
    LexEntryInflType {
        guid: INFL_TYPE.into(),
        name: "Irregular plural".into(),
        abbreviation: "irrPl".into(),
        gloss_prepend: "***".into(),
        gloss_append: "***".into(),
        slots,
        inflection_features,
    }
}

#[test]
fn stem_names_with_regions_are_published() {
    let mut source = gate_snapshot();
    source.morphology.parts_of_speech[0]
        .stem_names
        .push(StemName {
            guid: STEM_NAME_EMPTY.into(),
            name: "Empty".into(),
            abbreviation: Some("E".into()),
            regions: vec![FeatureStructure { values: Vec::new() }],
        });
    let db = publish_gates(&source, "stem-names.sqlite");
    let stem = |guid: &str| -> (String, String, Option<String>, i64) {
        db.query_row(
            "SELECT category_guid, name, abbreviation, nonempty_region_count FROM stem_name WHERE guid = ?1",
            [guid],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .unwrap()
    };
    assert_eq!(stem(STEM_NAME), (POS.into(), "Region".into(), None, 1));
    assert_eq!(
        stem(STEM_NAME_EMPTY),
        (POS.into(), "Empty".into(), Some("E".into()), 0)
    );
    let region: (i64, String, String) = db
        .query_row(
            "SELECT r.ordinal, f.owner_kind, f.role FROM stem_name_region r \
             JOIN feature_structure f ON f.fs_id = r.fs_id WHERE r.stem_name_guid = ?1",
            [STEM_NAME],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(region, (0, "stemName".into(), "region".into()));
    let empty_region_rows: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM stem_name_region WHERE stem_name_guid = ?1",
            [STEM_NAME_EMPTY],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(empty_region_rows, 1);
}

#[test]
fn exception_features_are_defined() {
    let mut source = snapshot();
    source.morphology.exception_features = vec![ExceptionFeature {
        guid: EXCEPTION_FEATURE.into(),
        name: "Hard stem".into(),
        abbreviation: "hard".into(),
    }];
    let db = publish_gates(&source, "exception-features.sqlite");
    let rows: Vec<(String, String, String)> = db
        .prepare("SELECT guid, name, abbreviation FROM exception_feature")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        rows,
        vec![(EXCEPTION_FEATURE.into(), "Hard stem".into(), "hard".into())]
    );
}

#[test]
fn irregular_inflection_types_carry_their_slots() {
    let mut source = snapshot();
    source.morphology.lex_entry_infl_types = vec![infl_type(
        vec![SLOT.into(), SLOT_TWO.into()],
        Some(plural_number()),
    )];
    let db = publish_gates(&source, "infl-types.sqlite");
    let (name, abbreviation, fs_id): (String, String, Option<i64>) = db
        .query_row(
            "SELECT name, abbreviation, fs_id FROM lex_entry_infl_type WHERE guid = ?1",
            [INFL_TYPE],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(
        (name.as_str(), abbreviation.as_str()),
        ("Irregular plural", "irrPl")
    );
    let owner: (String, String) = db
        .query_row(
            "SELECT owner_kind, role FROM feature_structure WHERE fs_id = ?1",
            [fs_id.expect("the infl type's features are published")],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(owner, ("inflType".into(), "features".into()));
    let slots: Vec<(i64, String)> = db
        .prepare("SELECT ordinal, slot_guid FROM lex_entry_infl_type_slot WHERE infl_type_guid = ?1 ORDER BY ordinal")
        .unwrap()
        .query_map([INFL_TYPE], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(slots, vec![(0, SLOT.into()), (1, SLOT_TWO.into())]);
}

#[test]
fn variant_links_name_component_and_types() {
    let mut source = snapshot();
    source.morphology.lex_entry_infl_types = vec![infl_type(Vec::new(), None)];
    entry_mut(&mut source, ENTRY_ROOT_TWO).entry_refs = vec![EntryRef::Variant {
        ref_type: RefType::Variant,
        guid: VARIANT_REF.into(),
        component_lexemes: vec![
            SENSE_ROOT.into(),
            ENTRY_ROOT.into(),
            UNRESOLVED_COMPONENT.into(),
        ],
        variant_entry_types: vec![INFL_TYPE.into(), PLAIN_VARIANT_TYPE.into()],
    }];
    let db = publish_gates(&source, "variants.sqlite");
    let components: Vec<(String, String, i64, String, String)> = db
        .prepare("SELECT variant_entry_guid, ref_guid, ordinal, component_guid, component_kind FROM entry_variant ORDER BY ordinal")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let component = |ordinal: i64, guid: &str, kind: &str| {
        (
            ENTRY_ROOT_TWO.into(),
            VARIANT_REF.into(),
            ordinal,
            guid.into(),
            kind.into(),
        )
    };
    assert_eq!(
        components,
        vec![
            component(0, SENSE_ROOT, "sense"),
            component(1, ENTRY_ROOT, "entry"),
            component(2, UNRESOLVED_COMPONENT, "unresolved"),
        ]
    );
    let types: Vec<(String, i64, String, i64)> = db
        .prepare("SELECT ref_guid, ordinal, type_guid, is_infl_type FROM entry_variant_type ORDER BY ordinal")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        types,
        vec![
            (VARIANT_REF.into(), 0, INFL_TYPE.into(), 1),
            (VARIANT_REF.into(), 1, PLAIN_VARIANT_TYPE.into(), 0),
        ]
    );
}

#[test]
fn complex_form_links_are_published_only_for_sense_less_entries() {
    let mut source = snapshot();
    let complex = |guid: &str| EntryRef::ComplexForm {
        ref_type: RefType::ComplexForm,
        guid: guid.into(),
        component_lexemes: vec![ENTRY_ROOT.into()],
        complex_entry_types: vec![PLAIN_VARIANT_TYPE.into()],
    };
    {
        let sense_less = entry_mut(&mut source, ENTRY_ROOT_TWO);
        sense_less.senses.clear();
        sense_less.entry_refs = vec![complex(VARIANT_REF)];
    }
    let with_senses = entry_mut(&mut source, ENTRY_ROOT);
    assert!(
        !with_senses.senses.is_empty(),
        "the control entry keeps its senses"
    );
    with_senses.entry_refs = vec![complex(UNRESOLVED_COMPONENT)];
    let db = publish_gates(&source, "complex-form-variants.sqlite");
    let links: Vec<(String, String, String, String)> = db
        .prepare("SELECT variant_entry_guid, ref_guid, component_guid, component_kind FROM entry_variant ORDER BY ordinal")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        links,
        vec![(
            ENTRY_ROOT_TWO.into(),
            VARIANT_REF.into(),
            ENTRY_ROOT.into(),
            "entry".into()
        )]
    );
    let type_rows: i64 = db
        .query_row("SELECT COUNT(*) FROM entry_variant_type", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(type_rows, 0, "a complex-form link has no variant types");
    let referenced: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM statement_reference WHERE role = 'variant_component' AND referrer_guid = ?1",
            [ENTRY_ROOT_TWO],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(referenced, 1);
}

const REF_EMPTY: &str = "00000000-0000-0000-0000-00000000ee01";
const REF_TYPES_ONLY: &str = "00000000-0000-0000-0000-00000000ee02";
const REF_NORMAL: &str = "00000000-0000-0000-0000-00000000ee03";
const REF_COMPLEX_ON_SENSED: &str = "00000000-0000-0000-0000-00000000ee04";

fn entry_ref_source() -> Snapshot {
    let mut source = snapshot();
    source.morphology.lex_entry_infl_types = vec![infl_type(Vec::new(), None)];
    entry_mut(&mut source, ENTRY_ROOT_TWO).entry_refs = vec![
        EntryRef::Variant {
            ref_type: RefType::Variant,
            guid: REF_EMPTY.into(),
            component_lexemes: Vec::new(),
            variant_entry_types: Vec::new(),
        },
        EntryRef::Variant {
            ref_type: RefType::Variant,
            guid: REF_TYPES_ONLY.into(),
            component_lexemes: Vec::new(),
            variant_entry_types: vec![INFL_TYPE.into(), PLAIN_VARIANT_TYPE.into()],
        },
        EntryRef::Variant {
            ref_type: RefType::Variant,
            guid: REF_NORMAL.into(),
            component_lexemes: vec![ENTRY_ROOT.into()],
            variant_entry_types: vec![PLAIN_VARIANT_TYPE.into()],
        },
    ];
    let sensed = entry_mut(&mut source, ENTRY_ROOT);
    assert!(
        !sensed.senses.is_empty(),
        "the complex-form owner has senses"
    );
    sensed.entry_refs = vec![EntryRef::ComplexForm {
        ref_type: RefType::ComplexForm,
        guid: REF_COMPLEX_ON_SENSED.into(),
        component_lexemes: vec![ENTRY_ROOT_TWO.into(), UNRESOLVED_COMPONENT.into()],
        complex_entry_types: vec![PLAIN_VARIANT_TYPE.into()],
    }];
    source
}

#[test]
fn every_entry_ref_has_one_row_in_full_and_light_facts() {
    let source = entry_ref_source();
    let bytes = serde_json::to_vec(&source).unwrap();
    let temp = tempfile::tempdir().unwrap();
    // ref, owner, ordinal, kind, components, variant types, complex types, published as variant
    let mut expected = vec![
        format!("{REF_EMPTY} {ENTRY_ROOT_TWO} 0 variant 0 0 0 1"),
        format!("{REF_TYPES_ONLY} {ENTRY_ROOT_TWO} 1 variant 0 2 0 1"),
        format!("{REF_NORMAL} {ENTRY_ROOT_TWO} 2 variant 1 1 0 1"),
        format!("{REF_COMPLEX_ON_SENSED} {ENTRY_ROOT} 0 complex_form 2 0 1 0"),
    ];
    expected.sort();
    for light in [false, true] {
        let path = temp.path().join(format!("entry-ref-{light}.sqlite"));
        build_as(&path, &bytes, light).unwrap();
        let db = Connection::open(path).unwrap();
        let mut rows: Vec<String> = db
            .prepare("SELECT ref_guid || ' ' || entry_guid || ' ' || ordinal || ' ' || ref_kind || ' ' || component_count || ' ' || variant_type_count || ' ' || complex_type_count || ' ' || published_as_variant FROM entry_ref")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        rows.sort();
        assert_eq!(rows, expected, "light={light}");
    }
}

#[test]
fn complex_form_refs_on_a_sense_less_entry_have_rows_published_as_variant() {
    let mut source = snapshot();
    {
        let entry = entry_mut(&mut source, ENTRY_ROOT_TWO);
        entry.senses.clear();
        entry.entry_refs = vec![
            EntryRef::ComplexForm {
                ref_type: RefType::ComplexForm,
                guid: REF_NORMAL.into(),
                component_lexemes: vec![ENTRY_ROOT.into()],
                complex_entry_types: vec![PLAIN_VARIANT_TYPE.into()],
            },
            EntryRef::ComplexForm {
                ref_type: RefType::ComplexForm,
                guid: REF_EMPTY.into(),
                component_lexemes: Vec::new(),
                complex_entry_types: vec![PLAIN_VARIANT_TYPE.into()],
            },
        ];
    }
    let bytes = serde_json::to_vec(&source).unwrap();
    let temp = tempfile::tempdir().unwrap();
    for light in [false, true] {
        let path = temp.path().join(format!("complex-{light}.sqlite"));
        build_as(&path, &bytes, light).unwrap();
        let db = Connection::open(path).unwrap();
        let mut rows: Vec<String> = db
            .prepare("SELECT ref_guid || ' ' || ref_kind || ' ' || component_count || ' ' || variant_type_count || ' ' || complex_type_count || ' ' || published_as_variant FROM entry_ref")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        rows.sort();
        let mut expected = vec![
            format!("{REF_NORMAL} complex_form 1 0 1 1"),
            format!("{REF_EMPTY} complex_form 0 0 1 1"),
        ];
        expected.sort();
        assert_eq!(rows, expected, "light={light}");
    }
}

#[test]
fn ref_kind_is_the_ref_type_even_when_a_ref_has_no_types() {
    let mut source = snapshot();
    entry_mut(&mut source, ENTRY_ROOT_TWO).entry_refs = vec![
        EntryRef::Variant {
            ref_type: RefType::ComplexForm,
            guid: REF_EMPTY.into(),
            component_lexemes: vec![ENTRY_ROOT.into()],
            variant_entry_types: Vec::new(),
        },
        EntryRef::Variant {
            ref_type: RefType::Variant,
            guid: REF_NORMAL.into(),
            component_lexemes: vec![ENTRY_ROOT.into()],
            variant_entry_types: Vec::new(),
        },
    ];
    let bytes = serde_json::to_vec(&source).unwrap();
    let temp = tempfile::tempdir().unwrap();
    for light in [false, true] {
        let path = temp.path().join(format!("ref-type-{light}.sqlite"));
        build_as(&path, &bytes, light).unwrap();
        let db = Connection::open(path).unwrap();
        let mut rows: Vec<(String, String)> = db
            .prepare("SELECT ref_guid, ref_kind FROM entry_ref")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        rows.sort();
        assert_eq!(
            rows,
            vec![
                (REF_EMPTY.to_string(), "complex_form".to_string()),
                (REF_NORMAL.to_string(), "variant".to_string()),
            ],
            "light={light}"
        );
    }
}

const ENV_SIDE_C_RIGHT: &str = "00000000-0000-0000-0000-0000000000b1";
const ENV_SIDE_CONSONANT_RIGHT: &str = "00000000-0000-0000-0000-0000000000b2";
const ENV_SIDE_V_SPACED: &str = "00000000-0000-0000-0000-0000000000b3";
const ENV_SIDE_V_COMPACT: &str = "00000000-0000-0000-0000-0000000000b4";
const ENV_SIDE_MULTI: &str = "00000000-0000-0000-0000-0000000000b5";
const NC_CONSONANT: &str = "00000000-0000-0000-0000-0000000000b6";
const PHONEME_U: &str = "00000000-0000-0000-0000-000000000102";
const PHONEME_BARRED_U: &str = "00000000-0000-0000-0000-000000000107";
const PHONEME_D: &str = "00000000-0000-0000-0000-000000000108";

/// `environment_snapshot` plus side-shape environments, referenced from a valid root allomorph.
fn side_snapshot() -> Snapshot {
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

fn side_row(db: &Connection, environment: &str, side: &str) -> (String, String) {
    db.query_row(
        "SELECT canonical_key, shape FROM environment_side WHERE environment_guid=?1 AND side=?2",
        rusqlite::params![environment, side],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )
    .unwrap()
}

fn side_members(db: &Connection, environment: &str, side: &str) -> Vec<(String, Option<String>)> {
    db.prepare(
        "SELECT member_kind, phoneme_guid FROM environment_side_member WHERE environment_guid=?1 AND side=?2 ORDER BY member_key",
    )
    .unwrap()
    .query_map(rusqlite::params![environment, side], |row| {
        Ok((row.get(0)?, row.get(1)?))
    })
    .unwrap()
    .collect::<Result<_, _>>()
    .unwrap()
}

#[test]
fn equal_environments_written_differently_share_canonical_keys() {
    let db = publish_gates(&side_snapshot(), "equal-sides.sqlite");
    assert_eq!(
        side_row(&db, ENV_SIDE_V_SPACED, "left").0,
        side_row(&db, ENV_SIDE_V_COMPACT, "left").0,
        "spacing does not change the key"
    );
    assert_eq!(
        side_row(&db, ENV_SIDE_C_RIGHT, "right").0,
        side_row(&db, ENV_SIDE_CONSONANT_RIGHT, "right").0,
        "classes with the same effective members share a key"
    );
    assert_ne!(
        side_row(&db, ENV_SIDE_C_RIGHT, "right").0,
        side_row(&db, ENV_SIDE_V_COMPACT, "left").0,
        "different members give different keys"
    );
}

#[test]
fn single_segment_side_lists_its_members() {
    let db = publish_gates(&side_snapshot(), "single-segment.sqlite");
    assert_eq!(side_row(&db, ENV_SIDE_C_RIGHT, "right").1, "single_segment");
    assert_eq!(
        side_members(&db, ENV_SIDE_C_RIGHT, "right"),
        vec![
            ("phoneme".to_string(), Some(PHONEME_K.to_string())),
            ("phoneme".to_string(), Some(PHONEME_M.to_string())),
        ]
    );
    assert_eq!(side_row(&db, ENV_RIGHT_ANCHOR, "right").1, "single_segment");
    assert_eq!(
        side_members(&db, ENV_RIGHT_ANCHOR, "right"),
        vec![
            ("phoneme".to_string(), Some(PHONEME_TS.to_string())),
            ("boundary".to_string(), None),
        ],
        "a word boundary beside the one segment is a member"
    );
    assert_eq!(side_row(&db, ENV_VALID, "left").1, "word_boundary");
    assert_eq!(
        side_members(&db, ENV_VALID, "left"),
        vec![("boundary".to_string(), None)]
    );
}

#[test]
fn multi_segment_side_is_complex_without_members() {
    let db = publish_gates(&side_snapshot(), "complex-side.sqlite");
    assert_eq!(side_row(&db, ENV_SIDE_MULTI, "left").1, "complex");
    assert!(side_members(&db, ENV_SIDE_MULTI, "left").is_empty());
    assert_eq!(side_row(&db, ENV_REPEAT, "left").1, "complex");
    assert!(side_members(&db, ENV_REPEAT, "left").is_empty());
    assert_eq!(side_row(&db, ENV_VALID, "right").1, "empty");
}

#[test]
fn only_valid_environments_have_sides() {
    let db = publish_gates(&side_snapshot(), "valid-sides.sqlite");
    assert_eq!(
        db.query_row(
            "SELECT COUNT(*) FROM environment_side s JOIN environment e ON e.guid=s.environment_guid WHERE e.parse_status <> 'valid'",
            [],
            |row| row.get::<_, i64>(0),
        )
        .unwrap(),
        0
    );
    assert_eq!(
        db.query_row(
            "SELECT COUNT(*) FROM environment_side WHERE environment_guid=?1",
            [ENV_INVALID],
            |row| row.get::<_, i64>(0),
        )
        .unwrap(),
        0
    );
    assert_eq!(
        db.query_row(
            "SELECT COUNT(*) FROM environment_side WHERE environment_guid=?1",
            [ENV_VALID],
            |row| row.get::<_, i64>(0),
        )
        .unwrap(),
        2
    );
}

#[test]
fn match_basis_uses_assignment_provenance_for_single_valued_features() {
    let mut source = environment_snapshot();
    source.feature_systems.phonological.closed_features[0]
        .values
        .truncate(1);
    for phoneme in &mut source.phonology.phonemes {
        phoneme.features = Some(closed_structure(FEATURE_VOICE, VALUE_PLUS));
    }
    let place = "00000000-0000-0000-0000-0000000001b0";
    let coronal = "00000000-0000-0000-0000-0000000001b1";
    source
        .feature_systems
        .phonological
        .closed_features
        .push(ClosedFeature {
            guid: place.into(),
            name: "Place".into(),
            abbreviation: "place".into(),
            values: vec![FeatureValueSymbol {
                guid: coronal.into(),
                name: "Coronal".into(),
                abbreviation: "cor".into(),
            }],
        });
    source
        .phonology
        .phonemes
        .iter_mut()
        .find(|phoneme| phoneme.guid == PHONEME_TS)
        .unwrap()
        .features = Some(closed_structure(place, coronal));
    let labels = |source: &Snapshot| -> Vec<(String, String)> {
        let db = publish_gates(source, "single-valued-match-basis.sqlite");
        let rows = db.prepare(
            "SELECT phoneme_guid, match_basis FROM natural_class_effective_member WHERE natural_class_guid=?1 ORDER BY phoneme_guid",
        )
        .unwrap()
        .query_map([NC_VOICED], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
        rows
    };
    let expected: Vec<_> = source
        .phonology
        .phonemes
        .iter()
        .map(|phoneme| {
            (
                phoneme.guid.clone(),
                if phoneme.guid == PHONEME_TS {
                    "underspecified"
                } else {
                    "specified"
                }
                .to_string(),
            )
        })
        .collect::<BTreeMap<_, _>>()
        .into_iter()
        .collect();
    let single_valued = labels(&source);
    assert_eq!(single_valued, expected);
    source.feature_systems.phonological.closed_features[0]
        .values
        .push(FeatureValueSymbol {
            guid: VALUE_MINUS.into(),
            name: "Voiceless".into(),
            abbreviation: "-".into(),
        });
    assert_eq!(
        labels(&source),
        single_valued,
        "an unused value cannot change assignment provenance"
    );
}

#[test]
fn underspecified_member_has_match_basis_underspecified() {
    let mut source = side_snapshot();
    let feature_guid = "00000000-0000-0000-0000-0000000001b0";
    let value_guid = "00000000-0000-0000-0000-0000000001b1";
    source
        .feature_systems
        .phonological
        .closed_features
        .push(ClosedFeature {
            guid: feature_guid.into(),
            name: "Place".into(),
            abbreviation: "place".into(),
            values: vec![FeatureValueSymbol {
                guid: value_guid.into(),
                name: "Coronal".into(),
                abbreviation: "cor".into(),
            }],
        });
    source
        .phonology
        .phonemes
        .iter_mut()
        .find(|phoneme| phoneme.guid == PHONEME_TS)
        .unwrap()
        .features = Some(closed_structure(feature_guid, value_guid));
    let db = publish_gates(&source, "match-basis.sqlite");
    let basis = |phoneme: &str| -> String {
        db.query_row(
            "SELECT match_basis FROM natural_class_effective_member WHERE natural_class_guid=?1 AND phoneme_guid=?2",
            rusqlite::params![NC_VOICED, phoneme],
            |row| row.get(0),
        )
        .unwrap()
    };
    assert_eq!(
        basis(PHONEME_TS),
        "underspecified",
        "ts has no voicing value"
    );
    assert_eq!(basis(PHONEME_K), "specified", "k is explicitly voiced");
    let listed: String = db
        .query_row(
            "SELECT match_basis FROM natural_class_effective_member WHERE natural_class_guid=?1 AND phoneme_guid=?2",
            rusqlite::params![NC_C, PHONEME_M],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(listed, "listed");
}

#[test]
fn compiled_form_segments_follow_the_compiler() {
    let mut source = snapshot();
    for (guid, rep) in [(PHONEME_BARRED_U, "ɯ"), (PHONEME_D, "d")] {
        source.phonology.phonemes.push(Phoneme {
            guid: guid.into(),
            name: rep.into(),
            representations: vec![ws("qaa", rep)],
            features: None,
            basic_ipa_symbol: None,
        });
    }
    entry_mut(&mut source, ENTRY_SUFFIX).allomorphs[0].forms = vec![ws("qaa", "ɯd")];
    let db = publish_gates(&source, "compiled-suffix.sqlite");
    let suffix = output_for_allomorph(&db, ALLO_SUFFIX);
    assert_eq!(
        form_segments(&db, suffix),
        vec![
            (0, "boundary".to_string(), None),
            (1, "phoneme".to_string(), Some(PHONEME_BARRED_U.to_string())),
            (2, "phoneme".to_string(), Some(PHONEME_D.to_string())),
        ],
        "a suffix -ɯd is the compiler's morpheme boundary, then the segments ɯ and d"
    );
    assert_eq!(
        db.query_row(
            "SELECT token_text FROM compiled_form_segment WHERE output_id=?1 AND ordinal=0",
            [suffix],
            |row| row.get::<_, String>(0),
        )
        .unwrap(),
        "+",
        "the synthetic morpheme boundary is identified by its text"
    );

    let mut process = process_snapshot(
        PROCESS_ALLO,
        vec![PhonContext::Variable],
        vec![
            RuleMapping::CopyFromInput { part: 1 },
            RuleMapping::InsertSegments { text: "u".into() },
            RuleMapping::InsertNaturalClass {
                natural_class: NC_C.into(),
            },
        ],
    );
    process.phonology.natural_classes = vec![NaturalClass::Segments {
        guid: NC_C.into(),
        name: "C".into(),
        display_name: None,
        phonemes: vec![PHONEME_K.into()],
    }];
    let db = publish_gates(&process, "compiled-process.sqlite");
    let output = output_for_allomorph(&db, PROCESS_ALLO);
    assert_eq!(
        db.prepare(
            "SELECT ordinal, segment_kind FROM compiled_form_segment WHERE output_id=?1 ORDER BY ordinal",
        )
        .unwrap()
        .query_map([output], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap(),
        vec![
            (0, "variable".to_string()),
            (1, "phoneme".to_string()),
            (2, "natural_class".to_string()),
        ]
    );
    assert_eq!(
        form_segments(&db, output)[1].2.as_deref(),
        Some(PHONEME_U),
        "an inserted literal is the phoneme it segments to"
    );
    assert_eq!(
        db.query_row(
            "SELECT natural_class_guid FROM compiled_form_segment WHERE output_id=?1 AND ordinal=2",
            [output],
            |row| row.get::<_, String>(0),
        )
        .unwrap(),
        NC_C
    );
}

fn output_for_allomorph(db: &Connection, allomorph: &str) -> i64 {
    db.query_row(
        "SELECT m.output_id FROM compiled_mapping m JOIN compiled_output o USING (output_id) WHERE m.source_kind='allomorph' AND m.source_guid=?1 AND o.kind='allomorph'",
        [allomorph],
        |row| row.get(0),
    )
    .unwrap()
}

fn form_segments(db: &Connection, output: i64) -> Vec<(i64, String, Option<String>)> {
    db.prepare(
        "SELECT ordinal, segment_kind, phoneme_guid FROM compiled_form_segment WHERE output_id=?1 ORDER BY ordinal",
    )
    .unwrap()
    .query_map([output], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
    .unwrap()
    .collect::<Result<_, _>>()
    .unwrap()
}

const NC_PROCESS_ONLY: &str = "00000000-0000-0000-0000-0000000001a1";
const NC_RULE_ONLY: &str = "00000000-0000-0000-0000-0000000001a2";
const NC_UNUSED: &str = "00000000-0000-0000-0000-0000000001a3";
const ENV_INFIX: &str = "00000000-0000-0000-0000-0000000001a4";
const ALLO_INFIX: &str = "00000000-0000-0000-0000-0000000001a5";
const SLOT_PREFIX: &str = "00000000-0000-0000-0000-0000000001a6";
const MSA_DERIVATIONAL: &str = "00000000-0000-0000-0000-0000000001a7";
const ENTRY_INFIX: &str = "00000000-0000-0000-0000-0000000001a8";
const SENSE_INFIX: &str = "00000000-0000-0000-0000-0000000001a9";
const MSA_INFIX: &str = "00000000-0000-0000-0000-0000000001aa";
const NC_FEATURES: &str = "00000000-0000-0000-0000-0000000001ab";
const FC_VOICE: &str = "00000000-0000-0000-0000-0000000001ac";
const REFERENCE_VARIANT_LINK: &str = "00000000-0000-0000-0000-0000000001ad";
const VARIANT_TYPE: &str = "00000000-0000-0000-0000-0000000001ae";
const ENV_BOUNDARY: &str = "00000000-0000-0000-0000-0000000001af";
const REFERENCE_CLITIC_BOUNDARY: &str = "00000000-0000-0000-0000-0000000001b0";
const INFL_CLASS_CHILD: &str = "00000000-0000-0000-0000-0000000001b1";
const REFERENCE_DANGLING_FEATURE: &str = "00000000-0000-0000-0000-0000000001b2";

/// (referrer_kind, referrer_guid, role, parser_effect) for one statement_reference target.
type StatementRow = (String, String, String, String);

fn row(referrer_kind: &str, referrer: &str, role: &str, effect: &str) -> StatementRow {
    (
        referrer_kind.into(),
        referrer.into(),
        role.into(),
        effect.into(),
    )
}

fn statement_rows(db: &Connection, target_kind: &str, target: &str) -> Vec<StatementRow> {
    db.prepare(
        "SELECT referrer_kind, referrer_guid, role, parser_effect FROM statement_reference \
         WHERE target_kind = ?1 AND target_guid = ?2 ORDER BY referrer_kind, referrer_guid, role, ordinal",
    )
    .unwrap()
    .query_map([target_kind, target], |row| {
        Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
    })
    .unwrap()
    .collect::<Result<_, _>>()
    .unwrap()
}

#[test]
fn natural_class_used_only_by_an_affix_process_is_referenced() {
    let mut source = process_snapshot(
        PROCESS_NC_ALLO,
        vec![
            PhonContext::NaturalClass {
                natural_class: NC_PROCESS_ONLY.into(),
                plus_variables: Vec::new(),
                minus_variables: Vec::new(),
            },
            PhonContext::Variable,
        ],
        vec![RuleMapping::CopyFromInput { part: 2 }],
    );
    source.phonology.natural_classes = vec![NaturalClass::Segments {
        guid: NC_PROCESS_ONLY.into(),
        name: "Process class".into(),
        display_name: None,
        phonemes: vec![PHONEME_K.into()],
    }];
    let db = publish_gates(&source, "reference-process.sqlite");
    assert_eq!(
        statement_rows(&db, "naturalClass", NC_PROCESS_ONLY),
        vec![row(
            "affixProcess",
            PROCESS_NC_ALLO,
            "process_input",
            "applied"
        )]
    );
}

#[test]
fn natural_class_used_only_in_a_rule_context_is_referenced() {
    let mut source = snapshot();
    source.phonology.natural_classes = vec![NaturalClass::Segments {
        guid: NC_RULE_ONLY.into(),
        name: "Rule class".into(),
        display_name: None,
        phonemes: vec![PHONEME_K.into()],
    }];
    source.phonology.rules = vec![PhonologicalRule::Rewrite(RewriteRule {
        guid: RULE_REWRITE.into(),
        name: "Rule".into(),
        direction: RuleDirection::LeftToRight,
        structural_description: vec![PhonContext::Segment {
            phoneme: PHONEME_K.into(),
        }],
        feature_constraint_variables: Vec::new(),
        right_hand_sides: vec![RewriteRhs {
            structural_change: vec![PhonContext::Segment {
                phoneme: PHONEME_M.into(),
            }],
            left_context: Some(PhonContext::NaturalClass {
                natural_class: NC_RULE_ONLY.into(),
                plus_variables: Vec::new(),
                minus_variables: Vec::new(),
            }),
            ..RewriteRhs::default()
        }],
    })];
    let db = publish_gates(&source, "reference-rule.sqlite");
    assert_eq!(
        statement_rows(&db, "naturalClass", NC_RULE_ONLY),
        vec![row(
            "phonologicalRule",
            RULE_REWRITE,
            "rewrite_left_context",
            "applied"
        )]
    );
}

#[test]
fn environment_used_only_as_an_infix_position_is_referenced() {
    let mut source = environment_snapshot();
    source.phonology.environments.push(Environment {
        guid: ENV_INFIX.into(),
        name: "Infix position".into(),
        representation: "/[C]_".into(),
    });
    source.lexicon.entries.push(entry(
        ENTRY_INFIX,
        SENSE_INFIX,
        Allomorph {
            positions: vec![ENV_INFIX.into()],
            ..allomorph(ALLO_INFIX, MorphType::Infix, "ku")
        },
        Msa::Inflectional {
            guid: MSA_INFIX.into(),
            part_of_speech: Some(POS.into()),
            slots: Vec::new(),
            features: None,
            exception_features: Vec::new(),
        },
        "infix",
    ));
    let db = publish_gates(&source, "reference-infix.sqlite");
    assert_eq!(
        statement_rows(&db, "environment", ENV_INFIX),
        vec![row("allomorph", ALLO_INFIX, "position_env", "applied")]
    );
}

#[test]
fn ignored_gate_reference_is_ignored() {
    let mut source = gate_snapshot();
    allomorph_mut(&mut source, ALLO_SUFFIX).ms_env_part_of_speech = Some(POS.into());
    let db = publish_gates(&source, "reference-ignored-gate.sqlite");
    let gate_rows: Vec<StatementRow> = statement_rows(&db, "category", POS)
        .into_iter()
        .filter(|statement| statement.0 == "allomorph")
        .collect();
    assert_eq!(
        gate_rows,
        vec![row(
            "allomorph",
            ALLO_SUFFIX,
            "required_category",
            "ignored"
        )]
    );
}

#[test]
fn unused_class_has_no_statement_reference() {
    let mut source = snapshot();
    source.phonology.natural_classes = vec![NaturalClass::Segments {
        guid: NC_UNUSED.into(),
        name: "Unused".into(),
        display_name: None,
        phonemes: vec![PHONEME_K.into()],
    }];
    let db = publish_gates(&source, "reference-unused.sqlite");
    assert!(statement_rows(&db, "naturalClass", NC_UNUSED).is_empty());
}

/// GUID columns that are not statement references, as (table, column, reason); every column is named.
// Owners, provenance, compiled mirrors and unread relations; a sole primary-key GUID needs no entry.
const EXEMPT_GUID_COLUMNS: &[(&str, &str, &str)] = &[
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

/// Reference columns the compiler cannot populate, as (table, column, reason); values are still checked.
const NOT_POPULATED_BY_COMPILER: &[(&str, &str, &str)] = &[
    (
        "environment_side_member",
        "boundary_guid",
        "environment text is segmented by phonemes only, so a boundary marker is never a literal member",
    ),
    (
        "compiled_form_segment",
        "boundary_guid",
        "boundary character definitions carry no source GUID (chardef.rs), so compiled boundaries have none",
    ),
];

/// Whether a (table, column) pair is exempted by `EXEMPT_GUID_COLUMNS`.
fn exempt_guid_column(table: &str, column: &str) -> bool {
    EXEMPT_GUID_COLUMNS
        .iter()
        .any(|(exempt_table, exempt_column, _)| *exempt_table == table && *exempt_column == column)
}

fn text_column(db: &Connection, sql: &str) -> Vec<String> {
    db.prepare(sql)
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// A snapshot in which every GUID-bearing column outside `EXEMPT_GUID_COLUMNS` holds at least one row.
fn reference_snapshot() -> Snapshot {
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
            },
            FeatureValueSymbol {
                guid: MS_PLURAL.into(),
                name: "plural".into(),
                abbreviation: "pl".into(),
            },
        ],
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

fn closed_structure(feature: &str, value: &str) -> FeatureStructure {
    FeatureStructure {
        values: vec![FeatureValue {
            feature: feature.into(),
            value: FeatureValueKind::Closed {
                value: value.into(),
            },
        }],
    }
}

#[test]
fn every_reference_table_row_has_a_statement_reference() {
    let temp = tempfile::tempdir().unwrap();
    let output = temp.path().join("references.sqlite");
    build(
        &output,
        reference_snapshot().to_json().as_bytes(),
        context(),
    )
    .unwrap();
    let db = Connection::open(output).unwrap();
    let tables = text_column(
        &db,
        "SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'",
    );
    let mut guid_columns = BTreeSet::new();
    for table in &tables {
        let mut statement = db
            .prepare(&format!(
                "SELECT name, pk FROM pragma_table_info('{table}')"
            ))
            .unwrap();
        let columns: Vec<(String, i64)> = statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        let primary_keys = columns.iter().filter(|(_, pk)| *pk > 0).count();
        for (column, pk) in columns {
            let own_identity = pk > 0 && primary_keys == 1;
            if (column.ends_with("_guid") || column == "guid") && !own_identity {
                guid_columns.insert((table.clone(), column));
            }
        }
    }
    for (table, column, _) in NOT_POPULATED_BY_COMPILER {
        assert!(
            guid_columns.contains(&(table.to_string(), column.to_string())),
            "unreachable entry {table}.{column} matches no GUID column"
        );
    }
    for (table, column, _) in EXEMPT_GUID_COLUMNS {
        assert!(
            tables.iter().any(|name| name == table),
            "exemption names no table {table}"
        );
        assert!(
            guid_columns.contains(&(table.to_string(), column.to_string())),
            "exemption {table}.{column} matches no GUID column"
        );
    }
    for (table, column) in &guid_columns {
        if exempt_guid_column(table, column) {
            continue;
        }
        let populated: i64 = db
            .query_row(
                &format!("SELECT COUNT(*) FROM \"{table}\" WHERE \"{column}\" IS NOT NULL"),
                [],
                |row| row.get(0),
            )
            .unwrap();
        let unreachable = NOT_POPULATED_BY_COMPILER
            .iter()
            .any(|(t, c, _)| *t == table && *c == column);
        assert!(
            populated > 0 || unreachable,
            "the fixture never populates {table}.{column}"
        );
        let values = text_column(
            &db,
            &format!(
                "SELECT DISTINCT \"{column}\" FROM \"{table}\" WHERE \"{column}\" IS NOT NULL"
            ),
        );
        for value in values {
            let found: i64 = db
                .query_row(
                    "SELECT COUNT(*) FROM statement_reference WHERE target_guid = ?1",
                    [&value],
                    |row| row.get(0),
                )
                .unwrap();
            assert!(
                found > 0,
                "{table}.{column} = {value} is not published in statement_reference"
            );
        }
    }
}

#[test]
fn referrer_effects_follow_each_owners_compile_state() {
    let temp = tempfile::tempdir().unwrap();
    let output = temp.path().join("effects.sqlite");
    build(
        &output,
        reference_snapshot().to_json().as_bytes(),
        context(),
    )
    .unwrap();
    let db = Connection::open(output).unwrap();
    assert!(statement_rows(&db, "slot", SLOT).contains(&row("msa", MSA_SUFFIX, "slot", "applied")));
    assert!(statement_rows(&db, "category", POS).contains(&row(
        "msa",
        MSA_UNSLOTTED,
        "pos",
        "applied"
    )));
    assert!(statement_rows(&db, "category", POS).contains(&row(
        "msa",
        MSA_INFIX,
        "pos",
        "owner_not_loaded"
    )));
    assert!(statement_rows(&db, "naturalClass", NC_C).contains(&row(
        "environment",
        ENV_REPEAT,
        "env_token",
        "applied"
    )));
    assert!(
        statement_rows(&db, "slot", SLOT).contains(&row("inflType", INFL_TYPE, "slot", "applied"))
    );
    assert!(statement_rows(&db, "slot", SLOT).contains(&row(
        "template",
        TEMPLATE,
        "suffix_slot",
        "applied"
    )));
    assert!(statement_rows(&db, "slot", SLOT_PREFIX).contains(&row(
        "template",
        TEMPLATE_DISABLED,
        "suffix_slot",
        "owner_not_loaded"
    )));
    assert!(statement_rows(&db, "category", POS).contains(&row(
        "compoundRule",
        COMPOUND_ENDO,
        "left_category",
        "applied"
    )));
    assert!(statement_rows(&db, "category", POS).contains(&row(
        "compoundRule",
        COMPOUND_EXO,
        "outcome_category",
        "owner_not_loaded"
    )));
    assert!(statement_rows(&db, "msa", MSA_ROOT).contains(&row(
        "adhocProhibition",
        PROHIBITION_MORPHEME,
        "primary",
        "applied"
    )));
    assert!(statement_rows(&db, "msa", MSA_ROOT).contains(&row(
        "adhocProhibition",
        PROHIBITION_DISABLED,
        "primary",
        "owner_not_loaded"
    )));
    assert!(
        statement_rows(&db, "inflectionClass", INFL_CLASS_CHILD).contains(&row(
            "allomorph",
            ALLO_ROOT,
            "via_ancestor",
            "ignored"
        ))
    );
    assert!(
        statement_rows(&db, "mprFeature", REFERENCE_DANGLING_FEATURE).contains(&row(
            "phonologicalRule",
            RULE_REWRITE,
            "rule_feature_required",
            "unresolved"
        ))
    );
}

const CATEGORY_CHILD: &str = "00000000-0000-0000-0000-0000000000c1";
const CATEGORY_GRANDCHILD: &str = "00000000-0000-0000-0000-0000000000c2";
const CLASS_ROOT: &str = "00000000-0000-0000-0000-0000000000c3";
const CLASS_MID: &str = "00000000-0000-0000-0000-0000000000c4";
const CLASS_LEAF: &str = "00000000-0000-0000-0000-0000000000c5";

fn closure_snapshot() -> Snapshot {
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

fn closure_rows(db: &Connection, table: &str, guids: &[&str]) -> BTreeSet<(String, String, i64)> {
    let mut statement = db
        .prepare(&format!(
            "SELECT {table}_guid, ancestor_guid, depth FROM {table}_ancestor"
        ))
        .unwrap();
    statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .unwrap()
        .map(Result::unwrap)
        .filter(|(subject, _, _): &(String, String, i64)| guids.contains(&subject.as_str()))
        .collect()
}

fn closure_row(subject: &str, ancestor: &str, depth: i64) -> (String, String, i64) {
    (subject.into(), ancestor.into(), depth)
}

#[test]
fn category_closure_includes_self_and_ancestors() {
    let temp = tempfile::tempdir().unwrap();
    let output = temp.path().join("closure.sqlite");
    build(&output, closure_snapshot().to_json().as_bytes(), context()).unwrap();
    let db = Connection::open(output).unwrap();
    let actual = closure_rows(&db, "category", &[POS, CATEGORY_CHILD, CATEGORY_GRANDCHILD]);
    let expected = BTreeSet::from([
        closure_row(POS, POS, 0),
        closure_row(CATEGORY_CHILD, CATEGORY_CHILD, 0),
        closure_row(CATEGORY_CHILD, POS, 1),
        closure_row(CATEGORY_GRANDCHILD, CATEGORY_GRANDCHILD, 0),
        closure_row(CATEGORY_GRANDCHILD, CATEGORY_CHILD, 1),
        closure_row(CATEGORY_GRANDCHILD, POS, 2),
    ]);
    assert_eq!(actual, expected);
}

#[test]
fn inflection_class_closure_matches_compiler_descendants() {
    // The compiler expands a class to itself and its recursive subclasses; the closure is that relation.
    let temp = tempfile::tempdir().unwrap();
    let output = temp.path().join("closure.sqlite");
    build(&output, closure_snapshot().to_json().as_bytes(), context()).unwrap();
    let db = Connection::open(output).unwrap();
    let actual = closure_rows(
        &db,
        "inflection_class",
        &[CLASS_ROOT, CLASS_MID, CLASS_LEAF],
    );
    let expected = BTreeSet::from([
        closure_row(CLASS_ROOT, CLASS_ROOT, 0),
        closure_row(CLASS_MID, CLASS_MID, 0),
        closure_row(CLASS_MID, CLASS_ROOT, 1),
        closure_row(CLASS_LEAF, CLASS_LEAF, 0),
        closure_row(CLASS_LEAF, CLASS_MID, 1),
        closure_row(CLASS_LEAF, CLASS_ROOT, 2),
    ]);
    assert_eq!(actual, expected);
}

/// The published descendants of `ancestor` in a closure table, read from the ancestor's side.
fn published_descendants(db: &Connection, table: &str, ancestor: &str) -> BTreeSet<String> {
    let mut statement = db
        .prepare(&format!(
            "SELECT {table}_guid FROM {table}_ancestor WHERE ancestor_guid = ?1"
        ))
        .unwrap();
    statement
        .query_map([ancestor], |row| row.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

#[test]
fn closure_tables_agree_with_compiler_descendants() {
    let source = closure_snapshot();
    let compiled = pg_grammar::compile::descendant_closures(&source).unwrap();
    let temp = tempfile::tempdir().unwrap();
    let output = temp.path().join("closure.sqlite");
    build(&output, source.to_json().as_bytes(), context()).unwrap();
    let db = Connection::open(output).unwrap();
    assert!(compiled.categories.len() >= 3 && compiled.inflection_classes.len() == 3);
    for (table, expansion) in [
        ("category", &compiled.categories),
        ("inflection_class", &compiled.inflection_classes),
    ] {
        for (ancestor, descendants) in expansion {
            let expected: BTreeSet<String> = descendants.iter().cloned().collect();
            assert_eq!(
                published_descendants(&db, table, ancestor),
                expected,
                "{table} {ancestor}: published closure differs from the compiler"
            );
        }
        let rows: i64 = db
            .query_row(
                &format!("SELECT COUNT(*) FROM {table}_ancestor"),
                [],
                |row| row.get(0),
            )
            .unwrap();
        let expected_rows: usize = expansion.values().map(Vec::len).sum();
        assert_eq!(
            rows as usize, expected_rows,
            "{table} closure has extra rows"
        );
    }
}

#[test]
fn reverse_indexes_exist() {
    let temp = tempfile::tempdir().unwrap();
    let output = temp.path().join("indexes.sqlite");
    build(&output, snapshot().to_json().as_bytes(), context()).unwrap();
    let db = Connection::open(output).unwrap();
    let indexes = text_column(
        &db,
        "SELECT name FROM sqlite_master WHERE type='index' AND name NOT LIKE 'sqlite_%'",
    );
    for expected in [
        "allomorph_environment_environment",
        "environment_usage_environment",
        "environment_natural_class_class",
        "pattern_node_natural_class",
        "pattern_node_phoneme",
        "msa_slot_slot",
        "msa_category_category",
        "msa_entry",
        "template_slot_slot",
        "compiled_mapping_source",
        "compiled_allomorph_order_source_allomorph",
        "sense_msa",
        "adhoc_other_target",
    ] {
        assert!(
            indexes.iter().any(|name| name == expected),
            "missing reverse index {expected}"
        );
    }
}

/// Subject kind and GUID, then final stage, loaded, dispositions and primary reason.
type ObjectStates = BTreeMap<(String, String), (String, Option<i64>, String, String)>;
/// One `load_fact` row: subject kind, GUID, stage, ordinal, key, context, disposition, loaded, reason.
type LoadRow = (
    String,
    String,
    String,
    i64,
    String,
    String,
    String,
    Option<i64>,
    String,
);

/// Mirrors the documented rule: compact over compile over snapshot over import, per subject.
fn expected_object_state(db: &Connection) -> ObjectStates {
    fn rank(stage: &str) -> i64 {
        match stage {
            "import" => 0,
            "snapshot" => 1,
            "compile" => 2,
            "compact" => 3,
            other => panic!("unknown stage {other}"),
        }
    }
    let mut statement = db
        .prepare(
            "SELECT subject_kind, subject_guid, pipeline_stage, decision_ordinal, subject_key, \
             context_key, disposition, loaded, reason_code FROM load_fact \
             WHERE subject_guid IS NOT NULL",
        )
        .unwrap();
    let rows: Vec<LoadRow> = statement
        .query_map([], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
                row.get(6)?,
                row.get(7)?,
                row.get(8)?,
            ))
        })
        .unwrap()
        .map(Result::unwrap)
        .collect();
    let mut groups: BTreeMap<(String, String), Vec<_>> = BTreeMap::new();
    for entry in rows {
        groups
            .entry((entry.0.clone(), entry.1.clone()))
            .or_default()
            .push(entry);
    }
    groups
        .into_iter()
        .map(|(subject, entries)| {
            let final_rank = entries.iter().map(|e| rank(&e.2)).max().unwrap();
            let at_final: Vec<_> = entries
                .iter()
                .filter(|e| rank(&e.2) == final_rank)
                .collect();
            let stage = at_final[0].2.clone();
            let loaded = {
                let first = at_final[0].7;
                if first.is_some() && at_final.iter().all(|e| e.7 == first) {
                    first
                } else {
                    None
                }
            };
            let dispositions: BTreeSet<&str> = at_final.iter().map(|e| e.6.as_str()).collect();
            let dispositions = dispositions.into_iter().collect::<Vec<_>>().join(",");
            let primary = at_final
                .iter()
                .min_by(|a, b| (a.3, &a.4, &a.5).cmp(&(b.3, &b.4, &b.5)))
                .unwrap()
                .8
                .clone();
            (subject, (stage, loaded, dispositions, primary))
        })
        .collect()
}

fn stored_object_state(db: &Connection) -> ObjectStates {
    let mut statement = db
        .prepare(
            "SELECT subject_kind, subject_guid, final_stage, loaded, dispositions, primary_reason \
             FROM object_state",
        )
        .unwrap();
    statement
        .query_map([], |row| {
            Ok((
                (row.get(0)?, row.get(1)?),
                (row.get(2)?, row.get(3)?, row.get(4)?, row.get(5)?),
            ))
        })
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

#[test]
fn object_state_prefers_compact_then_compile_then_import() {
    let temp = tempfile::tempdir().unwrap();
    let output = temp.path().join("object-state.sqlite");
    build(
        &output,
        compacted_snapshot().to_json().as_bytes(),
        context(),
    )
    .unwrap();
    let db = Connection::open(output).unwrap();
    let stored = stored_object_state(&db);
    assert_eq!(stored, expected_object_state(&db));
    let stages: BTreeSet<&str> = stored.values().map(|value| value.0.as_str()).collect();
    assert!(stages.contains("compact"), "fixture compacts an object");
    assert!(stages.contains("compile"), "fixture compiles an object");
    let compacted = stored
        .iter()
        .find(|((_, guid), _)| guid == PROHIBITION_COMPACTED_TARGET)
        .map(|(_, value)| value.clone())
        .expect("compacted target has an object_state row");
    assert_eq!(compacted.0, "compact");
    assert_eq!(compacted.2, "compacted");
}

/// Subjects whose only `load_fact` rows are import rows, with their object_state values.
fn import_only_subjects(db: &Connection) -> Vec<(String, String, Option<i64>, String)> {
    db.prepare(
        "SELECT o.subject_kind, o.subject_guid, o.loaded, o.final_stage FROM object_state o \
         WHERE NOT EXISTS (SELECT 1 FROM load_fact f WHERE f.subject_kind = o.subject_kind \
         AND f.subject_guid = o.subject_guid AND f.pipeline_stage <> 'import')",
    )
    .unwrap()
    .query_map([], |row| {
        Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
    })
    .unwrap()
    .map(Result::unwrap)
    .collect()
}

#[test]
fn object_state_import_only_subjects_take_their_import_state() {
    let fwdata =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../pg-fwdata/tests/data/fixture.fwdata");
    let (imported, _) = pg_fwdata::import_file(&fwdata).unwrap();
    let fixtures = [
        snapshot(),
        compacted_snapshot(),
        closure_snapshot(),
        t2_snapshot(),
        reference_snapshot(),
        environment_snapshot(),
        imported,
    ];
    let mut checked = 0;
    for (index, fixture) in fixtures.iter().enumerate() {
        let temp = tempfile::tempdir().unwrap();
        let output = temp.path().join("import-only.sqlite");
        build(&output, fixture.to_json().as_bytes(), context()).unwrap();
        let db = Connection::open(output).unwrap();
        for (kind, guid, loaded, final_stage) in import_only_subjects(&db) {
            assert_eq!(final_stage, "import", "fixture {index}: {kind} {guid}");
            let own: Option<i64> = db
                .query_row(
                    "SELECT loaded FROM load_fact WHERE subject_kind = ?1 AND subject_guid = ?2 \
                     ORDER BY decision_ordinal LIMIT 1",
                    [&kind, &guid],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(
                loaded, own,
                "fixture {index}: {kind} {guid} takes its import loaded value"
            );
            checked += 1;
        }
    }
    assert!(checked > 0, "some fixture has an import-only subject");
}

#[test]
fn object_state_loaded_is_null_when_rows_disagree() {
    let temp = tempfile::tempdir().unwrap();
    let output = temp.path().join("object-state.sqlite");
    build(&output, snapshot().to_json().as_bytes(), context()).unwrap();
    let db = Connection::open(output).unwrap();
    assert_eq!(stored_object_state(&db), expected_object_state(&db));
    let disagreeing: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM object_state o WHERE (SELECT COUNT(DISTINCT IFNULL(f.loaded, -1)) \
             FROM load_fact f WHERE f.subject_kind = o.subject_kind AND f.subject_guid = o.subject_guid \
             AND f.pipeline_stage = o.final_stage) > 1",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(
        disagreeing > 0,
        "fixture has a subject whose final-stage rows disagree"
    );
    let not_null_when_disagreeing: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM object_state o WHERE o.loaded IS NOT NULL AND (SELECT COUNT(DISTINCT IFNULL(f.loaded, -1)) \
             FROM load_fact f WHERE f.subject_kind = o.subject_kind AND f.subject_guid = o.subject_guid \
             AND f.pipeline_stage = o.final_stage) > 1",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(not_null_when_disagreeing, 0);
}

#[test]
fn root_position_sharing_an_invalid_environment_exports_as_not_attempted() {
    let mut authored = snapshot();
    authored.phonology.environments.push(Environment {
        guid: ENV_INVALID.into(),
        name: "Unknown class on right".into(),
        representation: "/_[Missing]".into(),
    });
    for allomorph in authored
        .lexicon
        .entries
        .iter_mut()
        .flat_map(|entry| entry.allomorphs.iter_mut())
    {
        if allomorph.guid == ALLO_SUFFIX {
            allomorph.environments = vec![ENV_INVALID.into()];
        }
        if allomorph.guid == ALLO_ROOT {
            allomorph.positions = vec![ENV_INVALID.into()];
        }
    }

    let temp = tempfile::tempdir().unwrap();
    let output = temp.path().join("shared-invalid-environment.sqlite");
    build(&output, authored.to_json().as_bytes(), context())
        .expect("a root position that no compiler path consumes must not abort the export");
    let db = Connection::open(output).unwrap();
    assert_eq!(
        db.query_row(
            "SELECT result FROM environment_usage WHERE allomorph_guid=?1 AND role='phone' AND environment_guid=?2",
            rusqlite::params![ALLO_SUFFIX, ENV_INVALID],
            |row| row.get::<_, String>(0),
        )
        .unwrap(),
        "invalid",
        "the suffix's attempted phone edge keeps its compiler rejection"
    );
    assert_eq!(
        db.query_row(
            "SELECT result FROM environment_usage WHERE allomorph_guid=?1 AND role='position' AND environment_guid=?2",
            rusqlite::params![ALLO_ROOT, ENV_INVALID],
            |row| row.get::<_, String>(0),
        )
        .unwrap(),
        "not_attempted"
    );
    assert_eq!(
        db.query_row(
            "SELECT parser_effect FROM statement_reference WHERE target_kind='environment' AND target_guid=?1 AND referrer_guid=?2 AND role='position_env'",
            rusqlite::params![ENV_INVALID, ALLO_ROOT],
            |row| row.get::<_, String>(0),
        )
        .unwrap(),
        "not_attempted"
    );
}

/// Gives every sense a definition, so a light file has definition rows to leave out.
fn with_definitions(mut source: Snapshot) -> Snapshot {
    for entry in &mut source.lexicon.entries {
        for sense in &mut entry.senses {
            sense.definition = vec![ws("en", "a definition")];
        }
    }
    source
}

fn build_as(path: &Path, source: &[u8], light: bool) -> Result<pg_facts::FactsResult, FactsError> {
    pg_facts::write_facts_with_options(
        source,
        context(),
        path,
        producer(),
        pg_facts::FactsOptions { light, stats: None },
    )
}

fn table_names(db: &Connection) -> Vec<String> {
    let mut statement = db
        .prepare("SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' ORDER BY name")
        .unwrap();
    let names = statement
        .query_map([], |row| row.get::<_, String>(0))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    names
}

fn count(db: &Connection, sql: &str) -> i64 {
    db.query_row(sql, [], |row| row.get(0)).unwrap()
}

/// What the light file holds of `table`, given as the full file's rows narrowed by `filter`.
fn assert_rows_match(db: &Connection, table: &str, filter: &str, label: &str) {
    let kept = format!("SELECT * FROM main.{table} WHERE {filter}");
    let light = format!("SELECT * FROM light.{table}");
    for (left, right) in [(&kept, &light), (&light, &kept)] {
        assert_eq!(
            count(db, &format!("SELECT count(*) FROM ({left} EXCEPT {right})")),
            0,
            "{label}: {table} differs between full and light"
        );
    }
    assert_eq!(
        count(db, &format!("SELECT count(*) FROM ({kept})")),
        count(db, &format!("SELECT count(*) FROM ({light})")),
        "{label}: {table} row counts differ"
    );
}

#[test]
fn a_light_file_equals_the_full_file_except_for_what_it_declares_it_omits() {
    let fixtures: [(&str, Snapshot); 6] = [
        ("snapshot", snapshot()),
        ("t2", t2_snapshot()),
        ("compacted", compacted_snapshot()),
        ("references", reference_snapshot()),
        ("closure", closure_snapshot()),
        ("gates", gate_snapshot()),
    ];
    let mut definitions_seen = 0;
    let mut references_left_out = 0;
    let mut load_rows_left_out = 0;
    let mut segments_left_out = 0;
    for (label, fixture) in fixtures {
        let temp = tempfile::tempdir().unwrap();
        let full_path = temp.path().join("full.sqlite");
        let light_path = temp.path().join("light.sqlite");
        let source = with_definitions(fixture).to_json().into_bytes();
        let full = build_as(&full_path, &source, false).unwrap();
        let light = build_as(&light_path, &source, true).unwrap();

        assert_eq!(light.grammar_hash, full.grammar_hash, "{label}");
        assert_eq!(light.model_fingerprint, full.model_fingerprint, "{label}");
        assert_eq!(light.source_sha256, full.source_sha256, "{label}");
        assert_eq!(light.compile_status, full.compile_status, "{label}");
        assert!(light.output_bytes < full.output_bytes, "{label}");

        let db = Connection::open(&full_path).unwrap();
        db.execute(
            "ATTACH DATABASE ?1 AS light",
            [light_path.to_str().unwrap()],
        )
        .unwrap();
        let omitted_tables = [
            "source_object",
            "conversion_item",
            "conversion_stage",
            "object_state",
            "compiled_form_segment",
        ];
        for table in table_names(&db) {
            match table.as_str() {
                "artifact_meta" | "artifact_section" => {}
                "load_fact" => {
                    let kept = "subject_kind NOT IN ('sense', 'msa', 'entry', 'entryReference') AND (pipeline_stage IN ('compile', 'compact') OR subject_kind = 'affixProcess')";
                    let cells = "subject_kind, pipeline_stage, decision_ordinal, subject_guid, context_key, disposition, loaded, reason_code";
                    for (left, right) in [("main", "light"), ("light", "main")] {
                        let filter = if left == "main" { kept } else { "1" };
                        assert_eq!(
                            count(
                                &db,
                                &format!("SELECT count(*) FROM (SELECT {cells} FROM {left}.load_fact WHERE {filter} EXCEPT SELECT {cells} FROM {right}.load_fact)")
                            ),
                            0,
                            "{label}: load_fact differs between full and light"
                        );
                    }
                    let kept_rows = count(
                        &db,
                        &format!("SELECT count(*) FROM main.load_fact WHERE {kept}"),
                    );
                    assert_eq!(
                        kept_rows,
                        count(&db, "SELECT count(*) FROM light.load_fact"),
                        "{label}: load_fact row counts differ"
                    );
                    load_rows_left_out +=
                        count(&db, "SELECT count(*) FROM main.load_fact") - kept_rows;
                    assert_eq!(
                        count(
                            &db,
                            "SELECT count(*) FROM light.load_fact WHERE effective_value_json IS NOT NULL OR issue_key IS NOT NULL"
                        ),
                        0,
                        "{label}: the unread load_fact columns must be NULL"
                    );
                    assert_eq!(
                        count(
                            &db,
                            "SELECT count(*) FROM light.load_fact AS l WHERE NOT EXISTS (SELECT 1 FROM main.load_fact AS f WHERE f.subject_kind=l.subject_kind AND f.pipeline_stage=l.pipeline_stage AND f.decision_ordinal=l.decision_ordinal AND f.context_key=l.context_key AND f.subject_guid IS l.subject_guid AND (f.subject_key=l.subject_key OR (l.subject_key=f.subject_guid AND f.subject_key LIKE '%\"kind\":\"object\"%')))"
                        ),
                        0,
                        "{label}: a light subject_key is the full key or the GUID of an object identity"
                    );
                }
                "sense_text" => {
                    assert_rows_match(&db, &table, "kind='gloss'", label);
                    definitions_seen += count(
                        &db,
                        "SELECT count(*) FROM main.sense_text WHERE kind='definition'",
                    );
                    assert_eq!(
                        count(
                            &db,
                            "SELECT count(*) FROM light.sense_text WHERE kind='definition'"
                        ),
                        0,
                        "{label}"
                    );
                }
                "statement_reference" => {
                    assert_rows_match(
                        &db,
                        &table,
                        "target_kind IN ('environment', 'naturalClass')",
                        label,
                    );
                    references_left_out += count(
                        &db,
                        "SELECT count(*) FROM main.statement_reference WHERE target_kind NOT IN ('environment', 'naturalClass')",
                    );
                }
                name if omitted_tables.contains(&name) => {
                    if name == "compiled_form_segment" {
                        segments_left_out +=
                            count(&db, "SELECT count(*) FROM main.compiled_form_segment");
                    }
                    assert_eq!(
                        count(&db, &format!("SELECT count(*) FROM light.{name}")),
                        0,
                        "{label}: {name} must be empty in a light file"
                    );
                    assert!(
                        count(&db, &format!("SELECT count(*) FROM main.{name}")) > 0
                            || name == "source_object"
                            || name == "compiled_form_segment",
                        "{label}: {name} has no rows in the full file, so the check proves nothing"
                    );
                }
                name => assert_rows_match(&db, name, "1", label),
            }
        }

        let columns = |schema: &str| -> Vec<String> {
            let mut statement = db
                .prepare(&format!(
                    "SELECT name FROM pragma_table_info('artifact_meta', '{schema}')"
                ))
                .unwrap();
            let names = statement
                .query_map([], |row| row.get::<_, String>(0))
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap();
            names
        };
        let full_columns = columns("main");
        let light_columns = columns("light");
        assert!(
            !full_columns.contains(&"light_omissions".to_string()),
            "{label}"
        );
        assert_eq!(
            &light_columns[..full_columns.len()],
            full_columns,
            "{label}"
        );
        assert_eq!(light_columns.len(), full_columns.len() + 1, "{label}");
        let shared = full_columns.join(", ");
        assert_eq!(
            count(
                &db,
                &format!(
                    "SELECT count(*) FROM (SELECT {shared} FROM main.artifact_meta EXCEPT SELECT {shared} FROM light.artifact_meta)"
                )
            ),
            0,
            "{label}: artifact_meta changed beyond its added column"
        );
        let omissions: String = db
            .query_row(
                "SELECT light_omissions FROM light.artifact_meta",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let omissions: serde_json::Value = serde_json::from_str(&omissions).unwrap();
        let tags: BTreeSet<&str> = omissions
            .as_array()
            .unwrap()
            .iter()
            .map(|omission| omission["omit"].as_str().unwrap())
            .collect();
        assert_eq!(
            tags,
            BTreeSet::from([
                "table",
                "rowsWhere",
                "rowsExcept",
                "rowsWhereUnless",
                "columnsNull",
                "columnShortened",
                "index"
            ]),
            "{label}"
        );
        let indexes = |schema: &str| -> BTreeSet<String> {
            let mut statement = db
                .prepare(&format!(
                    "SELECT name FROM {schema}.sqlite_master WHERE type='index' AND sql IS NOT NULL"
                ))
                .unwrap();
            let names = statement
                .query_map([], |row| row.get::<_, String>(0))
                .unwrap()
                .collect::<Result<BTreeSet<_>, _>>()
                .unwrap();
            names
        };
        let dropped: BTreeSet<String> = indexes("main")
            .difference(&indexes("light"))
            .cloned()
            .collect();
        assert!(
            indexes("light").is_subset(&indexes("main")) && dropped.contains("object_state_guid"),
            "{label}: a light file only lacks indexes, e.g. {dropped:?}"
        );
        assert_eq!(dropped.len(), 8, "{label}: {dropped:?}");

        let sections = |schema: &str| -> BTreeMap<String, (String, Option<String>)> {
            let mut statement = db
                .prepare(&format!(
                    "SELECT section, status, reason_code FROM {schema}.artifact_section"
                ))
                .unwrap();
            let rows = statement
                .query_map([], |row| Ok((row.get(0)?, (row.get(1)?, row.get(2)?))))
                .unwrap()
                .collect::<Result<BTreeMap<_, _>, _>>()
                .unwrap();
            rows
        };
        let full_sections = sections("main");
        let light_sections = sections("light");
        let changed: BTreeSet<&str> = full_sections
            .iter()
            .filter(|(name, value)| light_sections[*name] != **value)
            .map(|(name, _)| name.as_str())
            .collect();
        assert!(
            changed.is_superset(&BTreeSet::from(["conversion_inventory", "entries"]))
                && changed.is_subset(&BTreeSet::from([
                "conversion_inventory",
                "entries",
                "load_accounting",
                "effective_grammar"
            ])),
            "{label}: only the sections a skip names change status (a Snapshot built by hand has no source census to narrow): {changed:?}"
        );
        assert_eq!(
            light_sections["source_census"], full_sections["source_census"],
            "{label}: an unavailable census stays unavailable"
        );
        for name in ["conversion_inventory", "entries"] {
            assert_eq!(
                light_sections[name],
                ("partial".to_string(), Some("light".to_string())),
                "{label}: {name}"
            );
        }
        let accounting_was_complete = full_sections["load_accounting"].0 == "complete";
        assert_eq!(
            light_sections["load_accounting"],
            if accounting_was_complete {
                ("partial".to_string(), Some("light".to_string()))
            } else {
                full_sections["load_accounting"].clone()
            },
            "{label}: load_accounting covers the cut load_fact rows, and is narrowed only from complete (a hand-built Snapshot has no source census, so none of these is complete; real grammars are checked by the unit test on declare() and by scripts/cmp_light.py)"
        );
        let scope: String = db
            .query_row(
                "SELECT source_scope FROM light.artifact_section WHERE section='entries'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(
            scope.contains("sense_text rows with kind in (definition)"),
            "{scope}"
        );
        assert_eq!(
            light
                .sections
                .iter()
                .map(|s| (s.section.clone(), s.status.clone()))
                .collect::<BTreeMap<_, _>>(),
            light_sections
                .iter()
                .map(|(name, (status, _))| (name.clone(), status.clone()))
                .collect::<BTreeMap<_, _>>(),
            "{label}: the result names the statuses the file holds"
        );
    }
    assert!(definitions_seen > 0, "no fixture had a definition to omit");
    assert!(
        references_left_out > 0,
        "no fixture had a reference to omit"
    );
    assert!(load_rows_left_out > 0, "no fixture had a load row to omit");
    assert!(
        segments_left_out > 0,
        "no fixture had a form segment to omit"
    );
}

#[test]
fn a_light_file_keeps_the_stats_tables_and_their_section_when_a_run_is_attached() {
    let run = write_exported_stats_run();
    let light_output = run.temp.path().join("light-with-stats.sqlite");
    let result = pg_facts::write_facts_with_options(
        &run.source,
        context(),
        &light_output,
        producer(),
        pg_facts::FactsOptions {
            light: true,
            stats: Some(pg_facts::StatsInput::new(
                &run.cache_path,
                &run.manifest_path,
            )),
        },
    )
    .unwrap();
    let status_of = |section: &str| {
        result
            .sections
            .iter()
            .find(|s| s.section == section)
            .map(|s| (s.status.clone(), s.reason_code.clone()))
            .unwrap()
    };
    assert_eq!(status_of("stats").0, "complete");

    let full = Connection::open(&run.output).unwrap();
    let light = Connection::open(&light_output).unwrap();
    full.execute(
        "ATTACH DATABASE ?1 AS light",
        [light_output.to_str().unwrap()],
    )
    .unwrap();
    drop(light);
    for table in ["stats_object", "stats_form", "stats_object_form"] {
        if full
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE type='table' AND name=?1",
                [table],
                |row| row.get::<_, i64>(0),
            )
            .unwrap()
            == 0
        {
            continue;
        }
        let only_full: i64 = full
            .query_row(
                &format!("SELECT count(*) FROM (SELECT * FROM main.{table} EXCEPT SELECT * FROM light.{table})"),
                [],
                |row| row.get(0),
            )
            .unwrap();
        let only_light: i64 = full
            .query_row(
                &format!("SELECT count(*) FROM (SELECT * FROM light.{table} EXCEPT SELECT * FROM main.{table})"),
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!((only_full, only_light), (0, 0), "{table} differs");
    }
    let rows: i64 = full
        .query_row("SELECT count(*) FROM light.stats_object", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert!(rows > 0, "the light file carries the stats run");
}

#[test]
fn compact_frozen_stats_validates_digest_and_exports_cost_facts() {
    let run = write_exported_stats_run_mode(true);
    let conn = rusqlite::Connection::open(&run.output).unwrap();
    let version: i64 = conn
        .query_row("SELECT schema_version FROM stats_cache_identity", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(version, pg_stats::COMPACT_SCHEMA_VERSION);
    let count: i64 = conn
        .query_row("SELECT COUNT(*) FROM stats_fact", [], |r| r.get(0))
        .unwrap();
    assert!(count > 0);
    let missing: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM stats_fact WHERE stratum_id <> 0 OR allomorph_id <> 0",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(missing, 0);
}
