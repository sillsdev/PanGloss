//! A word whose parse an edit to an object changes is `maybe` for that object in at least one of the two runs (ADR 0017), on `.fwdata`-compiled grammars where the compiler splits an affix environment between pattern and `EnvironmentDef`.

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{json, Value};

const BIN: &str = env!("CARGO_BIN_EXE_pangloss");

const CLASS_V: u32 = 0x16;
const ENV_AFTER_VOWEL: u32 = 0x17;
const ENV_BEFORE_D: u32 = 0x30;
const ENV_BETWEEN: u32 = 0x31;
const NUMBER: u32 = 0x07;
const SINGULAR: u32 = 0x08;

fn g(n: u32) -> String {
    format!("00000000-0000-0000-0000-{n:012x}")
}

/// `phon.fwdata` keeps the `Voicing` rule (`t` becomes `d` after a vowel); `env-only.fwdata` disables it.
fn base_snapshot(dir: &Path, kind: &str) -> Value {
    let file = if kind == "phon-rule" {
        "phon.fwdata"
    } else {
        "env-only.fwdata"
    };
    let project = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data/screen-class-env")
        .join(file);
    let out = dir.join("base.snapshot.json");
    let o = Command::new(BIN)
        .arg("import")
        .arg(project)
        .arg("--out")
        .arg(&out)
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    serde_json::from_str(&std::fs::read_to_string(out).unwrap()).unwrap()
}

/// An entry with one allomorph of `morph_type` spelling `form`, naming `envs` as environments (`positions` for an infix).
fn entry(n: u32, form: &str, morph_type: &str, envs: &[u32], positions: bool, msa: Value) -> Value {
    let list: Vec<String> = envs.iter().map(|e| g(*e)).collect();
    let mut allomorph = json!({
        "guid": g(n + 1), "morphType": morph_type, "isAbstract": false,
        "forms": [{"ws": "fx", "form": form}],
    });
    if !list.is_empty() {
        allomorph[if positions {
            "positions"
        } else {
            "environments"
        }] = json!(list);
    }
    json!({
        "guid": g(n), "citationForm": [{"ws": "fx", "form": form}], "lexemeMorphType": morph_type,
        "allomorphs": [allomorph], "msas": [msa],
        "senses": [{"guid": g(n + 0x20), "gloss": [{"ws": "en", "form": format!("X{n}")}], "msa": g(n + 2)}],
    })
}

fn infl(n: u32) -> Value {
    json!({"kind": "inflectional", "guid": g(n + 2), "part_of_speech": g(0xc), "slots": [g(0xd)]})
}

fn stem(n: u32) -> Value {
    json!({"kind": "stem", "guid": g(n + 2), "part_of_speech": g(0xc)})
}

fn push_entry(s: &mut Value, e: Value) {
    s["lexicon"]["entries"].as_array_mut().unwrap().push(e);
}

fn set_environment(s: &mut Value, n: u32, representation: &str) {
    for e in s["phonology"]["environments"].as_array_mut().unwrap() {
        if e["guid"] == json!(g(n)) {
            e["representation"] = json!(representation);
        }
    }
}

fn add_environment(s: &mut Value, n: u32, representation: &str) {
    s["phonology"]["environments"]
        .as_array_mut()
        .unwrap()
        .push(json!({"guid": g(n), "name": format!("e{n}"), "representation": representation}));
}

/// A suffix `-a` that names `env`, so the environment object has an owner whose `EnvironmentDef` carries it.
fn sharer(s: &mut Value, env: u32) {
    push_entry(s, entry(0x400, "a", "suffix", &[env], false, infl(0x400)));
}

struct Case {
    name: &'static str,
    kind: &'static str,
    id: String,
    setup: fn(&mut Value),
    edit: fn(&mut Value),
    words: &'static [&'static str],
}

struct Run {
    rows: Vec<Value>,
    summary: Value,
    parses: Vec<String>,
}

