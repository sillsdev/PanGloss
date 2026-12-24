use super::*;

// These exercise `parse`/`discover_scoped` directly; `claimed_scope`'s env var is process-wide.

#[test]
fn scope_parse_accepts_exactly_the_two_claims() {
    assert_eq!(
        ConformanceScope::parse("local"),
        Ok(ConformanceScope::Local)
    );
    assert_eq!(ConformanceScope::parse("all"), Ok(ConformanceScope::All));
    assert_eq!(
        ConformanceScope::parse("  all  "),
        Ok(ConformanceScope::All),
        "a claim passed through a shell should survive incidental whitespace"
    );
}

#[test]
fn scope_parse_refuses_anything_else_including_the_tempting_ones() {
    // "" is a set-but-empty env var; the rest are near-misses that must not resolve to a scope.
    for value in [
        "", "  ", "both", "ALL", "Local", "staging", "machine", "true", "1",
    ] {
        assert!(
            ConformanceScope::parse(value).is_err(),
            "{value:?} must not parse as a scope"
        );
    }
}

#[test]
fn an_absent_claim_is_refused_rather_than_defaulted() {
    // Falsify by making this return a scope: no claim must mean NO scope, never a quiet one.
    let refusal = scope_from_env_value(None).expect_err("an absent claim must not resolve");
    assert!(
        refusal.contains(SCOPE_ENV) && refusal.contains("conformance-test"),
        "the refusal must name the variable and how to claim it, got: {refusal}"
    );
}

#[test]
fn a_present_claim_is_honoured_and_a_bogus_one_refused() {
    assert_eq!(
        scope_from_env_value(Some("local")),
        Ok(ConformanceScope::Local)
    );
    assert_eq!(scope_from_env_value(Some("all")), Ok(ConformanceScope::All));
    assert!(scope_from_env_value(Some("")).is_err());
    assert!(scope_from_env_value(Some("both")).is_err());
}

#[test]
fn scope_labels_round_trip_through_parse() {
    for scope in [ConformanceScope::Local, ConformanceScope::All] {
        assert_eq!(ConformanceScope::parse(scope.label()), Ok(scope));
    }
}

#[test]
fn local_scope_reaches_no_upstream_fixture() {
    // A green local run must never borrow credit from an upstream fixture.
    assert!(
        discover_scoped(ConformanceScope::Local)
            .iter()
            .all(|f| f.root == Root::Staging),
        "local scope must yield staged fixtures only"
    );
}

#[test]
fn require_fixture_finds_an_upstream_fixture_whatever_the_claimed_scope_is() {
    // A named pin makes no coverage claim, so scope must not hide a healthy upstream fixture.
    let found = require_fixture("edge-cases", "loader-pattern-shapes");
    assert_eq!(found.root, Root::Machine);
    assert!(found.grammar_path().is_file());
}

#[test]
#[should_panic(expected = "no conformance fixture `edge-cases/definitely-not-a-fixture`")]
fn require_fixture_panics_rather_than_returning_nothing() {
    // The whole point: 32 legacy guard sites returned early instead, and skipped for months.
    let _ = require_fixture("edge-cases", "definitely-not-a-fixture");
}

#[test]
fn all_scope_is_a_superset_of_local_scope() {
    let local = discover_scoped(ConformanceScope::Local);
    let all = discover_scoped(ConformanceScope::All);
    assert!(
        all.len() >= local.len(),
        "all scope ({}) must cover at least what local does ({})",
        all.len(),
        local.len()
    );
    for fixture in &local {
        assert!(
            all.iter().any(|f| f.dir == fixture.dir),
            "{} is in local scope but missing from all scope",
            fixture.label()
        );
    }
}

#[test]
fn discover_tolerates_absent_roots() {
    // Must not panic even if neither root exists on disk, exercised here with a nonexistent directory.
    let mut out = Vec::new();
    scan_one_root(
        Path::new("/definitely/does/not/exist"),
        Root::Machine,
        &mut out,
    );
    assert!(out.is_empty());
}

#[test]
fn graduation_guard_flags_same_key_both_roots() {
    let fixtures = vec![
        FixtureRef {
            root: Root::Machine,
            category: "edge-cases".into(),
            name: "foo".into(),
            dir: PathBuf::from("conformance/edge-cases/foo"),
        },
        FixtureRef {
            root: Root::Staging,
            category: "edge-cases".into(),
            name: "foo".into(),
            dir: PathBuf::from("conformance-staging/edge-cases/foo"),
        },
        FixtureRef {
            root: Root::Staging,
            category: "edge-cases".into(),
            name: "bar".into(),
            dir: PathBuf::from("conformance-staging/edge-cases/bar"),
        },
    ];
    let violations = graduation_guard_violations(&fixtures);
    assert_eq!(
        violations,
        vec![("edge-cases".to_string(), "foo".to_string())]
    );
}

#[test]
fn words_yaml_parses_minimal_doc() {
    let doc = r#"
language: Test
requires: [phonology]
words:
  - word: foo
    note: A test word.
    parses:
      - signature: "M1|foo"
        rules: []
  - word: bar
    note: A word expected to fail.
    expect_fail: true
"#;
    let parsed: WordsYaml = serde_yaml::from_str(doc).unwrap();
    assert_eq!(parsed.language, "Test");
    assert_eq!(parsed.requires, vec!["phonology".to_string()]);
    assert_eq!(parsed.words.len(), 2);
    assert_eq!(parsed.words[0].expected_signature(), "M1|foo");
    assert_eq!(parsed.words[1].expected_signature(), "-");
}

fn minimal_doc_with(front_matter: &str) -> Result<WordsYaml, serde_yaml::Error> {
    serde_yaml::from_str(&format!(
        "language: Test\n{front_matter}\nwords:\n  - word: foo\n    note: A test word.\n    expect_fail: true\n"
    ))
}

#[test]
fn generated_no_parse_expands_in_protocol_order_after_the_listed_words() {
    let parsed = minimal_doc_with(
        "generated_no_parse:\n  - alphabet: [a, p]\n    max_length: 2\n    note: no route\n    exercises: [label]",
    )
    .unwrap();
    let words: Vec<&str> = parsed.words.iter().map(|w| w.word.as_str()).collect();
    assert_eq!(words, ["foo", "a", "p", "aa", "ap", "pa", "pp"]);
    let generated = &parsed.words[1];
    assert!(generated.expect_fail && generated.parses.is_empty());
    assert_eq!(generated.note.as_deref(), Some("no route"));
    assert_eq!(generated.exercises, ["label"]);
}

#[test]
fn generated_no_parse_skips_listed_words_and_words_an_earlier_rule_made() {
    let parsed = minimal_doc_with(
        "generated_no_parse:\n  - alphabet: [f, o]\n    min_length: 3\n    max_length: 3\n    note: n\n    exercises: [x]\n  - alphabet: [o, f]\n    min_length: 3\n    max_length: 3\n    note: second\n    exercises: [x]",
    )
    .unwrap();
    let words: Vec<&str> = parsed.words.iter().map(|w| w.word.as_str()).collect();
    assert_eq!(
        words,
        ["foo", "fff", "ffo", "fof", "off", "ofo", "oof", "ooo"]
    );
    assert!(parsed.words[1..]
        .iter()
        .all(|w| w.note.as_deref() == Some("n")));
}

