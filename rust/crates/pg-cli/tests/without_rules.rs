//! `--without` on grammar rules (#397): a phonological rule, compound rule, affix template or ad hoc prohibition left out parses exactly as a grammar with that rule deleted from the snapshot; other objects are refused with their kind (synthetic grammar).

use std::path::Path;
use std::process::{Command, Output};

use serde_json::Value;

const BIN: &str = env!("CARGO_BIN_EXE_pangloss");

use pg_snapshot::lexicon::{Allomorph, LexEntry, Lexicon, Msa, Sense};
use pg_snapshot::morphology::{
    AdhocProhibition, Adjacency, AffixSlot, AffixTemplate, CompoundConstituentRequirement,
    CompoundOutcome, CompoundRule, MorphType, Morphology, PartOfSpeech,
};
use pg_snapshot::phonology::{
    BoundaryMarker, PhonContext, Phoneme, PhonologicalRule, Phonology, RewriteRhs, RewriteRule,
    RuleDirection,
};
use pg_snapshot::project::Project;
use pg_snapshot::{FeatureSystems, Snapshot, WsForm};

fn ws(form: &str) -> WsForm {
    WsForm {
        ws: "sen".to_string(),
        form: form.to_string(),
    }
}

fn phoneme(rep: &str) -> Phoneme {
    Phoneme {
        guid: format!("ph-{rep}"),
        name: rep.to_string(),
        representations: vec![ws(rep)],
        features: None,
        basic_ipa_symbol: None,
    }
}

fn allomorph(guid: &str, morph_type: MorphType, form: &str, envs: &[&str]) -> Allomorph {
    Allomorph {
        guid: guid.to_string(),
        morph_type,
        is_abstract: false,
        forms: vec![ws(form)],
        environments: envs.iter().map(|e| e.to_string()).collect(),
        positions: Vec::new(),
        stem_name: None,
        inflection_classes: Vec::new(),
        ms_env_features: None,
        ms_env_part_of_speech: None,
        process: None,
    }
}

fn stem_entry(n: &str, form: &str) -> LexEntry {
    LexEntry {
        guid: format!("entry-{n}"),
        citation_form: vec![ws(form)],
        lexeme_morph_type: MorphType::Stem,
        allomorphs: vec![allomorph(&format!("allo-{n}"), MorphType::Stem, form, &[])],
        msas: vec![Msa::Stem {
            guid: format!("msa-{n}"),
            part_of_speech: Some("pos-verb".to_string()),
            inflection_class: None,
            features: None,
            exception_features: Vec::new(),
            from_parts_of_speech: Vec::new(),
            slots: Vec::new(),
        }],
        senses: vec![Sense {
            guid: format!("sense-{n}"),
            gloss: vec![WsForm {
                ws: "en".to_string(),
                form: n.to_string(),
            }],
            definition: Vec::new(),
            msa: Some(format!("msa-{n}")),
        }],
        entry_refs: Vec::new(),
    }
}

fn affix_entry(n: &str, form: &str, slots: &[&str]) -> LexEntry {
    LexEntry {
        guid: format!("entry-{n}"),
        citation_form: vec![ws(&format!("-{form}"))],
        lexeme_morph_type: MorphType::Suffix,
        allomorphs: vec![allomorph(
            &format!("allo-{n}"),
            MorphType::Suffix,
            form,
            &[],
        )],
        msas: vec![Msa::Inflectional {
            guid: format!("msa-{n}"),
            part_of_speech: Some("pos-verb".to_string()),
            slots: slots.iter().map(|s| s.to_string()).collect(),
            features: None,
            exception_features: Vec::new(),
        }],
        senses: vec![Sense {
            guid: format!("sense-{n}"),
            gloss: vec![WsForm {
                ws: "en".to_string(),
                form: n.to_uppercase(),
            }],
            definition: Vec::new(),
            msa: Some(format!("msa-{n}")),
        }],
        entry_refs: Vec::new(),
    }
}

fn segment(p: &str) -> PhonContext {
    PhonContext::Segment {
        phoneme: format!("ph-{p}"),
    }
}

