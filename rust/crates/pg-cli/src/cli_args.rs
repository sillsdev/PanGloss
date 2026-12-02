//! The one argument parser every subcommand reads its argv through, driven by the flag rows `--describe` and `--help` print.

use crate::surface::{find_command, CommandSpec, FlagSpec};
use crate::surface_detail::{flag_detail, ValueForm};

/// A flag as given on the command line: its declared name and the value, if one was written.
pub(crate) struct Given {
    pub(crate) name: &'static str,
    pub(crate) value: Option<String>,
}

impl Given {
    /// The value of a flag the parser requires one for; a flag that may be bare uses `value` directly.
    pub(crate) fn arg(&self) -> &str {
        self.value
            .as_deref()
            .unwrap_or_else(|| panic!("{} was declared to need a value", self.name))
    }

    /// One argv token that parses back to this flag: `--name` or `--name=value`.
    pub(crate) fn token(&self) -> String {
        match &self.value {
            Some(v) => format!("{}={v}", self.name),
            None => self.name.to_string(),
        }
    }
}

/// The validated argv of one command: positionals in order, flags in the order written.
pub(crate) struct Parsed {
    positionals: Vec<String>,
    flags: Vec<Given>,
}

impl Parsed {
    pub(crate) fn positionals(&self) -> &[String] {
        &self.positionals
    }

    pub(crate) fn flags(&self) -> &[Given] {
        &self.flags
    }

    pub(crate) fn has(&self, name: &str) -> bool {
        self.flags.iter().any(|g| g.name == name)
    }

    /// The value of the last occurrence of `name`; `None` when absent or written without a value.
    pub(crate) fn value(&self, name: &str) -> Option<&str> {
        self.flags
            .iter()
            .rev()
            .find(|g| g.name == name)
            .and_then(|g| g.value.as_deref())
    }

    /// `name` as an optional boolean: absent is `None`, bare is true, `=true|false` is that value.
    pub(crate) fn boolean(&self, name: &str) -> Option<bool> {
        self.flags
            .iter()
            .rev()
            .find(|g| g.name == name)
            .map(|g| g.value.as_deref() != Some("false"))
    }
}

/// What replaced a flag that was removed: the usage error says so instead of only calling it unknown.
fn retired_flag(command: &str, flag: &str) -> Option<&'static str> {
    Some(match (command, flag) {
        ("stats", "--format") => {
            "--format was removed: --json prints JSON Lines rows; the text table is the default"
        }
        ("parse", "--trace-format") => {
            "--trace-format was removed: --json writes the trace as JSON; text is the default"
        }
        ("fst-verify", "--json") => "--json <path> was renamed --report-out <path>",
        _ => return None,
    })
}

/// Commands whose main output used to be a trailing positional and is now `--out <path>`.
const OUTPUT_WAS_POSITIONAL: &[&str] = &[
    "batch",
    "import",
    "grammar-health",
    "fst-health",
    "coverage",
    "plan-diagram",
    "make-report",
    "recipe-optimize",
    "why-not",
    "phonology-examples",
];

/// How the shared parser reads one declared flag.
fn value_form(spec: &CommandSpec, flag: &FlagSpec) -> ValueForm {
    if !flag.takes_value {
        return ValueForm::None;
    }
    flag_detail(spec.name, flag.name).map_or(ValueForm::Required, |d| d.value_form)
}

/// A usage error, for a check the shared parser cannot make (a required flag, say); the command name is added when it is printed.
pub(crate) fn usage(message: impl std::fmt::Display) -> String {
    crate::cli_error::usage(message)
}

/// Whether `arg` is a declared flag of `spec`, with or without `=value`.
fn names_declared_flag(spec: &CommandSpec, arg: &str) -> bool {
    arg.strip_prefix("--").is_some_and(|rest| {
        let name = format!("--{}", rest.split('=').next().unwrap_or(rest));
        spec.flag(&name).is_some()
    })
}

