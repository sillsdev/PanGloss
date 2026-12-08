use super::*;
use pg_grammar::grammar_health::check_grammar_health;
use pg_grammar::model::Grammar;
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Same clean, zero-diagnostics shape `fst_health.rs`'s own fixture uses.
const CLEAN_GRAMMAR_XML: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
<Name>GrammarHealthCleanFixture</Name>
<PartsOfSpeech><PartOfSpeech id="posV"><Name>V</Name></PartOfSpeech></PartsOfSpeech>
<CharacterDefinitionTable id="table1">
  <Name>Orthography</Name>
  <SegmentDefinitions>
    <SegmentDefinition id="segA"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
    <SegmentDefinition id="segK"><Representations><Representation>k</Representation></Representations></SegmentDefinition>
    <SegmentDefinition id="segT"><Representations><Representation>t</Representation></Representations></SegmentDefinition>
  </SegmentDefinitions>
</CharacterDefinitionTable>
<NaturalClasses></NaturalClasses>
<Strata>
  <Stratum characterDefinitionTable="table1">
    <Name>main</Name>
    <LexicalEntries>
      <LexicalEntry id="e1">
        <Allomorphs><Allomorph id="e1-1"><PhoneticShape>kat</PhoneticShape></Allomorph></Allomorphs>
        <Gloss>kat</Gloss>
      </LexicalEntry>
    </LexicalEntries>
  </Stratum>
</Strata>
  </Language>
</HermitCrabInput>
"#;

const PARTIAL_ENTRY_GRAMMAR_XML: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
<Name>GrammarHealthPartialFixture</Name>
<PartsOfSpeech><PartOfSpeech id="posV"><Name>V</Name></PartOfSpeech></PartsOfSpeech>
<CharacterDefinitionTable id="table1">
  <Name>Orthography</Name>
  <SegmentDefinitions>
    <SegmentDefinition id="segA"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
  </SegmentDefinitions>
</CharacterDefinitionTable>
<NaturalClasses></NaturalClasses>
<Strata>
  <Stratum characterDefinitionTable="table1">
    <Name>main</Name>
    <LexicalEntries>
      <LexicalEntry id="entry1" partial="true">
        <Allomorphs><Allomorph id="e1-1"><PhoneticShape>a</PhoneticShape></Allomorph></Allomorphs>
      </LexicalEntry>
    </LexicalEntries>
  </Stratum>
</Strata>
  </Language>
</HermitCrabInput>
"#;

const STORED_ANALYSIS_CODE: &str = "grammar.stored-analysis.no-longer-parses";
const INCOMPLETE_CODE: &str = "grammar.stored-analysis.incomplete";
const BUDGET_CODE: &str = "grammar.stored-analysis.budget-reached";
const EXTRA_CODE: &str = "grammar.stored-analysis.extra-reading";
static STORED_ANALYSIS_TEST_ID: AtomicUsize = AtomicUsize::new(0);

#[derive(Clone, Copy)]
struct StoredAnalysisFixture {
    wordform: &'static str,
    allomorph: &'static str,
    msa: &'static str,
    expected_surface: &'static str,
}

fn grammar(xml: &str) -> Grammar {
    pg_grammar::load(xml).unwrap_or_else(|e| panic!("fixture grammar failed to load: {e}"))
}

#[cfg(feature = "old-fst")]
#[test]
fn command_fst_analysis_is_explicit() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("grammar.xml");
    let output = dir.path().join("health.json");
    fs::write(&input, CLEAN_GRAMMAR_XML).unwrap();
    let args = [
        input.display().to_string(),
        "--out".to_string(),
        output.display().to_string(),
        "--fst".to_string(),
        "--stored-analyses=off".to_string(),
    ];
    let result = run_grammar_health(&args);
    result.unwrap();
    let value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(output).unwrap()).unwrap();
    assert_eq!(value["fst_checked"], true);
    assert_eq!(value["diagnostics"], serde_json::json!([]));
}

#[test]
fn clean_grammar_serializes_to_an_empty_versioned_report() {
    let g = grammar(CLEAN_GRAMMAR_XML);
    let report = check_grammar_health(&g, None).expect("clean grammar checks");
    assert!(report.is_empty());
    let json = render_json(&report).expect("empty diagnostics serialize");
    let report_value: serde_json::Value = serde_json::from_str(&json).expect("versioned report");
    assert_eq!(
        report_value["schemaVersion"],
        pg_grammar::grammar_health::report::GRAMMAR_HEALTH_SCHEMA_VERSION
    );
    assert!(report_value["diagnostics"].is_array());
    assert_eq!(
        render_level_counts(&report),
        "0 error(s), 0 warning(s), 0 info"
    );
}

#[test]
fn json_is_versioned_by_default() {
    let g = grammar(CLEAN_GRAMMAR_XML);
    let report = check_grammar_health(&g, None).expect("clean grammar checks");
    let json = render_json(&report).expect("structured diagnostics serialize");
    let value: serde_json::Value = serde_json::from_str(&json).expect("structured JSON");
    assert_eq!(
        value["schemaVersion"],
        pg_grammar::grammar_health::report::GRAMMAR_HEALTH_SCHEMA_VERSION
    );
    assert!(value["diagnostics"].is_array());
}

#[test]
fn command_emits_versioned_json_by_default() {
    let grammar_path = crate::test_scratch::root().join(format!(
        "pangloss-grammar-health-{}-input.xml",
        std::process::id()
    ));
    let output_path = grammar_path.with_extension("json");
    fs::write(&grammar_path, PARTIAL_ENTRY_GRAMMAR_XML).expect("write grammar fixture");

    let error = run_grammar_health(&[
        grammar_path.to_string_lossy().into_owned(),
        "--out".to_string(),
        output_path.to_string_lossy().into_owned(),
    ])
    .expect_err("a partial morpheme fails the command");
    assert!(error.contains("1 error(s)"), "{error}");
    let report: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&output_path).expect("read output"))
            .expect("the report is still written");
    assert_eq!(
        report["schemaVersion"],
        pg_grammar::grammar_health::report::GRAMMAR_HEALTH_SCHEMA_VERSION
    );
    assert!(report["diagnostics"].is_array());
    assert_eq!(report["diagnostics"][0]["level"], "error");
    assert_eq!(report["diagnostics"].as_array().unwrap().len(), 1);
    assert_eq!(report["locale"], "en");
    let finding = &report["diagnostics"][0];
    assert!(finding["explanation"]
        .as_str()
        .is_some_and(|text| !text.trim().is_empty()));
    assert_eq!(
        finding["help_path"],
        "docs/diagnostics/hc-stem-no-grammatical-category.md"
    );
    assert!(finding["help_body"]
        .as_str()
        .is_some_and(|text| text.contains("stem")));
    assert_eq!(finding["fieldworks_places"][0]["tool"], "lexiconEdit");
    assert_eq!(finding["subjects"][0]["status"], "object");

    let _ = fs::remove_file(grammar_path);
    let _ = fs::remove_file(output_path);
}

