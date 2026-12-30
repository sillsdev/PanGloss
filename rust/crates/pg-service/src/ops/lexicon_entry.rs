//! `lexiconEntry`: read-only batch entry lookup by entry, sense, or MSA GUID.
//! Wire shape and resolution rules: `docs/formats/serve-protocol.md`, "Op `lexiconEntry`".

use std::collections::{BTreeMap, BTreeSet, HashMap};

use pg_grammar::catalog::{
    label_for_morph_type, markers_for_morph_type, CatalogEntry, CatalogLabel, CatalogLexicon,
    CatalogMsaKind, CatalogPos,
};
use pg_grammar::model::{Grammar, MorphRuleDef, MorphemeId};
use pg_snapshot::{FeatureStructure, FeatureValueKind, MorphType};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use unicode_normalization::UnicodeNormalization;

use crate::bounds::Bounds;
use crate::envelope::{AnswerBody, ErrorBody, OpRequest};
use crate::ops::stems::{affix_allomorph_display, source_form_text_of};
use crate::ops::ServiceOp;
use crate::session::Session;

const VERSION: u32 = 1;
/// Maximum total IDs across `entryIds`, `senseIds`, and `msaIds` in one request.
pub const MAX_BATCH_IDS: usize = 1000;

impl ServiceOp for LexiconEntryRequest {
    const NAME: &'static str = "lexiconEntry";
    const PANIC_MESSAGE: &'static str = "lexicon entry lookup panicked; see stderr";
    const REQUEST_FIELDS: &'static [&'static str] = &[
        "entryIds",
        "senseIds",
        "msaIds",
        "glossWs",
        "language",
        "grammarId",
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
        run_slot(session, slot, &self, bounds)
            .map(|answer| (slot, AnswerBody::LexiconEntry(Box::new(answer))))
    }
}

/// A `lexiconEntry` batch lookup request.
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct LexiconEntryRequest {
    /// Entry GUIDs (case-insensitive) to return.
    #[serde(default)]
    pub entry_ids: Option<Vec<String>>,
    /// Sense GUIDs (case-insensitive); returns each sense's owning entry.
    #[serde(default)]
    pub sense_ids: Option<Vec<String>>,
    /// MSA GUIDs (case-insensitive); returns each MSA's owning entry.
    #[serde(default)]
    pub msa_ids: Option<Vec<String>>,
    /// Optional analysis writing-system filter for `gloss` and `definition`; omitted returns all available WSs.
    #[serde(default)]
    pub gloss_ws: Option<String>,
    /// Target grammar by language tag (ASCII case-insensitive). Exclusive with `grammarId`.
    #[serde(default)]
    pub language: Option<String>,
    /// Target grammar by `ready.grammars[].grammarId` (exact). Exclusive with `language`.
    #[serde(default)]
    pub grammar_id: Option<String>,
}

impl OpRequest for LexiconEntryRequest {
    fn validate(&self) -> Result<(), String> {
        let total = self.entry_ids.as_ref().map_or(0, Vec::len)
            + self.sense_ids.as_ref().map_or(0, Vec::len)
            + self.msa_ids.as_ref().map_or(0, Vec::len);
        if total > MAX_BATCH_IDS {
            return Err(format!(
                "requested {total} IDs across entryIds/senseIds/msaIds; the most is {MAX_BATCH_IDS}"
            ));
        }
        for (field, list) in [
            ("entryIds", self.entry_ids.as_deref()),
            ("senseIds", self.sense_ids.as_deref()),
            ("msaIds", self.msa_ids.as_deref()),
        ] {
            if let Some(items) = list {
                if items.iter().any(|s| s.trim().is_empty()) {
                    return Err(format!("\"{field}\" must not contain empty IDs"));
                }
            }
        }
        if self
            .gloss_ws
            .as_deref()
            .is_some_and(|s| s.trim().is_empty())
        {
            return Err("\"glossWs\" must not be empty".to_string());
        }
        Ok(())
    }
}

/// Optional FieldWorks `MoMorphType` prefix/postfix display markers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct LexiconEntryMarkers {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefix: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub postfix: Option<String>,
}

