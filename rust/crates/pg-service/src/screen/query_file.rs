//! The `pangloss.screen-queries` document: the named queries a screen answers beside the yes/no/undecided of each word.

use pg_foma::cascade_intersect::query::{kind_needs_id, QueryObject, QuerySpec};
use serde_json::Value;

/// The schema id of the query document.
pub const QUERIES_SCHEMA: &str = "pangloss.screen-queries";

/// The `schemaVersion` of the query document.
pub const QUERIES_VERSION: u64 = 1;

/// Parses the text of a query file; `path` names it in every fault.
pub fn parse_queries_text(text: &str, path: &str) -> Result<Vec<QuerySpec>, String> {
    let doc: Value = serde_json::from_str(text.strip_prefix('\u{feff}').unwrap_or(text))
        .map_err(|e| format!("{path} is not JSON: {e}"))?;
    parse_queries_value(&doc, path)
}

/// Reads a `pangloss.screen-queries` document already parsed as JSON; `path` names it in every fault.
pub fn parse_queries_value(doc: &Value, path: &str) -> Result<Vec<QuerySpec>, String> {
    let object = doc
        .as_object()
        .ok_or_else(|| format!("{path} must be a JSON object with a `queries` array"))?;
    if object.get("schema").and_then(Value::as_str) != Some(QUERIES_SCHEMA)
        || object.get("schemaVersion").and_then(Value::as_u64) != Some(QUERIES_VERSION)
    {
        return Err(format!(
            "{path} must carry `schema: \"{QUERIES_SCHEMA}\"` and `schemaVersion: {QUERIES_VERSION}`"
        ));
    }
    if let Some(unknown) = object
        .keys()
        .find(|k| !["schema", "schemaVersion", "queries"].contains(&k.as_str()))
    {
        return Err(format!("{path}: unknown field `{unknown}`"));
    }
    let queries = object
        .get("queries")
        .and_then(Value::as_array)
        .ok_or_else(|| format!("{path} needs a `queries` array"))?;
    if queries.is_empty() {
        return Err(format!("{path} holds no queries"));
    }
    let mut specs: Vec<QuerySpec> = Vec::with_capacity(queries.len());
    let mut names: std::collections::HashSet<String> = std::collections::HashSet::new();
    for (i, query) in queries.iter().enumerate() {
        let object = query
            .as_object()
            .ok_or_else(|| format!("{path}: query {} is not an object", i + 1))?;
        let name = object
            .get("name")
            .and_then(Value::as_str)
            .filter(|n| !n.trim().is_empty())
            .ok_or_else(|| format!("{path}: query {} needs a non-empty `name`", i + 1))?
            .to_string();
        if !names.insert(name.clone()) {
            return Err(format!("{path}: two queries are named `{name}`"));
        }
        if let Some(unknown) = object
            .keys()
            .find(|k| !["name", "objects"].contains(&k.as_str()))
        {
            return Err(format!(
                "{path}: query `{name}` has unknown field `{unknown}`; the fields are name and objects"
            ));
        }
        let list = object
            .get("objects")
            .and_then(Value::as_array)
            .filter(|l| !l.is_empty())
            .ok_or_else(|| format!("{path}: query `{name}` needs a non-empty `objects` array"))?;
        let objects = list
            .iter()
            .map(|o| parse_object(&name, o))
            .collect::<Result<Vec<_>, _>>()?;
        specs.push(QuerySpec { name, objects });
    }
    Ok(specs)
}

fn parse_object(query: &str, value: &Value) -> Result<QueryObject, String> {
    let object = value
        .as_object()
        .ok_or_else(|| format!("query `{query}`: each object must be a JSON object"))?;
    if let Some(unknown) = object
        .keys()
        .find(|k| !["kind", "id", "mayBeAbsent"].contains(&k.as_str()))
    {
        return Err(format!(
            "query `{query}`: object has unknown field `{unknown}`; the fields are kind, id and mayBeAbsent"
        ));
    }
    let kind = object
        .get("kind")
        .and_then(Value::as_str)
        .filter(|k| !k.is_empty())
        .ok_or_else(|| format!("query `{query}`: each object needs a non-empty `kind`"))?
        .to_string();
    let id = match object.get("id") {
        None => None,
        Some(v) => Some(
            v.as_str()
                .filter(|id| !id.is_empty())
                .ok_or_else(|| format!("query `{query}`: `id` must be a non-empty string"))?
                .to_string(),
        ),
    };
    if id.is_none() && kind_needs_id(&kind) {
        return Err(format!(
            "query `{query}`: an object of kind `{kind}` needs an `id`"
        ));
    }
    let may_be_absent = match object.get("mayBeAbsent") {
        None => false,
        Some(v) => v
            .as_bool()
            .ok_or_else(|| format!("query `{query}`: `mayBeAbsent` must be true or false"))?,
    };
    Ok(QueryObject {
        kind,
        id,
        may_be_absent,
    })
}
