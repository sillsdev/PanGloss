//! `pangloss find`: CLI twin of the `find` service op (`pangloss.find-row` v1).

use std::fs;
use std::io::{self, BufWriter, Write};

use pg_parse::EngineConfig;
use pg_service::{
    handle, CallCtx, CancelToken, GrammarSource, LoadReport, Request, Response, Session,
};
use serde_json::{json, Value};

use crate::cli_args::usage;
use crate::surface::{out, FlagSpec};

/// Flags declared by `pangloss find`, read by the shared parser and `--describe`.
pub(crate) const FIND_FLAGS: &[FlagSpec] = &[
    FlagSpec {
        name: "--text",
        takes_value: true,
        summary: "inline UTF-8 text to search (exclusive with --file)",
    },
    FlagSpec {
        name: "--file",
        takes_value: true,
        summary: "path to a UTF-8 text file to search (exclusive with --text)",
    },
    FlagSpec {
        name: "--query",
        takes_value: true,
        summary: "repeatable grammar query: kind:id, name=kind:id, or compound-default",
    },
    FlagSpec {
        name: "--wordform",
        takes_value: true,
        summary: "repeatable literal wordform query: word or name=word",
    },
    FlagSpec {
        name: "--queries-file",
        takes_value: true,
        summary: "JSON file holding a FindQuery[] array or pangloss.screen-queries document",
    },
    FlagSpec {
        name: "--context-unit",
        takes_value: true,
        summary: "context window unit: words (default) or sentence",
    },
    FlagSpec {
        name: "--before",
        takes_value: true,
        summary: "context units before each match (default 5 for words, 0 for sentence)",
    },
    FlagSpec {
        name: "--after",
        takes_value: true,
        summary: "context units after each match (default 5 for words, 0 for sentence)",
    },
    FlagSpec {
        name: "--no-confirm",
        takes_value: false,
        summary: "skip parse confirmation and emit screen maybe/undecided candidates",
    },
    FlagSpec {
        name: "--max-per-wordform",
        takes_value: true,
        summary: "maximum emitted rows per distinct wordform per query",
    },
    FlagSpec {
        name: "--limit",
        takes_value: true,
        summary: "maximum total emitted rows across the response",
    },
    FlagSpec {
        name: "--case-policy",
        takes_value: true,
        summary: "written-then-lower (default, matching check) or exact",
    },
    FlagSpec {
        name: "--hyphens",
        takes_value: true,
        summary: "hyphen rule passed to segment: end (default) or join",
    },
    FlagSpec {
        name: "--no-screen",
        takes_value: false,
        summary: "disable the FST screen prefilter and confirm directly by parse",
    },
    out("write output to this path (default stdout)"),
    FlagSpec {
        name: "--json",
        takes_value: false,
        summary: "emit pangloss.find-row v1 JSON Lines instead of text concordance lines",
    },
];

fn parse_query_flag(raw: &str, ordinal: usize) -> Result<Value, String> {
    let (explicit_name, spec) = match raw.split_once('=') {
        Some((name, rest)) => (Some(name), rest),
        None => (None, raw),
    };
    let (kind, id) = match spec.split_once(':') {
        Some((k, v)) if !k.is_empty() && !v.is_empty() => (k, Some(v)),
        Some(_) => {
            return Err(usage(format!(
                "--query expects kind:id, name=kind:id, or compound-default, got `{raw}`"
            )));
        }
        None if spec == "compound-default" => (spec, None),
        None => {
            return Err(usage(format!(
                "--query expects kind:id, name=kind:id, or compound-default, got `{raw}`"
            )));
        }
    };
    let name = match explicit_name {
        Some(n) if !n.trim().is_empty() => n.to_string(),
        Some(_) => return Err(usage(format!("--query name must not be empty: `{raw}`"))),
        None => format!("q{ordinal}:{spec}"),
    };
    let mut obj = serde_json::Map::new();
    obj.insert("kind".into(), json!(kind));
    if let Some(id) = id {
        obj.insert("id".into(), json!(id));
    }
    Ok(json!({ "name": name, "objects": [Value::Object(obj)] }))
}

fn parse_wordform_flag(raw: &str) -> Result<Value, String> {
    let (name, wf) = match raw.split_once('=') {
        Some((n, w)) => (n.to_string(), w.to_string()),
        None => (raw.to_string(), raw.to_string()),
    };
    if name.trim().is_empty() || wf.trim().is_empty() {
        return Err(usage(format!(
            "--wordform expects non-empty wordform, got `{raw}`"
        )));
    }
    Ok(json!({ "name": name, "wordform": wf }))
}

fn load_queries_file(path: &str) -> Result<Vec<Value>, String> {
    let raw = fs::read_to_string(path).map_err(|e| format!("read {path}: {e}"))?;
    let doc: Value = serde_json::from_str(raw.strip_prefix('\u{feff}').unwrap_or(&raw))
        .map_err(|e| format!("{path} is not valid JSON: {e}"))?;
    if let Some(arr) = doc.as_array() {
        return Ok(arr.clone());
    }
    if doc.is_object() {
        pg_service::screen::parse_queries_value(&doc, path)?;
        return doc
            .get("queries")
            .and_then(Value::as_array)
            .cloned()
            .ok_or_else(|| format!("{path} needs a `queries` array"));
    }
    Err(format!(
        "{path}: expected a JSON array of find queries or a `pangloss.screen-queries` document"
    ))
}

