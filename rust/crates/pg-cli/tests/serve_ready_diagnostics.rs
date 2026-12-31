//! `pangloss serve` reports the grammar's load diagnostics on its `ready` line (#642, #640).

use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};

use pg_snapshot::lexicon::{Allomorph, LexEntry, Lexicon, Msa};
use pg_snapshot::morphology::{MorphType, Morphology, PartOfSpeech};
use pg_snapshot::phonology::{BoundaryMarker, Phoneme, Phonology};
use pg_snapshot::project::Project;
use pg_snapshot::{Direction, FeatureSystems, Snapshot, WritingSystem, WsForm};
use serde_json::Value;

const BIN: &str = env!("CARGO_BIN_EXE_pangloss");

fn ws(form: &str) -> WsForm {
    WsForm {
        ws: "sen".to_string(),
        form: form.to_string(),
    }
}

fn marker(guid: &str) -> BoundaryMarker {
    BoundaryMarker {
        guid: guid.to_string(),
        name: "+".to_string(),
        representations: vec![ws("+")],
    }
}

/// One stem `ka` over phonemes k and a, with the given boundary markers.
fn snapshot(markers: Vec<BoundaryMarker>) -> Snapshot {
    let phoneme = |rep: &str| Phoneme {
        guid: format!("ph-{rep}"),
        name: rep.to_string(),
        representations: vec![ws(rep)],
        features: None,
        basic_ipa_symbol: None,
    };
    let verb = PartOfSpeech {
        guid: "pos-verb".to_string(),
        name: "Verb".to_string(),
        abbreviation: "v".to_string(),
        children: Vec::new(),
        inflection_classes: Vec::new(),
        default_inflection_class: None,
        inflectable_features: Vec::new(),
        stem_names: Vec::new(),
        affix_slots: Vec::new(),
        catalog_source_id: None,
        affix_templates: Vec::new(),
    };
    let entry = LexEntry {
        guid: "entry-ka".to_string(),
        citation_form: vec![ws("ka")],
        lexeme_morph_type: MorphType::Stem,
        allomorphs: vec![Allomorph {
            guid: "allo-ka".to_string(),
            morph_type: MorphType::Stem,
            is_abstract: false,
            forms: vec![ws("ka")],
            environments: Vec::new(),
            positions: Vec::new(),
            stem_name: None,
            inflection_classes: Vec::new(),
            ms_env_features: None,
            ms_env_part_of_speech: None,
            process: None,
        }],
        msas: vec![Msa::Stem {
            guid: "msa-ka".to_string(),
            part_of_speech: Some("pos-verb".to_string()),
            inflection_class: None,
            features: None,
            exception_features: Vec::new(),
            from_parts_of_speech: Vec::new(),
            slots: Vec::new(),
        }],
        senses: Vec::new(),
        entry_refs: Vec::new(),
    };
    Snapshot::new(
        Project {
            name: "Test".to_string(),
            vernacular_writing_systems: vec!["sen".to_string()],
            analysis_writing_systems: vec!["en".to_string()],
            exemplar_characters: Vec::new(),
            writing_systems: Vec::new(),
        },
        FeatureSystems::default(),
        Phonology {
            phonemes: vec![phoneme("k"), phoneme("a")],
            boundary_markers: markers,
            ..Phonology::default()
        },
        Morphology {
            parts_of_speech: vec![verb],
            ..Morphology::default()
        },
        Lexicon {
            msa_equality: None,
            homograph_numbers: Default::default(),
            missing_lexeme_forms: Default::default(),
            entries: vec![entry],
        },
    )
}

/// Starts `serve` on the snapshot, returns its `ready` line and stderr, and closes stdin.
fn ready_of(snapshot: &Snapshot) -> (Value, String) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("grammar.json");
    std::fs::write(&path, snapshot.to_json()).unwrap();
    let mut child = Command::new(BIN)
        .args(["serve", "--project"])
        .arg(&path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("pangloss serve must start");
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    drop(child.stdin.take());
    let output = child.wait_with_output().unwrap();
    let ready: Value = serde_json::from_str(&line).unwrap_or_else(|e| panic!("{e}: {line:?}"));
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert_eq!(ready["type"], "ready", "{ready}; stderr={stderr}");
    (ready, stderr)
}

