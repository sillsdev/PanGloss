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

/// A row's answer to one query: `uses` is `maybe`, `queryReasons` `undecided`, anything else `no`.
fn answer(row: &Value, query: &str) -> &'static str {
    if row["uses"]
        .as_array()
        .is_some_and(|u| u.iter().any(|n| n == query))
    {
        "maybe"
    } else if row
        .get("queryReasons")
        .is_some_and(|r| r.get(query).is_some())
    {
        "undecided"
    } else {
        "no"
    }
}

fn queries(list: Value) -> String {
    json!({"schema": "pangloss.screen-queries", "schemaVersion": 1, "queries": list}).to_string()
}

pub(crate) fn run(dir: &Path, queries_text: Option<&str>) -> Output {
    run_with(dir, queries_text, &[])
}

fn run_with(dir: &Path, queries_text: Option<&str>, extra: &[&str]) -> Output {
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
    command.args(extra);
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
                answer(r, query).to_string(),
            )
        })
        .collect()
}

fn obj(kind: &str, id: &str) -> Value {
    json!({"kind": kind, "id": id})
}

fn absent_ok(kind: &str, id: &str) -> Value {
    json!({"kind": kind, "id": id, "mayBeAbsent": true})
}

fn maybes(rows: &[Value], query: &str) -> Vec<String> {
    answers(rows, query)
        .into_iter()
        .filter(|(_, a)| a == "maybe")
        .map(|(w, _)| w)
        .collect()
}

fn query_summary<'a>(summary: &'a Value, name: &str) -> &'a Value {
    summary["queries"]
        .get(name)
        .unwrap_or_else(|| panic!("no query {name} in {summary}"))
}

#[test]
fn roots_and_rules_answer_per_word_and_rows_carry_uses_and_affected() {
    let dir = tempfile::tempdir().unwrap();
    let text = queries(json!([
        {"name": "r0", "objects": [obj("root", "entry0")]},
        {"name": "r1", "objects": [obj("root", "entry1")]},
        {"name": "affix", "objects": [obj("affix", "affix")]},
        {"name": "either", "objects": [obj("root", "entry0"), obj("affix", "affix")]},
        {"name": "default", "objects": [json!({"kind": "compound-default"})]},
    ]));
    let o = run(dir.path(), Some(&text));
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let rows = rows(dir.path());
    let screen_yes: Vec<&str> = rows
        .iter()
        .filter(|r| r["outcome"] == "yes")
        .map(|r| r["wordform"].as_str().unwrap())
        .collect();
    assert!(screen_yes.contains(&"muma") && screen_yes.contains(&"mu"));
    assert!(maybes(&rows, "r0").contains(&"muma".to_string()));
    assert!(!maybes(&rows, "r0").contains(&"mu".to_string()));
    assert!(maybes(&rows, "r1").contains(&"mu".to_string()));
    assert!(maybes(&rows, "affix").contains(&"mux".to_string()));
    assert!(!maybes(&rows, "affix").contains(&"mu".to_string()));
    assert!(maybes(&rows, "either").contains(&"muma".to_string()));
    for r in &rows {
        let word = r["wordform"].as_str().unwrap();
        let uses: Vec<&str> = r["uses"]
            .as_array()
            .map(|a| a.iter().map(|v| v.as_str().unwrap()).collect())
            .unwrap_or_default();
        let expected: Vec<&str> = ["r0", "r1", "affix", "either", "default"]
            .into_iter()
            .filter(|q| answer(r, q) == "maybe")
            .collect();
        assert_eq!(
            uses, expected,
            "{word}: uses lists the maybe queries in file order"
        );
        let affected = r["affected"].as_str().unwrap();
        assert_eq!(affected == "maybe", !expected.is_empty(), "{word}");
        if r["outcome"] == "no" {
            assert_eq!(affected, "no", "a screen no is not affected");
            for q in ["r0", "r1", "affix", "either", "default"] {
                assert_eq!(answer(r, q), "no");
            }
        }
        assert!(r.get("queryReasons").is_none());
    }
    let s = summary(dir.path());
    assert_eq!(s["queriesRefused"], 0);
    assert_eq!(s["wholeCorpus"], false);
    assert!(s["queries"].get("max").is_none());
    assert_eq!(s["queries"].as_object().unwrap().len(), 5);
    let q = query_summary(&s, "either");
    assert_eq!(q["status"], "followed");
    assert_eq!(q["expands"]["roots"], 1);
    assert_eq!(q["expands"]["rules"], 1);
    let members = q["members"].as_array().unwrap();
    assert_eq!(members[0]["kind"], "root");
    assert_eq!(members[0]["id"], "entry0");
    assert_eq!(members[0]["status"], "followed");
    assert_eq!(members[0]["matched"], 1);
    assert_eq!(members[1]["matched"], 1);
    let d = query_summary(&s, "default");
    assert_eq!(d["status"], "absent");
    assert!(maybes(&rows, "default").is_empty());
}