/// Stems kat, ma, ko; suffix -i in a template slot, suffix -u outside any template; the rule t -> s before i; a compound rule; the prohibition ma + -u.
fn snapshot() -> Snapshot {
    let verb = PartOfSpeech {
        guid: "pos-verb".to_string(),
        name: "Verb".to_string(),
        abbreviation: "v".to_string(),
        children: Vec::new(),
        inflection_classes: Vec::new(),
        default_inflection_class: None,
        inflectable_features: Vec::new(),
        stem_names: Vec::new(),
        affix_slots: vec![AffixSlot {
            guid: "slot-one".to_string(),
            name: "One".to_string(),
            optional: true,
        }],
        catalog_source_id: None,
        affix_templates: vec![AffixTemplate {
            guid: "tmpl-verb".to_string(),
            name: "VerbTemplate".to_string(),
            disabled: false,
            prefix_slots: Vec::new(),
            suffix_slots: vec!["slot-one".to_string()],
            is_final: true,
        }],
    };
    let phonology = Phonology {
        phonemes: ["k", "t", "s", "m", "a", "i", "u", "o"]
            .into_iter()
            .map(phoneme)
            .collect(),
        boundary_markers: vec![BoundaryMarker {
            guid: "bd-plus".to_string(),
            name: "+".to_string(),
            representations: vec![ws("+")],
        }],
        rules: vec![PhonologicalRule::Rewrite(RewriteRule {
            guid: "prule-t-s".to_string(),
            name: "t to s before i".to_string(),
            direction: RuleDirection::Simultaneous,
            structural_description: vec![segment("t")],
            feature_constraint_variables: Vec::new(),
            right_hand_sides: vec![RewriteRhs {
                structural_change: vec![segment("s")],
                right_context: Some(segment("i")),
                ..RewriteRhs::default()
            }],
        })],
        ..Phonology::default()
    };
    let mut morphology = Morphology {
        parts_of_speech: vec![verb],
        ..Morphology::default()
    };
    morphology.compound_rules.push(CompoundRule::Endocentric {
        guid: "crule-vv".to_string(),
        name: "VV".to_string(),
        disabled: false,
        head_last: true,
        left: CompoundConstituentRequirement::default(),
        right: CompoundConstituentRequirement::default(),
        overriding: CompoundOutcome::default(),
    });
    morphology
        .adhoc_prohibitions
        .push(AdhocProhibition::Morpheme {
            guid: "coocc-ma-u".to_string(),
            disabled: false,
            primary: "msa-ma".to_string(),
            others: vec!["msa-u".to_string()],
            adjacency: Adjacency::Anywhere,
        });
    Snapshot::new(
        Project {
            name: "Test".to_string(),
            vernacular_writing_systems: vec!["sen".to_string()],
            analysis_writing_systems: vec!["en".to_string()],
            exemplar_characters: Vec::new(),
            writing_systems: Vec::new(),
        },
        FeatureSystems::default(),
        phonology,
        morphology,
        Lexicon {
            msa_equality: None,
            entries: vec![
                stem_entry("kat", "kat"),
                stem_entry("ma", "ma"),
                stem_entry("ko", "ko"),
                affix_entry("i", "i", &["slot-one"]),
                affix_entry("u", "u", &[]),
            ],
        },
    )
}

/// The snapshot JSON with the object whose guid is `guid` deleted by editing the document, not by the code under test.
fn deleted_json(snapshot: &Snapshot, section: &[&str], guid: &str) -> String {
    let mut value: Value = serde_json::from_str(&snapshot.to_json()).unwrap();
    let mut node = &mut value;
    for key in section {
        node = &mut node[*key];
    }
    node.as_array_mut().unwrap().retain(|o| o["guid"] != guid);
    serde_json::to_string(&value).unwrap()
}

fn parse(grammar: &Path, word: &str, without: Option<&str>) -> Output {
    let mut cmd = Command::new(BIN);
    cmd.arg("parse").arg(grammar).arg(word);
    if let Some(w) = without {
        cmd.args(["--without", w]);
    }
    cmd.output().unwrap()
}