#[test]
fn clean_grammar_has_an_empty_diagnostics_array() {
    let (ready, _) = ready_of(&snapshot(vec![marker("bd-plus")]));
    assert_eq!(ready["type"], "ready");
    assert_eq!(ready["schemaVersion"], 4);
    assert_eq!(ready["diagnostics"], serde_json::json!([]), "{ready}");
}

#[test]
fn duplicate_boundary_marker_is_a_ready_diagnostic_and_still_echoed_on_stderr() {
    let (ready, stderr) = ready_of(&snapshot(vec![marker("bd-plus"), marker("bd-plus-again")]));
    let diagnostics = ready["diagnostics"].as_array().expect("diagnostics array");
    let found: Vec<&Value> = diagnostics
        .iter()
        .filter(|d| d["code"] == "grammar.boundary.nfd-collision")
        .collect();
    assert_eq!(found.len(), 1, "{ready}");
    let d = found[0];
    assert!(d["level"].is_string(), "severity missing: {d}");
    assert!(
        d["subjects"]
            .as_array()
            .is_some_and(|s| s.iter().any(|s| s["guid"] == "bd-plus-again")),
        "location missing: {d}"
    );
    assert!(stderr.contains("warning:"), "stderr echo lost: {stderr}");
}

#[test]
fn ready_diagnostics_equal_the_grammar_health_load_diagnostics() {
    let snapshot = snapshot(vec![marker("bd-plus"), marker("bd-plus-again")]);
    let (ready, _) = ready_of(&snapshot);
    let dir = tempfile::tempdir().unwrap();
    let grammar = dir.path().join("grammar.json");
    let out = dir.path().join("health.json");
    std::fs::write(&grammar, snapshot.to_json()).unwrap();
    let status = Command::new(BIN)
        .arg("grammar-health")
        .arg(&grammar)
        .arg("--out")
        .arg(&out)
        .output()
        .unwrap();
    let report: Value = serde_json::from_slice(&std::fs::read(&out).unwrap())
        .unwrap_or_else(|e| panic!("{e}: {status:?}"));
    let loaded: Vec<&Value> = report["diagnostics"]
        .as_array()
        .expect("grammar-health diagnostics")
        .iter()
        .filter(|d| d["origin"] == "import")
        .collect();
    let served: Vec<&Value> = ready["diagnostics"].as_array().unwrap().iter().collect();
    assert!(!served.is_empty(), "{ready}");
    assert_eq!(served, loaded);
}

/// Runs `args` after writing `snapshot` as the grammar; returns the output and the document `--diagnostics-out` wrote, if any.
fn run_with_diagnostics_out(
    snapshot: &Snapshot,
    command: &[&str],
    word_list: Option<&str>,
) -> (std::process::Output, Option<Value>) {
    let dir = tempfile::tempdir().unwrap();
    let grammar = dir.path().join("grammar.json");
    let out = dir.path().join("diagnostics.json");
    std::fs::write(&grammar, snapshot.to_json()).unwrap();
    let mut cmd = Command::new(BIN);
    cmd.arg(command[0]).arg(&grammar);
    if let Some(words) = word_list {
        let path = dir.path().join("words.txt");
        std::fs::write(&path, words).unwrap();
        cmd.arg(path);
    }
    cmd.args(&command[1..]).arg("--diagnostics-out").arg(&out);
    let output = cmd.output().unwrap();
    let document = std::fs::read(&out)
        .ok()
        .map(|bytes| serde_json::from_slice(&bytes).expect("--diagnostics-out wrote JSON"));
    (output, document)
}

#[test]
fn diagnostics_out_equals_the_serve_ready_items_for_batch_and_parse() {
    let snapshot = snapshot(vec![marker("bd-plus"), marker("bd-plus-again")]);
    let (ready, _) = ready_of(&snapshot);
    let served = ready["diagnostics"].clone();
    assert_eq!(served.as_array().map(Vec::len), Some(1), "{ready}");

    for (command, words) in [
        (["batch"].as_slice(), Some("ka\n")),
        (&["parse", "ka"], None),
    ] {
        let (output, document) = run_with_diagnostics_out(&snapshot, command, words);
        assert!(output.status.success(), "{command:?}: {output:?}");
        let document = document.unwrap_or_else(|| panic!("{command:?} wrote no file"));
        assert_eq!(document["schema"], "pangloss.diagnostics", "{command:?}");
        assert_eq!(document["schemaVersion"], 1);
        assert_eq!(document["command"], command[0]);
        assert_eq!(document["outcome"], "ok");
        assert_eq!(document["count"], 1);
        let level = served[0]["level"].as_str().expect("served level");
        assert_eq!(document["byLevel"][level], 1, "{document}");
        assert_eq!(document["items"], served, "{command:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("warning: "),
            "the stderr echo must stay: {stderr}"
        );
    }
}

