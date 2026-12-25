//! Grammar sense extraction, cross-stratum deduplication, and active supplied-lexicon rows.

use std::collections::BTreeMap;

use pg_featstruct::{FeatureStruct, FeatureValue, FsId};
use pg_grammar::catalog::best_ws_value;
use pg_grammar::model::{
    AffixAllomorphDef, Grammar, LexEntryDef, MorphRuleDef, MorphemeId, SynFeatureKind,
};
use pg_lexicon::{CanonicalFeature, CanonicalFeatureValue, ValidationState};
use pg_snapshot::morphology::MorphType;
use unicode_normalization::UnicodeNormalization;

use super::{IndexedRow, MorphemeKind};
use crate::ops::stems::{affix_allomorph_display, source_form_text_of};
use crate::session::Session;

fn trim_nfc(text: &str) -> Option<String> {
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| trimmed.nfc().collect())
}

fn push_unique(list: &mut Vec<String>, value: String) {
    if !value.is_empty() && !list.contains(&value) {
        list.push(value);
    }
}

fn extend_unique(list: &mut Vec<String>, items: Vec<String>) {
    for item in items {
        push_unique(list, item);
    }
}

fn collect_pos_from_fs(
    grammar: &Grammar,
    fs: &FeatureStruct,
    display: &mut Vec<String>,
    keys: &mut Vec<String>,
) {
    let Some(FeatureValue::Symbolic(bits)) = fs.get(grammar.syn_features.pos) else {
        return;
    };
    let Some(SynFeatureKind::Symbolic { symbols, .. }) = grammar
        .syn_features
        .features
        .get(grammar.syn_features.pos.0 as usize)
        .map(|f| &f.kind)
    else {
        return;
    };
    for (idx, (xml_id, name)) in symbols.iter().enumerate() {
        if bits.get(idx as u32) {
            let label = trim_nfc(name).or_else(|| trim_nfc(xml_id));
            if let Some(lbl) = label {
                push_unique(display, lbl.clone());
                push_unique(keys, lbl);
            }
            if let Some(id) = trim_nfc(xml_id) {
                push_unique(keys, id);
            }
        }
    }
}

fn collect_syn_features(
    grammar: &Grammar,
    fs: &FeatureStruct,
    prefix: &str,
    out: &mut Vec<String>,
) {
    for (feat_id, value) in fs.entries() {
        if *feat_id == grammar.syn_features.pos {
            continue;
        }
        let Some(def) = grammar.syn_features.features.get(feat_id.0 as usize) else {
            continue;
        };
        let is_wrapper = grammar.syn_features.head == Some(*feat_id)
            || grammar.syn_features.foot == Some(*feat_id);
        let feat_label = if is_wrapper {
            String::new()
        } else {
            let name = trim_nfc(&def.name)
                .or_else(|| trim_nfc(&def.xml_id))
                .unwrap_or_default();
            if prefix.is_empty() || name.is_empty() {
                name
            } else {
                format!("{prefix}.{name}")
            }
        };
        match (value, &def.kind) {
            (FeatureValue::Symbolic(bits), SynFeatureKind::Symbolic { symbols, .. }) => {
                for (idx, (sym_id, sym_name)) in symbols.iter().enumerate() {
                    if bits.get(idx as u32) {
                        let sym = trim_nfc(sym_name)
                            .or_else(|| trim_nfc(sym_id))
                            .unwrap_or_default();
                        let entry = match (feat_label.is_empty(), sym.is_empty()) {
                            (false, false) => format!("{feat_label}:{sym}"),
                            (false, true) => feat_label.clone(),
                            (true, false) => sym,
                            (true, true) => continue,
                        };
                        push_unique(out, entry);
                    }
                }
            }
            (FeatureValue::Complex(nested), SynFeatureKind::Complex) => {
                collect_syn_features(grammar, nested, &feat_label, out);
            }
            _ => {}
        }
    }
}

