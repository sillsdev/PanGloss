//! Portable evidence gate for the four promoted synthetic conformance grammars: invokes the production CLI and derives word lists from each checked-in words.yaml.

use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn repo_file(relative: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("..")
        .join(relative)
}

/// Asserts a report's pruning ledger accounts for every generated candidate, so a tightened applicability predicate moves an instance between buckets rather than making it vanish.
fn accounted_pruning(report: &Value, label: &str) -> Value {
    let pruning = &report["pruning"];
    let accounted = [
        "declared_not_searched",
        "inapplicable",
        "duplicates",
        "materialization_rejects",
        "capability_rejected",
        "evaluated",
        "budget_pruned",
    ]
    .into_iter()
    .map(|key| {
        pruning[key]
            .as_u64()
            .unwrap_or_else(|| panic!("{label}: pruning ledger is missing {key}"))
    })
    .sum::<u64>();
    assert_eq!(
        pruning["generated"].as_u64().unwrap(),
        accounted,
        "{label}: pruning ledger does not account for every generated candidate: {pruning:?}"
    );
    pruning.clone()
}

fn suite_dir(fixture: &str) -> String {
    format!("conformance/{fixture}")
}

fn word_file(fixture: &str, root: &Path) -> PathBuf {
    word_file_from(
        &format!("{}/words.yaml", suite_dir(fixture)),
        fixture,
        root,
        |words| words,
    )
}

fn word_file_from(
    relative: &str,
    fixture: &str,
    root: &Path,
    select: impl FnOnce(Vec<String>) -> Vec<String>,
) -> PathBuf {
    let yaml = fs::read_to_string(repo_file(relative)).expect("read fixture words.yaml");
    let words = yaml
        .lines()
        .filter_map(|line| line.trim().strip_prefix("- word:"))
        .map(|word| word.trim().trim_matches(['\"', '\'']).to_owned())
        .collect::<Vec<_>>();
    let words = select(words);
    assert!(!words.is_empty(), "fixture must contain words: {fixture}");
    let path = root.join(fixture.replace('/', "-") + ".txt");
    fs::write(&path, words.join("\n") + "\n").expect("write derived word list");
    path
}

fn run_fixture(fixture: &str, root: &Path) -> Value {
    let words = word_file(fixture, root);
    let grammar = repo_file(&format!("{}/grammar.xml", suite_dir(fixture)));
    optimize(fixture, grammar, words, root)
}

/// One cell of a merged suite case, written out as the grammar and word list it was before the merge.
fn run_cell(cell: &pg_conformance_fixtures::SuiteCell, label: &str, root: &Path) -> Value {
    let stem = label.replace('/', "-");
    let grammar = root.join(format!("{stem}.xml"));
    fs::write(&grammar, cell.load_grammar_xml()).expect("write the isolated cell grammar");
    let words = cell
        .load_words_yaml()
        .words
        .into_iter()
        .map(|entry| entry.word)
        .collect::<Vec<_>>();
    assert!(!words.is_empty(), "cell must contain words: {label}");
    let word_path = root.join(format!("{stem}-cell.txt"));
    fs::write(&word_path, words.join("\n") + "\n").expect("write the cell word list");
    optimize(label, grammar, word_path, root)
}

fn optimize(fixture: &str, grammar: PathBuf, words: PathBuf, root: &Path) -> Value {
    let out = root.join(fixture.replace('/', "-"));
    let status = Command::new(env!("CARGO_BIN_EXE_pangloss"))
        .args([
            "recipe-optimize",
            grammar.to_str().unwrap(),
            words.to_str().unwrap(),
            "--out",
            out.to_str().unwrap(),
            "--seed",
            "17",
            // Sized to the registry, not a historical count: at 8 evaluations this fixture reported budget-exhausted once the registry grew a second whole-grammar compiler.
            "--candidates",
            "32",
            "--evaluations",
            "64",
        ])
        .status()
        .expect("production recipe-optimize must start");
    assert!(status.success(), "recipe-optimize failed for {fixture}");
    serde_json::from_str(&fs::read_to_string(out.join("report.json")).unwrap()).unwrap()
}

fn run_template_characterization(root: &Path, search_all_families: bool) -> Value {
    let fixture = "edge-cases/backend-template-generic";
    let out = root.join(fixture.replace('/', "-"));
    let words = word_file_from(
        "conformance-staging/edge-cases/backend-template-generic/words.yaml",
        fixture,
        root,
        |words| {
            // Deliberately uses the C(12, 0)=1 boundary; the C(12, 6)/C(12, 12) cases stay in the promoted full-HC oracle, outside this bounded pilot.
            vec![words.first().unwrap().clone()]
        },
    );
    let grammar = repo_file("conformance-staging/edge-cases/backend-template-generic/grammar.xml");
    let mut command = Command::new(env!("CARGO_BIN_EXE_pangloss"));
    command.args([
        "recipe-optimize",
        grammar.to_str().unwrap(),
        words.to_str().unwrap(),
        "--out",
        out.to_str().unwrap(),
        "--seed",
        "17",
        // Same reason as `run_fixture`: sized to the registry, not to a historical count.
        "--candidates",
        "32",
        "--evaluations",
        "64",
        "--elapsed-ns",
        "5000000000",
    ]);
    if search_all_families {
        command.arg("--search-all-families");
    }
    let status = command
        .status()
        .expect("bounded template characterization must start");
    assert!(
        status.success(),
        "bounded template characterization must complete"
    );
    serde_json::from_str(&fs::read_to_string(out.join("report.json")).unwrap()).unwrap()
}