fn stdout(output: &Output) -> String {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// Each word parses the same with `--without guid` as in a grammar with the rule deleted, and at least one word differs from the plain parse.
fn assert_equals_deletion(section: &[&str], guid: &str, words: &[&str]) {
    let dir = tempfile::tempdir().unwrap();
    let snapshot = snapshot();
    let original = dir.path().join("grammar.json");
    std::fs::write(&original, snapshot.to_json()).unwrap();
    let deleted = dir.path().join("deleted.json");
    std::fs::write(&deleted, deleted_json(&snapshot, section, guid)).unwrap();
    let mut changed = false;
    for word in words {
        let plain = stdout(&parse(&original, word, None));
        let without = stdout(&parse(&original, word, Some(guid)));
        let expected = stdout(&parse(&deleted, word, None));
        let strip = |s: &str| {
            s.lines()
                .map(|l| l.to_string())
                .filter(|l| !l.contains("grammar.json") && !l.contains("deleted.json"))
                .collect::<Vec<_>>()
        };
        assert_eq!(strip(&without), strip(&expected), "{word} without {guid}");
        changed |= strip(&without) != strip(&plain);
    }
    assert!(changed, "leaving out {guid} must change some of {words:?}");
}

#[test]
fn without_a_phonological_rule_equals_deleting_it() {
    assert_equals_deletion(&["phonology", "rules"], "prule-t-s", &["kasi", "kati"]);
}

#[test]
fn without_a_compound_rule_equals_deleting_it() {
    assert_equals_deletion(
        &["morphology", "compoundRules"],
        "crule-vv",
        &["katko", "koma"],
    );
}

#[test]
fn without_a_compound_rule_prunes_its_before_compounding_entry() {
    let dir = tempfile::tempdir().unwrap();
    let mut with_option = snapshot();
    with_option
        .morphology
        .parser_parameters
        .compound_rule_before_compounding
        .push(pg_snapshot::CompoundRuleBeforeCompounding {
            compound_rule: "crule-vv".to_string(),
            inflect_before_compounding: true,
            derive_before_compounding: false,
        });
    let path = dir.path().join("grammar.json");
    std::fs::write(&path, with_option.to_json()).unwrap();
    // Left in, the option is dropped with a warning and the grammar still loads; left out, the rule and its entry go together.
    let out = dir.path().join("diagnostics.json");
    let loaded = Command::new(BIN)
        .arg("parse")
        .arg(&path)
        .arg("katko")
        .arg("--diagnostics-out")
        .arg(&out)
        .output()
        .unwrap();
    assert!(loaded.status.success());
    let diagnostics = std::fs::read_to_string(&out).unwrap();
    assert!(
        diagnostics.contains("grammar.compound-rule.before-compounding-not-honoured"),
        "{diagnostics}"
    );
    let plain_path = dir.path().join("plain.json");
    std::fs::write(&plain_path, snapshot().to_json()).unwrap();
    for word in ["katko", "koma"] {
        assert_eq!(
            stdout(&parse(&path, word, Some("crule-vv"))),
            stdout(&parse(&plain_path, word, Some("crule-vv"))),
            "{word}"
        );
    }
}

#[test]
fn without_an_affix_template_equals_deleting_it() {
    let dir = tempfile::tempdir().unwrap();
    let snapshot = snapshot();
    let original = dir.path().join("grammar.json");
    std::fs::write(&original, snapshot.to_json()).unwrap();
    let mut value: Value = serde_json::from_str(&snapshot.to_json()).unwrap();
    value["morphology"]["partsOfSpeech"][0]["affixTemplates"] = Value::Array(Vec::new());
    let deleted = dir.path().join("deleted.json");
    std::fs::write(&deleted, serde_json::to_string(&value).unwrap()).unwrap();
    let mut changed = false;
    for word in ["koi", "kou", "ko"] {
        let plain = stdout(&parse(&original, word, None));
        let without = stdout(&parse(&original, word, Some("tmpl-verb")));
        let expected = stdout(&parse(&deleted, word, None));
        let strip = |s: &str| s.lines().map(str::to_string).collect::<Vec<_>>();
        assert_eq!(strip(&without), strip(&expected), "{word}");
        changed |= without != plain;
    }
    assert!(changed, "the template must matter to some word");
}

#[test]
fn without_an_adhoc_prohibition_equals_deleting_it() {
    assert_equals_deletion(
        &["morphology", "adhocProhibitions"],
        "coocc-ma-u",
        &["mau", "kou"],
    );
}

#[test]
fn without_refuses_unsupported_objects_with_their_kind() {
    let dir = tempfile::tempdir().unwrap();
    let original = dir.path().join("grammar.json");
    std::fs::write(&original, snapshot().to_json()).unwrap();
    for (guid, expect) in [
        ("slot-one", "affix template slot"),
        ("pos-verb", "part of speech"),
        ("ph-t", "phoneme"),
        ("msa-ma", "morphosyntactic analysis"),
        ("sense-ma", "sense"),
        ("nowhere", "neither an entry"),
    ] {
        let output = parse(&original, "kat", Some(guid));
        assert!(!output.status.success(), "{guid} must be refused");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains(guid) && stderr.contains(expect),
            "{guid}: {stderr}"
        );
    }
}

/// A genuine reference to the rule left behind by the removal (here a part-of-speech name field carrying its guid) is still refused as dangling.
#[test]
fn without_refuses_a_rule_that_something_else_still_refers_to() {
    let dir = tempfile::tempdir().unwrap();
    let mut value: Value = serde_json::from_str(&snapshot().to_json()).unwrap();
    value["morphology"]["partsOfSpeech"][0]["name"] = Value::String("prule-t-s".to_string());
    let path = dir.path().join("grammar.json");
    std::fs::write(&path, serde_json::to_string(&value).unwrap()).unwrap();
    let output = parse(&path, "kasi", Some("prule-t-s"));
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("dangling reference"), "{stderr}");
}

