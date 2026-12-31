//! `splitOfListedEntry` (#2120): a compound reading that only splits a listed stem names that entry, and no reading is added or removed (synthetic grammar).

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use serde_json::{json, Value};

use pg_snapshot::feature::{ClosedFeature, FeatureStructure, FeatureValue, FeatureValueKind};
use pg_snapshot::feature::{FeatureSystem, FeatureValueSymbol};
use pg_snapshot::lexicon::{Allomorph, LexEntry, Lexicon, Msa, Sense};
use pg_snapshot::morphology::{
    AffixSlot, AffixTemplate, CompoundConstituentRequirement, CompoundOutcome, CompoundRule,
    ExceptionFeature, MorphType, Morphology, PartOfSpeech,
};
use pg_snapshot::phonology::{BoundaryMarker, Phoneme, Phonology};
use pg_snapshot::project::Project;
use pg_snapshot::{FeatureSystems, Snapshot, WsForm};

const BIN: &str = env!("CARGO_BIN_EXE_pangloss");
const FIELD: &str = "splitOfListedEntry";

/// A canonical GUID made from a short name; projection refuses any other identity.
fn guid(name: &str) -> String {
    let mut hex: String = name.bytes().map(|b| format!("{b:02x}")).collect();
    assert!(hex.len() <= 32, "{name} is too long for a GUID");
    hex.extend(std::iter::repeat_n('0', 32 - hex.len()));
    format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    )
}

fn ws(form: &str) -> WsForm {
    WsForm {
        ws: "sen".to_string(),
        form: form.to_string(),
    }
}

fn entry(name: &str, form: &str, morph_type: MorphType, msa: Msa) -> LexEntry {
    let msa_guid = guid(&format!("m{name}"));
    LexEntry {
        guid: guid(&format!("e{name}")),
        citation_form: vec![ws(form)],
        lexeme_morph_type: morph_type,
        allomorphs: vec![Allomorph {
            guid: guid(&format!("a{name}")),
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
        }],
        msas: vec![msa],
        senses: vec![Sense {
            guid: guid(&format!("s{name}")),
            gloss: vec![WsForm {
                ws: "en".to_string(),
                form: name.to_string(),
            }],
            definition: Vec::new(),
            msa: Some(msa_guid),
        }],
        entry_refs: Vec::new(),
    }
}

fn excepted(mut entry: LexEntry) -> LexEntry {
    let Msa::Stem {
        exception_features, ..
    } = &mut entry.msas[0]
    else {
        panic!("not a stem");
    };
    exception_features.push(guid("exc"));
    entry
}

fn stem(name: &str, form: &str, pos: &str, marked_feature: bool) -> LexEntry {
    let features = marked_feature.then(|| FeatureStructure {
        values: vec![FeatureValue {
            feature: guid("feat"),
            value: FeatureValueKind::Closed { value: guid("val") },
        }],
    });
    entry(
        name,
        form,
        MorphType::Stem,
        Msa::Stem {
            guid: guid(&format!("m{name}")),
            part_of_speech: Some(guid(pos)),
            inflection_class: None,
            features,
            exception_features: Vec::new(),
            from_parts_of_speech: Vec::new(),
            slots: Vec::new(),
        },
    )
}

fn part_of_speech(name: &str, slot: Option<&str>) -> PartOfSpeech {
    PartOfSpeech {
        guid: guid(name),
        name: name.to_string(),
        abbreviation: name.to_string(),
        children: Vec::new(),
        inflection_classes: Vec::new(),
        default_inflection_class: None,
        inflectable_features: Vec::new(),
        stem_names: Vec::new(),
        affix_slots: slot
            .map(|s| AffixSlot {
                guid: guid(s),
                name: s.to_string(),
                optional: true,
            })
            .into_iter()
            .collect(),
        catalog_source_id: None,
        affix_templates: slot
            .map(|s| AffixTemplate {
                guid: guid("tmpl"),
                name: "T".to_string(),
                disabled: false,
                prefix_slots: Vec::new(),
                suffix_slots: vec![guid(s)],
                is_final: true,
            })
            .into_iter()
            .collect(),
    }
}