#[test]
fn a_clean_grammar_writes_an_empty_document() {
    let (output, document) =
        run_with_diagnostics_out(&snapshot(vec![marker("bd-plus")]), &["parse", "ka"], None);
    assert!(output.status.success(), "{output:?}");
    let document = document.expect("file written");
    assert_eq!(document["count"], 0);
    assert_eq!(document["items"], serde_json::json!([]));
    assert_eq!(
        document["byLevel"],
        serde_json::json!({"error": 0, "warning": 0, "info": 0})
    );
}

#[test]
fn without_the_flag_no_file_is_written_and_stdout_is_unchanged() {
    let snapshot = snapshot(vec![marker("bd-plus"), marker("bd-plus-again")]);
    let dir = tempfile::tempdir().unwrap();
    let grammar = dir.path().join("grammar.json");
    std::fs::write(&grammar, snapshot.to_json()).unwrap();
    let run = |extra: &[&std::ffi::OsStr]| {
        let output = Command::new(BIN)
            .args(["parse"])
            .arg(&grammar)
            .arg("ka")
            .args(extra)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        output.stdout
    };
    let plain = run(&[]);
    let out = dir.path().join("d.json");
    let with = run(&["--diagnostics-out".as_ref(), out.as_os_str()]);
    assert_eq!(plain, with, "the flag must not change stdout");
}

#[test]
fn a_missing_directory_is_a_usage_refusal() {
    let dir = tempfile::tempdir().unwrap();
    let grammar = dir.path().join("grammar.json");
    std::fs::write(&grammar, snapshot(vec![marker("bd-plus")]).to_json()).unwrap();
    let nowhere = dir.path().join("absent").join("d.json");
    let refused = Command::new(BIN)
        .arg("parse")
        .arg(&grammar)
        .arg("ka")
        .arg("--diagnostics-out")
        .arg(&nowhere)
        .output()
        .unwrap();
    assert_eq!(refused.status.code(), Some(2), "{refused:?}");
    assert!(String::from_utf8_lossy(&refused.stderr).contains("--diagnostics-out"));
}

#[test]
fn a_failed_run_replaces_an_earlier_file_with_a_failed_document() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("d.json");
    std::fs::write(&out, r#"{"outcome":"ok","count":99}"#).unwrap();
    let failed = Command::new(BIN)
        .arg("parse")
        .arg(dir.path().join("missing.json"))
        .arg("ka")
        .arg("--diagnostics-out")
        .arg(&out)
        .output()
        .unwrap();
    assert!(!failed.status.success(), "{failed:?}");
    let document: Value = serde_json::from_slice(&std::fs::read(&out).unwrap()).unwrap();
    assert_eq!(document["schema"], "pangloss.diagnostics");
    assert_eq!(document["outcome"], "failed");
    assert_eq!(document["count"], 0);
}

#[test]
fn a_failure_after_the_grammar_loaded_keeps_its_diagnostics() {
    let snapshot = snapshot(vec![marker("bd-plus"), marker("bd-plus-again")]);
    let (output, document) = run_with_diagnostics_out(
        &snapshot,
        &["batch", "--analyses", "/no-such-dir/a.jsonl"],
        Some("ka\n"),
    );
    assert!(!output.status.success(), "{output:?}");
    let document = document.expect("a failed run still writes the file");
    assert_eq!(document["outcome"], "failed");
    assert_eq!(document["count"], 1, "{document}");
}

#[test]
fn every_command_that_declares_the_flag_is_covered_here() {
    let describe = Command::new(BIN).arg("--describe").output().unwrap();
    let describe: Value = serde_json::from_slice(&describe.stdout).unwrap();
    let declared: Vec<&str> = describe["commands"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| {
            c["flags"]
                .as_array()
                .unwrap()
                .iter()
                .any(|f| f["name"] == "--diagnostics-out")
        })
        .map(|c| c["name"].as_str().unwrap())
        .collect();
    // Commands whose own tests need a FieldWorks project or a text; the flag is shared code.
    let run_here = ["batch", "parse"];
    let not_run_here = [
        "analyze-text",
        "generate",
        "import",
        "morpheme-stats",
        "pack",
        "phonology-examples",
        "readings-histogram",
        "why-not",
    ];
    for name in &declared {
        assert!(
            run_here.contains(name) || not_run_here.contains(name),
            "{name} takes --diagnostics-out: add it to a list here"
        );
    }
    for name in run_here {
        assert!(declared.contains(&name), "{name} lost the flag");
    }
}