#[test]
fn generated_no_parse_symbols_may_be_longer_than_one_character() {
    let parsed = minimal_doc_with(
        "generated_no_parse:\n  - alphabet: [\"ng\", \"a\\u0301\"]\n    max_length: 2\n    note: n\n    exercises: [x]",
    )
    .unwrap();
    let words: Vec<&str> = parsed
        .words
        .iter()
        .skip(1)
        .map(|w| w.word.as_str())
        .collect();
    assert_eq!(
        words,
        [
            "ng",
            "a\u{301}",
            "ngng",
            "nga\u{301}",
            "a\u{301}ng",
            "a\u{301}a\u{301}"
        ]
    );
}

#[test]
fn generated_no_parse_refuses_what_the_protocol_refuses() {
    for rule in [
        "alphabet: []\n    max_length: 2",
        "alphabet: [a, a]\n    max_length: 2",
        "alphabet: [a]\n    min_length: 3\n    max_length: 2",
        "alphabet: [a]\n    min_length: 0\n    max_length: 2",
        "alphabet: [a, b, c, d, e, f, g, h, i, j]\n    max_length: 6",
    ] {
        let doc = format!("generated_no_parse:\n  - {rule}\n    note: n\n    exercises: [x]");
        assert!(minimal_doc_with(&doc).is_err(), "{rule} must be refused");
    }
    let unknown = "generated_no_parse:\n  - alphabet: [a]\n    max_length: 1\n    note: n\n    exercises: [x]\n    parses: []";
    assert!(minimal_doc_with(unknown).is_err());
    let no_exercises = "generated_no_parse:\n  - alphabet: [a]\n    max_length: 1\n    note: n";
    assert!(minimal_doc_with(no_exercises).is_err());
}

#[test]
fn discover_filter_passes_returns_only_the_staging_filter_passes_category() {
    // Falsify by widening scan_one_category's category list to include edge-cases/languages.
    for f in discover_filter_passes() {
        assert_eq!(f.root, Root::Staging);
        assert_eq!(f.category, "filter-passes");
    }
}

#[test]
fn all_staged_fixtures_is_local_scope_union_filter_passes() {
    let local = discover_scoped(ConformanceScope::Local);
    let filter_passes = discover_filter_passes();
    let combined = all_staged_fixtures();
    assert_eq!(combined.len(), local.len() + filter_passes.len());
    assert!(combined.iter().all(|f| f.root == Root::Staging));
}

fn words_yaml_with(front_matter: &str) -> Result<WordsYaml, serde_yaml::Error> {
    serde_yaml::from_str(&format!(
        "language: T\n{front_matter}words:\n  - word: kat\n    note: A test word.\n    parses:\n      - signature: \"KAT|kat\"\n        rules: []\n"
    ))
}

#[test]
fn an_absent_morpher_block_means_the_defaults() {
    let words = words_yaml_with("").unwrap();
    assert!(words.morpher.is_empty());
}

#[test]
fn every_accepted_morpher_key_is_read() {
    let words = words_yaml_with(
        "requires: [morpher-settings]\nmorpher:\n  DelReapps: 1\n  MaxRoots: 3\n  MergeAnalyses: false\n  MakePartialsFinal: true\n  GuessRoots: true\n",
    )
    .unwrap();
    assert_eq!(
        words.morpher,
        MorpherSettings {
            del_reapps: Some(1),
            max_roots: Some(3),
            merge_analyses: Some(false),
            make_partials_final: Some(true),
            guess_roots: Some(true),
        }
    );
}

#[test]
fn a_morpher_block_the_harness_cannot_apply_is_refused() {
    for (block, expected) in [
        ("morpher:\n  MergeMSAs: true\n", "unsupported"),
        ("morpher:\n  MaxAlternatives: 5\n", "unsupported"),
        ("morpher:\n  DelReapps: one\n", "morpher.DelReapps"),
        ("morpher:\n  DelReapps: -1\n", "morpher.DelReapps"),
        ("morpher:\n  DelReapps: 2147483648\n", "morpher.DelReapps"),
        ("morpher:\n  MaxRoots: 0\n", "morpher.MaxRoots"),
        ("morpher:\n  MaxRoots: 2147483648\n", "morpher.MaxRoots"),
        ("morpher:\n  MergeAnalyses: yes\n", "morpher.MergeAnalyses"),
        ("morpher:\n  GuessRoots: yes\n", "morpher.GuessRoots"),
        ("morpher: {}\n", "empty block"),
        ("morpher: 1\n", "expected a mapping"),
    ] {
        let err = words_yaml_with(&format!("requires: [morpher-settings]\n{block}"))
            .expect_err(block)
            .to_string();
        assert!(err.contains(expected), "{block:?}: {err}");
    }
}

#[test]
fn words_and_parses_require_nonempty_schema_values_and_reject_unknown_fields() {
    for (word_fields, expected) in [
        ("", "missing field `note`"),
        ("    note: \"\"\n", "note must be nonempty"),
        ("    note: valid\n    parses:\n      - signature: \"\"\n        rules: []\n", "signature must be nonempty"),
        ("    note: valid\n    parses:\n      - signature: OK|foo\n", "missing field `rules`"),
        ("    note: valid\n    parses:\n      - signature: OK|foo\n        rules: [\"\"]\n", "rules[0] must be nonempty"),
        ("    note: valid\n    unknown_word_field: true\n", "unknown field `unknown_word_field`"),
        ("    note: valid\n    parses:\n      - signature: OK|foo\n        rules: []\n        unknown_parse_field: true\n", "unknown field `unknown_parse_field`"),
        ("    note: valid\n    claims: [{cell: key, unknown_claim_field: true}]\n", "unknown field `unknown_claim_field`"),
    ] {
        let doc = format!("language: Test\nrequires: [morpher-settings]\nwords:\n  - word: foo\n{word_fields}variants:\n  - name: strict\n    morpher: {{GuessRoots: false}}\n    words:\n      - word: foo\n        note: control\n        expect_fail: true\n");
        let error = serde_yaml::from_str::<WordsYaml>(&doc)
            .expect_err("invalid word/parse schema must be rejected")
            .to_string();
        assert!(error.contains(expected), "{word_fields:?}: {error}");
    }

    let empty_word = "language: Test\nwords:\n  - word: \"\"\n    note: valid\n";
    let error = serde_yaml::from_str::<WordsYaml>(empty_word)
        .expect_err("empty word input must be rejected")
        .to_string();
    assert!(error.contains("word must be nonempty"), "{error}");
}

#[test]
fn legacy_staged_words_can_omit_notes_and_rules_without_variants() {
    let doc = "language: Legacy\nwords:\n  - word: foo\n    parses:\n      - signature: FOO|foo\n";
    let words: WordsYaml = serde_yaml::from_str(doc).unwrap();
    assert!(words.words[0].note.is_none());
    assert!(words.words[0].parses[0].rules.is_empty());
}

