#![allow(clippy::print_stderr, clippy::disallowed_methods)]
//! The one failure path every command shares: a stderr line, the exit status from the table, and under `--json` one `pangloss.error` document on stdout.

use std::process::ExitCode;

use serde_json::{json, Value};

use crate::surface::{find_command, FlagSpec};

/// `pangloss.error` schema version.
pub(crate) const SCHEMA_VERSION: u32 = 1;

pub(crate) const USAGE: &str = "usage";
pub(crate) const MISSING_PREREQUISITE: &str = "missing_prerequisite";
pub(crate) const GRAMMAR_LOAD_FAILED: &str = "grammar_load_failed";
pub(crate) const BAD_REQUEST: &str = "bad_request";
pub(crate) const INTERNAL: &str = "internal";

/// The codes every command may return beyond the typed codes it declares itself; `serve` shares the last two.
pub(crate) const SHARED_CODES: &[&str] = &[
    USAGE,
    MISSING_PREREQUISITE,
    GRAMMAR_LOAD_FAILED,
    BAD_REQUEST,
    INTERNAL,
];

/// A handler's `Err(String)` that names its code: `PANGLOSS_ERROR <code> <message>`, with an optional `\u{1f}<hint>` tail.
const TAG: &str = "PANGLOSS_ERROR ";
/// Like [`TAG`], for commands whose stderr line has always led with the code: `pangloss <command>: <code>: <message>`.
const TYPED_TAG: &str = "PANGLOSS_TYPED_ERROR ";
const HINT_SEPARATOR: char = '\u{1f}';

fn encode(tag: &str, code: &str, message: impl std::fmt::Display, hint: Option<&str>) -> String {
    let mut text = format!("{tag}{code} {message}");
    if let Some(hint) = hint {
        text.push(HINT_SEPARATOR);
        text.push_str(hint);
    }
    text
}

/// Whether `text` is already a tagged error from this module.
pub(crate) fn is_encoded(text: &str) -> bool {
    text.starts_with(TAG) || text.starts_with(TYPED_TAG)
}

/// A usage error: the command line is wrong, nothing ran. Exit 2.
pub(crate) fn usage(message: impl std::fmt::Display) -> String {
    encode(TAG, USAGE, message, None)
}

/// A prerequisite the command needs is absent; `hint` says how to produce it. Exit 3.
pub(crate) fn missing_prerequisite(message: impl std::fmt::Display, hint: Option<&str>) -> String {
    encode(TAG, MISSING_PREREQUISITE, message, hint)
}

/// The grammar could not be read or loaded. Exit 1.
pub(crate) fn grammar_load_failed(message: impl std::fmt::Display) -> String {
    encode(TAG, GRAMMAR_LOAD_FAILED, message, None)
}

/// The input the command was asked about is wrong (an unknown id, an unusable query). Exit 1, like serve's `bad_request`.
pub(crate) fn bad_request(message: impl std::fmt::Display) -> String {
    encode(TAG, BAD_REQUEST, message, None)
}

/// A failure under one of the command's own typed codes. Exit 1.
pub(crate) fn typed(code: &str, message: impl std::fmt::Display) -> String {
    encode(TYPED_TAG, code, message, None)
}

/// One failure, ready to print.
pub(crate) struct CliError {
    pub(crate) code: String,
    pub(crate) message: String,
    pub(crate) hint: Option<String>,
    /// Structured detail nested under `detail`: the compile report for `grammar_load_failed`, the rows of a refusal.
    pub(crate) detail: Option<Value>,
    /// The stderr line when it is not `pangloss <command>: <message>`.
    stderr: Option<String>,
    code_led: bool,
}

