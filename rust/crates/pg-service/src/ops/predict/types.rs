//! Wire types, validation, `ServiceOp` registration, and `describe()` metadata for `predict`.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::bounds::Bounds;
use crate::cost_table::CostTableWire;
use crate::envelope::{AnswerBody, ErrorBody, OpRequest};
use crate::ops::ServiceOp;
use crate::session::Session;
use crate::StopReason;

const VERSION: u32 = 1;

pub const DEFAULT_MAX_CANDIDATES: usize = 20;
pub const CAP_MAX_CANDIDATES: usize = 200;
pub const DEFAULT_MAX_STEMS: usize = 32;
pub const CAP_MAX_STEMS: usize = 256;
pub const DEFAULT_MAX_SYNTHESIZED: usize = 64;
pub const CAP_MAX_SYNTHESIZED: usize = 512;

impl ServiceOp for PredictRequest {
    const NAME: &'static str = "predict";
    const PANIC_MESSAGE: &'static str = "predict panicked; see stderr";
    const REQUEST_FIELDS: &'static [&'static str] = &[
        "prefix",
        "root",
        "maxEdits",
        "maxCandidates",
        "maxStems",
        "maxSynthesized",
        "documentId",
        "suggestWeights",
        "includeSupplied",
        "includeMetadata",
        "includePrefixBranches",
        "preferredFrames",
        "preferredClasses",
        "costTable",
        "language",
        "grammarId",
        "maxWork",
        "wordTimeoutMs",
        "maxMemMib",
    ];
    const ERROR_CODES: &'static [&'static str] = &["bad_request", "internal"];

    fn describe() -> Option<Value> {
        Some(describe())
    }

    fn dispatch(
        self,
        session: &Session,
        bounds: &Bounds,
    ) -> Result<(usize, AnswerBody), ErrorBody> {
        let slot = session.resolve_grammar(self.language.as_deref(), self.grammar_id.as_deref())?;
        super::run_slot(session, slot, &self, bounds)
            .map(|body| (slot, AnswerBody::Predict(Box::new(body))))
    }
}

fn default_true() -> bool {
    true
}

/// Optional constraint selecting one official grammar root or one active `pgl_...` supplied root.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PredictRootRef {
    /// Official grammar `LexEntry` GUID (or authored id / xml key).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry_guid: Option<String>,
    /// Official grammar MSA GUID constraining which sense/MSA of `entryGuid` to synthesize.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub msa_guid: Option<String>,
    /// Active supplied root id (`pgl_...`) from `lexicon`. Exclusive with `entryGuid`/`msaGuid`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supplied_entry: Option<String>,
}

/// Caller-supplied priority affix frame tried ahead of static `Shape` `top_class_seqs`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PreferredFrame {
    /// Optional `sig_...` stem class limiting where this frame applies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stem_class: Option<String>,
    /// Ordered affix identifiers (morpheme `xml_key` or `ruleId`) in surface left-to-right order.
    pub affix_ids: Vec<String>,
}

/// Optional Layer-1 `[frequency]` weight overrides for `predict`; absent fields keep the session weights.
#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SuggestWeightsOverride {
    /// Cost of one nat of shape-model surprise, in edit units (`0..=10`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub units_per_nat: Option<f64>,
    /// Blend weight in `0..=1` for open-document shape counts vs static training.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document_weight: Option<f64>,
    /// Bonus weight per `ln(1 + ln(1 + count))` for static attested word counts (`0..=100`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attested_word_weight: Option<f64>,
    /// Bonus weight per `ln(1 + count)` for open-document surface word counts (`0..=100`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub doc_word_weight: Option<f64>,
}

