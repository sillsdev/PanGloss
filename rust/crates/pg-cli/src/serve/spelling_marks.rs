//! Spelling marks as a source document for the CLI: `export-spelling-marks`, `serve --spelling-marks`, and the document `serve` derives in process from a FieldWorks project. One document type and one loader (`pg_service::MarksDocument`) serve all three; format in `docs/formats/spelling-marks.md`.

use std::io::Write as _;
use std::path::{Path, PathBuf};

use pg_fwdata::SpellingStatus;
use pg_service::{MarksDocument, MarksProvenance, SpellingMark};

/// `(language, path)` of one `--spelling-marks` flag.
pub(crate) fn parse_marks_arg(value: &str) -> Result<(String, String), String> {
    value
        .split_once('=')
        .filter(|(l, p)| !l.is_empty() && !p.is_empty())
        .map(|(l, p)| (l.to_string(), p.to_string()))
        .ok_or_else(|| {
            crate::cli_args::usage(format!(
                "--spelling-marks expects <language>=<path>, got {value}"
            ))
        })
}

/// Reads one marks document for `language`; a file that is unreadable, not a v1 document, or for another language is refused naming the path.
pub(crate) fn read_marks_file(language: &str, path: &str) -> Result<MarksDocument, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("--spelling-marks {language}={path}: read: {e}"))?;
    let document = MarksDocument::from_json(&text)
        .map_err(|refused| format!("--spelling-marks {language}={path}: {}", refused.message))?;
    if !document.language.eq_ignore_ascii_case(language) {
        return Err(format!(
            "--spelling-marks {language}={path}: the document is for language {:?}, not {language:?}",
            document.language
        ));
    }
    Ok(document)
}

fn mark_of(status: SpellingStatus) -> SpellingMark {
    match status {
        SpellingStatus::Correct => SpellingMark::Approved,
        SpellingStatus::Incorrect => SpellingMark::Rejected,
    }
}

/// The document a FieldWorks project's marks make, in the project's default vernacular language (or `language`). `None` when the project has no marks or names no vernacular language to bind them to.
pub(crate) fn document_of_project(
    spellings: &pg_fwdata::WordformSpellings,
    default_language: Option<&str>,
) -> Option<MarksDocument> {
    let language = default_language?;
    if spellings.is_empty() {
        return None;
    }
    Some(MarksDocument::from_marks(
        language,
        Some(MarksProvenance {
            kind: "fieldworks".to_string(),
            project_guid: spellings.project_guid.clone(),
        }),
        spellings
            .iter()
            .map(|s| (s.form.as_str(), mark_of(s.status))),
    ))
}

struct Args {
    project: PathBuf,
    out: PathBuf,
    language: Option<String>,
}

fn parse_args(args: &[String]) -> Result<Args, String> {
    let parsed = crate::cli_args::parse("export-spelling-marks", args)?;
    let out = parsed
        .value("--out")
        .ok_or_else(|| crate::cli_args::usage("--out <file> is required"))?;
    Ok(Args {
        project: PathBuf::from(&parsed.positionals()[0]),
        out: PathBuf::from(out),
        language: parsed.value("--language").map(str::to_string),
    })
}

/// `pangloss export-spelling-marks <project.fwdata|.fwbackup> --out <file> [--language <tag>]`: the project's correct and incorrect wordforms as a `pangloss-spelling-marks/v1` document. The bytes depend only on the marks, so the same project gives the same file.
pub(crate) fn export(args: &[String]) -> Result<(), String> {
    let parsed = parse_args(args)?;
    let kind = pg_load::SourceKind::sniff(&parsed.project);
    if !kind.is_fieldworks() {
        return Err(crate::cli_error::typed(
            "bad_request",
            format!(
                "{}: spelling marks come from a FieldWorks project (.fwdata or .fwbackup)",
                parsed.project.display()
            ),
        ));
    }
    let (snapshot, report) = pg_fwdata::import_file_lean(&parsed.project).map_err(|error| {
        crate::cli_error::typed(
            "snapshot_unreadable",
            format!("import {}: {error}", parsed.project.display()),
        )
    })?;
    crate::grammar_health::echo_load_warnings(&report.warnings);
    let default_language = snapshot.project.vernacular_writing_systems.first();
    let language = parsed
        .language
        .as_deref()
        .or(default_language.map(String::as_str));
    let Some(language) = language else {
        return Err(crate::cli_error::typed(
            "bad_request",
            "the project lists no vernacular writing system; pass --language <tag>",
        ));
    };
    let document = document_of_project(&report.wordform_spellings, Some(language))
        .unwrap_or_else(|| MarksDocument::from_marks(language, None, []));
    write_new(&parsed.out, &document.to_file_text())?;
    eprintln!(
        "wrote {} ({} correct, {} incorrect, language {language})",
        parsed.out.display(),
        document.correct.len(),
        document.incorrect.len()
    );
    Ok(())
}

/// Writes `text` to a path that does not exist yet.
fn write_new(path: &Path, text: &str) -> Result<(), String> {
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .and_then(|mut f| f.write_all(text.as_bytes()))
        .map_err(|e| {
            crate::cli_error::typed("output_unwritable", format!("{}: {e}", path.display()))
        })
}
