//! `pg-train`: cold CLI for the held-out deploy gate, corpus split, and `.pgpack` `MLM1` section.
#![forbid(unsafe_code)]

mod cli_calibrate;
mod cli_select_morphlm;
mod cli_transfer;

use std::fs::{self, File};
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::process::ExitCode;

use pg_pack::PackLimits;
use pg_train::{
    attach_mlm_gated, evaluate_deploy_gate, inspect_pack_mlm, split_corpus_lines, strip_mlm,
    DeployGateConfig, DeployGateVerdict, HeldOutMetrics, DEFAULT_HELD_OUT_RATIO,
    DEFAULT_SPLIT_SEED,
};
use serde::Serialize;
use serde_json::json;

const MAX_JSON_BYTES: u64 = 4 * 1024 * 1024;
const MAX_CORPUS_BYTES: u64 = 128 * 1024 * 1024;

const fn max_pack_bytes() -> u64 {
    PackLimits::untrusted_native().version.max_total_bytes
}

const fn max_mlm_bytes() -> u64 {
    PackLimits::untrusted_native().version.max_morphlm_bytes
}

#[derive(Debug)]
struct CliFailure {
    usage: bool,
    message: String,
    raw_json: Option<String>,
}

impl CliFailure {
    fn usage(message: impl Into<String>) -> Self {
        Self {
            usage: true,
            message: message.into(),
            raw_json: None,
        }
    }

    fn runtime(message: impl Into<String>) -> Self {
        Self {
            usage: false,
            message: message.into(),
            raw_json: None,
        }
    }

    fn structured_failure(raw_json: String) -> Self {
        Self {
            usage: false,
            message: String::new(),
            raw_json: Some(raw_json),
        }
    }
}

fn help_text() -> &'static str {
    "pg-train — held-out deploy gate, corpus splitter, PGBASE1 collapse/finetune, and .pgpack MLM1 driver\n\
     \n\
     USAGE:\n\
     \x20 pg-train gate --metrics <metrics.json> [--config <config.json>]\n\
     \x20 pg-train split --input <corpus.txt> --train-out <train.txt> --held-out-out <held.txt> [--ratio <0.10>] [--seed <u64>]\n\
     \x20 pg-train attach-mlm --pack <in.pgpack> --mlm <payload.bin> --verdict <verdict.json> --out <out.pgpack>\n\
     \x20 pg-train strip-mlm --pack <in.pgpack> --out <out.pgpack>\n\
     \x20 pg-train inspect --pack <in.pgpack>\n\
     \x20 pg-train collapse --base <base.pgbase1> --inventory <inv.json> [--out <out.pgmlm1>] [--pack <in.pgpack> --out-pack <out.pgpack>] [--emit-mlv1 <mlv1.json>] [--quant f32|i8] [--sem-vecs <sem.json>] [--grammar-hash <hex>] [--vocab-hash <hex>] [--config <collapse.json>] [--verify]\n\
     \x20 pg-train finetune --base <base.pgbase1> --inventory <inv.json> --corpus <train.jsonl> [--dev <dev.jsonl>] [--report <report.json>] [--out <out.pgmlm1>] [--pack <in.pgpack> --out-pack <out.pgpack>] [--emit-mlv1 <mlv1.json>] [--quant f32|i8] [--sem-vecs <sem.json>] [--grammar-hash <hex>] [--vocab-hash <hex>] [--collapse-config <collapse.json>] [--config <finetune.json>] [--verify]\n\
     \x20 pg-train calibrate-weights [--features <features.jsonl>]... [--group-features <group> <features.jsonl>]... [--out-toml <weights.toml>] [--report <report.json>] [--embed-swgt <pack.pgpack> [--embed-out <out.pgpack>]] [--morphlm-report <select.json>] [--language <tag>] [--shrinkage <f64>] [--min-dev <usize>] [--max-rare-drop-pp <f64>] [--max-hijack-rate <f64>] [--tau-loss <f64>] [--v1-only] [--lolo] [--no-lolo] [--config <cfg.json>]\n\
     \x20   (--morphlm-report merges affix_weight, bayes_lift_alpha, temperature from select-morphlm; lm_units_per_nat and entropy_gate_strength come from the fitted WeightVector)\n\
     \x20 pg-train select-morphlm --baseline <baseline.json> --candidate <cand.json> [--candidate <cand.json>...] [--max-rare-drop-pp <0.5>] [--max-hijack <0>] [--max-deadline-increase <2>] [--out-json <report.json>] [--out-toml <morphlm.toml>]\n"
}

