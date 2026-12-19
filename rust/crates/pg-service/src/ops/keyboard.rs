//! `keyboardCostTable`: the `pangloss.costTable/1` of a keyboard layout, for `suggest`'s `costTable` field. Wire shape and
//! rules: `docs/formats/serve-protocol.md`, "Op `keyboardCostTable`". The op reads no grammar and no project: the layout
//! comes from the request (`layout`, `language` mapped to its default layout, or a compiled Keyman keyboard in `kmx`) or,
//! when the request names none, is US QWERTY. The CLDR release-42 layouts are embedded by `pg-keyboard`; this crate adds the wire and the refusals.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::bounds::Bounds;
use crate::cost_table::CostTableWire;
use crate::envelope::{AnswerBody, ErrorBody, ErrorCode, OpRequest};
use crate::ops::ServiceOp;
use crate::session::Session;

/// The most a compiled keyboard may be, decoded.
pub const MAX_KMX_BYTES: usize = pg_keyboard::MAX_KMX_BYTES;
const VERSION: u32 = 1;
const ANSWER_FIELDS: [&str; 6] = [
    "costTable",
    "layout",
    "layoutName",
    "chosenBy",
    "uncertain",
    "kmx",
];

impl ServiceOp for KeyboardCostTableRequest {
    const NAME: &'static str = "keyboardCostTable";
    const PANIC_MESSAGE: &'static str = "keyboard cost table builder panicked; see stderr";
    const REQUEST_FIELDS: &'static [&'static str] =
        &["layout", "language", "kmx", "keyboardId", "keyboardVersion"];
    const ERROR_CODES: &'static [&'static str] = &["bad_request", "unknown_keyboard", "internal"];

    fn describe() -> Option<Value> {
        Some(describe())
    }

    fn dispatch(
        self,
        _session: &Session,
        _bounds: &Bounds,
    ) -> Result<(usize, AnswerBody), ErrorBody> {
        answer(&self).map(|ans| (0, AnswerBody::KeyboardCostTable(Box::new(ans))))
    }
}
/// The longest `layout` or `language` the op reads, in characters; a longer one cannot name anything.
const MAX_NAME_CHARS: usize = 64;

/// A `keyboardCostTable` request: at most one of `layout`, `language` and `kmx`; none means US QWERTY. The wasm and ffi builds lack the op and answer `unknown_op`.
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
    /// A compiled Keyman keyboard (`.kmx`) as standard padded base64, at most 512 KiB decoded. The caller unzips a `.kmp`; PanGloss never reads one. Needs `id` and `version`; not with `layout` or `language`. Base, Shift and AltGr plain-key rules are read; deadkeys and multi-key sequences are skipped and counted in the answer's `kmx`.
    #[serde(default)]
    pub kmx: Option<String>,
    /// The keyboard's id (`sil_cameroon_qwerty`), for the table's `source` (`keyman:<id>@<version>`). Only with `kmx`. Not `id`, which is the request's correlation id.
    #[serde(default)]
    pub keyboard_id: Option<String>,
    /// The keyboard's version (`6.1.3`), for the table's `source`. Only with `kmx`.
    #[serde(default)]
    pub keyboard_version: Option<String>,
}

