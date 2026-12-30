//! Catalog-backed display lookup for rich trace rendering when no `TraceSnapshot` is attached.

use std::collections::{BTreeMap, HashMap};

use pg_grammar::catalog::{
    best_ws_value, CatalogAllomorph, CatalogEntry, CatalogLexicon, CatalogMsa, CatalogMsaKind,
    CatalogSense,
};
use serde_json::{json, Value};

use super::features_json;

pub(super) struct CatalogTraceIndex<'a> {
    catalog: &'a CatalogLexicon,
    allomorph_by_guid: HashMap<&'a str, (&'a str, &'a CatalogEntry, &'a CatalogAllomorph)>,
    msa_by_guid: HashMap<&'a str, &'a CatalogMsa>,
    sense_by_msa: HashMap<&'a str, &'a CatalogSense>,
}

pub(super) struct MorphDisplay {
    pub(super) entry_id: Option<String>,
    pub(super) form: Value,
    pub(super) headword: Value,
    pub(super) gloss: Value,
    pub(super) msa: Value,
    pub(super) slot: Value,
    pub(super) features: Value,
    pub(super) inflection_class: Value,
}

impl Default for MorphDisplay {
    fn default() -> Self {
        Self {
            entry_id: None,
            form: Value::Null,
            headword: Value::Null,
            gloss: Value::Null,
            msa: Value::Null,
            slot: Value::Null,
            features: json!({ "status": "unavailable" }),
            inflection_class: Value::Null,
        }
    }
}

impl<'a> CatalogTraceIndex<'a> {
    pub(super) fn new(catalog: &'a CatalogLexicon) -> Self {
        let mut allomorph_by_guid = HashMap::new();
        let mut msa_by_guid = HashMap::new();
        let mut sense_by_msa = HashMap::new();
        for (entry_id, entry) in &catalog.entries {
            for allomorph in &entry.allomorphs {
                allomorph_by_guid.entry(allomorph.id.as_str()).or_insert((
                    entry_id.as_str(),
                    entry,
                    allomorph,
                ));
            }
            for msa in &entry.msas {
                msa_by_guid.entry(msa.id.as_str()).or_insert(msa);
            }
            for sense in &entry.senses {
                if let Some(msa) = sense.msa_id.as_deref() {
                    sense_by_msa.entry(msa).or_insert(sense);
                }
            }
        }
        Self {
            catalog,
            allomorph_by_guid,
            msa_by_guid,
            sense_by_msa,
        }
    }

    fn best_ws_json(
        forms: &BTreeMap<String, String>,
        preferred_ws: Option<&str>,
        source_id: Option<&str>,
    ) -> Value {
        best_ws_value(forms, preferred_ws).map_or(Value::Null, |(ws, text)| {
            json!({
                "text": text,
                "writingSystem": ws,
                "sourceId": source_id,
            })
        })
    }

    fn pos_json(&self, id: Option<&str>) -> Value {
        let pref = self.catalog.default_analysis_ws.as_deref();
        id.and_then(|pos_id| {
            self.catalog
                .parts_of_speech
                .get(pos_id)
                .map(|pos| (pos_id, pos))
        })
        .map_or_else(
            || {
                id.map(|id| json!({ "id": id, "quality": "source-id-only" }))
                    .unwrap_or(Value::Null)
            },
            |(pos_id, pos)| {
                let name = best_ws_value(&pos.name, pref).map_or("", |(_, v)| v);
                let abbreviation = best_ws_value(&pos.abbr, pref).map_or("", |(_, v)| v);
                json!({ "id": pos_id, "name": name, "abbreviation": abbreviation })
            },
        )
    }

    fn class_json(&self, id: Option<&str>) -> Value {
        id.and_then(|class_id| {
            self.catalog
                .inflection_classes
                .get(class_id)
                .map(|label| (class_id, label))
        })
        .map_or_else(
            || {
                id.map(|id| json!({ "id": id, "quality": "source-id-only" }))
                    .unwrap_or(Value::Null)
            },
            |(class_id, label)| {
                json!({ "id": class_id, "name": label.name, "abbreviation": label.abbr })
            },
        )
    }

