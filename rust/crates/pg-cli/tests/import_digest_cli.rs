//! `import --digest` and `batch --analyses` report the grammar digest of the snapshot `import` would write (#1617).

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use pg_snapshot::Snapshot;
use serde_json::Value;

fn run(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_pangloss"))
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// The synthetic project without its one dangling environment reference, under `name`.
fn project(dir: &Path, name: &str) -> String {
    let source = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../pg-fwdata/tests/data/fixture.fwdata"),
    )
    .unwrap();
    let dangling = "<objsur guid=\"00000000-0000-0000-0000-0000000000ff\" t=\"r\" />";
    assert_eq!(source.matches(dangling).count(), 1);
    std::fs::write(dir.join(name), source.replace(dangling, "")).unwrap();
    name.to_string()
}

fn digest_of(dir: &Path, input: &str) -> Value {
    let output = run(dir, &["import", input, "--digest"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert_eq!(stdout.lines().count(), 1, "{stdout}");
    serde_json::from_str(&stdout).unwrap()
}

fn files(dir: &Path) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    found.sort();
    found
}

fn written_snapshot(dir: &Path, project: &str) -> Snapshot {
    let output = run(dir, &["import", project, "--out", "snapshot.json"]);
    assert!(output.status.success(), "{}", stderr(&output));
    Snapshot::from_json(&std::fs::read_to_string(dir.join("snapshot.json")).unwrap()).unwrap()
}

#[test]
fn the_digest_is_the_written_snapshots_and_no_file_is_written() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let project = project(dir, "project.fwdata");

    let before = files(dir);
    let direct = digest_of(dir, &project);
    assert_eq!(files(dir), before);

    let snapshot = written_snapshot(dir, &project);
    assert_eq!(
        direct,
        serde_json::json!({
            "grammarDigest": snapshot.grammar_digest(),
            "grammarDigestSemantics": pg_snapshot::GRAMMAR_DIGEST_SEMANTICS,
            "complete": true,
        })
    );
    assert_eq!(digest_of(dir, "snapshot.json"), direct);
}

#[test]
fn a_renamed_copy_shares_the_digest_and_a_changed_grammar_does_not() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let first = project(dir, "project.fwdata");
    let renamed = project(dir, "copy.fwdata");
    assert_eq!(digest_of(dir, &first), digest_of(dir, &renamed));

    let mut snapshot = written_snapshot(dir, &first);
    let unchanged = snapshot.grammar_digest();
    let hash = snapshot.grammar_hash();
    snapshot.project.name.push('x');
    assert_eq!(snapshot.grammar_digest(), unchanged);
    assert_eq!(
        snapshot.grammar_hash(),
        hash,
        "grammar_hash ignores the project name"
    );
    assert!(snapshot.lexicon.entries.pop().is_some());
    std::fs::write(dir.join("changed.json"), snapshot.to_json()).unwrap();
    assert_ne!(
        digest_of(dir, "changed.json")["grammarDigest"],
        unchanged.as_str()
    );
}

/// `complete` as the project, the snapshot written from it and a batch over that snapshot each report it.
fn assert_complete_everywhere(dir: &Path, project: &str, expected: bool) {
    let direct = digest_of(dir, project);
    assert_eq!(direct["complete"], expected, "direct read");
    written_snapshot(dir, project);
    assert_eq!(digest_of(dir, "snapshot.json"), direct, "written snapshot");
    assert_eq!(batch_digests(dir, "snapshot.json"), vec![direct], "batch");
}

