use pg_grammar::compile::test_support::compile_grammar;
use pg_snapshot::lexicon::Msa;
use pg_snapshot::morphology::{AffixSlot, AffixTemplate, MorphType};
use pg_snapshot::Snapshot;
use rusqlite::Connection;
use std::collections::{BTreeMap, BTreeSet};

mod common;
use common::base::*;
use common::t2::*;

const SLOT_THREE: &str = "00000000-0000-0000-0000-000000000005";

const TEMPLATE_EMPTY: &str = "00000000-0000-0000-0000-000000000008";

const TEMPLATE_NO_RULES: &str = "00000000-0000-0000-0000-000000000009";

const TEMPLATE_SHARED: &str = "00000000-0000-0000-0000-000000000016";

const ALLO_ROOT_ABSTRACT: &str = "00000000-0000-0000-0000-000000000034";

const ALLO_ROOT_EMPTY: &str = "00000000-0000-0000-0000-000000000035";

fn t2_parse_signatures(snapshot: &Snapshot) -> BTreeMap<String, String> {
    let (grammar, _) = compile_grammar(snapshot).expect("T2 snapshot compiles");
    let morpher = pg_parse::Morpher::new(std::sync::Arc::new(grammar), usize::MAX);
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
