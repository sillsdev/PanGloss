//! Exports Grammar Guide sections, open issues, and the bidirectional link list from `.fwdata`/`.fwbackup` via `pg_fwdata::guide` and `pg_fwmd::export`.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use pg_fwdata::guide::{self, GuideAndIssues};
use pg_fwmd::export::{
    self, ExportSource, ExportedDoc, GuideSection, IssueEntry, LinkEntry, LinkOrigin,
    ProjectExport, RichParagraph, RichRun, SilfwRef,
};
use pg_fwmd::{ExportOptions, ExportResult, ExportedText};
use serde_json::{json, Value};

use crate::export_fwmd_cmd::{fail, looks_like_file_path, SCHEMA, SCHEMA_VERSION};

pub(crate) fn convert_to_export_source(parsed: &GuideAndIssues) -> ExportSource {
    ExportSource {
        project_name: parsed.project_name.clone(),
        default_analysis_ws: parsed.default_analysis_ws.clone(),
        default_vernacular_ws: parsed.default_vernacular_ws.clone(),
        known_objects: parsed.known_objects.clone(),
        guide_records: parsed
            .guide_records
            .iter()
            .map(|rec| GuideSection {
                guid: rec.guid.clone(),
                abbreviation: rec.abbreviation.clone(),
                title: rec.title.clone(),
                description: rec.description.clone(),
                parent_guid: rec.parent_guid.clone(),
                position: rec.position,
                discussion: convert_paragraphs(&rec.discussion),
            })
            .collect(),
        open_issues: parsed
            .open_issues
            .iter()
            .map(|issue| IssueEntry {
                guid: issue.guid.clone(),
                number: issue.number,
                raw_number: issue.raw_number.clone(),
                title: issue.title.clone(),
                status: issue.status.clone(),
                parent_guid: issue.parent_guid.clone(),
                raw_parent: issue.raw_parent.clone(),
                position: issue.position,
                data: issue.data.clone(),
                description: convert_paragraphs(&issue.description),
                discussion: convert_paragraphs(&issue.discussion),
                further_questions: convert_paragraphs(&issue.further_questions),
            })
            .collect(),
    }
}

fn convert_paragraphs(paragraphs: &[guide::RichParagraph]) -> Vec<RichParagraph> {
    paragraphs
        .iter()
        .map(|para| RichParagraph {
            style: para.style.clone(),
            default_ws: para.default_ws.clone(),
            runs: para
                .runs
                .iter()
                .map(|run| RichRun {
                    text: run.text.clone(),
                    ws: run.ws.clone(),
                    bold: run.bold,
                    italic: run.italic,
                    named_style: run.named_style.clone(),
                    silfw_link: run.silfw_link.as_ref().map(|link| SilfwRef {
                        raw_url: link.raw_url.clone(),
                        target_guid: link.target_guid.clone(),
                        tool: link.tool.clone(),
                        database: link.database.clone(),
                    }),
                })
                .collect(),
        })
        .collect()
}

fn merge_guide_child_dangling(parsed: &GuideAndIssues, exported: &mut ProjectExport) {
    let mut added = false;
    for dangling in &parsed.dangling_links {
        if dangling.kind != "guide-child" {
            continue;
        }
        let target_class = parsed.known_objects.get(&dangling.target_guid).cloned();
        exported.links.push(LinkEntry {
            from: dangling.from_guid.clone(),
            to: dangling.target_guid.clone(),
            kind: dangling.kind.clone(),
            origin: LinkOrigin::Derived,
            text: dangling.text.clone(),
            tool: dangling.tool.clone(),
            resolved: false,
            target_class,
            raw_url: dangling.raw_url.clone(),
        });
        added = true;
    }
    if added {
        exported.links.sort();
        exported.links.dedup();
        exported.dangling_links = exported
            .links
            .iter()
            .filter(|link| !link.resolved)
            .cloned()
            .collect();
    }
}

fn validate_docs(docs: &[ExportedDoc]) -> Result<(), String> {
    for doc in docs {
        let errs = export::validate_fwmd_document(&doc.markdown);
        if let Some(first) = errs.first() {
            return Err(format!(
                "exported {} document {} failed validation at line {} ({}): {}",
                doc.kind, doc.guid, first.line, first.code, first.message
            ));
        }
    }
    Ok(())
}

fn links_manifest(exported: &ProjectExport, findings: &[String]) -> Value {
    json!({
        "schema": SCHEMA,
        "schemaVersion": SCHEMA_VERSION,
        "kind": "links",
        "links": exported.links,
        "danglingLinks": exported.dangling_links,
        "findings": findings,
    })
}