fn batch_digests(dir: &Path, grammar: &str) -> Vec<Value> {
    std::fs::write(dir.join("words.txt"), "a\n").unwrap();
    let output = run(
        dir,
        &[
            "batch",
            grammar,
            "words.txt",
            "--out",
            "out.tsv",
            "--analyses",
            "analyses.jsonl",
        ],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    digest_lines(&output)
}

fn digest_lines(output: &Output) -> Vec<Value> {
    stderr(output)
        .lines()
        .filter_map(|line| line.strip_prefix("GRAMMARDIGEST\t"))
        .map(|json| serde_json::from_str(json).unwrap())
        .collect()
}

/// A project beside a writing system store holding `<vernacular tag>.ldml` with `content`.
fn project_with_ldml(dir: &Path, content: &[u8]) -> String {
    let project = project(dir, "project.fwdata");
    let tag = digest_of_tag(dir, &project);
    std::fs::create_dir(dir.join("WritingSystemStore")).unwrap();
    std::fs::write(dir.join(format!("WritingSystemStore/{tag}.ldml")), content).unwrap();
    project
}

fn digest_of_tag(dir: &Path, project: &str) -> String {
    written_snapshot(dir, project)
        .project
        .vernacular_writing_systems[0]
        .clone()
}

const LDML: &str = "<?xml version=\"1.0\"?><ldml><characters><exemplarCharacters>[a b]</exemplarCharacters></characters></ldml>";

#[test]
fn a_readable_writing_system_store_is_complete() {
    let temp = tempfile::tempdir().unwrap();
    let project = project_with_ldml(temp.path(), LDML.as_bytes());
    assert_complete_everywhere(temp.path(), &project, true);
}

#[test]
fn a_store_that_is_a_file_is_incomplete() {
    let temp = tempfile::tempdir().unwrap();
    let project = project(temp.path(), "project.fwdata");
    std::fs::write(temp.path().join("WritingSystemStore"), b"not a folder").unwrap();
    assert_complete_everywhere(temp.path(), &project, false);
}

#[test]
fn an_unreadable_ldml_is_incomplete() {
    let temp = tempfile::tempdir().unwrap();
    let utf16: Vec<u8> = [0xff, 0xfe]
        .into_iter()
        .chain(LDML.encode_utf16().flat_map(u16::to_le_bytes))
        .collect();
    let project = project_with_ldml(temp.path(), &utf16);
    assert_complete_everywhere(temp.path(), &project, false);
}

#[test]
fn a_truncated_ldml_is_incomplete_and_warns() {
    for cut in ["</exemplarCharacters>", "</ldml>", "ml version"] {
        let temp = tempfile::tempdir().unwrap();
        let cut_at = LDML.find(cut).unwrap();
        let project = project_with_ldml(temp.path(), &LDML.as_bytes()[..cut_at]);
        let output = run(temp.path(), &["import", &project, "--digest"]);
        assert!(
            stderr(&output).contains("Writing-system data for FieldWorks project"),
            "{cut}: {}",
            stderr(&output)
        );
        assert_complete_everywhere(temp.path(), &project, false);
    }
}

#[test]
fn a_snapshot_without_the_record_reports_unknown() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let project = project(dir, "project.fwdata");
    written_snapshot(dir, &project);
    let mut old: Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join("snapshot.json")).unwrap()).unwrap();
    assert!(old["conversionProvenance"]
        .as_object_mut()
        .unwrap()
        .remove("writingSystemsRead")
        .is_some());
    std::fs::write(dir.join("old.json"), old.to_string()).unwrap();
    let report = digest_of(dir, "old.json");
    assert_eq!(report["complete"], Value::Null);
    assert!(report.as_object().unwrap().contains_key("complete"));
    assert_eq!(batch_digests(dir, "old.json"), vec![report]);
}

#[test]
fn a_fatal_source_refuses_as_import_does() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    std::fs::write(
        dir.join("fatal.fwdata"),
        r#"<?xml version="1.0"?><languageproject>
<rt class="LangProject" guid="00000000-0000-0000-0000-000000000001"/>
<rt class="LexDb"/>
</languageproject>"#,
    )
    .unwrap();
    let plain = run(dir, &["import", "fatal.fwdata"]);
    let digest = run(dir, &["import", "fatal.fwdata", "--digest"]);
    assert_eq!(digest.status.code(), plain.status.code());
    assert_eq!(digest.status.code(), Some(1));
    assert!(digest.stdout.is_empty());
    assert_eq!(stderr(&digest), stderr(&plain));
}

#[test]
fn digest_with_out_is_a_usage_error() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let project = project(dir, "project.fwdata");
    let output = run(dir, &["import", &project, "--digest", "--out", "s.json"]);
    assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
    assert!(output.stdout.is_empty());
    assert!(!dir.join("s.json").exists());
}

#[test]
fn batch_analyses_reports_the_digest_of_the_grammar_it_loaded() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let project = project(dir, "project.fwdata");
    assert_eq!(batch_digests(dir, &project), vec![digest_of(dir, &project)]);
    let plain = run(dir, &["batch", &project, "words.txt", "--out", "out.tsv"]);
    assert!(plain.status.success(), "{}", stderr(&plain));
    assert_eq!(digest_lines(&plain), Vec::<Value>::new());

    std::fs::write(dir.join("two.txt"), "a\nb\n").unwrap();
    let limited = run(
        dir,
        &[
            "batch",
            &project,
            "two.txt",
            "--out",
            "limited.tsv",
            "--analyses",
            "limited.jsonl",
            "--max-words",
            "1",
        ],
    );
    assert!(limited.status.success(), "{}", stderr(&limited));
    let tsv = std::fs::read_to_string(dir.join("limited.tsv")).unwrap();
    assert!(tsv.contains("NOTPARSED"), "{tsv}");
    assert_eq!(digest_lines(&limited), vec![digest_of(dir, &project)]);
}

