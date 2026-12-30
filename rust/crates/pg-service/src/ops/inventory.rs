//! `inventory`: lists the loaded grammar's natural classes and phonological features, so a host can offer the names `match` accepts. Wire shape: `docs/formats/serve-protocol.md`.

use std::collections::HashSet;

use pg_grammar::featsys::FlatIndex;
use pg_grammar::model::{Grammar, NatClassId, NaturalClassKind};
use pg_lexicon::SignatureId;
use pg_rules::pattern_text::class_token;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use web_time::Instant;

use crate::bounds::{Bounds, DEFAULT_MAX_WORK, DEFAULT_WORD_TIMEOUT_MS};
use crate::envelope::{AnswerBody, ErrorBody, ErrorCode, OpRequest};
use crate::feature_abbr::FeatureAbbreviations;
use crate::ops::stems::{StemClass, StemClassEntry};
use crate::ops::ServiceOp;
use crate::session::Session;
use crate::stop::StopReason;

const VERSION: u32 = 1;

impl ServiceOp for InventoryRequest {
    const NAME: &'static str = "inventory";
    const PANIC_MESSAGE: &'static str = "inventory panicked; see stderr";
    const REQUEST_FIELDS: &'static [&'static str] = &[
        "language",
        "grammarId",
        "maxWork",
        "wordTimeoutMs",
        "maxMemMib",
        "includeRootClasses",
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
        run_slot(session, slot, &self, bounds).map(|body| (slot, AnswerBody::Inventory(body)))
    }
}

const STOP_REASONS: [StopReason; 3] = [
    StopReason::WorkLimit,
    StopReason::Deadline,
    StopReason::Cancelled,
];
const CLASS_KINDS: [&str; 2] = ["segment", "feature"];

/// An `inventory` request: optionally targets a grammar in a multi-grammar session; the envelope's `limits` bound it.
#[derive(Debug, Clone, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct InventoryRequest {
    /// Target grammar by language tag (ASCII case-insensitive). Exclusive with `grammarId`. Required when the session holds more than one grammar.
    #[serde(default)]
    pub language: Option<String>,
    /// Target grammar by `ready.grammars[].grammarId` (exact). Exclusive with `language`. Required when the session holds more than one grammar.
    #[serde(default)]
    pub grammar_id: Option<String>,
    /// Also answer `rootClasses`.
    #[serde(default)]
    pub include_root_classes: bool,
}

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

/// The answer to `inventory`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct InventoryAnswer {
    /// The `grammarName` a LexiconDocument for this grammar carries. Absent for a grammar with no name, which holds no added stems.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grammar_name: Option<String>,
    pub complete: bool,
    pub stop_reason: Option<StopReason>,
    pub classes: Vec<ClassEntry>,
    pub features: Vec<FeatureEntry>,
    /// The classes an added stem can be stored in, the `class` of a `stems` choice, by the same ids. Absent when the grammar cannot hold added stems (`stems` answers `lexicon_unavailable` for it).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stem_classes: Option<Vec<StemClassEntry>>,
    /// Only with `includeRootClasses`: the classes a parsed root can have that `stemClasses` does not list, because no added stem can be stored in them (every class of a bound root, a partial entry and the like). Same rows; `entryCount` counts the grammar's entries in the class.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub root_classes: Option<Vec<StemClassEntry>>,
    /// Standard Leipzig feature abbreviations, the grammar's inflectional feature abbreviations mapped onto them, and undefined grammar abbreviations.
    pub feature_abbreviations: FeatureAbbreviations,
}

/// The `interfaces.serveOps.inventory` capability object; derived from the same constants the handler uses.
pub fn describe() -> Value {
    json!({
        "version": VERSION,
        "readOnly": true,
        "request": InventoryRequest::REQUEST_FIELDS,
        "errors": InventoryRequest::ERROR_CODES,
        "stopReasons": StopReason::codes(&STOP_REASONS),
        "classKinds": CLASS_KINDS,
        "classFields": ["token", "name", "fullName", "id", "kind"],
        "featureFields": ["name", "id", "values"],
        "answer": ["grammarName", "complete", "stopReason", "classes", "features", "stemClasses", "rootClasses", "featureAbbreviations"],
        "stemClassFields": ["id", "pos", "features", "mpr", "canonicalEncoding", "entryCount", "properNoun", "info"],
        "featureAbbreviationFields": ["standard", "grammar", "undefined"],
        "classToken": "the text between the brackets of [token] in a match pattern: the class name, else its XML id when the name is empty, repeated by an earlier class, or not writable in brackets; null when neither spelling reaches the class",
        "work": "one unit per class, per feature value, per stem class and per root class listed",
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

/// The classes of parsable roots that `stored` (the `stemClasses` rows) does not list.
fn root_only_classes(
    session: &Session,
    slot_idx: usize,
    g: &Grammar,
    stored: Option<&[StemClassEntry]>,
    meter: &mut Meter<'_>,
) -> Result<Vec<StemClassEntry>, ErrorBody> {
    let catalog = session.grammars[slot_idx]
        .parsable_class_catalog()
        .map_err(|message| ErrorBody::new(ErrorCode::Internal, message))?;
    let stored: HashSet<&SignatureId> = stored
        .unwrap_or_default()
        .iter()
        .map(|entry| &entry.class.signature.id)
        .collect();
    let mut listed = Vec::new();
    for (signature, (_, info)) in catalog.signatures().iter().zip(catalog.infos_with([])) {
        if stored.contains(&signature.id) {
            continue;
        }
        if !meter.spend(1) {
            break;
        }
        let class = StemClass::new(g, signature.clone());
        listed.push(StemClassEntry { class, info });
    }
    Ok(listed)
}

/// Answers one `inventory` request.
pub(crate) fn run_slot(
    session: &Session,
    slot_idx: usize,
    request: &InventoryRequest,
    bounds: &Bounds,
) -> Result<InventoryAnswer, ErrorBody> {
    let g = session.grammar_of(slot_idx);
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
            NaturalClassKind::Segments(_) | NaturalClassKind::SharedFeatures { .. } => {
                ClassKind::Segment
            }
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
    let stem_classes = session.lexicon_of(slot_idx).ok().map(|lexicon| {
        let infos = lexicon.class_infos();
        let mut listed = Vec::new();
        for signature in lexicon.catalog().signatures() {
            if !meter.spend(1) {
                break;
            }
            let class = StemClass::new(g, signature.clone());
            // The table is built from the same catalog, so every listed class has an entry.
            let info = infos.get(&signature.id).cloned();
            debug_assert!(info.is_some(), "a catalog class has no info");
            let info = info.unwrap_or_default();
            listed.push(StemClassEntry { class, info });
        }
        listed
    });

    let root_classes = if request.include_root_classes {
        Some(root_only_classes(
            session,
            slot_idx,
            g,
            stem_classes.as_deref(),
            &mut meter,
        )?)
    } else {
        None
    };

    Ok(InventoryAnswer {
        grammar_name: pg_lexicon::lexicon_grammar_name(g),
        complete: meter.stop.is_none(),
        stop_reason: meter.stop,
        classes,
        features,
        stem_classes,
        root_classes,
        feature_abbreviations: session.feature_abbreviations_of(slot_idx).clone(),
    })
}