#[test]
fn word_statuses_allow_fail_or_skip_but_reject_conflicts_and_inconsistent_metadata() {
    for (fields, expected) in [
        ("    note: valid\n", "requires at least one parse"),
        ("    note: valid\n    expect_fail: true\n    expect_skip: true\n", "both expect_fail and expect_skip"),
        ("    note: valid\n    expect_fail: true\n    parses:\n      - signature: OK|foo\n        rules: []\n", "parses must be empty"),
        ("    note: valid\n    expect_skip: true\n    parses:\n      - signature: OK|foo\n        rules: []\n", "parses must be empty"),
        ("    note: valid\n    blocked_by: [rule]\n", "blocked_by requires expect_fail"),
        ("    note: valid\n    blocked_by: []\n", "blocked_by requires expect_fail"),
    ] {
        let doc = format!("language: Test\nwords:\n  - word: foo\n{fields}");
        let error = serde_yaml::from_str::<WordsYaml>(&doc)
            .expect_err("inconsistent word status must be rejected")
            .to_string();
        assert!(error.contains(expected), "{fields:?}: {error}");
    }

    for status in ["expect_fail: true", "expect_skip: true"] {
        let doc = format!("language: Test\nwords:\n  - word: foo\n    note: valid\n    {status}\n");
        let parsed: WordsYaml = serde_yaml::from_str(&doc).unwrap();
        assert_eq!(
            parsed.words[0].expect_fail,
            status.starts_with("expect_fail")
        );
        assert_eq!(
            parsed.words[0].expect_skip,
            status.starts_with("expect_skip")
        );
    }
}

#[test]
fn top_level_metadata_additions_remain_tolerated() {
    let parsed = words_yaml_with("future_top_level_metadata: true\n").unwrap();
    assert_eq!(parsed.words.len(), 1);
}

#[test]
fn variants_require_valid_unique_names_nonempty_known_settings_and_identical_inputs() {
    let base = "requires: [morpher-settings]\nwords:\n  - word: foo\n    note: A test word.\n    expect_fail: true\n";
    for (extra, expected) in [
        ("variants:\n  - name: Bad\n    morpher: {DelReapps: 0}\n    words:\n      - word: foo\n        note: Variant result.\n        expect_fail: true\n", "invalid name"),
        ("variants:\n  - name: default\n    morpher: {DelReapps: 0}\n    words:\n      - word: foo\n        note: Variant result.\n        expect_fail: true\n", "reserved"),
        ("variants:\n  - name: one\n    morpher: {DelReapps: 0}\n    words:\n      - word: foo\n        note: Variant result.\n        expect_fail: true\n  - name: one\n    morpher: {DelReapps: 1}\n    words:\n      - word: foo\n        note: Variant result.\n        expect_fail: true\n", "duplicate name"),
        ("variants:\n  - name: one\n    words:\n      - word: foo\n        note: Variant result.\n        expect_fail: true\n", "nonempty settings mapping is required"),
        ("variants:\n  - name: one\n    morpher: {GuessRootz: true}\n    words:\n      - word: foo\n        note: Variant result.\n        expect_fail: true\n", "unknown key"),
        ("variants:\n  - name: one\n    morpher: {DelReapps: 0}\n    words:\n      - word: foo\n        expect_fail: true\n", "missing field `note`"),
        ("variants:\n  - name: one\n    morpher: {DelReapps: 0}\n    words:\n      - word: bar\n        note: Variant result.\n        expect_fail: true\n", "exact same ordered word inputs"),
        ("variants:\n  - name: one\n    morpher: {DelReapps: 0}\n    words:\n      - word: foo\n        note: Variant result.\n        expect_fail: true\n        blocked_by: [rule]\n", "may not declare blocked_by"),
        ("variants:\n  - name: one\n    morpher: {DelReapps: 0}\n    words:\n      - word: foo\n        note: Variant result.\n        expect_fail: true\n        neutralizes: [rule]\n", "may not declare blocked_by"),
        ("variants:\n  - name: one\n    morpher: {DelReapps: 0}\n    words:\n      - word: foo\n        note: Variant result.\n        expect_fail: true\n        exercises: [rule]\n", "may not declare blocked_by"),
        ("variants:\n  - name: one\n    morpher: {DelReapps: 0}\n    words:\n      - word: foo\n        note: Variant result.\n        expect_fail: true\n        claims: [{cell: key}]\n", "may not declare blocked_by"),
        ("variants:\n  - name: one\n    morpher: {DelReapps: 0}\n    words:\n      - word: foo\n        note: Variant result.\n        parses:\n          - signature: FOO|foo\n            rules: []\n            exercises: [rule]\n", "exercises must be empty"),
        ("variants:\n  - name: one\n    morpher: {DelReapps: 0}\n    words:\n      - word: foo\n        note: Variant result.\n        parses:\n          - signature: \"\"\n            rules: []\n", "signature must be nonempty"),
        ("variants:\n  - name: one\n    morpher: {DelReapps: 0}\n    words:\n      - word: foo\n        note: Variant result.\n        parses:\n          - signature: FOO|foo\n", "missing field `rules`"),
        ("variants:\n  - name: one\n    morpher: {DelReapps: 0}\n    words:\n      - word: foo\n        note: Variant result.\n        expect_fail: true\n        parses:\n          - signature: FOO|foo\n            rules: []\n", "parses must be empty"),
        ("variants:\n  - name: one\n    morpher: {DelReapps: 0}\n    words:\n      - word: foo\n        note: Variant result.\n        parses:\n          - signature: FOO|foo\n            rules: []\n            unknown_parse_field: true\n", "unknown field"),
        ("variants:\n  - name: one\n    morpher: {DelReapps: 0}\n    words:\n      - word: foo\n        note: Variant result.\n        unknown_word_field: true\n", "unknown field"),
        ("variants:\n  - name: one\n    morpher: {DelReapps: 0}\n    unexpected: true\n    words:\n      - word: foo\n        note: Variant result.\n        expect_fail: true\n", "unknown field"),
    ] {
        let doc = format!("language: Test\n{base}{extra}");
        let error = serde_yaml::from_str::<WordsYaml>(&doc)
            .expect_err("invalid variant metadata must fail closed")
            .to_string();
        assert!(error.contains(expected), "{extra:?}: {error}");
    }
}

#[test]
fn variants_start_from_only_their_own_settings_and_repeat_the_full_word_list() {
    let parsed = words_yaml_with(
        "requires: [morpher-settings]\nmorpher:\n  DelReapps: 1\nvariants:\n  - name: lower-reapps\n    morpher:\n      DelReapps: 0\n      GuessRoots: false\n    words:\n      - word: kat\n        note: Variant test word.\n        parses:\n          - signature: \"KAT|kat\"\n            rules: []\n",
    )
    .unwrap();
    assert_eq!(
        parsed
            .words
            .iter()
            .map(|w| w.word.as_str())
            .collect::<Vec<_>>(),
        vec!["kat"]
    );
    assert_eq!(parsed.variants.len(), 1);
    let run = parsed.for_variant(&parsed.variants[0]);
    assert_eq!(run.morpher.del_reapps, Some(0));
    assert_eq!(run.morpher.guess_roots, Some(false));
    assert_eq!(run.morpher.max_roots, None, "base settings do not inherit");
    assert!(run.variants.is_empty(), "a variant is one independent run");
}

