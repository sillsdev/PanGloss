//! Each staged ad hoc prohibition case carries a LibLCM-authored `fieldworks/project.fwdata`; importing it and compiling it must give the analysis counts `words.yaml` records from C# `hc.dll` on the case's `grammar.xml`, because the FieldWorks compile step is where the ad hoc prohibition copies were lost (#99, #100).

use pg_grammar::compile::test_support::{compile_grammar, compile_output};

use pg_conformance_fixtures::require_fixture;
use pg_parse::{Morpher, ParseOptions};

/// Imports the case's FieldWorks witness and returns `(word, analysis count, expected count)` for every word in `words.yaml`.
fn witness_counts(case: &str) -> Vec<(String, usize, usize)> {
    let project = require_fixture("edge-cases", case)
        .dir
        .join("fieldworks")
        .join("project.fwdata");
    witness_counts_of(case, &project)
}

/// Like `witness_counts`, for a witness bundled here because the suite fixture carries no `fieldworks/` directory.
fn bundled_witness_counts(case: &str, bundled: &[u8]) -> Vec<(String, usize, usize)> {
    let temp = tempfile::tempdir().expect("temporary project directory");
    let project = temp.path().join("project.fwdata");
    std::fs::write(&project, bundled).expect("write bundled FieldWorks witness");
    witness_counts_of(case, &project)
}

/// A witness bundled with the former case's letters, checked against one cell of the folded suite case: the cell's words are spelled back into those letters, and `letters` is that cell's former-to-cell map.
fn bundled_cell_witness_counts(
    case: &str,
    cell: &str,
    letters: &[(&str, &str)],
    bundled: &[u8],
) -> Vec<(String, usize, usize)> {
    let temp = tempfile::tempdir().expect("temporary project directory");
    let project = temp.path().join("project.fwdata");
    std::fs::write(&project, bundled).expect("write bundled FieldWorks witness");
    let (snapshot, _report) = pg_fwdata::import_file(&project).unwrap();
    let (grammar, _warnings) = compile_grammar(&snapshot).unwrap();
    let morpher = Morpher::new(std::sync::Arc::new(grammar), usize::MAX);
    let marker = format!("[cell {cell}]");
    require_fixture("edge-cases", case)
        .load_words_yaml()
        .words
        .iter()
        .filter(|entry| {
            entry
                .note
                .as_deref()
                .is_some_and(|n| n.starts_with(&marker))
        })
        .map(|entry| {
            let former: String = entry
                .word
                .chars()
                .map(|c| {
                    let c = c.to_string();
                    letters
                        .iter()
                        .find(|(_, to)| *to == c)
                        .map_or(c, |(from, _)| from.to_string())
                })
                .collect();
            let out = morpher.parse_word_opts(&former, &ParseOptions::default());
            assert!(
                !out.invalid_shape && !out.capped && !out.timed_out && !out.guessed,
                "{case}/{former}: parse did not complete cleanly"
            );
            (former, out.structured.len(), entry.parses.len())
        })
        .collect()
}

fn witness_counts_of(case: &str, project: &std::path::Path) -> Vec<(String, usize, usize)> {
    let fixture = require_fixture("edge-cases", case);
    assert!(project.is_file(), "{case}: missing {}", project.display());
    let (snapshot, _report) = pg_fwdata::import_file(project).unwrap();
    let (grammar, _warnings) = compile_grammar(&snapshot).unwrap();
    let grammar = std::sync::Arc::new(grammar);
    let morpher = Morpher::new(grammar.clone(), usize::MAX);
    fixture
        .load_words_yaml()
        .words
        .iter()
        .map(|entry| {
            let out = morpher.parse_word_opts(&entry.word, &ParseOptions::default());
            assert!(
                !out.invalid_shape && !out.capped && !out.timed_out && !out.guessed,
                "{case}/{}: parse did not complete cleanly",
                entry.word
            );
            (entry.word.clone(), out.structured.len(), entry.parses.len())
        })
        .collect()
}

fn assert_witness_agrees(case: &str) {
    assert_counts_agree(case, witness_counts(case));
}

fn assert_bundled_witness_agrees(case: &str, bundled: &[u8]) {
    assert_counts_agree(case, bundled_witness_counts(case, bundled));
}

fn assert_counts_agree(case: &str, counts: Vec<(String, usize, usize)>) {
    assert!(
        counts.iter().any(|(_, _, expected)| *expected == 0)
            && counts.iter().any(|(_, _, expected)| *expected > 0),
        "{case}: a witness needs both prohibited words and controls"
    );
    let wrong: Vec<String> = counts
        .iter()
        .filter(|(_, got, expected)| got != expected)
        .map(|(word, got, expected)| format!("{word}: {got} analyses, C# has {expected}"))
        .collect();
    assert!(
        wrong.is_empty(),
        "{case}: the FieldWorks project disagrees with grammar.xml on {}",
        wrong.join("; ")
    );
}