impl OpRequest for KeyboardCostTableRequest {
    fn validate(&self) -> Result<(), String> {
        for (field, value) in [
            ("layout", &self.layout),
            ("language", &self.language),
            ("keyboardId", &self.keyboard_id),
            ("keyboardVersion", &self.keyboard_version),
        ] {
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
        for (field, value) in [
            ("keyboardId", &self.keyboard_id),
            ("keyboardVersion", &self.keyboard_version),
        ] {
            if let Some(refusal) = value.as_deref().and_then(|t| name_refusal(field, t)) {
                return Err(refusal);
            }
        }
        if self.kmx.as_deref() == Some("") {
            return Err("\"kmx\" must not be empty".to_string());
        }
        let named = [&self.layout, &self.language, &self.kmx]
            .iter()
            .filter(|f| f.is_some())
            .count();
        if named > 1 {
            return Err(
                "\"layout\", \"language\" and \"kmx\" are exclusive: name one, or none for the US QWERTY default"
                    .to_string(),
            );
        }
        match (&self.kmx, &self.keyboard_id, &self.keyboard_version) {
            (Some(_), Some(_), Some(_)) | (None, None, None) => {}
            (Some(_), _, _) => {
                return Err("\"kmx\" needs both \"keyboardId\" and \"keyboardVersion\", which name the keyboard in the table's source".to_string())
            }
            (None, _, _) => return Err("\"keyboardId\" and \"keyboardVersion\" go with \"kmx\" only".to_string()),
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
    /// The request's `kmx`.
    Kmx,
    /// The request named none: US QWERTY.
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
    /// A `language` pick the map marks as a guess a person should confirm; always false for `layout`, `kmx` and the default.
    pub uncertain: bool,
    /// What was read from a `kmx`; absent for the other picks.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kmx: Option<KmxRecovery>,
}

/// What the `.kmx` reader recovered and left out.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct KmxRecovery {
    /// Keys (layer and ISO position) a rule of the file typed; keys with no rule type their US character and are not counted.
    pub keys_recovered: usize,
    /// Keys a rule targeted but none typed plainly (deadkey, context, several letters): left out of the table, not given a US letter.
    pub keys_not_recovered: usize,
    /// Layers with at least one recovered key (`base`, `shift`, `altgr`, `altgr-shift`).
    pub layers_recovered: Vec<String>,
    /// Layers no rule filled. Base and Shift still type their US characters; AltGr layers are empty.
    pub layers_not_recovered: Vec<String>,
    /// Rules that type a deadkey (slice 5 reads these), skipped.
    pub deadkey_rules: usize,
    /// Rules that need earlier keystrokes, skipped.
    pub context_rules: usize,
    /// Rules skipped for another reason: Caps Lock state, an unmodelled modifier, a key with no ISO position, a mnemonic rule, an output of several graphemes.
    pub other_skipped_rules: usize,
    /// One plain sentence per thing left out.
    pub notes: Vec<String>,
}

fn layer_name(layer: pg_keyboard::Layer) -> String {
    match layer {
        pg_keyboard::Layer::Base => "base",
        pg_keyboard::Layer::Shift => "shift",
        pg_keyboard::Layer::AltGr => "altgr",
        pg_keyboard::Layer::AltGrShift => "altgr-shift",
    }
    .to_string()
}

fn recovery(report: &pg_keyboard::KmxReport) -> KmxRecovery {
    let mut notes = Vec::new();
    if report.keys_recovered == 0 {
        notes.push("no plain key rule was read, so every key types its US character; the keyboard may be sequence-driven or mnemonic".to_string());
    }
    if report.deadkey_rules + report.context_rules > 0 {
        notes.push(format!(
            "{} deadkey and {} context rules (multi-key sequences) were skipped",
            report.deadkey_rules, report.context_rules
        ));
    }
    if report.keys_not_recovered > 0 {
        notes.push(format!(
            "{} keys had rules but none that types one letter, so they are left out of the table",
            report.keys_not_recovered
        ));
    }
    if report.other_skipped_rules > 0 {
        notes.push(format!(
            "{} other rules were skipped (Caps Lock state, unmodelled modifiers, keys with no ISO position, mnemonic rules, several-grapheme outputs)",
            report.other_skipped_rules
        ));
    }
    if !report.layers_not_recovered.is_empty() {
        notes.push(format!(
            "layers with no recovered key: {}",
            report
                .layers_not_recovered
                .iter()
                .map(|l| layer_name(*l))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    KmxRecovery {
        keys_recovered: report.keys_recovered,
        keys_not_recovered: report.keys_not_recovered,
        layers_recovered: report
            .layers_recovered
            .iter()
            .map(|l| layer_name(*l))
            .collect(),
        layers_not_recovered: report
            .layers_not_recovered
            .iter()
            .map(|l| layer_name(*l))
            .collect(),
        deadkey_rules: report.deadkey_rules,
        context_rules: report.context_rules,
        other_skipped_rules: report.other_skipped_rules,
        notes,
    }
}

fn kmx_refused(error: pg_keyboard::KmxError) -> ErrorBody {
    ErrorBody::new(ErrorCode::BadRequest, format!("\"kmx\": {error}")).with_field("field", "kmx")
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
    if let (Some(text), Some(id), Some(version)) = (
        &request.kmx,
        &request.keyboard_id,
        &request.keyboard_version,
    ) {
        let bytes = pg_keyboard::decode_base64(text).map_err(kmx_refused)?;
        return answer_kmx(&bytes, id, version);
    }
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
    let wire = wire(&table, &id)?;
    Ok(KeyboardCostTableAnswer {
        cost_table: wire,
        layout: layout.id,
        layout_name: layout.name,
        chosen_by,
        uncertain,
        kmx: None,
    })
}

/// The answer for a compiled keyboard's bytes; the serve op decodes `kmx` and calls this, the CLI reads the file and calls it.
pub fn answer_kmx(
    bytes: &[u8],
    id: &str,
    version: &str,
) -> Result<KeyboardCostTableAnswer, ErrorBody> {
    let keyboard = pg_keyboard::read_kmx(bytes, id, version).map_err(kmx_refused)?;
    let table = pg_keyboard::build_cost_table(&keyboard.layout);
    wire(&table, &keyboard.layout.id).map(|cost_table| KeyboardCostTableAnswer {
        cost_table,
        layout: keyboard.layout.id,
        layout_name: keyboard.layout.name,
        chosen_by: ChosenBy::Kmx,
        uncertain: false,
        kmx: Some(recovery(&keyboard.report)),
    })
}

/// Why a keyboard `id` or `version` cannot name a table source, or `None`.
pub fn name_refusal(field: &str, text: &str) -> Option<String> {
    if text.is_empty() {
        return Some(format!("\"{field}\" must not be empty"));
    }
    if text.chars().count() > MAX_NAME_CHARS {
        return Some(format!(
            "\"{field}\" must be at most {MAX_NAME_CHARS} characters"
        ));
    }
    text.chars()
        .any(|c| c.is_control() || c == '@')
        .then(|| format!("\"{field}\" must not hold control characters or @"))
}

fn wire(table: &pg_keyboard::CostTable, id: &str) -> Result<CostTableWire, ErrorBody> {
    serde_json::to_value(table)
        .and_then(serde_json::from_value::<CostTableWire>)
        .map_err(|e| {
            ErrorBody::new(
                ErrorCode::Internal,
                format!("the {id} table is not a costTable document: {e}"),
            )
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
        "request": KeyboardCostTableRequest::REQUEST_FIELDS,
        "answer": ANSWER_FIELDS,
        "errors": KeyboardCostTableRequest::ERROR_CODES,
        "tableFormat": {"schema": crate::cost_table::SCHEMA, "schemaVersion": crate::cost_table::SCHEMA_VERSION},
        "default": pg_keyboard::default_layout_id(),
        "layouts": layouts,
    })
}