/// `snapshot` plus a second `k` (so its definition is skipped), a class over it, and a rewrite rule naming that class in its input and output.
fn snapshot_with_rule_over_a_dropped_class() -> Snapshot {
    use pg_snapshot::phonology::{
        NaturalClass, PhonContext, PhonologicalRule, RewriteRhs, RewriteRule, RuleDirection,
    };
    let mut snapshot = snapshot(vec![marker("bd-plus")]);
    snapshot.phonology.phonemes.push(Phoneme {
        guid: "ph-k-again".to_string(),
        name: "k".to_string(),
        representations: vec![ws("k")],
        features: None,
        basic_ipa_symbol: None,
    });
    snapshot
        .phonology
        .natural_classes
        .push(NaturalClass::Segments {
            guid: "nc-dropped".to_string(),
            name: "Dropped".to_string(),
            display_name: None,
            phonemes: vec!["ph-k".to_string(), "ph-k-again".to_string()],
        });
    let context = || PhonContext::NaturalClass {
        natural_class: "nc-dropped".to_string(),
        plus_variables: Vec::new(),
        minus_variables: Vec::new(),
    };
    snapshot
        .phonology
        .rules
        .push(PhonologicalRule::Rewrite(RewriteRule {
            guid: "prule-over-dropped".to_string(),
            name: "over dropped".to_string(),
            direction: RuleDirection::LeftToRight,
            structural_description: vec![context()],
            feature_constraint_variables: Vec::new(),
            right_hand_sides: vec![RewriteRhs {
                structural_change: vec![context()],
                ..RewriteRhs::default()
            }],
        }));
    snapshot
}

#[test]
fn rule_node_drops_reach_the_ready_diagnostics_and_the_diagnostics_file() {
    let snapshot = snapshot_with_rule_over_a_dropped_class();
    let (ready, _) = ready_of(&snapshot);
    let served = ready["diagnostics"].as_array().expect("diagnostics array");
    let dropped: Vec<&Value> = served
        .iter()
        .filter(|d| d["code"] == "grammar.rule.node-dropped")
        .collect();
    assert_eq!(dropped.len(), 2, "one per dropped node: {ready}");
    assert!(
        dropped.iter().all(|d| d["subjects"]
            .as_array()
            .is_some_and(|s| s.iter().any(|s| s["guid"] == "prule-over-dropped"))),
        "{ready}"
    );
    let (output, document) = run_with_diagnostics_out(&snapshot, &["parse", "ka"], None);
    assert!(output.status.success(), "{output:?}");
    let document = document.expect("wrote a file");
    assert_eq!(document["items"], ready["diagnostics"], "{document}");
}

/// `snapshot` whose only stem is spelled with a control character no letter can stand for (#709).
fn snapshot_with_an_unsegmentable_stem() -> Snapshot {
    let mut snapshot = snapshot(vec![marker("bd-plus")]);
    snapshot.lexicon.entries[0].allomorphs[0].forms = vec![ws("k\u{0001}a")];
    snapshot
}

#[test]
fn an_unsegmentable_allomorph_is_dropped_with_a_warning_not_a_fatal_load() {
    let snapshot = snapshot_with_an_unsegmentable_stem();
    let (ready, _) = ready_of(&snapshot);
    assert_eq!(ready["type"], "ready", "{ready}");
    let served = ready["diagnostics"].as_array().expect("diagnostics array");
    let dropped: Vec<&Value> = served
        .iter()
        .filter(|d| d["code"] == "grammar.allomorph.unsegmentable")
        .collect();
    assert_eq!(dropped.len(), 1, "one warning per drop: {ready}");
    assert_eq!(dropped[0]["level"], "warning", "{ready}");
    assert!(
        dropped[0]["subjects"].as_array().is_some_and(|s| s
            .iter()
            .any(|s| s["guid"] == "allo-ka" || s["fieldworks"]["guid"] == "allo-ka")),
        "{ready}"
    );
    let (output, document) = run_with_diagnostics_out(&snapshot, &["parse", "ka"], None);
    assert!(output.status.success(), "{output:?}");
    let document = document.expect("wrote a file");
    assert_eq!(document["items"], ready["diagnostics"], "{document}");
}

