//! `pangloss screen --query`: per wordform and named query, `maybe`, `no` or `undecided` (docs/formats/screen.md).

use std::collections::BTreeMap;

use pg_foma::cascade_intersect::query::{
    kind_needs_id, MemberStatus, QueryObject, QuerySpec, ResolvedQuery,
};
use pg_foma_runtime::cascade::{QueryAnswer, QueryReason};
use serde::ser::{Serialize, SerializeMap, Serializer};
use serde_json::{json, Value};

use crate::cli_error;

/// The schema id of the `--query` file.
pub(crate) const QUERIES_SCHEMA: &str = "pangloss.screen-queries";

/// The `schemaVersion` of the `--query` file.
pub(crate) const QUERIES_VERSION: u64 = 1;

/// Accounted bytes of answers one run keeps across its queries (twelve per row and query); a query that would pass it is refused with [`CELLS_BUDGET`], never answered `no`.
pub(crate) const MAX_CELL_BYTES: u64 = 1 << 30;

/// The refusal code of a query the answer budget cannot hold.
pub(crate) const CELLS_BUDGET: &str = "budget.query-answers";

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

/// How one query's rows are stored: one answer per row, or one answer for every row.
pub(crate) enum Cells {
    Rows(Vec<(Cell, Option<u32>)>),
    All(Cell, Option<u32>),
}

/// The answers of one query over every input row, in input order.
pub(crate) struct QueryRun {
    pub(crate) name: String,
    pub(crate) resolved: ResolvedQuery,
    /// The refusal code of the whole query: the resolver's, or [`CELLS_BUDGET`].
    pub(crate) refusal: Option<&'static str>,
    pub(crate) cells: Cells,
    pub(crate) build_seconds: f64,
    pub(crate) run_seconds: f64,
    pub(crate) carriers: usize,
    pub(crate) stats: Option<(u64, u64, u64)>,
    /// What the environment gate did for this query (#839), when the query was an environment query.
    pub(crate) env_gate: Option<Value>,
    /// How a compound-rule query used the head restriction (#832).
    pub(crate) head: Option<Value>,
}

impl QueryRun {
    pub(crate) fn cell(&self, row: usize) -> (Cell, Option<u32>) {
        match &self.cells {
            Cells::Rows(rows) => rows[row],
            Cells::All(cell, reason) => (*cell, *reason),
        }
    }

    pub(crate) fn refused(&self) -> bool {
        self.refusal.is_some()
    }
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
    let mut specs: Vec<QuerySpec> = Vec::with_capacity(queries.len());
    let mut names: std::collections::HashSet<String> = std::collections::HashSet::new();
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
        if !names.insert(name.clone()) {
            return Err(bad(format!("{path}: two queries are named `{name}`")));
        }
        if let Some(unknown) = object
            .keys()
            .find(|k| !["name", "objects"].contains(&k.as_str()))
        {
            return Err(bad(format!(
                "{path}: query `{name}` has unknown field `{unknown}`; the fields are name and objects"
            )));
        }
        let list = object
            .get("objects")
            .and_then(Value::as_array)
            .filter(|l| !l.is_empty())
            .ok_or_else(|| {
                bad(format!(
                    "{path}: query `{name}` needs a non-empty `objects` array"
                ))
            })?;
        let objects = list
            .iter()
            .map(|o| parse_object(&name, o))
            .collect::<Result<Vec<_>, _>>()?;
        specs.push(QuerySpec { name, objects });
    }
    Ok(specs)
}

