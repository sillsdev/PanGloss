//! `batch --analyses --analysis-facts`: part of speech and features after derivation, and root classes, with `inventory.rootClasses` listing those no added stem can use.

use std::process::Command;

use serde_json::{json, Value};

const BIN: &str = env!("CARGO_BIN_EXE_pangloss");
const SNAPSHOT: &str =
    include_str!("../../../../docs/divergences/evidence/278-generate-batch/snapshot.json");
const NOUN: &str = "00000000-0000-0000-0000-00000000000b";
const VERB: &str = "00000000-0000-0000-0000-00000000000c";
const NUMBER: &str = "00000000-0000-0000-0000-000000000007";
const PLURAL: &str = "00000000-0000-0000-0000-000000000009";
const DERIV_MSA: &str = "00000000-0000-0000-0000-000000000072";
const AGREEMENT: &str = "00000000-0000-0000-0000-0000000000b0";

/// Invented guid `n` of the entries this file adds to the kat snapshot.
fn g(n: u32) -> String {
    format!("00000000-0000-0000-0000-{n:012x}")
}

/// A stem entry: entry `n`, allomorph `n+1`, MSA `n+2`, sense `n+3`.
fn stem(n: u32, form: &str, morph_type: &str, pos: Option<&str>, features: Value) -> Value {
    let mut msa = json!({"kind": "stem", "guid": g(n + 2), "features": features});
    if let Some(pos) = pos {
        msa["part_of_speech"] = json!(pos);
    }
    json!({
        "guid": g(n),
        "citationForm": [{"ws": "fx", "form": form}],
        "lexemeMorphType": morph_type,
        "allomorphs": [{
            "guid": g(n + 1),
            "morphType": morph_type,
            "isAbstract": false,
            "forms": [{"ws": "fx", "form": form}],
        }],
        "msas": [msa],
        "senses": [{"guid": g(n + 3), "gloss": [{"ws": "en", "form": form}], "msa": g(n + 2)}],
    })
}

fn closed(value: &str) -> Value {
    json!({"values": [{"feature": NUMBER, "value": {"kind": "closed", "value": value}}]})
}

/// A variant of entry `main`: no MSA or sense of its own, with the variant types `types`.
fn variant(n: u32, form: &str, main: u32, types: &[u32]) -> Value {
    json!({
        "guid": g(n),
        "citationForm": [{"ws": "fx", "form": form}],
        "lexemeMorphType": "stem",
        "allomorphs": [{
            "guid": g(n + 1),
            "morphType": "stem",
            "isAbstract": false,
            "forms": [{"ws": "fx", "form": form}],
        }],
        "msas": [],
        "senses": [],
        "entryRefs": [{
            "kind": "variant",
            "guid": g(n + 2),
            "ref_type": "variant",
            "component_lexemes": [g(main)],
            "variant_entry_types": types.iter().map(|&t| g(t)).collect::<Vec<_>>(),
        }],
    })
}