fn parse_usize_flag(value: &str, flag: &str) -> Result<usize, String> {
    value.parse::<usize>().map_err(|_| {
        usage(format!(
            "{flag} expects a non-negative integer, got `{value}`"
        ))
    })
}

fn format_text_row(row: &Value) -> String {
    let query = row.get("query").and_then(Value::as_str).unwrap_or("");
    let wordform = row.get("wordform").and_then(Value::as_str).unwrap_or("");
    let outcome = row.get("outcome").and_then(Value::as_str).unwrap_or("");
    let sentence = row.get("sentence").and_then(Value::as_u64).unwrap_or(0);
    let start = row
        .get("range")
        .and_then(|r| r.get("start"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let end = row
        .get("range")
        .and_then(|r| r.get("end"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let left = row
        .get("left")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(" ")
        })
        .unwrap_or_default();
    let right = row
        .get("right")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(" ")
        })
        .unwrap_or_default();
    let sig = row
        .get("signature")
        .and_then(Value::as_str)
        .map(|s| format!("\t{s}"))
        .unwrap_or_default();
    let left_sep = if left.is_empty() { "" } else { " " };
    let right_sep = if right.is_empty() { "" } else { " " };
    format!("{query}\t{outcome}\t[s{sentence} {start}..{end}]\t{left}{left_sep}<<{wordform}>>{right_sep}{right}{sig}")
}

fn build_summary(val: &Value) -> Value {
    let mut summary = serde_json::Map::new();
    summary.insert("type".into(), json!("find-summary"));
    summary.insert(
        "counts".into(),
        val.get("counts").cloned().unwrap_or_else(|| json!({})),
    );
    summary.insert(
        "truncated".into(),
        val.get("truncated").cloned().unwrap_or(Value::Bool(false)),
    );
    if let Some(status) = val.get("screenStatus") {
        summary.insert("screenStatus".into(), status.clone());
    }
    if let Some(reason) = val.get("stopReason") {
        summary.insert("stopReason".into(), reason.clone());
    }
    Value::Object(summary)
}