#[test]
fn citation_form_edit_without_strata_keeps_digest_and_parse_results() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let project = project(dir, "project.fwdata");
    let mut snapshot = written_snapshot(dir, &project);
    let tag = snapshot.project.vernacular_writing_systems[0].clone();
    // Use phonemes defined by the fixture so "ad" parses via the voicing rule (at -> ad).
    snapshot.lexicon.entries[0].allomorphs[0].forms[0].form = "at".to_string();

    assert_eq!(
        snapshot.morphology.parser_parameters.strata.as_deref(),
        Some(""),
        "fixture project has an empty <Strata /> element"
    );
    let mut with_strata = snapshot.clone();
    with_strata.morphology.parser_parameters.strata = Some("Morphology,Phonology".to_string());
    let mut with_strata_edited = with_strata.clone();
    with_strata_edited.lexicon.entries[0].citation_form = vec![pg_snapshot::WsForm {
        ws: tag.clone(),
        form: "renamed-headword".to_string(),
    }];
    std::fs::write(dir.join("strata_before.json"), with_strata.to_json()).unwrap();
    std::fs::write(dir.join("strata_after.json"), with_strata_edited.to_json()).unwrap();
    assert_ne!(
        digest_of(dir, "strata_before.json"),
        digest_of(dir, "strata_after.json"),
        "with Strata set, editing citation_form must change grammarDigest"
    );

    std::fs::write(dir.join("before.json"), snapshot.to_json()).unwrap();
    snapshot.lexicon.entries[0].citation_form = vec![pg_snapshot::WsForm {
        ws: tag,
        form: "renamed-headword".to_string(),
    }];
    std::fs::write(dir.join("after.json"), snapshot.to_json()).unwrap();

    let digest_before = digest_of(dir, "before.json");
    let digest_after = digest_of(dir, "after.json");
    assert_eq!(digest_before, digest_after);
    assert_eq!(
        digest_before["grammarDigestSemantics"],
        "snapshot-grammar-sha256-v2"
    );

    std::fs::write(dir.join("words.txt"), "ad\n").unwrap();
    for (name, grammar) in [("before", "before.json"), ("after", "after.json")] {
        let out_tsv = format!("{name}.tsv");
        let out_jsonl = format!("{name}.jsonl");
        let output = run(
            dir,
            &[
                "batch",
                grammar,
                "words.txt",
                "--out",
                &out_tsv,
                "--analyses",
                &out_jsonl,
            ],
        );
        assert!(output.status.success(), "{}", stderr(&output));
        assert_eq!(digest_lines(&output), vec![digest_before.clone()]);
    }
    let stable_cols = |path: &Path| -> Vec<Vec<String>> {
        std::fs::read_to_string(path)
            .unwrap()
            .lines()
            .map(|line| {
                line.split('\t')
                    .enumerate()
                    .filter(|(idx, _)| *idx != 2)
                    .map(|(_, col)| col.to_string())
                    .collect()
            })
            .collect()
    };
    let before_rows = stable_cols(&dir.join("before.tsv"));
    let after_rows = stable_cols(&dir.join("after.tsv"));
    assert_eq!(before_rows, after_rows);
    assert_eq!(before_rows[0][3], "|ad", "expected parsed analysis for ad");
    let stable_jsonl = |path: &Path| -> Vec<Value> {
        std::fs::read_to_string(path)
            .unwrap()
            .lines()
            .map(|line| {
                let mut row: Value = serde_json::from_str(line).unwrap();
                row.as_object_mut().unwrap().remove("elapsedMs");
                row
            })
            .collect()
    };
    let before_jsonl = stable_jsonl(&dir.join("before.jsonl"));
    let after_jsonl = stable_jsonl(&dir.join("after.jsonl"));
    assert!(!before_jsonl[0]["analyses"].as_array().unwrap().is_empty());
    assert_eq!(before_jsonl, after_jsonl);
}