/// One allomorph of a returned entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct LexiconEntryAllomorph {
    pub id: String,
    pub form: BTreeMap<String, String>,
    pub morph_type: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub markers: Option<LexiconEntryMarkers>,
}

/// One sense of a returned entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct LexiconEntrySense {
    pub id: String,
    pub gloss: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub definition: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pos_abbr: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pos_name: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub msa_id: Option<String>,
}

/// Morphosyntactic analysis subclass kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum LexiconEntryMsaKind {
    Stem,
    Inflectional,
    Derivational,
    Affix,
}

impl From<CatalogMsaKind> for LexiconEntryMsaKind {
    fn from(kind: CatalogMsaKind) -> Self {
        match kind {
            CatalogMsaKind::Stem => Self::Stem,
            CatalogMsaKind::Inflectional => Self::Inflectional,
            CatalogMsaKind::Derivational => Self::Derivational,
            CatalogMsaKind::Affix => Self::Affix,
        }
    }
}

/// Named reference with optional display name and abbreviation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct LexiconEntryNamedRef {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub abbreviation: Option<String>,
}

/// Value half of a resolved morphosyntactic feature on a stem MSA.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum LexiconEntryFeatureValue {
    Closed { value: LexiconEntryNamedRef },
    Complex { values: Vec<LexiconEntryFeature> },
}

/// One resolved morphosyntactic feature assignment on a stem MSA.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct LexiconEntryFeature {
    pub feature: LexiconEntryNamedRef,
    pub value: LexiconEntryFeatureValue,
}

/// One MSA of a returned entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct LexiconEntryMsa {
    pub id: String,
    pub kind: LexiconEntryMsaKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub part_of_speech: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_part_of_speech: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_part_of_speech: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inflection_class: Option<LexiconEntryNamedRef>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub features: Vec<LexiconEntryFeature>,
}

/// One resolved lexicon entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct LexiconEntryItem {
    pub id: String,
    pub headword: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub citation_form: Option<BTreeMap<String, String>>,
    pub lexeme_form: BTreeMap<String, String>,
    pub morph_type: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub homograph: Option<u32>,
    pub allomorphs: Vec<LexiconEntryAllomorph>,
    pub senses: Vec<LexiconEntrySense>,
    pub msas: Vec<LexiconEntryMsa>,
}

/// The answer to `lexiconEntry`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct LexiconEntryAnswer {
    pub entries: Vec<LexiconEntryItem>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missing_ids: Vec<String>,
}

/// The `interfaces.serveOps.lexiconEntry` capability object.
pub fn describe() -> Value {
    json!({
        "version": VERSION,
        "readOnly": true,
        "serveOnly": true,
        "request": crate::envelope::with_bounds(LexiconEntryRequest::REQUEST_FIELDS),
        "msaKinds": ["stem", "inflectional", "derivational", "affix"],
        "answer": ["entries", "missingIds"],
        "errors": LexiconEntryRequest::ERROR_CODES,
        "limits": {"maxBatchIds": MAX_BATCH_IDS},
    })
}

/// Pre-indexed case-insensitive lookup tables built once per grammar slot.
pub(crate) struct LexiconEntryIndex {
    entries: HashMap<String, usize>,
    senses: HashMap<String, usize>,
    msas: HashMap<String, usize>,
    items: Vec<LexiconEntryItem>,
}

fn morph_type_map(mt: MorphType) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    map.insert("en".to_string(), label_for_morph_type(mt).to_string());
    map
}

fn markers_for(mt: MorphType) -> Option<LexiconEntryMarkers> {
    let (prefix, postfix) = markers_for_morph_type(mt);
    (prefix.is_some() || postfix.is_some()).then(|| LexiconEntryMarkers {
        prefix: prefix.map(str::to_string),
        postfix: postfix.map(str::to_string),
    })
}

fn single_ws(ws: &str, text: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    let trimmed = text.trim();
    if !trimmed.is_empty() {
        map.insert(ws.to_string(), trimmed.nfc().collect());
    }
    map
}