#[test]
fn guess_roots_is_an_explicit_supported_boolean_and_adapter_json_setting() {
    let settings = MorpherSettings::from_json_str(r#"{"GuessRoots":true,"DelReapps":2}"#).unwrap();
    assert_eq!(settings.guess_roots, Some(true));
    assert_eq!(settings.del_reapps, Some(2));
    assert!(MorpherSettings::from_json_str("{}").unwrap().is_empty());
    for json in [
        r#"{"GuessRoots":"true"}"#,
        r#"{"DelReapps":2147483648}"#,
        r#"{"MaxRoots":2147483648}"#,
        r#"{"MergeMSAs":true}"#,
        r#"{"MaxAlternatives":5}"#,
        r#"{"Typo":true}"#,
    ] {
        assert!(
            MorpherSettings::from_json_str(json).is_err(),
            "unsupported or wrongly typed setting must fail: {json}"
        );
    }
    let duplicate = MorpherSettings::from_json_str(r#"{"GuessRoots":true,"GuessRoots":false}"#)
        .expect_err("duplicate JSON keys must not be silently overwritten");
    assert!(duplicate.contains("duplicate setting key"), "{duplicate}");
}

#[test]
fn a_morpher_block_and_the_morpher_settings_requirement_come_together() {
    let missing_requirement = words_yaml_with("morpher:\n  DelReapps: 1\n").unwrap_err();
    assert!(missing_requirement
        .to_string()
        .contains(MORPHER_SETTINGS_CAPABILITY));
    let missing_block = words_yaml_with("requires: [morpher-settings]\n").unwrap_err();
    assert!(missing_block
        .to_string()
        .contains(MORPHER_SETTINGS_CAPABILITY));
    let missing_variant_requirement = words_yaml_with(
        "variants:\n  - name: explicit\n    morpher: {GuessRoots: false}\n    words:\n      - word: kat\n        note: Variant test word.\n        parses:\n          - signature: \"KAT|kat\"\n            rules: []\n",
    )
    .unwrap_err();
    assert!(missing_variant_requirement
        .to_string()
        .contains(MORPHER_SETTINGS_CAPABILITY));
}

/// A verbatim copy of the draft upstream fixture `edge-cases/deletion-reapplications`, kept outside both discovery roots.
fn deletion_reapplications_fixture() -> FixtureRef {
    FixtureRef {
        root: Root::Staging,
        category: "edge-cases".to_string(),
        name: "deletion-reapplications".to_string(),
        dir: Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/data/edge-cases/deletion-reapplications"),
    }
}

/// The deletion star (divergence 141) also finds `TUIIIIKI` at every DelReapps; the verbatim fixture lists hc.dll's three.
fn with_star_roots(words: &mut WordsYaml) {
    let tuki = words.words.iter_mut().find(|w| w.word == "tuki").unwrap();
    let mut extra = tuki.parses[0].clone();
    extra.signature = "TUIIIIKI|tuki".to_string();
    tuki.parses.push(extra);
}

#[test]
fn hc_rust_matches_the_oracle_on_a_fixture_run_with_its_morpher_block() {
    // hc.dll's own counts: the deletion star (divergence 141) is off, so DelReapps 1 gives three roots.
    let fixture = deletion_reapplications_fixture();
    let words = fixture.load_words_yaml();
    assert_eq!(words.morpher.del_reapps, Some(1));
    let grammar = std::sync::Arc::new(fixture.load_grammar());
    assert_eq!(grammar.deletion_reapplications, 1);
    let morpher = pg_parse::EngineConfig::cli()
        .with_work_cap(usize::MAX)
        .with_redundant_deletions(Some(false))
        .build(grammar.clone());
    let replay = replay_against_oracle(&words, &morpher);
    assert!(replay.mismatches.is_empty(), "{:?}", replay.mismatches);
    assert_eq!(replay.checked, 3);
}

#[test]
fn a_morpher_that_ignores_the_block_is_reported_not_silently_run_at_defaults() {
    let fixture = deletion_reapplications_fixture();
    let words = fixture.load_words_yaml();
    let defaults = std::sync::Arc::new(pg_grammar::load(&fixture.load_grammar_xml()).unwrap());
    let replay = replay_against_oracle(
        &words,
        &pg_parse::Morpher::new(defaults.clone(), usize::MAX),
    );
    let flagged: Vec<&str> = replay.mismatches.iter().map(|m| m.word.as_str()).collect();
    assert!(flagged.contains(&"<morpher:>"), "{:?}", replay.mismatches);
    assert!(flagged.contains(&"tuki"), "{:?}", replay.mismatches);
}

#[test]
fn wrong_variant_expectations_fail_under_its_named_independent_settings_run() {
    let fixture = deletion_reapplications_fixture();
    let mut words = fixture.load_words_yaml();
    // Deliberately retain hc.dll's DelReapps=1 expectations in the variant to prove it is actually replayed.
    let variant_words = words.words.clone();
    with_star_roots(&mut words);
    words.variants.push(SettingsVariant {
        name: "del-reapps-zero".to_string(),
        morpher: MorpherSettings {
            del_reapps: Some(0),
            ..MorpherSettings::default()
        },
        words: variant_words,
    });

    let runs = replay_fixture_runs(&fixture, &words, &[]);
    assert_eq!(runs.len(), 2);
    assert!(
        runs[0].replay.mismatches.is_empty(),
        "base run: {:?}",
        runs[0]
    );
    assert!(runs[0].is_base, "base is the coverage run");
    assert!(
        !runs[1].is_base,
        "variant does not count as fixture coverage"
    );
    assert!(runs[1].name.ends_with("#variant=del-reapps-zero"));
    assert!(
        runs[1]
            .replay
            .mismatches
            .iter()
            .any(|mismatch| mismatch.word == "tuki"),
        "wrong variant result must fail on tuki: {:?}",
        runs[1]
    );
}

#[test]
fn guess_roots_matches_the_four_polysynthetic_analyses_and_unapplied_is_reported() {
    let fixture = require_fixture("languages", "polysynthetic-stratal-derivation-chain");
    let mut words = fixture.load_words_yaml();
    let takuvuq = words
        .words
        .iter()
        .find(|word| word.word == "takuvuq")
        .expect("fixture pins the guessed takuvuq word")
        .clone();
    assert!(!takuvuq.adapter_visible_for_guess_roots(false));
    assert!(takuvuq.adapter_visible_for_guess_roots(true));
    words.words = vec![takuvuq];
    words.morpher = MorpherSettings {
        guess_roots: Some(true),
        ..MorpherSettings::default()
    };

    let defaults = std::sync::Arc::new(pg_grammar::load(&fixture.load_grammar_xml()).unwrap());
    let ignored = replay_against_oracle(
        &words,
        &pg_parse::Morpher::new(defaults.clone(), usize::MAX),
    );
    assert!(
        ignored
            .mismatches
            .iter()
            .any(|mismatch| mismatch.word == "<morpher:>"),
        "GuessRoots must fail closed when the morpher did not receive the setting: {:?}",
        ignored.mismatches
    );

    let grammar = std::sync::Arc::new(fixture.load_grammar_with_settings(&words.morpher));
    let morpher = pg_parse::Morpher::new(grammar.clone(), usize::MAX);
    let guessed = morpher.parse_word_opts(
        "takuvuq",
        &pg_parse::ParseOptions::default().with_guess_root(true),
    );
    assert_eq!(
        pg_parse::result_multiset(&guessed.analyses),
        vec![
            "taku+INFL|takuvuq".to_string(),
            "taku+INFL|takuvuq".to_string(),
            "takuvuq|takuvuq".to_string(),
            "takuvuq|takuvuq".to_string(),
        ],
        "GuessRoots=true must match the C# four-signature multiset"
    );
    let tsv = render_adapter_tsv(
        &fixture.load_grammar_xml(),
        "takuvuq\n!\n",
        r#"{"GuessRoots":true}"#,
    )
    .unwrap();
    let rows: Vec<Vec<&str>> = tsv.lines().map(|line| line.split('\t').collect()).collect();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].len(), 5);
    assert_eq!(rows[0][0], "0");
    assert_eq!(rows[0][1], "takuvuq");
    assert_eq!(rows[0][3], "ok");
    assert_eq!(
        rows[0][4],
        "taku+INFL|takuvuq;taku+INFL|takuvuq;takuvuq|takuvuq;takuvuq|takuvuq"
    );
    assert_eq!(rows[1].len(), 5);
    assert_eq!(rows[1][0], "1");
    assert_eq!(rows[1][1], "!");
    assert_eq!(rows[1][3], "SKIPPED");
    assert_eq!(rows[1][4], "-");
    assert_eq!(
        morpher
            .parse_word_opts(
                "takuvuq",
                &pg_parse::ParseOptions::default().with_guess_root(false)
            )
            .signature(),
        "-",
        "GuessRoots=false has no analysis for the intentionally absent lexicon root"
    );
    let tsv_without_guessing = render_adapter_tsv(
        &fixture.load_grammar_xml(),
        "takuvuq\n",
        r#"{"GuessRoots":false}"#,
    )
    .unwrap();
    assert!(tsv_without_guessing.ends_with("\tok\t-\n"));
    let replay = replay_against_oracle(&words, &morpher);
    assert!(replay.mismatches.is_empty(), "{:?}", replay.mismatches);
    assert_eq!(
        replay.checked, 1,
        "explicit GuessRoots includes guessed words"
    );
}
#[test]
fn incomplete_replay_cannot_pass_as_an_expected_zero_analysis() {
    let fixture = deletion_reapplications_fixture();
    let mut words = fixture.load_words_yaml();
    words.words.truncate(1);
    words.words[0].expect_fail = true;
    words.words[0].parses.clear();
    let grammar = std::sync::Arc::new(fixture.load_grammar());
    let morpher = pg_parse::Morpher::new(grammar.clone(), 0);
    let outcome = morpher.parse_word(&words.words[0].word);
    assert!(
        outcome.capped,
        "the control must exhaust its zero work budget"
    );
    assert!(outcome.analyses.is_empty());
    let replay = replay_against_oracle(&words, &morpher);
    assert!(
        replay.mismatches.iter().any(|m| m.word == "tuki"),
        "incomplete work must fail even when its empty signature matches: {:?}",
        replay.mismatches
    );
}