#[test]
fn an_absent_id_is_refused_unless_flagged_and_never_run_fatal() {
    let dir = tempfile::tempdir().unwrap();
    let text = queries(json!([
        {"name": "gone", "objects": [obj("root", "nope")]},
        {"name": "added", "objects": [absent_ok("root", "nope")]},
        {"name": "mixed", "objects": [absent_ok("root", "nope"), obj("root", "entry1")]},
        {"name": "ok", "objects": [obj("root", "entry0")]},
    ]));
    let o = run(dir.path(), Some(&text));
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let rows = rows(dir.path());
    let s = summary(dir.path());
    let gone = query_summary(&s, "gone");
    assert_eq!(gone["status"], "refused");
    assert_eq!(gone["code"], "mark.unknown-id");
    assert_eq!(gone["members"][0]["status"], "refused");
    assert_eq!(gone["members"][0]["code"], "mark.unknown-id");
    for r in &rows {
        assert!(
            r["queryReasons"].get("gone").is_none(),
            "a refused query writes no per-row entry: {r}"
        );
        assert_eq!(
            answer(r, "added"),
            "no",
            "an absent object is used by no derivation"
        );
        assert!(r["queryReasons"].get("added").is_none());
    }
    let added = query_summary(&s, "added");
    assert_eq!(added["status"], "absent");
    assert_eq!(added["members"][0]["status"], "absent");
    let mixed = query_summary(&s, "mixed");
    assert_eq!(
        mixed["status"], "followed",
        "absent members drop out, the rest is followed"
    );
    assert!(maybes(&rows, "mixed").contains(&"mu".to_string()));
    assert!(maybes(&rows, "ok").contains(&"muma".to_string()));
    assert_eq!(s["queriesRefused"], 1);
    assert_eq!(s["wholeCorpus"], true);
    // an undecided query makes an unscreened row undecided, a maybe wins
    let by = |w: &str| rows.iter().find(|r| r["wordform"] == w).unwrap();
    assert_eq!(by("muma")["affected"], "maybe");
    // The refused query is unsettled for every word, so `mumx` is asked of the plain screen.
    assert_eq!(by("mumx")["outcome"], "no");
    assert_eq!(by("mumx")["affected"], "no");
}