fn filter_ws(map: &BTreeMap<String, String>, gloss_ws: Option<&str>) -> BTreeMap<String, String> {
    let Some(req) = gloss_ws.map(str::trim).filter(|s| !s.is_empty()) else {
        return map.clone();
    };
    map.iter()
        .filter(|(k, _)| k.eq_ignore_ascii_case(req))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
}

fn named_ref(id: &str, labels: &BTreeMap<String, CatalogLabel>) -> LexiconEntryNamedRef {
    let label = labels.get(id);
    LexiconEntryNamedRef {
        id: id.to_string(),
        name: label
            .map(|l| l.name.as_str())
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        abbreviation: label
            .map(|l| l.abbr.as_str())
            .filter(|s| !s.is_empty())
            .map(str::to_string),
    }
}

fn resolve_feature_structure(
    fs: &FeatureStructure,
    catalog: &CatalogLexicon,
) -> Vec<LexiconEntryFeature> {
    fs.values
        .iter()
        .map(|fv| LexiconEntryFeature {
            feature: named_ref(&fv.feature, &catalog.feature_defs),
            value: match &fv.value {
                FeatureValueKind::Closed { value } => LexiconEntryFeatureValue::Closed {
                    value: named_ref(value, &catalog.feature_values),
                },
                FeatureValueKind::Complex { value } => LexiconEntryFeatureValue::Complex {
                    values: resolve_feature_structure(value, catalog),
                },
            },
        })
        .collect()
}

fn item_from_catalog(
    entry_id: &str,
    entry: &CatalogEntry,
    catalog: &CatalogLexicon,
) -> LexiconEntryItem {
    let pos_map = &catalog.parts_of_speech;
    let citation_form = (!entry.citation_form.is_empty()).then(|| entry.citation_form.clone());
    let lexeme_form = entry.lexeme_form.clone();
    let headword = citation_form.clone().unwrap_or_else(|| lexeme_form.clone());
    let allomorphs = entry
        .allomorphs
        .iter()
        .map(|a| LexiconEntryAllomorph {
            id: a.id.clone(),
            form: a.forms.clone(),
            morph_type: morph_type_map(a.morph_type),
            markers: markers_for(a.morph_type),
        })
        .collect();
    let pos_ci: HashMap<String, &CatalogPos> = pos_map
        .iter()
        .map(|(k, v)| (k.to_ascii_lowercase(), v))
        .collect();
    let msa_pos: HashMap<String, &str> = entry
        .msas
        .iter()
        .filter_map(|m| {
            let pos = m
                .part_of_speech
                .as_deref()
                .or(m.to_part_of_speech.as_deref())?;
            Some((m.id.to_ascii_lowercase(), pos))
        })
        .collect();
    let senses = entry
        .senses
        .iter()
        .map(|s| {
            let pos = s
                .msa_id
                .as_deref()
                .and_then(|id| msa_pos.get(&id.to_ascii_lowercase()).copied())
                .and_then(|pos_id| pos_ci.get(&pos_id.to_ascii_lowercase()).copied());
            LexiconEntrySense {
                id: s.id.clone(),
                gloss: s.gloss.clone(),
                definition: (!s.definition.is_empty()).then(|| s.definition.clone()),
                pos_abbr: pos.filter(|p| !p.abbr.is_empty()).map(|p| p.abbr.clone()),
                pos_name: pos.filter(|p| !p.name.is_empty()).map(|p| p.name.clone()),
                msa_id: s.msa_id.clone(),
            }
        })
        .collect();
    let msas = entry
        .msas
        .iter()
        .map(|m| LexiconEntryMsa {
            id: m.id.clone(),
            kind: m.kind.into(),
            part_of_speech: m.part_of_speech.clone(),
            from_part_of_speech: m.from_part_of_speech.clone(),
            to_part_of_speech: m.to_part_of_speech.clone(),
            inflection_class: m
                .inflection_class
                .as_deref()
                .map(|id| named_ref(id, &catalog.inflection_classes)),
            features: m
                .feature_set
                .and_then(|idx| catalog.feature_sets.get(idx as usize))
                .map(|fs| resolve_feature_structure(fs, catalog))
                .unwrap_or_default(),
        })
        .collect();
    LexiconEntryItem {
        id: entry_id.to_string(),
        headword,
        citation_form,
        lexeme_form,
        morph_type: morph_type_map(entry.morph_type),
        homograph: entry.homograph.filter(|&n| n > 0),
        allomorphs,
        senses,
        msas,
    }
}