fn run(dir: &Path, label: &str, snapshot: &Value, case: &Case) -> Run {
    let path: PathBuf = dir.join(format!("{label}.snapshot.json"));
    std::fs::write(&path, snapshot.to_string()).unwrap();
    std::fs::write(dir.join("words.tsv"), case.words.join("\n") + "\n").unwrap();
    std::fs::write(
        dir.join("queries.json"),
        json!({"schema": "pangloss.screen-queries", "schemaVersion": 1,
               "queries": [{"name": "q", "objects": [{"kind": case.kind, "id": case.id, "mayBeAbsent": true}]}]})
        .to_string(),
    )
    .unwrap();
    let rows_path = dir.join(format!("{label}.rows.jsonl"));
    let summary_path = dir.join(format!("{label}.summary.json"));
    let o = Command::new(BIN)
        .arg("screen")
        .arg(&path)
        .arg(dir.join("words.tsv"))
        .args(["--guess=false", "--out"])
        .arg(&rows_path)
        .arg("--summary-out")
        .arg(&summary_path)
        .arg("--query")
        .arg(dir.join("queries.json"))
        .output()
        .unwrap();
    assert!(
        o.status.success(),
        "{}: {}",
        case.name,
        String::from_utf8_lossy(&o.stderr)
    );
    let rows = std::fs::read_to_string(rows_path)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let summary = serde_json::from_str(&std::fs::read_to_string(summary_path).unwrap()).unwrap();
    let parses = case
        .words
        .iter()
        .map(|w| {
            let o = Command::new(BIN)
                .arg("parse")
                .arg(&path)
                .arg(w)
                .arg("--guess=false")
                .output()
                .unwrap();
            assert!(o.status.success(), "{}: parse {w}", case.name);
            String::from_utf8_lossy(&o.stdout).into_owned()
        })
        .collect();
    Run {
        rows,
        summary,
        parses,
    }
}

/// Every word whose parse differs between the runs, which must be `maybe` for the query in at least one of them.
fn check(case: &Case, expect_followed: bool) -> (Run, Run) {
    let dir = tempfile::tempdir().unwrap();
    let mut before = base_snapshot(dir.path(), case.kind);
    (case.setup)(&mut before);
    let mut after = before.clone();
    (case.edit)(&mut after);
    let a = run(dir.path(), "before", &before, case);
    let b = run(dir.path(), "after", &after, case);
    let changed: Vec<usize> = (0..case.words.len())
        .filter(|i| a.parses[*i] != b.parses[*i])
        .collect();
    assert!(
        !changed.is_empty(),
        "{}: the edit changes no parse, so the case proves nothing",
        case.name
    );
    // the after run may refuse (the edit can leave a dangling reference); a refusal answers `undecided`, never `no`
    let status = a.summary["queries"]["q"]["status"].as_str().unwrap();
    assert_eq!(
        status == "followed",
        expect_followed,
        "{}: {}",
        case.name,
        a.summary["queries"]["q"]
    );
    for i in changed {
        let answers = [&a, &b].map(|r| r.rows[i]["queries"]["q"].as_str().unwrap().to_string());
        assert!(
            answers.iter().any(|x| x != "no"),
            "{}: `{}` parses {:?} before and {:?} after, yet the query answers {answers:?}",
            case.name,
            case.words[i],
            a.parses[i],
            b.parses[i]
        );
    }
    (a, b)
}

#[test]
fn a_suffix_environment_built_into_its_input_pattern_is_marked() {
    check(
        &Case {
            name: "suffix-left",
            kind: "environment",
            id: g(ENV_AFTER_VOWEL),
            setup: |s| {
                push_entry(
                    s,
                    entry(0x300, "t", "suffix", &[ENV_AFTER_VOWEL], false, infl(0x300)),
                )
            },
            edit: |s| set_environment(s, ENV_AFTER_VOWEL, "/d_"),
            words: &["dat", "da", "dad", "tada", "tat"],
        },
        true,
    );
}

