//! CLI handler for `pg-train calibrate-weights`.

use pg_train::calibrate::{
    calibrate_weights, CalibrationConfig, CalibrationError, CalibrationQuery,
};
use serde_json::json;

use crate::cli_transfer::{check_output_paths, write_bytes_atomic};
use crate::{
    read_text_capped, same_output_path, to_json, CliFailure, MAX_CORPUS_BYTES, MAX_JSON_BYTES,
};

struct CalibrateArgs<'a> {
    features: Vec<&'a str>,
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
                if out.features.iter().any(|&prev| same_output_path(prev, val)) {
                    return Err(CliFailure::usage(format!(
                        "duplicate --features path: {val}"
                    )));
                }
                out.features.push(val.as_str());
                i += 2;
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
            "missing required flag: --features <path.jsonl>",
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

fn load_queries(paths: &[&str]) -> Result<Vec<CalibrationQuery>, CliFailure> {
    let mut queries = Vec::new();
    for &path in paths {
        let text = read_text_capped(path, MAX_CORPUS_BYTES)?;
        for (idx, line) in text.lines().enumerate() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let q: CalibrationQuery = serde_json::from_str(trimmed)
                .map_err(|e| CliFailure::runtime(format!("parse {path} line {}: {e}", idx + 1)))?;
            queries.push(q);
        }
    }
    Ok(queries)
}

pub(crate) fn run_calibrate_weights(args: &[String]) -> Result<String, CliFailure> {
    let parsed = parse_args(args)?;
    let mut inputs: Vec<(&str, Option<&str>)> = parsed
        .features
        .iter()
        .map(|&p| ("--features", Some(p)))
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

    let queries = load_queries(&parsed.features)?;
    let report = calibrate_weights(&queries, &cfg).map_err(|e| match e {
        CalibrationError::InvalidConfig(_) => CliFailure::usage(e.to_string()),
        other => CliFailure::runtime(format!("calibrate-weights: {other}")),
    })?;

    let report_json = match parsed.report {
        Some(_) => Some(to_json(&report)?),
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
