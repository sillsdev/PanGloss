#![allow(clippy::print_stderr, clippy::disallowed_methods)]
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use pg_facts::{FactsOptions, ProducerIdentity, StatsInput};

pub(crate) fn run_facts(args: &[String]) -> ExitCode {
    let json = crate::cli_error::json_requested("facts", args);
    let fail = |code: &str, message: &str| fail(json, code, message);
    let parsed = match parse_args(args) {
        Ok(parsed) => parsed,
        Err(message) => return crate::cli_error::finish("facts", args, Err(message)),
    };
    if parsed.snapshot.extension().and_then(|value| value.to_str()) != Some("json") {
        return fail(
            "unsupported_facts_source",
            "facts accepts only current pg-snapshot JSON input",
        );
    }
    let input_paths = [
        Some(&parsed.snapshot),
        Some(&parsed.context),
        parsed.stats_cache.as_ref(),
        parsed.stats_manifest.as_ref(),
    ];
    let paths_alias = input_paths.iter().enumerate().any(|(left_index, left)| {
        left.is_some_and(|left| {
            input_paths
                .iter()
                .skip(left_index + 1)
                .flatten()
                .any(|right| same_path(left, right))
                || same_path(left, &parsed.output)
        })
    });
    if paths_alias {
        return fail(
            "input_output_collision",
            "Snapshot, context, stats cache, manifest, and output paths must not resolve to the same file",
        );
    }
    let source = match std::fs::read(parsed.snapshot) {
        Ok(bytes) => bytes,
        Err(error) => return fail("facts_write_failed", &error.to_string()),
    };
    let context = match std::fs::read(parsed.context) {
        Ok(bytes) => bytes,
        Err(error) => return fail("facts_write_failed", &error.to_string()),
    };
    let producer = producer_identity();
    let stats = match (&parsed.stats_cache, &parsed.stats_manifest) {
        (Some(cache_path), Some(manifest_path)) => Some(StatsInput::new(cache_path, manifest_path)),
        (None, None) => None,
        _ => unreachable!("parse_args requires --stats and --stats-manifest together"),
    };
    let write_result = pg_facts::write_facts_with_options(
        &source,
        &context,
        &parsed.output,
        producer,
        FactsOptions {
            light: parsed.light,
            stats,
        },
    );
    let result = match write_result {
        Ok(result) => result,
        Err(error) => return fail(error.code(), &error.to_string()),
    };
    if parsed.json {
        let document = serde_json::to_value(&result).map(|value| {
            crate::formats::stamp(
                value,
                crate::formats::FACTS_RESULT,
                &[("schemaVersion", "factsSchemaVersion")],
            )
        });
        match document.and_then(|value| serde_json::to_string_pretty(&value)) {
            Ok(json) => println!("{json}"),
            Err(error) => return fail("facts_write_failed", &error.to_string()),
        }
    } else {
        println!(
            "wrote {} ({} bytes, {}, schema {}, compile {})",
            parsed.output.display(),
            result.output_bytes,
            result.output_sha256,
            result.schema_version,
            result.compile_status
        );
    }
    if result.compile_status == "refused" {
        eprintln!(
            "pangloss facts: compile_refused: authored and diagnostic facts were published; effective grammar is unavailable"
        );
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

/// The producer `facts` stamps into every facts file; `grammar-health --facts-out` stamps the same one.
pub(crate) fn producer_identity() -> ProducerIdentity<'static> {
    ProducerIdentity {
        compiler_version: env!("CARGO_PKG_VERSION"),
        source_revision: env!("PANGLOSS_BUILD_REVISION"),
        build_identity: crate::build_info::embedded_build_info(),
    }
}

struct FactsArgs {
    snapshot: PathBuf,
    output: PathBuf,
    context: PathBuf,
    stats_cache: Option<PathBuf>,
    stats_manifest: Option<PathBuf>,
    light: bool,
    json: bool,
}

fn parse_args(args: &[String]) -> Result<FactsArgs, String> {
    let cli = crate::cli_args::parse("facts", args)?;
    let path = |name: &str| cli.value(name).map(PathBuf::from);
    let required = |name: &str| {
        path(name).ok_or_else(|| crate::cli_args::usage(format!("{name} is required")))
    };
    let output = required("--out")?;
    let context = required("--context")?;
    let (stats_cache, stats_manifest) = (path("--stats"), path("--stats-manifest"));
    if stats_cache.is_some() != stats_manifest.is_some() {
        return Err(crate::cli_args::usage(
            "--stats and --stats-manifest must be supplied together",
        ));
    }
    Ok(FactsArgs {
        snapshot: PathBuf::from(&cli.positionals()[0]),
        output,
        context,
        stats_cache,
        stats_manifest,
        light: cli.has("--light"),
        json: cli.has("--json"),
    })
}

pub(crate) fn same_path(input: &Path, output: &Path) -> bool {
    normalized_path(input)
        .zip(normalized_path(output))
        .is_some_and(|(a, b)| a == b)
}

fn normalized_path(path: &Path) -> Option<PathBuf> {
    if path.exists() {
        return std::fs::canonicalize(path).ok();
    }
    let parent = path.parent().filter(|path| !path.as_os_str().is_empty())?;
    let name = path.file_name()?;
    Some(std::fs::canonicalize(parent).ok()?.join(name))
}

fn fail(json: bool, code: &str, message: &str) -> ExitCode {
    let text = if code == "missing_object_facts" {
        crate::cli_error::missing_prerequisite(
            format!("{code}: {message}"),
            Some("run batch with --stats and the full --stats-profile to record per-object facts"),
        )
    } else {
        crate::cli_error::typed(code, message)
    };
    crate::cli_error::report("facts", json, &crate::cli_error::CliError::from_text(&text))
}
