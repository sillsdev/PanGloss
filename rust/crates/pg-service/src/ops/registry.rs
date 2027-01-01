//! Declarative registry of every service op: one [`ServiceOp`] impl per request struct and one
//! `define_service_ops!` table that derives [`Op`], [`AnswerBody`], [`Op::NAMES`], dispatch,
//! panic messages, work ceilings, and `describe_all()`.

use serde_json::{Map, Value};

use crate::bounds::Bounds;
use crate::envelope::{ErrorBody, OpRequest};
use crate::session::Session;

/// One service op's single source of truth: wire tag, metadata, `describe()` entry, and dispatch.
///
/// Each op's request struct implements this trait once. `define_service_ops!` below collects every
/// enabled op into [`Op`], [`AnswerBody`], [`Op::NAMES`], request decoding, `Op::dispatch`, and
/// [`describe_all`].
pub trait ServiceOp: OpRequest {
    /// The wire `op` tag (e.g. `"parse"`, `"lexiconSearch"`).
    const NAME: &'static str;
    /// The `internal` error message reported when this op panics.
    const PANIC_MESSAGE: &'static str;
    /// Optional per-request work-step ceiling; `None` defers to the session ceiling.
    const WORK_CEILING: Option<u64> = None;
    /// The op's request fields in declared wire order.
    ///
    /// Structural parity with `schemars::JsonSchema` is verified once for every registered op
    /// under `#[cfg(feature = "schema")]`, so that the structural check costs a shipped build nothing.
    const REQUEST_FIELDS: &'static [&'static str];
    /// The wire error codes this op declares.
    const ERROR_CODES: &'static [&'static str];

    /// Builds this op's `interfaces.serveOps.<name>` JSON object for `pangloss --describe`.
    /// Transport-internal ops omitted from `serveOps` (such as `cancel`) return `None`.
    fn describe() -> Option<Value> {
        None
    }

    /// Executes this op inside [`crate::handle_framed`]'s panic-catching bounded runner.
    /// Returns `(grammar_slot_index, AnswerBody)`.
    fn dispatch(self, session: &Session, bounds: &Bounds)
        -> Result<(usize, AnswerBody), ErrorBody>;
}

/// Deserializes and validates one op's request fields from the envelope object.
fn read<T: OpRequest>(fields: Value) -> Result<T, String> {
    let request: T =
        serde_path_to_error::deserialize(fields).map_err(|e| crate::envelope::field_message(&e))?;
    request.validate()?;
    Ok(request)
}