/// The kat snapshot without its voicing rule, its `k` derivational suffix turned into a verb-to-noun suffix, noun compounding, and one root of each kind no added stem can be stored beside: a bound verb `tana`, a co-occurrence-bound noun `san`, a noun `nat` with a nested feature, a root `dan` without a part of speech, a second noun `kat`, a lexical pattern for the guesser, and two variants of `nat`: `tat` with an inflection type and `sat` without one.
fn snapshot() -> String {
    let mut doc: Value = serde_json::from_str(SNAPSHOT).unwrap();
    doc["phonology"]["rules"] = json!([]);
    let phonemes: Vec<Value> = doc["phonology"]["phonemes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["guid"].clone())
        .collect();
    doc["phonology"]["naturalClasses"]
        .as_array_mut()
        .unwrap()
        .push(json!({"kind": "segments", "guid": g(0xb1), "name": "Seg", "phonemes": phonemes}));
    doc["featureSystems"]["morphosyntactic"]["complexFeatures"] =
        json!([{"guid": AGREEMENT, "name": "Agreement", "abbreviation": "agr"}]);
    let nested = json!({"values": [{"feature": AGREEMENT, "value": {"kind": "complex", "value": closed(PLURAL)}}]});
    let none = json!({"values": []});
    let entries = doc["lexicon"]["entries"].as_array_mut().unwrap();
    for entry in entries.iter_mut() {
        for msa in entry["msas"].as_array_mut().unwrap() {
            if msa["guid"] == DERIV_MSA {
                msa["to_part_of_speech"] = json!(NOUN);
            }
        }
    }
    entries.push(stem(0x100, "tana", "boundStem", Some(VERB), closed(PLURAL)));
    entries.push(stem(
        0x110,
        "san",
        "stem",
        Some(NOUN),
        closed(g(8).as_str()),
    ));
    entries.push(stem(0x120, "nat", "stem", Some(NOUN), nested));
    entries.push(stem(0x130, "dan", "stem", None, none.clone()));
    entries.push(stem(0x140, "kat", "stem", Some(NOUN), none.clone()));
    entries.push(stem(0x150, "[Seg]*", "stem", Some(NOUN), none));
    entries.push(variant(0x160, "tat", 0x120, &[0xb4]));
    entries.push(variant(0x170, "sat", 0x120, &[]));
    doc["morphology"]["lexEntryInflTypes"] = json!([{
        "guid": g(0xb4),
        "name": "plural form",
        "abbreviation": "pl",
        "glossPrepend": "",
        "glossAppend": "",
        "inflectionFeatures": closed(PLURAL),
    }]);
    doc["morphology"]["adhocProhibitions"] = json!([{
        "kind": "morpheme",
        "guid": g(0xb2),
        "disabled": false,
        "primary": g(0x112),
        "others": [DERIV_MSA],
        "adjacency": "anywhere",
    }]);
    doc["morphology"]["compoundRules"] = json!([{
        "kind": "endocentric",
        "guid": g(0xb3),
        "name": "noun-noun",
        "disabled": false,
        "head_last": true,
        "left": {"partOfSpeech": NOUN},
        "right": {"partOfSpeech": NOUN},
        "overriding": {},
    }]);
    doc.to_string()
}

struct Run {
    dir: tempfile::TempDir,
    project: std::path::PathBuf,
}

impl Run {
    fn new() -> Run {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("kat.json");
        std::fs::write(&project, snapshot()).unwrap();
        Run { dir, project }
    }

    fn batch(&self, words: &str, extra: &[&str]) -> Result<Vec<Value>, String> {
        Ok(self
            .batch_lines(words, extra)?
            .iter()
            .map(|line| {
                let mut row: Value = serde_json::from_str(line).unwrap();
                row.as_object_mut().unwrap().remove("elapsedMs");
                row
            })
            .collect())
    }

    /// The sidecar's lines as written.
    fn batch_lines(&self, words: &str, extra: &[&str]) -> Result<Vec<String>, String> {
        let input = self.dir.path().join("words.txt");
        let tsv = self.dir.path().join("out.tsv");
        let analyses = self.dir.path().join("analyses.jsonl");
        std::fs::write(&input, words).unwrap();
        let _ = std::fs::remove_file(&analyses);
        let output = Command::new(BIN)
            .arg("batch")
            .arg(&self.project)
            .arg(&input)
            .arg("--out")
            .arg(&tsv)
            .arg("--analyses")
            .arg(&analyses)
            .args(extra)
            .output()
            .unwrap();
        if !output.status.success() {
            return Err(String::from_utf8_lossy(&output.stderr).into_owned());
        }
        Ok(std::fs::read_to_string(&analyses)
            .unwrap()
            .lines()
            .map(str::to_string)
            .collect())
    }
}

/// A sidecar line with each `facts` member and the clock's `elapsedMs` cut out of its text.
fn without_facts(line: &str) -> String {
    let mut line = line.to_string();
    while let Some(start) = line.find(",\"facts\":") {
        let value = start + ",\"facts\":".len();
        let mut rest = serde_json::Deserializer::from_str(&line[value..]).into_iter::<Value>();
        rest.next().unwrap().unwrap();
        let end = value + rest.byte_offset();
        line.replace_range(start..end, "");
    }
    let clock = line.find("\"elapsedMs\":").unwrap();
    let end = clock + line[clock..].find(',').unwrap();
    line.replace_range(clock..=end, "");
    line
}

#[test]
fn the_flag_leaves_the_rest_of_each_line_byte_for_byte() {
    let run = Run::new();
    for extra in [
        &["--morph-spans", "--rules-fired"][..],
        &["--query-fields"][..],
    ] {
        let plain = run.batch_lines("rannak\nkat\n", extra).unwrap();
        let mut flagged = extra.to_vec();
        flagged.push("--analysis-facts");
        let with = run.batch_lines("rannak\nkat\n", &flagged).unwrap();
        for (plain, with) in plain.iter().zip(&with) {
            assert!(with.contains(",\"facts\":"), "{with}");
            assert_eq!(without_facts(with), without_facts(plain));
        }
    }
}

fn pair(feature: &str, label: &str, value: &str, value_label: &str) -> Value {
    json!({"feature": feature, "featureLabel": label, "value": value, "valueLabel": value_label})
}

#[test]
fn a_derivational_suffix_changes_the_word_pos_and_the_root_keeps_its_class() {
    let run = Run::new();
    let rows = run
        .batch("rannak\nrannas\n", &["--analysis-facts"])
        .unwrap();
    let derived = &rows[0]["analyses"][0];
    let facts = &derived["facts"];
    assert_eq!(facts["pos"], json!({"id": NOUN, "label": "n"}), "{derived}");
    let morphs = facts["morphs"].as_array().unwrap();
    assert_eq!(morphs.len(), derived["morphs"].as_array().unwrap().len());
    assert_eq!(morphs[0]["role"], "root");
    let class = morphs[0]["class"].as_str().expect("verb root has a class");
    assert!(class.starts_with("sig_"), "{class}");
    assert_eq!(morphs[0].get("classAbsent"), None);
    assert_eq!(morphs[1]["role"], "affix");
    assert!(morphs[1].get("class").is_none());

    assert_eq!(facts["features"], json!([]));

    // The same root with the inflectional suffix: the POS stays the root's, the feature is a flat pair (no head container, no POS pair), and the class is the same.
    let inflected = &rows[1]["analyses"][0]["facts"];
    assert_eq!(inflected["pos"], json!({"id": VERB, "label": "v"}));
    assert_eq!(
        inflected["features"],
        json!([pair(NUMBER, "num", PLURAL, "pl")])
    );
    assert_eq!(inflected["morphs"][0]["class"], morphs[0]["class"]);
}

/// The root morphs of every reading of `row`, as (class, classAbsent).
fn roots(row: &Value) -> Vec<(Option<String>, Option<String>)> {
    let text = |v: &Value| v.as_str().map(str::to_string);
    row["analyses"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|a| a["facts"]["morphs"].as_array().unwrap().clone())
        .filter(|m| m["role"] == "root")
        .map(|m| (text(&m["class"]), text(&m["classAbsent"])))
        .collect()
}

#[test]
fn roots_no_added_stem_can_sit_beside_still_get_a_class_listed_in_root_classes() {
    let run = Run::new();
    let rows = run
        .batch("tanas\nsan\nnat\n", &["--analysis-facts"])
        .unwrap();
    let inventory = inventory(&run.project, true);
    let stored = ids(&inventory["stemClasses"]);
    let root_only = ids(&inventory["rootClasses"]);
    for row in &rows {
        let found = roots(row);
        assert!(!found.is_empty(), "{row}");
        for (class, absent) in found {
            let class = class.unwrap_or_else(|| panic!("{row}"));
            assert_eq!(absent, None, "{row}");
            assert!(
                stored.contains(&class) || root_only.contains(&class),
                "{class} listed nowhere"
            );
        }
    }
    // The bound and the co-occurrence-bound root each have a class no added stem can use.
    for row in &rows[..2] {
        let class = roots(row)[0].0.clone().unwrap();
        assert!(root_only.contains(&class), "{row}");
        assert!(!stored.contains(&class), "{row}");
    }
}

#[test]
fn root_classes_are_opt_in_and_leave_stem_classes_alone() {
    let run = Run::new();
    let without = inventory(&run.project, false);
    let with = inventory(&run.project, true);
    assert!(without.get("rootClasses").is_none());
    assert_eq!(with["stemClasses"], without["stemClasses"]);
    let stored = ids(&with["stemClasses"]);
    let listed = with["rootClasses"].as_array().unwrap();
    assert!(!listed.is_empty());
    for class in listed {
        assert!(!stored.contains(&class["id"].as_str().unwrap().to_string()));
        assert!(class["entryCount"].as_u64().unwrap() >= 1, "{class}");
        assert!(class["info"]["name"].is_string(), "{class}");
    }
    let samples: Vec<&str> = listed
        .iter()
        .flat_map(|c| c["info"]["sampleRoots"].as_array().unwrap())
        .map(|s| s.as_str().unwrap())
        .collect();
    assert!(samples.contains(&"tana"), "{samples:?}");
    assert!(!samples.iter().any(|s| s.contains('[')), "{samples:?}");
}

#[test]
fn a_root_without_a_part_of_speech_says_so() {
    let run = Run::new();
    let rows = run.batch("dan\n", &["--analysis-facts"]).unwrap();
    assert_eq!(
        roots(&rows[0]),
        [(None, Some("noPartOfSpeech".to_string()))],
        "{rows:?}"
    );
}

#[test]
fn a_guessed_root_says_so() {
    let run = Run::new();
    let rows = run
        .batch("dat\n", &["--analysis-facts", "--guess"])
        .unwrap();
    let guessed = roots(&rows[0]);
    assert!(!guessed.is_empty(), "{rows:?}");
    assert!(
        guessed
            .iter()
            .all(|root| *root == (None, Some("guessed".to_string()))),
        "{rows:?}"
    );
}

#[test]
fn a_nested_feature_is_a_path_of_ids() {
    let run = Run::new();
    let rows = run.batch("nat\n", &["--analysis-facts"]).unwrap();
    assert_eq!(
        rows[0]["analyses"][0]["facts"]["features"],
        json!([pair(
            &format!("{AGREEMENT}/{NUMBER}"),
            "agr/num",
            PLURAL,
            "pl"
        )]),
        "{rows:?}"
    );
}

#[test]
fn every_reading_has_its_own_facts_and_a_compound_has_two_root_classes() {
    let run = Run::new();
    let rows = run.batch("kat\nkatnat\n", &["--analysis-facts"]).unwrap();
    let homographs = roots(&rows[0]);
    assert_eq!(rows[0]["analyses"].as_array().unwrap().len(), 2, "{rows:?}");
    assert_eq!(homographs.len(), 2);
    assert_ne!(homographs[0].0, homographs[1].0, "{rows:?}");
    let compound = &rows[1]["analyses"][0]["facts"];
    let morphs = compound["morphs"].as_array().unwrap();
    assert_eq!(morphs.len(), 2, "{rows:?}");
    for morph in morphs {
        assert_eq!(morph["role"], "root", "{rows:?}");
        assert!(morph["class"].is_string(), "{rows:?}");
    }
    assert_eq!(compound["pos"]["id"], NOUN);
}

#[test]
fn a_variant_with_an_inflection_type_has_its_own_class() {
    let run = Run::new();
    let rows = run.batch("nat\nsat\ntat\n", &["--analysis-facts"]).unwrap();
    let class = |row: &Value| roots(row)[0].0.clone().expect("a class");
    let (main, plain, inflected) = (class(&rows[0]), class(&rows[1]), class(&rows[2]));
    assert_eq!(plain, main, "{rows:?}");
    assert_ne!(inflected, main, "{rows:?}");
    let inventory = inventory(&run.project, true);
    let mut listed = ids(&inventory["stemClasses"]);
    listed.extend(ids(&inventory["rootClasses"]));
    assert!(listed.contains(&inflected), "{inventory}");
}

#[test]
fn one_thread_and_several_write_the_same_facts() {
    let run = Run::new();
    let words = "rannak\nkat\nrannas\nnat\nkatnat\ndan\n";
    let one = run
        .batch(words, &["--analysis-facts", "--threads", "1"])
        .unwrap();
    let several = run
        .batch(words, &["--analysis-facts", "--threads", "4"])
        .unwrap();
    assert_eq!(one.len(), 6);
    for row in &one {
        for analysis in row["analyses"].as_array().unwrap() {
            assert!(analysis["facts"].is_object(), "{row}");
        }
    }
    assert_eq!(one, several);
}

#[test]
fn facts_combine_with_morph_spans_and_rules_fired() {
    let run = Run::new();
    let words = "rannak\n";
    let plain = run
        .batch(words, &["--morph-spans", "--rules-fired"])
        .unwrap();
    let mut with = run
        .batch(
            words,
            &["--morph-spans", "--rules-fired", "--analysis-facts"],
        )
        .unwrap();
    for analysis in with[0]["analyses"].as_array_mut().unwrap() {
        let analysis = analysis.as_object_mut().unwrap();
        assert!(analysis.contains_key("morphSpans") && analysis.contains_key("rulesFired"));
        assert!(analysis.remove("facts").is_some());
    }
    assert_eq!(with, plain);
}

#[test]
fn a_class_id_is_the_one_inventory_lists() {
    let run = Run::new();
    let rows = run
        .batch("rannak\nrannas\n", &["--analysis-facts"])
        .unwrap();
    let listed = ids(&inventory(&run.project, false)["stemClasses"]);
    for row in &rows {
        let class = roots(row)[0].0.clone().unwrap();
        assert!(listed.contains(&class), "{class} not in {listed:?}");
    }
}

fn ids(classes: &Value) -> Vec<String> {
    classes
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["id"].as_str().unwrap().to_string())
        .collect()
}

