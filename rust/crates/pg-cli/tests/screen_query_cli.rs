//! `pangloss screen --query`: JSON in, maybe/no/undecided per row and query out, refusals, and unchanged rows without the flag (docs/formats/screen.md).

use std::path::Path;
use std::process::{Command, Output};

use serde_json::{json, Value};

const BIN: &str = env!("CARGO_BIN_EXE_pangloss");

/// Roots `muma` and `mu`, a suffix `x` (morpheme `A`) and a rule that turns `x` into `m` after `a`.
const GRAMMAR: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput><Language><Name>ScreenQueryTest</Name>
<PartsOfSpeech><PartOfSpeech id="pos"><Name>N</Name></PartOfSpeech></PartsOfSpeech>
<CharacterDefinitionTable id="table"><Name>Main</Name><SegmentDefinitions><SegmentDefinition id="seg0"><Representations><Representation>m</Representation></Representations></SegmentDefinition><SegmentDefinition id="seg1"><Representations><Representation>u</Representation></Representations></SegmentDefinition><SegmentDefinition id="seg2"><Representations><Representation>a</Representation></Representations></SegmentDefinition><SegmentDefinition id="seg3"><Representations><Representation>x</Representation></Representations></SegmentDefinition></SegmentDefinitions></CharacterDefinitionTable>
<NaturalClasses><FeatureNaturalClass id="any"><Name>Any</Name></FeatureNaturalClass></NaturalClasses>
<PhonologicalRuleDefinitions>
<PhonologicalRule id="pr1" multipleApplicationOrder="simultaneous"><Name>pr1</Name>
<PhoneticInput><PhoneticSequence><Segment segment="seg3" /></PhoneticSequence></PhoneticInput>
<PhonologicalSubrules><PhonologicalSubrule><PhoneticOutput><PhoneticSequence><Segment segment="seg0" /></PhoneticSequence></PhoneticOutput><Environment><LeftEnvironment><PhoneticTemplate><PhoneticSequence><Segment segment="seg2" /></PhoneticSequence></PhoneticTemplate></LeftEnvironment></Environment></PhonologicalSubrule></PhonologicalSubrules>
</PhonologicalRule>
</PhonologicalRuleDefinitions>
<Strata><Stratum characterDefinitionTable="table" morphologicalRuleOrder="unordered" phonologicalRules="pr1"><Name>Main</Name>
<MorphologicalRuleDefinitions><MorphologicalRule id="affix" requiredPartsOfSpeech="pos" outputPartOfSpeech="pos"><Name>A</Name>
<MorphologicalSubrules><MorphologicalSubrule id="affixAllo"><MorphologicalInput><PhoneticSequence id="stem"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="any"/></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
<MorphologicalOutput><CopyFromInput index="stem"/><InsertSegments><PhoneticShape>x</PhoneticShape></InsertSegments></MorphologicalOutput></MorphologicalSubrule></MorphologicalSubrules><MorphemeId>A</MorphemeId></MorphologicalRule></MorphologicalRuleDefinitions>
<AffixTemplates><AffixTemplate requiredPartsOfSpeech="pos"><Name>template</Name><Slot optional="true" morphologicalRules="affix"><Name>slot</Name></Slot></AffixTemplate></AffixTemplates>
<LexicalEntries>
<LexicalEntry id="entry0" partOfSpeech="pos"><Allomorphs><Allomorph id="allo0"><PhoneticShape>muma</PhoneticShape></Allomorph></Allomorphs><MorphemeId>R0</MorphemeId></LexicalEntry>
<LexicalEntry id="entry1" partOfSpeech="pos"><Allomorphs><Allomorph id="allo1"><PhoneticShape>mu</PhoneticShape></Allomorph></Allomorphs><MorphemeId>R1</MorphemeId></LexicalEntry>
</LexicalEntries></Stratum></Strata></Language></HermitCrabInput>
"#;

const WORDS: &str = "muma\nmumam\nmu\nmux\nmuxx\nmumx\n";

fn queries(list: Value) -> String {
    json!({"schema": "pangloss.screen-queries", "schemaVersion": 1, "queries": list}).to_string()
}