#[test]
#[ignore = "the suite lists this witness stale in fieldworks-stale-witnesses.tsv until it is regenerated (fpc issue #2); broken, tracked by sillsdev/PanGloss#720"]
fn fieldworks_witness_of_variant_msa_copies_matches_the_oracle() {
    assert_witness_agrees("adhoc-prohibition-variant-msa-copies");
}

#[test]
#[ignore = "the suite lists this witness stale in fieldworks-stale-witnesses.tsv until it is regenerated (fpc issue #2); broken, tracked by sillsdev/PanGloss#720"]
fn fieldworks_witness_of_affix_environment_copies_matches_the_oracle() {
    assert_witness_agrees("adhoc-prohibition-affix-environment-copies");
}

#[test]
#[ignore = "the suite lists this witness stale in fieldworks-stale-witnesses.tsv until it is regenerated (fpc issue #2); broken, tracked by sillsdev/PanGloss#720"]
fn fieldworks_witness_of_variant_enclitic_first_matches_the_oracle() {
    assert_witness_agrees("adhoc-prohibition-variant-enclitic-first");
}

#[test]
fn fieldworks_witness_of_do_not_use_for_parsing_matches_the_unflagged_oracle() {
    // The project flags the `ta-` and `la` entries; grammar.xml is the unflagged oracle grammar (#154).
    let project = std::fs::read_to_string(
        require_fixture("edge-cases", "do-not-use-for-parsing-flag-ignored")
            .dir
            .join("fieldworks")
            .join("project.fwdata"),
    )
    .unwrap();
    assert_eq!(
        project
            .matches(r#"<DoNotUseForParsing val="True" />"#)
            .count(),
        2
    );
    assert_witness_agrees("do-not-use-for-parsing-flag-ignored");
}

#[test]
fn fieldworks_witness_of_default_vernacular_only_forms_matches_the_oracle() {
    // The project has `fx` (default) and `fs` writing systems; the fs-only stem and suffix must be dropped as HCLoader drops them (#594).
    let project: &[u8] = include_bytes!("data/vernacular-default-ws-only/project.fwdata");
    assert!(String::from_utf8_lossy(project).contains("<Uni>fx</Uni>\n<Uni>fs</Uni>"));
    assert_bundled_witness_agrees("vernacular-default-ws-only", project);
}

#[test]
fn phoneme_with_only_a_non_default_representation_is_dropped_as_hcloader_drops_it() {
    // HCLoader logs InvalidPhoneme and leaves out a phoneme whose default-writing-system representation is empty (#594).
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("project.fwdata");
    std::fs::write(
        &path,
        include_bytes!("data/vernacular-default-ws-only/project.fwdata"),
    )
    .unwrap();
    let (snapshot, _report) = pg_fwdata::import_file(&path).unwrap();
    let out = compile_output(&snapshot).unwrap();
    let dropped: Vec<_> = out
        .issues
        .iter()
        .filter(|i| i.code == pg_snapshot::ImportWarningCode::PhonemeNoRepresentation)
        .collect();
    assert_eq!(
        dropped.len(),
        1,
        "only the fs-only phoneme is dropped: {dropped:?}"
    );
}

#[test]
fn project_without_a_vernacular_writing_system_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("project.fwdata");
    let project = String::from_utf8(
        include_bytes!("data/vernacular-default-ws-only/project.fwdata").to_vec(),
    )
    .unwrap()
    .replace("<Uni>fx</Uni>\n<Uni>fs</Uni>", "");
    std::fs::write(&path, project).unwrap();
    let (snapshot, _report) = pg_fwdata::import_file(&path).unwrap();
    let error = compile_grammar(&snapshot).map(|_| ()).expect_err("refused");
    assert!(
        error.to_string().contains("no vernacular writing system"),
        "{error}"
    );
}

#[test]
fn fieldworks_witness_of_complex_form_ref_variant_matches_the_oracle() {
    assert_counts_agree(
        "variant-complex-form-ref-senseless-entry",
        bundled_cell_witness_counts(
            "variant-complex-form-ref-senseless-entry",
            "cf",
            &[],
            include_bytes!("data/variant-complex-form-ref-senseless-entry/project.fwdata"),
        ),
    );
}

#[test]
fn fieldworks_witness_of_clitic_typed_variant_matches_the_oracle() {
    assert_counts_agree(
        "variant-clitic-typed-form",
        bundled_cell_witness_counts(
            "variant-complex-form-ref-senseless-entry",
            "ct",
            &[("a", "h"), ("e", "j"), ("k", "l"), ("t", "n"), ("u", "p")],
            include_bytes!("data/variant-clitic-typed-form/project.fwdata"),
        ),
    );
}

