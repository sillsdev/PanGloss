//! CLI handler for `pg-train calibrate-weights`.

use std::path::Path;

use pg_train::calibrate::{
    calibrate_weights, parse_queries_jsonl, CalibrationConfig, CalibrationError, CalibrationQuery,
    IngestSummary, MorphLmParams, MorphLmSelectReport,
};
use pg_train::pgpack_embed::{embed_speller_weights_into_pgpack, SwgtEmbedSummary};
use serde_json::json;

use crate::cli_transfer::{check_output_paths, write_bytes_atomic};
use crate::{
    read_text_capped, same_output_path, to_json, CliFailure, MAX_CORPUS_BYTES, MAX_JSON_BYTES,
};

struct FeatureInput<'a> {
    group: Option<&'a str>,
    path: &'a str,
}

struct CalibrateArgs<'a> {
    features: Vec<FeatureInput<'a>>,
    out_toml: Option<&'a str>,
    report: Option<&'a str>,
    embed_swgt: Option<&'a str>,
    embed_out: Option<&'a str>,
    morphlm_report: Option<&'a str>,
    config_path: Option<&'a str>,
    language: Option<&'a str>,
    shrinkage: Option<f64>,
    min_dev: Option<usize>,
    max_rare_drop_pp: Option<f64>,
    max_hijack_rate: Option<f64>,
    tau_loss: Option<f64>,
    lolo: Option<bool>,
    v1_only: bool,
}

fn parse_f64_flag(flag: &str, raw: &str) -> Result<f64, CliFailure> {
    raw.parse::<f64>()
        .map_err(|e| CliFailure::usage(format!("invalid {flag} value {raw:?}: {e}")))
}

fn parse_usize_flag(flag: &str, raw: &str) -> Result<usize, CliFailure> {
    raw.parse::<usize>()
        .map_err(|e| CliFailure::usage(format!("invalid {flag} value {raw:?}: {e}")))
}