#[test]
fn four_promoted_grammars_have_truthful_recipe_evidence() {
    let root = crate::scratch_support::root().join(format!(
        "pangloss-four-grammar-recipe-evidence-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();

    // The suite folded the retired non-first-allomorph case into a merged circumfix case; the pins below belong to that one cell.
    let scalar = run_cell(
        &pg_conformance_fixtures::SuiteCell {
            case: "circumfix-infix-interior-action-precedence",
            suffix: "non-first-allomorph",
            letters: &[],
        },
        "edge-cases/circumfix-non-first-allomorph-selection",
        &root,
    );
    assert_eq!(scalar["termination"], "complete");
    assert_eq!(scalar["counts"]["feasible"]["kind"], "exact");
    // One candidate survives: the baseline. The rewrite families that made more are inapplicable here and the one whole-grammar compiler is the baseline's own, so its duplicate is dropped.
    assert_eq!(scalar["counts"]["feasible"]["value"], 1);
    assert_eq!(scalar["pruning"]["confirmed"], 1);
    assert!(scalar["usage"]["memory_peak"].as_u64().unwrap() > 0);
    assert_eq!(scalar["replay_parameters"]["beam_width"], "16");
    assert_eq!(scalar["replay_parameters"]["pilot_candidate_cap"], "8");
    assert_eq!(scalar["replay_parameters"]["search_all_families"], "false");
    accounted_pruning(&scalar, "circumfix-non-first-allomorph-selection");
    assert_eq!(scalar["candidates"].as_array().unwrap().len(), 1);
    assert_eq!(
        scalar["candidates"][0]["backend_id"], "surface-probe-morphology|topology=baseline",
        "the baseline must be the one evaluated candidate"
    );
    let scalar_out = root.join("edge-cases-circumfix-non-first-allomorph-selection");
    for artifact in [
        "report.json",
        "report.md",
        "baseline.plan.json",
        "baseline.plan.mmd",
        "winner.plan.json",
        "winner.plan.mmd",
    ] {
        assert!(scalar_out.join(artifact).is_file(), "missing {artifact}");
    }
    let baseline_plan: Value =
        serde_json::from_str(&fs::read_to_string(scalar_out.join("baseline.plan.json")).unwrap())
            .unwrap();
    let winner_plan: Value =
        serde_json::from_str(&fs::read_to_string(scalar_out.join("winner.plan.json")).unwrap())
            .unwrap();
    assert_eq!(scalar["baseline"], baseline_plan["root"]);
    // The only strategy is the baseline's own, so the winner is the baseline and its id carries no strategy suffix.
    assert_eq!(scalar["winner_strategy"], "tuned-surface-probed");
    let winner_id = scalar["winner"].as_str().expect("a winner id");
    assert_eq!(
        winner_plan["root"], baseline_plan["root"],
        "the winner must carry the baseline plan verbatim"
    );
    assert_eq!(scalar["winner"], scalar["baseline"]);
    assert!(scalar["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .any(|candidate| candidate["id"] == winner_id));

    let mpr = run_fixture("edge-cases/mpr-gated-exception", &root);
    assert_eq!(mpr["pruning"]["confirmed"], 0);
    assert!(mpr["winner"].is_null());
    let candidates = mpr["candidates"].as_array().unwrap();
    assert!(!candidates.is_empty());
    for candidate in candidates {
        assert_eq!(candidate["certification"]["status"], "build-failed");
        assert!(candidate["certification"]["reason"]
            .as_str()
            .unwrap()
            .contains("singleton spelling proof"));
        assert_eq!(candidate["score"]["proposals"], 0);
    }

    // The known recall gap must refuse construction before certification can publish incomplete proposals.
    let metathesis = run_fixture("languages/metathesis-phase-isolation", &root);
    let metathesis_statuses: Vec<&str> = metathesis["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .map(|candidate| candidate["certification"]["status"].as_str().unwrap_or(""))
        .collect();
    assert!(
        !metathesis_statuses.is_empty() && !metathesis_statuses.contains(&"full-hc-confirmed"),
        "metathesis-phase-isolation no longer confirms on the one remaining backend: {metathesis_statuses:?}"
    );
    assert_eq!(metathesis_statuses, ["build-failed"]);
    let refusal = metathesis["candidates"][0]["certification"]["reason"]
        .as_str()
        .unwrap();
    assert!(refusal.contains("surface-probe.proposal-recall"));
    assert!(refusal.contains("surface-peeled reduplication followed by phonology"));
    assert_eq!(metathesis["candidates"][0]["score"]["proposals"], 0);

    // Corpus accounting remains complete even when the grammar refuses construction.
    for fixture in ["languages/polysynthetic-stratal-derivation-chain"] {
        let report = run_fixture(fixture, &root);
        let candidates = report["candidates"].as_array().unwrap();
        assert!(!candidates.is_empty(), "{fixture}: no candidates evaluated");
        // The run must publish the corpus ledger it derived from the raw words file, or "zero exclusions" would be indistinguishable from a pre-filtered word list.
        let corpus = &report["corpus"];
        assert!(
            corpus.is_object(),
            "{fixture}: the report must carry its corpus eligibility ledger, got {corpus:?}"
        );
        let requested = corpus["requested"].as_u64().unwrap();
        let raw_lines = fs::read_to_string(word_file(fixture, &root))
            .unwrap()
            .lines()
            .filter(|line| !line.trim().is_empty())
            .count() as u64;
        assert_eq!(
            requested, raw_lines,
            "{fixture}: the ledger must account for every RAW corpus line"
        );
        assert_eq!(
            requested,
            corpus["included"].as_u64().unwrap() + corpus["excluded"].as_u64().unwrap(),
            "{fixture}: requested must equal included + excluded"
        );
        assert!(
            corpus["oracle_work_cap"].as_u64().unwrap() > 0,
            "{fixture}: the ledger must state the work cap it classified under"
        );
        assert!(corpus["oracle_memory_ceiling_bytes"].as_u64().is_some());
        assert!(corpus["oracle_liveness_net_ns"].as_u64().is_some());
        assert!(
            !corpus["exclusions"]
                .as_array()
                .unwrap()
                .iter()
                .any(|exclusion| exclusion["reason"]
                    .as_str()
                    .unwrap_or_default()
                    .contains("timeout")),
            "{fixture}: a wall-clock outcome must be unrepresentable as an exclusion: {:?}",
            corpus["exclusions"]
        );
        for candidate in candidates {
            assert_eq!(candidate["certification"]["status"], "build-failed");
            assert!(candidate["certification"]["reason"]
                .as_str()
                .unwrap()
                .contains("singleton spelling proof"));
            assert_eq!(candidate["score"]["proposals"], 0);
            assert!(candidate["certification"]["corpus_hash"].is_null());
        }
    }

    let template = run_template_characterization(&root, false);
    assert_eq!(template["termination"], "complete");
    assert_eq!(template["quality"], "exact");
    // One candidate: every other seeded family is inapplicable to a one-entry grammar or duplicates the baseline.
    assert_eq!(template["counts"]["syntactic"], 1);
    assert_eq!(template["counts"]["attested"], 1);
    assert_eq!(template["counts"]["static_count"], 1);
    assert_eq!(template["counts"]["feasible"]["kind"], "exact");
    assert_eq!(template["counts"]["feasible"]["value"], 1);
    assert_eq!(template["pilot"]["sample_size"], 1);
    assert_eq!(template["winner_strategy"], "tuned-surface-probed");
    let template_pruning = accounted_pruning(&template, "backend-template-generic");
    assert_eq!(template_pruning["duplicates"], 1);
    assert_eq!(template_pruning["declared_not_searched"], 0);
    assert_eq!(template["pruning"]["evaluated"], 1);
    assert_eq!(template["pruning"]["confirmed"], 1);
    assert_eq!(template["strategy"], "exhaustive");
    let template_opt_in = run_template_characterization(&root, true);
    assert_eq!(
        template_opt_in["replay_parameters"]["search_all_families"],
        "true"
    );
    assert_eq!(template_opt_in["pruning"]["declared_not_searched"], 0);
    assert_eq!(template_opt_in["pruning"]["duplicates"], 1);
    assert_eq!(template_opt_in["pruning"]["evaluated"], 1);

    let deep_fixture = "edge-cases/deep-optional-affix-nesting";
    let deep_out = root.join("deep-timeout");
    let deep_words = word_file(deep_fixture, &root);
    let deep_grammar = repo_file(&format!("conformance/{deep_fixture}/grammar.xml"));
    let status = Command::new(env!("CARGO_BIN_EXE_pangloss"))
        .args([
            "recipe-optimize",
            deep_grammar.to_str().unwrap(),
            deep_words.to_str().unwrap(),
            "--out",
            deep_out.to_str().unwrap(),
            "--elapsed-ns",
            "100000000",
        ])
        .status()
        .expect("supervised deep optimizer must start");
    assert!(
        !status.success(),
        "pathological run must exhaust its budget"
    );
    let timeout: Value =
        serde_json::from_str(&fs::read_to_string(deep_out.join("status.json")).unwrap()).unwrap();
    assert_eq!(timeout["status"], "budget-exhausted");
    assert_eq!(timeout["certifying"], false);

    let _ = fs::remove_dir_all(root);
}