#[test]
fn a_variant_with_no_visible_words_is_not_reported_as_exercised() {
    let fixture = deletion_reapplications_fixture();
    let mut words = fixture.load_words_yaml();
    with_star_roots(&mut words);
    words.words.truncate(1);
    for parse in &mut words.words[0].parses {
        parse.guess = true;
    }
    words.morpher.guess_roots = Some(false);
    words.variants.push(SettingsVariant {
        name: "legacy-guesses".to_string(),
        morpher: MorpherSettings {
            del_reapps: Some(0),
            ..MorpherSettings::default()
        },
        words: words.words.clone(),
    });
    let runs = replay_fixture_runs(&fixture, &words, &[]);
    assert_eq!(runs[0].replay.checked, 1);
    assert!(runs[0].replay.mismatches.is_empty());
    assert_eq!(runs[1].replay.checked, 0);
    assert!(runs[1].name.ends_with("#variant=legacy-guesses"));
    assert!(runs[1].replay.mismatches.iter().any(|m| m.word == "<run>"));
}

fn loader_pattern_shapes_fixture() -> FixtureRef {
    FixtureRef {
        root: Root::Staging,
        category: "edge-cases".to_string(),
        name: "loader-pattern-shapes".to_string(),
        dir: Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/data/edge-cases/loader-pattern-shapes"),
    }
}

#[test]
fn replay_treats_bracketed_class_members_as_a_set() {
    let fixture = loader_pattern_shapes_fixture();
    let words = fixture.load_words_yaml();
    let grammar = std::sync::Arc::new(fixture.load_grammar());
    let replay =
        replay_against_oracle(&words, &pg_parse::Morpher::new(grammar.clone(), usize::MAX));
    assert!(replay.mismatches.is_empty(), "{:?}", replay.mismatches);
    assert!(replay.checked > 0);
}

#[test]
fn class_order_normalization_sorts_members_and_keeps_negation_and_other_text() {
    assert_eq!(normalize_class_order("A+B|b[ea]t"), "A+B|b[ae]t");
    assert_eq!(normalize_class_order("|b[^ea]t[ou]"), "|b[^ae]t[ou]");
    assert_eq!(normalize_class_order("|bat"), "|bat");
    assert_eq!(normalize_class_order("|b[ea"), "|b[ea");
}

#[test]
fn signatures_equal_ignores_class_member_order_but_not_members_or_negation() {
    assert!(signatures_equal("|b[ae]t", "|b[ea]t"));
    assert!(signatures_equal("X|a;Y|b[ae]t", "Y|b[ea]t;X|a"));
    assert!(signatures_equal("-", "-"));
    assert!(!signatures_equal("|b[ae]t", "|b[ao]t"));
    assert!(!signatures_equal("|b[^ae]t", "|b[ae]t"));
    assert!(!signatures_equal("|b[ae]t", "|b[ae]t;|b[ae]t"));
    assert!(!signatures_equal("-", "|b[ae]t"));
}

fn temp_suite(tag: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("pg-calibration-guard-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_fixture(root: &Path, category: &str, name: &str, words_yaml: &str) {
    let dir = root.join(category).join(name);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("grammar.xml"), "<x/>").unwrap();
    std::fs::write(dir.join("words.yaml"), words_yaml).unwrap();
}

const CALIBRATION_HEADER_LINE: &str =
    "# kind: calibration (CALIBRATION ONLY: never run in conformance or engine test runs; see calibration/README.md)\n";

#[test]
fn no_discovered_fixture_is_calibration_material() {
    // Both roots, whatever scope the run claimed: the suite at its pin and the staged fixtures.
    let all = discover_scoped(ConformanceScope::All);
    assert!(!all.is_empty());
    let leaks = calibration_leaks(&all);
    assert!(
        leaks.is_empty(),
        "calibration reached enumeration: {leaks:#?}"
    );
    let staged = all_staged_fixtures();
    let leaks = calibration_leaks(&staged);
    assert!(leaks.is_empty(), "calibration staged: {leaks:#?}");
}

#[test]
fn the_scan_never_descends_into_a_calibration_folder() {
    let suite = temp_suite("folder");
    write_fixture(&suite, "calibration", "cal-big", CALIBRATION_HEADER_LINE);
    write_fixture(&suite, "edge-cases", "plain", "language: x\n");
    let mut out = Vec::new();
    scan_one_root(&suite, Root::Machine, &mut out);
    let leaks = calibration_leaks(&out);
    std::fs::remove_dir_all(&suite).unwrap();
    assert_eq!(
        out.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(),
        ["plain"]
    );
    assert!(leaks.is_empty());
}