#[test]
fn command_includes_import_warnings_and_infers_fwdata_project() {
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../pg-fwdata/tests/data/fixture.fwdata");
    let xml = fs::read_to_string(&fixture).expect("read synthetic fixture");
    let xml = xml.replace(
        "guid=\"00000000-0000-0000-0000-0000000000ff\"",
        "guid=\"00000000-0000-0000-0000-000000000017\"",
    );
    let scratch = crate::test_scratch::root().join(format!(
        "pangloss-grammar-health-import-{}",
        std::process::id()
    ));
    fs::create_dir_all(&scratch).expect("create scratch directory");
    let grammar_path = scratch.join("fixture.fwdata");
    let output_path = scratch.join("report.json");
    fs::write(&grammar_path, xml).expect("write synthetic fixture");

    run_grammar_health(&[
        grammar_path.to_string_lossy().into_owned(),
        "--out".to_string(),
        output_path.to_string_lossy().into_owned(),
    ])
    .expect("provisional letters keep the fixture runnable");
    let report: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&output_path).expect("read output"))
            .expect("the report is still written");

    assert_eq!(
        report["schemaVersion"],
        pg_grammar::grammar_health::report::GRAMMAR_HEALTH_SCHEMA_VERSION
    );
    let error_count = report["diagnostics"]
        .as_array()
        .expect("diagnostics array")
        .iter()
        .filter(|diagnostic| diagnostic["level"] == "error")
        .count();
    assert_eq!(error_count, 0);
    let diagnostics = report["diagnostics"].as_array().unwrap();
    assert_eq!(diagnostics.len(), 5);
    let letters: Vec<_> = diagnostics
        .iter()
        .filter(|diagnostic| diagnostic["code"] == "provisional.letter")
        .collect();
    assert_eq!(letters.len(), 4);
    for letter in ["k", "r", "n", "s"] {
        let finding = letters
            .iter()
            .find(|finding| {
                finding["description"]
                    .as_str()
                    .unwrap()
                    .contains(&format!("letter '{letter}'"))
            })
            .expect("each missing letter has a finding");
        assert_eq!(finding["level"], "info");
    }
    assert_eq!(report["fieldworks_project"]["name"], "fixture");
    assert_eq!(report["fieldworks_project"]["source"], "fwdata_path");
    let warning = report["diagnostics"]
        .as_array()
        .expect("diagnostics array")
        .iter()
        .find(|diagnostic| diagnostic["code"] == "fwdata.unknown-morph-type-guid")
        .expect("unknown morph type import diagnostic");
    assert_eq!(warning["origin"], "import");
    assert_eq!(warning["level"], "warning");
    let description = warning["description"]
        .as_str()
        .expect("warning description");
    assert!(description.contains("'xxx'"));
    assert!(description.contains("unknown morph type"));
    assert!(description.contains("skipped"));
    assert_eq!(
        warning["guidance"],
        pg_grammar::grammar_health::import_catalog::import_warning_metadata(
            pg_snapshot::ImportWarningCode::FwdataUnknownMorphTypeGuid
        )
        .guidance
        .expect("warning metadata supplies guidance")
    );
    assert_eq!(warning["subjects"][0]["kind"], "MoForm");
    assert_eq!(warning["subjects"][0]["title"], "xxx");
    assert_eq!(warning["subjects"][0]["fieldworks"]["status"], "available");

    let named_output_path = scratch.join("named-report.json");
    run_grammar_health(&[
        grammar_path.to_string_lossy().into_owned(),
        "--out".to_string(),
        named_output_path.to_string_lossy().into_owned(),
        "--fw-project".to_string(),
        "  Chosen Project  ".to_string(),
    ])
    .expect("provisional letters also work with an explicit project name");
    let named_report: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&named_output_path).expect("read named output"))
            .expect("structured JSON");
    assert_eq!(named_report["fieldworks_project"]["name"], "Chosen Project");
    assert_eq!(named_report["fieldworks_project"]["source"], "argument");

    let (mut snapshot, _) = pg_fwdata::import_file(&grammar_path).unwrap();
    let allomorph = snapshot
        .lexicon
        .entries
        .iter_mut()
        .flat_map(|entry| &mut entry.allomorphs)
        .find(|allomorph| allomorph.forms.iter().any(|form| form.form == "kat"))
        .expect("the fixture contains the selected kat stem");
    let allomorph_guid = allomorph.guid.clone();
    allomorph.forms[0].form = "ka\u{0001}t".into();
    let control_path = scratch.join("control.json");
    let control_output = scratch.join("control-report.json");
    fs::write(&control_path, snapshot.to_json()).unwrap();
    let error = run_grammar_health(&[
        control_path.to_string_lossy().into_owned(),
        "--out".to_string(),
        control_output.to_string_lossy().into_owned(),
    ])
    .expect_err("the stem loses its only allomorph, which grammar-health reports as an error");
    assert!(error.contains("1 error(s)"), "{error}");
    let control_report: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(control_output).unwrap()).unwrap();
    let drops: Vec<_> = control_report["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|finding| finding["code"] == "grammar.allomorph.unsegmentable")
        .collect();
    assert_eq!(drops.len(), 1, "one warning per drop: {drops:?}");
    assert_eq!(drops[0]["level"], "warning");
    let errors: Vec<_> = control_report["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|finding| finding["level"] == "error")
        .map(|finding| finding["code"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(
        errors,
        ["grammar.msa.no-allomorphs"],
        "the load itself succeeded"
    );
    assert!(drops[0]["subjects"]
        .as_array()
        .unwrap()
        .iter()
        .any(|subject| {
            subject["fieldworks"]["guid"].as_str() == Some(allomorph_guid.as_str())
        }));

    let _ = fs::remove_dir_all(scratch);
}

fn append_stored_analyses(
    project: &str,
    writing_system: &str,
    analyses: &[StoredAnalysisFixture],
) -> String {
    let mut records = String::new();
    for (index, analysis) in analyses.iter().enumerate() {
        let wordform_guid = format!("e0000000-0000-0000-0000-{index:012x}");
        let analysis_guid = format!("f0000000-0000-0000-0000-{index:012x}");
        let bundle_guid = format!("c0000000-0000-0000-0000-{index:012x}");
        records.push_str(&format!(
            "<rt class=\"WfiWordform\" guid=\"{wordform_guid}\"><Form><AUni ws=\"{writing_system}\">{wordform}</AUni></Form><Analyses><objsur guid=\"{analysis_guid}\" t=\"r\" /></Analyses></rt>\
             <rt class=\"WfiAnalysis\" guid=\"{analysis_guid}\"><MorphBundles><objsur guid=\"{bundle_guid}\" t=\"o\" /></MorphBundles></rt>\
             <rt class=\"WfiMorphBundle\" guid=\"{bundle_guid}\"><Morph><objsur guid=\"{allomorph}\" t=\"r\" /></Morph><Msa><objsur guid=\"{msa}\" t=\"r\" /></Msa></rt>",
            wordform = analysis.wordform,
            allomorph = analysis.allomorph,
            msa = analysis.msa,
        ));
    }
    let insertion = project
        .rfind("</languageproject>")
        .expect("FieldWorks project has a root closing tag");
    let mut result = project.to_string();
    result.insert_str(insertion, &records);
    result
}

fn run_stored_analysis_health(
    label: &str,
    project: &str,
    writing_system: &str,
    analyses: &[StoredAnalysisFixture],
) -> serde_json::Value {
    run_stored_analysis_health_at(
        label,
        project,
        writing_system,
        analyses,
        crate::stored_analysis_health::Limits::DEFAULT,
        &[],
    )
}

fn run_stored_analysis_health_at(
    label: &str,
    project: &str,
    writing_system: &str,
    analyses: &[StoredAnalysisFixture],
    limits: crate::stored_analysis_health::Limits,
    extra_args: &[&str],
) -> serde_json::Value {
    let scratch = crate::test_scratch::root().join(format!(
        "pangloss-stored-analysis-{label}-{}-{}",
        std::process::id(),
        STORED_ANALYSIS_TEST_ID.fetch_add(1, Ordering::Relaxed),
    ));
    fs::create_dir_all(&scratch).expect("create stored-analysis fixture directory");
    let project_path = scratch.join("project.fwdata");
    let output_path = scratch.join("report.json");
    fs::write(
        &project_path,
        append_stored_analyses(project, writing_system, analyses),
    )
    .expect("write stored-analysis project");
    let mut args = vec![
        project_path.to_string_lossy().into_owned(),
        "--out".to_string(),
        output_path.to_string_lossy().into_owned(),
    ];
    args.extend(extra_args.iter().map(|arg| arg.to_string()));
    run_grammar_health_with_limits(&args, limits)
        .unwrap_or_else(|error| panic!("grammar health failed for {label}: {error}"));
    let report: serde_json::Value =
        serde_json::from_slice(&fs::read(&output_path).expect("read stored-analysis report"))
            .expect("stored-analysis report is JSON");
    fs::remove_dir_all(&scratch).expect("remove stored-analysis fixture directory");
    report
}

fn run_stored_analysis_health_with_synthesis_cap(
    project: &str,
    writing_system: &str,
    analyses: &[StoredAnalysisFixture],
    work_cap: usize,
) -> Vec<pg_grammar::grammar_health::diagnostic::GrammarHealthDiagnostic> {
    let scratch = crate::test_scratch::root().join(format!(
        "pangloss-stored-analysis-cap-{}-{}",
        std::process::id(),
        STORED_ANALYSIS_TEST_ID.fetch_add(1, Ordering::Relaxed),
    ));
    fs::create_dir_all(&scratch).expect("create capped stored-analysis fixture directory");
    let project_path = scratch.join("project.fwdata");
    fs::write(
        &project_path,
        append_stored_analyses(project, writing_system, analyses),
    )
    .expect("write capped stored-analysis project");
    let path = project_path.to_string_lossy().into_owned();
    let loaded = crate::load_grammar_impl(&path, false, crate::StatsIdentityRequest::None)
        .unwrap_or_else(|error| panic!("load capped stored-analysis fixture: {error}"));
    let diagnostics = crate::stored_analysis_health::check_with_options(
        &loaded.grammar,
        &loaded.stored_analyses,
        crate::stored_analysis_health::ANALYSIS_WORK_CAP,
        work_cap,
        1,
        None,
    )
    .expect("capped synthesis is reported as a finding");
    fs::remove_dir_all(&scratch).expect("remove capped stored-analysis fixture directory");
    diagnostics
}

/// Runs only the stored-analysis comparison, once per entry of `thread_counts`, on one loaded project.
fn compare_stored_analyses_at(
    project: &str,
    writing_system: &str,
    analyses: &[StoredAnalysisFixture],
    work_cap: usize,
    work_budget: Option<usize>,
    thread_counts: &[usize],
) -> Vec<Result<Vec<pg_grammar::grammar_health::diagnostic::GrammarHealthDiagnostic>, String>> {
    let scratch = crate::test_scratch::root().join(format!(
        "pangloss-stored-analysis-threads-{}-{}",
        std::process::id(),
        STORED_ANALYSIS_TEST_ID.fetch_add(1, Ordering::Relaxed),
    ));
    fs::create_dir_all(&scratch).expect("create threaded stored-analysis fixture directory");
    let project_path = scratch.join("project.fwdata");
    fs::write(
        &project_path,
        append_stored_analyses(project, writing_system, analyses),
    )
    .expect("write threaded stored-analysis project");
    let path = project_path.to_string_lossy().into_owned();
    let loaded = crate::load_grammar_impl(&path, false, crate::StatsIdentityRequest::None)
        .unwrap_or_else(|error| panic!("load threaded stored-analysis fixture: {error}"));
    assert_eq!(loaded.stored_analyses.len(), analyses.len());
    let results = thread_counts
        .iter()
        .map(|&threads| {
            crate::stored_analysis_health::check_with_options(
                &loaded.grammar,
                &loaded.stored_analyses,
                work_cap,
                work_cap,
                threads,
                work_budget,
            )
        })
        .collect();
    fs::remove_dir_all(&scratch).expect("remove threaded stored-analysis fixture directory");
    results
}

/// Distinct wordforms over the 08-rule-context inventory, each claiming the `muma` root analysis.
fn many_wordform_fixtures() -> Vec<StoredAnalysisFixture> {
    const WORDFORMS: [&str; 24] = [
        "muma", "xuma", "xmuma", "pupa", "xupa", "xpupa", "mu", "ma", "pu", "pa", "xu", "xa",
        "umu", "apa", "mupa", "puma", "xmupa", "xpuma", "mumu", "papa", "xxuma", "muxa", "amu",
        "upu",
    ];
    WORDFORMS
        .iter()
        .map(|&wordform| StoredAnalysisFixture {
            wordform,
            allomorph: "630dc2aa-eb27-4c92-8e55-15eb12c0db6b",
            msa: "cbb849b1-13ac-4b86-9a5a-a4a5e950d164",
            expected_surface: "pupa",
        })
        .collect()
}

#[test]
fn stored_analysis_comparison_is_identical_at_every_thread_count() {
    let analyses = many_wordform_fixtures();
    let results = compare_stored_analyses_at(
        &staged_underdefined_project("08-rule-context"),
        "en",
        &analyses,
        crate::stored_analysis_health::ANALYSIS_WORK_CAP,
        None,
        &[1, 2, 3, 8],
    );
    let sequential = results[0].as_ref().expect("sequential comparison succeeds");
    assert!(
        sequential.len() >= analyses.len() / 2,
        "the fixture must produce many findings to discriminate orderings: {}",
        sequential.len()
    );
    let wordform_order: Vec<_> = sequential
        .iter()
        .filter_map(|finding| finding.message.split("for wordform ").nth(1))
        .filter_map(|rest| rest.split(" (WfiWordform").next())
        .collect();
    let mut sorted = wordform_order.clone();
    sorted.sort();
    assert_eq!(wordform_order, sorted, "findings follow wordform order");
    for (result, threads) in results.iter().zip([1, 2, 3, 8]).skip(1) {
        assert_eq!(
            result.as_ref().expect("threaded comparison succeeds"),
            sequential,
            "{threads} threads diverged from the sequential comparison"
        );
    }
}

#[test]
fn stored_analysis_comparison_reports_every_capped_wordform_at_every_thread_count() {
    let analyses = many_wordform_fixtures();
    let results = compare_stored_analyses_at(
        &staged_underdefined_project("08-rule-context"),
        "en",
        &analyses,
        0,
        None,
        &[1, 2, 8],
    );
    let mut wordforms: Vec<_> = analyses.iter().map(|analysis| analysis.wordform).collect();
    wordforms.sort_unstable();
    let sequential = results[0]
        .as_ref()
        .expect("a capped comparison still completes");
    let reported: Vec<_> = sequential
        .iter()
        .map(|finding| {
            assert_eq!(finding.code.wire(), INCOMPLETE_CODE, "{}", finding.message);
            finding
                .message
                .split("for wordform \"")
                .nth(1)
                .and_then(|rest| rest.split('"').next())
                .expect("finding names its wordform")
        })
        .collect();
    assert_eq!(reported, wordforms, "one finding per wordform, in order");
    for (result, threads) in results.iter().zip([1, 2, 8]).skip(1) {
        assert_eq!(
            result
                .as_ref()
                .expect("a capped comparison still completes"),
            sequential,
            "{threads} threads diverged from the sequential comparison"
        );
    }
}

#[test]
fn grammar_health_reports_a_capped_wordform_and_compares_the_rest() {
    const WORK_CAP: usize = 200;
    let compared = [
        StoredAnalysisFixture {
            wordform: "muma",
            allomorph: "630dc2aa-eb27-4c92-8e55-15eb12c0db6b",
            msa: "cbb849b1-13ac-4b86-9a5a-a4a5e950d164",
            expected_surface: "pupa",
        },
        StoredAnalysisFixture {
            wordform: "xuma",
            allomorph: "b7002eed-ba64-4ec2-baa2-f877369b535b",
            msa: "1e40e644-88dd-4429-8a13-3fa5c49abd2f",
            expected_surface: "xupa",
        },
    ];
    let capped = StoredAnalysisFixture {
        wordform: "xpupa",
        allomorph: "391454a0-50fb-4cec-a965-26ef4db345f2",
        msa: "dfb85f97-d422-47ae-94b8-1b3dee2b8111",
        expected_surface: "xpupa",
    };
    let mut analyses = compared.to_vec();
    analyses.push(capped);
    let project = staged_underdefined_project("08-rule-context");
    let limits = crate::stored_analysis_health::Limits {
        work_cap: WORK_CAP,
        ..crate::stored_analysis_health::Limits::DEFAULT
    };
    let report = run_stored_analysis_health_at("capped", &project, "en", &analyses, limits, &[]);
    let uncapped = run_stored_analysis_health("uncapped", &project, "en", &compared);

    let diagnostics = report["diagnostics"].as_array().expect("diagnostic array");
    let incomplete: Vec<_> = diagnostics
        .iter()
        .filter(|diagnostic| diagnostic["code"] == INCOMPLETE_CODE)
        .collect();
    assert_eq!(incomplete.len(), 1, "{incomplete:#?}");
    let description = incomplete[0]["description"].as_str().expect("description");
    assert!(description.contains("wordform \"xpupa\""), "{description}");
    assert!(
        description.contains(&format!("per-word work cap ({WORK_CAP} work steps)")),
        "{description}"
    );
    assert_eq!(incomplete[0]["level"], "warning");
    assert_eq!(incomplete[0]["scope"], "object");
    let capped_row = word_row(&report, "xpupa");
    assert_eq!(capped_row["outcome"], "incomplete");
    assert_counts(capped_row, (1, 0, 0, 0));
    assert!(
        findings_with_code(&report, EXTRA_CODE)
            .iter()
            .all(|finding| !finding["description"].as_str().unwrap().contains("xpupa")),
        "a capped wordform has no extra finding"
    );

    let lost = |report: &serde_json::Value| -> Vec<serde_json::Value> {
        report["diagnostics"]
            .as_array()
            .expect("diagnostic array")
            .iter()
            .filter(|diagnostic| diagnostic["code"] == STORED_ANALYSIS_CODE)
            .cloned()
            .collect()
    };
    assert!(
        lost(&report)
            .iter()
            .all(|finding| !finding["description"].as_str().unwrap().contains("xpupa")),
        "the capped wordform is not reported as lost"
    );
    assert_eq!(
        lost(&report),
        lost(&uncapped),
        "the other wordforms are compared exactly as without the capped one"
    );
    assert_rule_attributed_findings(&report, &compared, "f6e5d881-e704-40d0-ad59-d1466817443b");
}

#[test]
fn stored_analysis_comparison_stops_at_its_work_budget_identically_at_every_thread_count() {
    let analyses = many_wordform_fixtures();
    let project = staged_underdefined_project("08-rule-context");
    let work_cap = crate::stored_analysis_health::ANALYSIS_WORK_CAP;
    let full = compare_stored_analyses_at(&project, "en", &analyses, work_cap, None, &[1])
        .remove(0)
        .expect("full comparison succeeds");
    assert!(full
        .iter()
        .all(|finding| { [STORED_ANALYSIS_CODE, EXTRA_CODE].contains(&finding.code.wire()) }));
    let mut wordforms: Vec<_> = analyses.iter().map(|analysis| analysis.wordform).collect();
    wordforms.sort_unstable();
    let mut cutoffs = BTreeSet::new();
    for budget in [1, 10, 30, 100, 300, 1_000, 3_000] {
        let results = compare_stored_analyses_at(
            &project,
            "en",
            &analyses,
            work_cap,
            Some(budget),
            &[1, 2, 8],
        );
        let sequential = results[0]
            .as_ref()
            .expect("a budgeted comparison completes");
        for (result, threads) in results.iter().zip([1, 2, 8]).skip(1) {
            assert_eq!(
                result.as_ref().expect("a budgeted comparison completes"),
                sequential,
                "budget {budget}: {threads} threads diverged from the sequential comparison"
            );
        }
        let (stopped, compared): (Vec<_>, Vec<_>) = sequential
            .iter()
            .partition(|finding| finding.code.wire() == BUDGET_CODE);
        assert!(stopped.len() <= 1, "budget {budget}: {stopped:#?}");
        let cutoff = stopped.first().map_or(wordforms.len(), |finding| {
            let first = finding
                .message
                .split("from \"")
                .nth(1)
                .and_then(|rest| rest.split('"').next())
                .expect("budget finding names the first uncompared wordform");
            let cutoff = wordforms
                .iter()
                .position(|wordform| *wordform == first)
                .expect("named wordform is a stored wordform");
            assert!(
                finding.message.contains(&format!(
                    "{} of {} wordforms",
                    wordforms.len() - cutoff,
                    wordforms.len()
                )),
                "{}",
                finding.message
            );
            assert_eq!(finding.subjects.len(), 1);
            assert_eq!(finding.subjects[0].kind, pg_snapshot::FwClass::Project);
            cutoff
        });
        assert!(cutoff >= 1, "the first wordform is always compared");
        let expected: Vec<_> = full
            .iter()
            .filter(|finding| {
                wordforms[..cutoff].iter().any(|wordform| {
                    finding
                        .message
                        .contains(&format!("for wordform {wordform:?}"))
                })
            })
            .collect();
        assert_eq!(
            compared, expected,
            "budget {budget}: compared words match the full run"
        );
        cutoffs.insert(cutoff);
    }
    assert!(
        cutoffs.contains(&1),
        "a one-unit budget compares only the first wordform"
    );
    assert!(
        cutoffs
            .iter()
            .any(|cutoff| *cutoff > 1 && *cutoff < wordforms.len()),
        "some budget stops mid-way: {cutoffs:?}"
    );
}

#[test]
fn grammar_health_stored_analyses_flag_selects_the_comparison() {
    let analyses = many_wordform_fixtures();
    let project = staged_underdefined_project("08-rule-context");
    let codes = |extra: &[&str]| -> Vec<String> {
        run_stored_analysis_health_at(
            "flag",
            &project,
            "en",
            &analyses,
            crate::stored_analysis_health::Limits::DEFAULT,
            extra,
        )["diagnostics"]
            .as_array()
            .expect("diagnostic array")
            .iter()
            .filter_map(|diagnostic| diagnostic["code"].as_str())
            .filter(|code| code.starts_with("grammar.stored-analysis."))
            .map(str::to_string)
            .collect()
    };
    let bounded = codes(&[]);
    assert!(!bounded.is_empty());
    assert_eq!(codes(&["--stored-analyses=bounded"]), bounded);
    assert_eq!(codes(&["--stored-analyses", "all"]), bounded);
    assert_eq!(codes(&["--stored-analyses=off"]), Vec::<String>::new());
    let error = run_grammar_health(&[
        "unused.fwdata".to_string(),
        "--stored-analyses=some".to_string(),
    ])
    .expect_err("an unknown comparison mode is refused");
    assert!(error.contains("bounded|all|off"), "{error}");
}

#[test]
fn grammar_health_writes_the_report_when_the_work_budget_is_spent() {
    let analyses = many_wordform_fixtures();
    let project = staged_underdefined_project("08-rule-context");
    let limits = crate::stored_analysis_health::Limits {
        work_budget: 1,
        ..crate::stored_analysis_health::Limits::DEFAULT
    };
    let report = run_stored_analysis_health_at("budget", &project, "en", &analyses, limits, &[]);
    let diagnostics = report["diagnostics"].as_array().expect("diagnostic array");
    let stopped: Vec<_> = diagnostics
        .iter()
        .filter(|diagnostic| diagnostic["code"] == BUDGET_CODE)
        .collect();
    assert_eq!(stopped.len(), 1, "{stopped:#?}");
    assert_eq!(stopped[0]["level"], "info");
    assert_eq!(stopped[0]["scope"], "project_settings");
    let description = stopped[0]["description"].as_str().expect("description");
    assert!(
        description.contains(&format!(
            "{} of {} wordforms",
            analyses.len() - 1,
            analyses.len()
        )),
        "{description}"
    );
    let full = run_stored_analysis_health_at(
        "budget-all",
        &project,
        "en",
        &analyses,
        limits,
        &["--stored-analyses=all"],
    );
    assert!(
        full["diagnostics"]
            .as_array()
            .expect("diagnostic array")
            .iter()
            .all(|diagnostic| diagnostic["code"] != BUDGET_CODE),
        "all ignores the budget"
    );
}

fn staged_underdefined_project(folder: &str) -> String {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../conformance-staging/underdefined")
        .join(folder)
        .join("fieldworks/project.fwdata");
    fs::read_to_string(&path).unwrap_or_else(|error| panic!("read {}: {error}", path.display()))
}

fn assert_rule_attributed_findings(
    report: &serde_json::Value,
    expected: &[StoredAnalysisFixture],
    rule_guid: &str,
) {
    let diagnostics = report["diagnostics"].as_array().expect("diagnostic array");
    let findings: Vec<_> = diagnostics
        .iter()
        .filter(|diagnostic| diagnostic["code"] == STORED_ANALYSIS_CODE)
        .collect();
    assert_eq!(findings.len(), expected.len(), "{findings:#?}");
    for analysis in expected {
        let finding = findings
            .iter()
            .find(|finding| {
                finding["description"]
                    .as_str()
                    .is_some_and(|text| text.contains(&format!("wordform {:?}", analysis.wordform)))
            })
            .unwrap_or_else(|| {
                panic!("missing finding for {:?}: {findings:#?}", analysis.wordform)
            });
        assert_eq!(finding["level"], "info");
        let description = finding["description"].as_str().expect("description");
        assert!(description.contains(analysis.allomorph), "{description}");
        assert!(description.contains(analysis.msa), "{description}");
        assert!(description.contains("probe-rewrite"), "{description}");
        assert!(description.contains(rule_guid), "{description}");
        assert!(
            description.contains(analysis.expected_surface),
            "{description}"
        );
        assert!(
            description.contains(&format!(
                "forward-synthesized surfaces: {:?}",
                analysis.expected_surface
            )),
            "{description}"
        );
        assert!(!description.contains("unattributed:"), "{description}");
    }
}

#[test]
fn grammar_health_attributes_rule_context_stored_analysis_losses() {
    let analyses = [
        StoredAnalysisFixture {
            wordform: "muma",
            allomorph: "630dc2aa-eb27-4c92-8e55-15eb12c0db6b",
            msa: "cbb849b1-13ac-4b86-9a5a-a4a5e950d164",
            expected_surface: "pupa",
        },
        StoredAnalysisFixture {
            wordform: "xuma",
            allomorph: "b7002eed-ba64-4ec2-baa2-f877369b535b",
            msa: "1e40e644-88dd-4429-8a13-3fa5c49abd2f",
            expected_surface: "xupa",
        },
        StoredAnalysisFixture {
            wordform: "xmuma",
            allomorph: "391454a0-50fb-4cec-a965-26ef4db345f2",
            msa: "dfb85f97-d422-47ae-94b8-1b3dee2b8111",
            expected_surface: "xpupa",
        },
    ];
    let report = run_stored_analysis_health(
        "08-rule-context",
        &staged_underdefined_project("08-rule-context"),
        "en",
        &analyses,
    );
    assert_rule_attributed_findings(&report, &analyses, "f6e5d881-e704-40d0-ad59-d1466817443b");
}

#[test]
fn grammar_health_attributes_featureless_rule_class_stored_analysis_losses() {
    let analyses = [
        StoredAnalysisFixture {
            wordform: "muma",
            allomorph: "099bb5b8-80ad-4673-8144-e6e0df7b1c67",
            msa: "22944e36-1b47-4b6a-83ef-dd23b444f738",
            expected_surface: "mupa",
        },
        StoredAnalysisFixture {
            wordform: "xuma",
            allomorph: "a7c08446-d98b-431c-b38a-d28ceadb4bee",
            msa: "d53918cb-330f-4068-b9bd-3dbde34e7349",
            expected_surface: "xupa",
        },
        StoredAnalysisFixture {
            wordform: "xmuma",
            allomorph: "6b13eb01-44e4-44ad-bc99-168adc22d63c",
            msa: "95814806-412e-4e8a-995a-0a57892891d4",
            expected_surface: "xmupa",
        },
    ];
    let report = run_stored_analysis_health(
        "12-featureless-rule-class",
        &staged_underdefined_project("12-featureless-rule-class"),
        "en",
        &analyses,
    );
    assert_rule_attributed_findings(&report, &analyses, "d2dbfb44-5405-45f6-8fde-60df386f8eaf");
    let findings = report["diagnostics"].as_array().expect("diagnostic array");
    for (wordform, ordinary_surface, actual_surface) in [
        ("muma", "xxxx", "mupa"),
        ("xuma", "xxxx", "xupa"),
        ("xmuma", "xxxxx", "xmupa"),
    ] {
        let description = findings
            .iter()
            .find(|finding| {
                finding["code"] == STORED_ANALYSIS_CODE
                    && finding["description"]
                        .as_str()
                        .is_some_and(|text| text.contains(&format!("wordform {wordform:?}")))
            })
            .expect("featureless wordform finding")["description"]
            .as_str()
            .expect("description");
        assert!(description.contains(actual_surface), "{description}");
        assert!(
            description.contains(&format!(
                "ordinary surface renderer displays {ordinary_surface:?}"
            )),
            "{description}"
        );
    }
}

#[test]
fn grammar_health_reports_unattributed_stored_analysis_loss_and_keeps_control() {
    const FIXTURE: &str = include_str!("../../../pg-fwdata/tests/data/fixture.fwdata");
    let analyses = [
        StoredAnalysisFixture {
            wordform: "kat",
            allomorph: "00000000-0000-0000-0000-000000000031",
            msa: "00000000-0000-0000-0000-000000000032",
            expected_surface: "kat",
        },
        StoredAnalysisFixture {
            wordform: "missing",
            allomorph: "00000000-0000-0000-0000-000000000031",
            msa: "00000000-0000-0000-0000-000000000032",
            expected_surface: "kat",
        },
    ];
    let fixed_fixture = FIXTURE.replace(
        "guid=\"00000000-0000-0000-0000-0000000000ff\"",
        "guid=\"00000000-0000-0000-0000-000000000017\"",
    );
    let no_rules_fixture = fixed_fixture.replace(
        "<objsur guid=\"00000000-0000-0000-0000-000000000018\" t=\"o\" />",
        "",
    );
    let report = run_stored_analysis_health("unattributed", &no_rules_fixture, "fx", &analyses);
    let findings: Vec<_> = report["diagnostics"]
        .as_array()
        .expect("diagnostic array")
        .iter()
        .filter(|diagnostic| diagnostic["code"] == STORED_ANALYSIS_CODE)
        .collect();
    assert_eq!(findings.len(), 1, "{findings:#?}");
    let description = findings[0]["description"].as_str().expect("description");
    assert!(
        description.contains("wordform \"missing\""),
        "{description}"
    );
    assert!(description.contains("unattributed:"), "{description}");
    assert!(
        description.contains("no authored phonological rule application"),
        "{description}"
    );
    assert!(
        description.contains("forward-synthesized surfaces: \"kat\""),
        "{description}"
    );
    assert!(!description.contains("wordform \"kat\""), "{description}");
}

/// A stored bundle naming an MSA that `<HC><MergeMSAs>` merged matches the parse of its representative.
#[test]
fn stored_analysis_naming_a_merged_msa_matches_its_representatives_parse() {
    const FIXTURE: &str = include_str!("../../../pg-fwdata/tests/data/fixture.fwdata");
    let fixture = FIXTURE
        .replace(
            "guid=\"00000000-0000-0000-0000-0000000000ff\"",
            "guid=\"00000000-0000-0000-0000-000000000017\"",
        )
        .replace(
            "<objsur guid=\"00000000-0000-0000-0000-000000000018\" t=\"o\" />",
            "",
        );
    let analyses = [StoredAnalysisFixture {
        wordform: "kat",
        allomorph: "00000000-0000-0000-0000-000000000031",
        msa: "00000000-0000-0000-0000-000000000042",
        expected_surface: "kat",
    }];
    let scratch = crate::test_scratch::root().join(format!(
        "pangloss-stored-analysis-merged-{}-{}",
        std::process::id(),
        STORED_ANALYSIS_TEST_ID.fetch_add(1, Ordering::Relaxed),
    ));
    fs::create_dir_all(&scratch).expect("create merged-MSA fixture directory");
    let project_path = scratch.join("project.fwdata");
    fs::write(
        &project_path,
        append_stored_analyses(&fixture, "fx", &analyses),
    )
    .expect("write merged-MSA project");
    let mut loaded = crate::load_grammar_impl(
        &project_path.to_string_lossy(),
        false,
        crate::StatsIdentityRequest::None,
    )
    .unwrap_or_else(|error| panic!("load merged-MSA fixture: {error}"));
    fs::remove_dir_all(&scratch).expect("remove merged-MSA fixture directory");
    let compare = |grammar: &std::sync::Arc<Grammar>| {
        crate::stored_analysis_health::check_with_options(
            grammar,
            &loaded.stored_analyses,
            crate::stored_analysis_health::ANALYSIS_WORK_CAP,
            crate::stored_analysis_health::ANALYSIS_WORK_CAP,
            1,
            None,
        )
        .expect("comparison runs")
    };
    let control = compare(&loaded.grammar);
    let count = |code: &str| {
        control
            .iter()
            .filter(|finding| finding.code.wire() == code)
            .count()
    };
    assert_eq!(control.len(), 2, "{control:#?}");
    assert_eq!(
        count(STORED_ANALYSIS_CODE),
        1,
        "control: the stored MSA is not the parsed one"
    );
    assert_eq!(
        count(EXTRA_CODE),
        1,
        "control: the parsed MSA is not approved"
    );
    std::sync::Arc::get_mut(&mut loaded.grammar)
        .expect("sole owner")
        .representative_msas
        .insert(
            "00000000-0000-0000-0000-000000000042".to_string(),
            "00000000-0000-0000-0000-000000000032".to_string(),
        );
    let findings = compare(&loaded.grammar);
    assert!(findings.is_empty(), "{findings:#?}");
}

#[test]
fn grammar_health_reports_synthesis_budget_as_unattributed() {
    let analysis = [StoredAnalysisFixture {
        wordform: "muma",
        allomorph: "630dc2aa-eb27-4c92-8e55-15eb12c0db6b",
        msa: "cbb849b1-13ac-4b86-9a5a-a4a5e950d164",
        expected_surface: "pupa",
    }];
    let diagnostics = run_stored_analysis_health_with_synthesis_cap(
        &staged_underdefined_project("08-rule-context"),
        "en",
        &analysis,
        0,
    );
    let finding = diagnostics
        .iter()
        .find(|diagnostic| diagnostic.code.wire() == STORED_ANALYSIS_CODE)
        .expect("stored-analysis finding");
    assert!(
        finding
            .message
            .contains("unattributed: synthesis work cap reached"),
        "{}",
        finding.message
    );
    assert!(!finding.message.contains("authored phonological rule"));
}

/// The `kat` fixture with a second entry spelled `kat`, so the wordform parses to two Readings.
fn homograph_project() -> String {
    const FIXTURE: &str = include_str!("../../../pg-fwdata/tests/data/fixture.fwdata");
    let homograph = r#"<rt class="LexEntry" guid="00000000-0000-0000-0000-000000000060">
<CitationForm><AUni ws="fx">kat</AUni></CitationForm>
<LexemeForm><objsur guid="00000000-0000-0000-0000-000000000061" t="o" /></LexemeForm>
<MorphoSyntaxAnalyses><objsur guid="00000000-0000-0000-0000-000000000062" t="o" /></MorphoSyntaxAnalyses>
</rt>
<rt class="MoStemAllomorph" guid="00000000-0000-0000-0000-000000000061" ownerguid="00000000-0000-0000-0000-000000000060">
<Form><AUni ws="fx">kat</AUni></Form>
<IsAbstract val="False" />
<MorphType><objsur guid="d7f713e8-e8cf-11d3-9764-00c04f186933" t="r" /></MorphType>
</rt>
<rt class="MoStemMsa" guid="00000000-0000-0000-0000-000000000062" ownerguid="00000000-0000-0000-0000-000000000060">
<PartOfSpeech><objsur guid="00000000-0000-0000-0000-00000000000b" t="r" /></PartOfSpeech>
</rt>
"#;
    let mut project = FIXTURE
        .replace(
            "guid=\"00000000-0000-0000-0000-0000000000ff\"",
            "guid=\"00000000-0000-0000-0000-000000000017\"",
        )
        .replace(
            "<objsur guid=\"00000000-0000-0000-0000-000000000018\" t=\"o\" />",
            "",
        );
    let end = project
        .rfind("</languageproject>")
        .expect("fixture has a root closing tag");
    project.insert_str(end, homograph);
    project
}

const KAT: StoredAnalysisFixture = StoredAnalysisFixture {
    wordform: "kat",
    allomorph: "00000000-0000-0000-0000-000000000031",
    msa: "00000000-0000-0000-0000-000000000032",
    expected_surface: "kat",
};
const KAT_HOMOGRAPH: StoredAnalysisFixture = StoredAnalysisFixture {
    allomorph: "00000000-0000-0000-0000-000000000061",
    msa: "00000000-0000-0000-0000-000000000062",
    ..KAT
};
/// An approved analysis of `kat` that names the other root, so it never parses.
const KAT_AS_RANNA: StoredAnalysisFixture = StoredAnalysisFixture {
    allomorph: "00000000-0000-0000-0000-000000000041",
    msa: "00000000-0000-0000-0000-000000000042",
    ..KAT
};

fn findings_with_code<'a>(report: &'a serde_json::Value, code: &str) -> Vec<&'a serde_json::Value> {
    report["diagnostics"]
        .as_array()
        .expect("diagnostic array")
        .iter()
        .filter(|diagnostic| diagnostic["code"] == code)
        .collect()
}

fn word_row<'a>(report: &'a serde_json::Value, wordform: &str) -> &'a serde_json::Value {
    report["stored_analysis_words"]
        .as_array()
        .unwrap_or_else(|| panic!("no stored_analysis_words in {report}"))
        .iter()
        .find(|row| row["wordform"] == wordform)
        .unwrap_or_else(|| panic!("no row for {wordform:?} in {report}"))
}