#[test]
fn a_prefix_environment_built_into_its_input_pattern_is_marked() {
    check(
        &Case {
            name: "prefix-right",
            kind: "environment",
            id: g(ENV_BEFORE_D),
            setup: |s| sharer(s, ENV_BEFORE_D),
            edit: |s| set_environment(s, ENV_BEFORE_D, "/_a"),
            words: &["tada", "da", "taat", "daa", "dat"],
        },
        true,
    );
}

#[test]
fn an_infix_position_built_into_its_input_pattern_is_marked() {
    check(
        &Case {
            name: "infix",
            kind: "environment",
            id: g(ENV_BETWEEN),
            setup: |s| {
                add_environment(s, ENV_BETWEEN, "/d_a");
                push_entry(
                    s,
                    entry(0x300, "t", "infix", &[ENV_BETWEEN], true, infl(0x300)),
                );
                sharer(s, ENV_BETWEEN);
            },
            edit: |s| set_environment(s, ENV_BETWEEN, "/a_a"),
            words: &["da", "dta", "dat", "tda"],
        },
        true,
    );
}

#[test]
fn a_circumfix_half_built_into_its_input_pattern_is_marked() {
    check(
        &Case {
            name: "circumfix",
            kind: "environment",
            id: g(ENV_BEFORE_D),
            setup: |s| {
                let mut e = entry(0x300, "t", "circumfix", &[], false, infl(0x300));
                e["allomorphs"] = json!([
                    {"guid": g(0x301), "morphType": "prefix", "isAbstract": false,
                     "forms": [{"ws": "fx", "form": "t"}], "environments": [g(ENV_BEFORE_D)]},
                    {"guid": g(0x303), "morphType": "suffix", "isAbstract": false,
                     "forms": [{"ws": "fx", "form": "t"}], "environments": [g(ENV_AFTER_VOWEL)]},
                ]);
                push_entry(s, e);
                sharer(s, ENV_BEFORE_D);
            },
            edit: |s| set_environment(s, ENV_BEFORE_D, "/_a"),
            words: &["tdat", "dat", "tda", "tat", "tdt"],
        },
        true,
    );
}

#[test]
fn an_enclitic_environment_built_into_its_input_pattern_is_marked() {
    check(
        &Case {
            name: "enclitic",
            kind: "environment",
            id: g(ENV_AFTER_VOWEL),
            setup: |s| {
                push_entry(
                    s,
                    entry(
                        0x300,
                        "t",
                        "enclitic",
                        &[ENV_AFTER_VOWEL],
                        false,
                        stem(0x300),
                    ),
                )
            },
            edit: |s| set_environment(s, ENV_AFTER_VOWEL, "/d_"),
            words: &["dat", "da", "dad", "tat"],
        },
        true,
    );
}

#[test]
fn a_proclitic_environment_built_into_its_input_pattern_is_marked() {
    check(
        &Case {
            name: "proclitic",
            kind: "environment",
            id: g(ENV_BEFORE_D),
            setup: |s| {
                push_entry(
                    s,
                    entry(0x300, "t", "proclitic", &[ENV_BEFORE_D], false, stem(0x300)),
                );
                sharer(s, ENV_BEFORE_D);
            },
            edit: |s| set_environment(s, ENV_BEFORE_D, "/_a"),
            words: &["tda", "da", "tdd", "tad"],
        },
        true,
    );
}

fn natural_class_phonemes(s: &mut Value, phoneme: u32) {
    s["phonology"]["naturalClasses"][0]["phonemes"] = json!([g(phoneme)]);
}

#[test]
fn a_natural_class_used_in_a_suffix_environment_is_marked_when_its_members_change() {
    check(
        &Case {
            name: "class",
            kind: "natural-class",
            id: g(CLASS_V),
            setup: |s| {
                push_entry(
                    s,
                    entry(0x300, "t", "suffix", &[ENV_AFTER_VOWEL], false, infl(0x300)),
                )
            },
            // `d` is phoneme 0x1b
            edit: |s| natural_class_phonemes(s, 0x1b),
            words: &["dat", "da", "dad", "tada", "tat"],
        },
        true,
    );
}

