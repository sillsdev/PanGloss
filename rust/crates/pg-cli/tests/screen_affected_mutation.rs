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

/// Rows carry no entry for a refused query (its refusal is in the summary); put it back as `undecided` so a case reads one answer per query.
fn with_refusals(mut rows: Vec<Value>, summary: &Value) -> Vec<Value> {
    for (name, query) in summary["queries"].as_object().into_iter().flatten() {
        if query["status"] == "refused" {
            for row in &mut rows {
                row["queryReasons"][name] = query["code"].clone();
            }
        }
    }
    rows
}

/// A row's answer to one query: `uses` is `maybe`, `queryReasons` `undecided`, anything else `no`.
fn row_answer(row: &Value, query: &str) -> &'static str {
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

fn g(n: u32) -> String {
    format!("00000000-0000-0000-0000-{n:012x}")
}

/// `phon.fwdata` keeps the `Voicing` rule (`t` becomes `d` after a vowel); `env-only.fwdata` disables it.
fn base_snapshot(dir: &Path, kind: &str, name: &str) -> Value {
    let file = if kind == "phon-rule" || name.contains("phon-rule") {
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
        .arg("--out")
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
    let rows = with_refusals(rows, &summary);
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

/// serde ignores unknown keys, so a misspelled or wrongly cased field of a hand-edited snapshot is silently dropped and the case tests something else; a snapshot must survive a typed round trip unchanged.
fn assert_keys_survive(case: &Case, label: &str, snapshot: &Value) {
    let typed: pg_snapshot::Snapshot = serde_json::from_value(snapshot.clone()).unwrap();
    let back = serde_json::to_value(&typed).unwrap();
    assert_eq!(
        &back, snapshot,
        "{}: the {label} snapshot has a key the snapshot types drop",
        case.name
    );
}

/// Every word whose parse differs between the runs, which must be `maybe` for the query in at least one of them.
fn check(case: &Case, expect_followed: bool) -> (Run, Run) {
    let dir = tempfile::tempdir().unwrap();
    let mut before = base_snapshot(dir.path(), case.kind, case.name);
    (case.setup)(&mut before);
    let mut after = before.clone();
    (case.edit)(&mut after);
    assert_keys_survive(case, "before", &before);
    assert_keys_survive(case, "after", &after);
    let a = run(dir.path(), "before", &before, case);
    let b = run(dir.path(), "after", &after, case);
    let changed: Vec<usize> = (0..case.words.len())
        .filter(|i| a.parses[*i] != b.parses[*i])
        .collect();
    assert!(
        !changed.is_empty(),
        "{}: the edit changes no parse, so the case proves nothing: {:?}",
        case.name,
        a.parses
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
        let answers = [&a, &b].map(|r| row_answer(&r.rows[i], "q").to_string());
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
    e["msas"] = json!([{"kind": "derivational", "guid": g(0x302), "from_part_of_speech": g(0xc),
                         "to_part_of_speech": g(0xc), "from_features": features}]);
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
        let answers: Vec<&str> = run.rows.iter().map(|r| row_answer(r, "q")).collect();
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

/// The `Voicing` rule names class `V` as its left context, so a class edit changes the words the rule fires on: only the rule's layer carries it, since no entry or allomorph environment names `V` in `phon.fwdata`'s Baseline of these words.
#[test]
fn a_natural_class_a_phonological_rule_names_is_marked_through_the_rule() {
    check(
        &Case {
            name: "class-in-phon-rule",
            kind: "natural-class",
            id: g(CLASS_V),
            setup: voicing_setup,
            // `d` is phoneme 0x1b: `t` no longer voices after the vowel `a`
            edit: |s| natural_class_phonemes(s, 0x1b),
            words: &["at", "ad", "ta", "da"],
        },
        true,
    );
}

const ENV_STEM: u32 = 0x32;

/// A stem `t` that may stand only before `a`, and the suffix `a`: the environment belongs to an entry, not to an affix rule.
fn stem_environment_setup(s: &mut Value) {
    add_environment(s, ENV_STEM, "/_a");
    push_entry(
        s,
        entry(0x300, "t", "stem", &[ENV_STEM], false, stem(0x300)),
    );
    push_entry(s, entry(0x400, "a", "suffix", &[], false, infl(0x400)));
}

#[test]
fn an_environment_on_a_stem_allomorph_is_marked_through_its_entry() {
    check(
        &Case {
            name: "stem-environment",
            kind: "environment",
            id: g(ENV_STEM),
            setup: stem_environment_setup,
            edit: |s| set_environment(s, ENV_STEM, "/_d"),
            words: &["ta", "da", "tada"],
        },
        true,
    );
}

#[test]
fn a_natural_class_on_a_stem_allomorph_environment_is_marked_through_its_entry() {
    check(
        &Case {
            name: "stem-environment-class",
            kind: "natural-class",
            id: g(CLASS_V),
            setup: |s| {
                add_environment(s, ENV_STEM, "/_[V]");
                push_entry(
                    s,
                    entry(0x300, "t", "stem", &[ENV_STEM], false, stem(0x300)),
                );
                push_entry(s, entry(0x400, "a", "suffix", &[], false, infl(0x400)));
            },
            // `d` is phoneme 0x1b: `t` may no longer stand before `a`
            edit: |s| natural_class_phonemes(s, 0x1b),
            words: &["ta", "da", "tada"],
        },
        true,
    );
}

#[test]
fn deleting_an_environment_object_the_allomorph_names_never_answers_no() {
    let case = Case {
        name: "delete-environment",
        kind: "environment",
        id: g(ENV_STEM),
        setup: |s| {
            stem_environment_setup(s);
            set_environment(s, ENV_STEM, "/_d");
        },
        edit: |s| {
            s["phonology"]["environments"]
                .as_array_mut()
                .unwrap()
                .retain(|e| e["guid"] != json!(g(ENV_STEM)));
        },
        words: &["ta", "da", "tada"],
    };
    let (a, b) = check(&case, true);
    // `ta` gains its parse once the dangling environment stops restricting `t`; the after run's own answer for it must not be `no`
    assert_ne!(a.parses[0], b.parses[0], "{}", case.name);
    let after = row_answer(&b.rows[0], "q");
    assert_ne!(after, "no", "after run: {}", b.summary["queries"]["q"]);
}

const MPR: u32 = 0x60;

/// A derivational suffix `t` that requires the exception feature `F` of its stem, which no stem has: `dat` parses only once the feature is deleted from the registry and the requirement with it.
fn mpr_setup(s: &mut Value) {
    s["morphology"]["exceptionFeatures"]
        .as_array_mut()
        .unwrap()
        .push(json!({"guid": g(MPR), "name": "F", "abbreviation": "F"}));
    let mut e = entry(0x300, "t", "suffix", &[], false, Value::Null);
    e["msas"] = json!([{"kind": "derivational", "guid": g(0x302), "from_part_of_speech": g(0xc),
                         "to_part_of_speech": g(0xc), "from_exception_features": [g(MPR)]}]);
    push_entry(s, e);
}

/// Deleting the feature leaves the suffix's reference dangling, so the after run refuses and covers the gained parse; the Baseline mark is exercised by the next test.
#[test]
fn deleting_an_exception_feature_an_affix_requires_refuses_the_after_run() {
    let (a, b) = check(
        &Case {
            name: "mpr-affix",
            kind: "feature",
            id: g(MPR),
            setup: mpr_setup,
            edit: |s| {
                s["morphology"]["exceptionFeatures"]
                    .as_array_mut()
                    .unwrap()
                    .retain(|f| f["guid"] != json!(g(MPR)));
            },
            words: &["dat", "da", "tada"],
        },
        true,
    );
    assert_eq!(a.summary["queries"]["q"]["status"], "followed");
    assert_eq!(
        b.summary["queries"]["q"]["code"], "mark.reference-unresolved",
        "{}",
        b.summary["queries"]["q"]
    );
    assert_eq!(row_answer(&b.rows[0], "q"), "undecided");
}

/// With a stem that holds `F`, `dat` parses through the suffix that requires it, so the suffix rule (the holder in `mpr_referrers`) must be among the marks.
#[test]
fn an_exception_feature_an_affix_requires_marks_the_words_that_use_the_affix() {
    let case = Case {
        name: "mpr-holder",
        kind: "feature",
        id: g(MPR),
        setup: |s| {
            mpr_setup(s);
            for m in s["lexicon"]["entries"][0]["msas"].as_array_mut().unwrap() {
                m["exception_features"] = json!([g(MPR)]);
            }
        },
        edit: |_| {},
        words: &["dat", "da", "tada"],
    };
    let dir = tempfile::tempdir().unwrap();
    let mut snapshot = base_snapshot(dir.path(), case.kind, case.name);
    (case.setup)(&mut snapshot);
    assert_keys_survive(&case, "before", &snapshot);
    let run = run(dir.path(), "before", &snapshot, &case);
    assert!(run.parses[0].contains("da+"), "{:?}", run.parses);
    let answers: Vec<&str> = run.rows.iter().map(|r| row_answer(r, "q")).collect();
    // every word has the holding stem `da`; the suffix rule is the second holder, which only the expansion shows
    assert_eq!(answers, ["maybe", "maybe", "maybe"]);
    let expands = &run.summary["queries"]["q"]["expands"];
    assert_eq!(expands["rules"], 1, "{expands}");
}

/// `check`, plus every changed word must be marked by the Baseline run alone: a deleted object makes the after run refuse and answer `undecided`, which would hide a missing holder.
fn check_marked_before(case: &Case) -> (Run, Run) {
    let (a, b) = check(case, true);
    for i in 0..case.words.len() {
        if a.parses[i] != b.parses[i] {
            assert_ne!(
                row_answer(&a.rows[i], "q"),
                "no",
                "{}: the Baseline run does not mark `{}`: {}",
                case.name,
                case.words[i],
                a.summary["queries"]["q"]
            );
        }
    }
    (a, b)
}

/// A suffix `t` whose only allomorph is the process `<stem> [V]` -> `<stem> [V] t`, so it attaches to a stem that ends in a member of class `V`.
fn class_in_process_input_setup(s: &mut Value) {
    let mut e = entry(0x300, "t", "suffix", &[], false, infl(0x300));
    e["allomorphs"][0].as_object_mut().unwrap().remove("forms");
    e["allomorphs"][0]["process"] = json!({
        "input": [{"kind": "variable"}, {"kind": "naturalClass", "natural_class": g(CLASS_V)}],
        "output": [{"kind": "copyFromInput", "part": 1}, {"kind": "copyFromInput", "part": 2},
                   {"kind": "insertSegments", "text": "t"}],
    });
    push_entry(s, e);
}

/// The class a process names in its input part moves from `a` to `d`: `dat` stops parsing and `dadt` starts.
#[test]
fn a_natural_class_in_an_affix_process_input_is_marked_before_the_edit() {
    check_marked_before(&Case {
        name: "class-in-process-input",
        kind: "natural-class",
        id: g(CLASS_V),
        setup: class_in_process_input_setup,
        // `d` is phoneme 0x1b
        edit: |s| natural_class_phonemes(s, 0x1b),
        words: &["dat", "dadt", "da"],
    });
}

/// A suffix whose process inserts one segment of class `V` after the stem.
fn class_in_process_output_setup(s: &mut Value) {
    let mut e = entry(0x300, "t", "suffix", &[], false, infl(0x300));
    e["allomorphs"][0].as_object_mut().unwrap().remove("forms");
    e["allomorphs"][0]["process"] = json!({
        "input": [{"kind": "variable"}],
        "output": [{"kind": "copyFromInput", "part": 1},
                   {"kind": "insertNaturalClass", "natural_class": g(CLASS_V)}],
    });
    push_entry(s, e);
}

/// The `rhs` arm of `affix_allomorph_hits` cannot be driven by a mutation: a process that inserts a class member makes the screen refuse every word for the class query (`construct.class-modify-without-feature-lanes`), so no edit reaches the holder mark and the answer stays `undecided` before and after. The test pins that refusal; if the screen learns to model the insertion, this fails and a mutation case replaces it.
#[test]
fn a_natural_class_in_an_affix_process_output_is_refused_so_no_mutation_reaches_its_holder() {
    let case = Case {
        name: "class-in-process-output",
        kind: "natural-class",
        id: g(CLASS_V),
        setup: class_in_process_output_setup,
        edit: |s| natural_class_phonemes(s, 0x1b),
        words: &["daa", "dad", "da"],
    };
    let dir = tempfile::tempdir().unwrap();
    let mut snapshot = base_snapshot(dir.path(), case.kind, case.name);
    (case.setup)(&mut snapshot);
    assert_keys_survive(&case, "before", &snapshot);
    let run = run(dir.path(), "before", &snapshot, &case);
    for row in &run.rows {
        assert_eq!(row["outcome"], "undecided", "{row}");
        assert_eq!(
            row["reason"], "construct.class-modify-without-feature-lanes",
            "{row}"
        );
        assert_eq!(row["affected"], "undecided", "{row}");
    }
}

/// The exception feature `F` registered, and nothing yet holding it.
fn register_mpr(s: &mut Value) {
    s["morphology"]["exceptionFeatures"]
        .as_array_mut()
        .unwrap()
        .push(json!({"guid": g(MPR), "name": "F", "abbreviation": "F"}));
}

fn drop_mpr(s: &mut Value) {
    s["morphology"]["exceptionFeatures"]
        .as_array_mut()
        .unwrap()
        .retain(|f| f["guid"] != json!(g(MPR)));
}

/// A compounding rule that requires `F` of its left constituent, which no stem holds: `bada` parses only once `F` and the requirement are gone.
#[test]
fn an_exception_feature_a_compounding_rule_requires_is_marked_before_the_edit() {
    check_marked_before(&Case {
        name: "mpr-compound",
        kind: "feature",
        id: g(MPR),
        setup: |s| {
            register_mpr(s);
            compound_setup(s, false);
            s["morphology"]["compoundRules"][0]["left"] = json!({"exceptionFeatures": [g(MPR)]});
        },
        edit: drop_mpr,
        words: &["bada", "daba", "ba", "da"],
    });
}

/// `Voicing` fires only on a stem that holds `F`, which `at` does not: deleting `F` and the requirement makes it fire, so `at` stops parsing and `ad` starts.
#[test]
fn an_exception_feature_a_phonological_rule_requires_is_marked_before_the_edit() {
    check_marked_before(&Case {
        name: "mpr-phon-rule",
        kind: "feature",
        id: g(MPR),
        setup: |s| {
            voicing_setup(s);
            register_mpr(s);
            s["phonology"]["rules"][0]["rightHandSides"][0]["requiredRuleFeatures"] =
                json!([g(MPR)]);
        },
        edit: |s| {
            drop_mpr(s);
            s["phonology"]["rules"][0]["rightHandSides"][0]
                .as_object_mut()
                .unwrap()
                .remove("requiredRuleFeatures");
        },
        words: &["at", "ad", "ta", "da"],
    });
}

const STEM_NAME: u32 = 0x70;

/// A stem `ba` whose allomorph carries a stem name for singular words, and a derivational suffix `a` that attaches only to that stem name.
fn stem_name_setup(s: &mut Value) {
    s["morphology"]["partsOfSpeech"][0]["stemNames"] = json!([{
        "guid": g(STEM_NAME), "name": "Sg",
        "regions": [{"values": [{"feature": g(NUMBER), "value": {"kind": "closed", "value": g(SINGULAR)}}]}],
    }]);
    let mut e = entry(0x500, "ba", "stem", &[], false, stem(0x500));
    e["allomorphs"][0]["stemName"] = json!(g(STEM_NAME));
    push_entry(s, e);
    let mut e = entry(0x300, "a", "suffix", &[], false, Value::Null);
    e["msas"] = json!([{"kind": "derivational", "guid": g(0x302), "from_part_of_speech": g(0xc),
                         "to_part_of_speech": g(0xc), "from_stem_name": g(STEM_NAME)}]);
    push_entry(s, e);
}

/// A syntactic feature that only a stem name's region mentions: the entry that carries the stem name and the rule that requires it are its holders.
#[test]
fn a_syntactic_feature_a_stem_name_region_names_is_marked_before_the_edit() {
    let (a, _) = check_marked_before(&Case {
        name: "stem-name-region",
        kind: "feature",
        id: g(SINGULAR),
        setup: stem_name_setup,
        edit: drop_singular,
        words: &["ba", "baa", "da"],
    });
    // the stem that carries the name always stands beside the rule that requires it, so the rule holder never changes a word's mark; only the expansion shows it
    let expands = &a.summary["queries"]["q"]["expands"];
    assert_eq!(expands["rules"], 1, "{expands}");
    assert_eq!(expands["roots"], 1, "{expands}");
}

const INFL_CLASS: u32 = 0x71;

/// A compounding rule whose outcome carries inflection class `IC` (the subrule's `out_mpr`), and a derivational suffix `t` that attaches only to stems of `IC`: `badat` parses, `dat` does not, until the class is deleted and the requirement with it.
fn compound_out_class_setup(s: &mut Value) {
    s["morphology"]["partsOfSpeech"][0]["inflectionClasses"] =
        json!([{"guid": g(INFL_CLASS), "name": "IC", "abbreviation": "IC"}]);
    compound_setup(s, false);
    s["morphology"]["compoundRules"][0]["overriding"] = json!({"inflectionClass": g(INFL_CLASS)});
    let mut e = entry(0x300, "t", "suffix", &[], false, Value::Null);
    e["msas"] = json!([{"kind": "derivational", "guid": g(0x302), "from_part_of_speech": g(0xc),
                         "to_part_of_speech": g(0xc), "from_inflection_class": g(INFL_CLASS)}]);
    push_entry(s, e);
}

/// The class reaches the compounding rule only through its subrule's `out_mpr`; the suffix that requires it is the other holder, so the expansion must count both rules.
#[test]
fn an_inflection_class_a_compounding_outcome_carries_is_marked_before_the_edit() {
    let (a, _) = check_marked_before(&Case {
        name: "compound-out-class",
        kind: "feature",
        id: g(INFL_CLASS),
        setup: compound_out_class_setup,
        edit: |s| {
            s["morphology"]["partsOfSpeech"][0]
                .as_object_mut()
                .unwrap()
                .remove("inflectionClasses");
        },
        words: &["badat", "dat", "bada", "da"],
    });
    let expands = &a.summary["queries"]["q"]["expands"];
    assert_eq!(expands["rules"], 2, "{expands}");
}

const OTHER_POS: u32 = 0x900;
const TIGHT: u32 = 0x910;

fn stem_in(n: u32, pos: Option<u32>, exception: Option<u32>) -> Value {
    let mut msa = json!({"kind": "stem", "guid": g(n + 2)});
    if let Some(p) = pos {
        msa["part_of_speech"] = json!(g(p));
    }
    if let Some(e) = exception {
        msa["exception_features"] = json!([g(e)]);
    }
    msa
}

/// An endocentric rule, head on the right, so its left side is the non-head. The roots `ba` (noun), `na` (another category), `ga` (noun carrying the exception feature) and `ka` (no category at all); the defaults are off.
fn nonhead_setup(s: &mut Value) {
    s["morphology"]["partsOfSpeech"]
        .as_array_mut()
        .unwrap()
        .push(json!({"guid": g(OTHER_POS), "name": "Other", "abbreviation": "oth"}));
    s["morphology"]["exceptionFeatures"]
        .as_array_mut()
        .unwrap()
        .push(json!({"guid": g(TIGHT), "name": "Tight", "abbreviation": "tt"}));
    for (n, form, pos, exception) in [
        (0x500, "ba", Some(0xc), None),
        (0x510, "na", Some(OTHER_POS), None),
        (0x520, "ga", Some(0xc), Some(TIGHT)),
        (0x530, "ka", None, None),
    ] {
        push_entry(
            s,
            entry(n, form, "stem", &[], false, stem_in(n, pos, exception)),
        );
    }
    s["morphology"]["parserParameters"]["noDefaultCompounding"] = json!(true);
    s["morphology"]["compoundRules"] = json!([{
        "kind": "endocentric", "guid": g(ENDO_RULE), "name": "Endo", "disabled": false,
        "head_last": true, "left": {"partOfSpeech": g(0xc)}, "right": {}, "overriding": {},
    }]);
}

const NONHEAD_WORDS: &[&str] = &["bana", "naba", "gaba", "kaba", "baga", "ba"];

fn nonhead_case(name: &'static str, kind: &'static str, id: String, edit: fn(&mut Value)) -> Case {
    Case {
        name,
        kind,
        id,
        setup: nonhead_setup,
        edit,
        words: NONHEAD_WORDS,
    }
}

fn left_of_rule(s: &mut Value) -> &mut Value {
    &mut s["morphology"]["compoundRules"][0]["left"]
}

/// The query's answer for each word on the Baseline run alone.
fn baseline_answers(case: &Case) -> Vec<(String, String)> {
    let dir = tempfile::tempdir().unwrap();
    let mut before = base_snapshot(dir.path(), case.kind, case.name);
    (case.setup)(&mut before);
    let r = run(dir.path(), "before", &before, case);
    case.words
        .iter()
        .enumerate()
        .map(|(i, w)| ((*w).to_string(), row_answer(&r.rows[i], "q").to_string()))
        .collect()
}

fn answer(rows: &[(String, String)], word: &str) -> String {
    rows.iter().find(|(w, _)| w == word).unwrap().1.clone()
}

/// A word whose left constituent is a root of another category has no compound parse, so the rule's query answers `no`; one whose left constituent has the category, or none, stays `maybe`.
#[test]
fn a_compound_query_leaves_out_words_whose_non_head_fails_the_rules_category() {
    let case = nonhead_case("category-filter", "compound-rule", g(ENDO_RULE), |_| {});
    let rows = baseline_answers(&case);
    assert_eq!(answer(&rows, "bana"), "maybe", "{rows:?}");
    assert_eq!(answer(&rows, "gaba"), "maybe", "{rows:?}");
    // a root with no category unifies with any requirement
    assert_eq!(answer(&rows, "kaba"), "maybe", "{rows:?}");
    assert_eq!(answer(&rows, "naba"), "no", "{rows:?}");
}

/// The rule's non-head exception features are not tested by the screen: a root without them stays marked, because deleting the feature gives its word a parse the Baseline cannot show.
#[test]
fn a_compound_query_does_not_narrow_by_the_rules_exception_features() {
    let mut case = nonhead_case("mpr-wide", "compound-rule", g(ENDO_RULE), |_| {});
    case.setup = |s| {
        nonhead_setup(s);
        *left_of_rule(s) = json!({"exceptionFeatures": [g(TIGHT)]});
    };
    let rows = baseline_answers(&case);
    for w in ["gaba", "bana", "kaba"] {
        assert_eq!(answer(&rows, w), "maybe", "{w}: {rows:?}");
    }
}

/// Deleting the feature that is the rule's only non-head restriction frees every root: `bana` gains its parse, so the feature query must not answer `no` for it.
#[test]
fn deleting_the_only_exception_feature_a_compound_rule_restricts_by_marks_the_word_it_frees() {
    let mut case = nonhead_case("mpr-delete", "feature", g(TIGHT), |s| {
        s["morphology"]["exceptionFeatures"] = json!([]);
        *left_of_rule(s) = json!({});
        for e in s["lexicon"]["entries"].as_array_mut().unwrap() {
            for m in e["msas"].as_array_mut().unwrap() {
                m.as_object_mut().unwrap().remove("exception_features");
            }
        }
    });
    case.setup = |s| {
        nonhead_setup(s);
        *left_of_rule(s) = json!({"exceptionFeatures": [g(TIGHT)]});
    };
    check(&case, true);
}

/// Editing the rule's non-head category flips which roots it takes: `bana` loses its parse and `naba` gains one, and each is `maybe` in the run that has it.
#[test]
fn editing_a_compound_rules_non_head_category_marks_the_words_that_gain_and_lose() {
    check(
        &nonhead_case("edit-category", "compound-rule", g(ENDO_RULE), |s| {
            left_of_rule(s)["partOfSpeech"] = json!(g(OTHER_POS))
        }),
        true,
    );
}

/// Adding an exception feature requirement narrows the rule: the words that lose their parse are `maybe` in the Baseline run, where the old requirement licensed them.
#[test]
fn editing_a_compound_rules_non_head_exception_features_marks_the_words_that_lose() {
    check(
        &nonhead_case(
            "edit-exception-features",
            "compound-rule",
            g(ENDO_RULE),
            |s| *left_of_rule(s) = json!({"exceptionFeatures": [g(TIGHT)]}),
        ),
        true,
    );
}

/// An edit to the non-head root's own category makes `naba` parse in the after run only; the root query must mark it there, because the Baseline filter leaves `na` out.
#[test]
fn editing_a_non_head_roots_category_marks_the_word_it_now_compounds_into() {
    check(
        &nonhead_case("edit-root-category", "root", g(0x510), |s| {
            for e in s["lexicon"]["entries"].as_array_mut().unwrap() {
                if e["guid"] == json!(g(0x510)) {
                    e["msas"][0]["part_of_speech"] = json!(g(0xc));
                }
            }
        }),
        true,
    );
}

/// The same for an exception feature given to a root.
#[test]
fn editing_a_non_head_roots_exception_features_marks_the_word_it_now_compounds_into() {
    let mut case = nonhead_case("edit-root-exception", "root", g(0x500), |s| {
        for e in s["lexicon"]["entries"].as_array_mut().unwrap() {
            if e["guid"] == json!(g(0x500)) {
                e["msas"][0]["exception_features"] = json!([g(TIGHT)]);
            }
        }
    });
    case.setup = |s| {
        nonhead_setup(s);
        *left_of_rule(s) = json!({"exceptionFeatures": [g(TIGHT)]});
    };
    check(&case, true);
}

/// The surface-environment gate (#839): `no` without a witness, only while every per-run condition holds.
const ENV_Q: u32 = 0x40;
const ENV_N1: u32 = 0x41;
const ENV_N2: u32 = 0x42;

/// The screen run alone (no parse), over `objects`, on `snapshot`.
fn screen_objects(snapshot: &Value, objects: Value, words: &[&str]) -> (Vec<Value>, Value) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("s.snapshot.json");
    std::fs::write(&path, snapshot.to_string()).unwrap();
    std::fs::write(dir.path().join("words.tsv"), words.join("\n") + "\n").unwrap();
    std::fs::write(
        dir.path().join("queries.json"),
        json!({"schema": "pangloss.screen-queries", "schemaVersion": 1,
               "queries": [{"name": "q", "objects": objects}]})
        .to_string(),
    )
    .unwrap();
    let rows_path = dir.path().join("rows.jsonl");
    let summary_path = dir.path().join("summary.json");
    let o = Command::new(BIN)
        .arg("screen")
        .arg(&path)
        .arg(dir.path().join("words.tsv"))
        .arg("--out")
        .arg(&rows_path)
        .arg("--summary-out")
        .arg(&summary_path)
        .arg("--query")
        .arg(dir.path().join("queries.json"))
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let rows = std::fs::read_to_string(rows_path)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let summary = serde_json::from_str(&std::fs::read_to_string(summary_path).unwrap()).unwrap();
    let rows = with_refusals(rows, &summary);
    (rows, summary)
}

fn gate_snapshot(setup: fn(&mut Value)) -> Value {
    let dir = tempfile::tempdir().unwrap();
    let mut s = base_snapshot(dir.path(), "environment", "gate");
    setup(&mut s);
    s
}

fn env_object(n: u32) -> Value {
    json!([{"kind": "environment", "id": g(n), "mayBeAbsent": true}])
}

fn cell(rows: &[Value], i: usize) -> String {
    row_answer(&rows[i], "q").to_string()
}

fn gate(summary: &Value) -> &Value {
    &summary["queries"]["q"]["envGate"]
}

/// A suffix `t` that is licensed after a vowel by a pass the query does not touch, and by a second environment `Q` (`/_dd`) it does.
fn suffix_with_q(s: &mut Value) {
    add_environment(s, ENV_Q, "/_dd");
    push_entry(
        s,
        entry(
            0x500,
            "t",
            "suffix",
            &[ENV_AFTER_VOWEL, ENV_Q],
            false,
            infl(0x500),
        ),
    );
}

#[test]
fn a_suffix_whose_right_environment_has_no_witness_in_the_word_answers_no() {
    let (rows, summary) = screen_objects(
        &gate_snapshot(suffix_with_q),
        env_object(ENV_Q),
        &["dat", "ddat", "dd", "tt"],
    );
    assert_eq!(gate(&summary)["status"], "applied", "{summary}");
    // `dat` and `tt` have no `dd` anywhere, so the Q pass cannot fire on them
    assert_eq!(cell(&rows, 0), "no", "dat");
    assert_eq!(cell(&rows, 3), "no", "tt");
    assert_eq!(gate(&summary)["answeredNo"], 2, "{summary}");
}

/// Condition 2: with no environment outside the query the allomorph's behaviour is the query's alone.
#[test]
fn a_suffix_whose_only_environment_is_queried_stays_marked() {
    let case = Case {
        name: "gate-u-empty",
        kind: "environment",
        id: g(ENV_Q),
        setup: |s| {
            add_environment(s, ENV_Q, "/_dd");
            push_entry(s, entry(0x500, "t", "suffix", &[ENV_Q], false, infl(0x500)));
        },
        // the left context of a suffix environment is built into the rule: `t` now follows a vowel
        edit: |s| set_environment(s, ENV_Q, "/[V]_"),
        words: &["dat", "da", "tat"],
    };
    let (a, _) = check(&case, true);
    assert_eq!(gate(&a.summary)["status"], "wide", "{}", a.summary);
    assert!(
        gate(&a.summary)["reason"]
            .as_str()
            .unwrap()
            .contains("outside-the-query"),
        "{}",
        a.summary
    );
}

/// Condition 3: the neighbours of the queried pass are equal, so removing it makes them free-fluctuate.
#[test]
fn a_queried_pass_between_equal_neighbours_stays_marked() {
    let (rows, summary) = screen_objects(
        &gate_snapshot(|s| {
            add_environment(s, ENV_N1, "/_aa");
            add_environment(s, ENV_N2, "/_aa");
            add_environment(s, ENV_Q, "/_dd");
            push_entry(
                s,
                entry(
                    0x500,
                    "t",
                    "suffix",
                    &[ENV_N1, ENV_Q, ENV_N2],
                    false,
                    infl(0x500),
                ),
            );
        }),
        env_object(ENV_Q),
        &["dat", "tt"],
    );
    assert_eq!(gate(&summary)["status"], "wide", "{summary}");
    assert!(
        gate(&summary)["reason"]
            .as_str()
            .unwrap()
            .contains("free-fluctuation"),
        "{summary}"
    );
    assert_ne!(cell(&rows, 0), "no", "dat stays on the marked screen");
}

/// Condition 4: a query with a member this run could not follow is refused as a whole, never narrowed.
#[test]
fn a_query_with_an_unfollowed_member_is_never_narrowed() {
    let (rows, summary) = screen_objects(
        &gate_snapshot(suffix_with_q),
        json!([{"kind": "environment", "id": g(ENV_Q), "mayBeAbsent": true},
               {"kind": "environment", "id": g(0xfff), "mayBeAbsent": false}]),
        &["dat", "tt"],
    );
    assert_ne!(summary["queries"]["q"]["status"], "followed", "{summary}");
    assert!(gate(&summary).is_null(), "{summary}");
    assert!((0..2).all(|i| cell(&rows, i) != "no"), "{rows:?}");
}

/// A query that also names a non-environment object keeps the whole marked screen.
#[test]
fn a_mixed_query_is_never_narrowed() {
    let (rows, summary) = screen_objects(
        &gate_snapshot(suffix_with_q),
        json!([{"kind": "environment", "id": g(ENV_Q), "mayBeAbsent": true},
               {"kind": "natural-class", "id": g(CLASS_V), "mayBeAbsent": true}]),
        &["dat", "tt"],
    );
    assert!(gate(&summary).is_null(), "{summary}");
    assert_ne!(cell(&rows, 0), "no", "dat");
}

/// Roots keep both sides as surface environments; a root allomorph with an unqueried environment is narrowed.
fn root_with_q(s: &mut Value) {
    add_environment(s, ENV_Q, "/d_");
    push_entry(
        s,
        entry(
            0x500,
            "t",
            "stem",
            &[ENV_BEFORE_D, ENV_Q],
            false,
            stem(0x500),
        ),
    );
}

#[test]
fn a_root_whose_queried_environment_has_no_witness_in_the_word_answers_no() {
    let (rows, summary) = screen_objects(
        &gate_snapshot(root_with_q),
        env_object(ENV_Q),
        &["tt", "dt", "ta"],
    );
    assert_eq!(gate(&summary)["status"], "applied", "{summary}");
    assert_eq!(cell(&rows, 0), "no", "tt has no `d` for Q to follow");
    assert_eq!(cell(&rows, 2), "no", "ta has no `d` for Q to follow");
    assert_eq!(gate(&summary)["answeredNo"], 2, "{summary}");
}

/// Condition 3 for roots: an allomorph that equals a sibling once Q is removed from both.
#[test]
fn root_allomorphs_equal_once_the_query_is_removed_stay_marked() {
    let (rows, summary) = screen_objects(
        &gate_snapshot(|s| {
            add_environment(s, ENV_Q, "/d_");
            let mut e = entry(0x500, "t", "stem", &[], false, stem(0x500));
            e["allomorphs"] = json!([
                {"guid": g(0x501), "morphType": "stem", "isAbstract": false,
                 "forms": [{"ws": "fx", "form": "t"}], "environments": [g(ENV_BEFORE_D), g(ENV_Q)]},
                {"guid": g(0x503), "morphType": "stem", "isAbstract": false,
                 "forms": [{"ws": "fx", "form": "t"}], "environments": [g(ENV_BEFORE_D)]},
            ]);
            push_entry(s, e);
        }),
        env_object(ENV_Q),
        &["tt", "dt"],
    );
    assert_eq!(gate(&summary)["status"], "wide", "{summary}");
    assert_ne!(cell(&rows, 0), "no");
}

/// Condition 3 is evaluated over the whole query: `A1 = {H, F, G}` equals `A2 = {H}` only once both F and G are removed.
fn joint_roots(s: &mut Value) {
    add_environment(s, ENV_Q, "/d_");
    add_environment(s, ENV_N1, "/a_");
    let mut e = entry(0x500, "t", "stem", &[], false, stem(0x500));
    e["allomorphs"] = json!([
        {"guid": g(0x501), "morphType": "stem", "isAbstract": false,
         "forms": [{"ws": "fx", "form": "t"}],
         "environments": [g(ENV_BEFORE_D), g(ENV_Q), g(ENV_N1)]},
        {"guid": g(0x503), "morphType": "stem", "isAbstract": false,
         "forms": [{"ws": "fx", "form": "t"}], "environments": [g(ENV_BEFORE_D)]},
    ]);
    push_entry(s, e);
}

#[test]
fn environments_the_query_names_together_are_removed_together_before_comparing_siblings() {
    let snapshot = gate_snapshot(joint_roots);
    let both = json!([{"kind": "environment", "id": g(ENV_Q), "mayBeAbsent": true},
                      {"kind": "environment", "id": g(ENV_N1), "mayBeAbsent": true}]);
    let (_, summary) = screen_objects(&snapshot, both, &["tt"]);
    assert_eq!(gate(&summary)["status"], "wide", "{summary}");
    // either member alone leaves A1 different from A2, so the gate applies
    let (_, one) = screen_objects(&snapshot, env_object(ENV_Q), &["tt"]);
    assert_eq!(gate(&one)["status"], "applied", "{one}");
}

/// Condition 1: a queried pass with no surface environment (here `/[V]_`, built into the rule) keeps the query wide, whatever the other passes say.
#[test]
fn a_queried_stem_side_only_pass_next_to_a_gated_one_stays_marked() {
    let case = Case {
        name: "gate-stem-side-only",
        kind: "environment",
        id: g(ENV_AFTER_VOWEL),
        setup: |s| {
            push_entry(
                s,
                entry(
                    0x500,
                    "t",
                    "suffix",
                    &[ENV_BEFORE_D, ENV_AFTER_VOWEL],
                    false,
                    infl(0x500),
                ),
            )
        },
        // `t` followed a vowel; it now follows `d`
        edit: |s| set_environment(s, ENV_AFTER_VOWEL, "/d_"),
        words: &["dat", "da", "ddt"],
    };
    let (a, _) = check(&case, true);
    assert_eq!(gate(&a.summary)["status"], "wide", "{}", a.summary);
}

/// A circumfix half is wide under its own reason.
#[test]
fn a_queried_circumfix_pass_is_wide_as_a_circumfix() {
    let (_, summary) = screen_objects(
        &gate_snapshot(|s| {
            let mut e = entry(0x500, "t", "circumfix", &[], false, infl(0x500));
            e["allomorphs"] = json!([
                {"guid": g(0x501), "morphType": "prefix", "isAbstract": false,
                 "forms": [{"ws": "fx", "form": "t"}], "environments": [g(ENV_AFTER_VOWEL), g(ENV_BEFORE_D)]},
                {"guid": g(0x503), "morphType": "suffix", "isAbstract": false,
                 "forms": [{"ws": "fx", "form": "t"}], "environments": [g(ENV_BEFORE_D)]},
            ]);
            push_entry(s, e);
        }),
        env_object(ENV_AFTER_VOWEL),
        &["tdat"],
    );
    assert_eq!(gate(&summary)["status"], "wide", "{summary}");
    assert_eq!(gate(&summary)["reason"], "wide.circumfix", "{summary}");
}

const ENV_SHAPE: u32 = 0x43;
/// An environment no test word satisfies, so it is a second pass the allomorph keeps without licensing anything.
const ENV_NEVER: u32 = 0x44;

/// A pass the gate cannot refute stays marked even when the allomorph keeps another environment: a word that parses only through the queried pass must never answer `no`.
fn stays_marked_beside_an_unqueried_pass(case: Case) {
    let (a, _) = check(&case, true);
    assert_eq!(gate(&a.summary)["status"], "wide", "{}", a.summary);
}

/// A boundary literal cannot be written in an environment (`segment_phonemes_only` reads phonemes only), so the gate's boundary-literal shape is unreachable from a FieldWorks project: the environment does not resolve, the query is refused, and no word is narrowed.
#[test]
fn an_environment_with_a_boundary_literal_never_resolves_so_no_word_is_narrowed() {
    let (rows, summary) = screen_objects(
        &gate_snapshot(|s| {
            add_environment(s, ENV_NEVER, "/_ddd");
            add_environment(s, ENV_SHAPE, "/_+d");
            push_entry(
                s,
                entry(
                    0x500,
                    "t",
                    "suffix",
                    &[ENV_NEVER, ENV_SHAPE],
                    false,
                    infl(0x500),
                ),
            );
        }),
        env_object(ENV_SHAPE),
        &["dat", "datd", "dtd", "tt"],
    );
    assert_eq!(summary["queries"]["q"]["status"], "refused", "{summary}");
    assert_eq!(
        summary["queries"]["q"]["code"], "mark.reference-unresolved",
        "{summary}"
    );
    assert!(gate(&summary).is_null(), "{summary}");
    assert!((0..4).all(|i| cell(&rows, i) != "no"), "{rows:?}");
}

#[test]
fn a_queried_infix_pass_beside_an_unqueried_one_stays_marked() {
    stays_marked_beside_an_unqueried_pass(Case {
        name: "gate-infix",
        kind: "environment",
        id: g(ENV_SHAPE),
        setup: |s| {
            add_environment(s, ENV_NEVER, "/d_d");
            add_environment(s, ENV_SHAPE, "/d_a");
            let mut e = entry(0x500, "t", "infix", &[ENV_NEVER], false, infl(0x500));
            e["allomorphs"][0]["positions"] = json!([g(ENV_SHAPE)]);
            push_entry(s, e);
        },
        edit: |s| set_environment(s, ENV_SHAPE, "/a_a"),
        words: &["da", "dta", "dat", "tda", "dtat"],
    });
}

// The compound head side (#832): a compound-rule query keeps only the roots that can head the rule, so every edit that lets a root head it (or stops it) must still mark the word.

const SUFFIX_T: u32 = 0x300;
const PLURAL: u32 = 0x09;

/// An endocentric rule with the head on the right that needs category `0xc` of its head. The roots `ba` and `ka` (that category) and `na` (another); `defaults` are off.
fn head_setup(s: &mut Value) {
    s["morphology"]["partsOfSpeech"]
        .as_array_mut()
        .unwrap()
        .push(json!({"guid": g(OTHER_POS), "name": "Other", "abbreviation": "oth"}));
    for (n, form, pos) in [
        (0x500, "ba", 0xc),
        (0x510, "na", OTHER_POS),
        (0x520, "ka", 0xc),
    ] {
        push_entry(
            s,
            entry(n, form, "stem", &[], false, stem_in(n, Some(pos), None)),
        );
    }
    s["morphology"]["parserParameters"]["noDefaultCompounding"] = json!(true);
    s["morphology"]["compoundRules"] = json!([{
        "kind": "endocentric", "guid": g(ENDO_RULE), "name": "Endo", "disabled": false,
        "head_last": true, "left": {}, "right": {"partOfSpeech": g(0xc)}, "overriding": {},
    }]);
}

/// A derivational suffix `t` that turns the other category into the one the rule's head needs, so `na` + `t` is a head.
fn bridge_setup(s: &mut Value) {
    head_setup(s);
    push_entry(s, bridge_entry(None));
}

fn bridge_entry(from_features: Option<Value>) -> Value {
    let mut m = json!({"kind": "derivational", "guid": g(SUFFIX_T + 2), "from_part_of_speech": g(OTHER_POS),
                       "to_part_of_speech": g(0xc)});
    if let Some(f) = from_features {
        m["from_features"] = f;
    }
    entry(SUFFIX_T, "t", "suffix", &[], false, m)
}

fn head_case(
    name: &'static str,
    setup: fn(&mut Value),
    edit: fn(&mut Value),
    words: &'static [&'static str],
) -> Case {
    Case {
        name,
        kind: "compound-rule",
        id: g(ENDO_RULE),
        setup,
        edit,
        words,
    }
}

/// Only roots of the head category head the rule: `bana` (head `na`) has no compound parse and answers `no`, while `baka` and `naka` (any non-head) stay `maybe`.
#[test]
fn a_compound_query_leaves_out_words_whose_head_root_fails_the_rules_head_category() {
    let rows = baseline_answers(&head_case(
        "head-filter",
        head_setup,
        |_| {},
        &["baka", "naka", "bana"],
    ));
    assert_eq!(answer(&rows, "baka"), "maybe", "{rows:?}");
    assert_eq!(answer(&rows, "naka"), "maybe", "{rows:?}");
    assert_eq!(answer(&rows, "bana"), "no", "{rows:?}");
}

/// A root edited into the head category: `bana` gains its parse in the after run, where `na` heads the rule.
#[test]
fn editing_a_head_roots_category_marks_the_word_it_now_compounds_into() {
    check(
        &head_case(
            "edit-head-root-category",
            head_setup,
            |s| {
                for e in s["lexicon"]["entries"].as_array_mut().unwrap() {
                    if e["guid"] == json!(g(0x510)) {
                        e["msas"][0]["part_of_speech"] = json!(g(0xc));
                    }
                }
            },
            &["baka", "bana", "naka"],
        ),
        true,
    );
}

/// The rule's head requirement moves to the other category: `bana` gains a parse and `baka` loses it, each `maybe` in the run that has it.
#[test]
fn editing_a_compound_rules_head_category_marks_the_words_that_gain_and_lose() {
    check(
        &head_case(
            "edit-head-category",
            head_setup,
            |s| {
                s["morphology"]["compoundRules"][0]["right"] = json!({"partOfSpeech": g(OTHER_POS)})
            },
            &["baka", "bana", "naka"],
        ),
        true,
    );
}

/// A derivational suffix changes the category of the head before the rule applies, so `na` + `t` heads it: `banat` is `maybe` in the run that has the suffix.
#[test]
fn an_affix_that_bridges_to_the_head_category_keeps_its_root_in_the_restricted_lexicon() {
    let rows = baseline_answers(&head_case(
        "bridge",
        bridge_setup,
        |_| {},
        &["banat", "bana", "baka"],
    ));
    assert_eq!(answer(&rows, "banat"), "maybe", "{rows:?}");
    // the class is per root: `na` heads the rule only through `t`, but the screen does not track that
    assert_eq!(answer(&rows, "bana"), "maybe", "{rows:?}");
    check(
        &head_case(
            "delete-bridge",
            bridge_setup,
            |s| {
                s["lexicon"]["entries"]
                    .as_array_mut()
                    .unwrap()
                    .retain(|e| e["guid"] != json!(g(SUFFIX_T)));
            },
            &["banat", "bana", "baka"],
        ),
        true,
    );
}

fn number_value(value: u32) -> Value {
    json!({"values": [{"feature": g(NUMBER), "value": {"kind": "closed", "value": g(value)}}]})
}

/// The bridging suffix needs `Number=singular` of its stem and `na` carries `plural`, so `na` + `t` has no parse until the feature (and every reference to it) is deleted.
fn gated_bridge_setup(s: &mut Value) {
    head_setup(s);
    push_entry(s, bridge_entry(Some(number_value(SINGULAR))));
    for e in s["lexicon"]["entries"].as_array_mut().unwrap() {
        if e["guid"] == json!(g(0x510)) {
            e["msas"][0]["features"] = number_value(PLURAL);
        }
    }
}

fn delete_number(s: &mut Value) {
    s["featureSystems"]["morphosyntactic"]["closedFeatures"] = json!([]);
    for e in s["lexicon"]["entries"].as_array_mut().unwrap() {
        for m in e["msas"].as_array_mut().unwrap() {
            let m = m.as_object_mut().unwrap();
            m.remove("features");
            m.remove("from_features");
        }
    }
}

/// Deleting the feature a bridging affix requires frees `na`: `banat` gains its parse and the rule's query marks it in the after run.
#[test]
fn deleting_a_gate_feature_marks_the_word_the_freed_root_now_compounds_into() {
    check(
        &head_case(
            "gate-feature-delete",
            gated_bridge_setup,
            delete_number,
            &["banat", "baka", "bana"],
        ),
        true,
    );
}

/// Adding the requirement and the conflicting value takes `banat` away: the Baseline, whose `na` is unconstrained, marks it.
#[test]
fn adding_a_gate_feature_marks_the_word_it_takes_away() {
    check(
        &head_case(
            "gate-feature-add",
            bridge_setup,
            |s| {
                for e in s["lexicon"]["entries"].as_array_mut().unwrap() {
                    if e["guid"] == json!(g(SUFFIX_T)) {
                        e["msas"][0]["from_features"] = number_value(SINGULAR);
                    }
                    if e["guid"] == json!(g(0x510)) {
                        e["msas"][0]["features"] = number_value(PLURAL);
                    }
                }
            },
            &["banat", "baka", "bana"],
        ),
        true,
    );
}

/// One query naming the rule and a root: the rule's part runs on the restricted stack, the root's on the full one, and a word is `maybe` if either says so. `bana` has no compound parse, yet it uses root `na`.
#[test]
fn a_mixed_query_answers_maybe_when_the_non_compound_member_marks_the_word() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = base_snapshot(dir.path(), "compound-rule", "mixed");
    head_setup(&mut s);
    let words = ["baka", "bana", "ba"];
    let (rows, summary) = screen_objects(
        &s,
        json!([{"kind": "compound-rule", "id": g(ENDO_RULE)}, {"kind": "root", "id": g(0x510)}]),
        &words,
    );
    let q: Vec<&str> = rows.iter().map(|r| row_answer(r, "q")).collect();
    assert_eq!(q, ["maybe", "maybe", "no"], "{summary}");
    let (rows, _) = screen_objects(
        &s,
        json!([{"kind": "compound-rule", "id": g(ENDO_RULE)}]),
        &words,
    );
    let q: Vec<&str> = rows.iter().map(|r| row_answer(r, "q")).collect();
    assert_eq!(q, ["maybe", "no", "no"]);
}

/// The morpheme forms of every reading of one `parse` output line (`word<TAB>gloss|form+form;...`).
fn reading_forms(parse: &str) -> Vec<Vec<String>> {
    let Some((_, readings)) = parse.trim_end().split_once('\t') else {
        return Vec::new();
    };
    readings
        .split(';')
        .filter_map(|r| r.split_once('|'))
        .map(|(_, forms)| {
            forms
                .split('+')
                .map(|f| f.trim_start_matches('?').to_string())
                .collect()
        })
        .collect()
}

/// `true` when some reading of `parse` contains a morpheme with every one of `forms` (all forms in one reading).
fn uses_forms(parse: &str, forms: &[&str]) -> bool {
    reading_forms(parse)
        .iter()
        .any(|r| forms.iter().all(|f| r.iter().any(|m| m == f)))
}

fn parse_in(path: &Path, word: &str) -> String {
    let o = Command::new(BIN)
        .arg("parse")
        .arg(path)
        .arg(word)
        .arg("--guess=false")
        .output()
        .unwrap();
    assert!(o.status.success(), "parse {word}");
    String::from_utf8_lossy(&o.stdout).into_owned()
}

/// One mark kind (#1405): a word the marks answer `no` for must have no real HermitCrab reading that uses the marked object.
struct Soundness {
    name: &'static str,
    /// The base project the kind of grammar needs (`environment` is the plain one, `phon-rule` keeps the rule).
    setup: fn(&mut Value),
    /// The edit the object's mark must cover; `None` skips the changed-word check.
    edit: Option<fn(&mut Value)>,
    objects: Value,
    words: &'static [&'static str],
    /// Whether one `parse` line uses the marked object in the Baseline (`false`) or edited (`true`) grammar.
    uses: fn(&str, bool) -> bool,
}