fn push_mpr_features(grammar: &Grammar, mpr: &pg_grammar::model::MprSet, out: &mut Vec<String>) {
    for id in mpr.iter() {
        if let Some(def) = grammar.mpr_feature(id) {
            if let Some(label) = trim_nfc(&def.name).or_else(|| trim_nfc(&def.xml_id)) {
                push_unique(out, label);
            }
        }
    }
}

fn collect_canonical_features(features: &[CanonicalFeature], prefix: &str, out: &mut Vec<String>) {
    for feat in features {
        let name = trim_nfc(&feat.feature.label)
            .or_else(|| trim_nfc(&feat.feature.id))
            .unwrap_or_default();
        let next_prefix = if feat.feature.id == "__head__" || feat.feature.id == "__foot__" {
            String::new()
        } else if prefix.is_empty() || name.is_empty() {
            name
        } else {
            format!("{prefix}.{name}")
        };
        match &feat.value {
            CanonicalFeatureValue::Symbolic(vals) => {
                for v in vals {
                    let sym = trim_nfc(&v.label)
                        .or_else(|| trim_nfc(&v.id))
                        .unwrap_or_default();
                    let entry = match (next_prefix.is_empty(), sym.is_empty()) {
                        (false, false) => format!("{next_prefix}:{sym}"),
                        (false, true) => next_prefix.clone(),
                        (true, false) => sym,
                        (true, true) => continue,
                    };
                    push_unique(out, entry);
                }
            }
            CanonicalFeatureValue::Complex(nested) => {
                collect_canonical_features(nested, &next_prefix, out);
            }
        }
    }
}

fn kind_from_str(kind: Option<&str>) -> MorphemeKind {
    match kind {
        Some("prefix") => MorphemeKind::Prefix,
        Some("suffix") => MorphemeKind::Suffix,
        Some("infix") => MorphemeKind::Infix,
        Some("circumfix") => MorphemeKind::Circumfix,
        _ => MorphemeKind::Affix,
    }
}

fn extract_entry_allomorphs(grammar: &Grammar, entry: &LexEntryDef) -> Vec<String> {
    let mut forms = Vec::new();
    for allo in &entry.allomorphs {
        let form = source_form_text_of(grammar, allo.id)
            .or_else(|| trim_nfc(&allo.shape.text))
            .unwrap_or_default();
        push_unique(&mut forms, form);
    }
    forms
}

fn extract_affix_allomorphs(
    grammar: &Grammar,
    allos: &[AffixAllomorphDef],
) -> (Vec<String>, MorphemeKind) {
    let mut forms = Vec::new();
    let mut detected_kind = None;
    for allo in allos {
        let (form, kind) = affix_allomorph_display(grammar, allo);
        if detected_kind.is_none() {
            detected_kind = kind;
        }
        if let Some(text) = form.as_deref().and_then(trim_nfc) {
            push_unique(&mut forms, text);
        }
    }
    (forms, kind_from_str(detected_kind))
}

#[derive(Clone)]
struct SlotRef {
    name: Option<String>,
    guid: Option<String>,
}

type SenseMsaRef = (String, String);
type IdentityKey = (Option<String>, Option<String>, Option<String>);

#[derive(Clone)]
struct RowDraft {
    entry_guid: Option<String>,
    sense_guid: Option<String>,
    msa_guid: Option<String>,
    sort_key: String,
    kind: MorphemeKind,
    form: String,
    lexeme_form: Option<String>,
    citation_form: Option<String>,
    homograph: Option<u32>,
    allomorphs: Vec<String>,
    gloss: Option<String>,
    gloss_ws: Option<String>,
    glosses: BTreeMap<String, String>,
    pos_display: Vec<String>,
    category_keys: Vec<String>,
    slot_facets: Vec<String>,
    slot_keys: Vec<String>,
    features: Vec<String>,
}

