//! `keyboardCostTable`: the `pangloss.costTable/1` of a keyboard layout, for `suggest`'s `costTable` field. Wire shape and
//! rules: `docs/formats/serve-protocol.md`, "Op `keyboardCostTable`". The op reads no grammar and no project: the layout
//! comes from the request (`layout`, or `language` mapped to its default layout) or, when the request names neither, is
//! US QWERTY. The CLDR release-42 layouts are embedded by `pg-keyboard`; this crate adds the wire and the refusals.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::cost_table::CostTableWire;
use crate::envelope::{ErrorBody, ErrorCode, OpRequest};

const VERSION: u32 = 1;
const REQUEST_FIELDS: [&str; 2] = ["layout", "language"];
const ANSWER_FIELDS: [&str; 5] = ["costTable", "layout", "layoutName", "chosenBy", "uncertain"];
const ERROR_CODES: [&str; 3] = ["bad_request", "unknown_keyboard", "internal"];
/// The longest `layout` or `language` the op reads, in characters; a longer one cannot name anything.
const MAX_NAME_CHARS: usize = 64;

/// A `keyboardCostTable` request: at most one of `layout` and `language`; neither means US QWERTY. The wasm and ffi builds lack the op and answer `unknown_op`.
#[derive(Debug, Clone, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct KeyboardCostTableRequest {
    /// A CLDR layout id, as listed in `interfaces.serveOps.keyboardCostTable.layouts` of `pangloss --describe` (`fr-windows`, `de-osx`). Not with `language`. The op is absent from the wasm and ffi builds, which answer `unknown_op`.
    #[serde(default)]
    pub layout: Option<String>,
    /// A BCP 47 tag; PanGloss picks that language's default layout (full tag, then language-region, then language). Not with `layout`. A tag with no layout is `unknown_keyboard`.
    #[serde(default)]
    pub language: Option<String>,
}

impl OpRequest for KeyboardCostTableRequest {
    fn validate(&self) -> Result<(), String> {
        for (field, value) in [("layout", &self.layout), ("language", &self.language)] {
            if let Some(text) = value {
                if text.is_empty() {
                    return Err(format!("\"{field}\" must not be empty"));
                }
                if text.chars().count() > MAX_NAME_CHARS {
                    return Err(format!(
                        "\"{field}\" must be at most {MAX_NAME_CHARS} characters"
                    ));
                }
            }
        }
        if self.layout.is_some() && self.language.is_some() {
            return Err(
                "\"layout\" and \"language\" are exclusive: name one, or neither for the US QWERTY default"
                    .to_string(),
            );
        }
        Ok(())
    }
}

/// What picked the layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub enum ChosenBy {
    /// The request's `layout`.
    Layout,
    /// The request's `language`.
    Language,
    /// The request named neither: US QWERTY.
    Default,
}

/// The answer to `keyboardCostTable`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct KeyboardCostTableAnswer {
    /// The table, ready for `suggest`'s `costTable`.
    pub cost_table: CostTableWire,
    /// The layout id the table was built from.
    pub layout: String,
    /// The layout's CLDR name.
    pub layout_name: String,
    /// What picked it.
    pub chosen_by: ChosenBy,
    /// A `language` pick the map marks as a guess a person should confirm; always false for `layout` and the default.
    pub uncertain: bool,
}

fn unknown(field: &str, name: &str, hint: String) -> ErrorBody {
    let mut error = ErrorBody::new(
        ErrorCode::UnknownKeyboard,
        format!("\"{field}\" {name:?} names no keyboard layout"),
    )
    .with_field("field", field);
    error.hint = Some(hint);
    error
}

/// The op's whole behaviour; the CLI twin calls this too. It reads nothing from a session.
pub fn answer(request: &KeyboardCostTableRequest) -> Result<KeyboardCostTableAnswer, ErrorBody> {
    let (id, chosen_by, uncertain) = match (&request.layout, &request.language) {
        (Some(id), _) => (id.clone(), ChosenBy::Layout, false),
        (None, Some(tag)) => {
            let Some(choice) = pg_keyboard::layout_for_language(tag) else {
                return Err(unknown(
                    "language",
                    tag,
                    "pass `layout` to name a layout, or neither field for US QWERTY".to_string(),
                ));
            };
            (choice.id, ChosenBy::Language, choice.uncertain)
        }
        (None, None) => (
            pg_keyboard::default_layout_id().to_string(),
            ChosenBy::Default,
            false,
        ),
    };
    let Some(layout) = pg_keyboard::layout(&id) else {
        return Err(unknown(
            "layout",
            &id,
            "the layout ids are in `pangloss --describe` under interfaces.serveOps.keyboardCostTable.layouts"
                .to_string(),
        ));
    };
    let table = pg_keyboard::build_cost_table(&layout);
    let wire = serde_json::to_value(&table)
        .and_then(serde_json::from_value::<CostTableWire>)
        .map_err(|e| {
            ErrorBody::new(
                ErrorCode::Internal,
                format!("the {id} table is not a costTable document: {e}"),
            )
        })?;
    Ok(KeyboardCostTableAnswer {
        cost_table: wire,
        layout: layout.id,
        layout_name: layout.name,
        chosen_by,
        uncertain,
    })
}

/// The `interfaces.serveOps.keyboardCostTable` capability object. It lists the layouts here, not in a request mode: the list
/// is static data of the build, a request that asked for it would be a second answer shape and a refusal row.
pub fn describe() -> Value {
    let layouts: Vec<Value> = pg_keyboard::layout_list()
        .into_iter()
        .map(|(id, name)| json!({"id": id, "name": name}))
        .collect();
    json!({
        "version": VERSION,
        "readOnly": true,
        "serveOnly": false,
        "cliTwin": "keyboard-cost-table",
        "request": REQUEST_FIELDS,
        "answer": ANSWER_FIELDS,
        "errors": ERROR_CODES,
        "tableFormat": {"schema": crate::cost_table::SCHEMA, "schemaVersion": crate::cost_table::SCHEMA_VERSION},
        "default": pg_keyboard::default_layout_id(),
        "layouts": layouts,
    })
}
