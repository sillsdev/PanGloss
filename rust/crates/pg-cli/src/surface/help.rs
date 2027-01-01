#![allow(clippy::print_stderr, clippy::disallowed_methods)]
//! `pangloss --help` and `pangloss <command> --help`, rendered from the rows `--describe` serializes.

use std::fmt::Write as _;
use std::process::ExitCode;

use super::{command_out, find_command, CommandOut, FlagOut, COMMANDS};
use crate::surface_detail::{Level, ValueForm};

fn level_word(level: Level) -> &'static str {
    match level {
        Level::Experimental => "experimental",
        Level::Stable => "stable",
        Level::Frozen => "frozen",
    }
}

fn flag_usage(flag: &FlagOut) -> String {
    let name = flag.spec.name;
    let value = match flag.detail.value_type {
        Some("enum") if !flag.detail.values.is_empty() => flag.detail.values.join("|"),
        Some(kind) => kind.to_string(),
        None => "value".to_string(),
    };
    match flag.detail.value_form {
        ValueForm::Required => format!("{name} <{value}>"),
        ValueForm::Optional => format!("{name}[=<{value}>]"),
        ValueForm::None => name.to_string(),
    }
}

/// One line per flag, every one starting with two spaces and `--`, so a reader can list a command's flags without parsing prose.
fn render_flag(flag: &FlagOut) -> String {
    let mut line = format!("  {}  {}", flag_usage(flag), flag.spec.summary);
    let mut notes = Vec::new();
    if let Some(default) = flag.detail.default {
        notes.push(format!("default {default}"));
    }
    if flag.detail.repeatable {
        notes.push("repeatable".to_string());
    }
    notes.push(level_word(flag.detail.level).to_string());
    let _ = write!(line, " [{}]", notes.join("; "));
    line
}

/// `grammar` renders `<grammar>`, `out.json?` `[<out.json>]` and `other-id...` `[<other-id>...]`.
fn positional_usage(row: &str) -> String {
    if let Some(name) = row.strip_suffix("...") {
        format!("[<{name}>...]")
    } else if let Some(name) = row.strip_suffix('?') {
        format!("[<{name}>]")
    } else {
        format!("<{row}>")
    }
}

fn render_command(command: &CommandOut) -> String {
    let mut out = String::new();
    let positionals = command
        .positionals
        .iter()
        .map(|p| positional_usage(p))
        .collect::<Vec<_>>()
        .join(" ");
    let _ = write!(out, "usage: pangloss {}", command.name);
    if !positionals.is_empty() {
        let _ = write!(out, " {positionals}");
    }
    if !command.flags.is_empty() {
        out.push_str(" [flags]");
    }
    let _ = write!(out, "\n\n{}", command.summary);
    if command.hidden {
        out.push_str(" (developer command, not part of the contract)");
    }
    let _ = writeln!(out, " [{}]", level_word(command.level));
    if command.flags.is_empty() {
        out.push_str("\nFlags: none\n");
    } else {
        out.push_str("\nFlags:\n");
        for flag in &command.flags {
            let _ = writeln!(out, "{}", render_flag(flag));
        }
    }
    if !command.output_schema.is_empty() {
        let _ = write!(
            out,
            "\nOutput schemas: {}\n",
            command
                .output_schema
                .iter()
                .map(|f| format!("{} v{}", f.schema, f.schema_version))
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    if !command.exit_codes.is_empty() {
        out.push_str("\nExit codes:\n");
        for code in &command.exit_codes {
            let _ = writeln!(out, "  {}  {}", code.code, code.meaning);
        }
    }
    if !command.error_codes.is_empty() {
        let _ = write!(out, "\nError codes: {}\n", command.error_codes.join(", "));
    }
    if let Some(example) = command.example {
        let _ = write!(out, "\nExample:\n  {example}\n");
    }
    out.push_str("\nMachine-readable: pangloss --describe\n");
    out
}

fn render_top() -> String {
    let mut out = format!(
        "pangloss {} - HermitCrab Rust engine CLI\n\nusage: pangloss <command> [<argument>...] [flags]\n       pangloss <command> --help\n\nCommands:\n",
        env!("CARGO_PKG_VERSION")
    );
    for spec in COMMANDS.iter().filter(|c| !c.hidden) {
        let _ = writeln!(out, "  {}  {}", spec.name, spec.summary);
    }
    out.push_str(
        "\nOptions:\n  --help, -h  print this help, or a command's help, to stdout\n  --version, -V  print the version\n  --describe  machine-readable JSON of every command and flag\n\n`--` ends flags: every argument after it is a positional.\nA usage error (unknown command or flag, missing or bad value, repeated flag, wrong argument count) prints to stderr and exits 2.\n",
    );
    out
}

/// `pangloss --help` and `-h`.
pub(crate) fn run_top_help() -> ExitCode {
    print!("{}", render_top());
    ExitCode::SUCCESS
}

/// `pangloss <command> --help`; the text comes from the same row `--describe` prints.
pub(crate) fn run_command_help(name: &str) -> ExitCode {
    let spec = find_command(name).expect("help is only asked of a dispatched command");
    print!("{}", render_command(&command_out(spec)));
    ExitCode::SUCCESS
}

/// An unknown or missing command: the command list on stderr, exit 2.
pub(crate) fn top_usage_error(message: &str) -> ExitCode {
    eprintln!("pangloss: {message}\n\n{}", render_top());
    ExitCode::from(2)
}

/// [`top_usage_error`], emitting one `pangloss.error` document on stdout when `--json` precedes `--` in `args`.
pub(crate) fn top_usage_error_for(command: &str, message: &str, args: &[String]) -> ExitCode {
    let json = args
        .iter()
        .take_while(|arg| *arg != "--")
        .any(|arg| arg == "--json");
    if json {
        let mut doc =
            crate::cli_error::CliError::new(crate::cli_error::USAGE, message).document(command);
        doc["hint"] = serde_json::Value::String("run `pangloss --help` for usage".to_string());
        println!("{doc}");
    }
    top_usage_error(message)
}