impl RowDraft {
    fn merge_from(&mut self, other: RowDraft) {
        extend_unique(&mut self.allomorphs, other.allomorphs);
        extend_unique(&mut self.pos_display, other.pos_display);
        extend_unique(&mut self.category_keys, other.category_keys);
        extend_unique(&mut self.slot_facets, other.slot_facets);
        extend_unique(&mut self.slot_keys, other.slot_keys);
        extend_unique(&mut self.features, other.features);
        if self.lexeme_form.is_none() {
            self.lexeme_form = other.lexeme_form;
        }
        if self.gloss.is_none() {
            self.gloss = other.gloss;
            self.gloss_ws = other.gloss_ws;
        }
        if self.glosses.is_empty() {
            self.glosses = other.glosses;
        }
        if self.citation_form.is_none() {
            self.citation_form = other.citation_form;
        }
        if self.homograph.is_none() {
            self.homograph = other.homograph;
        }
    }

    fn into_indexed(self) -> IndexedRow {
        IndexedRow {
            entry_guid: self.entry_guid,
            sense_guid: self.sense_guid,
            msa_guid: self.msa_guid,
            sort_key: self.sort_key,
            kind: self.kind,
            form: self.form,
            lexeme_form: self.lexeme_form,
            citation_form: self.citation_form,
            homograph: self.homograph,
            allomorphs: self.allomorphs,
            gloss: self.gloss,
            gloss_ws: self.gloss_ws,
            glosses: self.glosses,
            category: (!self.pos_display.is_empty()).then(|| self.pos_display.join(", ")),
            category_keys: self.category_keys,
            slot: (!self.slot_facets.is_empty()).then(|| self.slot_facets.join(", ")),
            slot_facets: self.slot_facets,
            slot_keys: self.slot_keys,
            features: self.features,
        }
    }
}

fn entry_catalog_fields(
    grammar: &Grammar,
    entry_guid: Option<&str>,
) -> (Option<String>, Option<u32>) {
    let Some(guid) = entry_guid else {
        return (None, None);
    };
    let Some(entry) = grammar.catalog_entry(guid) else {
        return (None, None);
    };
    let pref_vern = grammar
        .lexicon_catalog
        .as_ref()
        .and_then(|c| c.default_vernacular_ws.as_deref());
    let lexeme_form = best_ws_value(&entry.lexeme_form, pref_vern)
        .and_then(|(_, v)| trim_nfc(v));
    let homograph = entry.homograph.filter(|&n| n > 0);
    (lexeme_form, homograph)
}

fn sense_catalog_glosses(
    grammar: &Grammar,
    entry_guid: &str,
    sense_guid: &str,
) -> (Option<String>, Option<String>, BTreeMap<String, String>) {
    let pref_analysis = grammar
        .lexicon_catalog
        .as_ref()
        .and_then(|c| c.default_analysis_ws.as_deref());
    if let Some(glosses) = grammar
        .catalog_entry(entry_guid)
        .and_then(|e| e.senses.iter().find(|s| s.id == sense_guid))
        .map(|s| s.gloss.clone())
        .filter(|g| !g.is_empty())
    {
        if let Some((ws, text)) = best_ws_value(&glosses, pref_analysis) {
            return (
                trim_nfc(text),
                Some(ws.to_string()),
                glosses,
            );
        }
    }
    let fallback = grammar
        .sense_glosses
        .get(sense_guid)
        .and_then(|g| trim_nfc(g));
    (fallback, None, BTreeMap::new())
}

#[derive(Default)]
struct RowAccumulator {
    drafts: Vec<RowDraft>,
    by_identity: BTreeMap<IdentityKey, usize>,
}

impl RowAccumulator {
    fn push(&mut self, draft: RowDraft) {
        if draft.entry_guid.is_some() || draft.sense_guid.is_some() || draft.msa_guid.is_some() {
            let key = (
                draft.entry_guid.clone(),
                draft.sense_guid.clone(),
                draft.msa_guid.clone(),
            );
            if let Some(&idx) = self.by_identity.get(&key) {
                self.drafts[idx].merge_from(draft);
                return;
            }
            self.by_identity.insert(key, self.drafts.len());
        }
        self.drafts.push(draft);
    }