#[test]
fn a_refused_member_refuses_the_whole_query() {
    let dir = tempfile::tempdir().unwrap();
    let text = queries(json!([
        {"name": "kind", "objects": [obj("root", "entry0"), obj("flux-capacitor", "x")]},
        {"name": "stratum", "objects": [obj("stratum", "s")]},
        {"name": "tmpl", "objects": [obj("template", "t")]},
        {"name": "kindid", "objects": [obj("root", "affix")]},
        {"name": "wrongid", "objects": [{"kind": "compound-default", "id": "g"}]},
    ]));
    let o = run(dir.path(), Some(&text));
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let s = summary(dir.path());
    let cases = [
        ("kind", "mark.unknown-kind"),
        ("stratum", "mark.unfollowable.stratum"),
        ("tmpl", "mark.unknown-id"),
        ("kindid", "mark.kind-mismatch"),
        ("wrongid", "mark.unexpected-id"),
    ];
    for (name, code) in cases {
        let q = query_summary(&s, name);
        assert_eq!(q["status"], "refused", "{name}");
        assert_eq!(q["code"], code, "{name}");
        for r in rows(dir.path()) {
            assert!(
                r.get("queryReasons").is_none_or(|q| q.get(name).is_none()),
                "{name}: a refused query writes no per-row entry: {r}"
            );
        }
    }
    let mix = query_summary(&s, "kind");
    assert_eq!(mix["members"][0]["status"], "followed");
    assert_eq!(mix["members"][1]["status"], "refused");
    assert_eq!(s["queriesRefused"], 5);
}

#[test]
fn more_than_sixty_four_queries_are_answered() {
    let dir = tempfile::tempdir().unwrap();
    let many: Vec<Value> = (0..200)
        .map(|i| json!({"name": format!("q{i}"), "objects": [obj("root", if i % 2 == 0 { "entry0" } else { "entry1" })]}))
        .collect();
    let o = run(dir.path(), Some(&queries(json!(many))));
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let rows = rows(dir.path());
    assert!(
        rows[0].get("queries").is_none(),
        "version 2 rows carry no queries map"
    );
    assert_eq!(
        summary(dir.path())["queries"].as_object().unwrap().len(),
        200
    );
    assert_eq!(answer(&rows[0], "q198"), "maybe");
    assert_eq!(answer(&rows[0], "q199"), "no");
}