/// The ready line of a grammar whose project has vernacular `fx`, analysis `en fr` and the given LDML-derived settings.
fn ready_with_writing_systems(details: Vec<WritingSystem>) -> Value {
    let mut grammar = snapshot(vec![marker("bd-plus")]);
    grammar.project.vernacular_writing_systems = vec!["fx".to_string()];
    grammar.project.analysis_writing_systems = vec!["en".to_string(), "fr".to_string()];
    grammar.project.writing_systems = details;
    ready_of(&grammar).0
}

#[test]
fn ready_lists_writing_systems_with_ldml_direction_and_font() {
    let ready = ready_with_writing_systems(vec![
        WritingSystem {
            tag: "fx".into(),
            direction: Some(Direction::Rtl),
            default_font: Some("Scheherazade New".into()),
            exemplar: Some(vec!["a".into(), "b".into(), "ch".into()]),
            auxiliary: Some(vec!["q".into()]),
            punctuation: Some(vec![",".into(), ".".into()]),
        },
        WritingSystem {
            tag: "en".into(),
            direction: Some(Direction::Ltr),
            default_font: None,
            exemplar: None,
            auxiliary: None,
            punctuation: None,
        },
        WritingSystem {
            tag: "fr".into(),
            direction: Some(Direction::Ltr),
            default_font: Some("Charis".into()),
            exemplar: None,
            auxiliary: None,
            punctuation: None,
        },
    ]);
    assert_eq!(
        ready["schemaVersion"], 4,
        "an optional member needs no bump"
    );
    assert_eq!(
        ready["writingSystems"],
        serde_json::json!({
            "vernacular": [
                {
                    "tag": "fx",
                    "direction": "rtl",
                    "defaultFont": "Scheherazade New",
                    "exemplar": ["a", "b", "ch"],
                    "auxiliary": ["q"],
                    "punctuation": [",", "."],
                    "default": true
                }
            ],
            "analysis": [
                {"tag": "en", "direction": "ltr", "default": true},
                {"tag": "fr", "direction": "ltr", "defaultFont": "Charis"}
            ]
        }),
        "{ready}"
    );
}

#[test]
fn ready_has_no_writing_systems_for_a_hermitcrab_xml_grammar() {
    let grammar = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../pg-service/tests/data/screen-guess-roots-grammar.xml");
    let mut child = Command::new(BIN)
        .args(["serve", "--project"])
        .arg(&grammar)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("pangloss serve must start");
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    drop(child.stdin.take());
    child.wait_with_output().unwrap();
    let ready: Value = serde_json::from_str(&line).unwrap_or_else(|e| panic!("{e}: {line:?}"));
    assert_eq!(ready["type"], "ready", "{ready}");
    assert!(ready.get("writingSystems").is_none(), "{ready}");
}

#[test]
fn ready_lists_writing_system_tags_alone_when_the_project_has_no_ldml() {
    let ready = ready_with_writing_systems(Vec::new());
    assert_eq!(
        ready["writingSystems"],
        serde_json::json!({
            "vernacular": [{"tag": "fx", "default": true}],
            "analysis": [{"tag": "en", "default": true}, {"tag": "fr"}]
        }),
        "{ready}"
    );
}

