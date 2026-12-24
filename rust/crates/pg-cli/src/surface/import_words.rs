//! `pangloss import-fieldworks-words`: a FieldWorks added-word `.dic` as a `pangloss-word-lists/v2` document of accepted words. The `.dic` rules and the folder lookup live in `pg_service::fieldworks_dic`; the document in `pg_service::WordListsDocument`. Format: `docs/formats/word-lists.md`.

use std::io::Write;
use std::path::{Path, PathBuf};

use pg_service::fieldworks_dic::{
    default_dictionary_dir, dictionary_file_for, parse_dic, tag_chain,
};
use pg_service::WordListsDocument;

/// The `schema` of the `--json` result.
const RESULT_SCHEMA: &str = "pangloss.import-fieldworks-words";

/// `pangloss import-fieldworks-words --language <tag> (--dic <file> | --dir <folder>) --out <file> [--force] [--json]`: the dictionary's words as the `accepted` list of a new document. With neither `--dic` nor `--dir`, Windows reads `%APPDATA%\hunspell`; elsewhere one of them is required.
pub(crate) fn run_import_words(args: &[String]) -> Result<(), String> {
    let parsed = crate::cli_args::parse("import-fieldworks-words", args)?;
    let required = |flag: &str| {
        parsed
            .value(flag)
            .ok_or_else(|| crate::cli_args::usage(format!("{flag} <value> is required")))
    };
    let language = required("--language")?;
    let out = PathBuf::from(required("--out")?);
    let force = parsed.has("--force");
    let dic = match (parsed.value("--dic"), parsed.value("--dir")) {
        (Some(_), Some(_)) => {
            return Err(crate::cli_args::usage(
                "--dic and --dir name the same input two ways; pass one",
            ))
        }
        (Some(file), None) => PathBuf::from(file),
        (None, dir) => find_in_folder(dir.map(PathBuf::from), language)?,
    };
    let text = read_text(&dic)?;
    let words = parse_dic(&text).map_err(|e| {
        crate::cli_error::typed("dictionary_malformed", format!("{}: {e}", dic.display()))
    })?;
    let document = WordListsDocument::from_lists(
        language,
        words.words.iter().map(String::as_str),
        std::iter::empty(),
    )
    .map_err(|e| crate::cli_error::typed("bad_request", e.message))?;
    write_output(&out, &document.to_file_text(), force)?;
    // stdout carries the result under `--json`; stderr is only the echo of what that result says.
    if parsed.has("--json") {
        let skipped: Vec<_> = words
            .skipped
            .iter()
            .map(|s| serde_json::json!({"line": s.line, "entry": s.entry, "reason": s.reason}))
            .collect();
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "schema": RESULT_SCHEMA,
                "schemaVersion": 1,
                "language": language,
                "source": dic.display().to_string(),
                "out": out.display().to_string(),
                "sourceSha256": document.sha256(),
                "accepted": document.accepted.len(),
                "skipped": skipped,
            }))
            .expect("a JSON value serializes")
        );
    }
    eprintln!(
        "wrote {} ({} accepted words from {}, language {language})",
        out.display(),
        document.accepted.len(),
        dic.display()
    );
    for s in &words.skipped {
        eprintln!(
            "{}: line {}: entry {:?} left out: it holds {}",
            dic.display(),
            s.line,
            s.entry,
            s.reason
        );
    }
    Ok(())
}

/// The `.dic` of `language` in `dir` (or FieldWorks's default folder).
fn find_in_folder(dir: Option<PathBuf>, language: &str) -> Result<PathBuf, String> {
    let dir = match dir {
        Some(dir) => dir,
        None => default_dictionary_dir(cfg!(windows), std::env::var("APPDATA").ok().as_deref())
            .ok_or_else(|| {
                crate::cli_args::usage(
                    "no FieldWorks dictionary folder is known here; pass --dir <folder> or --dic <file>",
                )
            })?,
    };
    let unreadable = |e: std::io::Error| {
        crate::cli_error::typed("dictionary_unreadable", format!("{}: {e}", dir.display()))
    };
    let mut names = Vec::new();
    for entry in std::fs::read_dir(&dir).map_err(unreadable)? {
        if let Some(name) = entry.map_err(unreadable)?.file_name().to_str() {
            names.push(name.to_string());
        }
    }
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    dictionary_file_for(language, &refs)
        .map(|file| dir.join(file))
        .ok_or_else(|| {
            let tried = tag_chain(language).join(", ");
            crate::cli_error::typed(
                "dictionary_not_found",
                format!(
                    "{}: no .dic for language {language:?} (the file is named by the writing system, such as fil_Latn_PH.dic; tried {tried})",
                    dir.display()
                ),
            )
        })
}

fn read_text(path: &Path) -> Result<String, String> {
    let bytes = std::fs::read(path).map_err(|e| {
        crate::cli_error::typed("dictionary_unreadable", format!("{}: {e}", path.display()))
    })?;
    String::from_utf8(bytes).map_err(|_| {
        crate::cli_error::typed(
            "dictionary_malformed",
            format!("{}: the file is not UTF-8 text", path.display()),
        )
    })
}

/// Writes `text` to `path`; a write that fails removes the partial file so a rerun is not blocked by half-written output.
fn write_output(path: &Path, text: &str, force: bool) -> Result<(), String> {
    let unwritable = |e: std::io::Error| {
        crate::cli_error::typed("output_unwritable", format!("{}: {e}", path.display()))
    };
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true);
    if force {
        opts.create(true).truncate(true);
    } else {
        opts.create_new(true);
    }
    let mut file = opts.open(path).map_err(unwritable)?;
    file.write_all(text.as_bytes()).map_err(|e| {
        let _ = std::fs::remove_file(path);
        unwritable(e)
    })
}