#[test]
fn malformed_query_files_are_refused_by_name() {
    let cases = [
        (queries(json!([])), "no queries"),
        (queries(json!([{"name": "q"}])), "non-empty `objects`"),
        (
            queries(json!([{"name": "q", "objects": []}])),
            "non-empty `objects`",
        ),
        (
            queries(json!([{"name": "q", "objects": [obj("root", "entry0")], "extra": 1}])),
            "unknown field `extra`",
        ),
        (
            queries(
                json!([{"name": "q", "roots": ["entry0"], "objects": [obj("root", "entry0")]}]),
            ),
            "unknown field `roots`",
        ),
        (
            queries(
                json!([{"name": "q", "objects": [obj("root", "entry0")]}, {"name": "q", "objects": [obj("root", "entry0")]}]),
            ),
            "two queries are named",
        ),
        (
            queries(json!([{"name": "q", "objects": [{"kind": "root", "id": ""}]}])),
            "non-empty string",
        ),
        (
            queries(json!([{"name": "q", "objects": [{"kind": "root"}]}])),
            "needs an `id`",
        ),
        (
            queries(json!([{"name": "q", "objects": [{"kind": "root", "id": "a", "x": 1}]}])),
            "unknown field `x`",
        ),
        (
            queries(
                json!([{"name": "q", "objects": [{"kind": "root", "id": "a", "mayBeAbsent": "yes"}]}]),
            ),
            "mayBeAbsent",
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
        for key in ["queries", "queryReasons", "uses", "affected"] {
            assert!(!keys.contains(&key), "{keys:?}");
        }
    }
    let plain_summary = summary(dir.path());
    for key in ["queries", "queriesRefused", "wholeCorpus"] {
        assert!(plain_summary.get(key).is_none(), "{key}");
    }
    let with = tempfile::tempdir().unwrap();
    let text = queries(json!([{"name": "q", "objects": [obj("root", "entry0")]}]));
    run(with.path(), Some(&text));
    let strip = |mut r: Value| {
        let o = r.as_object_mut().unwrap();
        for key in ["queries", "uses", "affected", "queryReasons"] {
            o.remove(key);
        }
        r
    };
    let mut plain: Vec<Value> = rows(dir.path());
    let mut queried: Vec<Value> = rows(with.path()).into_iter().map(strip).collect();
    // A word every query answers `no` is not asked of the plain screen, so it has no verdict to compare.
    for (p, q) in plain.iter_mut().zip(&mut queried) {
        if q["reason"] == "screen.not-asked" {
            assert_eq!(q["outcome"], "undecided", "{q}");
            for row in [p, q] {
                let row = row.as_object_mut().unwrap();
                row.remove("outcome");
                row.remove("reason");
            }
        }
    }
    assert_eq!(
        plain, queried,
        "--query changes nothing else on a row, whether or not the plain screen was asked"
    );
}

/// A `.fwdata` project whose enclitic entry `ke` is also loaded as an affix-process rule: HermitCrab parses `take` through that rule.
const CLITIC_ENTRY: &str = "11111111-1111-4111-8111-111111111111";

#[test]
fn a_fwdata_root_query_on_a_clitic_entry_answers_maybe_for_the_word_its_rule_builds() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("words.tsv"), "take\n").unwrap();
    std::fs::write(
        dir.path().join("queries.json"),
        queries(json!([{"name": "clitic", "objects": [obj("root", CLITIC_ENTRY)]}])),
    )
    .unwrap();
    let grammar =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/screen-clitic-root/project.fwdata");
    let o = Command::new(BIN)
        .arg("screen")
        .arg(grammar)
        .arg(dir.path().join("words.tsv"))
        .arg("--out")
        .arg(dir.path().join("rows.jsonl"))
        .arg("--summary-out")
        .arg(dir.path().join("summary.json"))
        .arg("--query")
        .arg(dir.path().join("queries.json"))
        .output()
        .expect("run pangloss screen");
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let rows = rows(dir.path());
    assert_eq!(answer(&rows[0], "clitic"), "maybe", "{}", rows[0]);
    let q = query_summary(&summary(dir.path()), "clitic").clone();
    assert_eq!(q["status"], "followed");
    assert!(q["expands"]["rules"].as_u64().unwrap() > 0, "{q}");
}

#[test]
fn a_fwdata_root_query_on_an_entry_with_a_stem_and_an_affix_msa_marks_both_its_rules() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("words.tsv"), "take\n").unwrap();
    std::fs::write(
        dir.path().join("queries.json"),
        queries(json!([{"name": "mixed", "objects": [obj("root", CLITIC_ENTRY)]}])),
    )
    .unwrap();
    let grammar =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/screen-clitic-root/mixed.fwdata");
    let o = Command::new(BIN)
        .arg("screen")
        .arg(grammar)
        .arg(dir.path().join("words.tsv"))
        .arg("--out")
        .arg(dir.path().join("rows.jsonl"))
        .arg("--summary-out")
        .arg(dir.path().join("summary.json"))
        .arg("--query")
        .arg(dir.path().join("queries.json"))
        .output()
        .expect("run pangloss screen");
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let q = query_summary(&summary(dir.path()), "mixed").clone();
    assert_eq!(q["status"], "followed");
    assert_eq!(
        q["expands"]["rules"], 2,
        "the clitic rule and the affix-MSA rule: {q}"
    );
}

const CLASS_V: &str = "00000000-0000-0000-0000-000000000016";
const ENV_AFTER_VOWEL: &str = "00000000-0000-0000-0000-000000000017";
const ENV_BEFORE_D: &str = "00000000-0000-0000-0000-000000000030";

