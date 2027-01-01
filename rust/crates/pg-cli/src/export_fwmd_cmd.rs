//! `pangloss export-fwmd <project.fwdata|.fwbackup> [--kind texts|guide|issues|links|project] [--text <guid>]... [--parse-missing] [--out <dir|file>] [--json]`.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use pg_fwmd::{
    export_texts_from_builder, export_texts_from_path, ExportOptions, GraphBuilder, WordParser,
};
use pg_parse::{EngineConfig, ParseOptions};
use pg_service::ops::export_fwmd::MorpherWordParser;

struct FwmdObserver(GraphBuilder);

impl pg_fwdata::FwdataRtObserver for FwmdObserver {
    fn begin_rt(&mut self, class: &str, guid: Option<&str>, owner_guid: Option<&str>) -> bool {
        self.0.begin_rt(class, guid, owner_guid)
    }

    fn start_elem(&mut self, tag: &str, attrs: &[(&str, &str)]) {
        self.0.start_elem(tag, attrs);
    }

    fn empty_elem(&mut self, tag: &str, attrs: &[(&str, &str)]) {
        self.0.empty_elem(tag, attrs);
    }

    fn text(&mut self, text: &str) {
        self.0.text(text);
    }

    fn end_elem(&mut self) {
        self.0.end_elem();
    }

    fn end_rt(&mut self) {
        self.0.end_rt();
    }
}

pub(crate) const SCHEMA: &str = "pangloss.export-fwmd";
pub(crate) const SCHEMA_VERSION: u32 = 1;

struct Args {
    project: PathBuf,
    kind: String,
    text_guids: Vec<String>,
    parse_missing: bool,
    out: Option<PathBuf>,
    json: bool,
}

fn parse_args(args: &[String]) -> Result<Args, String> {
    let parsed = crate::cli_args::parse("export-fwmd", args)?;
    let kind = parsed.value("--kind").unwrap_or("texts").to_string();
    if !matches!(
        kind.as_str(),
        "texts" | "guide" | "issues" | "links" | "project"
    ) {
        return Err(crate::cli_args::usage(format!(
            "unsupported --kind {kind:?}; supported kinds: texts, guide, issues, links, project"
        )));
    }
    let text_guids: Vec<String> = parsed
        .flags()
        .iter()
        .filter(|g| g.name == "--text")
        .map(|g| g.arg().to_string())
        .collect();
    if kind != "texts" && !text_guids.is_empty() {
        return Err(crate::cli_args::usage(format!(
            "--text applies only to --kind texts, not --kind {kind}"
        )));
    }
    let parse_missing = parsed.has("--parse-missing");
    if kind != "texts" && parse_missing {
        return Err(crate::cli_args::usage(format!(
            "--parse-missing applies only to --kind texts, not --kind {kind}"
        )));
    }
    for guid in &text_guids {
        if !pg_fwmd::is_safe_guid(guid.trim()) {
            return Err(crate::cli_args::usage(format!(
                "invalid --text guid {guid:?}: expected ASCII letters, digits, and internal hyphens only"
            )));
        }
    }
    Ok(Args {
        project: PathBuf::from(&parsed.positionals()[0]),
        kind,
        text_guids,
        parse_missing,
        out: parsed.value("--out").map(PathBuf::from),
        json: parsed.has("--json"),
    })
}

pub(crate) fn fail(json: bool, code: &str, message: &str) -> ExitCode {
    let error = crate::cli_error::CliError::from_text(&crate::cli_error::typed(code, message));
    crate::cli_error::report("export-fwmd", json, &error)
}

pub(crate) fn looks_like_file_path(out: &Path) -> bool {
    if out.is_dir() {
        return false;
    }
    if out.is_file() {
        return true;
    }
    let raw = out.to_string_lossy();
    if raw.ends_with('/') || raw.ends_with('\\') {
        return false;
    }
    out.extension().is_some()
}

