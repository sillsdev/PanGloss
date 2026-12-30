//! Wire types and `describe()` payload for the read-only `constrain` serve op.

use pg_lexicon::CanonicalFeature;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::envelope::OpRequest;
use crate::ops::templates::{PosEntry, SlotZone};
use crate::StopReason;

pub(super) const VERSION: u32 = 1;

pub(super) const REQUEST_FIELDS: &[&str] = &[
    "root",
    "stemClass",
    "boundRoot",
    "morphemes",
    "order",
    "includeDerivation",
    "includeCompounding",
    "compact",
    "pruneDeadEnds",
    "language",
    "grammarId",
    "maxWork",
    "wordTimeoutMs",
    "maxMemMib",
];

pub(super) const ERROR_CODES: &[&str] = &["bad_request", "internal"];

pub(super) const REASONS: &[&str] = &[
    "conflicting_selector",
    "missing_selector",
    "unknown_entry",
    "unknown_msa",
    "unknown_supplied_root",
    "unknown_stem_class",
    "unknown_morpheme",
    "invalid_sequence",
];

fn default_true() -> bool {
    true
}

/// Traversal order for `morphemes` in a `constrain` request.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum ConstrainOrder {
    /// Innermost-first morphological rule application order (`root -> inner -> outer`).
    #[default]
    Firing,
    /// Left-to-right surface order (`prefixes -> root -> suffixes`).
    Surface,
}

/// Concrete starting root for `constrain`: either an official grammar entry or an active supplied root.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ConstrainRootRef {
    /// Official FieldWorks `LexEntry.Guid`. Exclusive with `suppliedEntry`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry_guid: Option<String>,
    /// Official FieldWorks stem `MoStemMsa.Guid` owned by `entryGuid`. Optional when the entry has one stem MSA.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub msa_guid: Option<String>,
    /// Active runtime-supplied root entry id (`pgl_...`). Exclusive with `entryGuid` and `msaGuid`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supplied_entry: Option<String>,
}

/// One affix or compounding rule step in `constrain.morphemes`.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ConstrainMorphemeRef {
    /// Rule key matching `templates` and `rulesFired`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rule_id: Option<String>,
    /// Optional FieldWorks `LexEntry.Guid` (cross-checked when `ruleId` is also supplied).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry_guid: Option<String>,
    /// Optional FieldWorks MSA GUID (cross-checked when `ruleId` is also supplied).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub msa_guid: Option<String>,
}

/// A `constrain` request: query morphosyntactically legal next slots and rules from a starting root or class and optional partial morpheme sequence.
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ConstrainRequest {
    /// Starting official entry or active `pgl_...` supplied root. Exclusive with `stemClass`.
    #[serde(default)]
    pub root: Option<ConstrainRootRef>,
    /// Abstract stem class signature (`sig_...`). Exclusive with `root`.
    #[serde(default)]
    pub stem_class: Option<String>,
    /// Treat a `stemClass` selector as a bound root (matches official bound allomorphs; rejected with `root` or without `stemClass`).
    #[serde(default)]
    pub bound_root: bool,
    /// Partial morpheme sequence already chosen, interpreted in `order`.
    #[serde(default)]
    pub morphemes: Vec<ConstrainMorphemeRef>,
    /// Order in which `morphemes` are supplied (`"firing"` default, or `"surface"`).
    #[serde(default)]
    pub order: ConstrainOrder,
    /// Include derivational and non-template affix rules (default `true`).
    #[serde(default = "default_true")]
    pub include_derivation: bool,
    /// Include compounding rules (default `true`).
    #[serde(default = "default_true")]
    pub include_compounding: bool,
    /// Omit `forms`, `gloss`, `features`, and `senseGuid` from `nextMorphemes[]` and skip computing them (default `false`).
    #[serde(default)]
    pub compact: bool,
    /// Filter out next-morpheme transitions that cannot reach a terminal state within the bounded lookahead budget (default `false`).
    #[serde(default)]
    pub prune_dead_ends: bool,
    /// Target grammar by language tag (ASCII case-insensitive). Exclusive with `grammarId`. Required when the session holds more than one grammar.
    #[serde(default)]
    pub language: Option<String>,
    /// Target grammar by `ready.grammars[].grammarId` (exact). Exclusive with `language`. Required when the session holds more than one grammar.
    #[serde(default)]
    pub grammar_id: Option<String>,
}