fn assert_counts(
    row: &serde_json::Value,
    (approved, matched, missing, extra): (u64, u64, u64, u64),
) {
    assert_eq!(row["approved"], approved, "{row}");
    assert_eq!(row["matched"], matched, "{row}");
    assert_eq!(row["missing"], missing, "{row}");
    assert_eq!(row["extra"], extra, "{row}");
}

#[test]
fn stored_analysis_check_reports_a_parsed_reading_no_approved_analysis_matches() {
    let report = run_stored_analysis_health("extra", &homograph_project(), "fx", &[KAT]);
    let extras = findings_with_code(&report, EXTRA_CODE);
    assert_eq!(extras.len(), 1, "{extras:#?}");
    assert_eq!(extras[0]["level"], "info");
    let description = extras[0]["description"].as_str().expect("description");
    assert!(description.contains("wordform \"kat\""), "{description}");
    assert!(
        description.contains(KAT_HOMOGRAPH.allomorph),
        "{description}"
    );
    assert!(description.contains(KAT_HOMOGRAPH.msa), "{description}");
    assert!(!description.contains(KAT.allomorph), "{description}");
    assert!(description.contains("divergence"), "{description}");
    assert!(findings_with_code(&report, STORED_ANALYSIS_CODE).is_empty());
    let row = word_row(&report, "kat");
    assert_eq!(row["outcome"], "extra");
    assert_counts(row, (1, 1, 0, 1));
}