fn parse_object(query: &str, value: &Value) -> Result<QueryObject, String> {
    let object = value.as_object().ok_or_else(|| {
        bad(format!(
            "query `{query}`: each object must be a JSON object"
        ))
    })?;
    if let Some(unknown) = object
        .keys()
        .find(|k| !["kind", "id", "mayBeAbsent"].contains(&k.as_str()))
    {
        return Err(bad(format!(
            "query `{query}`: object has unknown field `{unknown}`; the fields are kind, id and mayBeAbsent"
        )));
    }
    let kind = object
        .get("kind")
        .and_then(Value::as_str)
        .filter(|k| !k.is_empty())
        .ok_or_else(|| {
            bad(format!(
                "query `{query}`: each object needs a non-empty `kind`"
            ))
        })?
        .to_string();
    let id = match object.get("id") {
        None => None,
        Some(v) => Some(
            v.as_str()
                .filter(|id| !id.is_empty())
                .ok_or_else(|| bad(format!("query `{query}`: `id` must be a non-empty string")))?
                .to_string(),
        ),
    };
    if id.is_none() && kind_needs_id(&kind) {
        return Err(bad(format!(
            "query `{query}`: an object of kind `{kind}` needs an `id`"
        )));
    }
    let may_be_absent = match object.get("mayBeAbsent") {
        None => false,
        Some(v) => v.as_bool().ok_or_else(|| {
            bad(format!(
                "query `{query}`: `mayBeAbsent` must be true or false"
            ))
        })?,
    };
    Ok(QueryObject {
        kind,
        id,
        may_be_absent,
    })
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

/// The row's `affected`: `maybe` if any query is, else `undecided` if any is, else `no`; a row the screen answers `no` is `no`.
pub(crate) fn affected(cells: impl Iterator<Item = Cell>, screen_no: bool) -> &'static str {
    if screen_no {
        return "no";
    }
    let mut undecided = false;
    for cell in cells {
        match cell {
            Cell::Maybe => return "maybe",
            Cell::Undecided => undecided = true,
            Cell::No => {}
        }
    }
    if undecided {
        "undecided"
    } else {
        "no"
    }
}

fn member_json(m: &pg_foma::cascade_intersect::query::MemberReport) -> Value {
    let mut o = serde_json::Map::new();
    o.insert("kind".into(), json!(m.kind));
    if let Some(id) = &m.id {
        o.insert("id".into(), json!(id));
    }
    o.insert("status".into(), json!(m.status.label()));
    if let Some(code) = m.code {
        o.insert("code".into(), json!(code));
    }
    o.insert("matched".into(), json!(m.matched));
    Value::Object(o)
}

/// The summary's `queries` object: one object per query, keyed by query name (names are unique).
pub(crate) fn summary_json(runs: &[QueryRun], reasons: &Reasons, counts: &[u64]) -> Value {
    let list: serde_json::Map<String, Value> = runs
        .iter()
        .map(|run| {
            let mut rows = [0u64; 3];
            let mut tokens = [0u64; 3];
            let mut by_reason: BTreeMap<&str, u64> = BTreeMap::new();
            for (i, count) in counts.iter().enumerate() {
                let cell = run.cell(i);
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
            let status = if run.refused() {
                MemberStatus::Refused
            } else {
                run.resolved.status
            };
            let expands = &run.resolved.expands;
            let mut object = json!({
                "status": status.label(),
                "expands": {
                    "roots": expands.roots,
                    "rules": expands.rules,
                    "phonRules": expands.phon_rules,
                    "layers": run.carriers,
                },
                "members": run.resolved.members.iter().map(member_json).collect::<Vec<_>>(),
                "counts": {"maybe": rows[0], "no": rows[1], "undecided": rows[2]},
                "tokenCounts": {"maybe": tokens[0], "no": tokens[1], "undecided": tokens[2]},
                "undecidedByReason": by_reason,
                "carrierLayers": run.carriers,
                "buildSeconds": run.build_seconds,
                "runSeconds": run.run_seconds,
                "screen": run.stats.map(|(preimages, cycle_skips, table_bytes)| json!({
                    "preimages": preimages, "cycleSkips": cycle_skips, "tableBytes": table_bytes,
                })),
            });
            if let (Some(code), Some(map)) = (run.refusal, object.as_object_mut()) {
                map.insert("code".into(), json!(code));
            }
            if let (Some(gate), Some(map)) = (&run.env_gate, object.as_object_mut()) {
                map.insert("envGate".into(), gate.clone());
            }
            if let (Some(head), Some(map)) = (&run.head, object.as_object_mut()) {
                map.insert("headRoots".into(), head.clone());
            }
            (run.name.clone(), object)
        })
        .collect();
    Value::Object(list)
}
