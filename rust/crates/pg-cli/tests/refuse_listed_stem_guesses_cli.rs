//! End-to-end CLI tests for `--refuse-listed-stem-guesses` on `parse`, `batch`, and `serve`.

use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

use serde_json::{json, Value};

const BIN: &str = env!("CARGO_BIN_EXE_pangloss");

const XML: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>CliRefuseListedStemFixture</Name>
    <PartsOfSpeech>
      <PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech>
    </PartsOfSpeech>
    <MorphologicalPhonologicalRuleFeatures>
      <MorphologicalPhonologicalRuleFeature id="mprBack"><Name>back</Name></MorphologicalPhonologicalRuleFeature>
    </MorphologicalPhonologicalRuleFeatures>
    <CharacterDefinitionTable id="t1">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="cTUpper"><Representations><Representation>T</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cT"><Representations><Representation>t</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cA"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cL"><Representations><Representation>l</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cU"><Representations><Representation>u</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cP"><Representations><Representation>p</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cM"><Representations><Representation>m</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cI"><Representations><Representation>i</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cN"><Representations><Representation>n</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cApos"><Representations><Representation>'</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
      <BoundaryDefinitions>
        <BoundaryDefinition id="cPlus"><Representations><Representation>+</Representation></Representations></BoundaryDefinition>
      </BoundaryDefinitions>
    </CharacterDefinitionTable>
    <NaturalClasses>
      <FeatureNaturalClass id="ncAny"><Name>Any</Name></FeatureNaturalClass>
      <SegmentNaturalClass id="ncStem">
        <Name>Stem</Name>
        <Segment segment="cTUpper" />
        <Segment segment="cT" />
        <Segment segment="cA" />
        <Segment segment="cL" />
        <Segment segment="cU" />
        <Segment segment="cP" />
        <Segment segment="cM" />
      </SegmentNaturalClass>
    </NaturalClasses>
    <Strata>
      <Stratum characterDefinitionTable="t1" morphologicalRules="mrIn">
        <Name>Main</Name>
        <MorphologicalRuleDefinitions>
          <MorphologicalRule id="mrIn" requiredPartsOfSpeech="posN" outputPartOfSpeech="posN">
            <Name>in_suffix</Name>
            <MorphemeId>IN</MorphemeId>
            <MorphologicalSubrules>
              <MorphologicalSubrule id="subIn">
                <MorphologicalInput excludedMPRFeatures="mprBack">
                  <PhoneticSequence id="stem">
                    <OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence>
                  </PhoneticSequence>
                </MorphologicalInput>
                <MorphologicalOutput>
                  <CopyFromInput index="stem" />
                  <InsertSegments><PhoneticShape>+'in</PhoneticShape></InsertSegments>
                </MorphologicalOutput>
              </MorphologicalSubrule>
            </MorphologicalSubrules>
          </MorphologicalRule>
        </MorphologicalRuleDefinitions>
        <LexicalEntries>
          <LexicalEntry id="ePattern" partOfSpeech="posN">
            <Allomorphs><Allomorph id="aPattern"><PhoneticShape>[Stem]*</PhoneticShape></Allomorph></Allomorphs>
            <Gloss>pattern</Gloss>
          </LexicalEntry>
          <LexicalEntry id="eTalu" partOfSpeech="posN" ruleFeatures="mprBack">
            <Allomorphs><Allomorph id="aTalu"><PhoneticShape>talu</PhoneticShape></Allomorph></Allomorphs>
            <MorphemeId>TALU</MorphemeId>
            <Gloss>listed</Gloss>
          </LexicalEntry>
        </LexicalEntries>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>
"#;

fn expected_refusal() -> Value {
    json!([{
        "guess": "talu",
        "matched": {
            "kind": "grammar",
            "entryId": "eTalu",
            "allomorphId": "aTalu",
        },
        "stratum": 0,
        "reason": "matches_listed_stem",
    }])
}

fn write_grammar(dir: &tempfile::TempDir) -> std::path::PathBuf {
    let path = dir.path().join("grammar.xml");
    std::fs::write(&path, XML).unwrap();
    path
}