#[test]
fn stored_analysis_check_reports_a_word_whose_approved_readings_all_parse_as_same() {
    let report =
        run_stored_analysis_health("same", &homograph_project(), "fx", &[KAT, KAT_HOMOGRAPH]);
    assert!(findings_with_code(&report, EXTRA_CODE).is_empty());
    assert!(findings_with_code(&report, STORED_ANALYSIS_CODE).is_empty());
    let row = word_row(&report, "kat");
    assert_eq!(row["outcome"], "same");
    assert_counts(row, (2, 2, 0, 0));
}

#[test]
fn stored_analysis_check_reports_a_word_with_both_a_missing_and_an_extra_reading() {
    let report =
        run_stored_analysis_health("both", &homograph_project(), "fx", &[KAT, KAT_AS_RANNA]);
    assert_eq!(findings_with_code(&report, EXTRA_CODE).len(), 1);
    assert_eq!(findings_with_code(&report, STORED_ANALYSIS_CODE).len(), 1);
    let row = word_row(&report, "kat");
    assert_eq!(row["outcome"], "missing_and_extra");
    assert_counts(row, (2, 1, 1, 1));
}

#[test]
fn stored_analysis_check_reports_a_word_with_only_a_missing_reading_as_missing() {
    let report = run_stored_analysis_health(
        "missing",
        &staged_underdefined_project("08-rule-context"),
        "en",
        &[StoredAnalysisFixture {
            wordform: "muma",
            allomorph: "630dc2aa-eb27-4c92-8e55-15eb12c0db6b",
            msa: "cbb849b1-13ac-4b86-9a5a-a4a5e950d164",
            expected_surface: "pupa",
        }],
    );
    assert!(findings_with_code(&report, EXTRA_CODE).is_empty());
    let row = word_row(&report, "muma");
    assert_eq!(row["outcome"], "missing");
    assert_counts(row, (1, 0, 1, 0));
}