fn parse_flags(args: &[String]) -> Result<Vec<(&str, &str)>, CliFailure> {
    let mut flags = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let key = args[i].as_str();
        if !key.starts_with("--") {
            return Err(CliFailure::usage(format!(
                "unexpected positional argument: {key}"
            )));
        }
        let Some(value) = args.get(i + 1) else {
            return Err(CliFailure::usage(format!("flag {key} requires a value")));
        };
        flags.push((key, value.as_str()));
        i += 2;
    }
    Ok(flags)
}

fn check_allowed_flags(flags: &[(&str, &str)], allowed: &[&str]) -> Result<(), CliFailure> {
    for (key, _) in flags {
        if !allowed.contains(key) {
            return Err(CliFailure::usage(format!("unknown flag: {key}")));
        }
    }
    Ok(())
}

fn find_flag<'a>(flags: &[(&'a str, &'a str)], name: &str) -> Result<Option<&'a str>, CliFailure> {
    let mut found = None;
    for (key, value) in flags {
        if *key == name {
            if found.is_some() {
                return Err(CliFailure::usage(format!("duplicate flag: {name}")));
            }
            found = Some(*value);
        }
    }
    Ok(found)
}

fn require_flag<'a>(flags: &[(&'a str, &'a str)], name: &str) -> Result<&'a str, CliFailure> {
    find_flag(flags, name)?
        .ok_or_else(|| CliFailure::usage(format!("missing required flag: {name}")))
}

fn read_file_capped(path: &str, max_bytes: u64) -> Result<Vec<u8>, CliFailure> {
    let file = File::open(path).map_err(|e| CliFailure::runtime(format!("read {path}: {e}")))?;
    let meta = file
        .metadata()
        .map_err(|e| CliFailure::runtime(format!("stat {path}: {e}")))?;
    if meta.len() > max_bytes {
        return Err(CliFailure::runtime(format!(
            "read {path}: file size {} bytes exceeds limit of {max_bytes} bytes",
            meta.len()
        )));
    }
    let mut buf = Vec::new();
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut buf)
        .map_err(|e| CliFailure::runtime(format!("read {path}: {e}")))?;
    if (buf.len() as u64) > max_bytes {
        return Err(CliFailure::runtime(format!(
            "read {path}: file exceeds limit of {max_bytes} bytes"
        )));
    }
    Ok(buf)
}

fn read_text_capped(path: &str, max_bytes: u64) -> Result<String, CliFailure> {
    let bytes = read_file_capped(path, max_bytes)?;
    String::from_utf8(bytes).map_err(|e| CliFailure::runtime(format!("read {path}: {e}")))
}

fn read_json<T: serde::de::DeserializeOwned>(path: &str) -> Result<T, CliFailure> {
    let text = read_text_capped(path, MAX_JSON_BYTES)?;
    serde_json::from_str(&text).map_err(|e| CliFailure::runtime(format!("parse {path}: {e}")))
}

fn to_json<T: Serialize>(value: &T) -> Result<String, CliFailure> {
    serde_json::to_string(value).map_err(|e| CliFailure::runtime(format!("serialize output: {e}")))
}

fn format_lines(lines: &[String]) -> String {
    if lines.is_empty() {
        return String::new();
    }
    let mut out = lines.join("\n");
    out.push('\n');
    out
}

