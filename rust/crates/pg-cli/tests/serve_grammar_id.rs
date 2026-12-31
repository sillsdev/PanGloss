//! `grammarId` and `configHash` on `pangloss serve`: stable for the same data, new when a semantic input or an option changes (#910).

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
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

/// One `serve` run: the `ready` line, then the answer to `parse ka`, then stdin closes.
fn serve(project: &Path, extra: &[&str]) -> (Value, Value) {
    let mut child = Command::new(BIN)
        .args(["serve", "--project"])
        .arg(project)
        .args(extra)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("pangloss serve must start");
    let mut stdin = child.stdin.take().unwrap();
    writeln!(stdin, r#"{{"id":"1","op":"parse","word":"ka"}}"#).unwrap();
    drop(stdin);
    let stdout = child.stdout.take().unwrap();
    let mut lines = BufReader::new(stdout).lines();
    let mut stderr = child.stderr.take().unwrap();
    let mut next = |what: &str| -> Value {
        let line = lines
            .next()
            .unwrap_or_else(|| panic!("no {what} line from serve {extra:?}"))
            .expect("read stdout");
        serde_json::from_str(&line).unwrap_or_else(|e| panic!("{e}: {line:?}"))
    };
    let ready = next("ready");
    let answer = next("answer");
    child.wait().unwrap();
    let mut log = String::new();
    std::io::Read::read_to_string(&mut stderr, &mut log).unwrap();
    assert!(answer["type"] == "result", "{answer}\n{log}");
    (ready, answer)
}

fn serve_snapshot(snapshot: &Snapshot, extra: &[&str]) -> (Value, Value) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("grammar.json");
    std::fs::write(&path, snapshot.to_json()).unwrap();
    serve(&path, extra)
}

fn id(ready: &Value) -> String {
    ready["grammarId"].as_str().expect("grammarId").to_string()
}

fn parts(ready: &Value) -> Vec<String> {
    let p = &ready["grammarIdParts"];
    ["semantic", "writingSystems", "engineBuild"]
        .iter()
        .map(|k| p[k].as_str().expect("part").to_string())
        .collect()
}

#[test]
fn ready_and_every_result_carry_the_identity_in_its_documented_shape() {
    let (ready, answer) = serve_snapshot(&snapshot(vec![marker("bd-plus")]), &[]);
    let grammar_id = id(&ready);
    let [semantic, ws, build] = parts(&ready).try_into().unwrap();
    assert_eq!(grammar_id, format!("pg1:{semantic}:{ws}:{build}"));
    assert_eq!(semantic.len(), 32, "{grammar_id}");
    assert_eq!(ws.len(), 16, "{grammar_id}");
    assert!(
        build.starts_with(&format!("{}+", env!("CARGO_PKG_VERSION"))),
        "{grammar_id}"
    );
    let config_hash = ready["configHash"].as_str().expect("configHash");
    assert_eq!(config_hash.len(), 16);
    assert_eq!(answer["type"], "result", "{answer}");
    assert_eq!(answer["grammarId"], grammar_id);
    assert_eq!(answer["configHash"], config_hash);
    assert_eq!(ready["schemaVersion"], 4);
    // The engine build in the id is the one `ready.engine` reports, shortened.
    let engine_build = ready["engine"]["build"].as_str().unwrap();
    let revision = engine_build.split_once('+').unwrap().1;
    assert_eq!(
        build,
        format!(
            "{}+{}",
            ready["engine"]["version"].as_str().unwrap(),
            &revision[..revision.len().min(12)]
        )
    );
}

#[test]
fn the_same_grammar_gets_the_same_identity_in_every_process() {
    let g = snapshot(vec![marker("bd-plus")]);
    let (first, _) = serve_snapshot(&g, &[]);
    let (second, _) = serve_snapshot(&g, &[]);
    assert_eq!(id(&first), id(&second));
    assert_eq!(first["configHash"], second["configHash"]);
}

#[test]
fn a_semantic_grammar_change_gives_a_new_identity() {
    let (base, _) = serve_snapshot(&snapshot(vec![marker("bd-plus")]), &[]);
    let mut changed = snapshot(vec![marker("bd-plus")]);
    changed.lexicon.entries[0].allomorphs[0].forms = vec![ws("kaa")];
    let (after, _) = serve_snapshot(&changed, &[]);
    assert_ne!(parts(&base)[0], parts(&after)[0]);
    assert_eq!(
        parts(&base)[1],
        parts(&after)[1],
        "writing systems did not change"
    );
    assert_ne!(id(&base), id(&after));
}

#[test]
fn a_writing_system_exemplar_change_gives_a_new_identity() {
    let mut a = snapshot(vec![marker("bd-plus")]);
    a.project.exemplar_characters = vec!["k".into(), "a".into()];
    let mut b = a.clone();
    b.project.exemplar_characters = vec!["k".into(), "a".into(), "ch".into()];
    let (ra, _) = serve_snapshot(&a, &[]);
    let (rb, _) = serve_snapshot(&b, &[]);
    assert_ne!(parts(&ra)[1], parts(&rb)[1]);
    assert_ne!(id(&ra), id(&rb));
}