impl CliError {
    pub(crate) fn new(code: &str, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            hint: None,
            detail: None,
            stderr: None,
            code_led: false,
        }
    }

    pub(crate) fn with_detail(mut self, detail: Value) -> Self {
        self.detail = Some(detail);
        self
    }

    /// Reads what a handler returned in `Err`: a tagged error, a typed diagnostic line, a compile report, or plain text (`internal`).
    pub(crate) fn from_text(text: &str) -> Self {
        if let Some(rest) = text
            .strip_prefix(TAG)
            .or_else(|| text.strip_prefix(TYPED_TAG))
        {
            let code_led = text.starts_with(TYPED_TAG);
            let (code, rest) = rest.split_once(' ').unwrap_or((rest, ""));
            let (message, hint) = match rest.split_once(HINT_SEPARATOR) {
                Some((message, hint)) => (message, Some(hint.to_string())),
                None => (rest, None),
            };
            return Self {
                hint,
                code_led,
                ..Self::new(code, message)
            };
        }
        if let Some(json) = text.strip_prefix(crate::diagnostic::ERROR_PREFIX) {
            let value: Value = serde_json::from_str(json).unwrap_or(Value::Null);
            let message = value["message"].as_str().unwrap_or(json);
            let code = match value["code"].as_str() {
                Some("compile") => GRAMMAR_LOAD_FAILED,
                Some("bad_request" | "unsupported") => BAD_REQUEST,
                _ => INTERNAL,
            };
            return Self {
                stderr: Some(text.to_string()),
                ..Self::new(code, message)
            };
        }
        if let Ok(value) = serde_json::from_str::<Value>(text) {
            if value["status"] == "compile_error"
                && value["schema"] == crate::compile_failure::SCHEMA
                && value["schemaVersion"] == crate::compile_failure::SCHEMA_VERSION
                && value["issues"].is_array()
            {
                let message = value["message"]
                    .as_str()
                    .unwrap_or("grammar failed to compile");
                return Self {
                    stderr: Some(text.to_string()),
                    ..Self::new(GRAMMAR_LOAD_FAILED, message).with_detail(value)
                };
            }
        }
        Self::new(INTERNAL, text)
    }

    /// The exit status from the table.
    pub(crate) fn exit_status(&self) -> u8 {
        match self.code.as_str() {
            USAGE => 2,
            MISSING_PREREQUISITE => 3,
            _ => 1,
        }
    }

    /// The line a person reads on stderr.
    pub(crate) fn stderr_text(&self, command: &str) -> String {
        if let Some(text) = &self.stderr {
            return text.clone();
        }
        if self.code == USAGE {
            return format!(
                "pangloss {command}: {} (run `pangloss {command} --help` for usage)",
                self.message
            );
        }
        if self.code_led {
            return format!("pangloss {command}: {}: {}", self.code, self.message);
        }
        crate::compile_failure::command_error(command, &self.message)
    }

    /// The `pangloss.error` document.
    pub(crate) fn document(&self, command: &str) -> Value {
        let hint = match (&self.hint, self.code.as_str()) {
            (Some(hint), _) => Some(hint.clone()),
            (None, USAGE) => Some(format!("run `pangloss {command} --help` for usage")),
            _ => None,
        };
        let mut doc = json!({
            "type": "error",
            "schema": "pangloss.error",
            "schemaVersion": SCHEMA_VERSION,
            "command": command,
            "code": self.code,
            "message": self.message,
        });
        if let Some(hint) = hint {
            doc["hint"] = Value::String(hint);
        }
        if let Some(detail) = &self.detail {
            doc["detail"] = detail.clone();
        }
        doc
    }
}

/// The flag row for commands whose output is not an answer document: `--json` there only asks for the failure as a `pangloss.error` document on stdout, and [`without_failure_json`] removes it before the handler parses its arguments.
pub(crate) const FAILURE_JSON_FLAG: FlagSpec = FlagSpec {
    name: "--json",
    takes_value: false,
    summary: "on failure print one pangloss.error document on stdout (usage errors included, found before any output path is known); stderr carries the same line",
};

/// `args` without the bare `--json` the command declares only through [`FAILURE_JSON_FLAG`]; a command with its own `--json` keeps it.
pub(crate) fn without_failure_json(command: &str, args: &[String]) -> Vec<String> {
    let Some(spec) = find_command(command) else {
        return args.to_vec();
    };
    if spec
        .flag("--json")
        .is_none_or(|flag| flag.summary != FAILURE_JSON_FLAG.summary)
    {
        return args.to_vec();
    }
    let mut kept = Vec::with_capacity(args.len());
    let mut flags_ended = false;
    let mut takes_next = false;
    for arg in args {
        let strip = !flags_ended && !takes_next && arg == "--json";
        if !strip {
            kept.push(arg.clone());
        }
        if takes_next {
            takes_next = false;
        } else if arg == "--" {
            flags_ended = true;
        } else if !flags_ended {
            takes_next = arg.starts_with("--")
                && !arg.contains('=')
                && spec.flag(arg).is_some_and(|flag| flag.takes_value);
        }
    }
    kept
}

/// Whether this run asked for `--json` and the command's `--json` is a bare flag (`fst-verify`'s takes a path, so it is not).
pub(crate) fn json_requested(command: &str, args: &[String]) -> bool {
    find_command(command)
        .and_then(|spec| spec.flag("--json"))
        .is_some_and(|flag| !flag.takes_value)
        && args
            .iter()
            .take_while(|arg| *arg != "--")
            .any(|arg| arg == "--json")
}

/// Prints `error` (stderr line, and the document on stdout under `--json`) and returns the exit status.
pub(crate) fn report(command: &str, json: bool, error: &CliError) -> ExitCode {
    if json {
        println!("{}", error.document(command));
    }
    eprintln!("{}", error.stderr_text(command));
    ExitCode::from(error.exit_status())
}

/// Turns a handler's result into the process exit.
pub(crate) fn finish(command: &str, args: &[String], result: Result<(), String>) -> ExitCode {
    let result = result.and_then(|()| crate::diagnostics_out::finish());
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(text) => {
            crate::diagnostics_out::fail();
            report(
                command,
                json_requested(command, args),
                &CliError::from_text(&text),
            )
        }
    }
}