/// Verb stems and suffix -u, plus listed wholes that match their parts, differ from them, or are homographs.
fn snapshot() -> Snapshot {
    let segments = ["k", "t", "m", "a", "o", "u"];
    let phonology = Phonology {
        phonemes: segments
            .iter()
            .map(|p| Phoneme {
                guid: guid(&format!("ph{p}")),
                name: p.to_string(),
                representations: vec![ws(p)],
                features: None,
                basic_ipa_symbol: None,
            })
            .collect(),
        boundary_markers: vec![BoundaryMarker {
            guid: guid("plus"),
            name: "+".to_string(),
            representations: vec![ws("+")],
        }],
        ..Phonology::default()
    };
    let mut morphology = Morphology {
        parts_of_speech: vec![
            part_of_speech("verb", Some("slot")),
            part_of_speech("noun", None),
        ],
        exception_features: vec![ExceptionFeature {
            guid: guid("exc"),
            name: "exc".to_string(),
            abbreviation: "exc".to_string(),
        }],
        ..Morphology::default()
    };
    morphology.compound_rules.push(CompoundRule::Endocentric {
        guid: guid("crule"),
        name: "VV".to_string(),
        disabled: false,
        head_last: true,
        left: CompoundConstituentRequirement::default(),
        right: CompoundConstituentRequirement::default(),
        overriding: CompoundOutcome::default(),
    });
    let features = FeatureSystems {
        morphosyntactic: FeatureSystem {
            closed_features: vec![ClosedFeature {
                guid: guid("feat"),
                name: "f".to_string(),
                abbreviation: "f".to_string(),
                catalog_source_id: None,
                gloss_abbreviation: String::new(),
                values: vec![FeatureValueSymbol {
                    guid: guid("val"),
                    name: "v".to_string(),
                    abbreviation: "v".to_string(),
                    catalog_source_id: None,
                    gloss_abbreviation: String::new(),
                }],
            }],
            ..FeatureSystem::default()
        },
        ..FeatureSystems::default()
    };
    let suffix = entry(
        "sfx",
        "u",
        MorphType::Suffix,
        Msa::Inflectional {
            guid: guid("msfx"),
            part_of_speech: Some(guid("verb")),
            slots: vec![guid("slot")],
            features: None,
            exception_features: Vec::new(),
        },
    );
    Snapshot::new(
        Project {
            name: "Test".to_string(),
            vernacular_writing_systems: vec!["sen".to_string()],
            analysis_writing_systems: vec!["en".to_string()],
            exemplar_characters: Vec::new(),
            writing_systems: Vec::new(),
        },
        features,
        phonology,
        morphology,
        Lexicon {
            msa_equality: None,
            homograph_numbers: Default::default(),
            missing_lexeme_forms: Default::default(),
            entries: vec![
                stem("kat", "kat", "verb", false),
                stem("ma", "ma", "verb", false),
                stem("ko", "ko", "verb", false),
                stem("ka", "ka", "verb", false),
                stem("u", "u", "verb", false),
                stem("katma", "katma", "verb", false),
                stem("koma", "koma", "noun", false),
                stem("mako", "mako", "verb", true),
                stem("maka2", "maka", "verb", false),
                stem("maka1", "maka", "verb", false),
                excepted(stem("tako", "tako", "verb", false)),
                stem("ta", "ta", "verb", false),
                stem("komau", "komau", "verb", false),
                suffix,
            ],
        },
    )
}

const WORDS: [&str; 9] = [
    "katma", "katmau", "koma", "mako", "katu", "kokat", "maka", "tako", "komau",
];