/// Screens `snapshot` with the marks and parses every word: `no` must never meet a reading that uses the object. Returns the answers and the parses.
fn sound_on(case: &Soundness, after: bool, snapshot: &Value) -> (Vec<String>, Vec<String>) {
    let (rows, summary) = screen_objects(snapshot, case.objects.clone(), case.words);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("s.snapshot.json");
    std::fs::write(&path, snapshot.to_string()).unwrap();
    let parses: Vec<String> = case.words.iter().map(|w| parse_in(&path, w)).collect();
    let answers: Vec<String> = rows
        .iter()
        .map(|r| row_answer(r, "q").to_string())
        .collect();
    for (i, w) in case.words.iter().enumerate() {
        assert!(
            answers[i] != "no" || !(case.uses)(&parses[i], after),
            "{} (after={after}): `{w}` answers `no` yet its HC reading uses the marked object: {} / {}",
            case.name,
            parses[i].trim_end(),
            summary["queries"]["q"]
        );
    }
    (answers, parses)
}

fn soundness(case: &Soundness) {
    let dir = tempfile::tempdir().unwrap();
    let mut before = base_snapshot(dir.path(), "environment", case.name);
    (case.setup)(&mut before);
    let mut after = before.clone();
    if let Some(edit) = case.edit {
        edit(&mut after);
    }
    assert_keys_survive_named(case.name, &before);
    assert_keys_survive_named(case.name, &after);
    let (ans_b, par_b) = sound_on(case, false, &before);
    let (ans_a, par_a) = sound_on(case, true, &after);
    // not vacuous: some word uses the object and is marked
    let used = (0..case.words.len())
        .filter(|i| (case.uses)(&par_b[*i], false) || (case.uses)(&par_a[*i], true))
        .count();
    assert!(
        used > 0,
        "{}: no word's parse uses the object, so the case proves nothing: {par_b:?}",
        case.name
    );
    if case.edit.is_some() {
        let mut changed = 0;
        for i in 0..case.words.len() {
            if par_b[i] != par_a[i] {
                changed += 1;
                assert!(
                    ans_b[i] != "no" || ans_a[i] != "no",
                    "{}: `{}` parses {:?} before and {:?} after, yet both runs answer `no`",
                    case.name,
                    case.words[i],
                    par_b[i],
                    par_a[i]
                );
            }
        }
        assert!(changed > 0, "{}: the edit changes no parse", case.name);
    }
}