fn build_from_catalog(grammar: &Grammar) -> Option<LexiconEntryIndex> {
    let catalog = grammar.lexicon_catalog.as_ref()?;
    let mut entries = HashMap::new();
    let mut senses = HashMap::new();
    let mut msas = HashMap::new();
    let mut items = Vec::with_capacity(catalog.entries.len());
    for (entry_id, entry) in &catalog.entries {
        let idx = items.len();
        entries.insert(entry_id.to_ascii_lowercase(), idx);
        for sense in &entry.senses {
            senses.entry(sense.id.to_ascii_lowercase()).or_insert(idx);
        }
        for msa in &entry.msas {
            msas.entry(msa.id.to_ascii_lowercase()).or_insert(idx);
        }
        items.push(item_from_catalog(entry_id, entry, catalog));
    }
    Some(LexiconEntryIndex {
        entries,
        senses,
        msas,
        items,
    })
}

fn trim_nfc(text: &str) -> Option<String> {
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| trimmed.nfc().collect())
}

fn merge_into_item(
    target: &mut LexiconEntryItem,
    allomorphs: Vec<LexiconEntryAllomorph>,
    senses: Vec<LexiconEntrySense>,
    msas: Vec<LexiconEntryMsa>,
    citation_form: Option<BTreeMap<String, String>>,
    lexeme_form: BTreeMap<String, String>,
) {
    if target.citation_form.is_none() {
        target.citation_form = citation_form;
    }
    if target.lexeme_form.is_empty() && !lexeme_form.is_empty() {
        target.lexeme_form = lexeme_form;
    }
    if target.headword.is_empty() {
        target.headword = target
            .citation_form
            .clone()
            .unwrap_or_else(|| target.lexeme_form.clone());
    }
    for allo in allomorphs {
        if !target
            .allomorphs
            .iter()
            .any(|existing| existing.id.eq_ignore_ascii_case(&allo.id))
        {
            target.allomorphs.push(allo);
        }
    }
    for sense in senses {
        if !target
            .senses
            .iter()
            .any(|existing| existing.id.eq_ignore_ascii_case(&sense.id))
        {
            target.senses.push(sense);
        }
    }
    for msa in msas {
        if !target
            .msas
            .iter()
            .any(|existing| existing.id.eq_ignore_ascii_case(&msa.id))
        {
            target.msas.push(msa);
        }
    }
}