#[test]
fn import_carries_phonology_descriptions_and_no_provenance_emits_minimal_stub() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let baseline = project(dir, "base.fwdata");
    let described_xml = std::fs::read_to_string(dir.join(&baseline))
        .unwrap()
        .replace(
            "<Name>\n<AUni ws=\"fx\">t</AUni>\n</Name>",
            "<Description>\n<AStr ws=\"en\"><Run ws=\"en\">Voiceless alveolar stop</Run></AStr>\n</Description>\n<Name>\n<AUni ws=\"fx\">t</AUni>\n</Name>",
        )
        .replace(
            "<Name>\n<AUni ws=\"en\">Vowels</AUni>\n</Name>",
            "<Description>\n<AStr ws=\"en\"><Run ws=\"en\">Syllabic nuclei</Run></AStr>\n</Description>\n<Name>\n<AUni ws=\"en\">Vowels</AUni>\n</Name>",
        )
        .replace(
            "<Name>\n<AUni ws=\"en\">Voicing</AUni>\n</Name>",
            "<Description>\n<AStr ws=\"en\"><Run ws=\"en\">Post-vocalic voicing</Run></AStr>\n</Description>\n<Name>\n<AUni ws=\"en\">Voicing</AUni>\n</Name>",
        );
    std::fs::write(dir.join("described.fwdata"), described_xml).unwrap();

    let expected_digest = digest_of(dir, "described.fwdata");
    assert_eq!(expected_digest, digest_of(dir, &baseline));

    let full_out = run(dir, &["import", "described.fwdata", "--out", "full.json"]);
    assert!(full_out.status.success(), "{}", stderr(&full_out));
    let full_raw = std::fs::read_to_string(dir.join("full.json")).unwrap();
    assert!(
        full_raw.contains("\n  "),
        "default import stays pretty-printed"
    );
    let full_json: Value = serde_json::from_str(&full_raw).unwrap();
    assert_eq!(full_json["conversionProvenance"]["schemaVersion"], 2);
    assert!(!full_json["conversionProvenance"]["sourceObjects"]
        .as_array()
        .unwrap()
        .is_empty());
    assert_eq!(
        full_json["phonology"]["descriptions"]["00000000-0000-0000-0000-000000000012"],
        "Voiceless alveolar stop"
    );
    assert_eq!(
        full_json["phonology"]["descriptions"]["00000000-0000-0000-0000-000000000016"],
        "Syllabic nuclei"
    );
    assert_eq!(
        full_json["phonology"]["descriptions"]["00000000-0000-0000-0000-000000000018"],
        "Post-vocalic voicing"
    );

    let lean_out = run(
        dir,
        &[
            "import",
            "described.fwdata",
            "--no-provenance",
            "--out",
            "lean.json",
        ],
    );
    assert!(lean_out.status.success(), "{}", stderr(&lean_out));
    let lean_raw = std::fs::read_to_string(dir.join("lean.json")).unwrap();
    assert!(
        !lean_raw.contains('\n'),
        "--no-provenance writes compact JSON"
    );
    let lean_json: Value = serde_json::from_str(&lean_raw).unwrap();
    let prov = &lean_json["conversionProvenance"];
    assert_eq!(prov["schemaVersion"], 1);
    assert_eq!(prov["sourceInventoryStatus"], "importedComplete");
    assert_eq!(prov["writingSystemsRead"], true);
    assert_eq!(
        prov["sourceCensus"],
        full_json["conversionProvenance"]["sourceCensus"]
    );
    assert_eq!(
        prov["importIssues"],
        full_json["conversionProvenance"]["importIssues"]
    );
    assert_eq!(prov["sourceObjects"], serde_json::json!([]));
    assert_eq!(prov["importLoadDecisions"], serde_json::json!([]));
    for stage in [
        "authored",
        "considered",
        "selected",
        "represented",
        "rejected",
        "synthesized",
    ] {
        assert_eq!(prov["graphToSnapshot"][stage], serde_json::json!([]));
    }
    assert_eq!(
        lean_json["phonology"]["descriptions"],
        full_json["phonology"]["descriptions"]
    );
    assert!(lean_raw.len() < full_raw.len());

    let full_snap = Snapshot::from_json(&full_raw).unwrap();
    let lean_snap = Snapshot::from_json(&lean_raw).expect("minimal snapshot parses");
    assert_eq!(lean_snap.grammar_hash(), full_snap.grammar_hash());
    assert_eq!(lean_snap.grammar_digest(), full_snap.grammar_digest());

    let lean_digest = digest_of(dir, "lean.json");
    assert_eq!(lean_digest, expected_digest);
    assert_eq!(lean_digest["complete"], true);

    let full_parse = run(dir, &["parse", "full.json", "kat"]);
    assert!(full_parse.status.success(), "{}", stderr(&full_parse));
    let lean_parse = run(dir, &["parse", "lean.json", "kat"]);
    assert!(lean_parse.status.success(), "{}", stderr(&lean_parse));
    assert_eq!(lean_parse.stdout, full_parse.stdout);

    std::fs::write(
        dir.join("context.json"),
        br#"{"schema":"pangloss.facts-context","schemaVersion":1,"baselineToken":{"id":"no-prov"},"inputKind":"baseline","dryRunDigest":null}"#,
    )
    .unwrap();
    let facts_out = run(
        dir,
        &[
            "facts",
            "lean.json",
            "--out",
            "lean.sqlite",
            "--context",
            "context.json",
        ],
    );
    assert!(
        !facts_out.status.success(),
        "facts must reject minimal stub"
    );
    assert!(
        stderr(&facts_out).contains("--full-provenance")
            && stderr(&facts_out).contains("--no-provenance")
            && stderr(&facts_out).contains("re-import"),
        "{}",
        stderr(&facts_out)
    );
    assert!(!dir.join("lean.sqlite").exists());

    let conflict = run(
        dir,
        &["import", "described.fwdata", "--digest", "--no-provenance"],
    );
    assert_eq!(conflict.status.code(), Some(2), "{}", stderr(&conflict));
}