fn assert_keys_survive_named(name: &str, snapshot: &Value) {
    let typed: pg_snapshot::Snapshot = serde_json::from_value(snapshot.clone()).unwrap();
    assert_eq!(
        &serde_json::to_value(&typed).unwrap(),
        snapshot,
        "{name}: the snapshot has a key the snapshot types drop"
    );
}

const SUF_T: u32 = 0x300;
const SUF_M: u32 = 0x310;

/// Stem `ba` and two derivational suffixes `-ka` and `-ma`, both Verb to Verb, with an ad hoc prohibition on `-ka` beside `-ma` (`kind` is `morpheme` or `allomorph`).
fn adhoc_setup(s: &mut Value, kind: &str) {
    push_entry(s, entry(0x500, "ba", "stem", &[], false, stem(0x500)));
    for (n, form) in [(SUF_T, "ka"), (SUF_M, "ma")] {
        let mut e = entry(n, form, "suffix", &[], false, Value::Null);
        e["msas"] = json!([{"kind": "derivational", "guid": g(n + 2), "from_part_of_speech": g(0xc),
                             "to_part_of_speech": g(0xc)}]);
        push_entry(s, e);
    }
    let (primary, other) = if kind == "morpheme" {
        (g(SUF_T + 2), g(SUF_M + 2))
    } else {
        (g(SUF_T + 1), g(SUF_M + 1))
    };
    s["morphology"]["adhocProhibitions"] = json!([{
        "kind": kind, "guid": g(0x800), "disabled": false,
        "primary": primary, "others": [other], "adjacency": "anywhere",
    }]);
}

