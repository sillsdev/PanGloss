//! The PanGloss stderr lines Motif parses (#642, motif-cli's list) each have a structured code: the same finding is a `warning:` line on stderr, a `grammar-health` item, a `ready.diagnostics` item (when serve starts) and a `--diagnostics-out` item under one `code`.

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

/// Replaces `ka`'s only allomorph.
fn with_allomorph(
    mut snapshot: Snapshot,
    edit: impl FnOnce(&mut Allomorph, &mut LexEntry),
) -> Snapshot {
    let entry = &mut snapshot.lexicon.entries[0];
    let mut allomorph = entry.allomorphs[0].clone();
    edit(&mut allomorph, entry);
    entry.allomorphs[0] = allomorph;
    snapshot
}

fn serve_ready(snapshot: &Snapshot) -> Value {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("grammar.json");
    std::fs::write(&path, snapshot.to_json()).unwrap();
    let mut child = Command::new(BIN)
        .args(["serve", "--project"])
        .arg(&path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("pangloss serve must start");
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    drop(child.stdin.take());
    child.wait().unwrap();
    let ready: Value = serde_json::from_str(&line).unwrap_or_else(|e| panic!("{e}: {line:?}"));
    ready
}

struct Surfaces {
    stderr: String,
    health: Vec<Value>,
    /// serve's first line: `ready` with its diagnostics, or a `fatal` line when the grammar loses meaning in the HC conversion.
    ready: Value,
    diagnostics_out: Vec<Value>,
}

/// Runs the grammar through `batch`, `grammar-health` and `serve`, and returns what each reported.
fn surfaces(snapshot: &Snapshot) -> Surfaces {
    let dir = tempfile::tempdir().unwrap();
    let grammar = dir.path().join("grammar.json");
    let words = dir.path().join("words.txt");
    let diagnostics = dir.path().join("diagnostics.json");
    let health = dir.path().join("health.json");
    std::fs::write(&grammar, snapshot.to_json()).unwrap();
    std::fs::write(&words, "ka\n").unwrap();
    let batch = Command::new(BIN)
        .arg("batch")
        .arg(&grammar)
        .arg(&words)
        .arg("--diagnostics-out")
        .arg(&diagnostics)
        .output()
        .unwrap();
    let document: Value = serde_json::from_slice(&std::fs::read(&diagnostics).unwrap()).unwrap();
    Command::new(BIN)
        .arg("grammar-health")
        .arg(&grammar)
        .arg("--out")
        .arg(&health)
        .output()
        .unwrap();
    let report: Value = serde_json::from_slice(&std::fs::read(&health).unwrap()).unwrap();
    let items = |value: &Value| value.as_array().cloned().unwrap_or_default();
    Surfaces {
        stderr: String::from_utf8_lossy(&batch.stderr).into_owned(),
        health: items(&report["diagnostics"])
            .into_iter()
            .filter(|d| d["origin"] == "import")
            .collect(),
        ready: serve_ready(snapshot),
        diagnostics_out: items(&document["items"]),
    }
}

/// The one item with `code` on every surface, whose `description` is the text after `warning: ` on stderr.
fn assert_code_on_every_surface(
    snapshot: &Snapshot,
    code: &str,
    fragment: &str,
    refused: bool,
) -> Value {
    let all = surfaces(snapshot);
    let mut found = None;
    for (surface, items) in [
        ("grammar-health", &all.health),
        ("--diagnostics-out", &all.diagnostics_out),
    ] {
        let matching: Vec<&Value> = items.iter().filter(|d| d["code"] == code).collect();
        assert_eq!(matching.len(), 1, "{surface}: {code} in {items:?}");
        let item = matching[0];
        assert!(
            item["description"].as_str().unwrap().contains(fragment),
            "{surface}: {item}"
        );
        match &found {
            None => found = Some(item.clone()),
            Some(first) => assert_eq!(first, item, "{surface} differs"),
        }
    }
    let item = found.unwrap();
    if refused {
        assert_eq!(all.ready["type"], "fatal", "{}", all.ready);
        let report: Value = serde_json::from_str(all.stderr.lines().next().unwrap())
            .unwrap_or_else(|e| panic!("{e}: {}", all.stderr));
        assert_eq!(report["schema"], "pangloss.compile-error");
        assert!(
            report["issues"]
                .as_array()
                .unwrap()
                .iter()
                .any(|issue| issue["code"] == code),
            "the compile-error report on stderr carries {code}: {report}"
        );
        return item;
    }
    let served: Vec<&Value> = all.ready["diagnostics"]
        .as_array()
        .unwrap_or_else(|| panic!("serve is not ready: {}", all.ready))
        .iter()
        .filter(|d| d["code"] == code)
        .collect();
    assert_eq!(served, vec![&item], "serve ready.diagnostics");
    let echo = format!("warning: {}", item["description"].as_str().unwrap());
    assert!(
        all.stderr.lines().any(|line| line == echo),
        "stderr echo `{echo}` missing from:\n{}",
        all.stderr
    );
    item
}

/// motif-cli item 5: the `could not be segmented with this project's phonemes` finding (a `warning:` line, since the load proceeds) is one code in grammar-health, serve and `--diagnostics-out`.
#[test]
fn an_unsegmentable_allomorph_is_grammar_allomorph_unsegmentable() {
    // A second allomorph whose form holds a control character: the allomorph is dropped, the load proceeds, and the finding keeps its code on every surface.
    let mut snapshot = snapshot(vec![marker("bd-plus")]);
    let mut bad = snapshot.lexicon.entries[0].allomorphs[0].clone();
    bad.guid = "allo-bad".to_string();
    bad.forms = vec![ws("k\u{1}a")];
    snapshot.lexicon.entries[0].allomorphs.push(bad);
    let item = assert_code_on_every_surface(
        &snapshot,
        "grammar.allomorph.unsegmentable",
        "could not be segmented with this project's phonemes:",
        false,
    );
    assert!(
        item["subjects"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["guid"] == "allo-bad"),
        "the allomorph guid is a subject: {item}"
    );
}

/// motif-cli item 4: `warning: Allomorph '<form>' has a morph type that cannot be loaded as an affix rule.`
#[test]
fn an_allomorph_that_cannot_be_an_affix_rule_is_grammar_allomorph_morph_type_unsupported() {
    let snapshot = with_allomorph(snapshot(vec![marker("bd-plus")]), |allomorph, entry| {
        allomorph.morph_type = MorphType::Suprafix;
        entry.lexeme_morph_type = MorphType::Suprafix;
    });
    assert_code_on_every_surface(
        &snapshot,
        "grammar.allomorph.morph-type-unsupported",
        "cannot be loaded as an affix rule",
        false,
    );
}

/// motif-cli item 3: every `warning:` line is one item, so a grammar with no finding has no `warning:` line.
#[test]
fn a_clean_grammar_has_no_warning_line_and_no_item() {
    let all = surfaces(&snapshot(vec![marker("bd-plus")]));
    assert!(
        all.health.is_empty()
            && all.ready["diagnostics"] == serde_json::json!([])
            && all.diagnostics_out.is_empty()
    );
    assert!(!all.stderr.contains("warning:"), "{}", all.stderr);
}
