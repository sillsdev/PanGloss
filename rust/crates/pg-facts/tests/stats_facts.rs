use pg_grammar::compile::test_support::compile_grammar;
use pg_snapshot::lexicon::{LexEntry, Msa};
use pg_snapshot::morphology::{CompoundOutcome, CompoundRule, MorphType};
use pg_stats::{
    FactRecord, IdentityQuality, ObjectKind, RunMetadata, StatsCache, StructuralLocator,
    WordRecord, WorkCap,
};
use rusqlite::Connection;

mod common;
use common::base::*;

const ENTRY_CIRCUMFIX: &str = "00000000-0000-0000-0000-0000000000a1";

const MSA_CIRCUMFIX: &str = "00000000-0000-0000-0000-0000000000a2";

const ALLO_CIRCUMFIX_PREFIX: &str = "00000000-0000-0000-0000-0000000000a3";

const ALLO_CIRCUMFIX_SUFFIX: &str = "00000000-0000-0000-0000-0000000000a4";

const COMPOUND_RULE: &str = "00000000-0000-0000-0000-0000000000a5";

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
    let (grammar, _) = compile_grammar(&snapshot).unwrap();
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