fn number_feature_setup(s: &mut Value) {
    let features = json!({"values": [{"feature": g(NUMBER), "value": {"kind": "closed", "value": g(SINGULAR)}}]});
    let mut e = entry(0x300, "t", "suffix", &[], false, Value::Null);
    e["msas"] = json!([{"kind": "derivational", "guid": g(0x302), "fromPartOfSpeech": g(0xc),
                         "toPartOfSpeech": g(0xc), "fromFeatures": features}]);
    push_entry(s, e);
    for m in s["lexicon"]["entries"][0]["msas"].as_array_mut().unwrap() {
        m["features"] = features.clone();
    }
}

fn drop_singular(s: &mut Value) {
    let values = &mut s["featureSystems"]["morphosyntactic"]["closedFeatures"][0]["values"];
    values
        .as_array_mut()
        .unwrap()
        .retain(|v| v["guid"] != json!(g(SINGULAR)));
}

#[test]
fn a_feature_a_derivational_suffix_requires_is_marked_when_it_changes() {
    for (name, id) in [("feature", g(NUMBER)), ("feature-value", g(SINGULAR))] {
        check(
            &Case {
                name,
                kind: "feature",
                id,
                setup: number_feature_setup,
                edit: drop_singular,
                words: &["dat", "da", "tada"],
            },
            true,
        );
    }
}

#[test]
fn classes_that_share_a_name_refuse_because_a_by_name_reference_can_move_between_them() {
    check(
        &Case {
            name: "shared-name",
            kind: "natural-class",
            id: g(CLASS_V),
            setup: |s| {
                s["phonology"]["naturalClasses"]
                    .as_array_mut()
                    .unwrap()
                    .push(json!({"kind": "segments", "guid": g(0x50), "name": "V",
                                  "display_name": "Other", "phonemes": [g(0x12)]}));
                push_entry(
                    s,
                    entry(0x300, "t", "suffix", &[ENV_AFTER_VOWEL], false, infl(0x300)),
                );
            },
            // the first class is renamed, so `[V]` now resolves to the second
            edit: |s| s["phonology"]["naturalClasses"][0]["name"] = json!("W"),
            words: &["dat", "tat", "da", "tada"],
        },
        false,
    );
}

const VOICING: u32 = 0x18;

/// Roots `at` and `ta` beside `da`: `Voicing` turns `t` into `d` after a vowel, so `at` surfaces as `ad`.
fn voicing_setup(s: &mut Value) {
    push_entry(s, entry(0x500, "at", "stem", &[], false, stem(0x500)));
    push_entry(s, entry(0x600, "ta", "stem", &[], false, stem(0x600)));
}

fn voicing_case(name: &'static str, edit: fn(&mut Value)) -> Case {
    Case {
        name,
        kind: "phon-rule",
        id: g(VOICING),
        setup: voicing_setup,
        edit,
        words: &["at", "ad", "ta", "da"],
    }
}

/// Deleting an obligatory rule makes `at` parse (it never surfaced) and `ad` stop parsing: the first is not a word the rule changed in the Baseline, only one it could have changed.
#[test]
fn deleting_a_phonological_rule_marks_the_words_it_could_have_fired_on() {
    check(
        &voicing_case("delete-rule", |s| {
            s["phonology"]["rules"] = json!([]);
        }),
        true,
    );
}

/// Dropping the left context makes the rule fire on `ta`, which stops parsing: the Baseline rule never fired there, so only the after run's rule can mark it.
#[test]
fn widening_a_phonological_rule_marks_the_words_it_now_fires_on() {
    check(
        &voicing_case("widen-rule", |s| {
            s["phonology"]["rules"][0]["rightHandSides"][0]
                .as_object_mut()
                .unwrap()
                .remove("leftContext");
        }),
        true,
    );
}