fn drop_adhoc(s: &mut Value) {
    s["morphology"]["adhocProhibitions"] = json!([]);
}

const ADHOC_WORDS: &[&str] = &["ba", "baka", "bama", "bakama", "bamaka", "da"];

#[test]
fn soundness_ad_hoc_morpheme_prohibition_marks_the_affix_msa() {
    soundness(&Soundness {
        name: "adhoc-morpheme",
        setup: |s| adhoc_setup(s, "morpheme"),
        edit: Some(drop_adhoc),
        objects: json!([{"kind": "affix", "id": g(SUF_T + 2)}]),
        words: ADHOC_WORDS,
        uses: |p, _| uses_forms(p, &["ka"]),
    });
}

#[test]
fn soundness_ad_hoc_morpheme_prohibition_marks_the_other_side_alone() {
    soundness(&Soundness {
        name: "adhoc-morpheme-other",
        setup: |s| adhoc_setup(s, "morpheme"),
        edit: Some(drop_adhoc),
        objects: json!([{"kind": "affix", "id": g(SUF_M + 2)}]),
        words: ADHOC_WORDS,
        uses: |p, _| uses_forms(p, &["ma"]),
    });
}

#[test]
fn soundness_ad_hoc_allomorph_prohibition_marks_the_affix_msa() {
    soundness(&Soundness {
        name: "adhoc-allomorph",
        setup: |s| adhoc_setup(s, "allomorph"),
        edit: Some(drop_adhoc),
        objects: json!([{"kind": "affix", "id": g(SUF_T + 2)}]),
        words: ADHOC_WORDS,
        uses: |p, _| uses_forms(p, &["ka"]),
    });
}