/// A read-only `predict` request: complete a typed `prefix`, generate a single-root paradigm for `root`, or both.
#[derive(Debug, Clone, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PredictRequest {
    /// Typed word prefix (NFC on wire; NFD internally). Optional when `root` is supplied.
    #[serde(default)]
    pub prefix: Option<String>,
    /// Optional single-root constraint (official grammar entry or active `pgl_...` supplied root).
    #[serde(default)]
    pub root: Option<PredictRootRef>,
    /// Maximum edit distance (`0` or `1`). Values `> 1` return `bad_request` (`reason: "unsupported_max_edits"`).
    #[serde(default)]
    pub max_edits: u8,
    /// Maximum candidates to return (default `20`, cap `200`).
    #[serde(default)]
    pub max_candidates: Option<usize>,
    /// Maximum matched stems to expand (default `32`, cap `256`).
    #[serde(default)]
    pub max_stems: Option<usize>,
    /// Maximum `(stem, affix_seq)` realizations to synthesize (default `64`, cap `512`).
    #[serde(default)]
    pub max_synthesized: Option<usize>,
    /// Optional open `documentStats` document id (reads surface word counts even when `maxChecks: 0`).
    #[serde(default)]
    pub document_id: Option<String>,
    /// Optional Layer-1 `[frequency]` weight overrides.
    #[serde(default)]
    pub suggest_weights: Option<SuggestWeightsOverride>,
    /// Include active `pgl_...` supplied roots (default `true`).
    #[serde(default = "default_true")]
    pub include_supplied: bool,
    /// Populate `root`, `affixes`, `alternativeReadings`, and `counts` on candidates (default `true`).
    #[serde(default = "default_true")]
    pub include_metadata: bool,
    /// Emit `prefixBranches` for active legal prefix chains (default `true`).
    #[serde(default = "default_true")]
    pub include_prefix_branches: bool,
    /// Caller-supplied priority affix frames tried ahead of static `Shape` `top_class_seqs`.
    #[serde(default)]
    pub preferred_frames: Option<Vec<PreferredFrame>>,
    /// Caller-supplied priority `sig_...` stem classes boosted ahead of static ordering.
    #[serde(default)]
    pub preferred_classes: Option<Vec<String>>,
    /// Optional `pangloss.costTable/1` document weighting edit-1 prefix steps when `maxEdits: 1`.
    #[serde(default)]
    pub cost_table: Option<Box<CostTableWire>>,
    /// Target grammar by language tag (ASCII case-insensitive). Exclusive with `grammarId`.
    #[serde(default)]
    pub language: Option<String>,
    /// Target grammar by `ready.grammars[].grammarId` (exact). Exclusive with `language`.
    #[serde(default)]
    pub grammar_id: Option<String>,
}

impl OpRequest for PredictRequest {
    fn validate(&self) -> Result<(), String> {
        let has_prefix = self.prefix.as_deref().is_some_and(|p| !p.is_empty());
        let has_root = self.root.is_some();
        if !has_prefix && !has_root {
            return Err("either non-empty \"prefix\" or \"root\" must be provided".into());
        }
        if let Some(root) = &self.root {
            let has_official = root.entry_guid.is_some() || root.msa_guid.is_some();
            let has_supplied = root.supplied_entry.is_some();
            if has_official && has_supplied {
                return Err(
                    "\"root.suppliedEntry\" cannot be combined with \"entryGuid\" or \"msaGuid\""
                        .into(),
                );
            }
            if !has_official && !has_supplied {
                return Err(
                    "\"root\" must name \"entryGuid\", \"msaGuid\", or \"suppliedEntry\"".into(),
                );
            }
            for (field, val) in [
                ("root.entryGuid", root.entry_guid.as_deref()),
                ("root.msaGuid", root.msa_guid.as_deref()),
                ("root.suppliedEntry", root.supplied_entry.as_deref()),
            ] {
                if val.is_some_and(|v| v.trim().is_empty()) {
                    return Err(format!("\"{field}\" must not be empty"));
                }
            }
        }
        if let Some(max_candidates) = self.max_candidates {
            if max_candidates == 0 || max_candidates > CAP_MAX_CANDIDATES {
                return Err(format!(
                    "\"maxCandidates\" must be an integer from 1 to {CAP_MAX_CANDIDATES}"
                ));
            }
        }
        if let Some(max_stems) = self.max_stems {
            if max_stems == 0 || max_stems > CAP_MAX_STEMS {
                return Err(format!(
                    "\"maxStems\" must be an integer from 1 to {CAP_MAX_STEMS}"
                ));
            }
        }
        if let Some(max_synthesized) = self.max_synthesized {
            if max_synthesized == 0 || max_synthesized > CAP_MAX_SYNTHESIZED {
                return Err(format!(
                    "\"maxSynthesized\" must be an integer from 1 to {CAP_MAX_SYNTHESIZED}"
                ));
            }
        }
        if let Some(doc_id) = &self.document_id {
            if doc_id.trim().is_empty() {
                return Err("\"documentId\" must not be empty".into());
            }
        }
        if let Some(table) = &self.cost_table {
            table.validate()?;
            if !table.confusables.is_empty() {
                return Err("\"costTable.confusables\" is not supported by predict".to_string());
            }
        }
        Ok(())
    }
}