fn parse_args(args: &[String]) -> Result<CalibrateArgs<'_>, CliFailure> {
    let mut out = CalibrateArgs {
        features: Vec::new(),
        out_toml: None,
        report: None,
        embed_swgt: None,
        embed_out: None,
        morphlm_report: None,
        config_path: None,
        language: None,
        shrinkage: None,
        min_dev: None,
        max_rare_drop_pp: None,
        max_hijack_rate: None,
        tau_loss: None,
        lolo: None,
        v1_only: false,
    };

    let mut i = 0;
    while i < args.len() {
        let key = args[i].as_str();
        match key {
            "--lolo" => {
                if out.lolo.is_some() {
                    return Err(CliFailure::usage("duplicate --lolo/--no-lolo flag"));
                }
                out.lolo = Some(true);
                i += 1;
            }
            "--no-lolo" => {
                if out.lolo.is_some() {
                    return Err(CliFailure::usage("duplicate --lolo/--no-lolo flag"));
                }
                out.lolo = Some(false);
                i += 1;
            }
            "--v1-only" => {
                if out.v1_only {
                    return Err(CliFailure::usage("duplicate flag: --v1-only"));
                }
                out.v1_only = true;
                i += 1;
            }
            "--features" => {
                let val = args
                    .get(i + 1)
                    .ok_or_else(|| CliFailure::usage("flag --features requires a value"))?;
                if val.starts_with("--") {
                    return Err(CliFailure::usage(format!(
                        "flag --features expected a path, got flag-like token: {val}"
                    )));
                }
                if out
                    .features
                    .iter()
                    .any(|prev| same_output_path(prev.path, val))
                {
                    return Err(CliFailure::usage(format!(
                        "duplicate input features path: {val}"
                    )));
                }
                out.features.push(FeatureInput {
                    group: None,
                    path: val.as_str(),
                });
                i += 2;
            }
            "--group-features" => {
                let group = args.get(i + 1).ok_or_else(|| {
                    CliFailure::usage("flag --group-features requires <group> <path.jsonl>")
                })?;
                let val = args.get(i + 2).ok_or_else(|| {
                    CliFailure::usage("flag --group-features requires <group> <path.jsonl>")
                })?;
                if group.trim().is_empty() {
                    return Err(CliFailure::usage(
                        "flag --group-features requires a non-empty group name",
                    ));
                }
                if group.starts_with("--") {
                    return Err(CliFailure::usage(format!(
                        "flag --group-features expected a group name, got flag-like token: {group}"
                    )));
                }
                if val.starts_with("--") {
                    return Err(CliFailure::usage(format!(
                        "flag --group-features expected a path, got flag-like token: {val}"
                    )));
                }
                if out
                    .features
                    .iter()
                    .any(|prev| same_output_path(prev.path, val))
                {
                    return Err(CliFailure::usage(format!(
                        "duplicate input features path: {val}"
                    )));
                }
                out.features.push(FeatureInput {
                    group: Some(group.trim()),
                    path: val.as_str(),
                });
                i += 3;
            }
            "--out-toml" | "--report" | "--embed-swgt" | "--embed-out" | "--morphlm-report"
            | "--config" | "--language" | "--shrinkage" | "--min-dev" | "--max-rare-drop-pp"
            | "--max-hijack-rate" | "--tau-loss" => {
                let val = args
                    .get(i + 1)
                    .ok_or_else(|| CliFailure::usage(format!("flag {key} requires a value")))?;
                if matches!(
                    key,
                    "--out-toml"
                        | "--report"
                        | "--embed-swgt"
                        | "--embed-out"
                        | "--morphlm-report"
                        | "--config"
                ) {
                    if val.trim().is_empty() {
                        return Err(CliFailure::usage(format!(
                            "flag {key} requires a non-empty path"
                        )));
                    }
                    if val.starts_with("--") {
                        return Err(CliFailure::usage(format!(
                            "flag {key} expected a path, got flag-like token: {val}"
                        )));
                    }
                }
                match key {
                    "--out-toml" => set_once(&mut out.out_toml, key, val.as_str())?,
                    "--report" => set_once(&mut out.report, key, val.as_str())?,
                    "--embed-swgt" => set_once(&mut out.embed_swgt, key, val.as_str())?,
                    "--embed-out" => set_once(&mut out.embed_out, key, val.as_str())?,
                    "--morphlm-report" => set_once(&mut out.morphlm_report, key, val.as_str())?,
                    "--config" => set_once(&mut out.config_path, key, val.as_str())?,
                    "--language" => set_once(&mut out.language, key, val.as_str())?,
                    "--shrinkage" => set_once(&mut out.shrinkage, key, parse_f64_flag(key, val)?)?,
                    "--min-dev" => set_once(&mut out.min_dev, key, parse_usize_flag(key, val)?)?,
                    "--max-rare-drop-pp" => {
                        set_once(&mut out.max_rare_drop_pp, key, parse_f64_flag(key, val)?)?
                    }
                    "--max-hijack-rate" => {
                        set_once(&mut out.max_hijack_rate, key, parse_f64_flag(key, val)?)?
                    }
                    "--tau-loss" => set_once(&mut out.tau_loss, key, parse_f64_flag(key, val)?)?,
                    _ => unreachable!(),
                }
                i += 2;
            }
            other if !other.starts_with("--") => {
                return Err(CliFailure::usage(format!(
                    "unexpected positional argument: {other}"
                )));
            }
            other => return Err(CliFailure::usage(format!("unknown flag: {other}"))),
        }
    }

    if out.features.is_empty() {
        return Err(CliFailure::usage(
            "missing required flag: --features <path.jsonl> (or --group-features <group> <path.jsonl>)",
        ));
    }
    if out.embed_out.is_some() && out.embed_swgt.is_none() {
        return Err(CliFailure::usage(
            "flag --embed-out requires --embed-swgt <pack.pgpack>",
        ));
    }
    if out.v1_only && out.morphlm_report.is_some() {
        return Err(CliFailure::usage(
            "flag --morphlm-report cannot be combined with --v1-only",
        ));
    }
    if out.out_toml.is_none() && out.report.is_none() && out.embed_swgt.is_none() {
        return Err(CliFailure::usage(
            "expected at least one of --out-toml <weights.toml>, --report <report.json>, or --embed-swgt <pack.pgpack>",
        ));
    }
    Ok(out)
}

fn set_once<T>(slot: &mut Option<T>, flag: &str, value: T) -> Result<(), CliFailure> {
    if slot.is_some() {
        return Err(CliFailure::usage(format!("duplicate flag: {flag}")));
    }
    *slot = Some(value);
    Ok(())
}

