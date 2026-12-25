//! `pangloss batch --lexicon` and `pangloss generate --requests --lexicon` CLI integration tests (#1545).

use std::path::Path;
use std::process::Command;

use pg_lexicon::{AddRequest, EntryAuthority, EntryId, LexiconDocument};
use pg_parse::EngineConfig;
use pg_service::{GrammarSource, LoadReport, Session};
use serde_json::{json, Value};

const TOY_XML: &str = include_str!("../../../tools/fixtures/supplied-lexicon-host-smoke.xml");
const KAT_FWDATA: &str =
    include_str!("../../../../docs/divergences/evidence/071/kat-fixture-with-k.fwdata");
const KAT_NOUN_GUID: &str = "00000000-0000-0000-0000-000000000030";
const KAT_NOUN_BYTES: [u8; 16] = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x30];

fn bin() -> Command {
    Command::new(env!("CARGO_BIN_EXE_pangloss"))
}

fn write_lexicon(
    dir: &Path,
    grammar_path: &Path,
    build: impl FnOnce(&Session),
) -> (std::path::PathBuf, LexiconDocument) {
    let loaded = pg_load::load(
        pg_load::Source::Path(grammar_path),
        &pg_load::LoadOptions {
            capture_source_bytes: true,
            ..Default::default()
        },
    )
    .expect("grammar loads");
    let semantic_hash = match &loaded.snapshot {
        Some(snapshot) => snapshot.grammar_hash(),
        None => {
            use sha2::{Digest, Sha256};
            let bytes = std::fs::read(grammar_path).expect("read xml");
            let digest = Sha256::digest(bytes);
            digest.iter().map(|b| format!("{b:02x}")).collect()
        }
    };
    let session = Session::open(
        loaded.grammar,
        GrammarSource {
            semantic_hash,
            writing_system_digest: None,
        },
        EngineConfig::cli(),
        LoadReport::default(),
    );
    build(&session);
    let doc = session.lexicon().expect("lexicon").export_document();
    let path = dir.join("lexicon.json");
    std::fs::write(&path, serde_json::to_string_pretty(&doc).unwrap()).unwrap();
    (path, doc)
}