fn ready_for_path(path: &std::path::Path) -> (Value, String) {
    let mut child = Command::new(BIN)
        .args(["serve", "--project"])
        .arg(path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("pangloss serve must start");
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    drop(child.stdin.take());
    let output = child.wait_with_output().unwrap();
    let ready: Value = serde_json::from_str(&line).unwrap_or_else(|e| panic!("{e}: {line:?}"));
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert_eq!(ready["type"], "ready", "{ready}; stderr={stderr}");
    (ready, stderr)
}

fn count_code(ready: &Value, code: &str) -> usize {
    ready["diagnostics"]
        .as_array()
        .expect("diagnostics array")
        .iter()
        .filter(|d| d["code"] == code)
        .count()
}

fn fwdata_fixture_bytes() -> Vec<u8> {
    std::fs::read(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../pg-parse/tests/data/vernacular-default-ws-only/project.fwdata"),
    )
    .unwrap()
}

#[test]
fn serve_warns_when_fwdata_or_fwbackup_lacks_default_vernacular_ldml() {
    use std::io::Write;

    let fwdata = fwdata_fixture_bytes();
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("Proj.fwdata");
    std::fs::write(&project, &fwdata).unwrap();
    let expected_store = dir.path().join("WritingSystemStore").display().to_string();

    // Bare .fwdata warns on ready.
    let (bare_ready, _) = ready_for_path(&project);
    let found: Vec<&Value> = bare_ready["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|d| d["code"] == "fwdata.missing-writing-system-ldml")
        .collect();
    assert_eq!(found.len(), 1, "{bare_ready}");
    let msg = found[0]["description"].as_str().unwrap();
    assert!(msg.contains("fx"), "{msg}");
    assert!(msg.contains(&expected_store), "{msg}");
    assert!(msg.contains("default word characters"), "{msg}");

    // Partial store (only en.ldml) still warns.
    let store = dir.path().join("WritingSystemStore");
    std::fs::create_dir(&store).unwrap();
    std::fs::write(store.join("en.ldml"), "<ldml/>").unwrap();
    let (partial_ready, _) = ready_for_path(&project);
    assert_eq!(
        count_code(&partial_ready, "fwdata.missing-writing-system-ldml"),
        1,
        "{partial_ready}"
    );

    // Present default vernacular LDML clears the warning.
    std::fs::write(
        store.join("fx.ldml"),
        "<ldml><characters><exemplarCharacters>[a-c]</exemplarCharacters></characters></ldml>",
    )
    .unwrap();
    let (present_ready, _) = ready_for_path(&project);
    assert_eq!(
        count_code(&present_ready, "fwdata.missing-writing-system-ldml"),
        0,
        "{present_ready}"
    );

    // Unreadable store warns only unreadable, no double-warn.
    let unreadable_dir = tempfile::tempdir().unwrap();
    let unreadable_project = unreadable_dir.path().join("Proj.fwdata");
    std::fs::write(&unreadable_project, &fwdata).unwrap();
    std::fs::write(unreadable_dir.path().join("WritingSystemStore"), b"file").unwrap();
    let (unreadable_ready, _) = ready_for_path(&unreadable_project);
    assert_eq!(
        count_code(&unreadable_ready, "fwdata.writing-system-store-unreadable"),
        1,
        "{unreadable_ready}"
    );
    assert_eq!(
        count_code(&unreadable_ready, "fwdata.missing-writing-system-ldml"),
        0,
        "{unreadable_ready}"
    );

    // .fwbackup missing default vernacular LDML warns.
    let backup = dir.path().join("Proj.fwbackup");
    {
        let mut z = zip::ZipWriter::new(std::fs::File::create(&backup).unwrap());
        let opts = zip::write::SimpleFileOptions::default();
        z.start_file("Proj.fwdata", opts).unwrap();
        z.write_all(&fwdata).unwrap();
        z.finish().unwrap();
    }
    let (backup_ready, _) = ready_for_path(&backup);
    assert_eq!(
        count_code(&backup_ready, "fwdata.missing-writing-system-ldml"),
        1,
        "{backup_ready}"
    );
}

#[test]
fn serve_does_not_emit_missing_ldml_for_snapshot_json_hc_xml_or_pgpack() {
    let grammar = snapshot(vec![marker("bd-plus")]);
    let (json_ready, _) = ready_of(&grammar);
    assert_eq!(
        count_code(&json_ready, "fwdata.missing-writing-system-ldml"),
        0,
        "{json_ready}"
    );

    let hc_xml = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../pg-service/tests/data/screen-guess-roots-grammar.xml");
    let (xml_ready, _) = ready_for_path(&hc_xml);
    assert_eq!(
        count_code(&xml_ready, "fwdata.missing-writing-system-ldml"),
        0,
        "{xml_ready}"
    );

    let dir = tempfile::tempdir().unwrap();
    let json_path = dir.path().join("grammar.json");
    let pgpack_path = dir.path().join("grammar.pgpack");
    std::fs::write(&json_path, grammar.to_json()).unwrap();
    let packed = Command::new(BIN)
        .args(["pack"])
        .arg(&json_path)
        .arg("--out")
        .arg(&pgpack_path)
        .output()
        .unwrap();
    assert!(packed.status.success(), "{packed:?}");
    let (pack_ready, _) = ready_for_path(&pgpack_path);
    assert_eq!(
        count_code(&pack_ready, "fwdata.missing-writing-system-ldml"),
        0,
        "{pack_ready}"
    );
}