fn check_value(spec: &CommandSpec, flag: &FlagSpec, value: &str) -> Result<(), String> {
    let name = flag.name;
    if value.is_empty() {
        return Err(usage(format!("{name} needs a non-empty value")));
    }
    let Some(detail) = flag_detail(spec.name, name) else {
        return Ok(());
    };
    let bad = |expected: &str| Err(usage(format!("{name} expects {expected}, got `{value}`")));
    match detail.value_type {
        Some("integer") if value.parse::<u64>().is_err() => bad("a non-negative integer"),
        Some("integerOrUnbounded") if value != "unbounded" && value.parse::<u64>().is_err() => {
            bad("a non-negative integer or `unbounded`")
        }
        Some("boolean") if value != "true" && value != "false" => bad("`true` or `false`"),
        Some("enum") if !detail.values.contains(&value) => {
            bad(&format!("one of {}", detail.values.join("|")))
        }
        _ => Ok(()),
    }
}

/// How many positionals a row list requires, and the most it allows (`None` when the last is variadic).
fn arity(positionals: &[&str]) -> (usize, Option<usize>) {
    let required = positionals
        .iter()
        .filter(|p| !p.ends_with('?') && !p.ends_with("..."))
        .count();
    let variadic = positionals.iter().any(|p| p.ends_with("..."));
    (required, (!variadic).then_some(positionals.len()))
}

/// Parses the argv after `command` against its declared rows; flags may sit among positionals and `--` ends them.
pub(crate) fn parse(command: &str, args: &[String]) -> Result<Parsed, String> {
    let spec = find_command(command)
        .unwrap_or_else(|| panic!("`{command}` must have a surface::COMMANDS row"));
    let mut positionals = Vec::new();
    let mut flags: Vec<Given> = Vec::new();
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        if arg == "--" {
            positionals.extend(it.by_ref().cloned());
            break;
        }
        let Some(rest) = arg.strip_prefix("--") else {
            positionals.push(arg.clone());
            continue;
        };
        let (name, inline) = match rest.split_once('=') {
            Some((name, value)) => (format!("--{name}"), Some(value)),
            None => (arg.clone(), None),
        };
        let Some(flag) = spec.flag(&name) else {
            return Err(usage(match retired_flag(command, &name) {
                Some(replacement) => format!("unknown flag {name}: {replacement}"),
                None => format!("unknown flag {name}"),
            }));
        };
        let value = match (value_form(spec, flag), inline) {
            (ValueForm::None, Some(_)) => {
                return Err(usage(format!("{name} takes no value")));
            }
            (ValueForm::None, None) | (ValueForm::Optional, None) => None,
            (ValueForm::Optional, Some(v)) | (ValueForm::Required, Some(v)) => Some(v.to_string()),
            (ValueForm::Required, None) => match it.next() {
                Some(v) if v != "--" && !names_declared_flag(spec, v) => Some(v.clone()),
                _ => return Err(usage(format!("{name} requires a value"))),
            },
        };
        if let Some(v) = &value {
            check_value(spec, flag, v)?;
        }
        let repeatable = flag_detail(spec.name, flag.name).is_some_and(|d| d.repeatable);
        if !repeatable && flags.iter().any(|g| g.name == flag.name) {
            return Err(usage(format!("{name} given more than once")));
        }
        if flag.name == crate::diagnostics_out::FLAG.name {
            crate::diagnostics_out::begin(command, value.as_deref().unwrap_or_default())?;
        }
        flags.push(Given {
            name: flag.name,
            value,
        });
    }
    let (required, most) = arity(spec.positionals);
    if positionals.len() < required {
        return Err(usage(format!(
            "missing argument <{}>",
            spec.positionals[positionals.len()].trim_end_matches('?')
        )));
    }
    if let Some(most) = most.filter(|most| positionals.len() > *most) {
        let moved = if OUTPUT_WAS_POSITIONAL.contains(&command) {
            ": the output is no longer a positional argument, pass --out <path>"
        } else {
            ""
        };
        return Err(usage(format!(
            "unexpected argument `{}`{moved}",
            positionals[most]
        )));
    }
    Ok(Parsed { positionals, flags })
}

/// True when `args` asks for help: `-h` or `--help` in flag position, before any `--`.
pub(crate) fn wants_help(args: &[String]) -> bool {
    args.iter()
        .take_while(|a| *a != "--")
        .any(|a| a == "-h" || a == "--help")
}