#[test]
fn batch_lexicon_parses_added_root_on_hc_xml_and_query_fields() {
    let dir = tempfile::tempdir().unwrap();
    let grammar_path = dir.path().join("toy.xml");
    std::fs::write(&grammar_path, TOY_XML).unwrap();

    // Add `lumi` (mprC1) so both bare `lumi` and inflected `lumisi` parse.
    let (lex_path, doc) = write_lexicon(dir.path(), &grammar_path, |session| {
        let lex = session.lexicon().unwrap();
        let c1 = lex
            .catalog()
            .signatures()
            .iter()
            .find(|s| s.canonical_encoding.contains("mprC1"))
            .unwrap()
            .id
            .clone();
        lex.add(AddRequest {
            stem: "lumi".into(),
            gloss: String::new(),
            signatures: vec![c1],
            expected_revision: None,
        })
        .unwrap();
    });
    let added_id = doc.entries[0].id.as_str().to_string();
    let expected_sig = doc.entries[0].signatures[0].as_str().to_string();

    let words_path = dir.path().join("words.txt");
    std::fs::write(&words_path, "lumi\nlumisi\n").unwrap();
    let out_path = dir.path().join("out.tsv");
    let analyses_path = dir.path().join("analyses.jsonl");

    let output = bin()
        .args([
            "batch",
            grammar_path.to_str().unwrap(),
            words_path.to_str().unwrap(),
            "--out",
            out_path.to_str().unwrap(),
            "--analyses",
            analyses_path.to_str().unwrap(),
            "--query-fields",
            "--analysis-facts",
            "--lexicon",
            lex_path.to_str().unwrap(),
            "--threads",
            "1",
        ])
        .output()
        .expect("run batch");
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let rows: Vec<Value> = std::fs::read_to_string(&analyses_path)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(rows.len(), 2);

    assert_eq!(rows[0]["word"], "lumi");
    assert_eq!(rows[0]["unavailable"], json!([]));
    let added_morph = &rows[0]["analyses"][0]["morphs"][0];
    assert_eq!(added_morph["suppliedEntry"], added_id);
    assert_eq!(added_morph["entry"], added_id);
    assert_eq!(added_morph["signature"], format!("{added_id}:-"));
    assert!(added_morph["form"].is_null());
    assert!(added_morph["msa"].is_null());
    let fact_morph = &rows[0]["analyses"][0]["facts"]["morphs"][0];
    assert_eq!(fact_morph["role"], "root", "{}", rows[0]);
    assert_eq!(fact_morph["class"], expected_sig, "{}", rows[0]);
    assert!(fact_morph.get("classAbsent").is_none(), "{}", rows[0]);

    // Same root parses identically with --threads 2.
    let out_mt = dir.path().join("out-mt.tsv");
    let analyses_mt = dir.path().join("analyses-mt.jsonl");
    let mt_status = bin()
        .args([
            "batch",
            grammar_path.to_str().unwrap(),
            words_path.to_str().unwrap(),
            "--out",
            out_mt.to_str().unwrap(),
            "--analyses",
            analyses_mt.to_str().unwrap(),
            "--lexicon",
            lex_path.to_str().unwrap(),
            "--threads",
            "2",
        ])
        .output()
        .expect("run batch --threads 2");
    assert!(
        mt_status.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&mt_status.stderr)
    );
    let mt_first: Value = serde_json::from_str(
        std::fs::read_to_string(&analyses_mt)
            .unwrap()
            .lines()
            .next()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        mt_first["analyses"][0]["morphs"][0]["suppliedEntry"],
        added_id
    );

    // On raw HC XML the plural affix has no FieldWorks MSA GUID, so TSV reports ok while `unavailable` states why it cannot project.
    assert_eq!(rows[1]["word"], "lumisi");
    assert_eq!(rows[1]["invalidShape"], json!(false));
    let tsv = std::fs::read_to_string(&out_path).unwrap();
    assert!(
        tsv.contains("\tlumisi\t") && tsv.contains("\tok\t"),
        "{tsv}"
    );
    assert!(
        rows[1]["unavailable"]
            .as_array()
            .unwrap()
            .iter()
            .any(|msg| msg
                .as_str()
                .is_some_and(|s| s.contains("no authoritative source MSA GUID"))),
        "{}",
        rows[1]
    );
}

#[test]
fn batch_lexicon_parses_override_on_fwdata() {
    let dir = tempfile::tempdir().unwrap();
    let fwdata_path = dir.path().join("kat.fwdata");
    std::fs::write(&fwdata_path, KAT_FWDATA).unwrap();

    // Override `KAT_NOUN_GUID` (`kat`) with `kad` (same 128-bit EntryId).
    let (lex_path, doc) = write_lexicon(dir.path(), &fwdata_path, |session| {
        let lex = session.lexicon().unwrap();
        let noun = lex
            .catalog()
            .signatures()
            .iter()
            .find(|s| {
                s.canonical_encoding
                    .contains("00000000-0000-0000-0000-00000000000b")
            })
            .expect("noun signature")
            .id
            .clone();
        lex.add(AddRequest {
            stem: "kad".into(),
            gloss: String::new(),
            signatures: vec![noun],
            expected_revision: None,
        })
        .unwrap();
        let mut doc = lex.export_document();
        doc.entries[0].id = EntryId::from_bytes(KAT_NOUN_BYTES);
        doc.entries[0].authority = EntryAuthority::SuppliedOverride {
            official_entry_id: KAT_NOUN_GUID.into(),
            note: None,
        };
        lex.import_document(doc).unwrap();
    });
    let override_id = doc.entries[0].id.as_str().to_string();

    let words_path = dir.path().join("words.txt");
    std::fs::write(&words_path, "kad\n").unwrap();
    let out_path = dir.path().join("out.tsv");
    let analyses_path = dir.path().join("analyses.jsonl");

    let output = bin()
        .args([
            "batch",
            fwdata_path.to_str().unwrap(),
            words_path.to_str().unwrap(),
            "--out",
            out_path.to_str().unwrap(),
            "--analyses",
            analyses_path.to_str().unwrap(),
            "--query-fields",
            "--lexicon",
            lex_path.to_str().unwrap(),
            "--threads",
            "1",
        ])
        .output()
        .expect("run batch");
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let row: Value = serde_json::from_str(
        std::fs::read_to_string(&analyses_path)
            .unwrap()
            .lines()
            .next()
            .expect("one row"),
    )
    .unwrap();
    assert_eq!(row["word"], "kad");
    assert_eq!(row["unavailable"], json!([]));
    let morph = &row["analyses"][0]["morphs"][0];
    assert_eq!(morph["suppliedEntry"], override_id);
    assert_eq!(morph["entry"], override_id);
    assert_eq!(morph["overridesEntry"], KAT_NOUN_GUID);
}