#[test]
fn import_compact_and_full_provenance_flags_preserve_output_and_validate_conflicts() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let project = project(dir, "project.fwdata");

    let default_out = run(dir, &["import", &project, "--out", "default.json"]);
    assert!(default_out.status.success(), "{}", stderr(&default_out));
    let default_raw = std::fs::read_to_string(dir.join("default.json")).unwrap();
    assert!(default_raw.contains("\n  "));

    let full_flag_out = run(
        dir,
        &[
            "import",
            &project,
            "--full-provenance",
            "--out",
            "full.json",
        ],
    );
    assert!(full_flag_out.status.success(), "{}", stderr(&full_flag_out));
    assert_eq!(
        std::fs::read_to_string(dir.join("full.json")).unwrap(),
        default_raw
    );

    let compact_out = run(
        dir,
        &["import", &project, "--compact", "--out", "compact.json"],
    );
    assert!(compact_out.status.success(), "{}", stderr(&compact_out));
    let compact_raw = std::fs::read_to_string(dir.join("compact.json")).unwrap();
    assert!(!compact_raw.contains('\n'));
    assert!(compact_raw.len() < default_raw.len());
    let compact_json: Value = serde_json::from_str(&compact_raw).unwrap();
    assert_eq!(compact_json["conversionProvenance"]["schemaVersion"], 2);
    assert!(!compact_json["conversionProvenance"]["sourceObjects"]
        .as_array()
        .unwrap()
        .is_empty());

    let compact_full_out = run(
        dir,
        &[
            "import",
            &project,
            "--compact",
            "--full-provenance",
            "--out",
            "compact_full.json",
        ],
    );
    assert!(
        compact_full_out.status.success(),
        "{}",
        stderr(&compact_full_out)
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("compact_full.json")).unwrap(),
        compact_raw
    );

    let lean_out = run(
        dir,
        &["import", &project, "--no-provenance", "--out", "lean.json"],
    );
    assert!(lean_out.status.success(), "{}", stderr(&lean_out));
    let lean_raw = std::fs::read_to_string(dir.join("lean.json")).unwrap();

    let compact_lean_out = run(
        dir,
        &[
            "import",
            &project,
            "--compact",
            "--no-provenance",
            "--out",
            "compact_lean.json",
        ],
    );
    assert!(
        compact_lean_out.status.success(),
        "{}",
        stderr(&compact_lean_out)
    );
    let compact_lean_raw = std::fs::read_to_string(dir.join("compact_lean.json")).unwrap();
    assert!(!compact_lean_raw.contains('\n'));
    assert!(compact_lean_raw.len() < compact_raw.len());
    assert_eq!(compact_lean_raw, lean_raw);
    let compact_lean_json: Value = serde_json::from_str(&compact_lean_raw).unwrap();
    assert_eq!(
        compact_lean_json["conversionProvenance"]["schemaVersion"],
        1
    );

    let full_parse = run(dir, &["parse", "default.json", "kat"]);
    assert!(full_parse.status.success(), "{}", stderr(&full_parse));
    let compact_parse = run(dir, &["parse", "compact.json", "kat"]);
    assert!(compact_parse.status.success(), "{}", stderr(&compact_parse));
    assert_eq!(compact_parse.stdout, full_parse.stdout);

    for bad_args in [
        &["import", project.as_str(), "--digest", "--compact"][..],
        &["import", project.as_str(), "--digest", "--full-provenance"][..],
        &[
            "import",
            project.as_str(),
            "--full-provenance",
            "--no-provenance",
        ][..],
    ] {
        let output = run(dir, bad_args);
        assert_eq!(
            output.status.code(),
            Some(2),
            "{bad_args:?}: {}",
            stderr(&output)
        );
    }
}
