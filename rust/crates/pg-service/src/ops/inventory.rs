//! `inventory`: lists the loaded grammar's natural classes and phonological features, so a host can offer the names `match` accepts. Wire shape: `docs/formats/serve-protocol.md`.

use pg_grammar::featsys::FlatIndex;
use pg_grammar::model::{NatClassId, NaturalClassKind};
use pg_rules::pattern_text::class_token;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use web_time::Instant;

use crate::bounds::{Bounds, DEFAULT_MAX_WORK, DEFAULT_WORD_TIMEOUT_MS};
use crate::envelope::{ErrorBody, OpRequest};
use crate::ops::stems::StemClass;
use crate::session::Session;
use crate::stop::StopReason;

const VERSION: u32 = 1;
const REQUEST_FIELDS: [&str; 3] = ["maxWork", "wordTimeoutMs", "maxMemMib"];
const ERROR_CODES: [&str; 2] = ["bad_request", "internal"];
const STOP_REASONS: [StopReason; 3] = [
    StopReason::WorkLimit,
    StopReason::Deadline,
    StopReason::Cancelled,
];
const CLASS_KINDS: [&str; 2] = ["segment", "feature"];

/// An `inventory` request: it takes no fields of its own; the envelope's `limits` bound it.
#[derive(Debug, Clone, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct InventoryRequest {}

impl OpRequest for InventoryRequest {
    fn validate(&self) -> Result<(), String> {
        Ok(())
    }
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

/// At most this many skipped rules are listed in the `phonetic` block; `skippedTruncated` says when more exist.
const MAX_SKIPPED_LISTED: usize = 200;

/// How many pairs of each source the grammar states. Every source is always present, 0 included.
#[derive(Debug, Clone, Default, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct PhoneticPairCounts {
    pub rule: usize,
    pub geminate: usize,
    pub rule_deletion: usize,
    pub multigraph: usize,
}

/// A rewrite rule or subrule that gave no sound-alike pair.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct PhoneticSkippedRule {
    /// The authored rule name, else its id.
    pub rule: String,
    /// The subrule's index; absent when the whole rule is skipped.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subrule: Option<usize>,
    /// One of `describe` `suggest.phonetic.skipReasons`.
    pub reason: String,
    /// What the reason leaves out, as text; absent when the reason says it all.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// What the loaded grammar states for `suggest`'s phonetic tiers. A grammar with no pair has zero counts and an empty list, never an absent block.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct PhoneticReport {
    /// Pairs per source.
    pub pairs: PhoneticPairCounts,
    /// Compiled rules (or subrules) that gave no pair, with the reason, in grammar order, at most 200.
    pub skipped: Vec<PhoneticSkippedRule>,
    /// True when more than 200 skipped rules exist; the full list is in the facts file (`phonetic_skipped_rule`).
    pub skipped_truncated: bool,
}

impl PhoneticReport {
    fn of(session: &Session) -> Self {
        use pg_rules::phonetic_pairs::PairSource;
        let found = session.phonetic_pairs();
        let skipped_truncated = found.skipped.len() > MAX_SKIPPED_LISTED;
        Self {
            pairs: PhoneticPairCounts {
                rule: found.count(PairSource::Rule),
                geminate: found.count(PairSource::Geminate),
                rule_deletion: found.count(PairSource::RuleDeletion),
                multigraph: found.count(PairSource::Multigraph),
            },
            skipped: found
                .skipped
                .iter()
                .take(MAX_SKIPPED_LISTED)
                .map(|s| PhoneticSkippedRule {
                    rule: s.rule.clone(),
                    subrule: s.subrule,
                    reason: s.reason.code().to_string(),
                    detail: s.reason.detail(),
                })
                .collect(),
            skipped_truncated,
        }
    }
}

/// The answer to `inventory`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct InventoryAnswer {
    pub complete: bool,
    pub stop_reason: Option<StopReason>,
    pub classes: Vec<ClassEntry>,
    pub features: Vec<FeatureEntry>,
    /// The classes an added stem can be stored in, the `class` of a `stems` choice, by the same ids. Absent when the grammar cannot hold added stems (`stems` answers `lexicon_unavailable` for it).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stem_classes: Option<Vec<StemClass>>,
    /// The sound-alike pairs the grammar states, for `suggest`'s phonetic tiers. Always present.
    pub phonetic: PhoneticReport,
}

/// The `interfaces.serveOps.inventory` capability object; derived from the same constants the handler uses.
pub fn describe() -> Value {
    json!({
        "version": VERSION,
        "readOnly": true,
        "request": REQUEST_FIELDS,
        "errors": ERROR_CODES,
        "stopReasons": StopReason::codes(&STOP_REASONS),
        "classKinds": CLASS_KINDS,
        "classFields": ["token", "name", "fullName", "id", "kind"],
        "featureFields": ["name", "id", "values"],
        "answer": ["complete", "stopReason", "classes", "features", "stemClasses", "phonetic"],
        "phoneticFields": ["pairs", "skipped", "skippedTruncated"],
        "phoneticMaxSkipped": MAX_SKIPPED_LISTED,
        "stemClassFields": ["id", "pos", "features", "mpr", "canonicalEncoding", "entryCount", "properNoun"],
        "classToken": "the text between the brackets of [token] in a match pattern: the class name, else its XML id when the name is empty, repeated by an earlier class, or not writable in brackets; null when neither spelling reaches the class",
        "work": "one unit per class, per feature value and per stem class listed",
    })
}

/// Counts work units and checks the deadline; the op's own stand-in for the matcher's `WorkBudget`, since listing a table runs no matcher.
struct Meter<'a> {
    left: usize,
    deadline: Instant,
    bounds: &'a Bounds,
    stop: Option<StopReason>,
}

impl Meter<'_> {
    /// Spends `units`; false once a limit is hit, with the reason recorded.
    fn spend(&mut self, units: usize) -> bool {
        if self.stop.is_some() {
            return false;
        }
        if self.bounds.is_cancelled() {
            self.stop = Some(StopReason::Cancelled);
            return false;
        }
        if Instant::now() >= self.deadline {
            self.stop = Some(StopReason::Deadline);
            return false;
        }
        if units > self.left {
            self.stop = Some(StopReason::WorkLimit);
            return false;
        }
        self.left -= units;
        true
    }
}

/// Answers one `inventory` request.
pub(crate) fn run(
    session: &Session,
    _request: &InventoryRequest,
    bounds: &Bounds,
) -> Result<InventoryAnswer, ErrorBody> {
    let g = session.grammar();
    let mut meter = Meter {
        left: bounds.work_or(DEFAULT_MAX_WORK),
        deadline: Instant::now() + bounds.time_or(DEFAULT_WORD_TIMEOUT_MS),
        bounds,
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

    // The same catalog `stems` reads, so a choice's class id is always listed here.
    let stem_classes = session.lexicon().ok().map(|lexicon| {
        let mut listed = Vec::new();
        for signature in lexicon.catalog().signatures() {
            if !meter.spend(1) {
                break;
            }
            listed.push(StemClass::new(g, signature.clone()));
        }
        listed
    });

    Ok(InventoryAnswer {
        complete: meter.stop.is_none(),
        stop_reason: meter.stop,
        classes,
        features,
        stem_classes,
        phonetic: PhoneticReport::of(session),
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
