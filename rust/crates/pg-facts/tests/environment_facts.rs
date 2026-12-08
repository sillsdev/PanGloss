use pg_snapshot::lexicon::Msa;
use pg_snapshot::morphology::MorphType;
use pg_snapshot::phonology::{Environment, NaturalClass};
use rusqlite::Connection;

mod common;
use common::base::*;
use common::environment::*;

const ENV_DANGLING: &str = "00000000-0000-0000-0000-000000000094";

const ALLO_OWNER_REJECTED: &str = "00000000-0000-0000-0000-00000000009b";

const ENTRY_OWNER_REJECTED: &str = "00000000-0000-0000-0000-00000000009c";

const MSA_OWNER_REJECTED: &str = "00000000-0000-0000-0000-00000000009d";

const SENSE_OWNER_REJECTED: &str = "00000000-0000-0000-0000-00000000009e";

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