    fn expand_and_push(
        &mut self,
        base: RowDraft,
        senses_by_msa: &[(SenseMsaRef, SenseMsaRef)],
        grammar: &Grammar,
    ) {
        if let (Some(entry_guid), Some(rep_msa)) = (&base.entry_guid, &base.msa_guid) {
            let key = (entry_guid.clone(), rep_msa.clone());
            let start = senses_by_msa.partition_point(|(k, _)| k < &key);
            let mut matched = false;
            for (k, (sense_guid, sense_msa_guid)) in &senses_by_msa[start..] {
                if k != &key {
                    break;
                }
                matched = true;
                let mut draft = base.clone();
                draft.sense_guid = Some(sense_guid.clone());
                draft.msa_guid = Some(sense_msa_guid.clone());
                let (gloss, gloss_ws, glosses) =
                    sense_catalog_glosses(grammar, entry_guid, sense_guid);
                draft.gloss = gloss;
                draft.gloss_ws = gloss_ws;
                draft.glosses = glosses;
                self.push(draft);
            }
            if matched {
                return;
            }
        }
        self.push(base);
    }

    fn finish(self) -> Vec<IndexedRow> {
        self.drafts
            .into_iter()
            .map(RowDraft::into_indexed)
            .collect()
    }
}

fn add_fs(
    grammar: &Grammar,
    fs_id: FsId,
    add_pos: bool,
    pos_display: &mut Vec<String>,
    category_keys: &mut Vec<String>,
    features: &mut Vec<String>,
) {
    let fs = grammar.fs_interner.get(fs_id);
    if add_pos {
        collect_pos_from_fs(grammar, fs, pos_display, category_keys);
    }
    collect_syn_features(grammar, fs, "", features);
}

