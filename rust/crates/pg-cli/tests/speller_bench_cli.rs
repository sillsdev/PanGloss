//! End-to-end CLI tests for `pangloss speller-bench` (`pangloss.spellerBench/1`).

use std::path::Path;
use std::process::Command;

use serde_json::Value;

const BIN: &str = env!("CARGO_BIN_EXE_pangloss");

fn strip_wall_clock_fields(value: &mut Value) {
    if let Some(obj) = value.as_object_mut() {
        for key in ["timestamp", "latencyP50Ms", "latencyP95Ms", "maxMs"] {
            obj.remove(key);
        }
        for v in obj.values_mut() {
            strip_wall_clock_fields(v);
        }
    }
}

fn fixture_paths() -> (std::path::PathBuf, std::path::PathBuf) {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    (
        dir.join("tests/data/speller_measure_fixture.xml"),
        dir.join("tests/data/speller_measure_fixture_types.txt"),
    )
}

#[test]
fn speller_bench_cli_is_deterministic_and_compares_hunspell_incumbent() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (grammar, corpus) = fixture_paths();
    let never = dir.path().join("never.txt");
    std::fs::write(&never, "zzz\nqqq\nkat\n").expect("write never forms");

    let dict_aff = dir.path().join("syn_XX.aff");
    let dict_dic = dir.path().join("syn_XX.dic");
    std::fs::write(&dict_aff, "SET UTF-8\nTRY atk\n").expect("write aff");
    std::fs::write(&dict_dic, "2\nkat\ntak\n").expect("write dic");

    let out_file = dir.path().join("report.json");
    let run_stdout = Command::new(BIN)
        .args([
            "speller-bench",
            "--grammar",
            &grammar.display().to_string(),
            "--corpus",
            &corpus.display().to_string(),
            "--never-forms",
            &never.display().to_string(),
            "--dictionary",
            &dict_aff.display().to_string(),
            "--lang",
            "und",
            "--seed",
            "42",
            "--max-candidates",
            "20000",
            "--sample-size",
            "10",
            "--corpus-licence",
            "CC0-1.0",
            "--incumbent-licence",
            "MPL-2.0",
            "--corpus-relation",
            "independent",
        ])
        .output()
        .expect("run speller-bench stdout");
    assert!(
        run_stdout.status.success(),
        "speller-bench stdout failed: {}",
        String::from_utf8_lossy(&run_stdout.stderr)
    );

    let run_file = Command::new(BIN)
        .args([
            "speller-bench",
            "--grammar",
            &grammar.display().to_string(),
            "--corpus",
            &corpus.display().to_string(),
            "--never-forms",
            &never.display().to_string(),
            "--dictionary",
            &dict_dic.display().to_string(),
            "--lang",
            "und",
            "--seed",
            "42",
            "--max-candidates",
            "20000",
            "--sample-size",
            "10",
            "--corpus-licence",
            "CC0-1.0",
            "--incumbent-licence",
            "MPL-2.0",
            "--corpus-relation",
            "independent",
            "--output",
            &out_file.display().to_string(),
        ])
        .output()
        .expect("run speller-bench output");
    assert!(
        run_file.status.success(),
        "speller-bench file failed: {}",
        String::from_utf8_lossy(&run_file.stderr)
    );

    let raw_stdout = String::from_utf8(run_stdout.stdout).expect("utf8 stdout");
    let raw_file = std::fs::read_to_string(&out_file).expect("read output file");
    let mut doc1: Value = serde_json::from_str(&raw_stdout).expect("stdout JSON");
    let mut doc2: Value = serde_json::from_str(&raw_file).expect("file JSON");

    // Verify required top-level camelCase schema and provenance fields.
    assert_eq!(doc1["schema"], "pangloss.spellerBench");
    assert_eq!(doc1["schemaVersion"], 1);
    assert_eq!(doc1["suggestBudgetMs"], 0);
    assert_eq!(doc1["grammar"]["fuzz"]["timeouts"], 0);
    for key in [
        "lang",
        "seed",
        "maxCandidates",
        "maxEdits",
        "topK",
        "suggestBudgetMs",
        "sampleSize",
        "timestamp",
        "panglossVersion",
        "grammarSha",
        "grammarId",
        "configHash",
        "inputsStamp",
        "costTableId",
        "warmupScreen",
        "screenStates",
        "corpus",
        "incumbent",
        "grammar",
        "incumbentResults",
    ] {
        assert!(doc1.get(key).is_some(), "missing top-level key `{key}`");
    }

    // Verify all 8 stable suggest tier keys exist for both grammar and incumbent.
    for section in ["grammar", "incumbentResults"] {
        for tier in [
            "tier0",
            "d1_kbd",
            "d1_rand",
            "d2",
            "rare_inflected_d1",
            "tier0_diacritic",
            "tier0_case",
            "d1_kbd_alpha",
        ] {
            assert!(
                doc1[section]["suggest"].get(tier).is_some(),
                "missing {section}.suggest.{tier}"
            );
        }
        assert!(doc1[section]["fuzz"]["cases"].as_u64().unwrap() > 0);
        assert_eq!(doc1[section]["fuzz"]["crashes"], 0);
    }

    // Verify incumbent accepts only 2 of 6 corpus types while grammar accepts all 6.
    assert_eq!(doc1["grammar"]["coverage"]["typesAccepted"], 6);
    assert_eq!(doc1["incumbentResults"]["coverage"]["typesAccepted"], 2);
    assert_eq!(doc1["grammar"]["far"]["accepted"], 1);
    assert_eq!(doc1["incumbentResults"]["far"]["accepted"], 1);

    // Ensure no local directory paths leak into public metadata or corpus fields.
    assert!(!doc1["incumbent"]["name"].as_str().unwrap().contains('/'));
    assert!(!doc1["corpus"]["id"].as_str().unwrap().contains('/'));
    assert!(!doc1["corpus"]["name"].as_str().unwrap().contains('/'));
    assert!(!raw_stdout.contains(&dir.path().display().to_string()));
    assert_eq!(doc1["corpus"]["licence"], "CC0-1.0");
    assert_eq!(doc1["incumbent"]["licence"], "MPL-2.0");
    assert_eq!(doc1["corpus"]["relation"], "independent");

    strip_wall_clock_fields(&mut doc1);
    strip_wall_clock_fields(&mut doc2);
    assert_eq!(doc1, doc2);
}