/// Screens `tada` (the prefix with its second environment) and `da` (the root alone) against a `screen-class-env` project.
fn screen_class_env(project: &str, list: Value) -> (Vec<Value>, Value) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("words.tsv"), "tada\nda\n").unwrap();
    std::fs::write(dir.path().join("queries.json"), queries(list)).unwrap();
    let grammar = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data/screen-class-env")
        .join(project);
    let o = Command::new(BIN)
        .arg("screen")
        .arg(grammar)
        .arg(dir.path().join("words.tsv"))
        .arg("--out")
        .arg(dir.path().join("rows.jsonl"))
        .arg("--summary-out")
        .arg(dir.path().join("summary.json"))
        .arg("--query")
        .arg(dir.path().join("queries.json"))
        .output()
        .expect("run pangloss screen");
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    (rows(dir.path()), summary(dir.path()))
}

#[test]
fn a_fwdata_environment_or_class_used_by_an_affix_allomorph_marks_the_word_that_uses_the_affix() {
    let (rows, summary) = screen_class_env(
        "env-only.fwdata",
        json!([
            {"name": "vowel-env", "objects": [obj("environment", ENV_AFTER_VOWEL)]},
            {"name": "class", "objects": [obj("natural-class", CLASS_V)]},
            {"name": "before-d", "objects": [obj("environment", ENV_BEFORE_D)]},
        ]),
    );
    // `beforeD` is `/_d` on a prefix: its right side is built into the pattern, not into an `EnvironmentDef`
    for name in ["vowel-env", "class", "before-d"] {
        let q = query_summary(&summary, name);
        assert_eq!(q["status"], "followed", "{name}: {q}");
        assert!(q["expands"]["rules"].as_u64().unwrap() > 0, "{name}: {q}");
        assert_eq!(
            answer(&rows[0], name),
            "maybe",
            "{name} on tada: {}",
            rows[0]
        );
        assert_eq!(answer(&rows[1], name), "no", "{name} on da: {}", rows[1]);
    }
}

#[test]
fn a_fwdata_class_a_phonological_rule_also_names_marks_the_rule_layer_and_an_unknown_one_is_unknown(
) {
    let (rows, summary) = screen_class_env(
        "phon.fwdata",
        json!([
            {"name": "class", "objects": [obj("natural-class", CLASS_V)]},
            {"name": "env", "objects": [obj("environment", ENV_AFTER_VOWEL)]},
            {"name": "ghost", "objects": [obj("natural-class", "99999999-9999-4999-8999-999999999999")]},
        ]),
    );
    let q = query_summary(&summary, "class");
    assert_eq!(q["status"], "followed");
    assert_eq!(q["expands"]["phonRules"], 1);
    assert_ne!(answer(&rows[0], "class"), "undecided");
    assert_eq!(answer(&rows[0], "env"), "maybe");
    assert_eq!(query_summary(&summary, "ghost")["code"], "mark.unknown-id");
}

fn profile_queries() -> String {
    queries(json!([
        {"name": "r0", "objects": [obj("root", "entry0")]},
        {"name": "affix", "objects": [obj("affix", "affix")]},
    ]))
}

#[test]
fn resource_profile_balanced_rows_equal_no_flag_byte_for_byte() {
    let text = profile_queries();
    let plain = tempfile::tempdir().unwrap();
    let o = run(plain.path(), Some(&text));
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let want = std::fs::read(plain.path().join("rows.jsonl")).unwrap();
    for profile in ["balanced", "low-memory", "throughput"] {
        let dir = tempfile::tempdir().unwrap();
        let o = run_with(dir.path(), Some(&text), &["--resource-profile", profile]);
        assert!(
            o.status.success(),
            "{profile}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        assert_eq!(
            std::fs::read(dir.path().join("rows.jsonl")).unwrap(),
            want,
            "{profile}"
        );
    }
}

#[test]
fn resource_profile_rejects_an_unknown_value_like_serve() {
    let dir = tempfile::tempdir().unwrap();
    let o = run_with(
        dir.path(),
        Some(&profile_queries()),
        &["--resource-profile", "invalid"],
    );
    assert_eq!(o.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&o.stderr);
    assert!(
        stderr.contains("low-memory|balanced|throughput"),
        "{stderr}"
    );
}
