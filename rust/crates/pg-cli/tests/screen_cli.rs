//! `pangloss screen`: yes, no and undecided rows, the summary counts, a refused grammar, shape.invalid `no` rows, and the `--morphemes sets` refusal with its error document (docs/formats/screen.md).

use std::path::Path;
use std::process::{Command, Output};

use serde_json::Value;

const BIN: &str = env!("CARGO_BIN_EXE_pangloss");

/// One root `kat` over the letters a, t, k.
const GRAMMAR: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>ScreenCliTest</Name>
    <PartsOfSpeech><PartOfSpeech id="n"><Name>Noun</Name></PartOfSpeech></PartsOfSpeech>
    <PhonologicalFeatureSystem>
      <SymbolicFeature id="seg6"><Name>SegId</Name>
        <Symbols><Symbol id="idA">a</Symbol><Symbol id="idT">t</Symbol><Symbol id="idK">k</Symbol></Symbols>
      </SymbolicFeature>
    </PhonologicalFeatureSystem>
    <CharacterDefinitionTable id="table1">
      <Name>Orthography</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="seg1"><Representations><Representation>a</Representation></Representations>
          <FeatureValue feature="seg6" symbolValues="idA" /></SegmentDefinition>
        <SegmentDefinition id="segT"><Representations><Representation>t</Representation></Representations>
          <FeatureValue feature="seg6" symbolValues="idT" /></SegmentDefinition>
        <SegmentDefinition id="segK"><Representations><Representation>k</Representation></Representations>
          <FeatureValue feature="seg6" symbolValues="idK" /></SegmentDefinition>
      </SegmentDefinitions>
      <BoundaryDefinitions>
        <BoundaryDefinition id="bdry1"><Representations><Representation>+</Representation></Representations></BoundaryDefinition>
      </BoundaryDefinitions>
    </CharacterDefinitionTable>
    <NaturalClasses></NaturalClasses>
    <Strata>
      <Stratum characterDefinitionTable="table1">
        <Name>main</Name>
        <LexicalEntries>
          <LexicalEntry id="le1" partOfSpeech="n">
            <Allomorphs><Allomorph id="le1-1"><PhoneticShape>kat</PhoneticShape></Allomorph></Allomorphs>
            <Gloss>kat</Gloss>
          </LexicalEntry>
        </LexicalEntries>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>
"#;

/// The same grammar with a second character table, which the cascade names as a construct it does not model.
fn refused_grammar() -> String {
    GRAMMAR.replace(
        "<NaturalClasses>",
        r#"<CharacterDefinitionTable id="table2"><Name>Other</Name><SegmentDefinitions></SegmentDefinitions></CharacterDefinitionTable><NaturalClasses>"#,
    )
}

fn run(dir: &Path, grammar: &str, words: &str, extra: &[&str]) -> Output {
    std::fs::write(dir.join("grammar.xml"), grammar).unwrap();
    std::fs::write(dir.join("words.tsv"), words).unwrap();
    Command::new(BIN)
        .arg("screen")
        .arg(dir.join("grammar.xml"))
        .arg(dir.join("words.tsv"))
        .arg("--out")
        .arg(dir.join("rows.jsonl"))
        .arg("--summary-out")
        .arg(dir.join("summary.json"))
        .args(extra)
        .output()
        .expect("run pangloss screen")
}

fn rows(dir: &Path) -> Vec<Value> {
    std::fs::read_to_string(dir.join("rows.jsonl"))
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

fn summary(dir: &Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(dir.join("summary.json")).unwrap()).unwrap()
}