#[test]
fn stored_analysis_word_rows_are_absent_when_the_comparison_is_off() {
    let report = run_stored_analysis_health_at(
        "off",
        &homograph_project(),
        "fx",
        &[KAT],
        crate::stored_analysis_health::Limits::DEFAULT,
        &["--stored-analyses", "off"],
    );
    assert!(report.get("stored_analysis_words").is_none(), "{report}");
    assert!(findings_with_code(&report, EXTRA_CODE).is_empty());
}

#[test]
fn partial_entry_grammar_reports_one_error_naming_its_code() {
    let g = grammar(PARTIAL_ENTRY_GRAMMAR_XML);
    let report = check_grammar_health(&g, None).expect("partial grammar checks");
    assert_eq!(report.len(), 1);
    let json = render_json(&report).expect("diagnostics serialize");
    assert!(json.contains("hc-stem-no-grammatical-category"));
    assert_eq!(
        render_level_counts(report.diagnostics()),
        "1 error(s), 0 warning(s), 0 info"
    );
}

#[test]
fn fieldworks_project_defaults_to_fwdata_stem_and_honors_override() {
    let inferred =
        fieldworks_project_for_path(r"C:\FieldWorks\Projects\Sena 3\Sena 3.fwdata", None);
    assert_eq!(
        inferred,
        FieldWorksProject {
            name: Some("Sena 3".to_string()),
            source: Some(FieldWorksProjectSource::FwdataPath),
        }
    );

    let explicit = fieldworks_project_for_path("project.fwdata", Some("Chosen Name"));
    assert_eq!(
        explicit,
        FieldWorksProject {
            name: Some("Chosen Name".to_string()),
            source: Some(FieldWorksProjectSource::Argument),
        }
    );

    assert_eq!(
        fieldworks_project_for_path("grammar.xml", None),
        FieldWorksProject::default()
    );
}