fn format_text_summary(summary: &Value) -> String {
    let counts = summary.get("counts");
    let confirmed = counts
        .and_then(|c| c.get("confirmed"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let maybe = counts
        .and_then(|c| c.get("maybe"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let undecided = counts
        .and_then(|c| c.get("undecided"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let truncated = summary
        .get("truncated")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let mut line = format!(
        "find: confirmed={confirmed} maybe={maybe} undecided={undecided} truncated={truncated}"
    );
    if let Some(status) = summary.get("screenStatus").and_then(Value::as_str) {
        line.push_str(&format!(" screenStatus={status}"));
    }
    if let Some(reason) = summary.get("stopReason").and_then(Value::as_str) {
        line.push_str(&format!(" stopReason={reason}"));
    }
    line
}

fn write_output(
    out_path: Option<&str>,
    as_json: bool,
    rows: &[Value],
    summary: &Value,
) -> Result<(), String> {
    let mut writer: Box<dyn Write> = match out_path {
        Some(path) => {
            let file = fs::File::create(path).map_err(|e| format!("create {path}: {e}"))?;
            Box::new(BufWriter::new(file))
        }
        None => Box::new(BufWriter::new(io::stdout().lock())),
    };
    for row in rows {
        if as_json {
            let line =
                serde_json::to_string(row).map_err(|e| format!("serialize find row: {e}"))?;
            writeln!(writer, "{line}").map_err(|e| format!("write output: {e}"))?;
        } else {
            writeln!(writer, "{}", format_text_row(row))
                .map_err(|e| format!("write output: {e}"))?;
        }
    }
    if as_json {
        let line =
            serde_json::to_string(summary).map_err(|e| format!("serialize find summary: {e}"))?;
        writeln!(writer, "{line}").map_err(|e| format!("write output: {e}"))?;
    } else {
        crate::grammar_health::echo_note(&format_text_summary(summary));
    }
    writer.flush().map_err(|e| format!("flush output: {e}"))
}

/// Runs `pangloss find` through the `pg-service` dispatcher.
pub(crate) fn run_find(args: &[String]) -> Result<(), String> {
    let parsed = crate::cli_args::parse("find", args)?;
    let [grammar_path] = parsed.positionals() else {
        unreachable!("the parser enforces find's single positional");
    };
    let text = match (parsed.value("--text"), parsed.value("--file")) {
        (Some(_), Some(_)) => return Err(usage("--text and --file are exclusive")),
        (None, None) => return Err(usage("one of --text or --file is required")),
        (Some(t), None) => t.to_string(),
        (None, Some(path)) => fs::read_to_string(path).map_err(|e| format!("read {path}: {e}"))?,
    };
    let mut queries = Vec::new();
    let mut q_ord = 0usize;
    for flag in parsed.flags() {
        match flag.name {
            "--query" => {
                q_ord += 1;
                queries.push(parse_query_flag(flag.arg(), q_ord)?);
            }
            "--wordform" => {
                queries.push(parse_wordform_flag(flag.arg())?);
            }
            "--queries-file" => {
                queries.extend(load_queries_file(flag.arg())?);
            }
            _ => {}
        }
    }
    if queries.is_empty() {
        return Err(usage(
            "at least one --query, --wordform, or --queries-file is required",
        ));
    }

    let unit = parsed.value("--context-unit").unwrap_or("words");
    let default_window = if unit == "sentence" { 0 } else { 5 };
    let before = match parsed.value("--before") {
        Some(v) => parse_usize_flag(v, "--before")?,
        None => default_window,
    };
    let after = match parsed.value("--after") {
        Some(v) => parse_usize_flag(v, "--after")?,
        None => default_window,
    };

    let mut req = json!({
        "id": "cli-find",
        "op": "find",
        "text": text,
        "queries": queries,
        "context": {
            "unit": unit,
            "before": before,
            "after": after,
        },
        "confirm": !parsed.has("--no-confirm"),
    });
    if let Some(v) = parsed.value("--max-per-wordform") {
        req["maxPerWordform"] = json!(parse_usize_flag(v, "--max-per-wordform")?);
    }
    if let Some(v) = parsed.value("--limit") {
        req["limit"] = json!(parse_usize_flag(v, "--limit")?);
    }
    if let Some(v) = parsed.value("--case-policy") {
        req["casePolicy"] = json!(v);
    }
    if let Some(v) = parsed.value("--hyphens") {
        req["hyphens"] = json!(v);
    }

    let request = Request::from_value(req).map_err(|resp| match *resp {
        Response::Error(err) => err.message,
        _ => "invalid find request".to_string(),
    })?;

    let (grammar, _warnings) = crate::load_grammar(grammar_path)?;
    let mut session = Session::open(
        grammar,
        GrammarSource {
            semantic_hash: "00".repeat(32),
            writing_system_digest: None,
        },
        EngineConfig::cli(),
        LoadReport::default(),
    );
    if parsed.has("--no-screen") {
        session = session.without_screen();
    }

    let response = handle(
        &session,
        request,
        &CallCtx {
            cancel: &CancelToken::new(),
            marks: None,
        },
    );
    let val = serde_json::to_value(response).map_err(|e| format!("encode response: {e}"))?;
    if val.get("type").and_then(Value::as_str) == Some("error") {
        let msg = val
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("find failed");
        return Err(msg.to_string());
    }
    let rows = val
        .get("rows")
        .and_then(Value::as_array)
        .ok_or_else(|| "find response omitted rows".to_string())?;
    let summary = build_summary(&val);
    write_output(parsed.value("--out"), parsed.has("--json"), rows, &summary)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_query_and_wordform_flags() {
        let q1 = parse_query_flag("affix:a1", 1).unwrap();
        assert_eq!(q1["name"], "q1:affix:a1");
        assert_eq!(q1["objects"][0]["kind"], "affix");
        assert_eq!(q1["objects"][0]["id"], "a1");

        let q2 = parse_query_flag("past=affix:a2", 2).unwrap();
        assert_eq!(q2["name"], "past");
        assert_eq!(q2["objects"][0]["kind"], "affix");
        assert_eq!(q2["objects"][0]["id"], "a2");

        let q3 = parse_query_flag("compound-default", 3).unwrap();
        assert_eq!(q3["objects"][0]["kind"], "compound-default");
        assert!(q3["objects"][0].get("id").is_none());

        let w = parse_wordform_flag("stem=kat").unwrap();
        assert_eq!(w["name"], "stem");
        assert_eq!(w["wordform"], "kat");
    }

    #[test]
    fn formats_text_concordance_line() {
        let row = json!({
            "type": "find-row",
            "query": "wf",
            "wordform": "kat",
            "range": {"start": 4, "end": 7},
            "sentence": 1,
            "left": ["one"],
            "right": ["two"],
            "outcome": "confirmed",
            "signature": "r1|kat"
        });
        assert_eq!(
            format_text_row(&row),
            "wf\tconfirmed\t[s1 4..7]\tone <<kat>> two\tr1|kat"
        );
    }

    #[test]
    fn rejects_invalid_queries_file_wrapper() {
        let dir = tempfile::tempdir().unwrap();
        let bad_schema = dir.path().join("bad-schema.json");
        fs::write(
            &bad_schema,
            r#"{"schema":"wrong","schemaVersion":1,"queries":[{"name":"q","objects":[{"kind":"affix","id":"PL"}]}]}"#,
        )
        .unwrap();
        assert!(load_queries_file(bad_schema.to_str().unwrap()).is_err());

        let unknown_field = dir.path().join("unknown-field.json");
        fs::write(
            &unknown_field,
            r#"{"schema":"pangloss.screen-queries","schemaVersion":1,"extra":true,"queries":[{"name":"q","objects":[{"kind":"affix","id":"PL"}]}]}"#,
        )
        .unwrap();
        assert!(load_queries_file(unknown_field.to_str().unwrap()).is_err());
    }
}