/// The `inventory` answer of a served session.
fn inventory(project: &std::path::Path, root_classes: bool) -> Value {
    use std::io::Write;
    let mut child = Command::new(BIN)
        .args(["serve", "--project"])
        .arg(project)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut request = json!({"id": "1", "op": "inventory"});
    if root_classes {
        request["includeRootClasses"] = json!(true);
    }
    writeln!(stdin, "{request}").unwrap();
    drop(stdin);
    let output = child.wait_with_output().unwrap();
    let text = String::from_utf8(output.stdout).unwrap();
    text.lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .find(|value| value["op"] == "inventory")
        .unwrap_or_else(|| panic!("no inventory answer in {text}"))
}

#[test]
fn without_the_flag_rows_carry_no_facts_and_the_flag_only_adds_the_member() {
    let run = Run::new();
    let words = "rannak\nrannas\ntanas\ndan\nzzz\n";
    let plain = run.batch(words, &[]).unwrap();
    assert!(!plain.iter().any(|r| r.to_string().contains("facts")));
    let query = run.batch("rannak\n", &["--query-fields"]).unwrap();
    assert!(query[0]["analyses"][0].get("facts").is_none());
    let mut with = run.batch(words, &["--analysis-facts"]).unwrap();
    for row in &mut with {
        for analysis in row["analyses"].as_array_mut().unwrap() {
            analysis.as_object_mut().unwrap().remove("facts");
        }
    }
    assert_eq!(with, plain);
}