fn build_from_grammar(grammar: &Grammar) -> LexiconEntryIndex {
    let mut entries = HashMap::new();
    let mut senses = HashMap::new();
    let mut msas = HashMap::new();
    let mut items: Vec<LexiconEntryItem> = Vec::new();

    for entry in &grammar.entries {
        let info = &grammar.morphemes[entry.morpheme.0 as usize];
        let id = entry
            .source_guid
            .clone()
            .unwrap_or_else(|| entry.authored_id.clone());
        let mt = entry.lexeme_morph_type.unwrap_or(MorphType::Stem);
        let allomorphs: Vec<LexiconEntryAllomorph> = entry
            .allomorphs
            .iter()
            .map(|a| {
                let form_text = source_form_text_of(grammar, a.id)
                    .or_else(|| trim_nfc(&a.shape.text))
                    .unwrap_or_default();
                LexiconEntryAllomorph {
                    id: a.xml_key.clone(),
                    form: single_ws("und", &form_text),
                    morph_type: morph_type_map(mt),
                    markers: markers_for(mt),
                }
            })
            .collect();
        let lexeme_form = allomorphs
            .last()
            .map(|a| a.form.clone())
            .unwrap_or_default();
        let citation_form = entry
            .source_guid
            .as_deref()
            .and_then(|g| grammar.entry_citation_form(g))
            .map(|c| single_ws("und", c))
            .filter(|m| !m.is_empty());
        let msa_id = info.source_msa_guid.clone();
        let entry_msas: Vec<LexiconEntryMsa> = msa_id
            .iter()
            .map(|mid| LexiconEntryMsa {
                id: mid.clone(),
                kind: LexiconEntryMsaKind::Stem,
                part_of_speech: None,
                from_part_of_speech: None,
                to_part_of_speech: None,
                inflection_class: None,
                features: Vec::new(),
            })
            .collect();
        let entry_senses: Vec<LexiconEntrySense> = info
            .gloss
            .as_deref()
            .and_then(trim_nfc)
            .map(|g| {
                vec![LexiconEntrySense {
                    id: info.xml_key.clone(),
                    gloss: single_ws("en", &g),
                    definition: None,
                    pos_abbr: None,
                    pos_name: None,
                    msa_id: msa_id.clone(),
                }]
            })
            .unwrap_or_default();

        let id_key = id.to_ascii_lowercase();
        let idx = if let Some(&existing) = entries.get(&id_key) {
            merge_into_item(
                &mut items[existing],
                allomorphs,
                entry_senses,
                entry_msas,
                citation_form,
                lexeme_form,
            );
            existing
        } else {
            let headword = citation_form.clone().unwrap_or_else(|| lexeme_form.clone());
            let idx = items.len();
            entries.insert(id_key, idx);
            items.push(LexiconEntryItem {
                id,
                headword,
                citation_form,
                lexeme_form,
                morph_type: morph_type_map(mt),
                homograph: None,
                allomorphs,
                senses: entry_senses,
                msas: entry_msas,
            });
            idx
        };
        entries
            .entry(entry.authored_id.to_ascii_lowercase())
            .or_insert(idx);
        if let Some(mid) = &msa_id {
            msas.entry(mid.to_ascii_lowercase()).or_insert(idx);
        }
    }

    for rule in &grammar.mrules {
        let Some(MorphemeId(mid)) = rule.morpheme() else {
            continue;
        };
        let info = &grammar.morphemes[mid as usize];
        let id = info
            .owner
            .as_ref()
            .map(|o| o.entry_guid.clone())
            .unwrap_or_else(|| info.xml_key.clone());
        let mt = match rule {
            MorphRuleDef::AffixProcess(def) if grammar.affix_rule_is_clitic(def) => {
                MorphType::Clitic
            }
            _ => rule
                .affix_allomorphs()
                .and_then(|allos| {
                    allos.iter().find_map(|a| {
                        let (_, kind) = affix_allomorph_display(grammar, a);
                        match kind {
                            Some("prefix") => Some(MorphType::Prefix),
                            Some("suffix") => Some(MorphType::Suffix),
                            Some("infix") => Some(MorphType::Infix),
                            Some("circumfix") => Some(MorphType::Circumfix),
                            _ => None,
                        }
                    })
                })
                .unwrap_or(MorphType::Suffix),
        };
        let allomorphs: Vec<LexiconEntryAllomorph> = rule
            .affix_allomorphs()
            .map(|allos| {
                allos
                    .iter()
                    .map(|a| {
                        let (form, _) = affix_allomorph_display(grammar, a);
                        let form_map = form
                            .as_deref()
                            .map(|f| single_ws("und", f))
                            .unwrap_or_default();
                        LexiconEntryAllomorph {
                            id: a.xml_key.clone(),
                            form: form_map,
                            morph_type: morph_type_map(mt),
                            markers: markers_for(mt),
                        }
                    })
                    .collect()
            })
            .unwrap_or_default();
        let lexeme_form = allomorphs
            .first()
            .map(|a| a.form.clone())
            .unwrap_or_default();
        let msa_id = info.source_msa_guid.clone();
        let entry_msas: Vec<LexiconEntryMsa> = msa_id
            .iter()
            .map(|m| LexiconEntryMsa {
                id: m.clone(),
                kind: LexiconEntryMsaKind::Affix,
                part_of_speech: None,
                from_part_of_speech: None,
                to_part_of_speech: None,
                inflection_class: None,
                features: Vec::new(),
            })
            .collect();
        let entry_senses: Vec<LexiconEntrySense> = info
            .gloss
            .as_deref()
            .and_then(trim_nfc)
            .map(|g| {
                vec![LexiconEntrySense {
                    id: info.xml_key.clone(),
                    gloss: single_ws("en", &g),
                    definition: None,
                    pos_abbr: None,
                    pos_name: None,
                    msa_id: msa_id.clone(),
                }]
            })
            .unwrap_or_default();

        let id_key = id.to_ascii_lowercase();
        let idx = if let Some(&existing) = entries.get(&id_key) {
            merge_into_item(
                &mut items[existing],
                allomorphs,
                entry_senses,
                entry_msas,
                None,
                lexeme_form,
            );
            existing
        } else {
            let idx = items.len();
            entries.insert(id_key, idx);
            items.push(LexiconEntryItem {
                id,
                headword: lexeme_form.clone(),
                citation_form: None,
                lexeme_form,
                morph_type: morph_type_map(mt),
                homograph: None,
                allomorphs,
                senses: entry_senses,
                msas: entry_msas,
            });
            idx
        };
        entries
            .entry(info.xml_key.to_ascii_lowercase())
            .or_insert(idx);
        if let Some(m) = &msa_id {
            msas.entry(m.to_ascii_lowercase()).or_insert(idx);
        }
    }

    // Wire `grammar.sense_msas` onto fallback entries when present (older packs lacking `lexiconCatalog`).
    for (sense_guid, (entry_guid, msa_guid)) in &grammar.sense_msas {
        if let Some(&idx) = entries.get(&entry_guid.to_ascii_lowercase()) {
            senses.entry(sense_guid.to_ascii_lowercase()).or_insert(idx);
            msas.entry(msa_guid.to_ascii_lowercase()).or_insert(idx);
        }
    }

    LexiconEntryIndex {
        entries,
        senses,
        msas,
        items,
    }
}