fn write_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    std::fs::write(path, bytes).map_err(|e| format!("{}: {e}", path.display()))
}

fn write_doc_set(
    kind_label: &str,
    docs: &[ExportedDoc],
    out: &Path,
) -> Result<Vec<Option<PathBuf>>, (&'static str, String)> {
    let is_file = looks_like_file_path(out);
    if is_file && docs.len() > 1 {
        return Err((
            crate::cli_error::BAD_REQUEST,
            format!(
                "cannot write {} {kind_label} documents to a single file {}; pass a directory for --out",
                docs.len(),
                out.display()
            ),
        ));
    }
    if is_file && docs.is_empty() {
        return Err((
            crate::cli_error::BAD_REQUEST,
            format!(
                "no {kind_label} documents matched the request; cannot write {}",
                out.display()
            ),
        ));
    }
    let mut written = vec![None; docs.len()];
    if is_file {
        write_file(out, docs[0].markdown.as_bytes()).map_err(|msg| ("output_unwritable", msg))?;
        written[0] = Some(out.to_path_buf());
        return Ok(written);
    }
    std::fs::create_dir_all(out)
        .map_err(|e| ("output_unwritable", format!("{}: {e}", out.display())))?;
    for (idx, doc) in docs.iter().enumerate() {
        if !pg_fwmd::is_safe_guid(&doc.guid) {
            return Err((
                crate::cli_error::BAD_REQUEST,
                format!(
                    "refusing to write unsafe {kind_label} guid {:?} as a filename",
                    doc.guid
                ),
            ));
        }
        let target = out.join(format!("{}.fw.md", doc.guid));
        write_file(&target, doc.markdown.as_bytes()).map_err(|msg| ("output_unwritable", msg))?;
        written[idx] = Some(target);
    }
    Ok(written)
}

fn write_text_set(
    texts: &[ExportedText],
    out: &Path,
) -> Result<Vec<Option<PathBuf>>, (&'static str, String)> {
    let mut written = vec![None; texts.len()];
    std::fs::create_dir_all(out)
        .map_err(|e| ("output_unwritable", format!("{}: {e}", out.display())))?;
    for (idx, text) in texts.iter().enumerate() {
        if !pg_fwmd::is_safe_guid(&text.guid) {
            return Err((
                crate::cli_error::BAD_REQUEST,
                format!(
                    "refusing to write unsafe text guid {:?} as a filename",
                    text.guid
                ),
            ));
        }
        let target = out.join(format!("{}.fw.md", text.guid));
        write_file(&target, text.markdown.as_bytes()).map_err(|msg| ("output_unwritable", msg))?;
        written[idx] = Some(target);
    }
    Ok(written)
}

fn texts_json(texts: &[ExportedText], paths: &[Option<PathBuf>]) -> Vec<Value> {
    texts
        .iter()
        .zip(paths.iter())
        .map(|(text, path)| {
            let mut value = serde_json::to_value(text).expect("exported text serializes");
            if let (Some(obj), Some(p)) = (value.as_object_mut(), path) {
                obj.insert("path".to_string(), Value::String(p.display().to_string()));
            }
            value
        })
        .collect()
}

fn docs_json(docs: &[ExportedDoc], paths: &[Option<PathBuf>]) -> Vec<Value> {
    docs.iter()
        .zip(paths.iter())
        .map(|(doc, path)| {
            let mut value = serde_json::to_value(doc).expect("exported doc serializes");
            if let (Some(obj), Some(p)) = (value.as_object_mut(), path) {
                obj.insert("path".to_string(), Value::String(p.display().to_string()));
            }
            value
        })
        .collect()
}