#[test]
fn batch_lexicon_empty_document_matches_without_lexicon() {
    let dir = tempfile::tempdir().unwrap();
    let grammar_path = dir.path().join("toy.xml");
    std::fs::write(&grammar_path, TOY_XML).unwrap();
    let (lex_path, _) = write_lexicon(dir.path(), &grammar_path, |_| {});
    let words_path = dir.path().join("words.txt");
    std::fs::write(&words_path, "milu\nlumi\n").unwrap();

    let run = |extra: &[&str], tag: &str| {
        let out = dir.path().join(format!("{tag}.tsv"));
        let ana = dir.path().join(format!("{tag}.jsonl"));
        let status = bin()
            .args([
                "batch",
                grammar_path.to_str().unwrap(),
                words_path.to_str().unwrap(),
                "--out",
                out.to_str().unwrap(),
                "--analyses",
                ana.to_str().unwrap(),
                "--threads",
                "1",
            ])
            .args(extra)
            .output()
            .expect("run batch");
        assert!(
            status.status.success(),
            "{tag}: {}",
            String::from_utf8_lossy(&status.stderr)
        );
        let tsv_stripped: Vec<String> = std::fs::read_to_string(&out)
            .unwrap()
            .lines()
            .map(|line| {
                let mut cols: Vec<&str> = line.split('\t').collect();
                if cols.len() >= 4 && cols[2] != "STARTED" {
                    cols[2] = "MS";
                }
                cols.join("\t")
            })
            .collect();
        let ana_stripped: Vec<Value> = std::fs::read_to_string(&ana)
            .unwrap()
            .lines()
            .map(|l| {
                let mut v: Value = serde_json::from_str(l).unwrap();
                v.as_object_mut().unwrap().remove("elapsedMs");
                v
            })
            .collect();
        (tsv_stripped, ana_stripped)
    };

    let base = run(&[], "base");
    let empty = run(&["--lexicon", lex_path.to_str().unwrap()], "empty");
    assert_eq!(base, empty);
}

#[test]
fn batch_lexicon_refuses_missing_malformed_and_incompatible_flags() {
    let dir = tempfile::tempdir().unwrap();
    let grammar_path = dir.path().join("toy.xml");
    std::fs::write(&grammar_path, TOY_XML).unwrap();
    let words_path = dir.path().join("words.txt");
    std::fs::write(&words_path, "milu\n").unwrap();
    let (lex_path, _) = write_lexicon(dir.path(), &grammar_path, |_| {});
    let bad_path = dir.path().join("bad.json");
    std::fs::write(&bad_path, "{not json").unwrap();

    let out_keep = dir.path().join("keep.tsv");
    let ana_keep = dir.path().join("keep.jsonl");
    std::fs::write(&out_keep, "sentinel-tsv\n").unwrap();
    std::fs::write(&ana_keep, "sentinel-jsonl\n").unwrap();

    for path in [dir.path().join("missing.json"), bad_path] {
        let out = bin()
            .args([
                "batch",
                grammar_path.to_str().unwrap(),
                words_path.to_str().unwrap(),
                "--out",
                out_keep.to_str().unwrap(),
                "--analyses",
                ana_keep.to_str().unwrap(),
                "--lexicon",
                path.to_str().unwrap(),
            ])
            .output()
            .expect("run batch");
        assert!(
            !out.status.success(),
            "expected failure for {}",
            path.display()
        );
        assert_eq!(
            std::fs::read_to_string(&out_keep).unwrap(),
            "sentinel-tsv\n",
            "existing --out must not be truncated"
        );
        assert_eq!(
            std::fs::read_to_string(&ana_keep).unwrap(),
            "sentinel-jsonl\n",
            "existing --analyses must not be truncated"
        );
    }

    for extra in [
        vec!["--screen-first", "skip"],
        vec!["--stats"],
        vec!["--engine", "hc"],
        vec!["--result-cache", dir.path().join("rc").to_str().unwrap()],
    ] {
        let out = bin()
            .args([
                "batch",
                grammar_path.to_str().unwrap(),
                words_path.to_str().unwrap(),
                "--lexicon",
                lex_path.to_str().unwrap(),
            ])
            .args(&extra)
            .output()
            .expect("run batch");
        assert!(!out.status.success(), "expected refusal for {extra:?}");
    }
}