fn run_gate(args: &[String]) -> Result<String, CliFailure> {
    let flags = parse_flags(args)?;
    check_allowed_flags(&flags, &["--metrics", "--config"])?;
    let metrics_path = require_flag(&flags, "--metrics")?;
    let metrics: HeldOutMetrics = read_json(metrics_path)?;
    let config = match find_flag(&flags, "--config")? {
        Some(path) => read_json(path)?,
        None => DeployGateConfig::default(),
    };
    let verdict = evaluate_deploy_gate(&config, &metrics);
    to_json(&verdict)
}

fn normalize_path(path: &str) -> PathBuf {
    let mut out = PathBuf::new();
    for component in Path::new(path).components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => match out.components().next_back() {
                Some(Component::Normal(_)) => {
                    out.pop();
                }
                Some(Component::RootDir | Component::Prefix(_)) => {}
                Some(Component::ParentDir) | None => out.push(component.as_os_str()),
                Some(Component::CurDir) => unreachable!("CurDir components are filtered"),
            },
            other => out.push(other.as_os_str()),
        }
    }
    out
}

pub(crate) fn same_output_path(a: &str, b: &str) -> bool {
    if normalize_path(a) == normalize_path(b) {
        return true;
    }
    match (fs::canonicalize(a), fs::canonicalize(b)) {
        (Ok(ca), Ok(cb)) => ca == cb,
        _ => false,
    }
}

fn run_split(args: &[String]) -> Result<String, CliFailure> {
    let flags = parse_flags(args)?;
    check_allowed_flags(
        &flags,
        &[
            "--input",
            "--train-out",
            "--held-out-out",
            "--ratio",
            "--seed",
        ],
    )?;
    let input_path = require_flag(&flags, "--input")?;
    let train_out = require_flag(&flags, "--train-out")?;
    let held_out_out = require_flag(&flags, "--held-out-out")?;
    if same_output_path(train_out, held_out_out) {
        return Err(CliFailure::usage(
            "--train-out and --held-out-out must be different paths",
        ));
    }
    if same_output_path(train_out, input_path) || same_output_path(held_out_out, input_path) {
        return Err(CliFailure::usage(
            "--train-out and --held-out-out must not collide with --input",
        ));
    }
    let ratio = match find_flag(&flags, "--ratio")? {
        Some(raw) => raw
            .parse::<f64>()
            .map_err(|_| CliFailure::usage(format!("invalid --ratio value: {raw}")))?,
        None => DEFAULT_HELD_OUT_RATIO,
    };
    let seed = match find_flag(&flags, "--seed")? {
        Some(raw) => raw
            .parse::<u64>()
            .map_err(|_| CliFailure::usage(format!("invalid --seed value: {raw}")))?,
        None => DEFAULT_SPLIT_SEED,
    };

    let input = read_text_capped(input_path, MAX_CORPUS_BYTES)?;
    let split =
        split_corpus_lines(&input, ratio, seed).map_err(|e| CliFailure::usage(e.to_string()))?;

    fs::write(train_out, format_lines(&split.train))
        .map_err(|e| CliFailure::runtime(format!("write {train_out}: {e}")))?;
    fs::write(held_out_out, format_lines(&split.held_out))
        .map_err(|e| CliFailure::runtime(format!("write {held_out_out}: {e}")))?;

    to_json(&json!({
        "status": "split",
        "total_lines": split.train.len() + split.held_out.len(),
        "train_lines": split.train.len(),
        "held_out_lines": split.held_out.len(),
        "ratio": ratio,
        "seed": seed,
    }))
}

