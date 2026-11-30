//! A synthesized segment underspecified for the feature its members differ on prints the first matching character-table
//! representation, exactly as C# `GenerateWords` does (`Shape.ToString` takes `GetMatchingStrReps(node).FirstOrDefault()`).
//! Parse still accepts every member (conformance#38).

use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_pangloss");
const GRAMMAR: &str = include_str!("data/generate-underspecified-output.xml");

fn grammar(dir: &std::path::Path, name: &str, text: &str) -> std::path::PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, text).unwrap();
    path
}

fn generated(path: &std::path::Path) -> Vec<String> {
    let out = Command::new(BIN)
        .arg("generate")
        .arg(path)
        .arg("BADU")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(str::to_string)
        .collect()
}

fn accepts(path: &std::path::Path, word: &str) -> bool {
    let out = Command::new(BIN)
        .arg("parse")
        .arg(path)
        .arg(word)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout)
        .unwrap()
        .trim_end()
        .contains("\tBADU|")
}

#[test]
fn generate_prints_the_first_table_member_and_parse_accepts_every_member() {
    let dir = tempfile::tempdir().unwrap();
    let rl = grammar(dir.path(), "rl.xml", GRAMMAR);
    // C# picks the first unifiable character definition in table order: `r` first gives `ara`.
    assert_eq!(generated(&rl), vec!["ara"]);

    // Moving `l` ahead of `r` in the table moves the pick, which is the table-order artifact the issue describes.
    let l_first = {
        let r_start = GRAMMAR.find("<SegmentDefinition id=\"cR\">").unwrap();
        let l_start = GRAMMAR.find("<SegmentDefinition id=\"cL\">").unwrap();
        let l_end = GRAMMAR[l_start..].find("</SegmentDefinition>").unwrap()
            + l_start
            + "</SegmentDefinition>".len();
        let mut s = String::new();
        s.push_str(&GRAMMAR[..r_start]);
        s.push_str(&GRAMMAR[l_start..l_end]);
        s.push_str(&GRAMMAR[r_start..l_start]);
        s.push_str(&GRAMMAR[l_end..]);
        s
    };
    let lf = grammar(dir.path(), "lf.xml", &l_first);
    assert_eq!(generated(&lf), vec!["ala"]);

    // Parse accepts every member, and the generated form round-trips.
    for path in [&rl, &lf] {
        for word in ["ara", "ala"] {
            assert!(accepts(path, word), "{word} must parse");
        }
        assert!(!accepts(path, "aba"));
    }
}