#[test]
fn a_cal_named_fixture_or_a_calibration_header_is_a_leak() {
    let suite = temp_suite("leak");
    write_fixture(&suite, "edge-cases", "cal-sneaked", "language: x\n");
    write_fixture(&suite, "edge-cases", "headed", CALIBRATION_HEADER_LINE);
    write_fixture(
        &suite,
        "languages",
        "plain",
        "# kind: stress (not calibration)\nlanguage: x\n",
    );
    let mut out = Vec::new();
    scan_one_root(&suite, Root::Machine, &mut out);
    assert_eq!(out.len(), 3);
    let leaks = calibration_leaks(&out);
    std::fs::remove_dir_all(&suite).unwrap();
    assert_eq!(leaks.len(), 2, "{leaks:#?}");
    assert!(leaks.iter().any(|l| l.contains("cal-sneaked")));
    assert!(leaks.iter().any(|l| l.contains("headed")));
}

#[test]
fn only_a_leading_comment_makes_a_words_file_a_calibration_file() {
    assert!(words_yaml_declares_calibration(CALIBRATION_HEADER_LINE));
    assert!(words_yaml_declares_calibration(
        "\n# CALIBRATION ONLY\nlanguage: x\n"
    ));
    assert!(!words_yaml_declares_calibration(
        "language: x\n# CALIBRATION ONLY\n"
    ));
    assert!(!words_yaml_declares_calibration(
        "# kind: stress\nlanguage: x\n"
    ));
}

#[test]
fn upstream_line_forms() {
    let pr = "upstream: https://github.com/sillsdev/fieldworks-parser-conformance/pull/";
    assert!(staging_md_has_upstream_line(&format!("{pr}12")));
    assert!(!staging_md_has_upstream_line(&format!("{pr}0")));
    assert!(!staging_md_has_upstream_line(&format!("{pr}012")));
    assert!(!staging_md_has_upstream_line(&format!("{pr}1x")));
    assert!(staging_md_has_upstream_line(
        "x\nupstream: not-producible: row 22 no such shape\n"
    ));
    for bad in [
        "upstream: not-producible:",
        "upstream: not-producible: TBD",
        "upstream: not-producible: row 22",
        "upstream: not-producible: row 0 reason",
        "upstream: not-producible: row 07 reason",
        "Upstream PR: not opened",
        "upstream: https://github.com/x/y/pull/1",
    ] {
        assert!(!staging_md_has_upstream_line(bad), "{bad}");
    }
}

fn staged(dir: &Path, name: &str, staging_md: Option<&str>) -> FixtureRef {
    let d = dir.join("edge-cases").join(name);
    std::fs::create_dir_all(&d).unwrap();
    if let Some(s) = staging_md {
        std::fs::write(d.join("STAGING.md"), s).unwrap();
    }
    FixtureRef {
        root: Root::Staging,
        category: "edge-cases".into(),
        name: name.into(),
        dir: d,
    }
}

#[test]
fn staging_upstream_gate_paths() {
    let tmp = tempfile::tempdir().unwrap();
    let ok_md = "upstream: https://github.com/sillsdev/fieldworks-parser-conformance/pull/7\n";
    let clean = vec![
        staged(tmp.path(), "has-line", Some(ok_md)),
        staged(tmp.path(), "old", None),
    ];
    let baseline = parse_upstream_baseline("# c\nedge-cases/old\n");
    assert!(staging_upstream_violations(&clean, &baseline).is_empty());

    let unbaselined = vec![staged(tmp.path(), "new", Some("Upstream PR: pending\n"))];
    let v = staging_upstream_violations(&unbaselined, &Default::default());
    assert_eq!(v.len(), 1);
    assert_eq!(v[0].0, "edge-cases/new");
    assert!(v[0].1.contains("missing"));

    let gained = vec![staged(tmp.path(), "gained", Some(ok_md))];
    let b = parse_upstream_baseline("edge-cases/gained");
    let v = staging_upstream_violations(&gained, &b);
    assert_eq!(v.len(), 1);
    assert!(v[0].1.contains("remove it from the baseline"));

    let stale = parse_upstream_baseline("edge-cases/gone");
    let v = staging_upstream_violations(&[], &stale);
    assert_eq!(
        v,
        vec![(
            "edge-cases/gone".to_string(),
            "baseline entry has no staged fixture; remove it".to_string()
        )]
    );

    // STAGING.md that is a directory is an I/O error, not a missing line.
    let bad = staged(tmp.path(), "unreadable", None);
    std::fs::create_dir(bad.staging_md_path()).unwrap();
    let v = staging_upstream_violations(&[bad], &Default::default());
    assert!(v[0].1.starts_with("cannot read STAGING.md"), "{v:?}");
}

fn staging_expectation(fixture: &str) -> PanglossExpectation {
    PanglossExpectation {
        fixture: fixture.to_string(),
        word: "aat".into(),
        upstream: "[\"B|aat\", \"B|aat\"]".into(),
        pangloss: "[\"B|aat\"]".into(),
        divergence: "134".into(),
        note: String::new(),
    }
}

fn staging_mismatch() -> OracleMismatch {
    OracleMismatch {
        word: "aat".into(),
        what: "analysis multiset mismatch",
        got: "[\"B|aat\"]".into(),
        expected: "[\"B|aat\", \"B|aat\"]".into(),
    }
}

fn family_fixture(root: Root) -> FixtureRef {
    FixtureRef {
        root,
        category: "edge-cases".into(),
        name: "family-blocked-generation".into(),
        dir: PathBuf::new(),
    }
}

#[test]
fn a_staging_key_matches_only_the_staging_root() {
    let id = "edge-cases/family-blocked-generation";
    let staged = [staging_expectation(&format!("staging:{id}"))];
    let m = staging_mismatch();
    assert_eq!(
        pangloss_expectation_for(&staged, Root::Staging, id, &m),
        Some(0)
    );
    assert_eq!(
        pangloss_expectation_for(&staged, Root::Machine, id, &m),
        None
    );
    let plain = [staging_expectation(id)];
    assert_eq!(
        pangloss_expectation_for(&plain, Root::Staging, id, &m),
        None
    );
}

#[test]
fn an_unused_staging_key_is_stale_only_against_its_staged_fixture() {
    let staged = [staging_expectation(
        "staging:edge-cases/family-blocked-generation",
    )];
    let stale = |fixtures: &[FixtureRef], used: bool| {
        pangloss_expectation_violations(&staged, &[used], fixtures).len()
    };
    assert_eq!(stale(&[family_fixture(Root::Staging)], false), 1);
    assert_eq!(stale(&[family_fixture(Root::Staging)], true), 0);
    assert_eq!(
        stale(&[family_fixture(Root::Machine)], false),
        1,
        "a suite fixture never satisfies a staging key"
    );
}

/// A fixture under `tests/data/edge-cases`, kept outside both discovery roots.
fn local_edge_case_fixture(name: &str) -> FixtureRef {
    FixtureRef {
        root: Root::Staging,
        category: "edge-cases".to_string(),
        name: name.to_string(),
        dir: Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/data/edge-cases")
            .join(name),
    }
}