/// Which Layer-1 signal sources participated in ranking this `predict` reply.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct PredictSources {
    pub training_shape: bool,
    pub word_counts: bool,
    pub document_words: bool,
}

/// One affix morpheme metadata record aligned with `batch --analyses` `{ id, slot, side }`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct PredictAffixMeta {
    pub id: String,
    pub rule_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub msa_guid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub msa_class: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slot: Option<String>,
    pub side: String,
    pub zone: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gloss: Option<String>,
}

/// One prefix-chain morpheme entry in `prefixBranches[]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct PredictBranchMorpheme {
    pub id: String,
    pub rule_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub msa_guid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub msa_class: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slot: Option<String>,
    pub side: String,
    pub zone: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gloss: Option<String>,
    pub forms: Vec<String>,
}

/// One legal prefix chain whose surface starts with or extends the typed `prefix`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct PredictPrefixBranch {
    pub morphemes: Vec<PredictBranchMorpheme>,
    pub surface_prefix: String,
    pub next_zones: Vec<String>,
}

/// Root metadata attached to a predicted candidate or alternative reading.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct PredictRootMeta {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry_guid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub msa_guid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supplied_entry: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stem_class: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pos: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inflection_class: Option<String>,
}

/// An additional distinct morphological reading that realizes the same surface `word`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct PredictAltReading {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root: Option<PredictRootMeta>,
    pub affixes: Vec<PredictAffixMeta>,
}

/// Layer-1 surface and optional root-level open-document counts for one candidate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct PredictCounts {
    pub training: u32,
    pub document: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub doc_root_count: Option<u32>,
}

/// Where a predicted candidate originated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum PredictSource {
    Grammar,
    Supplied,
    Attested,
}

/// How a predicted candidate matched the request prefix.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum PredictKind {
    Exact,
    Prefix,
    Edit,
}

/// One ranked wordform prediction.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct PredictCandidate {
    pub word: String,
    pub source: PredictSource,
    pub kind: PredictKind,
    pub edits: u8,
    pub cost_units: u64,
    pub verified: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root: Option<PredictRootMeta>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub affixes: Option<Vec<PredictAffixMeta>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alternative_readings: Option<Vec<PredictAltReading>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub counts: Option<PredictCounts>,
}

/// Execution counters for a `predict` call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct PredictStats {
    pub stems_matched: usize,
    pub synthesized: usize,
    pub attested_hits: usize,
}

/// The answer to `predict`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct PredictAnswer {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefix: Option<String>,
    pub complete: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_reason: Option<StopReason>,
    pub sources: PredictSources,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefix_branches: Option<Vec<PredictPrefixBranch>>,
    pub candidates: Vec<PredictCandidate>,
    pub stats: PredictStats,
}

/// `interfaces.serveOps.predict` for `pangloss --describe`.
pub fn describe() -> Value {
    json!({
        "version": VERSION,
        "serveOnly": true,
        "request": PredictRequest::REQUEST_FIELDS,
        "response": [
            "prefix",
            "complete",
            "stopReason",
            "sources",
            "prefixBranches",
            "candidates",
            "stats"
        ],
        "errors": PredictRequest::ERROR_CODES,
        "defaults": {
            "maxEdits": 0,
            "maxCandidates": DEFAULT_MAX_CANDIDATES,
            "maxStems": DEFAULT_MAX_STEMS,
            "maxSynthesized": DEFAULT_MAX_SYNTHESIZED,
            "includeSupplied": true,
            "includeMetadata": true,
            "includePrefixBranches": true
        },
        "caps": {
            "maxEdits": 1,
            "maxCandidates": CAP_MAX_CANDIDATES,
            "maxStems": CAP_MAX_STEMS,
            "maxSynthesized": CAP_MAX_SYNTHESIZED
        },
        "readOnly": true,
        "notes": "Read-only live prefix (maxEdits 0 or 1 with optional costTable) and single-root paradigm prediction backed by root tries, edge-affix prefix chains with precomputed prefix-pair coalescence, Training::Shape, TRNG word_counts, open-doc SurfaceWordCounts, and optional preferredFrames/preferredClasses."
    })
}