#[test]
fn the_ready_writing_system_display_settings_do_not_feed_the_identity() {
    let a = snapshot(vec![marker("bd-plus")]);
    let mut b = a.clone();
    b.project.writing_systems = vec![pg_snapshot::WritingSystem {
        tag: "sen".into(),
        direction: Some(pg_snapshot::Direction::Rtl),
        default_font: Some("Scheherazade New".into()),
        exemplar: None,
        auxiliary: None,
        punctuation: None,
    }];
    let (ra, _) = serve_snapshot(&a, &[]);
    let (rb, _) = serve_snapshot(&b, &[]);
    assert_ne!(ra["writingSystems"], rb["writingSystems"]);
    assert_eq!(id(&ra), id(&rb));
    assert_eq!(ra["configHash"], rb["configHash"]);
}

fn fixture_fwdata() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../pg-parse/tests/data/vernacular-default-ws-only/project.fwdata")
}

#[test]
fn an_fwdata_edit_that_cannot_change_a_parse_keeps_the_identity() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("Proj.fwdata");
    let original = std::fs::read_to_string(fixture_fwdata()).unwrap();
    std::fs::write(&project, &original).unwrap();
    let (base, _) = serve(&project, &[]);
    // A text and a note added to the project: the bytes change, nothing the parser reads does.
    let extra = r#"<rt class="StText" guid="00000000-0000-0000-0000-0000000000a1" ownerguid="00000000-0000-0000-0000-000000000001">
</rt>
<rt class="Note" guid="00000000-0000-0000-0000-0000000000a2" ownerguid="00000000-0000-0000-0000-000000000001">
<Content><AStr ws="en"><Run ws="en">a note</Run></AStr></Content>
</rt>
</languageproject>"#;
    let edited = original.replace("</languageproject>", extra);
    assert_ne!(original, edited);
    std::fs::write(&project, &edited).unwrap();
    let (after, _) = serve(&project, &[]);
    assert_eq!(id(&base), id(&after));
}

#[test]
fn renaming_an_fwdata_file_keeps_the_grammar_id() {
    let dir = tempfile::tempdir().unwrap();
    let alpha = dir.path().join("alpha.fwdata");
    let beta = dir.path().join("beta.fwdata");
    std::fs::copy(fixture_fwdata(), &alpha).unwrap();
    std::fs::copy(fixture_fwdata(), &beta).unwrap();
    let (alpha_ready, _) = serve(&alpha, &[]);
    let (beta_ready, _) = serve(&beta, &[]);
    assert_eq!(
        parts(&alpha_ready)[0],
        parts(&beta_ready)[0],
        "semantic part must not depend on the .fwdata filename"
    );
    assert_eq!(id(&alpha_ready), id(&beta_ready));
}

#[test]
fn a_writing_system_store_change_beside_an_fwdata_project_gives_a_new_identity() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("Proj.fwdata");
    std::fs::copy(fixture_fwdata(), &project).unwrap();
    let store = dir.path().join("WritingSystemStore");
    std::fs::create_dir_all(&store).unwrap();
    let ldml = |exemplars: &str| {
        format!(
            r#"<ldml><identity><language type="fx"/></identity><characters><exemplarCharacters>{exemplars}</exemplarCharacters></characters></ldml>"#
        )
    };
    std::fs::write(store.join("fx.ldml"), ldml("[a-c{ch}]")).unwrap();
    let (base, _) = serve(&project, &[]);
    std::fs::write(store.join("fx.ldml"), ldml("[a-d{ch}]")).unwrap();
    let (after, _) = serve(&project, &[]);
    assert_ne!(parts(&base)[1], parts(&after)[1]);
    assert_ne!(id(&base), id(&after));
}

#[test]
fn different_options_give_a_new_config_hash_and_the_same_grammar_id() {
    let g = snapshot(vec![marker("bd-plus")]);
    let (base, base_answer) = serve_snapshot(&g, &[]);
    for flags in [
        vec!["--work-cap", "1000"],
        vec!["--word-timeout-ms", "5000"],
        vec!["--word-mem-cap-mib", "50"],
        vec!["--guess=false"],
        vec!["--remove-redundant-deletion-unapplications=false"],
    ] {
        let (other, answer) = serve_snapshot(&g, &flags);
        assert_eq!(id(&base), id(&other), "{flags:?}");
        assert_ne!(base["configHash"], other["configHash"], "{flags:?}");
        assert_eq!(answer["configHash"], other["configHash"], "{flags:?}");
    }
    assert_eq!(base_answer["configHash"], base["configHash"]);
}

#[test]
fn a_grammar_xml_input_has_an_identity_without_writing_systems() {
    let xml = Path::new(env!("CARGO_MANIFEST_DIR")).join("../pg-parse/tests/data/trace-family.xml");
    let (ready, answer) = serve(&xml, &[]);
    assert_eq!(parts(&ready)[1], "none");
    assert_eq!(answer["grammarId"], ready["grammarId"]);
    let (again, _) = serve(&xml, &[]);
    assert_eq!(id(&ready), id(&again));
}