pub(crate) fn run_export_fwmd(args: &[String]) -> ExitCode {
    let parsed = match parse_args(args) {
        Ok(parsed) => parsed,
        Err(message) => return crate::cli_error::finish("export-fwmd", args, Err(message)),
    };
    if !pg_load::SourceKind::sniff(&parsed.project).is_fieldworks() {
        return fail(
            parsed.json,
            crate::cli_error::BAD_REQUEST,
            &format!(
                "{}: export-fwmd requires a FieldWorks .fwdata or .fwbackup project",
                parsed.project.display()
            ),
        );
    }

    if parsed.kind != "texts" {
        return crate::export_fwmd_project::run(
            &parsed.project,
            &parsed.kind,
            parsed.out.as_deref(),
            parsed.json,
        );
    }

    let options = ExportOptions {
        text_guids: parsed.text_guids,
        parse_missing: parsed.parse_missing,
        project_name: None,
    };

    let exported = if parsed.parse_missing {
        let project_str = parsed.project.to_string_lossy();
        let mut observer = FwmdObserver(GraphBuilder::new());
        let (snapshot, report) = match pg_fwdata::import_file_with_options_observing(
            &parsed.project,
            pg_fwdata::ImportOptions {
                lean: true,
                include_stored_analyses: false,
                include_wfi_glosses: false,
            },
            &mut observer,
        ) {
            Ok(loaded) => loaded,
            Err(e) => {
                return fail(
                    parsed.json,
                    crate::cli_error::GRAMMAR_LOAD_FAILED,
                    &format!("import {}: {e}", parsed.project.display()),
                );
            }
        };
        let project_name = snapshot.project.name.clone();
        let grammar = match crate::compile_observed_fwdata(&project_str, snapshot, report.warnings)
        {
            Ok(grammar) => grammar,
            Err(e) => {
                let error = crate::cli_error::CliError::from_text(&e);
                return crate::cli_error::report("export-fwmd", parsed.json, &error);
            }
        };
        let opts = ParseOptions::default().with_guess_root(grammar.guess_roots);
        let morpher = EngineConfig::cli().build(Arc::clone(&grammar));
        let parser = MorpherWordParser {
            morpher: &morpher,
            opts: &opts,
            grammar: &grammar,
            run_bounds: None,
            deadline: None,
            stop_reason: std::cell::Cell::new(None),
        };
        export_texts_from_builder(
            observer.0,
            &options,
            Some(project_name),
            Some(&parser as &dyn WordParser),
        )
    } else {
        export_texts_from_path(&parsed.project, &options, None)
    };

    let result = match exported {
        Ok(result) => result,
        Err(e) => return fail(parsed.json, crate::cli_error::BAD_REQUEST, &e.to_string()),
    };

    let mut written_paths: Vec<Option<PathBuf>> = vec![None; result.texts.len()];
    if let Some(out) = &parsed.out {
        let is_file = looks_like_file_path(out);
        if is_file && result.texts.len() > 1 {
            return fail(
                parsed.json,
                crate::cli_error::BAD_REQUEST,
                &format!(
                    "cannot write {} texts to a single file {}; pass a directory for --out or narrow with --text <guid>",
                    result.texts.len(),
                    out.display()
                ),
            );
        }
        if is_file && result.texts.is_empty() {
            return fail(
                parsed.json,
                crate::cli_error::BAD_REQUEST,
                &format!(
                    "no texts matched the request; cannot write {}",
                    out.display()
                ),
            );
        }
        if is_file && result.texts.len() == 1 {
            if let Some(parent) = out.parent().filter(|p| !p.as_os_str().is_empty()) {
                if let Err(e) = std::fs::create_dir_all(parent) {
                    return fail(
                        parsed.json,
                        "output_unwritable",
                        &format!("{}: {e}", out.display()),
                    );
                }
            }
            if let Err(e) = std::fs::write(out, result.texts[0].markdown.as_bytes()) {
                return fail(
                    parsed.json,
                    "output_unwritable",
                    &format!("{}: {e}", out.display()),
                );
            }
            written_paths[0] = Some(out.clone());
        } else {
            if let Err(e) = std::fs::create_dir_all(out) {
                return fail(
                    parsed.json,
                    "output_unwritable",
                    &format!("{}: {e}", out.display()),
                );
            }
            for (idx, text) in result.texts.iter().enumerate() {
                if !pg_fwmd::is_safe_guid(&text.guid) {
                    return fail(
                        parsed.json,
                        crate::cli_error::BAD_REQUEST,
                        &format!(
                            "refusing to write unsafe text guid {:?} as a filename",
                            text.guid
                        ),
                    );
                }
                let target = out.join(format!("{}.fw.md", text.guid));
                if let Err(e) = std::fs::write(&target, text.markdown.as_bytes()) {
                    return fail(
                        parsed.json,
                        "output_unwritable",
                        &format!("{}: {e}", target.display()),
                    );
                }
                written_paths[idx] = Some(target);
            }
        }
    }

    if parsed.json {
        let texts_json: Vec<serde_json::Value> = result
            .texts
            .iter()
            .zip(written_paths.iter())
            .map(|(text, path)| {
                let mut value = serde_json::to_value(text).expect("exported text serializes");
                if let (Some(obj), Some(p)) = (value.as_object_mut(), path) {
                    obj.insert(
                        "path".to_string(),
                        serde_json::Value::String(p.display().to_string()),
                    );
                }
                value
            })
            .collect();
        let doc = serde_json::json!({
            "schema": SCHEMA,
            "schemaVersion": SCHEMA_VERSION,
            "kind": parsed.kind,
            "texts": texts_json,
            "missingTargets": result.missing_targets,
        });
        println!(
            "{}",
            serde_json::to_string_pretty(&doc).expect("JSON serializes")
        );
    } else {
        for target in &result.missing_targets {
            let in_text = target
                .text_guid
                .as_deref()
                .map_or(String::new(), |g| format!(" in text {g}"));
            let ctx = target
                .context
                .as_deref()
                .map_or(String::new(), |c| format!(": {c}"));
            crate::grammar_health::echo_note(&format!(
                "pangloss export-fwmd: warning: missing {} {} ({}){in_text}{ctx}",
                target.kind, target.guid, target.reason
            ));
        }
        if parsed.out.is_none() {
            for (idx, text) in result.texts.iter().enumerate() {
                if idx > 0 {
                    println!();
                }
                print!("{}", text.markdown);
            }
        } else {
            for (text, path) in result.texts.iter().zip(written_paths.iter()) {
                if let Some(p) = path {
                    println!("wrote {} ({} bytes)", p.display(), text.markdown.len());
                }
            }
        }
    }
    ExitCode::SUCCESS
}