#[test]
fn soundness_stem_name_marks_the_entry_and_the_requiring_affix() {
    soundness(&Soundness {
        name: "stem-name",
        setup: stem_name_setup,
        edit: Some(drop_singular),
        objects: json!([{"kind": "root", "id": g(0x500)}, {"kind": "affix", "id": g(0x302)}]),
        words: &["ba", "baa", "da", "daa"],
        uses: |p, _| uses_forms(p, &["ba"]) || uses_forms(p, &["a"]),
    });
}

/// A suffix `t` that requires exception feature `F` of its stem; the stem `da` holds `F` and the stem `ba` does not.
fn mpr_holder_setup(s: &mut Value) {
    mpr_setup(s);
    push_entry(s, entry(0x500, "ba", "stem", &[], false, stem(0x500)));
    for m in s["lexicon"]["entries"][0]["msas"].as_array_mut().unwrap() {
        m["exception_features"] = json!([g(MPR)]);
    }
}

#[test]
fn soundness_exception_feature_marks_its_holders_and_testers() {
    soundness(&Soundness {
        name: "mpr",
        setup: mpr_holder_setup,
        edit: Some(|s| {
            for m in s["lexicon"]["entries"][0]["msas"].as_array_mut().unwrap() {
                m.as_object_mut().unwrap().remove("exception_features");
            }
        }),
        objects: json!([{"kind": "feature", "id": g(MPR)}]),
        words: &["ba", "bat", "da", "dat"],
        // only `t` still tests `F` once the stem `da` has lost it
        uses: |p, after| uses_forms(p, &["t"]) || (!after && uses_forms(p, &["da"])),
    });
}

