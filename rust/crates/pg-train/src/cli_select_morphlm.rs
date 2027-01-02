//! CLI handler for `pg-train select-morphlm`.

use pg_train::calibrate::{
    parse_speller_bench_report, select_morphlm, MorphLmSelectConfig, DEFAULT_MAX_DEADLINE_INCREASE,
    DEFAULT_MAX_HIJACK, DEFAULT_MAX_RARE_DROP_PP,
};

use crate::cli_transfer::{check_output_paths, write_bytes_atomic};
use crate::{read_text_capped, same_output_path, to_json, CliFailure, MAX_JSON_BYTES};

#[derive(Debug)]
struct SelectArgs<'a> {
    baseline: &'a str,
    candidates: Vec<&'a str>,
    max_rare_drop_pp: f64,
    max_hijack: usize,
    max_deadline_increase: usize,
    out_json: Option<&'a str>,
    out_toml: Option<&'a str>,
}

fn parse_f64_flag(flag: &str, raw: &str) -> Result<f64, CliFailure> {
    raw.parse::<f64>()
        .map_err(|e| CliFailure::usage(format!("invalid {flag} value {raw:?}: {e}")))
}

fn parse_usize_flag(flag: &str, raw: &str) -> Result<usize, CliFailure> {
    raw.parse::<usize>()
        .map_err(|e| CliFailure::usage(format!("invalid {flag} value {raw:?}: {e}")))
}

fn set_once<T>(slot: &mut Option<T>, flag: &str, value: T) -> Result<(), CliFailure> {
    if slot.is_some() {
        return Err(CliFailure::usage(format!("duplicate flag: {flag}")));
    }
    *slot = Some(value);
    Ok(())
}

fn require_path<'a>(flag: &str, val: &'a str) -> Result<&'a str, CliFailure> {
    if val.trim().is_empty() {
        return Err(CliFailure::usage(format!(
            "flag {flag} requires a non-empty path"
        )));
    }
    if val.starts_with("--") {
        return Err(CliFailure::usage(format!(
            "flag {flag} expected a path, got flag-like token: {val}"
        )));
    }
    Ok(val)
}