#[test]
fn fieldworks_witness_of_empty_required_template_slot_parses_like_the_oracle() {
    let case = "empty-required-template-slot";
    const BUNDLED_PROJECT: &[u8] =
        include_bytes!("data/empty-required-template-slot/project.fwdata");
    let has_suite_override = std::env::var_os(pg_conformance_fixtures::SUITE_ENV)
        .filter(|path| !path.is_empty())
        .is_some();
    let temp = if has_suite_override {
        None
    } else {
        Some(tempfile::tempdir().expect("temporary project directory"))
    };
    let fixture = has_suite_override.then(|| require_fixture("edge-cases", case));
    let project = if let Some(fixture) = &fixture {
        assert!(matches!(
            fixture.root,
            pg_conformance_fixtures::Root::Machine
        ));
        let override_root = pg_conformance_fixtures::suite_root();
        assert!(fixture.dir.starts_with(&override_root));
        assert!(fixture.dir.join("grammar.xml").is_file());
        assert!(fixture.dir.join("words.yaml").is_file());
        let external_project = fixture.dir.join("fieldworks/project.fwdata");
        let external_bytes = std::fs::read(&external_project).unwrap_or_else(|error| {
            panic!(
                "{case}: HC_CONFORMANCE_SUITE override is missing {}: {error}",
                external_project.display()
            )
        });
        assert_eq!(
            external_bytes, BUNDLED_PROJECT,
            "{case}: HC_CONFORMANCE_SUITE witness differs from the bundled regression witness"
        );
        external_project
    } else {
        let project = temp.as_ref().unwrap().path().join("project.fwdata");
        std::fs::write(&project, BUNDLED_PROJECT).expect("write bundled FieldWorks witness");
        project
    };

    let (snapshot, _report) = pg_fwdata::import_file(&project).unwrap();
    let (grammar, warnings) = compile_grammar(&snapshot).unwrap();
    let grammar = std::sync::Arc::new(grammar);
    let morpher = Morpher::new(grammar.clone(), usize::MAX);
    let actual: std::collections::BTreeMap<_, _> = ["amonu", "monu", "monua"]
        .into_iter()
        .map(|word| {
            let out = morpher.parse_word_opts(word, &ParseOptions::default());
            assert!(
                !out.invalid_shape && !out.capped && !out.timed_out && !out.guessed,
                "{case}/{word}: parse did not complete cleanly"
            );
            (word.to_string(), (out.structured.len(), out.signature()))
        })
        .collect();
    assert_eq!(
        actual
            .iter()
            .map(|(word, (count, _))| (word.clone(), *count))
            .collect::<std::collections::BTreeMap<_, _>>(),
        [
            ("amonu".to_string(), 0),
            ("monu".to_string(), 1),
            ("monua".to_string(), 1)
        ]
        .into_iter()
        .collect(),
        "{case}: unexpected parse counts from the FieldWorks project"
    );
    println!("{case} actual counts/signatures: {actual:#?}");

    let incomplete_slot = warnings
        .iter()
        .find(|warning| warning.code == "grammar.template.slot-no-rules")
        .unwrap_or_else(|| panic!("{case}: missing grammar.template.slot-no-rules warning"));
    let title = pg_snapshot::ImportWarningCode::ALL
        .iter()
        .find(|code| code.wire() == incomplete_slot.code)
        .map(|code| {
            pg_grammar::grammar_health::import_catalog::import_warning_metadata((*code).clone())
                .group_name
        });
    assert_eq!(title, Some("Incomplete affix slot"));
    println!(
        "{case} warning: title={}, full={incomplete_slot:#?}",
        title.unwrap(),
    );
    assert_eq!(
        incomplete_slot.message,
        "Incomplete affix slot 'slotEmptyRequired' in affix template 'probeTemplate': it has no loaded inflectional affixes, so parsing skips it."
    );

    if let Some(fixture) = fixture {
        let words = fixture.load_words_yaml();
        let expected_counts: std::collections::BTreeMap<_, _> = words
            .words
            .iter()
            .map(|word| (word.word.clone(), word.parses.len()))
            .collect();
        assert_eq!(
            expected_counts,
            [
                ("amonu".to_string(), 0),
                ("monu".to_string(), 1),
                ("monua".to_string(), 1)
            ]
            .into_iter()
            .collect(),
            "{case}: C# fixture rows or counts differ from the required regression"
        );
        for word in &words.words {
            if let Some((_, signature)) = actual.get(&word.word) {
                assert!(
                    pg_conformance_fixtures::signatures_equal(
                        signature,
                        &word.expected_signature()
                    ),
                    "{case}/{}: PanGloss signature {signature:?} differs from C# fixture signature {:?}",
                    word.word,
                    word.expected_signature()
                );
            }
        }
        println!(
            "{case} C# fixture signatures: {:#?}",
            words
                .words
                .iter()
                .map(|word| (&word.word, word.expected_signature()))
                .collect::<Vec<_>>()
        );
    }
}