/// Extracts one `IndexedRow` per distinct `(entryGuid, senseGuid, msaGuid)`, merging cross-stratum copies.
pub(crate) fn extract_grammar_rows(grammar: &Grammar) -> Vec<IndexedRow> {
    let mut slot_by_rule: Vec<Vec<SlotRef>> = vec![Vec::new(); grammar.mrules.len()];
    for template in &grammar.templates {
        for slot in &template.slots {
            let name = slot.name.as_deref().and_then(trim_nfc);
            let guid = slot.source_guid.as_deref().and_then(trim_nfc);
            for &rule_id in &slot.rules {
                if let Some(bucket) = slot_by_rule.get_mut(rule_id.0 as usize) {
                    bucket.push(SlotRef {
                        name: name.clone(),
                        guid: guid.clone(),
                    });
                }
            }
        }
    }

    let mut senses_by_msa: Vec<(SenseMsaRef, SenseMsaRef)> = grammar
        .sense_msas
        .iter()
        .map(|(sense_guid, (entry_guid, msa_guid))| {
            let rep = grammar.representative_msa(msa_guid).to_string();
            (
                (entry_guid.clone(), rep),
                (sense_guid.clone(), msa_guid.clone()),
            )
        })
        .collect();
    senses_by_msa.sort();

    let mut acc = RowAccumulator::default();

    for entry in &grammar.entries {
        let info = &grammar.morphemes[entry.morpheme.0 as usize];
        let is_clitic = matches!(
            entry.lexeme_morph_type,
            Some(MorphType::Clitic | MorphType::Enclitic | MorphType::Proclitic)
        );
        let kind = if is_clitic {
            MorphemeKind::Clitic
        } else {
            MorphemeKind::Root
        };
        let allomorphs = extract_entry_allomorphs(grammar, entry);
        let gloss = info.gloss.as_deref().and_then(trim_nfc);
        let form = allomorphs
            .first()
            .cloned()
            .or_else(|| info.morph_id.as_deref().and_then(trim_nfc))
            .or_else(|| gloss.clone())
            .or_else(|| trim_nfc(&entry.authored_id))
            .unwrap_or_else(|| info.xml_key.nfc().collect());

        let mut pos_display = Vec::new();
        let mut category_keys = Vec::new();
        let fs = grammar.fs_interner.get(entry.syn_fs);
        collect_pos_from_fs(grammar, fs, &mut pos_display, &mut category_keys);

        let mut features = Vec::new();
        collect_syn_features(grammar, fs, "", &mut features);
        push_mpr_features(grammar, &entry.mpr, &mut features);

        let (lexeme_form, homograph) = entry_catalog_fields(grammar, entry.source_guid.as_deref());
        let citation_form = entry
            .source_guid
            .as_deref()
            .and_then(|g| grammar.entry_citation_form(g))
            .and_then(trim_nfc);
        let base = RowDraft {
            entry_guid: entry.source_guid.clone(),
            sense_guid: None,
            msa_guid: info.source_msa_guid.clone(),
            sort_key: entry.authored_id.clone(),
            kind,
            form,
            lexeme_form,
            citation_form,
            homograph,
            allomorphs,
            gloss,
            gloss_ws: None,
            glosses: BTreeMap::new(),
            pos_display,
            category_keys,
            slot_facets: Vec::new(),
            slot_keys: Vec::new(),
            features,
        };
        acc.expand_and_push(base, &senses_by_msa, grammar);
    }

    for (rule_idx, rule) in grammar.mrules.iter().enumerate() {
        let Some(MorphemeId(mid)) = rule.morpheme() else {
            continue;
        };
        let info = &grammar.morphemes[mid as usize];
        let entry_guid = info.owner.as_ref().map(|o| o.entry_guid.clone());
        let msa_guid = info.source_msa_guid.clone();
        let is_clitic = matches!(
            rule,
            MorphRuleDef::AffixProcess(def) if grammar.affix_rule_is_clitic(def)
        );

        let (allomorphs, affix_kind) = rule
            .affix_allomorphs()
            .map(|allos| extract_affix_allomorphs(grammar, allos))
            .unwrap_or_else(|| (Vec::new(), MorphemeKind::Affix));
        let kind = if is_clitic {
            MorphemeKind::Clitic
        } else {
            affix_kind
        };
        let gloss = info.gloss.as_deref().and_then(trim_nfc);
        let form = allomorphs
            .first()
            .cloned()
            .or_else(|| rule.authored_name().and_then(trim_nfc))
            .or_else(|| info.morph_id.as_deref().and_then(trim_nfc))
            .or_else(|| gloss.clone())
            .unwrap_or_else(|| info.xml_key.nfc().collect());

        let mut pos_display = Vec::new();
        let mut category_keys = Vec::new();
        let mut features = Vec::new();
        match rule {
            MorphRuleDef::AffixProcess(def) => {
                // Derivational rules carry output POS on `out_syn_fs`; check it first, then `required_syn_fs`.
                add_fs(
                    grammar,
                    def.out_syn_fs,
                    true,
                    &mut pos_display,
                    &mut category_keys,
                    &mut features,
                );
                let had_out_pos = !pos_display.is_empty();
                let req_fs = grammar.fs_interner.get(def.required_syn_fs);
                if had_out_pos {
                    let mut ignored = Vec::new();
                    collect_pos_from_fs(grammar, req_fs, &mut ignored, &mut category_keys);
                } else {
                    collect_pos_from_fs(grammar, req_fs, &mut pos_display, &mut category_keys);
                }
                collect_syn_features(grammar, req_fs, "", &mut features);
                for allo in &def.allomorphs {
                    add_fs(
                        grammar,
                        allo.required_syn_fs,
                        false,
                        &mut pos_display,
                        &mut category_keys,
                        &mut features,
                    );
                    push_mpr_features(grammar, &allo.required_mpr, &mut features);
                    push_mpr_features(grammar, &allo.out_mpr, &mut features);
                }
            }
            MorphRuleDef::Realizational(def) => {
                add_fs(
                    grammar,
                    def.required_syn_fs,
                    true,
                    &mut pos_display,
                    &mut category_keys,
                    &mut features,
                );
                add_fs(
                    grammar,
                    def.real_fs,
                    false,
                    &mut pos_display,
                    &mut category_keys,
                    &mut features,
                );
                for allo in &def.allomorphs {
                    add_fs(
                        grammar,
                        allo.required_syn_fs,
                        false,
                        &mut pos_display,
                        &mut category_keys,
                        &mut features,
                    );
                    push_mpr_features(grammar, &allo.required_mpr, &mut features);
                    push_mpr_features(grammar, &allo.out_mpr, &mut features);
                }
            }
            MorphRuleDef::Compounding(_) => {}
        }

        let mut slot_facets = Vec::new();
        let mut slot_keys = Vec::new();
        if let Some(slots) = slot_by_rule.get(rule_idx) {
            for slot_ref in slots {
                if let Some(label) = slot_ref.name.clone().or_else(|| slot_ref.guid.clone()) {
                    push_unique(&mut slot_facets, label);
                }
                if let Some(n) = &slot_ref.name {
                    push_unique(&mut slot_keys, n.clone());
                }
                if let Some(g) = &slot_ref.guid {
                    push_unique(&mut slot_keys, g.clone());
                }
            }
        }

        let (lexeme_form, homograph) = entry_catalog_fields(grammar, entry_guid.as_deref());
        let citation_form = entry_guid
            .as_deref()
            .and_then(|g| grammar.entry_citation_form(g))
            .and_then(trim_nfc);
        let base = RowDraft {
            entry_guid,
            sense_guid: None,
            msa_guid,
            sort_key: info.xml_key.nfc().collect(),
            kind,
            form,
            lexeme_form,
            citation_form,
            homograph,
            allomorphs,
            gloss,
            gloss_ws: None,
            glosses: BTreeMap::new(),
            pos_display,
            category_keys,
            slot_facets,
            slot_keys,
            features,
        };
        acc.expand_and_push(base, &senses_by_msa, grammar);
    }

    acc.finish()
}

