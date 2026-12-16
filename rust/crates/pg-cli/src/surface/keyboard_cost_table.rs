//! `pangloss keyboard-cost-table [--layout <id> | --language <tag> | --kmx <file> --kmx-id <id> --kmx-version <v>] [--out <file>]`: the `pangloss.costTable/1` of a keyboard layout, the table the serve op `keyboardCostTable` answers (one function, `pg_service::ops::keyboard::answer`).

use pg_service::envelope::{ErrorBody, OpRequest};
use pg_service::ops::keyboard::{answer, answer_kmx, name_refusal, KeyboardCostTableRequest};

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
    FlagSpec {
        name: "--kmx",
        takes_value: true,
        summary: "a compiled Keyman keyboard (.kmx, unzipped from a .kmp); needs --kmx-id and --kmx-version; not with --layout or --language",
    },
    FlagSpec {
        name: "--kmx-id",
        takes_value: true,
        summary: "the keyboard's id, for the table's source (keyman:<id>@<version>); with --kmx only",
    },
    FlagSpec {
        name: "--kmx-version",
        takes_value: true,
        summary: "the keyboard's version, for the table's source; with --kmx only",
    },
    FlagSpec {
        name: "--kmx-report",
        takes_value: true,
        summary: "write what was read from the .kmx (keys recovered, layers not recovered, skipped rules, notes) to this path as JSON; with --kmx only",
    },
    out("write the pangloss.costTable/1 JSON to this path (default stdout)"),
    crate::cli_error::FAILURE_JSON_FLAG,
];

fn refused(error: ErrorBody) -> String {
    let hint = error.hint.map(|h| format!(" ({h})")).unwrap_or_default();
    crate::cli_error::typed(&error.code.wire(), format!("{}{hint}", error.message))
}

/// The file's bytes, never reading more than the reader accepts.
fn read_kmx_file(path: &str) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let limit = pg_service::ops::keyboard::MAX_KMX_BYTES as u64;
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|f| f.take(limit + 1).read_to_end(&mut bytes))
        .map_err(|e| crate::cli_error::bad_request(format!("--kmx {path}: {e}")))?;
    Ok(bytes)
}

/// Writes the table the serve op answers, as one JSON line.
pub(crate) fn run(args: &[String]) -> Result<(), String> {
    let parsed = crate::cli_args::parse("keyboard-cost-table", args)?;
    let kmx_path = parsed.value("--kmx");
    let kmx_flags = ["--kmx-id", "--kmx-version", "--kmx-report"];
    if kmx_path.is_none() {
        if let Some(flag) = kmx_flags.iter().find(|f| parsed.value(f).is_some()) {
            return Err(crate::cli_error::bad_request(format!(
                "{flag} goes with --kmx only"
            )));
        }
    }
    let request = KeyboardCostTableRequest {
        layout: parsed.value("--layout").map(str::to_string),
        language: parsed.value("--language").map(str::to_string),
        ..Default::default()
    };
    request.validate().map_err(crate::cli_error::bad_request)?;
    let answer = match kmx_path {
        None => answer(&request),
        Some(path) => {
            if request.layout.is_some() || request.language.is_some() {
                return Err(crate::cli_error::bad_request(
                    "--kmx, --layout and --language are exclusive: name one, or none for the US QWERTY default",
                ));
            }
            let (Some(id), Some(version)) = (parsed.value("--kmx-id"), parsed.value("--kmx-version"))
            else {
                return Err(crate::cli_error::bad_request(
                    "--kmx needs --kmx-id and --kmx-version, which name the keyboard in the table's source",
                ));
            };
            for (flag, text) in [("--kmx-id", id), ("--kmx-version", version)] {
                if let Some(refusal) = name_refusal(flag, text) {
                    return Err(crate::cli_error::bad_request(refusal));
                }
            }
            let bytes = read_kmx_file(path)?;
            answer_kmx(&bytes, id, version)
        }
    }
    .map_err(refused)?;
    if let (Some(path), Some(report)) = (parsed.value("--kmx-report"), &answer.kmx) {
        let text =
            serde_json::to_string(report).map_err(|e| crate::cli_error::typed("internal", e))?;
        std::fs::write(path, format!("{text}\n"))
            .map_err(|e| crate::cli_error::typed("output_unwritable", format!("{path}: {e}")))?;
    }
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