#[test]
fn speller_bench_requires_grammar_and_corpus() {
    let out = Command::new(BIN)
        .args(["speller-bench"])
        .output()
        .expect("run speller-bench without args");
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn speller_bench_help_lists_flags() {
    let out = Command::new(BIN)
        .args(["speller-bench", "--help"])
        .output()
        .expect("run speller-bench --help");
    assert!(out.status.success());
    let text = String::from_utf8_lossy(&out.stdout);
    for flag in [
        "--grammar",
        "--corpus",
        "--never-forms",
        "--dictionary",
        "--dump-cases",
        "--dump-features",
        "--suggest-weights",
        "--added-word-stress",
        "--lang",
        "--seed",
        "--max-candidates",
        "--sample-size",
        "--corpus-licence",
        "--incumbent-licence",
        "--suggest-budget-ms",
        "--output",
    ] {
        assert!(text.contains(flag), "help missing {flag}: {text}");
    }
}

#[test]
fn speller_bench_dump_cases_matches_report_counts_and_is_deterministic() {
    use std::collections::BTreeMap;

    let dir = tempfile::tempdir().expect("tempdir");
    let (grammar, corpus) = fixture_paths();
    let never = dir.path().join("never.txt");
    std::fs::write(&never, "zzz\nqqq\nkat\n").expect("write never forms");

    let dict_dic = dir.path().join("syn_XX.dic");
    let dict_aff = dir.path().join("syn_XX.aff");
    std::fs::write(&dict_aff, "SET UTF-8\nTRY atk\n").expect("write aff");
    std::fs::write(&dict_dic, "2\nkat\ntak\n").expect("write dic");

    let cases1 = dir.path().join("cases1.jsonl");
    let cases2 = dir.path().join("cases2.jsonl");

    let run = |dump_path: &Path| {
        let out = Command::new(BIN)
            .args([
                "speller-bench",
                "--grammar",
                &grammar.display().to_string(),
                "--corpus",
                &corpus.display().to_string(),
                "--never-forms",
                &never.display().to_string(),
                "--dictionary",
                &dict_dic.display().to_string(),
                "--lang",
                "und",
                "--seed",
                "42",
                "--sample-size",
                "10",
                "--dump-cases",
                &dump_path.display().to_string(),
            ])
            .output()
            .expect("run speller-bench --dump-cases");
        assert!(
            out.status.success(),
            "speller-bench --dump-cases failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let doc: Value = serde_json::from_slice(&out.stdout).expect("report JSON");
        let text = std::fs::read_to_string(dump_path).expect("read dumped cases");
        (doc, text)
    };

    let (doc1, text1) = run(&cases1);
    let (_doc2, text2) = run(&cases2);
    assert_eq!(
        text1, text2,
        "--dump-cases must be byte-identical for the same seed"
    );

    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for (idx, line) in text1.lines().enumerate() {
        let row: Value = serde_json::from_str(line)
            .unwrap_or_else(|e| panic!("line {} is not valid JSON: {e}: {line}", idx + 1));
        let bucket = row["bucket"].as_str().expect("bucket string").to_string();
        *counts.entry(bucket.clone()).or_insert(0) += 1;
        if bucket == "far" {
            assert!(row["word"].is_string(), "far row missing word: {row}");
            assert_eq!(row["expected_valid"], Value::Bool(false), "far row: {row}");
        } else {
            assert!(row["typo"].is_string(), "suggest row missing typo: {row}");
            assert!(row["gold"].is_string(), "suggest row missing gold: {row}");
            assert!(
                row["freq"].as_u64().is_some(),
                "suggest row missing freq: {row}"
            );
            let expected_ed = match bucket.as_str() {
                "tier0" | "tier0_diacritic" | "tier0_case" => 0,
                "d1_kbd" | "d1_kbd_alpha" | "d1_rand" | "rare_inflected_d1" => 1,
                "d2" => 2,
                other => panic!("unexpected bucket `{other}`"),
            };
            assert_eq!(
                row["edit_distance"].as_u64(),
                Some(expected_ed),
                "unexpected edit_distance on row: {row}"
            );
        }
    }

    let far_expected = doc1["grammar"]["far"]["total"].as_u64().expect("far.total") as usize;
    assert!(far_expected > 0);
    assert_eq!(counts.get("far").copied().unwrap_or(0), far_expected);

    for tier in [
        "tier0",
        "d1_kbd",
        "d1_rand",
        "d2",
        "rare_inflected_d1",
        "tier0_diacritic",
        "tier0_case",
        "d1_kbd_alpha",
    ] {
        let expected = doc1["grammar"]["suggest"][tier]["count"]
            .as_u64()
            .unwrap_or_else(|| panic!("missing suggest.{tier}.count"))
            as usize;
        if tier != "tier0_diacritic" {
            assert!(expected > 0, "expected non-empty tier {tier}");
        }
        assert_eq!(
            counts.get(tier).copied().unwrap_or(0),
            expected,
            "count mismatch for bucket {tier}"
        );
    }
}

#[test]
fn speller_bench_dump_cases_fails_on_unwritable_path() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (grammar, corpus) = fixture_paths();
    let missing_parent = dir.path().join("no_such_dir").join("cases.jsonl");
    for bad_path in [missing_parent.as_path(), dir.path()] {
        let out = Command::new(BIN)
            .args([
                "speller-bench",
                "--grammar",
                &grammar.display().to_string(),
                "--corpus",
                &corpus.display().to_string(),
                "--dump-cases",
                &bad_path.display().to_string(),
                "--json",
            ])
            .output()
            .expect("run speller-bench with unwritable --dump-cases");
        assert_eq!(out.status.code(), Some(1));
        let err: Value = serde_json::from_slice(&out.stdout).expect("pangloss.error JSON");
        assert_eq!(err["schema"], "pangloss.error");
        assert_eq!(err["code"], "output_unwritable");
    }
}

#[test]
fn speller_bench_added_word_stress_reports_four_buckets_without_changing_legacy_output() {
    let (grammar, corpus) = fixture_paths();
    let base_args = [
        "speller-bench",
        "--grammar",
        &grammar.display().to_string(),
        "--corpus",
        &corpus.display().to_string(),
        "--lang",
        "und",
        "--seed",
        "42",
        "--sample-size",
        "10",
    ];
    let baseline_out = Command::new(BIN)
        .args(base_args)
        .output()
        .expect("run baseline speller-bench");
    assert!(
        baseline_out.status.success(),
        "baseline failed: {}",
        String::from_utf8_lossy(&baseline_out.stderr)
    );
    let stress_out = Command::new(BIN)
        .args(base_args)
        .arg("--added-word-stress")
        .output()
        .expect("run speller-bench --added-word-stress");
    assert!(
        stress_out.status.success(),
        "stress failed: {}",
        String::from_utf8_lossy(&stress_out.stderr)
    );

    let raw_stress = String::from_utf8(stress_out.stdout).expect("utf8 stress stdout");
    let mut baseline: Value = serde_json::from_slice(&baseline_out.stdout).expect("baseline JSON");
    let mut stress: Value = serde_json::from_str(&raw_stress).expect("stress JSON");

    assert!(baseline.get("addedWordStress").is_none());
    let block = stress
        .get("addedWordStress")
        .expect("addedWordStress present")
        .clone();
    for bucket in ["vouchedHijack", "addedStemHijack"] {
        let b = &block[bucket];
        assert_eq!(b["cases"].as_u64(), Some(6), "{bucket}: {b}");
        assert!(b.get("skippedReason").is_none(), "{bucket}: {b}");
        assert!(b["goldTop1"].is_u64(), "{bucket}: {b}");
        assert!(b["goldTopK"].is_u64(), "{bucket}: {b}");
        assert!(b["hijackTop1"].is_u64(), "{bucket}: {b}");
        assert!(b["hijackTopK"].is_u64(), "{bucket}: {b}");
        assert!(b["medianMs"].is_number(), "{bucket}: {b}");
    }
    for bucket in ["vouchedTypoRecall", "addedStemTypoRecall"] {
        let b = &block[bucket];
        assert_eq!(b["cases"].as_u64(), Some(6), "{bucket}: {b}");
        assert!(b.get("skippedReason").is_none(), "{bucket}: {b}");
        assert!(b["top1"].is_u64(), "{bucket}: {b}");
        assert!(b["topK"].is_u64(), "{bucket}: {b}");
        assert!(b["medianMs"].is_number(), "{bucket}: {b}");
    }

    // Privacy: no corpus words or local paths appear inside addedWordStress.
    let block_str = serde_json::to_string(&block).expect("serialize block");
    for word in ["kat", "tak", "kak", "tata", "katat", "taka"] {
        assert!(
            !block_str.contains(word),
            "addedWordStress leaked corpus word `{word}`: {block_str}"
        );
    }
    assert!(!raw_stress.contains(&grammar.display().to_string()));
    assert!(!raw_stress.contains(&corpus.display().to_string()));

    // Legacy output stays bit-for-bit equal once addedWordStress and wall-clock fields are removed.
    stress.as_object_mut().unwrap().remove("addedWordStress");
    strip_wall_clock_fields(&mut baseline);
    strip_wall_clock_fields(&mut stress);
    assert_eq!(baseline, stress);
}

#[test]
fn speller_bench_dump_features_covers_isolated_contextual_and_added_word_stress() {
    use std::collections::BTreeSet;

    let dir = tempfile::tempdir().expect("tempdir");
    let (grammar, corpus) = fixture_paths();
    let ctx_path = dir.path().join("ctx.jsonl");
    std::fs::write(
        &ctx_path,
        "{\"sentence\": [\"kat\", \"tak\", \"kat\"], \"target_idx\": 1, \"typo\": \"tok\", \"gold\": \"tak\", \"bucket\": \"ctx_test\"}\n",
    )
    .expect("write contextual jsonl");
    let features_path = dir.path().join("features.jsonl");

    let out = Command::new(BIN)
        .args([
            "speller-bench",
            "--grammar",
            &grammar.display().to_string(),
            "--corpus",
            &corpus.display().to_string(),
            "--contextual",
            &ctx_path.display().to_string(),
            "--added-word-stress",
            "--dump-features",
            &features_path.display().to_string(),
            "--lang",
            "und",
            "--seed",
            "42",
            "--sample-size",
            "10",
        ])
        .output()
        .expect("run speller-bench --dump-features");
    assert!(
        out.status.success(),
        "speller-bench --dump-features failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let text = std::fs::read_to_string(&features_path).expect("read features jsonl");
    let rows: Vec<Value> = text
        .lines()
        .map(|line| serde_json::from_str(line).expect("valid feature JSONL line"))
        .collect();
    assert!(!rows.is_empty());

    let mut modes = BTreeSet::new();
    let mut stress_categories = BTreeSet::new();
    let mut saw_ctx = false;
    for (idx, row) in rows.iter().enumerate() {
        assert_eq!(row["schema"], "pangloss.speller_bench.features/v1");
        assert_eq!(row["case_index"].as_u64(), Some(idx as u64));
        let mode = row["mode"].as_str().expect("mode string");
        modes.insert(mode.to_string());
        if mode == "contextual" {
            saw_ctx = true;
            assert_eq!(row["category"], "ctx_test");
            assert_eq!(row["left_ctx"], serde_json::json!(["kat"]));
            assert_eq!(row["right_ctx"], serde_json::json!(["kat"]));
        }
        if mode == "added_word_stress" {
            let cat = row["category"].as_str().unwrap().to_string();
            if cat == "vouched_hijack" || cat == "added_stem_hijack" {
                assert!(
                    row["decoy"].as_str().is_some_and(|d| !d.is_empty()),
                    "{cat} row missing decoy: {row}"
                );
            } else {
                assert!(row.get("decoy").is_none(), "{cat} should omit decoy: {row}");
            }
            stress_categories.insert(cat);
        } else {
            assert!(
                row.get("decoy").is_none(),
                "{mode} should omit decoy: {row}"
            );
        }
        assert!(row.get("lm_affix_weight").is_none());
        assert!(row.get("lm_bayes_lift_alpha").is_none());
        assert!(row.get("lm_entropy_gate_strength").is_none());
        assert!(row.get("lm_temperature").is_none());
        let candidates = row["candidates"].as_array().expect("candidates array");
        assert_eq!(
            row["candidate_count"].as_u64(),
            Some(candidates.len() as u64)
        );
        let gold = row["gold"].as_str().expect("gold string");
        let mut expected_gold_rank = None;
        for (c_idx, cand) in candidates.iter().enumerate() {
            assert_eq!(cand["rank"].as_u64(), Some((c_idx + 1) as u64));
            let is_gold = cand["word"].as_str() == Some(gold);
            assert_eq!(cand["is_gold"].as_bool(), Some(is_gold));
            if is_gold && expected_gold_rank.is_none() {
                expected_gold_rank = Some((c_idx + 1) as u64);
            }
            assert!(cand["cost"].is_number());
            assert!(cand["edits"].is_u64());
            for key in [
                "edit_cost",
                "tier_offset",
                "trng_shape_nll",
                "trng_attested_bonus",
                "lm_nll",
                "lm_entropy",
                "doc_word_bonus",
                "doc_recency",
            ] {
                let v = cand[key]
                    .as_f64()
                    .unwrap_or_else(|| panic!("candidate missing finite {key}: {cand}"));
                assert!(v.is_finite() && v >= 0.0, "invalid {key}={v} on {cand}");
            }
            let is_vouched = cand["is_vouched"]
                .as_bool()
                .unwrap_or_else(|| panic!("candidate missing bool is_vouched: {cand}"));
            if cand.get("origin").and_then(Value::as_str) == Some("wordlist") {
                assert!(is_vouched, "wordlist candidate must be vouched: {cand}");
                assert_eq!(cand["trng_shape_nll"].as_f64(), Some(0.0));
                assert_eq!(cand["trng_attested_bonus"].as_f64(), Some(0.0));
            } else {
                assert!(!is_vouched, "grammar candidate must not be vouched: {cand}");
                assert!(
                    cand["reading_count"].is_u64(),
                    "grammar candidate missing reading_count: {cand}"
                );
            }
        }
        assert_eq!(row["gold_rank"].as_u64(), expected_gold_rank);
        assert!(!row.to_string().contains(&grammar.display().to_string()));
    }
    assert!(modes.contains("isolated"));
    assert!(saw_ctx);
    assert!(modes.contains("added_word_stress"));
    for cat in [
        "vouched_hijack",
        "vouched_typo_recall",
        "added_stem_hijack",
        "added_stem_typo_recall",
    ] {
        assert!(
            stress_categories.contains(cat),
            "missing {cat}: {stress_categories:?}"
        );
    }
}

#[test]
fn speller_bench_dump_features_fails_on_unwritable_path() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (grammar, corpus) = fixture_paths();
    let missing_parent = dir.path().join("no_such_dir").join("features.jsonl");
    for bad_path in [missing_parent.as_path(), dir.path()] {
        let out = Command::new(BIN)
            .args([
                "speller-bench",
                "--grammar",
                &grammar.display().to_string(),
                "--corpus",
                &corpus.display().to_string(),
                "--dump-features",
                &bad_path.display().to_string(),
                "--json",
            ])
            .output()
            .expect("run speller-bench with unwritable --dump-features");
        assert_eq!(out.status.code(), Some(1));
        let err: Value = serde_json::from_slice(&out.stdout).expect("pangloss.error JSON");
        assert_eq!(err["schema"], "pangloss.error");
        assert_eq!(err["code"], "output_unwritable");
    }
}

#[test]
fn speller_bench_lm_scoring_flags_serialize_and_validate() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (grammar, corpus) = fixture_paths();
    let features_path = dir.path().join("features.jsonl");

    let out = Command::new(BIN)
        .args([
            "speller-bench",
            "--grammar",
            &grammar.display().to_string(),
            "--corpus",
            &corpus.display().to_string(),
            "--dump-features",
            &features_path.display().to_string(),
            "--lm-units-per-nat",
            "0.0",
            "--lm-affix-weight",
            "1.5",
            "--lm-bayes-lift-alpha",
            "0.4",
            "--lm-entropy-gate",
            "0.8",
            "--lm-temperature",
            "2.5",
            "--sample-size",
            "2",
        ])
        .output()
        .expect("run speller-bench with lm scoring flags");
    assert!(
        out.status.success(),
        "speller-bench failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let report: Value = serde_json::from_slice(&out.stdout).expect("report JSON");
    assert_eq!(report["lmAffixWeight"], 1.5);
    assert_eq!(report["lmBayesLiftAlpha"], 0.4);
    assert_eq!(report["lmEntropyGateStrength"], 0.8);
    assert_eq!(report["lmTemperature"], 2.5);

    let text = std::fs::read_to_string(&features_path).expect("read features jsonl");
    let first: Value = serde_json::from_str(text.lines().next().expect("row")).expect("json");
    assert_eq!(first["lm_affix_weight"], 1.5);
    assert_eq!(first["lm_bayes_lift_alpha"], 0.4);
    assert_eq!(first["lm_entropy_gate_strength"], 0.8);
    assert_eq!(first["lm_temperature"], 2.5);

    for bad_args in [
        vec!["--lm-affix-weight", "-0.1"],
        vec!["--lm-bayes-lift-alpha", "1.1"],
        vec!["--lm-entropy-gate", "-0.01"],
        vec!["--lm-temperature", "0.0"],
        vec!["--lm-temperature", "1e-320"],
    ] {
        let mut args = vec![
            "speller-bench".to_string(),
            "--grammar".to_string(),
            grammar.display().to_string(),
            "--corpus".to_string(),
            corpus.display().to_string(),
        ];
        args.extend(bad_args.into_iter().map(str::to_owned));
        let bad = Command::new(BIN).args(&args).output().expect("bad flag");
        assert_eq!(bad.status.code(), Some(2), "expected exit 2 for {args:?}");
    }
}

#[test]
fn speller_bench_suggest_weights_and_dump_features_metric_invariance() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (grammar, corpus) = fixture_paths();
    let weights_path = dir.path().join("custom.toml");
    let custom_toml = include_str!("../../pg-service/weights/default.toml")
        .replace("language = \"default\"", "language = \"und-test\"");
    std::fs::write(&weights_path, custom_toml).expect("write weights");
    let features_path = dir.path().join("features.jsonl");

    let run = |with_dump: bool| -> Value {
        let mut args = vec![
            "speller-bench".to_string(),
            "--grammar".to_string(),
            grammar.display().to_string(),
            "--corpus".to_string(),
            corpus.display().to_string(),
            "--suggest-weights".to_string(),
            weights_path.display().to_string(),
            "--top-k".to_string(),
            "1".to_string(),
            "--sample-size".to_string(),
            "5".to_string(),
        ];
        if with_dump {
            args.push("--dump-features".to_string());
            args.push(features_path.display().to_string());
        }
        let out = Command::new(BIN).args(&args).output().expect("run bench");
        assert!(
            out.status.success(),
            "speller-bench failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let mut v: Value = serde_json::from_slice(&out.stdout).expect("report JSON");
        strip_wall_clock_fields(&mut v);
        v
    };

    let base = run(false);
    let dumped = run(true);
    assert_eq!(base["weightsUsed"]["language"], "und-test");
    assert_eq!(dumped["weightsUsed"]["language"], "und-test");
    let base_tiers = base["grammar"]["suggest"].as_object().expect("base tiers");
    let dumped_tiers = dumped["grammar"]["suggest"]
        .as_object()
        .expect("dumped tiers");
    assert_eq!(base_tiers.len(), dumped_tiers.len());
    for (tier, b) in base_tiers {
        let d = &dumped_tiers[tier];
        for key in [
            "count", "top1", "top1Pct", "top3", "top3Pct", "top5", "top5Pct",
        ] {
            assert_eq!(b[key], d[key], "tier {tier} {key} differed");
        }
    }
    let text = std::fs::read_to_string(&features_path).expect("read features jsonl");
    let max_cands = text
        .lines()
        .map(|line| {
            serde_json::from_str::<Value>(line).expect("json")["candidate_count"]
                .as_u64()
                .unwrap_or(0)
        })
        .max()
        .unwrap_or(0);
    assert!(
        max_cands > 1,
        "expected --dump-features to capture > 1 candidates at top_k=1, got {max_cands}"
    );
}
