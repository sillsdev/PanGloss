//! An unsupported rule shape reaches every grammar surface as a warning and changes no exit code.

use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Command, Output, Stdio};

use serde_json::Value;

const BIN: &str = env!("CARGO_BIN_EXE_pangloss");
const CODE: &str = "grammar.rule.unsupported-multi-segment-insertion";

const GRAMMAR: &str = r#"<HermitCrabInput><Language><Name>x</Name>
<PartsOfSpeech><PartOfSpeech id="p"><Name>N</Name></PartOfSpeech></PartsOfSpeech>
<CharacterDefinitionTable id="t"><Name>T</Name><SegmentDefinitions>
<SegmentDefinition id="a"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="d"><Representations><Representation>d</Representation></Representations></SegmentDefinition>
</SegmentDefinitions></CharacterDefinitionTable>
<PhonologicalRuleDefinitions><PhonologicalRule id="r"><Name>Double d</Name><PhoneticInput/><PhonologicalSubrules><PhonologicalSubrule>
<PhoneticOutput><PhoneticSequence><Segment segment="d"/><Segment segment="d"/></PhoneticSequence></PhoneticOutput>
<Environment><LeftEnvironment><PhoneticTemplate><PhoneticSequence><Segment segment="a"/></PhoneticSequence></PhoneticTemplate></LeftEnvironment></Environment>
</PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule></PhonologicalRuleDefinitions>
<Strata><Stratum id="s" characterDefinitionTable="t" phonologicalRules="r"><Name>S</Name>
<LexicalEntries><LexicalEntry id="e" partOfSpeech="p"><Allomorphs><Allomorph id="m"><PhoneticShape>a</PhoneticShape></Allomorph></Allomorphs></LexicalEntry></LexicalEntries>
</Stratum></Strata>
</Language></HermitCrabInput>"#;

fn run(args: &[&str], grammar: &Path, rest: &[&std::ffi::OsStr]) -> Output {
    Command::new(BIN)
        .args(args)
        .arg(grammar)
        .args(rest)
        .output()
        .unwrap()
}

fn ready_codes(grammar: &Path) -> Vec<String> {
    let mut child = Command::new(BIN)
        .args(["serve", "--project"])
        .arg(grammar)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    drop(child.stdin.take());
    child.wait_with_output().unwrap();
    let ready: Value = serde_json::from_str(&line).unwrap_or_else(|e| panic!("{e}: {line:?}"));
    ready["diagnostics"]
        .as_array()
        .expect("diagnostics")
        .iter()
        .map(|d| d["code"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn health_parse_serve_and_pack_report_it_without_failing() {
    let dir = tempfile::tempdir().unwrap();
    let grammar = dir.path().join("grammar.xml");
    std::fs::write(&grammar, GRAMMAR).unwrap();

    let health = run(&["grammar-health"], &grammar, &[]);
    assert!(health.status.success(), "{health:?}");
    let report: Value = serde_json::from_slice(&health.stdout).unwrap();
    let found: Vec<&Value> = report["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|d| d["code"] == CODE)
        .collect();
    assert_eq!(found.len(), 1, "{report}");
    assert_eq!(found[0]["level"], "warning");

    let parse = run(&["parse"], &grammar, &["a".as_ref()]);
    assert!(parse.status.success(), "{parse:?}");

    assert!(ready_codes(&grammar).contains(&CODE.to_string()));

    let pack = dir.path().join("grammar.pgpack");
    let packed = run(&["pack"], &grammar, &["--out".as_ref(), pack.as_os_str()]);
    assert!(packed.status.success(), "{packed:?}");
    assert!(ready_codes(&pack).contains(&CODE.to_string()), "pack");
}