const CLASS_P: u32 = 0x80;
const CLASS_C: u32 = 0x81;
const CLASS_D: u32 = 0x82;
const CLASS_Q: u32 = 0x83;

/// Classes `P` > `C` > `D` and a sibling `Q`; the stem `ba` is of class `D`, the stem `ga` has none, and the suffix `t` requires `P`, so `bat` parses through `D`'s ancestry.
fn class_chain_setup(s: &mut Value) {
    let class = |n: u32, children: Value| {
        let mut c = json!({"guid": g(n), "name": format!("c{n}"), "abbreviation": format!("c{n}")});
        if children != json!([]) {
            c["children"] = children;
        }
        c
    };
    s["morphology"]["partsOfSpeech"][0]["inflectionClasses"] = json!([
        class(
            CLASS_P,
            json!([class(CLASS_C, json!([class(CLASS_D, json!([]))]))])
        ),
        class(CLASS_Q, json!([])),
    ]);
    let mut stem_ba = entry(0x500, "ba", "stem", &[], false, stem(0x500));
    stem_ba["msas"][0]["inflection_class"] = json!(g(CLASS_D));
    push_entry(s, stem_ba);
    push_entry(s, entry(0x510, "ga", "stem", &[], false, stem(0x510)));
    let mut e = entry(SUF_T, "t", "suffix", &[], false, Value::Null);
    e["msas"] = json!([{"kind": "derivational", "guid": g(SUF_T + 2), "from_part_of_speech": g(0xc),
                         "to_part_of_speech": g(0xc), "from_inflection_class": g(CLASS_P)}]);
    push_entry(s, e);
}