#[test]
fn fatal_conversion_issues_are_written_as_health_findings() {
    let scratch = tempfile::tempdir().unwrap();
    let path = scratch.path().join("unknown-provenance.json");
    let output = scratch.path().join("health.json");
    let mut snapshot = pg_snapshot::Snapshot::new(
        Default::default(),
        Default::default(),
        pg_snapshot::phonology::Phonology {
            boundary_markers: vec![pg_snapshot::phonology::BoundaryMarker {
                guid: "00000000-0000-0000-0000-000000000001".into(),
                name: "Morpheme boundary".into(),
                representations: vec![pg_snapshot::WsForm {
                    ws: "und".into(),
                    form: "+".into(),
                }],
            }],
            ..Default::default()
        },
        Default::default(),
        Default::default(),
    );
    snapshot.conversion_provenance = Default::default();
    fs::write(&path, snapshot.to_json()).unwrap();
    let error = run_grammar_health(&[
        path.to_string_lossy().into_owned(),
        "--out".to_string(),
        output.to_string_lossy().into_owned(),
    ])
    .expect_err("fatal conversion must remain a failure");
    assert!(error.contains("error(s)"), "{error}");
    let wire: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(output).unwrap()).unwrap();
    let findings = wire["diagnostics"].as_array().unwrap();
    let finding = findings
        .iter()
        .find(|finding| finding["code"] == "conversion.source-provenance-unknown")
        .expect("the compiler's fatal issue reaches grammar-health");
    assert_eq!(finding["level"], "error");
    assert!(!finding["guidance"].as_str().unwrap().is_empty());
}