impl Default for ConstrainRequest {
    fn default() -> Self {
        Self {
            root: None,
            stem_class: None,
            bound_root: false,
            morphemes: Vec::new(),
            order: ConstrainOrder::Firing,
            include_derivation: true,
            include_compounding: true,
            compact: false,
            prune_dead_ends: false,
            language: None,
            grammar_id: None,
        }
    }
}

impl OpRequest for ConstrainRequest {
    fn validate(&self) -> Result<(), String> {
        Ok(())
    }
}

/// Kind of continuation rule emitted by `constrain`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum ConstrainMorphemeKind {
    Affix,
    Compound,
}

/// Which side of a compound rule holds the non-head constituent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum CompoundNonHeadSide {
    Left,
    Right,
}

/// One reachable template slot at the current state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct ConstrainSlotEntry {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub zone: SlotZone,
    pub optional: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub template_guid: Option<String>,
}

/// One legal next affix or compounding rule at the current state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct ConstrainMorphemeEntry {
    pub kind: ConstrainMorphemeKind,
    pub rule_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry_guid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sense_guid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub msa_guid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub msa_class: Option<String>,
    pub zone: SlotZone,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slot_guid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slot: Option<String>,
    /// Position kind aligned with `templates` and `batch --analyses` (`"prefix"`, `"suffix"`, `"infix"`, `"circumfix"`, or `"affix"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub side: Option<String>,
    /// Present unless `compact: true`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forms: Option<Vec<String>>,
    /// Present unless `compact: true` or empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gloss: Option<String>,
    /// Present unless `compact: true`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub features: Option<Vec<CanonicalFeature>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stratum: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub out_pos: Option<PosEntry>,
    /// Required part of speech for a compound rule's non-head constituent, when declared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub non_head_pos: Option<PosEntry>,
    /// Side of a compound rule holding the non-head constituent (`"left"` or `"right"`), when unambiguous.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub non_head_side: Option<CompoundNonHeadSide>,
}

/// The answer to `constrain`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct ConstrainAnswer {
    /// Always `false`: `constrain` checks morphosyntactic and template legality without running phonology.
    pub phonology_checked: bool,
    /// `true` when the supplied `morphemes` sequence is morphosyntactically legal from the starting state.
    pub valid: bool,
    /// `true` when the word may legally terminate here with no further morphemes.
    pub can_end: bool,
    /// Present in `surface` mode before a root or `stemClass` is fixed; `true` when a stem may follow the prefix chain.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub can_take_root: Option<bool>,
    /// Present in `surface` mode when no root/`stemClass` is fixed and `canTakeRoot` is `true`: sorted `sig_...` classes compatible with the prefix chain.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compatible_stem_classes: Option<Vec<String>>,
    /// Deterministic 16-char lowercase hex FNV-1a 64-bit hash over the canonicalized state set; present when `valid` is `true` and complete.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_pos: Option<PosEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stem_class: Option<String>,
    pub next_slots: Vec<ConstrainSlotEntry>,
    pub next_morphemes: Vec<ConstrainMorphemeEntry>,
    pub complete: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_reason: Option<StopReason>,
}

/// The `interfaces.serveOps.constrain` capability object.
pub fn describe() -> Value {
    json!({
        "version": VERSION,
        "readOnly": true,
        "serveOnly": true,
        "request": REQUEST_FIELDS,
        "errors": ERROR_CODES,
        "reasons": REASONS,
        "orders": ["firing", "surface"],
        "answer": [
            "phonologyChecked",
            "valid",
            "canEnd",
            "canTakeRoot",
            "compatibleStemClasses",
            "stateHash",
            "currentPos",
            "stemClass",
            "nextSlots",
            "nextMorphemes",
            "complete",
            "stopReason",
        ],
        "slotFields": ["guid", "name", "zone", "optional", "templateGuid"],
        "slotZones": ["prefix", "suffix", "unspecified"],
        "morphemeKinds": ["affix", "compound"],
        "compoundNonHeadSides": ["left", "right"],
        "morphemeFields": [
            "kind",
            "ruleId",
            "entryGuid",
            "senseGuid",
            "msaGuid",
            "msaClass",
            "zone",
            "slotGuid",
            "slot",
            "side",
            "forms",
            "gloss",
            "features",
            "stratum",
            "outPos",
            "nonHeadPos",
            "nonHeadSide",
        ],
        "sides": ["prefix", "suffix", "infix", "circumfix", "affix"],
        "stopReasons": StopReason::codes(&[StopReason::WorkLimit, StopReason::Deadline, StopReason::Cancelled]),
    })
}
