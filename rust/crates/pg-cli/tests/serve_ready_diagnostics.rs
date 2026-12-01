//! `pangloss serve` reports the grammar's load diagnostics on its `ready` line (#642, #640).

use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};

use pg_snapshot::lexicon::{Allomorph, LexEntry, Lexicon, Msa};
use pg_snapshot::morphology::{MorphType, Morphology, PartOfSpeech};
use pg_snapshot::phonology::{BoundaryMarker, Phoneme, Phonology};
use pg_snapshot::project::Project;
use pg_snapshot::{FeatureSystems, Snapshot, WsForm};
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
    let ready = serde_json::from_str(&line).unwrap_or_else(|e| panic!("{e}: {line:?}"));
    (ready, String::from_utf8_lossy(&output.stderr).into_owned())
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