#[test]
fn rows_and_summary_count_yes_no_and_the_input_line() {
    let dir = tempfile::tempdir().unwrap();
    let o = run(dir.path(), GRAMMAR, "kat\t5\n\ntak\t2\nkax\t1\nkat\n", &[]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert!(o.stderr.is_empty(), "no diagnostics on stderr");
    let rows = rows(dir.path());
    let got: Vec<(u64, &str, &str)> = rows
        .iter()
        .map(|r| {
            (
                r["index"].as_u64().unwrap(),
                r["wordform"].as_str().unwrap(),
                r["outcome"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        got,
        vec![
            (0, "kat", "yes"),
            (2, "tak", "no"),
            (3, "kax", "no"),
            (4, "kat", "yes")
        ]
    );
    let reasons: Vec<Option<&str>> = rows.iter().map(|r| r["reason"].as_str()).collect();
    assert_eq!(reasons, vec![None, None, Some("shape.invalid"), None]);
    let s = summary(dir.path());
    assert_eq!(s["schema"], "pangloss.screen");
    assert_eq!(s["schemaVersion"], 1);
    assert_eq!(
        s["counts"],
        serde_json::json!({"yes": 2, "no": 2, "undecided": 0})
    );
    assert_eq!(s["tokenCounts"]["yes"], 6);
    assert_eq!(s["tokenCounts"]["no"], 3);
    assert_eq!(s["noByReason"], serde_json::json!({"shape.invalid": 1}));
    assert_eq!(
        s["noTokensByReason"],
        serde_json::json!({"shape.invalid": 1})
    );
    assert_eq!(s["wordforms"]["distinct"], 3);
    assert_eq!(s["wordforms"]["blankLinesSkipped"], 1);
    assert_eq!(s["build"]["status"], "built");
    assert!(s["grammar"]["fingerprint"]
        .as_str()
        .unwrap()
        .starts_with("sha256:"));
    assert!(s["fstBuildId"].as_str().is_some());
    assert!(s["budgets"]["screen"]["maxBytes"].as_u64().unwrap() > 0);
}

#[test]
fn a_refused_grammar_answers_undecided_for_every_wordform_never_no() {
    let dir = tempfile::tempdir().unwrap();
    let o = run(dir.path(), &refused_grammar(), "kat\t4\ntak\t1\n", &[]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let rows = rows(dir.path());
    assert_eq!(rows.len(), 2);
    for r in &rows {
        assert_eq!(r["outcome"], "undecided");
        assert_eq!(r["reason"], "construct.several-character-tables");
    }
    let s = summary(dir.path());
    assert_eq!(s["counts"]["undecided"], 2);
    assert_eq!(s["counts"]["no"], 0);
    assert_eq!(
        s["undecidedByReason"]["construct.several-character-tables"],
        2
    );
    assert_eq!(
        s["undecidedTokensByReason"]["construct.several-character-tables"],
        5
    );
    assert_eq!(s["build"]["status"], "refused");
}

/// The invented compound grammar of `pg-parse`'s #905 tests with `attrs` on its compound rule.
fn before_compounding_grammar(attrs: &str) -> String {
    include_str!("../../pg-parse/tests/data/compound-affixed-nonhead/grammar.xml").replace(
        r#"<CompoundingRule id="cr1""#,
        &format!(r#"<CompoundingRule id="cr1" {attrs}"#),
    )
}

#[test]
fn a_rule_that_lets_its_non_head_carry_affixes_is_refused_by_name_never_answered_no() {
    // The cascade's non-heads are bare roots; answering `no` for an affixed compound HC parses would be silently wrong.
    for attrs in [
        r#"inflectBeforeCompounding="true""#,
        r#"deriveBeforeCompounding="true""#,
    ] {
        let dir = tempfile::tempdir().unwrap();
        let o = run(
            dir.path(),
            &before_compounding_grammar(attrs),
            "mkal-mtum\t2\nmtum\t1\n",
            &[],
        );
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        let rows = rows(dir.path());
        assert_eq!(rows.len(), 2, "{attrs}");
        for r in &rows {
            assert_eq!(r["outcome"], "undecided", "{attrs}");
            assert_eq!(
                r["reason"], "construct.before-compounding-compound-rule-option",
                "{attrs}"
            );
        }
        let s = summary(dir.path());
        assert_eq!(s["counts"]["no"], 0, "{attrs}");
        assert!(
            s["build"]["detail"]
                .as_str()
                .unwrap()
                .contains(attrs.split('=').next().unwrap()),
            "the refusal names the option: {s}"
        );
    }
    // The same grammar with neither option set is not refused for this construct.
    let dir = tempfile::tempdir().unwrap();
    let o = run(dir.path(), &before_compounding_grammar(""), "mtum\n", &[]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    for r in rows(dir.path()) {
        assert_ne!(
            r["reason"],
            "construct.before-compounding-compound-rule-option"
        );
    }
}

#[test]
fn morphemes_sets_is_refused_as_not_implemented_and_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let o = run(dir.path(), GRAMMAR, "kat\n", &["--morphemes", "sets"]);
    assert_eq!(o.status.code(), Some(1));
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(
        err.contains("not_implemented") && err.contains("--morphemes sets"),
        "{err}"
    );
    assert!(!dir.path().join("rows.jsonl").exists());
    let doc = summary(dir.path());
    assert_eq!(doc["schema"], "pangloss.error");
    assert_eq!(doc["code"], "not_implemented");
    assert_eq!(doc["command"], "screen");
}

#[test]
fn a_bad_count_is_a_bad_request_naming_its_line_and_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let o = run(dir.path(), GRAMMAR, "kat\t1\ntak\tmany\n", &[]);
    assert_eq!(o.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&o.stderr).contains("line 2"));
    assert!(!dir.path().join("rows.jsonl").exists());
    let doc = summary(dir.path());
    assert_eq!(doc["code"], "bad_request");
    assert!(doc["message"].as_str().unwrap().contains("line 2"));
}

#[test]
fn json_prints_the_error_document_on_stdout() {
    let dir = tempfile::tempdir().unwrap();
    let o = run(
        dir.path(),
        GRAMMAR,
        "kat\n",
        &["--morphemes", "sets", "--json"],
    );
    assert_eq!(o.status.code(), Some(1));
    let doc: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(doc["schema"], "pangloss.error");
    assert_eq!(doc["code"], "not_implemented");
}

#[test]
fn a_usage_error_before_the_output_paths_are_known_is_a_document_on_stdout_under_json() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("grammar.xml"), GRAMMAR).unwrap();
    std::fs::write(dir.path().join("words.tsv"), "kat\n").unwrap();
    let o = Command::new(BIN)
        .arg("screen")
        .arg(dir.path().join("grammar.xml"))
        .arg(dir.path().join("words.tsv"))
        .arg("--json")
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(2));
    let doc: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(doc["schema"], "pangloss.error");
    assert_eq!(doc["code"], "usage");
    assert!(doc["message"].as_str().unwrap().contains("--summary-out"));
    assert!(!dir.path().join("rows.jsonl").exists());
}

#[test]
fn guess_true_refuses_and_guess_false_screens_and_both_are_recorded() {
    let dir = tempfile::tempdir().unwrap();
    let o = run(dir.path(), GRAMMAR, "kat\ntak\n", &[]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let s = summary(dir.path());
    assert_eq!(s["guessRoots"]["effective"], false);
    assert_eq!(s["guessRoots"]["source"], "project");
    assert_eq!(s["counts"]["yes"], 1);
    assert_eq!(s["counts"]["no"], 1);

    let o = run(dir.path(), GRAMMAR, "kat\ntak\n", &["--guess"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let s = summary(dir.path());
    assert_eq!(s["guessRoots"]["effective"], true);
    assert_eq!(s["guessRoots"]["source"], "flag");
    assert_eq!(s["build"]["reason"], "construct.guess-roots");
    assert_eq!(s["counts"]["no"], 0);
    assert_eq!(s["counts"]["undecided"], 2);

    let o = run(dir.path(), GRAMMAR, "kat\ntak\n", &["--guess=false"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let s = summary(dir.path());
    assert_eq!(s["guessRoots"]["effective"], false);
    assert_eq!(s["guessRoots"]["source"], "flag");
    assert_eq!(s["counts"]["yes"], 1);
}