fn run_attach_mlm(args: &[String]) -> Result<String, CliFailure> {
    let flags = parse_flags(args)?;
    check_allowed_flags(&flags, &["--pack", "--mlm", "--verdict", "--out"])?;
    let pack_path = require_flag(&flags, "--pack")?;
    let mlm_path = require_flag(&flags, "--mlm")?;
    let verdict_path = require_flag(&flags, "--verdict")?;
    let out_path = require_flag(&flags, "--out")?;

    let pack_bytes = read_file_capped(pack_path, max_pack_bytes())?;
    let mlm_bytes = read_file_capped(mlm_path, max_mlm_bytes())?;
    let verdict: DeployGateVerdict = read_json(verdict_path)?;

    let outcome = attach_mlm_gated(&pack_bytes, &mlm_bytes, &verdict)
        .map_err(|e| CliFailure::runtime(e.to_string()))?;
    fs::write(out_path, &outcome.pack_bytes)
        .map_err(|e| CliFailure::runtime(format!("write {out_path}: {e}")))?;

    to_json(&json!({
        "status": if outcome.skipped { "skipped" } else { "attached" },
        "skipped": outcome.skipped,
        "mlm1_bytes": outcome.mlm1_bytes,
        "reasons": outcome.reasons,
        "out": out_path,
    }))
}

fn run_strip_mlm(args: &[String]) -> Result<String, CliFailure> {
    let flags = parse_flags(args)?;
    check_allowed_flags(&flags, &["--pack", "--out"])?;
    let pack_path = require_flag(&flags, "--pack")?;
    let out_path = require_flag(&flags, "--out")?;

    let pack_bytes = read_file_capped(pack_path, max_pack_bytes())?;
    let stripped = strip_mlm(&pack_bytes).map_err(|e| CliFailure::runtime(e.to_string()))?;
    fs::write(out_path, &stripped)
        .map_err(|e| CliFailure::runtime(format!("write {out_path}: {e}")))?;

    to_json(&json!({
        "status": "stripped",
        "out": out_path,
        "bytes": stripped.len(),
    }))
}

fn run_inspect(args: &[String]) -> Result<String, CliFailure> {
    let flags = parse_flags(args)?;
    check_allowed_flags(&flags, &["--pack"])?;
    let pack_path = require_flag(&flags, "--pack")?;
    let pack_bytes = read_file_capped(pack_path, max_pack_bytes())?;
    let info = inspect_pack_mlm(&pack_bytes).map_err(|e| CliFailure::runtime(e.to_string()))?;
    to_json(&info)
}