#[test]
fn refuse_listed_stem_guesses_requires_guessing_on_all_commands() {
    let dir = tempfile::tempdir().unwrap();
    let grammar = write_grammar(&dir);
    let words = dir.path().join("words.txt");
    std::fs::write(&words, "talu'in\n").unwrap();

    let cases: Vec<Vec<String>> = vec![
        vec![
            "parse".into(),
            grammar.display().to_string(),
            "talu'in".into(),
            "--guess=false".into(),
            "--refuse-listed-stem-guesses".into(),
        ],
        vec![
            "parse".into(),
            grammar.display().to_string(),
            "talu'in".into(),
            "--refuse-listed-stem-guesses".into(),
        ],
        vec![
            "batch".into(),
            grammar.display().to_string(),
            words.display().to_string(),
            "--guess=false".into(),
            "--refuse-listed-stem-guesses".into(),
        ],
        vec![
            "batch".into(),
            grammar.display().to_string(),
            words.display().to_string(),
            "--refuse-listed-stem-guesses".into(),
        ],
        vec![
            "serve".into(),
            "--project".into(),
            grammar.display().to_string(),
            "--guess=false".into(),
            "--refuse-listed-stem-guesses".into(),
        ],
        vec![
            "serve".into(),
            "--project".into(),
            grammar.display().to_string(),
            "--refuse-listed-stem-guesses".into(),
        ],
    ];
    for args in cases {
        let output = Command::new(BIN).args(&args).output().unwrap();
        assert_eq!(
            output.status.code(),
            Some(2),
            "expected exit 2 for {args:?}, got {:?}; stderr={}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("requires guessing"),
            "missing message for {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn parse_trace_details_emits_and_omits_refused_guesses() {
    let dir = tempfile::tempdir().unwrap();
    let grammar = write_grammar(&dir);

    let off = Command::new(BIN)
        .args(["parse"])
        .arg(&grammar)
        .args(["talu'in", "--trace", "--json", "--trace-details", "--guess"])
        .output()
        .unwrap();
    assert!(
        off.status.success(),
        "{}",
        String::from_utf8_lossy(&off.stderr)
    );
    let off_doc: Value = serde_json::from_slice(&off.stdout).unwrap();
    assert_eq!(off_doc["result"]["guessed"], true);
    assert!(off_doc["result"].get("refusedListedStemGuesses").is_none());

    let on = Command::new(BIN)
        .args(["parse"])
        .arg(&grammar)
        .args([
            "talu'in",
            "--trace",
            "--json",
            "--trace-details",
            "--guess",
            "--refuse-listed-stem-guesses",
        ])
        .output()
        .unwrap();
    assert!(
        on.status.success(),
        "{}",
        String::from_utf8_lossy(&on.stderr)
    );
    let on_doc: Value = serde_json::from_slice(&on.stdout).unwrap();
    assert_eq!(on_doc["result"]["guessed"], false);
    assert_eq!(
        on_doc["result"]["refusedListedStemGuesses"],
        expected_refusal()
    );

    let upper = Command::new(BIN)
        .args(["parse"])
        .arg(&grammar)
        .args([
            "Talu'in",
            "--trace",
            "--json",
            "--trace-details",
            "--guess",
            "--refuse-listed-stem-guesses",
        ])
        .output()
        .unwrap();
    assert!(
        upper.status.success(),
        "{}",
        String::from_utf8_lossy(&upper.stderr)
    );
    let upper_doc: Value = serde_json::from_slice(&upper.stdout).unwrap();
    assert_eq!(upper_doc["result"]["guessed"], true);
    assert!(upper_doc["result"]
        .get("refusedListedStemGuesses")
        .is_none());
}

#[test]
fn batch_analyses_emits_and_omits_refused_guesses_in_both_thread_modes() {
    let dir = tempfile::tempdir().unwrap();
    let grammar = write_grammar(&dir);
    let words = dir.path().join("words.txt");
    std::fs::write(&words, "talu'in\nTalu'in\npumu'in\n").unwrap();

    for threads in ["1", "2"] {
        let off_tsv = dir.path().join(format!("off-{threads}.tsv"));
        let off_ndjson = dir.path().join(format!("off-{threads}.ndjson"));
        let off = Command::new(BIN)
            .arg("batch")
            .arg(&grammar)
            .arg(&words)
            .args(["--threads", threads, "--guess", "--out"])
            .arg(&off_tsv)
            .arg("--analyses")
            .arg(&off_ndjson)
            .output()
            .unwrap();
        assert!(
            off.status.success(),
            "{}",
            String::from_utf8_lossy(&off.stderr)
        );
        let off_rows: Vec<Value> = std::fs::read_to_string(&off_ndjson)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(off_rows.len(), 3);
        for row in &off_rows {
            assert!(row.get("refusedListedStemGuesses").is_none());
        }

        let on_tsv = dir.path().join(format!("on-{threads}.tsv"));
        let on_ndjson = dir.path().join(format!("on-{threads}.ndjson"));
        let on = Command::new(BIN)
            .arg("batch")
            .arg(&grammar)
            .arg(&words)
            .args([
                "--threads",
                threads,
                "--guess",
                "--refuse-listed-stem-guesses",
                "--out",
            ])
            .arg(&on_tsv)
            .arg("--analyses")
            .arg(&on_ndjson)
            .output()
            .unwrap();
        assert!(
            on.status.success(),
            "{}",
            String::from_utf8_lossy(&on.stderr)
        );
        let on_rows: Vec<Value> = std::fs::read_to_string(&on_ndjson)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(on_rows.len(), 3);
        assert_eq!(on_rows[0]["word"], "talu'in");
        assert_eq!(on_rows[0]["refusedListedStemGuesses"], expected_refusal());
        assert_eq!(on_rows[1]["word"], "Talu'in");
        assert!(on_rows[1].get("refusedListedStemGuesses").is_none());
        assert_eq!(on_rows[2]["word"], "pumu'in");
        assert!(on_rows[2].get("refusedListedStemGuesses").is_none());
    }
}

#[test]
fn serve_emits_and_omits_refused_guesses_and_describe_documents_case_rule() {
    let describe = Command::new(BIN).arg("--describe").output().unwrap();
    assert!(describe.status.success());
    let doc: Value = serde_json::from_slice(&describe.stdout).unwrap();
    for cmd in ["parse", "batch", "serve"] {
        let flag = doc["commands"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == cmd)
            .unwrap()["flags"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["name"] == "--refuse-listed-stem-guesses")
            .unwrap_or_else(|| panic!("missing flag on {cmd}"));
        let summary = flag["summary"].as_str().unwrap();
        assert!(summary.contains("NFD"), "{summary}");
        assert!(summary.contains("Güneş"), "{summary}");
        assert!(summary.contains("güneş"), "{summary}");
    }

    let dir = tempfile::tempdir().unwrap();
    let grammar = write_grammar(&dir);
    let mut child = Command::new(BIN)
        .args(["serve", "--project"])
        .arg(&grammar)
        .args(["--guess", "--refuse-listed-stem-guesses"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut reader = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    let ready: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(ready["type"], "ready");

    for req in [
        json!({"id": "1", "op": "parse", "word": "talu'in"}),
        json!({"id": "2", "op": "parse", "word": "Talu'in"}),
        json!({"id": "3", "op": "shutdown"}),
    ] {
        writeln!(stdin, "{req}").unwrap();
    }
    stdin.flush().unwrap();

    line.clear();
    reader.read_line(&mut line).unwrap();
    let r1: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(r1["guessed"], false);
    assert_eq!(r1["refusedListedStemGuesses"], expected_refusal());

    line.clear();
    reader.read_line(&mut line).unwrap();
    let r2: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(r2["guessed"], true);
    assert!(r2.get("refusedListedStemGuesses").is_none());

    assert!(child.wait().unwrap().success());
}

#[test]
fn batch_refuses_retire_and_screen_first_with_refuse_listed_stem_guesses() {
    let dir = tempfile::tempdir().unwrap();
    let grammar = write_grammar(&dir);
    let words = dir.path().join("words.txt");
    std::fs::write(&words, "talu'in\n").unwrap();
    let retire_out = dir.path().join("retire.json");

    let retire = Command::new(BIN)
        .arg("batch")
        .arg(&grammar)
        .arg(&words)
        .args([
            "--guess",
            "--refuse-listed-stem-guesses",
            "--retire",
            "eTalu",
            "--retire-out",
        ])
        .arg(&retire_out)
        .output()
        .unwrap();
    assert_eq!(retire.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&retire.stderr).contains("--retire"));

    let screen_first = Command::new(BIN)
        .arg("batch")
        .arg(&grammar)
        .arg(&words)
        .args(["--screen-first", "skip", "--refuse-listed-stem-guesses"])
        .output()
        .unwrap();
    assert_eq!(screen_first.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&screen_first.stderr).contains("--screen-first"));
}

#[test]
fn parse_trace_rejections_honors_refuse_listed_stem_guesses() {
    let dir = tempfile::tempdir().unwrap();
    let grammar = write_grammar(&dir);
    let trace_off = dir.path().join("off.jsonl");
    let trace_on = dir.path().join("on.jsonl");

    let off = Command::new(BIN)
        .arg("parse")
        .arg(&grammar)
        .args(["talu'in", "--guess", "--trace-rejections"])
        .arg(&trace_off)
        .output()
        .unwrap();
    assert!(
        off.status.success(),
        "{}",
        String::from_utf8_lossy(&off.stderr)
    );
    let off_stdout = String::from_utf8_lossy(&off.stdout);
    assert!(off_stdout.contains("guessed:\ttrue"), "{off_stdout}");

    let on = Command::new(BIN)
        .arg("parse")
        .arg(&grammar)
        .args([
            "talu'in",
            "--guess",
            "--refuse-listed-stem-guesses",
            "--trace-rejections",
        ])
        .arg(&trace_on)
        .output()
        .unwrap();
    assert!(
        on.status.success(),
        "{}",
        String::from_utf8_lossy(&on.stderr)
    );
    let on_stdout = String::from_utf8_lossy(&on.stdout);
    assert!(on_stdout.contains("guessed:\tfalse"), "{on_stdout}");
}

#[test]
fn batch_stats_separates_cache_options_hash_for_refuse_listed_stem_guesses() {
    let dir = tempfile::tempdir().unwrap();
    let grammar = write_grammar(&dir);
    let words = dir.path().join("words.txt");
    std::fs::write(&words, "talu'in\n").unwrap();
    let cache = dir.path().join("stats.sqlite3");
    let off_tsv = dir.path().join("off.tsv");
    let on_tsv = dir.path().join("on.tsv");

    let off = Command::new(BIN)
        .arg("batch")
        .arg(&grammar)
        .arg(&words)
        .args(["--threads", "1", "--guess", "--stats", "--cache"])
        .arg(&cache)
        .arg("--out")
        .arg(&off_tsv)
        .output()
        .unwrap();
    assert!(
        off.status.success(),
        "{}",
        String::from_utf8_lossy(&off.stderr)
    );
    let off_tsv_text = std::fs::read_to_string(&off_tsv).unwrap();
    assert!(off_tsv_text.contains("\ttrue"), "{off_tsv_text}");

    let on = Command::new(BIN)
        .arg("batch")
        .arg(&grammar)
        .arg(&words)
        .args([
            "--threads",
            "1",
            "--guess",
            "--refuse-listed-stem-guesses",
            "--stats",
            "--cache",
        ])
        .arg(&cache)
        .arg("--out")
        .arg(&on_tsv)
        .output()
        .unwrap();
    assert!(
        on.status.success(),
        "{}",
        String::from_utf8_lossy(&on.stderr)
    );
    let on_tsv_text = std::fs::read_to_string(&on_tsv).unwrap();
    assert!(on_tsv_text.contains("\tfalse"), "{on_tsv_text}");

    let conn = rusqlite::Connection::open(&cache).unwrap();
    let mut stmt = conn
        .prepare("SELECT options_hash, options_json FROM run ORDER BY run_id")
        .unwrap();
    let runs: Vec<(String, String)> = stmt
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(runs.len(), 2, "{runs:?}");
    assert_ne!(runs[0].0, runs[1].0, "options_hash must differ: {runs:?}");
    assert!(!runs[0].1.contains("refuse_listed_stem_guesses"));
    assert!(runs[1].1.contains("\"refuse_listed_stem_guesses\":true"));
}

#[test]
fn multi_grammar_serve_refuses_mixed_guess_roots_without_explicit_guess() {
    let dir = tempfile::tempdir().unwrap();
    let xml = write_grammar(&dir);
    let fwdata = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../pg-fwdata/tests/data/fixture.fwdata");

    let refused = Command::new(BIN)
        .args([
            "serve",
            "--grammar",
            &format!("aaa={}", fwdata.display()),
            "--grammar",
            &format!("bbb={}", xml.display()),
            "--refuse-listed-stem-guesses",
        ])
        .output()
        .unwrap();
    assert_eq!(
        refused.status.code(),
        Some(2),
        "stderr={}",
        String::from_utf8_lossy(&refused.stderr)
    );
    assert!(String::from_utf8_lossy(&refused.stderr).contains("requires guessing"));

    let mut allowed = Command::new(BIN)
        .args([
            "serve",
            "--grammar",
            &format!("aaa={}", fwdata.display()),
            "--grammar",
            &format!("bbb={}", xml.display()),
            "--guess",
            "--refuse-listed-stem-guesses",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = allowed.stdin.take().unwrap();
    let mut reader = BufReader::new(allowed.stdout.take().unwrap());
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    let ready: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(ready["type"], "ready");
    writeln!(stdin, "{}", json!({"id": "1", "op": "shutdown"})).unwrap();
    stdin.flush().unwrap();
    assert!(allowed.wait().unwrap().success());
}