pub(super) fn build_supplied_rows(session: &Session, slot_idx: usize) -> Vec<IndexedRow> {
    let Ok(lexicon) = session.lexicon_of(slot_idx) else {
        return Vec::new();
    };
    let snapshot = lexicon.snapshot();
    let catalog = lexicon.catalog();
    let mut out = Vec::new();
    for entry in snapshot.entries() {
        if !matches!(entry.state, ValidationState::Active) {
            continue;
        }
        let Some(form) = trim_nfc(&entry.stem) else {
            continue;
        };
        let gloss = trim_nfc(&entry.gloss);
        let mut pos_display = Vec::new();
        let mut category_keys = Vec::new();
        let mut features = Vec::new();
        for sig_id in &entry.signatures {
            if let Some(resolved) = catalog.resolved(sig_id) {
                if let Some(pos) = &resolved.signature.pos {
                    let lbl = trim_nfc(&pos.label).or_else(|| trim_nfc(&pos.id));
                    if let Some(l) = lbl {
                        push_unique(&mut pos_display, l.clone());
                        push_unique(&mut category_keys, l);
                    }
                    if let Some(id) = trim_nfc(&pos.id) {
                        push_unique(&mut category_keys, id);
                    }
                }
                collect_canonical_features(&resolved.signature.features, "", &mut features);
                for mpr in &resolved.signature.mpr {
                    if let Some(lbl) = trim_nfc(&mpr.label).or_else(|| trim_nfc(&mpr.id)) {
                        push_unique(&mut features, lbl);
                    }
                }
            }
        }
        out.push(IndexedRow {
            entry_guid: Some(entry.id.as_str().to_string()),
            sense_guid: None,
            msa_guid: None,
            sort_key: entry.id.as_str().to_string(),
            kind: MorphemeKind::Root,
            form,
            lexeme_form: None,
            citation_form: None,
            homograph: None,
            allomorphs: Vec::new(),
            gloss,
            gloss_ws: None,
            glosses: BTreeMap::new(),
            category: (!pos_display.is_empty()).then(|| pos_display.join(", ")),
            category_keys,
            slot: None,
            slot_facets: Vec::new(),
            slot_keys: Vec::new(),
            features,
        });
    }
    out
}