/// `Voicing` rebuilt as an iterative epenthesis, `0 -> d / V _ t`: the layer is built without the environment, yet only a word with an `a` before a `t` is a site.
fn epenthesis_setup(s: &mut Value) {
    push_entry(s, entry(0x500, "at", "stem", &[], false, stem(0x500)));
    push_entry(s, entry(0x600, "ta", "stem", &[], false, stem(0x600)));
    let rule = &mut s["phonology"]["rules"][0];
    let focus = rule["structuralDescription"][0].take();
    rule["structuralDescription"] = json!([]);
    rule["rightHandSides"][0]["rightContext"] = focus;
}

/// Deleting an iterative epenthesis rule with an environment marks the words that have a site and leaves the others `no` in both runs, though the layer is the environment-free relation.
#[test]
fn an_epenthesis_rule_marks_only_the_words_with_a_site() {
    let (a, b) = check(
        &Case {
            name: "delete-epenthesis",
            kind: "phon-rule",
            id: g(VOICING),
            setup: |s| {
                epenthesis_setup(s);
            },
            edit: |s| {
                s["phonology"]["rules"] = json!([]);
            },
            words: &["at", "adt", "ta", "da"],
        },
        true,
    );
    for run in [&a, &b] {
        let answers: Vec<&str> = run
            .rows
            .iter()
            .map(|r| r["queries"]["q"].as_str().unwrap())
            .collect();
        assert_eq!(
            answers[2..],
            ["no", "no"],
            "ta and da have no site: {answers:?} {}",
            run.summary["queries"]["q"]
        );
    }
}

const ENDO_RULE: u32 = 0x700;

/// Stems `ba` and `da` and one endocentric compounding rule (right-hand head), so `bada` is its compound; `defaults` leaves the synthesised default compounding rules on.
fn compound_setup(s: &mut Value, defaults: bool) {
    push_entry(s, entry(0x500, "ba", "stem", &[], false, stem(0x500)));
    s["morphology"]["parserParameters"]["noDefaultCompounding"] = json!(!defaults);
    s["morphology"]["compoundRules"] = json!([{
        "kind": "endocentric", "guid": g(ENDO_RULE), "name": "Endo", "disabled": false,
        "head_last": true, "left": {}, "right": {}, "overriding": {},
    }]);
}

fn compound_case(
    name: &'static str,
    setup: fn(&mut Value),
    edit: fn(&mut Value),
    id: String,
) -> Case {
    Case {
        name,
        kind: "compound-rule",
        id,
        setup,
        edit,
        words: &["bada", "daba", "ba", "da"],
    }
}

/// The synthesised default compounding rules exist only while the project has no compounding rule, so deleting the last rule switches them on and `daba` gains a parse no compounding rule of the Baseline licensed: the query for the deleted rule must still mark it.
#[test]
fn deleting_the_last_compounding_rule_marks_the_words_the_defaults_then_license() {
    check(
        &compound_case(
            "delete-last-rule-defaults-appear",
            |s| compound_setup(s, true),
            |s| s["morphology"]["compoundRules"] = json!([]),
            g(ENDO_RULE),
        ),
        true,
    );
}

/// The converse: adding the first rule switches the defaults off, so `daba` loses the parse the defaults gave it; the added rule is absent from the Baseline, which must mark the defaults it displaces.
#[test]
fn adding_the_first_compounding_rule_marks_the_words_the_defaults_lose() {
    check(
        &compound_case(
            "add-first-rule-defaults-vanish",
            |s| {
                push_entry(s, entry(0x500, "ba", "stem", &[], false, stem(0x500)));
                s["morphology"]["parserParameters"]["noDefaultCompounding"] = json!(false);
            },
            |s| {
                s["morphology"]["compoundRules"] = json!([{
                    "kind": "endocentric", "guid": g(ENDO_RULE), "name": "Endo", "disabled": false,
                    "head_last": true, "left": {}, "right": {}, "overriding": {},
                }]);
            },
            g(ENDO_RULE),
        ),
        true,
    );
}