/// Moves `C` (and with it `D`) from under `P` to under `Q`.
fn reparent_c(s: &mut Value) {
    let classes = s["morphology"]["partsOfSpeech"][0]["inflectionClasses"]
        .as_array_mut()
        .unwrap();
    let c = classes[0]["children"].as_array_mut().unwrap().remove(0);
    classes[0].as_object_mut().unwrap().remove("children");
    classes[1]["children"] = json!([c]);
}

const CLASS_WORDS: &[&str] = &["ba", "bat", "ga", "gat", "bata"];

fn class_uses(p: &str) -> bool {
    uses_forms(p, &["ba"]) || uses_forms(p, &["t"])
}

/// The class and every descendant, as the answer to #1405 prescribes.
#[test]
fn soundness_inflection_class_marks_the_class_and_its_descendants_across_a_reparent() {
    soundness(&Soundness {
        name: "class-reparent",
        setup: class_chain_setup,
        edit: Some(reparent_c),
        objects: json!([{"kind": "feature", "id": g(CLASS_C)}, {"kind": "feature", "id": g(CLASS_D)}]),
        words: CLASS_WORDS,
        uses: |p, _| class_uses(p),
    });
}

/// An affix names the ancestor `P`, so its holder is the affix; a stem of a descendant carries only its own bit and needs its own mark.
#[test]
fn soundness_inflection_class_ancestor_mark_covers_the_affix_that_names_it() {
    soundness(&Soundness {
        name: "class-ancestor",
        setup: class_chain_setup,
        edit: None,
        objects: json!([{"kind": "feature", "id": g(CLASS_P)}]),
        words: CLASS_WORDS,
        // the stem `ba` holds only `D`'s own bit, so `P` alone marks the affix that names it and not the stem
        uses: |p, _| uses_forms(p, &["t"]),
    });
}

/// Suffix `t` of Verb stems only (from POS Verb); `na` is a stem of another category, so `nat` has no parse until the requirement widens.
fn required_pos_setup(s: &mut Value) {
    nonhead_setup(s);
    let mut e = entry(SUF_T, "t", "suffix", &[], false, Value::Null);
    e["msas"] = json!([{"kind": "derivational", "guid": g(SUF_T + 2), "from_part_of_speech": g(0xc),
                         "to_part_of_speech": g(0xc)}]);
    push_entry(s, e);
}

#[test]
fn soundness_required_pos_of_an_affix_marks_the_affix() {
    soundness(&Soundness {
        name: "required-pos-affix",
        setup: required_pos_setup,
        edit: Some(|s| {
            let msa = &mut s["lexicon"]["entries"]
                .as_array_mut()
                .unwrap()
                .last_mut()
                .unwrap()["msas"][0];
            msa["from_part_of_speech"] = json!(g(OTHER_POS));
        }),
        objects: json!([{"kind": "affix", "id": g(SUF_T + 2)}]),
        words: &["ba", "bat", "na", "nat", "kat"],
        uses: |p, _| uses_forms(p, &["t"]),
    });
}

#[test]
fn soundness_compound_non_head_pos_marks_the_compound_rule() {
    soundness(&Soundness {
        name: "compound-nonhead-pos",
        setup: nonhead_setup,
        edit: Some(|s| left_of_rule(s)["partOfSpeech"] = json!(g(OTHER_POS))),
        objects: json!([{"kind": "compound-rule", "id": g(ENDO_RULE)}]),
        words: NONHEAD_WORDS,
        uses: |p, _| reading_forms(p).iter().any(|r| r.len() >= 2),
    });
}

mod template_category_mutations {
    use pg_snapshot::feature::FeatureSystems;
    use pg_snapshot::lexicon::{Allomorph, LexEntry, Lexicon, Msa, Sense};
    use pg_snapshot::morphology::{AffixSlot, AffixTemplate, MorphType, Morphology, PartOfSpeech};
    use pg_snapshot::phonology::{BoundaryMarker, Phoneme, Phonology};
    use pg_snapshot::project::Project;
    use pg_snapshot::{Snapshot, WsForm};
    use serde_json::{json, Value};
    use std::path::Path;
    use std::process::Command;

    use super::{row_answer, BIN};

    const POS_N: &str = "00000000-0000-0000-0000-000000000010";
    const POS_V: &str = "00000000-0000-0000-0000-000000000020";
    const POS_TV: &str = "00000000-0000-0000-0000-000000000021";
    const SLOT_N: &str = "00000000-0000-0000-0000-000000000030";
    const SLOT_V: &str = "00000000-0000-0000-0000-000000000040";
    const TMPL_N: &str = "00000000-0000-0000-0000-000000000050";
    const TMPL_V: &str = "00000000-0000-0000-0000-000000000060";

    fn ws(form: &str) -> WsForm {
        WsForm {
            ws: "sen".to_string(),
            form: form.to_string(),
        }
    }

    fn phoneme(rep: &str) -> Phoneme {
        Phoneme {
            guid: format!("00000000-0000-0000-0000-ph00000000{rep}"),
            name: rep.to_string(),
            representations: vec![ws(rep)],
            features: None,
            basic_ipa_symbol: None,
        }
    }

    fn allomorph(guid: &str, morph_type: MorphType, form: &str) -> Allomorph {
        Allomorph {
            guid: guid.to_string(),
            morph_type,
            is_abstract: false,
            forms: vec![ws(form)],
            environments: Vec::new(),
            positions: Vec::new(),
            stem_name: None,
            inflection_classes: Vec::new(),
            ms_env_features: None,
            ms_env_part_of_speech: None,
            process: None,
        }
    }

    fn stem(guid: &str, pos: &str, form: &str) -> LexEntry {
        let msa = format!("{guid}-msa");
        LexEntry {
            guid: guid.to_string(),
            citation_form: vec![ws(form)],
            lexeme_morph_type: MorphType::Stem,
            allomorphs: vec![allomorph(&format!("{guid}-allo"), MorphType::Stem, form)],
            msas: vec![Msa::Stem {
                guid: msa.clone(),
                part_of_speech: Some(pos.to_string()),
                inflection_class: None,
                features: None,
                exception_features: Vec::new(),
                from_parts_of_speech: Vec::new(),
                slots: Vec::new(),
            }],
            senses: vec![Sense {
                guid: format!("{guid}-sense"),
                gloss: vec![WsForm {
                    ws: "en".to_string(),
                    form: guid.to_string(),
                }],
                definition: Vec::new(),
                msa: Some(msa),
            }],
            entry_refs: Vec::new(),
        }
    }

    fn infl(guid: &str, pos: &str, slot: &str, form: &str) -> LexEntry {
        let msa = format!("{guid}-msa");
        LexEntry {
            guid: guid.to_string(),
            citation_form: vec![ws(form)],
            lexeme_morph_type: MorphType::Suffix,
            allomorphs: vec![allomorph(&format!("{guid}-allo"), MorphType::Suffix, form)],
            msas: vec![Msa::Inflectional {
                guid: msa.clone(),
                part_of_speech: Some(pos.to_string()),
                slots: vec![slot.to_string()],
                features: None,
                exception_features: Vec::new(),
            }],
            senses: vec![Sense {
                guid: format!("{guid}-sense"),
                gloss: vec![WsForm {
                    ws: "en".to_string(),
                    form: guid.to_string(),
                }],
                definition: Vec::new(),
                msa: Some(msa),
            }],
            entry_refs: Vec::new(),
        }
    }

    fn deriv(guid: &str, from_pos: &str, to_pos: &str, form: &str) -> LexEntry {
        let msa = format!("{guid}-msa");
        LexEntry {
            guid: guid.to_string(),
            citation_form: vec![ws(form)],
            lexeme_morph_type: MorphType::Suffix,
            allomorphs: vec![allomorph(&format!("{guid}-allo"), MorphType::Suffix, form)],
            msas: vec![Msa::Derivational {
                guid: msa.clone(),
                from_part_of_speech: Some(from_pos.to_string()),
                to_part_of_speech: Some(to_pos.to_string()),
                from_inflection_class: None,
                to_inflection_class: None,
                from_stem_name: None,
                from_features: None,
                to_features: None,
                from_exception_features: Vec::new(),
                to_exception_features: Vec::new(),
            }],
            senses: vec![Sense {
                guid: format!("{guid}-sense"),
                gloss: vec![WsForm {
                    ws: "en".to_string(),
                    form: guid.to_string(),
                }],
                definition: Vec::new(),
                msa: Some(msa),
            }],
            entry_refs: Vec::new(),
        }
    }