/// Replays a local fixture against its oracle rows and returns how many words it checked.
fn replay_local_fixture(name: &str) -> usize {
    let fixture = local_edge_case_fixture(name);
    let words = fixture.load_words_yaml();
    let grammar = std::sync::Arc::new(fixture.load_grammar());
    let replay =
        replay_against_oracle(&words, &pg_parse::Morpher::new(grammar.clone(), usize::MAX));
    assert!(
        replay.mismatches.is_empty(),
        "{name}: {:?}",
        replay.mismatches
    );
    replay.checked
}

/// The fixture's oracle rows are `hc.dll`'s, which has no deletion star, so they also replay with it off (`RemoveRedundantDeletionUnapplications` false).
fn replay_local_fixture_unpruned(name: &str) -> usize {
    let fixture = local_edge_case_fixture(name);
    let words = fixture.load_words_yaml();
    let grammar = std::sync::Arc::new(fixture.load_grammar());
    let morpher = pg_parse::EngineConfig::cli()
        .with_work_cap(usize::MAX)
        .with_redundant_deletions(Some(false))
        .build(grammar.clone());
    let replay = replay_against_oracle(&words, &morpher);
    assert!(
        replay.mismatches.is_empty(),
        "{name}: {:?}",
        replay.mismatches
    );
    replay.checked
}

/// The readings of `word` in the fixture's grammar under the default morpher (deletion star on), sorted.
fn pruned_readings(name: &str, word: &str) -> Vec<String> {
    let grammar = std::sync::Arc::new(local_edge_case_fixture(name).load_grammar());
    let mut readings: Vec<String> = pg_parse::Morpher::new(grammar.clone(), usize::MAX)
        .parse_word(word)
        .analyses
        .iter()
        .map(|(ids, surface)| format!("{ids}|{surface}"))
        .collect();
    readings.sort();
    readings
}

/// Guards the deletion-site prune with the deletion star off: `kana` keeps both hc.dll readings, R6;R7, when two deleted copies stack beside an optional node.
#[test]
fn deletion_analysis_keeps_both_gaps_beside_an_optional_trigger() {
    assert!(replay_local_fixture_unpruned("deletion-prune-optional-sites") > 0);
}

/// Guards the deletion-site prune with the deletion star off: a later-analysed insertion tells the two gaps apart, so "t" keeps root `ttti`.
#[test]
fn deletion_analysis_keeps_the_site_a_later_insertion_tells_apart() {
    assert_eq!(
        replay_local_fixture_unpruned("deletion-later-insert-between"),
        3
    );
}

/// With the default (deletion star, divergence 141) `kana` keeps both readings, R6 (root `kaniia`) and R7, with no other rule's optional node to supply the second `i`: the answer hc.dll gives, now for the right reason.
#[test]
fn the_deletion_star_gives_both_readings_of_kana() {
    assert_eq!(
        pruned_readings("deletion-prune-optional-sites", "kana"),
        ["R6|kana", "R7|kana"]
    );
    assert!(replay_local_fixture("deletion-prune-optional-sites") > 0);
}

/// With the default "t" keeps root `ttti` (R313), which hc.dll finds only beside an optional node of a later rule and machine#655 alone loses.
#[test]
fn the_deletion_star_keeps_the_root_ttti_of_t() {
    assert_eq!(
        pruned_readings("deletion-later-insert-between", "t"),
        ["R11|t", "R13|t", "R1|t", "R313|t", "R63|t"]
    );
    assert_eq!(replay_local_fixture("deletion-later-insert-between"), 3);
}

/// Guards the first-member root walk (#626 D1c): compound first members that start at the edge or after an optional segment, and a root the non-head productivity restriction rejects, keep C#'s readings.
#[test]
fn compound_first_members_after_optional_starts_keep_the_search_readings() {
    assert_eq!(
        replay_local_fixture("compound-first-member-after-optional-starts"),
        7
    );
}

/// Guards trigger lookahead: copies that stack beside a trigger no morpheme supplies still yield C#'s roots `kbb` and `kbbb`.
#[test]
fn deletion_analysis_keeps_copies_that_stack_beside_a_dead_trigger() {
    assert_eq!(replay_local_fixture("deletion-dead-trigger-stack"), 1);
}

const STATUS_YAML: &str = r#"
version: 1
exceptions:
  - case: edge-cases/a
    kind: pending-upstream
    ref: "sillsdev/FieldWorks#1"
    ref_type: pr
    affects: loader
    reason: "x"
  - case: edge-cases/metathesis-deletion-restores-segment-between-switches
    word: "ats"
    kind: reference-defect
    ref: "sillsdev/machine#649"
    ref_type: issue
    affects: engine
    reason: "no parse"
    intended: "PRE+R0|at+?s"
  - case: edge-cases/metathesis-skipped-optional-both-pairings
    word: "asa"
    kind: reference-defect
    ref: "sillsdev/machine#649"
    ref_type: issue
    affects: engine
    reason: "lacks one"
    intended: "PRE+R0|+?asa; R0|asa; R1|asa"
  - case: edge-cases/metathesis-swap-then-gap
    word: "+sp"
    kind: reference-defect
    ref: "sillsdev/machine#649"
    ref_type: issue
    affects: engine
    reason: "the reference parses it"
    intended: "no parse"
"#;

#[test]
fn only_word_rows_of_kind_reference_defect_are_read() {
    let rows = parse_reference_defect_rows(STATUS_YAML).unwrap();
    let words: Vec<_> = rows.iter().map(|r| r.word.as_str()).collect();
    assert_eq!(words, ["ats", "asa", "+sp"]);
}

/// PROTOCOL.md section 12: `variant` names a settings run of the word, `shapes` is a whole-case loader key; the same word may carry a default row and one row per variant.
#[test]
fn variant_and_shapes_keys_are_read_and_a_variant_row_is_its_own_row() {
    let yaml = r#"
version: 1
exceptions:
  - case: edge-cases/loader
    kind: pending-upstream
    ref: "jira:LT-1"
    ref_type: issue
    affects: loader
    reason: "x"
    shapes:
      - derivational-rule/subrule/RequiredEnvironments
  - case: edge-cases/cells
    word: gbb
    kind: reference-defect
    ref: "sillsdev/machine#679"
    ref_type: issue
    affects: engine
    reason: "default run"
    intended: "R0|gbb"
  - case: edge-cases/cells
    word: gbb
    variant: del-reapps-two
    kind: reference-defect
    ref: "sillsdev/machine#679"
    ref_type: issue
    affects: engine
    reason: "variant run"
    intended: "R0|gbb"
"#;
    let rows = parse_reference_defect_rows(yaml).unwrap();
    let keys: Vec<_> = rows.iter().map(ReferenceDefectRow::key).collect();
    assert_eq!(
        keys,
        [
            "edge-cases/cells gbb",
            "edge-cases/cells gbb@del-reapps-two"
        ]
    );
    assert_eq!(rows[0].variant, None);
    assert_eq!(rows[1].variant.as_deref(), Some("del-reapps-two"));
}