fn run(args: &[&std::ffi::OsStr], stdin: &str) -> String {
    let mut child = Command::new(BIN)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(stdin.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

fn json_lines(text: &str) -> Vec<Value> {
    text.lines()
        .filter(|l| !l.is_empty())
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

fn batch(dir: &Path, grammar: &Path, extra: &[&str]) -> Vec<Value> {
    let words = dir.join("words.txt");
    std::fs::write(&words, WORDS.join("\n")).unwrap();
    let analyses = dir.join("analyses.jsonl");
    let mut args = vec![
        "batch".into(),
        grammar.as_os_str().to_owned(),
        words.into_os_string(),
        "--out".into(),
        dir.join("out.tsv").into_os_string(),
        "--analyses".into(),
        analyses.clone().into_os_string(),
    ];
    args.extend(extra.iter().map(std::ffi::OsString::from));
    run(&args.iter().map(|a| a.as_os_str()).collect::<Vec<_>>(), "");
    json_lines(&std::fs::read_to_string(analyses).unwrap())
}

/// Each reading as its morph MSAs and its mark, in reply order.
fn marks_of(analyses: &Value, morphs: &str) -> Vec<(Vec<String>, Option<String>)> {
    analyses
        .as_array()
        .unwrap_or_else(|| panic!("no readings: {analyses}"))
        .iter()
        .map(|reading| {
            let msas = reading[morphs]
                .as_array()
                .unwrap()
                .iter()
                .map(|m| {
                    let id = m["msa"].as_str().or_else(|| m["msa"]["id"].as_str());
                    id.unwrap_or_else(|| panic!("no msa: {m}")).to_string()
                })
                .collect();
            let mark = reading.get(FIELD).map(|v| v.as_str().unwrap().to_string());
            (msas, mark)
        })
        .collect()
}

/// The marked readings of one word as `(morph names, entry name)`, after checking every reading is there.
fn marked(row: &[(Vec<String>, Option<String>)]) -> Vec<(Vec<String>, String)> {
    row.iter()
        .filter_map(|(msas, mark)| mark.as_ref().map(|m| (msas.clone(), m.clone())))
        .collect()
}

fn sorted<T: Ord>(mut items: Vec<T>) -> Vec<T> {
    items.sort();
    items
}

fn msas(names: &[&str]) -> Vec<String> {
    names.iter().map(|n| guid(&format!("m{n}"))).collect()
}

fn mark(parts: &[&str], listed: &str) -> (Vec<String>, String) {
    (msas(parts), guid(&format!("e{listed}")))
}

#[test]
fn a_compound_that_splits_a_listed_stem_is_marked_in_every_reply() {
    let dir = tempfile::tempdir().unwrap();
    let grammar = dir.path().join("grammar.json");
    std::fs::write(&grammar, snapshot().to_json()).unwrap();

    let rows = batch(dir.path(), &grammar, &[]);
    let of = |word: &str| {
        let row = rows.iter().find(|r| r["word"] == word).unwrap();
        marks_of(&row["analyses"], "morphs")
    };
    for word in WORDS {
        assert!(
            of(word).len() >= 2 || word == "kokat",
            "{word}: {:?}",
            of(word)
        );
    }
    assert_eq!(marked(&of("katma")), [mark(&["kat", "ma"], "katma")]);
    assert_eq!(
        marked(&of("katmau")),
        [mark(&["kat", "ma", "sfx"], "katma")]
    );
    assert_eq!(marked(&of("koma")), [], "the listed stem is a noun");
    assert_eq!(marked(&of("mako")), [], "the listed stem has a feature");
    assert_eq!(marked(&of("katu")), [], "a suffixed stem is not a compound");
    assert!(of("kokat").iter().any(|(m, _)| *m == msas(&["ko", "kat"])));
    assert_eq!(marked(&of("kokat")), [], "nothing lists kokat");
    let smaller = std::cmp::min("maka1", "maka2");
    assert_eq!(marked(&of("maka")), [mark(&["ma", "ka"], smaller)]);
    assert!(of("tako").iter().any(|(m, _)| *m == msas(&["ta", "ko"])));
    assert_eq!(
        marked(&of("tako")),
        [],
        "the listed stem has an exception feature"
    );
    assert!(of("komau")
        .iter()
        .any(|(m, _)| *m == msas(&["ko", "ma", "sfx"])));
    assert_eq!(
        marked(&of("komau")),
        [mark(&["koma", "u"], "komau")],
        "the listed whole has no suffix, so ko+ma+sfx does not split it"
    );

    let marks = |rows: &[Value]| {
        rows.iter()
            .map(|row| {
                row["analyses"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|r| r.get(FIELD).cloned())
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>()
    };
    let facts = batch(dir.path(), &grammar, &["--analysis-facts"]);
    assert!(
        facts[0]["analyses"][0]["facts"]["pos"].is_object(),
        "{}",
        facts[0]
    );
    assert_eq!(marks(&rows), marks(&facts));

    let query_fields = batch(dir.path(), &grammar, &["--query-fields"]);
    assert_eq!(marks(&rows), marks(&query_fields));

    let mut requests = String::new();
    for word in WORDS {
        for (kind, flag) in [("plain", "analyses"), ("trace", "traceDetails")] {
            let mut request = json!({"id": format!("{kind}-{word}"), "op": "parse", "word": word});
            request[flag] = json!(true);
            requests.push_str(&format!("{request}\n"));
        }
    }
    let query = json!({
        "id": "qw", "op": "queryWords", "words": WORDS, "includeAnalyses": true,
        "query": {"version": "motif.query.v2", "from": "wordforms",
                  "where": {"or": [{"morph": "kat"}, {"morph": "ma"}, {"morph": "ko"}]}},
    });
    requests.push_str(&format!("{query}\n"));
    let replies = json_lines(&run(
        &["serve".as_ref(), "--project".as_ref(), grammar.as_os_str()],
        &requests,
    ));
    assert!(
        replies[0]["capabilities"]
            .as_array()
            .unwrap()
            .contains(&json!("compoundSplitMarks")),
        "{}",
        replies[0]["capabilities"]
    );
    let reply = |id: &str| replies.iter().find(|r| r["id"] == id).unwrap();
    for word in WORDS {
        let expected = of(word);
        let plain = reply(&format!("plain-{word}"));
        assert_eq!(marks_of(&plain["analyses"], "morphs"), expected, "{word}");
        let trace = &reply(&format!("trace-{word}"))["result"]["result"]["analyses"];
        // A traced parse finds the same readings in its own order.
        assert_eq!(
            sorted(marks_of(trace, "morphs")),
            sorted(expected),
            "{word} traced"
        );
    }
    let queried = reply("qw")["rows"].as_array().unwrap();
    let mut checked = 0;
    for row in queried.iter().filter(|r| r["answer"] == "used") {
        let word = row["wordform"].as_str().unwrap();
        assert_eq!(
            marks_of(&row["analyses"], "morphs"),
            of(word),
            "{word} queried"
        );
        checked += 1;
    }
    assert!(checked >= 4, "{}", reply("qw"));
}

#[test]
fn describe_names_the_field_and_the_ready_capability() {
    let describe: Value = serde_json::from_str(&run(&["--describe".as_ref()], "")).unwrap();
    let mark = &describe["interfaces"]["compoundSplitMark"];
    assert_eq!(mark["field"], FIELD);
    assert_eq!(mark["readyCapability"], "compoundSplitMarks");
}