    pub(super) fn msa_fields(&self, msa_id: Option<&str>) -> Value {
        let Some(msa_id) = msa_id else {
            return Value::Null;
        };
        let Some(&msa) = self.msa_by_guid.get(msa_id) else {
            return json!({ "id": msa_id, "quality": "source-id-only" });
        };
        let mut object = serde_json::Map::new();
        object.insert("id".to_string(), json!(msa_id));
        match msa.kind {
            CatalogMsaKind::Stem => {
                let features = msa
                    .feature_set
                    .and_then(|idx| self.catalog.feature_sets.get(idx as usize));
                object.insert("kind".to_string(), json!("stem"));
                object.insert(
                    "category".to_string(),
                    self.pos_json(msa.part_of_speech.as_deref()),
                );
                object.insert("slot".to_string(), Value::Null);
                object.insert("slots".to_string(), json!([]));
                object.insert(
                    "inflectionClass".to_string(),
                    self.class_json(msa.inflection_class.as_deref()),
                );
                object.insert("features".to_string(), features_json(features));
                object.insert(
                    "attachesTo".to_string(),
                    json!({ "partOfSpeechIds": [], "slotIds": [] }),
                );
            }
            CatalogMsaKind::Inflectional => {
                object.insert("kind".to_string(), json!("inflectional"));
                object.insert(
                    "category".to_string(),
                    self.pos_json(msa.part_of_speech.as_deref()),
                );
                object.insert("slot".to_string(), Value::Null);
                object.insert("slots".to_string(), json!([]));
                object.insert("features".to_string(), features_json(None));
            }
            CatalogMsaKind::Derivational => {
                let to_category = self.pos_json(msa.to_part_of_speech.as_deref());
                object.insert("kind".to_string(), json!("derivational"));
                object.insert(
                    "fromCategory".to_string(),
                    self.pos_json(msa.from_part_of_speech.as_deref()),
                );
                object.insert("toCategory".to_string(), to_category.clone());
                object.insert("fromInflectionClass".to_string(), Value::Null);
                object.insert("toInflectionClass".to_string(), Value::Null);
                object.insert("fromFeatures".to_string(), features_json(None));
                object.insert("toFeatures".to_string(), features_json(None));
                object.insert("category".to_string(), to_category);
                object.insert("slot".to_string(), Value::Null);
            }
            CatalogMsaKind::Affix => {
                object.insert("kind".to_string(), json!("unclassified"));
                object.insert(
                    "category".to_string(),
                    self.pos_json(msa.part_of_speech.as_deref()),
                );
                object.insert("slot".to_string(), Value::Null);
            }
        }
        Value::Object(object)
    }

    pub(super) fn fill_morph(&self, morph: &pg_parse::ParseMorph, out: &mut MorphDisplay) {
        let pref_vern = self.catalog.default_vernacular_ws.as_deref();
        let pref_analysis = self.catalog.default_analysis_ws.as_deref();
        if let Some(form_id) = morph.form.as_deref() {
            if let Some(&(eid, entry, allomorph)) = self.allomorph_by_guid.get(form_id) {
                out.entry_id = Some(eid.to_string());
                out.form = Self::best_ws_json(&allomorph.forms, pref_vern, Some(&allomorph.id));
                out.headword = if !entry.citation_form.is_empty() {
                    Self::best_ws_json(&entry.citation_form, pref_vern, Some(eid))
                } else if let Some(lexeme) = entry.allomorphs.last() {
                    Self::best_ws_json(&lexeme.forms, pref_vern, Some(&lexeme.id))
                } else {
                    Self::best_ws_json(&entry.lexeme_form, pref_vern, Some(eid))
                };
                if let Some(msa_id) = morph.msa.as_deref() {
                    if let Some(sense) = entry
                        .senses
                        .iter()
                        .find(|sense| sense.msa_id.as_deref() == Some(msa_id))
                    {
                        out.gloss =
                            Self::best_ws_json(&sense.gloss, pref_analysis, Some(&sense.id));
                    }
                }
            }
        }
        let msa = self.msa_fields(morph.msa.as_deref());
        if let Some(object) = msa.as_object() {
            if let Some(features) = object.get("features") {
                out.features = features.clone();
            }
            out.inflection_class = object
                .get("inflectionClass")
                .cloned()
                .unwrap_or(Value::Null);
        }
        out.msa = msa;
        if out.gloss.is_null() {
            if let Some(msa_id) = morph.msa.as_deref() {
                if let Some(sense) = self.sense_by_msa.get(msa_id) {
                    out.gloss = Self::best_ws_json(&sense.gloss, pref_analysis, Some(&sense.id));
                }
            }
        }
    }
}