#[test]
fn invalid_xml_is_reported_before_grammar_health_returns_failure() {
    let scratch = tempfile::tempdir().unwrap();
    let path = scratch.path().join("invalid.xml");
    let output = scratch.path().join("health.json");
    fs::write(&path, "<HermitCrabInput>").unwrap();
    run_grammar_health(&[
        path.to_string_lossy().into_owned(),
        "--out".to_string(),
        output.to_string_lossy().into_owned(),
    ])
    .expect_err("the invalid grammar remains unusable");
    let wire: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(output).unwrap()).unwrap();
    assert_eq!(wire["diagnostics"][0]["code"], "grammar.compile.failed");
    assert_eq!(wire["diagnostics"][0]["level"], "error");
}

#[cfg(feature = "old-fst")]
#[test]
fn fst_switch_and_auto_order_are_reachable_from_grammar_health() {
    let scratch = tempfile::tempdir().unwrap();
    let input = scratch.path().join("grammar.xml");
    let output = scratch.path().join("report.json");
    fs::write(
        &input,
        CLEAN_GRAMMAR_XML.replace(
            "<LexicalEntry id=\"e1\">",
            "<LexicalEntry id=\"e1\" partOfSpeech=\"posV\"> ",
        ),
    )
    .unwrap();
    run_grammar_health(&[
        input.to_string_lossy().into_owned(),
        "--out".to_string(),
        output.to_string_lossy().into_owned(),
        "--fst".into(),
        "--fst-strategy=auto".into(),
        "--fst-auto-order=factored,surface-enum".into(),
    ])
    .unwrap();
    let value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(output).unwrap()).unwrap();
    let report = &value["fst"]["profile"]["construction"];
    assert_eq!(report["selected"], "surface-enum");
    assert_eq!(report["attempts"][0]["strategy"], "factored");
    assert_eq!(report["attempts"][1]["strategy"], "surface-enum");
}

#[test]
fn atomic_write_replaces_an_existing_file_and_leaves_no_temporary() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("snapshot.json");
    fs::write(&target, "old contents that are longer than the new ones").unwrap();
    write_file_atomically(&target, b"new").unwrap();
    assert_eq!(fs::read_to_string(&target).unwrap(), "new");
    let names: Vec<_> = fs::read_dir(dir.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(names, vec![std::ffi::OsString::from("snapshot.json")]);
}