macro_rules! define_service_ops {
    ($(
        $(#[$meta:meta])*
        $variant:ident($request:ty) -> $answer:ty,
    )*) => {
        /// The ops, tagged by `op`.
        #[derive(Debug, Clone)]
        #[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
        #[cfg_attr(feature = "schema", serde(tag = "op", rename_all = "camelCase"))]
        pub enum Op {
            $(
                $(#[$meta])*
                $variant($request),
            )*
        }

        /// The op's result, tagged by `op`.
        #[derive(Debug, Clone, serde::Serialize)]
        #[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
        #[serde(tag = "op", rename_all = "camelCase")]
        pub enum AnswerBody {
            $(
                $(#[$meta])*
                $variant($answer),
            )*
        }

        impl Op {
            /// The `op` tag of every variant this build has, which is `ready.capabilities` from this crate. A test checks it against the schema.
            pub const NAMES: &'static [&'static str] = &[
                $(
                    $(#[$meta])*
                    <$request as ServiceOp>::NAME,
                )*
            ];

            /// What an `internal` error says when this op panics.
            pub(crate) fn panic_message(&self) -> &'static str {
                match self {
                    $(
                        $(#[$meta])*
                        Self::$variant(_) => <$request as ServiceOp>::PANIC_MESSAGE,
                    )*
                }
            }

            /// The most work steps a request's `limits.workSteps` may name for this op; `None` is no ceiling beyond the session's.
            pub(crate) fn work_ceiling(&self) -> Option<u64> {
                match self {
                    $(
                        $(#[$meta])*
                        Self::$variant(_) => <$request as ServiceOp>::WORK_CEILING,
                    )*
                }
            }

            /// Reads one op's fields; `Err` is the `bad_request` message.
            pub(crate) fn from_fields(name: &str, fields: Value) -> Result<Self, String> {
                match name {
                    $(
                        $(#[$meta])*
                        <$request as ServiceOp>::NAME => Ok(Self::$variant(read::<$request>(fields)?)),
                    )*
                    other => unreachable!("{other} is not in Op::NAMES"),
                }
            }

            /// Runs the op inside [`crate::handle_framed`]'s panic-catching bounded runner.
            pub(crate) fn dispatch(
                self,
                session: &Session,
                bounds: &Bounds,
            ) -> Result<(usize, AnswerBody), ErrorBody> {
                match self {
                    $(
                        $(#[$meta])*
                        Self::$variant(request) => request.dispatch(session, bounds),
                    )*
                }
            }
        }

        /// Builds the `interfaces.serveOps` map for every op enabled in this build.
        pub fn describe_all() -> Map<String, Value> {
            let mut ops = Map::new();
            $(
                $(#[$meta])*
                if let Some(doc) = <$request as ServiceOp>::describe() {
                    ops.insert(<$request as ServiceOp>::NAME.to_string(), doc);
                }
            )*
            ops
        }

        #[cfg(all(test, feature = "schema"))]
        pub(crate) fn registered_schema_entries() -> Vec<OpSchemaEntry> {
            vec![
                $(
                    $(#[$meta])*
                    OpSchemaEntry {
                        name: <$request as ServiceOp>::NAME,
                        request_fields: <$request as ServiceOp>::REQUEST_FIELDS,
                        error_codes: <$request as ServiceOp>::ERROR_CODES,
                        schema_fields: schema_properties::<$request>(),
                        describe: <$request as ServiceOp>::describe(),
                    },
                )*
            ]
        }
    };
}

define_service_ops! {
    Parse(crate::ops::parse::ParseRequest) -> crate::ops::parse::ParseReply,
    Generate(crate::ops::generate::GenerateRequest) -> crate::ops::generate::GenerateReply,
    Inventory(crate::ops::inventory::InventoryRequest) -> crate::ops::inventory::InventoryAnswer,
    Match(crate::ops::match_::MatchRequest) -> crate::ops::match_::MatchAnswer,
    Effects(crate::ops::effects::EffectsRequest) -> crate::ops::effects::EffectsAnswer,
    Segment(crate::ops::segment::SegmentRequest) -> crate::ops::segment::SegmentAnswer,
    Find(crate::ops::find::FindRequest) -> crate::ops::find::FindAnswer,
    Check(crate::ops::check::CheckRequest) -> crate::ops::check::CheckAnswer,
    Classify(crate::ops::classify::ClassifyRequest) -> crate::ops::classify::ClassifyAnswer,
    ClassifyDelta(crate::ops::classify::ClassifyDeltaRequest) -> Box<crate::ops::classify::ClassifyDeltaAnswer>,
    Intake(crate::ops::intake::IntakeRequest) -> crate::ops::intake::IntakeAnswer,
    Suggest(crate::ops::suggest::SuggestRequest) -> crate::ops::suggest::SuggestAnswer,
    Predict(crate::ops::predict::PredictRequest) -> Box<crate::ops::predict::PredictAnswer>,
    Templates(crate::ops::templates::TemplatesRequest) -> crate::ops::templates::TemplatesReply,
    Constrain(crate::ops::constrain::ConstrainRequest) -> crate::ops::constrain::ConstrainAnswer,
    ConstrainBatch(crate::ops::constrain::ConstrainBatchRequest) -> crate::ops::constrain::ConstrainBatchAnswer,
    Stems(crate::ops::stems::StemsRequest) -> crate::ops::stems::StemsBody,
    Lexicon(crate::ops::lexicon::LexiconRequest) -> crate::ops::lexicon::LexiconAnswer,
    LexiconEntry(crate::ops::lexicon_entry::LexiconEntryRequest) -> Box<crate::ops::lexicon_entry::LexiconEntryAnswer>,
    LexiconSearch(crate::ops::lexicon_search::LexiconSearchRequest) -> Box<crate::ops::lexicon_search::LexiconSearchAnswer>,
    LexiconSuppliedRoots(crate::ops::lexicon_supplied_roots::LexiconSuppliedRootsRequest) -> crate::ops::lexicon_supplied_roots::LexiconSuppliedRootsAnswer,
    WordLists(crate::ops::word_lists::WordListsRequest) -> crate::ops::word_lists::WordListsAnswer,
    WordStates(crate::ops::word_states::WordStatesRequest) -> Box<crate::ops::word_states::WordStatesAnswer>,
    TextPolicy(crate::ops::text_policy::TextPolicyRequest) -> Box<crate::ops::text_policy::TextPolicyAnswer>,
    MorphemeStats(crate::ops::morpheme_stats::MorphemeStatsRequest) -> crate::ops::morpheme_stats::MorphemeStatsAnswer,
    DocumentStats(crate::ops::document_stats::DocumentStatsRequest) -> Box<crate::ops::document_stats::DocumentStatsAnswer>,
    ClassificationMatrix(crate::ops::classification::ClassificationMatrixRequest) -> Box<crate::ops::classification::ClassificationMatrixAnswer>,
    ClassificationGuide(crate::ops::classification::ClassificationGuideRequest) -> Box<crate::ops::classification::ClassificationGuideAnswer>,
    Cancel(crate::envelope::CancelRequest) -> crate::envelope::CancelAnswer,
    #[cfg(not(target_arch = "wasm32"))]
    Screen(crate::ops::screen::ScreenRequest) -> crate::ops::screen::ScreenAnswer,
    #[cfg(not(target_arch = "wasm32"))]
    ExportFwmd(crate::ops::export_fwmd::ExportFwmdRequest) -> crate::ops::export_fwmd::ExportFwmdAnswer,
    QueryWords(crate::ops::query_words::QueryWordsRequest) -> Box<crate::ops::query_words::QueryWordsAnswer>,
    #[cfg(feature = "keyboard")]
    KeyboardCostTable(crate::ops::keyboard::KeyboardCostTableRequest) -> Box<crate::ops::keyboard::KeyboardCostTableAnswer>,
}

#[cfg(all(test, feature = "schema"))]
pub(crate) struct OpSchemaEntry {
    name: &'static str,
    request_fields: &'static [&'static str],
    error_codes: &'static [&'static str],
    schema_fields: Vec<String>,
    describe: Option<Value>,
}

#[cfg(all(test, feature = "schema"))]
fn schema_properties<T: schemars::JsonSchema>() -> Vec<String> {
    let schema = serde_json::to_value(schemars::schema_for!(T)).unwrap();
    let mut fields: Vec<String> = schema["properties"]
        .as_object()
        .map(|p| p.keys().cloned().collect())
        .unwrap_or_default();
    fields.sort_unstable();
    fields
}

#[cfg(all(test, feature = "schema"))]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::envelope::ErrorCode;

    const ENVELOPE_BOUNDS: [&str; 3] = ["maxWork", "wordTimeoutMs", "maxMemMib"];
    const ENVELOPE_HEAD: [&str; 2] = ["id", "op"];

    fn without<'a>(fields: impl IntoIterator<Item = &'a str>, drop: &[&str]) -> Vec<String> {
        let mut out: Vec<String> = fields
            .into_iter()
            .filter(|name| !drop.contains(name))
            .map(str::to_string)
            .collect();
        out.sort_unstable();
        out
    }

    #[test]
    fn every_registered_op_matches_its_request_schema_and_describe() {
        let error_schema = serde_json::to_value(schemars::schema_for!(ErrorCode)).unwrap();
        let valid_errors: BTreeSet<&str> = error_schema["enum"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .map(|v| v.as_str().expect("error code is a string"))
                    .collect()
            })
            .or_else(|| {
                error_schema["oneOf"].as_array().map(|arr| {
                    arr.iter()
                        .map(|v| v["const"].as_str().expect("error code variant has const"))
                        .collect()
                })
            })
            .expect("ErrorCode schema is a string enum or oneOf");

        let entries = registered_schema_entries();
        let mut names = BTreeSet::new();
        for entry in &entries {
            assert!(names.insert(entry.name), "duplicate op name {}", entry.name);
            let declared = without(entry.request_fields.iter().copied(), &ENVELOPE_BOUNDS);
            assert_eq!(
                entry.schema_fields, declared,
                "op `{}` REQUEST_FIELDS disagrees with its Request JsonSchema",
                entry.name
            );
            for code in entry.error_codes {
                assert!(
                    valid_errors.contains(code),
                    "op `{}` declares unknown error code `{code}`",
                    entry.name
                );
            }
            if let Some(desc) = &entry.describe {
                if let Some(arr) = desc.get("request").and_then(Value::as_array) {
                    let mut described = without(
                        arr.iter().map(|v| v.as_str().expect("request field name")),
                        &ENVELOPE_BOUNDS,
                    );
                    if entry.name == "parse" {
                        described.retain(|f| !ENVELOPE_HEAD.contains(&f.as_str()));
                    }
                    assert_eq!(
                        described, declared,
                        "op `{}` describe().request disagrees with REQUEST_FIELDS",
                        entry.name
                    );
                } else {
                    panic!("op `{}` describe() is missing `request` array", entry.name);
                }
                if let Some(obj) = desc.get("requestFields").and_then(Value::as_object) {
                    let described = without(obj.keys().map(String::as_str), &ENVELOPE_BOUNDS);
                    for field in &described {
                        assert!(
                            declared.contains(field),
                            "op `{}` describe().requestFields names unknown field `{field}`",
                            entry.name
                        );
                    }
                }
                // `parse` still carries its legacy describe shape outside this registry cleanup.
                if entry.name != "parse" {
                    assert!(
                        desc.get("version").and_then(Value::as_u64).is_some(),
                        "op `{}` describe() is missing integer `version`",
                        entry.name
                    );
                    assert!(
                        desc.get("readOnly").and_then(Value::as_bool).is_some(),
                        "op `{}` describe() is missing boolean `readOnly`",
                        entry.name
                    );
                    let errs = desc
                        .get("errors")
                        .and_then(Value::as_array)
                        .unwrap_or_else(|| {
                            panic!("op `{}` describe() is missing `errors` array", entry.name)
                        });
                    let described_errs: Vec<&str> = errs
                        .iter()
                        .map(|v| v.as_str().expect("error code string"))
                        .collect();
                    assert_eq!(
                        described_errs, entry.error_codes,
                        "op `{}` describe().errors disagrees with ERROR_CODES",
                        entry.name
                    );
                }
                if let Some(errs) = desc.get("errorCodes").and_then(Value::as_array) {
                    let described_errs: Vec<&str> = errs
                        .iter()
                        .map(|v| v.as_str().expect("error code string"))
                        .collect();
                    assert_eq!(
                        described_errs, entry.error_codes,
                        "op `{}` describe().errorCodes disagrees with ERROR_CODES",
                        entry.name
                    );
                }
            }
        }

        let described = describe_all();
        assert!(!described.contains_key("cancel"));
        let expected_described = entries.iter().filter(|e| e.describe.is_some()).count();
        assert_eq!(described.len(), expected_described);
    }
}
