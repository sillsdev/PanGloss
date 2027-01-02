//! CLI handler for `pg-train calibrate-weights`.

use pg_train::calibrate::{
    calibrate_weights, parse_queries_jsonl, CalibrationConfig, CalibrationError, CalibrationQuery,
    IngestSummary,
};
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
            "--out-toml" | "--report" | "--config" | "--language" | "--shrinkage" | "--min-dev"
            | "--max-rare-drop-pp" | "--max-hijack-rate" | "--tau-loss" => {
                let val = args
                    .get(i + 1)
                    .ok_or_else(|| CliFailure::usage(format!("flag {key} requires a value")))?;
                match key {
                    "--out-toml" => set_once(&mut out.out_toml, key, val.as_str())?,
                    "--report" => set_once(&mut out.report, key, val.as_str())?,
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
    if out.out_toml.is_none() && out.report.is_none() {
        return Err(CliFailure::usage(
            "expected at least one of --out-toml <weights.toml> or --report <report.json>",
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
    check_output_paths(
        &[("--out-toml", parsed.out_toml), ("--report", parsed.report)],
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

    let (queries, ingest) = load_queries(&parsed.features)?;
    let report = calibrate_weights(&queries, &cfg).map_err(|e| match e {
        CalibrationError::InvalidConfig(_) => CliFailure::usage(e.to_string()),
        other => CliFailure::runtime(format!("calibrate-weights: {other}")),
    })?;

    let report_json = match parsed.report {
        Some(_) => {
            let mut val = serde_json::to_value(&report)
                .map_err(|e| CliFailure::runtime(format!("serialize output: {e}")))?;
            val["ingest"] = serde_json::to_value(&ingest)
                .map_err(|e| CliFailure::runtime(format!("serialize output: {e}")))?;
            Some(to_json(&val)?)
        }
        None => None,
    };
    let omitted_fields: &[&str] = if cfg.v1_only {
        &[]
    } else {
        &[
            "lm_units_per_nat",
            "entropy_gate_strength",
            "doc_recency_weight",
        ]
    };
    let summary = to_json(&json!({
        "status": if report.gates_passed { "calibrated" } else { "failed_gates" },
        "language": report.language,
        "n_dev": report.n_dev,
        "out_toml": if report.gates_passed { parsed.out_toml } else { None },
        "report": parsed.report,
        "fallback_reason": report.fallback_reason,
        "gates_passed": report.gates_passed,
        "shrink_alpha": report.shrink_alpha,
        "v1_only": cfg.v1_only,
        "v1_toml_partial": !cfg.v1_only,
        "v1_toml_omitted_fields": omitted_fields,
        "calibrated_weights": report.calibrated_weights,
        "default_top1_rate": report.default_metrics.top1_rate,
        "calibrated_top1_rate": report.calibrated_metrics.top1_rate,
        "lolo_delta_top1_pp": report.lolo.as_ref().map(|l| l.delta_top1_pp),
        "ingest": ingest,
    }))?;

    if !report.gates_passed {
        if let (Some(p), Some(text)) = (parsed.report, report_json.as_deref()) {
            write_bytes_atomic(p, text.as_bytes())?;
        }
        return Err(CliFailure::structured_failure(summary));
    }

    let toml_text = parsed.out_toml.map(|_| {
        report
            .calibrated_weights
            .to_suggest_weights_toml(&report.language, report.fallback_reason.as_deref())
    });
    if let (Some(p), Some(text)) = (parsed.report, report_json.as_deref()) {
        write_bytes_atomic(p, text.as_bytes())?;
    }
    if let (Some(p), Some(text)) = (parsed.out_toml, toml_text.as_deref()) {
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
}