#[test]
fn facts_combine_with_query_fields_and_leave_the_other_members_alone() {
    let run = Run::new();
    let plain = run.batch("rannak\n", &["--query-fields"]).unwrap();
    let both = run
        .batch("rannak\n", &["--query-fields", "--analysis-facts"])
        .unwrap();
    let mut stripped = both.clone();
    for analysis in stripped[0]["analyses"].as_array_mut().unwrap() {
        analysis.as_object_mut().unwrap().remove("facts");
    }
    assert_eq!(stripped, plain);
    assert!(both[0]["analyses"][0]["facts"]["pos"].is_object());
}

#[test]
fn the_flag_is_refused_without_a_sidecar_with_partials_and_in_a_diagnostic_run() {
    let run = Run::new();
    let input = run.dir.path().join("w.txt");
    std::fs::write(&input, "kat\n").unwrap();
    let output = Command::new(BIN)
        .arg("batch")
        .arg(&run.project)
        .arg(&input)
        .arg("--out")
        .arg(run.dir.path().join("o.tsv"))
        .arg("--analysis-facts")
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("--analysis-facts requires --analyses")
    );
    let trace = run.dir.path().join("trace.json");
    for extra in [
        &["--analysis-facts", "--partials", "1"][..],
        &[
            "--analysis-facts",
            "--threads",
            "1",
            "--trace-rejections",
            trace.to_str().unwrap(),
        ][..],
    ] {
        let error = run.batch("kat\n", extra).unwrap_err();
        assert!(
            error.contains("--analysis-facts requires --analyses"),
            "{error}"
        );
    }
}
