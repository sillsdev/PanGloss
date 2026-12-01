//! `--diagnostics-out <path>`: a grammar's load diagnostics as one `pangloss.diagnostics` document, the same records `grammar-health` and serve's `ready` carry.

use std::path::Path;
use std::sync::Mutex;

use pg_grammar::grammar_health::GrammarHealthDiagnostic;
use pg_snapshot::DiagnosticLevel;
use serde_json::{json, Value};

use crate::surface::FlagSpec;

/// The flag row every grammar-loading command lists.
pub(crate) const FLAG: FlagSpec = FlagSpec {
    name: "--diagnostics-out",
    takes_value: true,
    summary: "write the grammar's load diagnostics (import and compile warnings, every one) to this path as a `pangloss.diagnostics` document; written only when the command succeeds",
};

struct Session {
    command: String,
    path: String,
    items: Vec<GrammarHealthDiagnostic>,
}

static SESSION: Mutex<Option<Session>> = Mutex::new(None);

fn session() -> std::sync::MutexGuard<'static, Option<Session>> {
    SESSION
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Opens the session for `command`, with a usage error when the path's directory is missing.
pub(crate) fn begin(command: &str, path: &str) -> Result<(), String> {
    let parent = Path::new(path)
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty());
    if let Some(parent) = parent.filter(|parent| !parent.is_dir()) {
        return Err(crate::cli_args::usage(format!(
            "--diagnostics-out: the directory {} does not exist",
            parent.display()
        )));
    }
    *session() = Some(Session {
        command: command.to_string(),
        path: path.to_string(),
        items: Vec::new(),
    });
    Ok(())
}

/// Adds one grammar load's warnings to the open session; nothing when no session is open.
pub(crate) fn record_load(warnings: &[pg_snapshot::Warning]) {
    if let Some(open) = session().as_mut() {
        open.items
            .extend(crate::grammar_health::load_diagnostics(warnings));
    }
}

/// The document for `command`: every diagnostic, unbounded, with the counts a reader would otherwise recompute.
fn document(command: &str, items: &[GrammarHealthDiagnostic]) -> Value {
    let by_level = |level: DiagnosticLevel| items.iter().filter(|d| d.level == level).count();
    crate::formats::stamp(
        json!({
            "command": command,
            "count": items.len(),
            "byLevel": {
                "error": by_level(DiagnosticLevel::Error),
                "warning": by_level(DiagnosticLevel::Warning),
                "info": by_level(DiagnosticLevel::Info),
            },
            "items": items,
        }),
        crate::formats::DIAGNOSTICS,
        &[],
    )
}

/// Writes the document when a session is open, then closes it.
pub(crate) fn finish() -> Result<(), String> {
    let Some(done) = session().take() else {
        return Ok(());
    };
    let text = serde_json::to_string_pretty(&document(&done.command, &done.items))
        .map_err(|e| format!("serialize diagnostics: {e}"))?;
    crate::grammar_health::write_file_atomically(Path::new(&done.path), text.as_bytes())
        .map_err(|e| format!("write {}: {e}", done.path))
}

/// Closes the session without writing, for a command that failed: its failure is reported elsewhere, and a document claiming a clean grammar would mislead.
pub(crate) fn abandon() {
    session().take();
}
