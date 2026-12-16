//! `pangloss keyboard-cost-table [--layout <id> | --language <tag>] [--out <file>]`: the `pangloss.costTable/1` of a keyboard layout, the table the serve op `keyboardCostTable` answers (one function, `pg_service::ops::keyboard::answer`).

use pg_service::envelope::{ErrorBody, OpRequest};
use pg_service::ops::keyboard::{answer, KeyboardCostTableRequest};

use super::{out, FlagSpec};

pub(crate) const FLAGS: &[FlagSpec] = &[
    FlagSpec {
        name: "--layout",
        takes_value: true,
        summary: "a CLDR layout id (the list is in `pangloss --describe`, interfaces.serveOps.keyboardCostTable.layouts); not with --language",
    },
    FlagSpec {
        name: "--language",
        takes_value: true,
        summary: "a BCP 47 tag; its default layout is used; not with --layout. Neither flag means the US QWERTY layout",
    },
    out("write the pangloss.costTable/1 JSON to this path (default stdout)"),
    crate::cli_error::FAILURE_JSON_FLAG,
];

fn refused(error: ErrorBody) -> String {
    let hint = error.hint.map(|h| format!(" ({h})")).unwrap_or_default();
    crate::cli_error::typed(&error.code.wire(), format!("{}{hint}", error.message))
}

/// Writes the table the serve op answers, as one JSON line.
pub(crate) fn run(args: &[String]) -> Result<(), String> {
    let parsed = crate::cli_args::parse("keyboard-cost-table", args)?;
    let request = KeyboardCostTableRequest {
        layout: parsed.value("--layout").map(str::to_string),
        language: parsed.value("--language").map(str::to_string),
    };
    request.validate().map_err(crate::cli_error::bad_request)?;
    let answer = answer(&request).map_err(refused)?;
    let text = serde_json::to_string(&answer.cost_table)
        .map_err(|e| crate::cli_error::typed("internal", e))?;
    match parsed.value("--out") {
        Some(path) => std::fs::write(path, format!("{text}\n"))
            .map_err(|e| crate::cli_error::typed("output_unwritable", format!("{path}: {e}"))),
        None => {
            println!("{text}");
            Ok(())
        }
    }
}
