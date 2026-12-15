//! `import-fieldworks-words`: a FieldWorks added-word `.dic` becomes the accepted list of a new `pangloss-word-lists/v1` document, and a bad input is a named error, never an empty list.

use std::path::Path;
use std::process::{Command, Output};

use serde_json::Value;

const BIN: &str = env!("CARGO_BIN_EXE_pangloss");

const DIC: &str = "3\nXXPatternWordDoNotDeleteXX/C\nchenchihi\nembunduki/C\nna\\/me po:n\n";

fn run(args: &[&std::ffi::OsStr]) -> Output {
    Command::new(BIN)
        .args(args)
        .output()
        .expect("pangloss runs")
}

fn import(extra: &[&str], out: &Path) -> Output {
    let mut args: Vec<&std::ffi::OsStr> = vec!["import-fieldworks-words".as_ref()];
    args.extend(extra.iter().map(std::ffi::OsStr::new));
    args.push("--out".as_ref());
    args.push(out.as_os_str());
    run(&args)
}

fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

#[test]
fn writes_the_words_as_a_canonical_accepted_list() {
    let dir = tempfile::tempdir().unwrap();
    let dic = dir.path().join("swh.dic");
    std::fs::write(&dic, DIC).unwrap();
    let out = dir.path().join("swh.words.json");
    let o = import(&["--language", "swh", "--dic", dic.to_str().unwrap()], &out);
    assert!(o.status.success(), "{}", stderr(&o));
    let text = std::fs::read_to_string(&out).unwrap();
    assert!(text.ends_with("}\n"));
    let doc: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(doc["format"], "pangloss-word-lists/v1");
    assert_eq!(doc["language"], "swh");
    assert_eq!(
        doc["accepted"],
        serde_json::json!(["chenchihi", "embunduki", "na/me"])
    );
    assert_eq!(doc["ignored"], serde_json::json!([]));
}

#[test]
fn an_existing_output_is_never_replaced() {
    let dir = tempfile::tempdir().unwrap();
    let dic = dir.path().join("swh.dic");
    std::fs::write(&dic, DIC).unwrap();
    let out = dir.path().join("kept.json");
    std::fs::write(&out, "mine").unwrap();
    let o = import(&["--language", "swh", "--dic", dic.to_str().unwrap()], &out);
    assert_eq!(o.status.code(), Some(1));
    assert!(stderr(&o).contains("output_unwritable"), "{}", stderr(&o));
    assert_eq!(std::fs::read_to_string(&out).unwrap(), "mine");
}

#[test]
fn a_folder_is_searched_by_the_tag_chain() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("fil.dic"),
        "2\nXXPatternWordDoNotDeleteXX\nbahay\n",
    )
    .unwrap();
    std::fs::write(dir.path().join("ngq.dic"), DIC).unwrap();
    let out = dir.path().join("fil.words.json");
    let o = import(
        &[
            "--language",
            "fil-Latn-PH",
            "--dir",
            dir.path().to_str().unwrap(),
        ],
        &out,
    );
    assert!(o.status.success(), "{}", stderr(&o));
    let doc: Value = serde_json::from_str(&std::fs::read_to_string(&out).unwrap()).unwrap();
    assert_eq!(doc["language"], "fil-Latn-PH");
    assert_eq!(doc["accepted"], serde_json::json!(["bahay"]));
}

#[test]
fn a_language_with_no_dictionary_is_a_named_error() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("ngq.dic"), DIC).unwrap();
    let out = dir.path().join("o.json");
    let o = import(
        &["--language", "swh", "--dir", dir.path().to_str().unwrap()],
        &out,
    );
    assert_eq!(o.status.code(), Some(1));
    assert!(
        stderr(&o).contains("dictionary_not_found"),
        "{}",
        stderr(&o)
    );
    assert!(!out.exists());
}

#[test]
fn an_unreadable_or_malformed_dictionary_is_a_named_error_not_an_empty_list() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("o.json");
    let missing = dir.path().join("none.dic");
    let o = import(
        &["--language", "swh", "--dic", missing.to_str().unwrap()],
        &out,
    );
    assert!(
        stderr(&o).contains("dictionary_unreadable"),
        "{}",
        stderr(&o)
    );

    for (name, bytes) in [
        ("empty.dic", &b""[..]),
        ("binary.dic", &b"3\0\0\n"[..]),
        (
            "latin1.dic",
            &b"1\nXXPatternWordDoNotDeleteXX\ncaf\xe9\n"[..],
        ),
        ("notes.dic", &b"# not a dictionary\n"[..]),
    ] {
        let dic = dir.path().join(name);
        std::fs::write(&dic, bytes).unwrap();
        let o = import(&["--language", "swh", "--dic", dic.to_str().unwrap()], &out);
        assert_eq!(o.status.code(), Some(1), "{name}: {}", stderr(&o));
        assert!(
            stderr(&o).contains("dictionary_malformed"),
            "{name}: {}",
            stderr(&o)
        );
        assert!(!out.exists(), "{name} wrote a file");
    }
}

#[test]
fn flags_are_checked() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("o.json");
    let o = import(&["--dic", "x.dic"], &out);
    assert_eq!(o.status.code(), Some(2));
    let o = import(&["--language", "swh", "--dic", "a.dic", "--dir", "d"], &out);
    assert_eq!(o.status.code(), Some(2));
    assert!(stderr(&o).contains("--dic and --dir"), "{}", stderr(&o));
    let o = run(&[
        "import-fieldworks-words".as_ref(),
        "--language".as_ref(),
        "swh".as_ref(),
    ]);
    assert_eq!(o.status.code(), Some(2));
    assert!(stderr(&o).contains("--out"), "{}", stderr(&o));
}

#[test]
fn json_failure_is_one_error_document() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("o.json");
    let dic = dir.path().join("empty.dic");
    std::fs::write(&dic, "").unwrap();
    let o = import(
        &[
            "--language",
            "swh",
            "--dic",
            dic.to_str().unwrap(),
            "--json",
        ],
        &out,
    );
    let doc: Value = serde_json::from_slice(&o.stdout).expect("one pangloss.error");
    assert_eq!(doc["code"], "dictionary_malformed");
}

#[test]
fn json_result_names_each_left_out_entry_by_line() {
    let dir = tempfile::tempdir().unwrap();
    let dic = dir.path().join("swh.dic");
    std::fs::write(&dic, "2\nXXPatternWordDoNotDeleteXX\nkitabu\na\\ b\n").unwrap();
    let out = dir.path().join("o.json");
    let o = import(
        &[
            "--language",
            "swh",
            "--dic",
            dic.to_str().unwrap(),
            "--json",
        ],
        &out,
    );
    assert!(o.status.success(), "{}", stderr(&o));
    let doc: Value = serde_json::from_slice(&o.stdout).expect("one result document");
    assert_eq!(doc["schema"], "pangloss.import-fieldworks-words");
    assert_eq!(doc["accepted"], 1);
    assert_eq!(
        doc["skipped"],
        serde_json::json!([{"line": 4, "entry": "a b", "reason": "whitespace"}])
    );
    assert!(stderr(&o).contains("line 4"), "{}", stderr(&o));
}