    fn pos(guid: &str, name: &str, children: Vec<PartOfSpeech>) -> PartOfSpeech {
        PartOfSpeech {
            guid: guid.to_string(),
            name: name.to_string(),
            abbreviation: name.to_string(),
            children,
            inflection_classes: Vec::new(),
            default_inflection_class: None,
            inflectable_features: Vec::new(),
            stem_names: Vec::new(),
            affix_slots: Vec::new(),
            catalog_source_id: None,
            affix_templates: Vec::new(),
        }
    }

    fn base_snapshot() -> Snapshot {
        let mut noun = pos(POS_N, "N", Vec::new());
        noun.affix_slots.push(AffixSlot {
            guid: SLOT_N.to_string(),
            name: "NPl".to_string(),
            optional: false,
        });
        noun.affix_templates.push(AffixTemplate {
            guid: TMPL_N.to_string(),
            name: "TN".to_string(),
            disabled: false,
            prefix_slots: Vec::new(),
            suffix_slots: vec![SLOT_N.to_string()],
            is_final: true,
        });

        let tv = pos(POS_TV, "TV", Vec::new());
        let mut verb = pos(POS_V, "V", vec![tv]);
        verb.affix_slots.push(AffixSlot {
            guid: SLOT_V.to_string(),
            name: "VT".to_string(),
            optional: false,
        });
        verb.affix_templates.push(AffixTemplate {
            guid: TMPL_V.to_string(),
            name: "TV".to_string(),
            disabled: false,
            prefix_slots: Vec::new(),
            suffix_slots: vec![SLOT_V.to_string()],
            is_final: true,
        });

        let mut morphology = Morphology {
            parts_of_speech: vec![noun, verb],
            ..Morphology::default()
        };
        morphology.parser_parameters.no_default_compounding = true;

        let entries = vec![
            stem("11111111-0000-0000-0000-000000000001", POS_N, "kuma"),
            stem("11111111-0000-0000-0000-000000000002", POS_V, "pala"),
            stem("11111111-0000-0000-0000-000000000003", POS_TV, "taka"),
            infl("22222222-0000-0000-0000-000000000001", POS_N, SLOT_N, "ta"),
            infl("22222222-0000-0000-0000-000000000002", POS_V, SLOT_V, "va"),
            deriv("33333333-0000-0000-0000-000000000001", POS_N, POS_V, "ze"),
            deriv("33333333-0000-0000-0000-000000000002", POS_V, POS_N, "su"),
        ];

        Snapshot::new(
            Project {
                name: "MutationTest".to_string(),
                vernacular_writing_systems: vec!["sen".to_string()],
                analysis_writing_systems: vec!["en".to_string()],
                exemplar_characters: Vec::new(),
                writing_systems: Vec::new(),
            },
            FeatureSystems::default(),
            Phonology {
                phonemes: ["k", "u", "m", "a", "p", "l", "t", "v", "z", "e", "s"]
                    .into_iter()
                    .map(phoneme)
                    .collect(),
                boundary_markers: vec![BoundaryMarker {
                    guid: "bd-plus".to_string(),
                    name: "+".to_string(),
                    representations: vec![ws("+")],
                }],
                ..Phonology::default()
            },
            morphology,
            Lexicon {
                msa_equality: None,
                homograph_numbers: Default::default(),
                missing_lexeme_forms: Default::default(),
                entries,
            },
        )
    }

    struct CliRun {
        rows: Vec<Value>,
        summary: Value,
        parses: Vec<String>,
    }

    fn run_cli(
        dir: &Path,
        label: &str,
        snapshot: &Snapshot,
        kind: &str,
        id: &str,
        words: &[&str],
    ) -> CliRun {
        let snap_path = dir.join(format!("{label}.snapshot.json"));
        std::fs::write(&snap_path, serde_json::to_string(snapshot).unwrap()).unwrap();
        let words_path = dir.join("words.tsv");
        std::fs::write(&words_path, words.join("\n") + "\n").unwrap();
        let queries_path = dir.join("queries.json");
        std::fs::write(
            &queries_path,
            json!({
                "schema": "pangloss.screen-queries",
                "schemaVersion": 1,
                "queries": [{"name": "q", "objects": [{"kind": kind, "id": id, "mayBeAbsent": true}]}]
            })
            .to_string(),
        )
        .unwrap();
        let rows_path = dir.join(format!("{label}.rows.jsonl"));
        let summary_path = dir.join(format!("{label}.summary.json"));
        let o = Command::new(BIN)
            .arg("screen")
            .arg(&snap_path)
            .arg(&words_path)
            .arg("--out")
            .arg(&rows_path)
            .arg("--summary-out")
            .arg(&summary_path)
            .arg("--query")
            .arg(&queries_path)
            .output()
            .unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        let summary: Value =
            serde_json::from_str(&std::fs::read_to_string(&summary_path).unwrap()).unwrap();
        let rows = std::fs::read_to_string(&rows_path)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        let parses = words
            .iter()
            .map(|w| {
                let p = Command::new(BIN)
                    .arg("parse")
                    .arg(&snap_path)
                    .arg(w)
                    .arg("--guess=false")
                    .output()
                    .unwrap();
                assert!(p.status.success(), "parse {w}");
                String::from_utf8_lossy(&p.stdout).into_owned()
            })
            .collect();
        CliRun {
            rows,
            summary,
            parses,
        }
    }

    fn check_mutation(
        name: &str,
        before: &Snapshot,
        after: &Snapshot,
        kind: &str,
        id: &str,
        words: &[&str],
    ) -> (CliRun, CliRun) {
        let dir = tempfile::tempdir().unwrap();
        let rb = run_cli(dir.path(), "before", before, kind, id, words);
        let ra = run_cli(dir.path(), "after", after, kind, id, words);
        assert_eq!(rb.summary["queriesRefused"], 0, "{name}: {:?}", rb.summary);
        assert_eq!(ra.summary["queriesRefused"], 0, "{name}: {:?}", ra.summary);
        let mut changed = 0usize;
        for (i, &w) in words.iter().enumerate() {
            if rb.parses[i] != ra.parses[i] {
                changed += 1;
                let ab = row_answer(&rb.rows[i], "q");
                let aa = row_answer(&ra.rows[i], "q");
                assert!(
                    ab != "no" || aa != "no",
                    "{name}: `{w}` parse changed ({:?} -> {:?}) but query answered ({ab}, {aa})",
                    rb.parses[i],
                    ra.parses[i]
                );
            }
        }
        assert!(changed > 0, "{name}: mutation changed no parses");
        (rb, ra)
    }

    #[test]
    fn cli_template_disabled_and_final_mutations_are_sound() {
        let words = &[
            "kuma",
            "kumata",
            "kumazeva",
            "palava",
            "palasu",
            "palavasuta",
        ];
        let before = base_snapshot();

        let mut after_disabled = base_snapshot();
        after_disabled.morphology.parts_of_speech[0].affix_templates[0].disabled = true;
        let (rb, _) = check_mutation(
            "template-disabled",
            &before,
            &after_disabled,
            "template",
            TMPL_N,
            words,
        );
        assert_eq!(
            row_answer(&rb.rows[3], "q"),
            "no",
            "unrelated verb `palava` is `no`"
        );

        let mut final_before = base_snapshot();
        final_before.morphology.parts_of_speech[1].affix_slots[0].optional = true;
        let mut final_after = final_before.clone();
        final_after.morphology.parts_of_speech[1].affix_templates[0].is_final = false;
        let (rb, _) = check_mutation(
            "template-final",
            &final_before,
            &final_after,
            "template",
            TMPL_V,
            words,
        );
        assert_eq!(
            row_answer(&rb.rows[1], "q"),
            "no",
            "unrelated noun `kumata` is `no`"
        );
    }

    #[test]
    fn cli_slot_optional_and_membership_mutations_are_sound() {
        let words = &["kuma", "kumata", "palava", "kumazeva"];
        let before = base_snapshot();

        let mut after_opt = base_snapshot();
        after_opt.morphology.parts_of_speech[0].affix_slots[0].optional = true;
        let (rb, _) = check_mutation("slot-optional", &before, &after_opt, "slot", SLOT_N, words);
        assert_eq!(
            row_answer(&rb.rows[2], "q"),
            "no",
            "unrelated verb `palava` is `no`"
        );

        let mut after_removed = base_snapshot();
        after_removed.morphology.parts_of_speech[0].affix_templates[0]
            .suffix_slots
            .clear();
        check_mutation(
            "slot-removed",
            &before,
            &after_removed,
            "slot",
            SLOT_N,
            words,
        );
    }

    #[test]
    fn cli_category_move_to_owner_mutation_is_sound() {
        let words = &["takava", "takata", "palava", "kumata"];
        let before = base_snapshot();
        let mut after = base_snapshot();
        let tv = after.morphology.parts_of_speech[1]
            .children
            .pop()
            .expect("POS_TV");
        after.morphology.parts_of_speech[0].children.push(tv);

        for kind in ["category", "part-of-speech"] {
            let (rb, ra) = check_mutation("move-to-owner", &before, &after, kind, POS_TV, words);
            assert_eq!(
                row_answer(&rb.rows[2], "q"),
                "no",
                "unrelated `palava` is `no`"
            );
            assert_eq!(
                row_answer(&rb.rows[3], "q"),
                "no",
                "unrelated `kumata` is `no`"
            );
            assert_eq!(
                row_answer(&ra.rows[2], "q"),
                "no",
                "unrelated `palava` is `no`"
            );
            assert_eq!(
                row_answer(&ra.rows[3], "q"),
                "no",
                "unrelated `kumata` is `no`"
            );
        }
    }
}
