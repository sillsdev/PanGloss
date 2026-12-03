//! `pangloss screen --query`: per wordform and named query, `maybe`, `no` or `undecided` (docs/formats/screen.md).

use std::collections::BTreeMap;

use pg_foma::cascade_intersect::query::QuerySpec;
use pg_foma_runtime::cascade::{QueryAnswer, QueryReason};
use serde::ser::{Serialize, SerializeMap, Serializer};
use serde_json::{json, Value};

use crate::cli_error;

/// The schema id of the `--query` file.
pub(crate) const QUERIES_SCHEMA: &str = "pangloss.screen-queries";

/// The `schemaVersion` of the `--query` file.
pub(crate) const QUERIES_VERSION: u64 = 1;

/// Queries one run accepts: each builds its own marked screens over the grammar's layers, so the cost grows with the count.
pub(crate) const MAX_QUERIES: usize = 64;

/// One query's answer to one wordform.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Cell {
    Maybe,
    No,
    Undecided,
}

impl Cell {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Cell::Maybe => "maybe",
            Cell::No => "no",
            Cell::Undecided => "undecided",
        }
    }
}

/// The answers of one query over every input row, in input order.
pub(crate) struct QueryRun {
    pub(crate) name: String,
    pub(crate) cells: Vec<(Cell, Option<u32>)>,
    pub(crate) build_seconds: f64,
    pub(crate) run_seconds: f64,
    pub(crate) carriers: usize,
    pub(crate) stats: Option<(usize, usize, u64)>,
}

/// Reasons interned across the queries of one run, so a cell is two words.
#[derive(Default)]
pub(crate) struct Reasons {
    list: Vec<String>,
}

impl Reasons {
    pub(crate) fn id(&mut self, code: &str) -> u32 {
        if let Some(i) = self.list.iter().position(|r| r == code) {
            return i as u32;
        }
        self.list.push(code.to_string());
        (self.list.len() - 1) as u32
    }

    pub(crate) fn code(&self, id: u32) -> &str {
        &self.list[id as usize]
    }
}

fn bad(message: String) -> String {
    cli_error::bad_request(message)
}

fn strings(query: &str, field: &str, value: Option<&Value>) -> Result<Vec<String>, String> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    let items = value.as_array().ok_or_else(|| {
        bad(format!(
            "query `{query}`: `{field}` must be an array of id strings"
        ))
    })?;
    items
        .iter()
        .map(|item| {
            item.as_str()
                .filter(|id| !id.is_empty())
                .map(str::to_string)
                .ok_or_else(|| {
                    bad(format!(
                        "query `{query}`: `{field}` must hold only non-empty id strings"
                    ))
                })
        })
        .collect()
}