fn run(dir: &Path, queries_text: Option<&str>) -> Output {
    std::fs::write(dir.join("grammar.xml"), GRAMMAR).unwrap();
    std::fs::write(dir.join("words.tsv"), WORDS).unwrap();
    let mut command = Command::new(BIN);
    command
        .arg("screen")
        .arg(dir.join("grammar.xml"))
        .arg(dir.join("words.tsv"))
        .arg("--out")
        .arg(dir.join("rows.jsonl"))
        .arg("--summary-out")
        .arg(dir.join("summary.json"));
    if let Some(text) = queries_text {
        std::fs::write(dir.join("queries.json"), text).unwrap();
        command.arg("--query").arg(dir.join("queries.json"));
    }
    command.output().expect("run pangloss screen")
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

fn answers(rows: &[Value], query: &str) -> Vec<(String, String)> {
    rows.iter()
        .map(|r| {
            (
                r["wordform"].as_str().unwrap().to_string(),
                r["queries"][query].as_str().unwrap().to_string(),
            )
        })
        .collect()
}

#[test]
fn roots_rules_phonological_rules_and_compound_answer_per_word() {
    let dir = tempfile::tempdir().unwrap();
    let text = queries(json!([
        {"name": "r0", "roots": ["entry0"]},
        {"name": "r1", "roots": ["entry1"]},
        {"name": "affix", "rules": ["affix"]},
        {"name": "phon", "phonRules": ["pr1"]},
        {"name": "either", "roots": ["entry0"], "rules": ["affix"]},
        {"name": "compound", "compound": true},
    ]));
    let o = run(dir.path(), Some(&text));
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let rows = rows(dir.path());
    let maybe = |query: &str| -> Vec<String> {
        answers(&rows, query)
            .into_iter()
            .filter(|(_, a)| a == "maybe")
            .map(|(w, _)| w)
            .collect()
    };
    let screen_yes: Vec<&str> = rows
        .iter()
        .filter(|r| r["outcome"] == "yes")
        .map(|r| r["wordform"].as_str().unwrap())
        .collect();
    assert!(screen_yes.contains(&"muma") && screen_yes.contains(&"mu"));
    assert!(maybe("r0").contains(&"muma".to_string()));
    assert!(!maybe("r0").contains(&"mu".to_string()));
    assert!(maybe("r1").contains(&"mu".to_string()));
    assert!(!maybe("r1").contains(&"muma".to_string()));
    assert!(maybe("affix").contains(&"mux".to_string()));
    assert!(!maybe("affix").contains(&"mu".to_string()));
    assert!(maybe("phon").contains(&"mumam".to_string()));
    assert!(!maybe("phon").contains(&"muma".to_string()));
    assert!(maybe("either").contains(&"muma".to_string()));
    assert!(maybe("compound").is_empty());
    for r in &rows {
        if r["outcome"] == "no" {
            for q in ["r0", "r1", "affix", "phon", "either", "compound"] {
                assert_eq!(r["queries"][q], "no", "a screen no is no for every query");
            }
        }
        assert!(r.get("queryReasons").is_none());
    }
    let s = summary(dir.path());
    assert_eq!(s["queries"]["max"], 64);
    assert_eq!(s["queries"]["answered"].as_array().unwrap().len(), 6);
    assert_eq!(s["queries"]["answered"][0]["name"], "r0");
}

#[test]
fn an_unknown_id_is_a_bad_request_and_writes_no_rows() {
    for (field, id) in [("roots", "nope"), ("rules", "nope"), ("phonRules", "nope")] {
        let dir = tempfile::tempdir().unwrap();
        let text = queries(json!([{"name": "q", field: [id]}]));
        let o = run(dir.path(), Some(&text));
        assert_eq!(o.status.code(), Some(1), "{field}");
        assert!(!dir.path().join("rows.jsonl").exists());
        let doc = summary(dir.path());
        assert_eq!(doc["code"], "bad_request");
        assert!(doc["message"].as_str().unwrap().contains("`nope`"), "{doc}");
    }
}

#[test]
fn malformed_query_files_are_refused_by_name() {
    let many: Vec<Value> = (0..65)
        .map(|i| json!({"name": format!("q{i}"), "compound": true}))
        .collect();
    let cases = [
        (queries(json!([])), "no queries"),
        (queries(json!([{"name": "q"}])), "names no root"),
        (
            queries(json!([{"name": "q", "compound": true, "extra": 1}])),
            "unknown field `extra`",
        ),
        (
            queries(json!([{"name": "q", "compound": true}, {"name": "q", "compound": true}])),
            "two queries are named",
        ),
        (queries(json!(many)), "at most 64"),
        (
            queries(json!([{"name": "q", "roots": [""]}])),
            "non-empty id",
        ),
        ("{\"queries\": []}".to_string(), "schema"),
        ("not json".to_string(), "not JSON"),
    ];
    for (text, expect) in cases {
        let dir = tempfile::tempdir().unwrap();
        let o = run(dir.path(), Some(&text));
        assert_eq!(o.status.code(), Some(1), "{expect}");
        let doc = summary(dir.path());
        assert_eq!(doc["code"], "bad_request");
        assert!(doc["message"].as_str().unwrap().contains(expect), "{doc}");
        assert!(!dir.path().join("rows.jsonl").exists());
    }
}

#[test]
fn without_query_the_rows_and_summary_keys_are_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let o = run(dir.path(), None);
    assert!(o.status.success());
    for r in rows(dir.path()) {
        let keys: Vec<&str> = r.as_object().unwrap().keys().map(String::as_str).collect();
        assert!(
            !keys.contains(&"queries") && !keys.contains(&"queryReasons"),
            "{keys:?}"
        );
    }
    assert!(summary(dir.path()).get("queries").is_none());
    let with = tempfile::tempdir().unwrap();
    let text = queries(json!([{"name": "q", "compound": true}]));
    run(with.path(), Some(&text));
    let strip = |mut r: Value| {
        r.as_object_mut().unwrap().remove("queries");
        r
    };
    let plain: Vec<Value> = rows(dir.path());
    let queried: Vec<Value> = rows(with.path()).into_iter().map(strip).collect();
    assert_eq!(plain, queried, "--query adds keys and changes none");
}