fn load_queries(
    inputs: &[FeatureInput<'_>],
) -> Result<(Vec<CalibrationQuery>, IngestSummary), CliFailure> {
    let mut queries = Vec::new();
    let mut ingest = IngestSummary::default();
    for item in inputs {
        let text = read_text_capped(item.path, MAX_CORPUS_BYTES)?;
        let (file_queries, file_summary) = parse_queries_jsonl(&text, item.group)
            .map_err(|e| CliFailure::runtime(format!("parse {}: {e}", item.path)))?;
        ingest.merge(&file_summary);
        queries.extend(file_queries);
    }
    Ok((queries, ingest))
}

fn swgt_embed_skip_reason(
    gates_passed: bool,
    shrink_alpha: f64,
    fallback_reason: Option<&str>,
) -> Option<String> {
    if !gates_passed {
        return Some("gates_failed".to_owned());
    }
    if shrink_alpha == 0.0 {
        return Some(fallback_reason.unwrap_or("fallback_to_default").to_owned());
    }
    None
}

pub(crate) fn run_calibrate_weights(args: &[String]) -> Result<String, CliFailure> {
    let parsed = parse_args(args)?;
    let mut inputs: Vec<(&str, Option<&str>)> = parsed
        .features
        .iter()
        .map(|f| {
            let flag = if f.group.is_some() {
                "--group-features"
            } else {
                "--features"
            };
            (flag, Some(f.path))
        })
        .collect();
    inputs.push(("--config", parsed.config_path));
    inputs.push(("--morphlm-report", parsed.morphlm_report));
    if parsed.embed_out.is_some() {
        inputs.push(("--embed-swgt", parsed.embed_swgt));
    }
    let embed_target = parsed
        .embed_swgt
        .map(|in_p| parsed.embed_out.unwrap_or(in_p));
    let embed_target_flag = if parsed.embed_out.is_some() {
        "--embed-out"
    } else {
        "--embed-swgt"
    };
    check_output_paths(
        &[
            ("--out-toml", parsed.out_toml),
            ("--report", parsed.report),
            (embed_target_flag, embed_target),
        ],
        &inputs,
    )?;

    let mut cfg: CalibrationConfig = match parsed.config_path {
        Some(p) => {
            let text = read_text_capped(p, MAX_JSON_BYTES)?;
            serde_json::from_str(&text).map_err(|e| CliFailure::usage(format!("parse {p}: {e}")))?
        }
        None => CalibrationConfig::default(),
    };
    if let Some(lang) = parsed.language {
        cfg.language = lang.to_owned();
    }
    if let Some(s) = parsed.shrinkage {
        cfg.shrinkage_lambda = s;
    }
    if let Some(m) = parsed.min_dev {
        cfg.min_dev_queries = m;
    }
    if let Some(r) = parsed.max_rare_drop_pp {
        cfg.max_rare_drop_pp = r;
    }
    if let Some(h) = parsed.max_hijack_rate {
        cfg.max_hijack_rate = h;
    }
    if let Some(t) = parsed.tau_loss {
        cfg.tau_loss = t;
    }
    if let Some(lolo) = parsed.lolo {
        cfg.run_lolo = lolo;
    }
    if parsed.v1_only {
        cfg.v1_only = true;
    }
    cfg.validate()
        .map_err(|e| CliFailure::usage(e.to_string()))?;

    let morphlm_extra: Option<MorphLmParams> = match parsed.morphlm_report {
        Some(path) => {
            let text = read_text_capped(path, MAX_JSON_BYTES)?;
            let sel: MorphLmSelectReport = serde_json::from_str(&text)
                .map_err(|e| CliFailure::runtime(format!("parse {path}: {e}")))?;
            if sel.selected_baseline && sel.decision_reason == "all_candidates_failed_gates" {
                return Err(CliFailure::runtime(format!(
                    "--morphlm-report {path} has no passing Morph-LM candidate (all_candidates_failed_gates)"
                )));
            }
            sel.selected_params
                .validate(path)
                .map_err(|e| CliFailure::runtime(e.to_string()))?;
            Some(sel.selected_params)
        }
        None => None,
    };

    let (queries, ingest) = load_queries(&parsed.features)?;
    let report = calibrate_weights(&queries, &cfg).map_err(|e| match e {
        CalibrationError::InvalidConfig(_) => CliFailure::usage(e.to_string()),
        other => CliFailure::runtime(format!("calibrate-weights: {other}")),
    })?;

    let include_morphlm_section = !cfg.v1_only;
    let omitted_fields: &[&str] = if cfg.v1_only {
        &["lm_units_per_nat", "entropy_gate_strength"]
    } else {
        &[]
    };

    let swgt_embed = if let Some(reason) = swgt_embed_skip_reason(
        report.gates_passed,
        report.shrink_alpha,
        report.fallback_reason.as_deref(),
    ) {
        if report.gates_passed {
            let text = parsed.out_toml.is_some().then(|| {
                report
                    .calibrated_weights
                    .to_suggest_weights_toml_with_morphlm(
                        &report.language,
                        Some(reason.as_str()),
                        morphlm_extra.as_ref(),
                        include_morphlm_section,
                    )
            });
            if let (Some(p), Some(toml)) = (parsed.out_toml, text.as_deref()) {
                write_bytes_atomic(p, toml.as_bytes())?;
            }
        }
        embed_target.map(|t| SwgtEmbedSummary {
            pack_out: t.to_owned(),
            swgt_bytes: 0,
            embedded: false,
            skipped_reason: Some(reason),
        })
    } else {
        let text = (parsed.out_toml.is_some() || parsed.embed_swgt.is_some()).then(|| {
            report
                .calibrated_weights
                .to_suggest_weights_toml_with_morphlm(
                    &report.language,
                    report.fallback_reason.as_deref(),
                    morphlm_extra.as_ref(),
                    include_morphlm_section,
                )
        });
        // Write --out-toml before embedding so an --out-toml write error never mutates --embed-swgt.
        if let (Some(p), Some(toml)) = (parsed.out_toml, text.as_deref()) {
            write_bytes_atomic(p, toml.as_bytes())?;
        }
        match (parsed.embed_swgt, embed_target, text.as_deref()) {
            (Some(in_p), Some(out_p), Some(toml)) => Some(
                embed_speller_weights_into_pgpack(Path::new(in_p), Path::new(out_p), toml)
                    .map_err(|e| CliFailure::runtime(format!("embed-swgt: {e}")))?,
            ),
            _ => None,
        }
    };

    let report_json = match parsed.report {
        Some(_) => {
            let mut val = serde_json::to_value(&report)
                .map_err(|e| CliFailure::runtime(format!("serialize output: {e}")))?;
            val["ingest"] = serde_json::to_value(&ingest)
                .map_err(|e| CliFailure::runtime(format!("serialize output: {e}")))?;
            if let Some(ref em) = swgt_embed {
                val["swgt_embed"] = serde_json::to_value(em)
                    .map_err(|e| CliFailure::runtime(format!("serialize output: {e}")))?;
                val["embedded_swgt"] = json!(em.embedded);
            }
            Some(to_json(&val)?)
        }
        None => None,
    };

    let mut summary_val = json!({
        "status": if report.gates_passed { "calibrated" } else { "failed_gates" },
        "language": report.language,
        "n_dev": report.n_dev,
        "out_toml": if report.gates_passed { parsed.out_toml } else { None },
        "report": parsed.report,
        "fallback_reason": report.fallback_reason,
        "gates_passed": report.gates_passed,
        "shrink_alpha": report.shrink_alpha,
        "v1_only": cfg.v1_only,
        "v1_toml_partial": cfg.v1_only,
        "v1_toml_omitted_fields": omitted_fields,
        "calibrated_weights": report.calibrated_weights,
        "default_top1_rate": report.default_metrics.top1_rate,
        "calibrated_top1_rate": report.calibrated_metrics.top1_rate,
        "lolo_delta_top1_pp": report.lolo.as_ref().map(|l| l.delta_top1_pp),
        "ingest": ingest,
    });
    if let Some(ref em) = swgt_embed {
        summary_val["swgt_embed"] = serde_json::to_value(em)
            .map_err(|e| CliFailure::runtime(format!("serialize output: {e}")))?;
        summary_val["embedded_swgt"] = json!(em.embedded);
    }
    if morphlm_extra.is_some() {
        summary_val["morphlm_report"] = json!(parsed.morphlm_report);
        summary_val["morphlm_report_merged_fields"] =
            json!(["affix_weight", "bayes_lift_alpha", "temperature"]);
        summary_val["morphlm_fitted_fields"] = json!(["lm_units_per_nat", "entropy_gate_strength"]);
    }
    let summary = to_json(&summary_val)?;

    if !report.gates_passed {
        if let (Some(p), Some(text)) = (parsed.report, report_json.as_deref()) {
            write_bytes_atomic(p, text.as_bytes())?;
        }
        return Err(CliFailure::structured_failure(summary));
    }

    if let (Some(p), Some(text)) = (parsed.report, report_json.as_deref()) {
        write_bytes_atomic(p, text.as_bytes())?;
    }
    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_string()).collect()
    }

    #[test]
    fn parse_args_supports_group_features_and_rejects_bad_invocations() {
        let ok_args = args(&[
            "--group-features",
            "swh",
            "a.jsonl",
            "--group-features",
            "tur",
            "b.jsonl",
            "--features",
            "c.jsonl",
            "--report",
            "r.json",
        ]);
        let ok = parse_args(&ok_args).unwrap();
        assert_eq!(ok.features.len(), 3);
        assert_eq!(ok.features[0].group, Some("swh"));
        assert_eq!(ok.features[0].path, "a.jsonl");
        assert_eq!(ok.features[1].group, Some("tur"));
        assert_eq!(ok.features[2].group, None);

        // Missing value(s).
        assert!(
            parse_args(&args(&["--group-features", "swh", "--report", "r.json"]))
                .err()
                .unwrap()
                .usage
        );
        assert!(
            parse_args(&args(&["--group-features"]))
                .err()
                .unwrap()
                .usage
        );

        // Empty or whitespace-only group name.
        assert!(
            parse_args(&args(&[
                "--group-features",
                "   ",
                "a.jsonl",
                "--report",
                "r.json"
            ]))
            .err()
            .unwrap()
            .usage
        );

        // Duplicate path across --features and --group-features.
        let dup_err = parse_args(&args(&[
            "--features",
            "same.jsonl",
            "--group-features",
            "swh",
            "./same.jsonl",
            "--report",
            "r.json",
        ]))
        .err()
        .unwrap();
        assert!(dup_err.usage);
        assert!(dup_err.message.contains("duplicate input features path"));

        // Flag-like tokens rejected for <group> and <path>.
        assert!(
            parse_args(&args(&[
                "--group-features",
                "--report",
                "a.jsonl",
                "--out-toml",
                "w.toml"
            ]))
            .err()
            .unwrap()
            .usage
        );
        assert!(
            parse_args(&args(&["--group-features", "swh", "--report", "r.json"]))
                .err()
                .unwrap()
                .usage
        );
        assert!(
            parse_args(&args(&["--features", "--report", "r.json"]))
                .err()
                .unwrap()
                .usage
        );
    }

    #[test]
    fn run_calibrate_weights_rejects_group_features_collision_with_outputs() {
        let out_toml_err = run_calibrate_weights(&args(&[
            "--group-features",
            "swh",
            "same.jsonl",
            "--out-toml",
            "./same.jsonl",
        ]))
        .unwrap_err();
        assert!(out_toml_err.usage);

        let report_err = run_calibrate_weights(&args(&[
            "--group-features",
            "swh",
            "same.jsonl",
            "--report",
            "sub/../same.jsonl",
        ]))
        .unwrap_err();
        assert!(report_err.usage);
    }

    #[test]
    fn run_calibrate_weights_writes_ingest_summary_for_group_features() {
        let dir = tempfile::tempdir().unwrap();
        let f_swh = dir.path().join("swh.jsonl");
        let f_tur = dir.path().join("tur.jsonl");
        let report_path = dir.path().join("report.json");
        let line = r#"{"schema":"pangloss.speller_bench.features/v1","category":"ctx_200","weights":{"language":"default"},"candidates":[{"is_gold":true,"edits":1,"cost":105.0,"origin":"wordlist"},{"is_gold":false,"edits":2,"cost":110.0,"origin":"fieldworks"}]}"#;
        let body = format!("{line}\n").repeat(30);
        fs::write(&f_swh, &body).unwrap();
        fs::write(&f_tur, &body).unwrap();

        let out = run_calibrate_weights(&args(&[
            "--group-features",
            "swh",
            f_swh.to_str().unwrap(),
            "--group-features",
            "tur",
            f_tur.to_str().unwrap(),
            "--min-dev",
            "20",
            "--report",
            report_path.to_str().unwrap(),
        ]))
        .unwrap();
        let summary: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(summary["ingest"]["features_v1_rows"], 60);
        assert_eq!(summary["ingest"]["direct_rows"], 0);
        assert_eq!(summary["ingest"]["skipped_no_gold_rows"], 0);
        assert_eq!(summary["ingest"]["vouched_candidates"], 120);
        assert_eq!(summary["ingest"]["nonzero_lm_nll"], 0);

        let report: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&report_path).unwrap()).unwrap();
        assert_eq!(report["ingest"]["features_v1_rows"], 60);
        assert_eq!(report["lolo"]["folds"].as_array().unwrap().len(), 2);
    }

    fn make_signed_v2_pack() -> Vec<u8> {
        let rt = b"rt";
        let foma = b"";
        let mut manifest = pg_pack::PackManifest {
            manifest_schema_version: pg_pack::MANIFEST_SCHEMA_VERSION,
            grammar_id: "pg1:cli-swgt:0.67.0".to_owned(),
            package_fingerprint: pg_pack::fingerprint_v2_hex(rt, foma, None, None, None),
            required_runtime_features: pg_pack::RequiredRuntimeFeatures {
                payload_format_version: pg_pack::CONTAINER_VERSION,
                runtime_operations: vec![],
                foma_feature_level: 1,
                hc_port_semver: (0, 67, 0),
                extensions: vec![],
            },
            fst_health: pg_health::health::HealthReport::new(vec![]),
            backend_assessments: vec![],
            license: None,
            created_by: "pg-train-cli-test".to_owned(),
            created_at: "2027-01-01T00:00:00Z".to_owned(),
            text_policy: None,
            signature: None,
        };
        let seed = [0x22u8; 32];
        let msg = pg_pack::signature::domain_separated_signed_bytes_v2(
            pg_pack::CONTAINER_VERSION,
            manifest.to_canonical_json().as_bytes(),
            rt,
            0,
            foma,
            None,
            0,
            None,
            0,
            None,
        );
        manifest.signature = Some(pg_pack::sign(&seed, &msg, Some("k1".to_owned())));
        pg_pack::write_pack_v2(
            &manifest,
            &pg_pack::PackV2Sections {
                runtime_payload: rt,
                runtime_flags: 0,
                foma_payload: foma,
                meta_payload: None,
                meta_flags: 0,
                screen_payload: None,
                screen_flags: 0,
                tier0_payload: None,
                training_payload: Some(b"trng"),
                morphlm_payload: Some(b"mlm1"),
                morphlm_vocab_payload: Some(b"mlv1"),
                speller_weights_payload: None,
            },
        )
        .unwrap()
    }

    #[test]
    fn parse_args_validates_embed_swgt_and_embed_out() {
        assert!(
            parse_args(&args(&[
                "--features",
                "a.jsonl",
                "--embed-out",
                "out.pgpack"
            ]))
            .err()
            .unwrap()
            .usage
        );
        assert!(
            parse_args(&args(&[
                "--features",
                "a.jsonl",
                "--embed-swgt",
                "--report"
            ]))
            .err()
            .unwrap()
            .usage
        );
        assert!(
            parse_args(&args(&[
                "--features",
                "a.jsonl",
                "--embed-swgt",
                "in.pgpack",
                "--embed-out",
                "--out-toml"
            ]))
            .err()
            .unwrap()
            .usage
        );
        let ok_args = args(&["--features", "a.jsonl", "--embed-swgt", "in.pgpack"]);
        let ok = parse_args(&ok_args).unwrap();
        assert_eq!(ok.embed_swgt, Some("in.pgpack"));
        assert_eq!(ok.embed_out, None);

        let col_err = run_calibrate_weights(&args(&[
            "--features",
            "a.jsonl",
            "--embed-swgt",
            "same.pgpack",
            "--out-toml",
            "./same.pgpack",
        ]))
        .unwrap_err();
        assert!(col_err.usage);

        // When --embed-out is set, --embed-swgt is still protected against --report / --out-toml collisions.
        for flag in ["--report", "--out-toml"] {
            let err = run_calibrate_weights(&args(&[
                "--features",
                "a.jsonl",
                "--embed-swgt",
                "in.pgpack",
                "--embed-out",
                "out.pgpack",
                flag,
                "./in.pgpack",
            ]))
            .unwrap_err();
            assert!(err.usage, "expected collision rejection for {flag}");
        }

        // Empty or whitespace-only --embed-swgt / --embed-out paths rejected.
        for bad in [
            vec!["--features", "a.jsonl", "--embed-swgt", "   "],
            vec![
                "--features",
                "a.jsonl",
                "--embed-swgt",
                "in.pgpack",
                "--embed-out",
                "",
            ],
        ] {
            assert!(parse_args(&args(&bad)).err().unwrap().usage);
        }
    }

    #[test]
    fn run_calibrate_weights_embeds_swgt_on_pass_and_skips_on_gate_failure() {
        let dir = tempfile::tempdir().unwrap();
        let pack_in = dir.path().join("in.pgpack");
        let pack_out = dir.path().join("out.pgpack");
        let feat_pass = dir.path().join("pass.jsonl");
        let report_pass = dir.path().join("report_pass.json");
        let orig = make_signed_v2_pack();
        fs::write(&pack_in, &orig).unwrap();

        let pass_line = r#"{"schema":"pangloss.speller_bench.features/v1","group":"swh","category":"ctx_200","candidates":[{"is_gold":true,"edits":1,"lm_nll":0.2},{"is_gold":false,"edits":1,"lm_nll":2.5}]}"#;
        fs::write(&feat_pass, format!("{pass_line}\n").repeat(25)).unwrap();

        // Gate-passing run embeds into --embed-out and preserves signature + sibling sections.
        let out = run_calibrate_weights(&args(&[
            "--features",
            feat_pass.to_str().unwrap(),
            "--min-dev",
            "10",
            "--embed-swgt",
            pack_in.to_str().unwrap(),
            "--embed-out",
            pack_out.to_str().unwrap(),
            "--report",
            report_pass.to_str().unwrap(),
        ]))
        .unwrap();
        let summary: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(summary["embedded_swgt"], true);
        assert_eq!(summary["swgt_embed"]["embedded"], true);
        assert!(summary["swgt_embed"]["swgt_bytes"].as_u64().unwrap() > 0);
        let read_out = pg_pack::read_pack_with_limits(
            &fs::read(&pack_out).unwrap(),
            pg_pack::PackLimits::untrusted_native(),
        )
        .unwrap();
        assert_eq!(read_out.signature_state, pg_pack::SignatureState::Valid);
        assert_eq!(read_out.training_payload.as_deref(), Some(&b"trng"[..]));
        assert_eq!(read_out.morphlm_payload.as_deref(), Some(&b"mlm1"[..]));
        assert_eq!(
            read_out.morphlm_vocab_payload.as_deref(),
            Some(&b"mlv1"[..])
        );
        let embedded_text =
            std::str::from_utf8(read_out.speller_weights_payload.as_deref().unwrap()).unwrap();
        assert!(embedded_text.contains("format = \"pangloss-suggest-weights/v1\""));

        // In-place run (--embed-swgt alone without --out-toml or --report).
        let inplace_pack = dir.path().join("inplace.pgpack");
        fs::write(&inplace_pack, &orig).unwrap();
        let inplace_out = run_calibrate_weights(&args(&[
            "--features",
            feat_pass.to_str().unwrap(),
            "--min-dev",
            "10",
            "--embed-swgt",
            inplace_pack.to_str().unwrap(),
        ]))
        .unwrap();
        let inplace_sum: serde_json::Value = serde_json::from_str(&inplace_out).unwrap();
        assert_eq!(inplace_sum["embedded_swgt"], true);
        let read_inplace = pg_pack::read_pack_with_limits(
            &fs::read(&inplace_pack).unwrap(),
            pg_pack::PackLimits::untrusted_native(),
        )
        .unwrap();
        assert_eq!(read_inplace.signature_state, pg_pack::SignatureState::Valid);
        assert!(read_inplace.speller_weights_payload.is_some());

        // Gate-failing run (insufficient_dev_samples + vouched hijack failure) leaves packs untouched.
        let feat_fail = dir.path().join("fail.jsonl");
        let report_fail = dir.path().join("report_fail.json");
        let fail_out_pack = dir.path().join("must_not_exist.pgpack");
        let hijack_line = r#"{"group":"swh","category":"vouched_hijack","candidates":[{"is_gold":true,"edit_cost":2.0,"is_vouched":false},{"is_gold":false,"edit_cost":1.0,"is_vouched":true}]}"#;
        fs::write(&feat_fail, format!("{hijack_line}\n").repeat(20)).unwrap();

        let err = run_calibrate_weights(&args(&[
            "--features",
            feat_fail.to_str().unwrap(),
            "--min-dev",
            "50",
            "--max-hijack-rate",
            "0.01",
            "--embed-swgt",
            pack_in.to_str().unwrap(),
            "--embed-out",
            fail_out_pack.to_str().unwrap(),
            "--report",
            report_fail.to_str().unwrap(),
        ]))
        .unwrap_err();
        assert!(!err.usage);
        assert!(err.raw_json.is_some());
        let fail_sum: serde_json::Value =
            serde_json::from_str(err.raw_json.as_deref().unwrap()).unwrap();
        assert_eq!(fail_sum["gates_passed"], false);
        assert_eq!(fail_sum["embedded_swgt"], false);
        assert_eq!(fail_sum["swgt_embed"]["embedded"], false);
        assert_eq!(fail_sum["swgt_embed"]["skipped_reason"], "gates_failed");
        assert_eq!(fs::read(&pack_in).unwrap(), orig);
        assert!(!fail_out_pack.exists());
        let fail_rep: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&report_fail).unwrap()).unwrap();
        assert_eq!(fail_rep["embedded_swgt"], false);
        assert_eq!(fail_rep["swgt_embed"]["skipped_reason"], "gates_failed");

        // In-place --embed-swgt is also untouched on gate failure.
        let inplace_fail_err = run_calibrate_weights(&args(&[
            "--features",
            feat_fail.to_str().unwrap(),
            "--min-dev",
            "50",
            "--max-hijack-rate",
            "0.01",
            "--embed-swgt",
            pack_in.to_str().unwrap(),
        ]))
        .unwrap_err();
        assert!(!inplace_fail_err.usage);
        assert_eq!(fs::read(&pack_in).unwrap(), orig);
    }

    #[test]
    fn run_calibrate_weights_refuses_embed_swgt_on_fallback_even_when_gates_pass() {
        let dir = tempfile::tempdir().unwrap();
        let pack_in = dir.path().join("in.pgpack");
        let pack_out = dir.path().join("must_not_exist.pgpack");
        let feat_small = dir.path().join("small.jsonl");
        let report_path = dir.path().join("report.json");
        let orig = make_signed_v2_pack();
        fs::write(&pack_in, &orig).unwrap();

        let pass_line = r#"{"schema":"pangloss.speller_bench.features/v1","group":"swh","category":"ctx_200","candidates":[{"is_gold":true,"edits":1,"lm_nll":0.2},{"is_gold":false,"edits":1,"lm_nll":2.5}]}"#;
        fs::write(&feat_small, format!("{pass_line}\n").repeat(5)).unwrap();

        let out = run_calibrate_weights(&args(&[
            "--features",
            feat_small.to_str().unwrap(),
            "--min-dev",
            "20",
            "--embed-swgt",
            pack_in.to_str().unwrap(),
            "--embed-out",
            pack_out.to_str().unwrap(),
            "--report",
            report_path.to_str().unwrap(),
        ]))
        .unwrap();
        let summary: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(summary["gates_passed"], true);
        assert_eq!(summary["fallback_reason"], "insufficient_dev_samples");
        assert_eq!(summary["embedded_swgt"], false);
        assert_eq!(summary["swgt_embed"]["embedded"], false);
        assert_eq!(
            summary["swgt_embed"]["skipped_reason"],
            "insufficient_dev_samples"
        );
        assert!(!pack_out.exists());
        assert_eq!(fs::read(&pack_in).unwrap(), orig);

        let report: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&report_path).unwrap()).unwrap();
        assert_eq!(report["embedded_swgt"], false);
        assert_eq!(
            report["swgt_embed"]["skipped_reason"],
            "insufficient_dev_samples"
        );
    }

    #[test]
    fn swgt_embed_skip_reason_distinguishes_prior_fallback_from_gate_shrinkage() {
        assert_eq!(
            swgt_embed_skip_reason(false, 1.0, None).as_deref(),
            Some("gates_failed")
        );
        assert_eq!(
            swgt_embed_skip_reason(true, 0.0, Some("insufficient_dev_samples")).as_deref(),
            Some("insufficient_dev_samples")
        );
        assert_eq!(
            swgt_embed_skip_reason(true, 0.0, Some("gate_fallback_to_default")).as_deref(),
            Some("gate_fallback_to_default")
        );
        assert_eq!(
            swgt_embed_skip_reason(true, 0.0, None).as_deref(),
            Some("fallback_to_default")
        );
        assert_eq!(
            swgt_embed_skip_reason(true, 0.5, Some("gate_shrinkage")),
            None
        );
        assert_eq!(swgt_embed_skip_reason(true, 1.0, None), None);
    }
}