/// Parses the `--query` file; every fault is a `bad_request` raised before anything is written.
pub(crate) fn parse_queries(text: &str, path: &str) -> Result<Vec<QuerySpec>, String> {
    let doc: Value = serde_json::from_str(text.strip_prefix('\u{feff}').unwrap_or(text))
        .map_err(|e| bad(format!("{path} is not JSON: {e}")))?;
    let object = doc.as_object().ok_or_else(|| {
        bad(format!(
            "{path} must be a JSON object with a `queries` array"
        ))
    })?;
    if object.get("schema").and_then(Value::as_str) != Some(QUERIES_SCHEMA)
        || object.get("schemaVersion").and_then(Value::as_u64) != Some(QUERIES_VERSION)
    {
        return Err(bad(format!(
            "{path} must carry `schema: \"{QUERIES_SCHEMA}\"` and `schemaVersion: {QUERIES_VERSION}`"
        )));
    }
    if let Some(unknown) = object
        .keys()
        .find(|k| !["schema", "schemaVersion", "queries"].contains(&k.as_str()))
    {
        return Err(bad(format!("{path}: unknown field `{unknown}`")));
    }
    let queries = object
        .get("queries")
        .and_then(Value::as_array)
        .ok_or_else(|| bad(format!("{path} needs a `queries` array")))?;
    if queries.is_empty() {
        return Err(bad(format!("{path} holds no queries")));
    }
    if queries.len() > MAX_QUERIES {
        return Err(bad(format!(
            "{path} holds {} queries; one run answers at most {MAX_QUERIES} (each builds its own marked screens), so split the file across runs",
            queries.len()
        )));
    }
    let mut specs: Vec<QuerySpec> = Vec::new();
    for (i, query) in queries.iter().enumerate() {
        let object = query
            .as_object()
            .ok_or_else(|| bad(format!("{path}: query {} is not an object", i + 1)))?;
        let name = object
            .get("name")
            .and_then(Value::as_str)
            .filter(|n| !n.trim().is_empty())
            .ok_or_else(|| bad(format!("{path}: query {} needs a non-empty `name`", i + 1)))?
            .to_string();
        if specs.iter().any(|s| s.name == name) {
            return Err(bad(format!("{path}: two queries are named `{name}`")));
        }
        if let Some(unknown) = object
            .keys()
            .find(|k| !["name", "roots", "rules", "phonRules", "compound"].contains(&k.as_str()))
        {
            return Err(bad(format!(
                "{path}: query `{name}` has unknown field `{unknown}`; the fields are name, roots, rules, phonRules, compound"
            )));
        }
        let compound = match object.get("compound") {
            None => false,
            Some(v) => v
                .as_bool()
                .ok_or_else(|| bad(format!("query `{name}`: `compound` must be true or false")))?,
        };
        specs.push(QuerySpec {
            roots: strings(&name, "roots", object.get("roots"))?,
            rules: strings(&name, "rules", object.get("rules"))?,
            phon_rules: strings(&name, "phonRules", object.get("phonRules"))?,
            compound,
            name,
        });
    }
    Ok(specs)
}

/// A row's `queries` object: query name to `maybe`, `no` or `undecided`, in file order.
pub(crate) struct RowQueries<'a>(pub(crate) Vec<(&'a str, &'static str)>);

impl Serialize for RowQueries<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.0.len()))?;
        for (name, label) in &self.0 {
            map.serialize_entry(name, label)?;
        }
        map.end()
    }
}

/// A row's `queryReasons` object: the reason code of each undecided query.
pub(crate) struct RowReasons<'a>(pub(crate) Vec<(&'a str, &'a str)>);

impl Serialize for RowReasons<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.0.len()))?;
        for (name, code) in &self.0 {
            map.serialize_entry(name, code)?;
        }
        map.end()
    }
}

pub(crate) fn cell_of(answer: QueryAnswer, reasons: &mut Reasons) -> (Cell, Option<u32>) {
    match answer {
        QueryAnswer::Maybe => (Cell::Maybe, None),
        QueryAnswer::No => (Cell::No, None),
        QueryAnswer::Undecided(reason) => {
            (Cell::Undecided, Some(reasons.id(QueryReason::code(reason))))
        }
    }
}

/// The summary's `queries` array, one object per query.
pub(crate) fn summary_json(runs: &[QueryRun], reasons: &Reasons, counts: &[u64]) -> Value {
    let list: Vec<Value> = runs
        .iter()
        .map(|run| {
            let mut rows = [0u64; 3];
            let mut tokens = [0u64; 3];
            let mut by_reason: BTreeMap<&str, u64> = BTreeMap::new();
            for (cell, count) in run.cells.iter().zip(counts) {
                let slot = match cell.0 {
                    Cell::Maybe => 0,
                    Cell::No => 1,
                    Cell::Undecided => 2,
                };
                rows[slot] += 1;
                tokens[slot] = tokens[slot].saturating_add(*count);
                if let Some(r) = cell.1 {
                    *by_reason.entry(reasons.code(r)).or_default() += 1;
                }
            }
            json!({
                "name": run.name,
                "counts": {"maybe": rows[0], "no": rows[1], "undecided": rows[2]},
                "tokenCounts": {"maybe": tokens[0], "no": tokens[1], "undecided": tokens[2]},
                "undecidedByReason": by_reason,
                "carrierLayers": run.carriers,
                "buildSeconds": run.build_seconds,
                "runSeconds": run.run_seconds,
                "screen": run.stats.map(|(dstates, tuples, bytes)| json!({
                    "dstates": dstates, "tuples": tuples, "bytes": bytes,
                })),
            })
        })
        .collect();
    json!({"max": MAX_QUERIES, "answered": list})
}