fn dispatch(args: &[String]) -> Result<String, CliFailure> {
    let Some((command, rest)) = args.split_first() else {
        return Err(CliFailure::usage(
            "missing subcommand (expected gate, split, attach-mlm, strip-mlm, inspect, collapse, finetune, calibrate-weights, or select-morphlm)",
        ));
    };
    match command.as_str() {
        "--help" | "-h" | "help" => Ok(help_text().trim_end().to_string()),
        "gate" => run_gate(rest),
        "split" => run_split(rest),
        "attach-mlm" => run_attach_mlm(rest),
        "strip-mlm" => run_strip_mlm(rest),
        "inspect" => run_inspect(rest),
        "collapse" => cli_transfer::run_collapse(rest),
        "finetune" => cli_transfer::run_finetune(rest),
        "calibrate-weights" => cli_calibrate::run_calibrate_weights(rest),
        "select-morphlm" => cli_select_morphlm::run_select_morphlm(rest),
        other => Err(CliFailure::usage(format!("unknown subcommand: {other}"))),
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match dispatch(&args) {
        Ok(output) => {
            println!("{output}");
            ExitCode::SUCCESS
        }
        Err(err) => {
            if let Some(raw) = err.raw_json {
                println!("{raw}");
                return ExitCode::FAILURE;
            }
            let doc = json!({
                "status": "error",
                "code": if err.usage { "usage" } else { "runtime" },
                "error": err.message,
            });
            println!("{doc}");
            if err.usage {
                ExitCode::from(2)
            } else {
                ExitCode::FAILURE
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pg_health::health::HealthReport;
    use pg_pack::{
        fingerprint_v2_hex, write_pack_v2, PackManifest, PackV2Sections, RequiredRuntimeFeatures,
        CONTAINER_VERSION, MANIFEST_SCHEMA_VERSION,
    };

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_string()).collect()
    }

    fn minimal_pack() -> Vec<u8> {
        let runtime = b"rt";
        let foma = b"";
        let manifest = PackManifest {
            manifest_schema_version: MANIFEST_SCHEMA_VERSION,
            grammar_id: "pg1:cli-test:0.61.0".to_string(),
            package_fingerprint: fingerprint_v2_hex(runtime, foma, None, None, None),
            required_runtime_features: RequiredRuntimeFeatures {
                payload_format_version: CONTAINER_VERSION,
                runtime_operations: vec![],
                foma_feature_level: 1,
                hc_port_semver: (0, 61, 0),
                extensions: vec![],
            },
            fst_health: HealthReport::new(vec![]),
            backend_assessments: vec![],
            license: None,
            created_by: "pg-train-cli-test".to_string(),
            created_at: "2026-12-30T00:00:00Z".to_string(),
            text_policy: None,
            signature: None,
        };
        write_pack_v2(&manifest, &PackV2Sections::minimal(runtime, foma)).unwrap()
    }

    #[test]
    fn cli_gate_split_attach_inspect_strip_end_to_end() {
        let dir = tempfile::tempdir().unwrap();
        let metrics_path = dir.path().join("metrics.json");
        let verdict_path = dir.path().join("verdict.json");
        let skip_verdict_path = dir.path().join("skip.json");
        let corpus_path = dir.path().join("corpus.txt");
        let train_path = dir.path().join("train.txt");
        let held_path = dir.path().join("held.txt");
        let pack_path = dir.path().join("base.pgpack");
        let mlm_path = dir.path().join("model.mlm1");
        let skipped_pack_path = dir.path().join("skipped.pgpack");
        let attached_pack_path = dir.path().join("attached.pgpack");
        let stripped_pack_path = dir.path().join("stripped.pgpack");

        fs::write(
            &metrics_path,
            r#"{"corpus_verses":2600,"delta_nll":-0.35,"recovery_lift_pp":2.5,"far":0.03}"#,
        )
        .unwrap();
        let gate_out = dispatch(&args(&[
            "gate",
            "--metrics",
            metrics_path.to_str().unwrap(),
        ]))
        .unwrap();
        assert_eq!(gate_out, r#"{"status":"pass"}"#);
        fs::write(&verdict_path, &gate_out).unwrap();
        fs::write(
            &skip_verdict_path,
            r#"{"status":"skip","reasons":["thin"]}"#,
        )
        .unwrap();

        let corpus: String = (0..20).map(|i| format!("line-{i}\n")).collect();
        fs::write(&corpus_path, corpus).unwrap();
        let split_out = dispatch(&args(&[
            "split",
            "--input",
            corpus_path.to_str().unwrap(),
            "--train-out",
            train_path.to_str().unwrap(),
            "--held-out-out",
            held_path.to_str().unwrap(),
            "--ratio",
            "0.2",
            "--seed",
            "99",
        ]))
        .unwrap();
        let split_json: serde_json::Value = serde_json::from_str(&split_out).unwrap();
        assert_eq!(split_json["total_lines"], 20);

        let base_pack = minimal_pack();
        let mlm_bytes = b"mlm1-cli-payload";
        fs::write(&pack_path, &base_pack).unwrap();
        fs::write(&mlm_path, mlm_bytes).unwrap();

        let skip_out = dispatch(&args(&[
            "attach-mlm",
            "--pack",
            pack_path.to_str().unwrap(),
            "--mlm",
            mlm_path.to_str().unwrap(),
            "--verdict",
            skip_verdict_path.to_str().unwrap(),
            "--out",
            skipped_pack_path.to_str().unwrap(),
        ]))
        .unwrap();
        let skip_json: serde_json::Value = serde_json::from_str(&skip_out).unwrap();
        assert_eq!(skip_json["skipped"], true);
        assert_eq!(fs::read(&skipped_pack_path).unwrap(), base_pack);

        let attach_out = dispatch(&args(&[
            "attach-mlm",
            "--pack",
            pack_path.to_str().unwrap(),
            "--mlm",
            mlm_path.to_str().unwrap(),
            "--verdict",
            verdict_path.to_str().unwrap(),
            "--out",
            attached_pack_path.to_str().unwrap(),
        ]))
        .unwrap();
        let attach_json: serde_json::Value = serde_json::from_str(&attach_out).unwrap();
        assert_eq!(attach_json["skipped"], false);
        assert_eq!(attach_json["mlm1_bytes"], mlm_bytes.len());

        let inspect_out = dispatch(&args(&[
            "inspect",
            "--pack",
            attached_pack_path.to_str().unwrap(),
        ]))
        .unwrap();
        let inspect_json: serde_json::Value = serde_json::from_str(&inspect_out).unwrap();
        assert_eq!(inspect_json["present"], true);
        assert_eq!(inspect_json["byte_len"], mlm_bytes.len());

        dispatch(&args(&[
            "strip-mlm",
            "--pack",
            attached_pack_path.to_str().unwrap(),
            "--out",
            stripped_pack_path.to_str().unwrap(),
        ]))
        .unwrap();
        let inspect_stripped = dispatch(&args(&[
            "inspect",
            "--pack",
            stripped_pack_path.to_str().unwrap(),
        ]))
        .unwrap();
        let inspect_stripped_json: serde_json::Value =
            serde_json::from_str(&inspect_stripped).unwrap();
        assert_eq!(inspect_stripped_json["present"], false);
    }

    #[test]
    fn cli_rejects_bad_subcommand_and_flags() {
        assert!(dispatch(&args(&[])).unwrap_err().usage);
        assert!(dispatch(&args(&["nope"])).unwrap_err().usage);
        assert!(dispatch(&args(&["gate"])).unwrap_err().usage);
        assert!(
            dispatch(&args(&["gate", "--unknown", "x"]))
                .unwrap_err()
                .usage
        );
        assert!(
            dispatch(&args(&[
                "split",
                "--input",
                "in.txt",
                "--train-out",
                "same.txt",
                "--held-out-out",
                "./same.txt",
            ]))
            .unwrap_err()
            .usage
        );
        assert!(
            dispatch(&args(&[
                "split",
                "--input",
                "in.txt",
                "--train-out",
                "sub/../same.txt",
                "--held-out-out",
                "same.txt",
            ]))
            .unwrap_err()
            .usage
        );
        assert!(
            dispatch(&args(&[
                "split",
                "--input",
                "corpus.txt",
                "--train-out",
                "dir/../corpus.txt",
                "--held-out-out",
                "held.txt",
            ]))
            .unwrap_err()
            .usage
        );
        assert!(
            dispatch(&args(&[
                "split",
                "--input",
                "corpus.txt",
                "--train-out",
                "train.txt",
                "--held-out-out",
                "./corpus.txt",
            ]))
            .unwrap_err()
            .usage
        );
    }

    #[test]
    fn read_file_capped_enforces_byte_limit() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("payload.bin");
        fs::write(&path, b"0123456789").unwrap();
        let path_str = path.to_str().unwrap();

        assert_eq!(read_file_capped(path_str, 10).unwrap(), b"0123456789");
        let err = read_file_capped(path_str, 9).unwrap_err();
        assert!(!err.usage);
        assert!(err.message.contains("exceeds limit of 9 bytes"));
    }

    #[test]
    fn normalize_path_collapses_curdir_and_parent_without_crossing_root() {
        assert_eq!(normalize_path("a/./b/../c.txt"), PathBuf::from("a/c.txt"));
        assert_eq!(normalize_path("/../a/b/../c"), PathBuf::from("/a/c"));
        assert_eq!(normalize_path("../a/b"), PathBuf::from("../a/b"));
    }
}
