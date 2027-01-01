//! Shared `screen` / `find` query specification structs (available on all targets, including `wasm32`).

use serde::Deserialize;

/// One query: a name and the grammar objects whose use it asks about.
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ScreenQuery {
    /// Unique among the request's queries; the key of the answer's `queries` and of each row's.
    pub name: String,
    /// The objects the word is asked to use: at least one.
    pub objects: Vec<ScreenQueryObject>,
}

/// One grammar object of a query, as `docs/formats/screen.md` lists the kinds.
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ScreenQueryObject {
    pub kind: String,
    /// The object's id; required for the kinds that name one.
    #[serde(default)]
    pub id: Option<String>,
    /// The word may leave the object out and still be `maybe`.
    #[serde(default)]
    pub may_be_absent: Option<bool>,
}
