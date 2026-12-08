use rusqlite::Connection;
use std::path::Path;

mod common;
use common::base::*;
use common::light::*;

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
