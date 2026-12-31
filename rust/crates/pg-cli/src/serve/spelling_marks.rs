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
    let read_options = pg_load::LoadOptions {
        import: pg_load::ImportDetail::Lean,
        include_stored_analyses: false,
        include_wfi_glosses: false,
        ..Default::default()
    };
    let read = pg_load::read_snapshot_with_options(&parsed.project, &read_options)
        .map_err(|error| crate::cli_error::typed("snapshot_unreadable", error.to_string()))?;
    crate::grammar_health::echo_load_warnings(&read.warnings);
    let default_language = read.snapshot.project.vernacular_writing_systems.first();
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
    let document = document_of_project(&read.wordform_spellings, Some(language))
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

#[cfg(test)]
mod tests {
    use pg_parse::EngineConfig;
    use pg_service::{
        rich_trace::TraceMetadata, GrammarSource, LoadReport, MarksDocument, Session, SpellingMark,
    };

    use super::super::hold_spelling_marks;

    fn session(vernacular: &str) -> Session {
        let grammar = std::sync::Arc::new(
            pg_grammar::load(include_str!(
                "../../../pg-parse/tests/data/trace-family.xml"
            ))
            .expect("fixture grammar loads"),
        );
        Session::open(
            grammar,
            GrammarSource {
                semantic_hash: "ab".repeat(32),
                writing_system_digest: None,
            },
            EngineConfig::cli(),
            LoadReport {
                metadata: TraceMetadata {
                    vernacular_writing_systems: vec![vernacular.to_string()],
                    ..TraceMetadata::default()
                },
                ..LoadReport::default()
            },
        )
    }

    fn document(language: &str) -> MarksDocument {
        MarksDocument::from_marks(language, None, [("tadé", SpellingMark::Rejected)])
    }

    #[test]
    fn marks_the_project_derived_for_a_language_no_source_holds_are_dropped_and_serve_starts() {
        let marks = hold_spelling_marks(&session("xx"), vec![document("yy")], &[])
            .expect("derived marks that bind to nothing do not refuse");
        assert!(marks.is_empty());
    }

    #[test]
    fn marks_the_project_derived_for_the_session_language_are_held() {
        let marks =
            hold_spelling_marks(&session("xx"), vec![document("XX")], &[]).expect("they bind");
        assert_eq!(marks.entries().len(), 1);
    }

    #[test]
    fn marks_an_explicit_document_for_a_language_no_source_holds_is_still_a_refusal() {
        let dir = std::env::temp_dir().join(format!("pg-marks-unit-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("yy.pgmarks.json");
        std::fs::write(&path, document("yy").to_file_text()).unwrap();
        let refused = hold_spelling_marks(
            &session("xx"),
            Vec::new(),
            &[("yy".to_string(), path.display().to_string())],
        )
        .expect_err("an explicit document must bind");
        assert_eq!(
            refused.fields.get("language").and_then(|v| v.as_str()),
            Some("yy")
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn marks_an_explicit_document_replaces_the_project_derived_one_for_its_language() {
        let dir = std::env::temp_dir().join(format!("pg-marks-unit2-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("xx.pgmarks.json");
        let explicit = MarksDocument::from_marks(
            "xx",
            None,
            [
                ("tadé", SpellingMark::Rejected),
                ("bala", SpellingMark::Approved),
            ],
        );
        let derived = MarksDocument::from_marks(
            "xx",
            Some(pg_service::MarksProvenance {
                kind: "fieldworks".to_string(),
                project_guid: Some("project-guid".to_string()),
            }),
            [("tadé", SpellingMark::Rejected)],
        );
        assert_ne!(explicit.sha256(), derived.sha256());
        std::fs::write(&path, explicit.to_file_text()).unwrap();
        let marks = hold_spelling_marks(
            &session("xx"),
            vec![derived],
            &[("xx".to_string(), path.display().to_string())],
        )
        .expect("the explicit document replaces the derived one");
        let entries = marks.entries();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].source_sha256, explicit.sha256());
        assert_eq!((entries[0].correct, entries[0].incorrect), (1, 1));
        assert_eq!(
            entries[0].project_guid, None,
            "a file source, not the project"
        );
        std::fs::remove_dir_all(&dir).ok();
    }
}