pub(crate) fn build_index(grammar: &Grammar) -> LexiconEntryIndex {
    build_from_catalog(grammar).unwrap_or_else(|| build_from_grammar(grammar))
}

fn with_gloss_ws(item: &LexiconEntryItem, gloss_ws: Option<&str>) -> LexiconEntryItem {
    let mut out = item.clone();
    if gloss_ws.is_some() {
        for sense in &mut out.senses {
            sense.gloss = filter_ws(&sense.gloss, gloss_ws);
            sense.definition = sense
                .definition
                .as_ref()
                .map(|d| filter_ws(d, gloss_ws))
                .filter(|d| !d.is_empty());
        }
    }
    out
}

/// Answers one `lexiconEntry` batch request.
pub(crate) fn run_slot(
    session: &Session,
    slot_idx: usize,
    request: &LexiconEntryRequest,
    _bounds: &Bounds,
) -> Result<LexiconEntryAnswer, ErrorBody> {
    let index = session.lexicon_entry_index_of(slot_idx);
    let gloss_ws = request.gloss_ws.as_deref().map(str::trim);

    let mut seen_entries: BTreeSet<usize> = BTreeSet::new();
    let mut seen_missing: BTreeSet<String> = BTreeSet::new();
    let mut entries: Vec<LexiconEntryItem> = Vec::new();
    let mut missing_ids: Vec<String> = Vec::new();

    let mut resolve = |ids: Option<&[String]>, map: &HashMap<String, usize>| {
        let Some(list) = ids else { return };
        for raw in list {
            let trimmed = raw.trim();
            let key = trimmed.to_ascii_lowercase();
            match map.get(&key) {
                Some(&idx) => {
                    if seen_entries.insert(idx) {
                        entries.push(with_gloss_ws(&index.items[idx], gloss_ws));
                    }
                }
                None => {
                    if seen_missing.insert(key) {
                        missing_ids.push(trimmed.to_string());
                    }
                }
            }
        }
    };

    resolve(request.entry_ids.as_deref(), &index.entries);
    resolve(request.sense_ids.as_deref(), &index.senses);
    resolve(request.msa_ids.as_deref(), &index.msas);

    Ok(LexiconEntryAnswer {
        entries,
        missing_ids,
    })
}