#[test]
fn generate_requests_lexicon_on_fwdata_generates_supplied_root_and_refuses_unknown() {
    let dir = tempfile::tempdir().unwrap();
    let fwdata_path = dir.path().join("kat.fwdata");
    std::fs::write(&fwdata_path, KAT_FWDATA).unwrap();

    let (lex_path, doc) = write_lexicon(dir.path(), &fwdata_path, |session| {
        let lex = session.lexicon().unwrap();
        let noun = lex
            .catalog()
            .signatures()
            .iter()
            .find(|s| {
                s.canonical_encoding
                    .contains("00000000-0000-0000-0000-00000000000b")
            })
            .expect("noun signature")
            .id
            .clone();
        lex.add(AddRequest {
            stem: "kad".into(),
            gloss: String::new(),
            signatures: vec![noun],
            expected_revision: None,
        })
        .unwrap();
    });
    let id = doc.entries[0].id.as_str().to_string();
    let missing = EntryId::from_bytes([0x99; 16]).as_str().to_string();
    let malformed = "pgl_00000000000000000000000000";

    let requests_path = dir.path().join("requests.jsonl");
    let lines = [
        json!({"id":"1","op":"generate","request":{"schemaVersion":1,"root":{"entryGuid":id},"morphemes":[]}}),
        json!({"id":"2","op":"generate","request":{"schemaVersion":1,"root":{"entryGuid":missing},"morphemes":[]}}),
        json!({"id":"3","op":"generate","request":{"schemaVersion":1,"root":{"entryGuid":malformed},"morphemes":[]}}),
        json!({"id":"4","op":"generate","request":{"schemaVersion":1,"root":{"entryGuid":id},"morphemes":[{"entryGuid":id}]}}),
    ];
    std::fs::write(
        &requests_path,
        lines
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join("\n")
            + "\n",
    )
    .unwrap();

    let out = bin()
        .args([
            "generate",
            fwdata_path.to_str().unwrap(),
            "--requests",
            requests_path.to_str().unwrap(),
            "--lexicon",
            lex_path.to_str().unwrap(),
        ])
        .output()
        .expect("run generate --requests --lexicon");
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let rows: Vec<Value> = String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(rows.len(), 4);
    assert_eq!(rows[0]["type"], "result", "{}", rows[0]);
    assert_eq!(rows[0]["seeds"][0]["surfaces"][0]["surface"], "kad");
    assert_eq!(rows[0]["seeds"][0]["allomorphs"][0]["entryGuid"], id);
    assert_eq!(rows[1]["type"], "error", "{}", rows[1]);
    assert_eq!(rows[1]["code"], "bad_request");
    assert_eq!(rows[1]["reason"], "unknown_supplied_root");
    assert_eq!(rows[2]["type"], "error", "{}", rows[2]);
    assert_eq!(rows[2]["code"], "bad_request");
    assert_eq!(rows[2]["reason"], "invalid_supplied_id");
    assert_eq!(rows[3]["type"], "error", "{}", rows[3]);
    assert_eq!(rows[3]["code"], "bad_request");
    assert_eq!(rows[3]["reason"], "supplied_root_unavailable");

    // Cold `generate --requests` without `--lexicon` reports `supplied_root_unavailable`.
    let cold_out = bin()
        .args([
            "generate",
            fwdata_path.to_str().unwrap(),
            "--requests",
            requests_path.to_str().unwrap(),
        ])
        .output()
        .expect("run cold generate --requests");
    assert!(
        cold_out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&cold_out.stderr)
    );
    let cold_rows: Vec<Value> = String::from_utf8(cold_out.stdout)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(cold_rows[0]["type"], "error", "{}", cold_rows[0]);
    assert_eq!(cold_rows[0]["code"], "bad_request");
    assert_eq!(cold_rows[0]["reason"], "supplied_root_unavailable");
}