const FW: &str = "00000000-0000-0000-0000-";

/// A real-format FieldWorks project: `--without` must not see `conversionProvenance.source_objects`, which lists every record guid and used to refuse every rule of every real project (#397).
fn real_project() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../pg-parse/tests/data/why-not-fieldworks-guids/project.fwdata")
}

/// One object of each removable kind in the fixture: an affix template, a phonological rule and an ad hoc co-occurrence rule. The fixture has no compound rule; the compound path shares the same scan and is covered on the synthetic grammar.
#[test]
fn without_each_rule_kind_succeeds_on_a_real_fwdata_project() {
    let grammar = real_project();
    let plain = parse(&grammar, "tada", None);
    assert!(
        plain.status.success(),
        "{}",
        String::from_utf8_lossy(&plain.stderr)
    );
    for (kind, id) in [
        ("affix template", "00000000000e"),
        ("phonological rule", "000000000018"),
        ("ad hoc co-occurrence rule", "0000000009a1"),
    ] {
        let guid = format!("{FW}{id}");
        let output = parse(&grammar, "tada", Some(&guid));
        assert!(
            output.status.success(),
            "--without {kind} {guid}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn describe_without_kinds_matches_every_accepted_object_kind() {
    let describe = Command::new(BIN).arg("--describe").output().unwrap();
    assert!(describe.status.success());
    let doc: Value = serde_json::from_slice(&describe.stdout).unwrap();
    let declared: Vec<&str> = doc["interfaces"]["withoutKinds"]
        .as_array()
        .expect("interfaces.withoutKinds array")
        .iter()
        .map(|k| k.as_str().expect("kind string"))
        .collect();
    assert_eq!(
        declared,
        vec![
            "lexical_entry",
            "allomorph",
            "phonological_rule",
            "compound_rule",
            "affix_template",
            "adhoc_prohibition",
        ]
    );

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("grammar.json");
    std::fs::write(&path, snapshot().to_json()).unwrap();
    let guid_for = |kind: &str| match kind {
        "lexical_entry" => "entry-kat",
        "allomorph" => "allo-kat",
        "phonological_rule" => "prule-t-s",
        "compound_rule" => "crule-vv",
        "affix_template" => "tmpl-verb",
        "adhoc_prohibition" => "coocc-ma-u",
        other => panic!("undeclared test mapping for withoutKinds entry {other}"),
    };
    for kind in &declared {
        let output = parse(&path, "kasi", Some(guid_for(kind)));
        assert!(
            output.status.success(),
            "declared kind {kind} must be accepted by --without: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

/// The screen of `batch --screen-first` is built from the grammar `--without` leaves, so a word that loses its parse is rejected and a word that gains one is not.
#[cfg(feature = "foma-tools")]
#[test]
fn screen_first_screens_the_grammar_that_without_leaves() {
    let dir = tempfile::tempdir().unwrap();
    let grammar = dir.path().join("grammar.json");
    std::fs::write(&grammar, snapshot().to_json()).unwrap();
    let words = dir.path().join("words.txt");
    std::fs::write(&words, "kat\nma\nkasi\nkati\nkoma\nmau\nkou\n").unwrap();
    let run = |extra: &[&str]| {
        let out = dir.path().join("out.tsv");
        let o = Command::new(BIN)
            .arg("batch")
            .arg(&grammar)
            .arg(&words)
            .arg("--out")
            .arg(&out)
            .args(["--threads", "2"])
            .args(extra)
            .output()
            .unwrap();
        stdout(&o);
        std::fs::read_to_string(&out)
            .unwrap()
            .lines()
            .map(|l| {
                let f: Vec<&str> = l.split('\t').collect();
                (f[1].to_string(), f[3].to_string(), f[4].to_string())
            })
            .collect::<Vec<_>>()
    };
    for without in [
        "entry-ma",
        "prule-t-s",
        "crule-vv",
        "tmpl-verb",
        "coocc-ma-u",
    ] {
        let plain = run(&["--without", without]);
        let checked = run(&["--without", without, "--screen-first", "check"]);
        assert_eq!(plain, checked, "{without}");
        let first = run(&["--without", without, "--screen-first", "skip"]);
        for (a, b) in plain.iter().zip(&first) {
            assert_eq!(a.2, b.2, "{without}: {}", a.0);
        }
        if without == "entry-ma" {
            let ma = |rows: &[(String, String, String)]| rows[1].clone();
            assert_eq!(ma(&first).1, "SCREENED");
            assert_eq!(ma(&run(&["--screen-first", "skip"])).1, "ok");
        }
    }
}
