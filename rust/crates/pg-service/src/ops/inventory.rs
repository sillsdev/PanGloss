//! `inventory`: lists the loaded grammar's natural classes and phonological features, so a host can offer the names `match` accepts. Wire shape: `docs/formats/serve-protocol.md`.

use pg_grammar::featsys::FlatIndex;
use pg_grammar::model::{NatClassId, NaturalClassKind};
use pg_rules::pattern_text::class_token;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::time::Instant;

use crate::envelope::{ErrorBody, OpRequest};
use crate::ops::budget::request_budget;
use crate::session::Session;

const VERSION: u32 = 1;
const REQUEST_FIELDS: [&str; 2] = ["maxWork", "wordTimeoutMs"];
const ERROR_CODES: [&str; 2] = ["bad_request", "internal"];
const STOP_REASONS: [&str; 2] = ["work_limit", "deadline"];
const CLASS_KINDS: [&str; 2] = ["segment", "feature"];

/// An `inventory` request: the work bounds, nothing else.
#[derive(Debug, Clone, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct InventoryRequest {
    /// Matcher work units, one per class and per feature value listed; lowers the server's cap for this request.
    #[serde(default)]
    pub max_work: Option<u64>,
    /// Wall-clock deadline in milliseconds; 0 takes the server's.
    #[serde(default)]
    pub word_timeout_ms: Option<u64>,
}

impl OpRequest for InventoryRequest {
    fn validate(&self) -> Result<(), String> {
        Ok(())
    }
}

/// Why a listing stopped early.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum InventoryStop {
    WorkLimit,
    Deadline,
}

/// What a natural class lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum ClassKind {
    Segment,
    Feature,
}

/// One natural class.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct ClassEntry {
    /// The text between the brackets of `[token]` in a match pattern: the class name, else its XML id when the name is
    /// empty, repeated by an earlier class, or not writable in brackets; `null` when neither spelling reaches the class.
    pub token: Option<String>,
    pub name: Option<String>,
    pub full_name: Option<String>,
    pub id: Option<String>,
    pub kind: ClassKind,
}

/// One phonological feature.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct FeatureEntry {
    pub name: String,
    pub id: String,
    pub values: Vec<String>,
}

/// The answer to `inventory`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct InventoryAnswer {
    pub complete: bool,
    pub stop_reason: Option<InventoryStop>,
    pub classes: Vec<ClassEntry>,
    pub features: Vec<FeatureEntry>,
}

/// The `interfaces.serveOps.inventory` capability object; derived from the same constants the handler uses.
pub fn describe() -> Value {
    json!({
        "version": VERSION,
        "readOnly": true,
        "request": REQUEST_FIELDS,
        "errors": ERROR_CODES,
        "stopReasons": STOP_REASONS,
        "classKinds": CLASS_KINDS,
        "classFields": ["token", "name", "fullName", "id", "kind"],
        "featureFields": ["name", "id", "values"],
        "classToken": "the text between the brackets of [token] in a match pattern: the class name, else its XML id when the name is empty, repeated by an earlier class, or not writable in brackets; null when neither spelling reaches the class",
        "work": "one unit per class and per feature value listed",
    })
}

/// Counts work units and checks the deadline; the op's own stand-in for the matcher's `WorkBudget`, since listing a table runs no matcher.
struct Meter {
    left: usize,
    deadline: Instant,
    stop: Option<InventoryStop>,
}

impl Meter {
    /// Spends `units`; false once a limit is hit, with the reason recorded.
    fn spend(&mut self, units: usize) -> bool {
        if self.stop.is_some() {
            return false;
        }
        if Instant::now() >= self.deadline {
            self.stop = Some(InventoryStop::Deadline);
            return false;
        }
        if units > self.left {
            self.stop = Some(InventoryStop::WorkLimit);
            return false;
        }
        self.left -= units;
        true
    }
}

/// Answers one `inventory` request.
pub(crate) fn run(
    session: &Session<'_>,
    request: &InventoryRequest,
) -> Result<InventoryAnswer, ErrorBody> {
    let g = session.grammar();
    let (max_work, timeout) =
        request_budget(request.max_work, request.word_timeout_ms, session.morpher())?;
    let mut meter = Meter {
        left: max_work,
        deadline: Instant::now() + timeout,
        stop: None,
    };

    let mut classes = Vec::new();
    for (i, class) in g.natural_classes.iter().enumerate() {
        if !meter.spend(1) {
            break;
        }
        let kind = match class.kind {
            NaturalClassKind::Segments(_) => ClassKind::Segment,
            NaturalClassKind::Feature(_) => ClassKind::Feature,
        };
        classes.push(ClassEntry {
            token: class_token(g, NatClassId(i as u32)),
            name: class.name.clone(),
            full_name: class.full_name.clone(),
            id: Some(class.xml_id.clone()),
            kind,
        });
    }

    let phon = &g.phon_features;
    let mut features = Vec::new();
    // The last feature is the engine's synthetic `Type` (segment or boundary), which no grammar authors and a pattern cannot name.
    for f in 0..phon.len().saturating_sub(1) {
        let flat = FlatIndex(f as u32);
        let count = phon.symbol_count(flat);
        if !meter.spend(1 + count) {
            break;
        }
        features.push(FeatureEntry {
            name: phon.feature_name(flat).to_string(),
            id: phon.feature_xml_id(flat).to_string(),
            values: (0..count as u32)
                .map(|v| phon.symbol_name(flat, v).to_string())
                .collect(),
        });
    }

    Ok(InventoryAnswer {
        complete: meter.stop.is_none(),
        stop_reason: meter.stop,
        classes,
        features,
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn describe_lists_the_request_fields_the_schema_has() {
        super::super::tests_support::assert_request_fields::<super::InventoryRequest>(
            &super::REQUEST_FIELDS,
        );
    }
}