fn warn_diagnostics(
    exported: &ProjectExport,
    findings: &[String],
    missing_targets: &[pg_fwmd::StaleTarget],
) {
    for link in &exported.dangling_links {
        let label = link
            .text
            .as_deref()
            .map_or(String::new(), |t| format!(" ({t})"));
        crate::grammar_health::echo_note(&format!(
            "pangloss export-fwmd: warning: dangling {} link from {} to {}{label}",
            link.kind, link.from, link.to
        ));
    }
    for target in missing_targets {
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
    for finding in findings {
        crate::grammar_health::echo_note(&format!("pangloss export-fwmd: warning: {finding}"));
    }
}

fn print_markdown_docs(docs: &[ExportedDoc]) {
    for (idx, doc) in docs.iter().enumerate() {
        if idx > 0 {
            println!();
        }
        print!("{}", doc.markdown);
    }
}

pub(crate) fn run(project: &Path, kind: &str, out: Option<&Path>, json: bool) -> ExitCode {
    let parsed = match guide::read_guide_and_issues_from_path(project) {
        Ok(parsed) => parsed,
        Err(e) => return fail(json, crate::cli_error::BAD_REQUEST, &e.to_string()),
    };
    let source = convert_to_export_source(&parsed);
    let mut exported = export::export_project(&source);
    merge_guide_child_dangling(&parsed, &mut exported);
    let text_export = if matches!(kind, "links" | "project") {
        match pg_fwmd::export_texts_and_links_from_path(project, &ExportOptions::default(), None) {
            Ok((res, text_links)) => {
                pg_fwmd::merge_text_links(&mut exported, &text_links, &parsed.known_objects);
                Some(res)
            }
            Err(e) => return fail(json, crate::cli_error::BAD_REQUEST, &e.to_string()),
        }
    } else {
        None
    };
    let validation = match kind {
        "guide" => validate_docs(&exported.guide),
        "issues" => validate_docs(&exported.issues),
        "links" => Ok(()),
        "project" => validate_docs(&exported.guide).and_then(|()| validate_docs(&exported.issues)),
        _ => Ok(()),
    };
    if let Err(msg) = validation {
        return fail(json, crate::cli_error::INTERNAL, &msg);
    }
    let findings = &parsed.findings;

    match kind {
        "guide" => run_single_set("guide", &exported.guide, &exported, findings, out, json),
        "issues" => run_single_set("issues", &exported.issues, &exported, findings, out, json),
        "links" => run_links(&exported, findings, out, json),
        "project" => run_project(
            &exported,
            text_export
                .as_ref()
                .expect("text export computed for project"),
            findings,
            out,
            json,
        ),
        _ => fail(
            json,
            crate::cli_error::BAD_REQUEST,
            &format!("unsupported --kind {kind:?}"),
        ),
    }
}

fn run_single_set(
    kind: &str,
    docs: &[ExportedDoc],
    exported: &ProjectExport,
    findings: &[String],
    out: Option<&Path>,
    json: bool,
) -> ExitCode {
    let paths = if let Some(out) = out {
        match write_doc_set(kind, docs, out) {
            Ok(paths) => paths,
            Err((code, msg)) => return fail(json, code, &msg),
        }
    } else {
        vec![None; docs.len()]
    };

    if json {
        let mut obj = serde_json::Map::new();
        obj.insert("schema".to_string(), Value::String(SCHEMA.to_string()));
        obj.insert("schemaVersion".to_string(), json!(SCHEMA_VERSION));
        obj.insert("kind".to_string(), Value::String(kind.to_string()));
        obj.insert(kind.to_string(), Value::Array(docs_json(docs, &paths)));
        obj.insert("links".to_string(), json!(exported.links));
        obj.insert("danglingLinks".to_string(), json!(exported.dangling_links));
        obj.insert("findings".to_string(), json!(findings));
        println!(
            "{}",
            serde_json::to_string_pretty(&Value::Object(obj)).expect("JSON serializes")
        );
    } else {
        warn_diagnostics(exported, findings, &[]);
        if out.is_none() {
            print_markdown_docs(docs);
        } else {
            for (doc, path) in docs.iter().zip(paths.iter()) {
                if let Some(p) = path {
                    println!("wrote {} ({} bytes)", p.display(), doc.markdown.len());
                }
            }
        }
    }
    ExitCode::SUCCESS
}

fn run_links(
    exported: &ProjectExport,
    findings: &[String],
    out: Option<&Path>,
    json: bool,
) -> ExitCode {
    let mut doc = links_manifest(exported, findings);
    let mut payload = serde_json::to_string_pretty(&doc).expect("JSON serializes");
    payload.push('\n');

    let written_path = if let Some(out) = out {
        let target = if looks_like_file_path(out) {
            out.to_path_buf()
        } else {
            if let Err(e) = std::fs::create_dir_all(out) {
                return fail(
                    json,
                    "output_unwritable",
                    &format!("{}: {e}", out.display()),
                );
            }
            out.join("links.json")
        };
        if let Err(msg) = write_file(&target, payload.as_bytes()) {
            return fail(json, "output_unwritable", &msg);
        }
        Some(target)
    } else {
        None
    };

    if json {
        if let (Some(obj), Some(p)) = (doc.as_object_mut(), &written_path) {
            obj.insert("path".to_string(), Value::String(p.display().to_string()));
        }
        println!(
            "{}",
            serde_json::to_string_pretty(&doc).expect("JSON serializes")
        );
    } else {
        warn_diagnostics(exported, findings, &[]);
        if let Some(p) = written_path {
            println!("wrote {} ({} bytes)", p.display(), payload.len());
        } else {
            print!("{payload}");
        }
    }
    ExitCode::SUCCESS
}

fn run_project(
    exported: &ProjectExport,
    text_export: &ExportResult,
    findings: &[String],
    out: Option<&Path>,
    json: bool,
) -> ExitCode {
    let (guide_paths, issue_paths, text_paths, links_path) = if let Some(out) = out {
        if looks_like_file_path(out) {
            return fail(
                json,
                crate::cli_error::BAD_REQUEST,
                &format!(
                    "--kind project requires a directory for --out, got file path {}",
                    out.display()
                ),
            );
        }
        let guide_dir = out.join("guide");
        let issues_dir = out.join("issues");
        let texts_dir = out.join("texts");
        let guide_paths = match write_doc_set("guide", &exported.guide, &guide_dir) {
            Ok(paths) => paths,
            Err((code, msg)) => return fail(json, code, &msg),
        };
        let issue_paths = match write_doc_set("issues", &exported.issues, &issues_dir) {
            Ok(paths) => paths,
            Err((code, msg)) => return fail(json, code, &msg),
        };
        let text_paths = match write_text_set(&text_export.texts, &texts_dir) {
            Ok(paths) => paths,
            Err((code, msg)) => return fail(json, code, &msg),
        };
        let mut manifest = serde_json::to_string_pretty(&links_manifest(exported, findings))
            .expect("JSON serializes");
        manifest.push('\n');
        let target = out.join("links.json");
        if let Err(msg) = write_file(&target, manifest.as_bytes()) {
            return fail(json, "output_unwritable", &msg);
        }
        (
            guide_paths,
            issue_paths,
            text_paths,
            Some((target, manifest.len())),
        )
    } else {
        (
            vec![None; exported.guide.len()],
            vec![None; exported.issues.len()],
            vec![None; text_export.texts.len()],
            None,
        )
    };

    if json {
        let mut obj = serde_json::Map::new();
        obj.insert("schema".to_string(), Value::String(SCHEMA.to_string()));
        obj.insert("schemaVersion".to_string(), json!(SCHEMA_VERSION));
        obj.insert("kind".to_string(), Value::String("project".to_string()));
        obj.insert(
            "guide".to_string(),
            Value::Array(docs_json(&exported.guide, &guide_paths)),
        );
        obj.insert(
            "issues".to_string(),
            Value::Array(docs_json(&exported.issues, &issue_paths)),
        );
        obj.insert(
            "texts".to_string(),
            Value::Array(texts_json(&text_export.texts, &text_paths)),
        );
        obj.insert(
            "missingTargets".to_string(),
            json!(text_export.missing_targets),
        );
        obj.insert("links".to_string(), json!(exported.links));
        obj.insert("danglingLinks".to_string(), json!(exported.dangling_links));
        obj.insert("findings".to_string(), json!(findings));
        if let Some((ref p, _)) = links_path {
            obj.insert(
                "linksPath".to_string(),
                Value::String(p.display().to_string()),
            );
        }
        println!(
            "{}",
            serde_json::to_string_pretty(&Value::Object(obj)).expect("JSON serializes")
        );
    } else {
        warn_diagnostics(exported, findings, &text_export.missing_targets);
        if out.is_none() {
            let mut all_docs = Vec::with_capacity(exported.guide.len() + exported.issues.len());
            all_docs.extend(exported.guide.iter().cloned());
            all_docs.extend(exported.issues.iter().cloned());
            print_markdown_docs(&all_docs);
            for (idx, text) in text_export.texts.iter().enumerate() {
                if !all_docs.is_empty() || idx > 0 {
                    println!();
                }
                print!("{}", text.markdown);
            }
        } else {
            for (doc, path) in exported.guide.iter().zip(guide_paths.iter()) {
                if let Some(p) = path {
                    println!("wrote {} ({} bytes)", p.display(), doc.markdown.len());
                }
            }
            for (doc, path) in exported.issues.iter().zip(issue_paths.iter()) {
                if let Some(p) = path {
                    println!("wrote {} ({} bytes)", p.display(), doc.markdown.len());
                }
            }
            for (text, path) in text_export.texts.iter().zip(text_paths.iter()) {
                if let Some(p) = path {
                    println!("wrote {} ({} bytes)", p.display(), text.markdown.len());
                }
            }
            if let Some((p, len)) = links_path {
                println!("wrote {} ({len} bytes)", p.display());
            }
        }
    }
    ExitCode::SUCCESS
}