#[test]
fn an_intended_value_is_no_parse_or_signatures_joined_by_semicolon_space() {
    assert_eq!(intended_multiset("no parse"), Ok(Vec::new()));
    assert_eq!(
        intended_multiset("PRE+R0|+?asa; R0|asa; R0|asa"),
        Ok(vec![
            "PRE+R0|+?asa".to_string(),
            "R0|asa".to_string(),
            "R0|asa".to_string()
        ]),
        "repeats are kept"
    );
    for bad in [
        "",
        "R2 (and NU0+R2)",
        "R0|asa;R1|asa",
        "R0|asa; ",
        " R0|asa",
    ] {
        assert!(intended_multiset(bad).is_err(), "{bad:?}");
    }
}

#[test]
fn bracketed_classes_in_an_intended_value_compare_as_sets() {
    assert_eq!(
        intended_multiset("R0|b[ae]t; R1|[^ba]c"),
        intended_multiset("R1|[^ab]c; R0|b[ea]t"),
        "PROTOCOL.md section 4: class members are a set, entries a multiset"
    );
    assert_eq!(
        intended_multiset("R0|b[a(ch)e]t"),
        intended_multiset("R0|b[(ch)ea]t"),
        "a multi-character member sorts whole"
    );
    assert_ne!(
        intended_multiset("R0|b[a(ch)]t"),
        intended_multiset("R0|b[a(hc)]t")
    );
    assert_ne!(
        intended_multiset("R0|b[ae]t"),
        intended_multiset("R0|b[aei]t")
    );
}

#[test]
fn a_malformed_or_duplicate_reference_defect_row_is_refused() {
    let row = |extra: &str| {
        format!(
            "exceptions:\n  - case: c/x\n    word: w\n    kind: reference-defect\n    ref: r\n{extra}"
        )
    };
    assert!(
        parse_reference_defect_rows(&row("")).is_err(),
        "no intended"
    );
    assert!(parse_reference_defect_rows(&row("    intended: \"prose\"\n")).is_err());
    let ok = row("    intended: \"no parse\"\n");
    assert_eq!(parse_reference_defect_rows(&ok).unwrap().len(), 1);
    let twice = format!("{ok}{}", &ok["exceptions:\n".len()..]);
    assert!(
        parse_reference_defect_rows(&twice).is_err(),
        "same word twice"
    );
}

#[test]
fn wont_fix_marker_is_parsed_only_with_matching_issue_comment_url() {
    let yaml = r#"
version: 1
exceptions:
  - case: c/x
    word: wf_valid
    kind: reference-defect
    ref: "sillsdev/machine#727"
    reason: "Declined rule. Won't fix: https://github.com/sillsdev/machine/issues/727#issuecomment-123"
    intended: "R0|wf"
  - case: c/x
    word: wf_period
    kind: reference-defect
    ref: "sillsdev/machine#727"
    reason: "Won't fix: https://github.com/sillsdev/machine/issues/727#issuecomment-123."
    intended: "R0|wf"
  - case: c/x
    word: bare_url
    kind: reference-defect
    ref: "sillsdev/machine#727"
    reason: "Won't fix: https://github.com/"
    intended: "no parse"
  - case: c/x
    word: wrong_issue
    kind: reference-defect
    ref: "sillsdev/machine#727"
    reason: "Won't fix: https://github.com/sillsdev/machine/issues/728#issuecomment-123"
    intended: "no parse"
  - case: c/x
    word: pr_url
    kind: reference-defect
    ref: "sillsdev/machine#727"
    reason: "Won't fix: https://github.com/sillsdev/machine/pull/727#issuecomment-123"
    intended: "no parse"
  - case: c/x
    word: trailing_slash
    kind: reference-defect
    ref: "sillsdev/machine#727"
    reason: "Won't fix: https://github.com/sillsdev/machine/issues/727#issuecomment-123/extra"
    intended: "no parse"
  - case: c/x
    word: normal
    kind: reference-defect
    ref: "sillsdev/machine#649"
    reason: "Owner said won't fix later"
    intended: "no parse"
"#;
    let rows = parse_reference_defect_rows(yaml).unwrap();
    let got: Vec<(&str, bool)> = rows.iter().map(|r| (r.word.as_str(), r.wont_fix)).collect();
    assert_eq!(
        got,
        [
            ("wf_valid", true),
            ("wf_period", true),
            ("bare_url", false),
            ("wrong_issue", false),
            ("pr_url", false),
            ("trailing_slash", false),
            ("normal", false),
        ]
    );
}

#[test]
fn a_row_that_nothing_graded_is_reported() {
    let rows = parse_reference_defect_rows(STATUS_YAML).unwrap();
    let replayed: std::collections::BTreeSet<String> = [
        "edge-cases/metathesis-deletion-restores-segment-between-switches",
        "edge-cases/metathesis-skipped-optional-both-pairings",
        "edge-cases/metathesis-swap-then-gap",
    ]
    .map(String::from)
    .into();
    assert_eq!(
        ungraded_reference_defect_rows(&rows, &[true, false, false], &replayed),
        [
            "edge-cases/metathesis-skipped-optional-both-pairings asa",
            "edge-cases/metathesis-swap-then-gap +sp"
        ],
        "a `no parse` row is graded like any other"
    );
    assert!(ungraded_reference_defect_rows(&rows, &[true; 3], &replayed).is_empty());
    let none: std::collections::BTreeSet<String> = Default::default();
    assert!(
        ungraded_reference_defect_rows(&rows, &[false; 3], &none).is_empty(),
        "a case that was not replayed is not judged"
    );
}

#[test]
fn divergence_docs_and_rows_must_name_the_same_cases() {
    let rows = parse_reference_defect_rows(STATUS_YAML).unwrap();
    let doc = |text: &str| vec![("132.md".to_string(), text.to_string())];
    let all = "Reference-defect rows: `edge-cases/metathesis-deletion-restores-segment-between-switches`, `edge-cases/metathesis-skipped-optional-both-pairings`, `edge-cases/metathesis-swap-then-gap` (sillsdev/machine#649).";
    assert!(divergence_doc_row_violations(&rows, &[], &doc(all)).is_empty());
    let missing = divergence_doc_row_violations(
        &rows,
        &[],
        &doc("Reference-defect rows: `edge-cases/metathesis-swap-then-gap`."),
    );
    assert_eq!(missing.len(), 2, "{missing:?}");
    let closed = divergence_doc_row_violations(
        &rows,
        &[],
        &doc(&format!(
            "{all}\nReference-defect rows: `edge-cases/closed-case`."
        )),
    );
    assert_eq!(closed.len(), 1, "{closed:?}");
    assert!(closed[0].contains("closed-case"), "{closed:?}");
    let prose = divergence_doc_row_violations(
        &rows,
        &[],
        &doc(&format!(
            "{all}\nSee also `edge-cases/other`, mentioned in prose."
        )),
    );
    assert!(prose.is_empty(), "only marker lines count: {prose:?}");
    let pending = divergence_doc_row_violations(
        &rows,
        &["edge-cases/metathesis-swap-then-gap +sp"],
        &doc("Reference-defect rows: `edge-cases/metathesis-deletion-restores-segment-between-switches`, `edge-cases/metathesis-skipped-optional-both-pairings`."),
    );
    assert!(
        pending.is_empty(),
        "a pending row needs no entry yet: {pending:?}"
    );
    let pending = divergence_doc_row_violations(
        &rows,
        &["edge-cases/metathesis-swap-then-gap +sp"],
        &doc(all),
    );
    assert!(
        pending.is_empty(),
        "an entry may already name a pending case: {pending:?}"
    );
}