fn parse_args(args: &[String]) -> Result<SelectArgs<'_>, CliFailure> {
    let mut baseline: Option<&str> = None;
    let mut candidates: Vec<&str> = Vec::new();
    let mut max_rare_drop_pp: Option<f64> = None;
    let mut max_hijack: Option<usize> = None;
    let mut max_deadline_increase: Option<usize> = None;
    let mut out_json: Option<&str> = None;
    let mut out_toml: Option<&str> = None;

    let mut i = 0;
    while i < args.len() {
        let key = args[i].as_str();
        match key {
            "--baseline" | "--candidate" | "--out-json" | "--out-toml" => {
                let raw = args
                    .get(i + 1)
                    .ok_or_else(|| CliFailure::usage(format!("flag {key} requires a value")))?;
                let val = require_path(key, raw.as_str())?;
                match key {
                    "--baseline" => set_once(&mut baseline, key, val)?,
                    "--candidate" => {
                        if candidates.iter().any(|prev| same_output_path(prev, val)) {
                            return Err(CliFailure::usage(format!(
                                "duplicate --candidate path: {val}"
                            )));
                        }
                        candidates.push(val);
                    }
                    "--out-json" => set_once(&mut out_json, key, val)?,
                    "--out-toml" => set_once(&mut out_toml, key, val)?,
                    _ => unreachable!(),
                }
                i += 2;
            }
            "--max-rare-drop-pp" | "--max-hijack" | "--max-deadline-increase" => {
                let raw = args
                    .get(i + 1)
                    .ok_or_else(|| CliFailure::usage(format!("flag {key} requires a value")))?;
                match key {
                    "--max-rare-drop-pp" => {
                        set_once(&mut max_rare_drop_pp, key, parse_f64_flag(key, raw)?)?
                    }
                    "--max-hijack" => set_once(&mut max_hijack, key, parse_usize_flag(key, raw)?)?,
                    "--max-deadline-increase" => {
                        set_once(&mut max_deadline_increase, key, parse_usize_flag(key, raw)?)?
                    }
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

    let baseline =
        baseline.ok_or_else(|| CliFailure::usage("missing required flag: --baseline <path>"))?;
    if candidates.is_empty() {
        return Err(CliFailure::usage(
            "missing required flag: --candidate <path> (pass at least one)",
        ));
    }
    if let Some(dup) = candidates
        .iter()
        .find(|cand| same_output_path(baseline, cand))
    {
        return Err(CliFailure::usage(format!(
            "--candidate path collides with --baseline: {dup}"
        )));
    }
    Ok(SelectArgs {
        baseline,
        candidates,
        max_rare_drop_pp: max_rare_drop_pp.unwrap_or(DEFAULT_MAX_RARE_DROP_PP),
        max_hijack: max_hijack.unwrap_or(DEFAULT_MAX_HIJACK),
        max_deadline_increase: max_deadline_increase.unwrap_or(DEFAULT_MAX_DEADLINE_INCREASE),
        out_json,
        out_toml,
    })
}

pub(crate) fn run_select_morphlm(args: &[String]) -> Result<String, CliFailure> {
    let parsed = parse_args(args)?;
    let mut inputs: Vec<(&str, Option<&str>)> = vec![("--baseline", Some(parsed.baseline))];
    for cand in &parsed.candidates {
        inputs.push(("--candidate", Some(*cand)));
    }
    check_output_paths(
        &[
            ("--out-json", parsed.out_json),
            ("--out-toml", parsed.out_toml),
        ],
        &inputs,
    )?;

    let cfg = MorphLmSelectConfig {
        max_rare_drop_pp: parsed.max_rare_drop_pp,
        max_hijack: parsed.max_hijack,
        max_deadline_increase: parsed.max_deadline_increase,
    };
    cfg.validate()
        .map_err(|e| CliFailure::usage(e.to_string()))?;

    let base_text = read_text_capped(parsed.baseline, MAX_JSON_BYTES)?;
    let baseline = parse_speller_bench_report(parsed.baseline, &base_text)
        .map_err(|e| CliFailure::runtime(e.to_string()))?;

    let mut candidates = Vec::with_capacity(parsed.candidates.len());
    for path in &parsed.candidates {
        let text = read_text_capped(path, MAX_JSON_BYTES)?;
        let summary = parse_speller_bench_report(path, &text)
            .map_err(|e| CliFailure::runtime(e.to_string()))?;
        candidates.push(summary);
    }

    let report = select_morphlm(&baseline, &candidates, &cfg)
        .map_err(|e| CliFailure::runtime(e.to_string()))?;
    let json = to_json(&report)?;
    if let Some(p) = parsed.out_toml {
        let toml = report.selected_params.to_toml_snippet();
        write_bytes_atomic(p, toml.as_bytes())?;
    }
    if let Some(p) = parsed.out_json {
        write_bytes_atomic(p, json.as_bytes())?;
    }
    Ok(json)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_string()).collect()
    }

    #[test]
    fn parse_args_rejects_bad_invocations_and_collisions() {
        assert!(
            parse_args(&args(&["--candidate", "a.json"]))
                .unwrap_err()
                .usage
        );
        assert!(
            parse_args(&args(&["--baseline", "base.json"]))
                .unwrap_err()
                .usage
        );
        assert!(
            parse_args(&args(&[
                "--baseline",
                "base.json",
                "--candidate",
                "a.json",
                "--candidate",
                "./a.json"
            ]))
            .unwrap_err()
            .usage
        );
        assert!(
            parse_args(&args(&["--baseline", "--candidate", "a.json"]))
                .unwrap_err()
                .usage
        );
        assert!(
            parse_args(&args(&["--baseline", "base.json", "--candidate", "   "]))
                .unwrap_err()
                .usage
        );
        assert!(
            parse_args(&args(&[
                "--baseline",
                "same.json",
                "--candidate",
                "./same.json"
            ]))
            .unwrap_err()
            .usage
        );

        let col_in = run_select_morphlm(&args(&[
            "--baseline",
            "base.json",
            "--candidate",
            "cand.json",
            "--out-json",
            "./cand.json",
        ]))
        .unwrap_err();
        assert!(col_in.usage);

        let col_out = run_select_morphlm(&args(&[
            "--baseline",
            "base.json",
            "--candidate",
            "cand.json",
            "--out-json",
            "same.out",
            "--out-toml",
            "sub/../same.out",
        ]))
        .unwrap_err();
        assert!(col_out.usage);
    }

    #[test]
    fn run_select_morphlm_writes_json_and_toml_outputs() {
        let dir = tempfile::tempdir().unwrap();
        let base_p = dir.path().join("base.json");
        let c1_p = dir.path().join("c1.json");
        let out_json = dir.path().join("decision.json");
        let out_toml = dir.path().join("morphlm.toml");
        fs::write(
            &base_p,
            r#"{"lang":"tur","lmUnitsPerNat":0.0,"contextual":{"ctx_200":{"count":100,"top1Pct":88.0,"top5Pct":98.0,"latencyP50Ms":50.0}}}"#,
        )
        .unwrap();
        fs::write(
            &c1_p,
            r#"{"lang":"tur","lmUnitsPerNat":0.8,"lmAffixWeight":0.25,"contextual":{"ctx_200":{"count":100,"top1Pct":91.0,"top5Pct":99.0,"latencyP50Ms":52.0}}}"#,
        )
        .unwrap();

        let stdout = run_select_morphlm(&args(&[
            "--baseline",
            base_p.to_str().unwrap(),
            "--candidate",
            c1_p.to_str().unwrap(),
            "--out-json",
            out_json.to_str().unwrap(),
            "--out-toml",
            out_toml.to_str().unwrap(),
        ]))
        .unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&stdout).unwrap();
        assert_eq!(parsed["selected_baseline"], false);
        assert_eq!(parsed["selected_params"]["lm_units_per_nat"], 0.8);
        assert!(out_json.exists());
        let toml = fs::read_to_string(&out_toml).unwrap();
        assert!(toml.contains("[morphlm]"));
        assert!(toml.contains("lm_units_per_nat = 0.8"));
        assert!(toml.contains("affix_weight = 0.25"));
    }
}
