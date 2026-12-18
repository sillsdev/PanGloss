//! Syntactic (POS + head) and phonological feature systems, plus the part-of-speech tree, ported from `HCLoader`'s `LoadLanguage`/`LoadFeatureSystem`/`GetInflClass`.

use hashbrown::HashMap;
use pg_snapshot::ImportWarningCode;

use pg_featstruct::{
    FeatId, FeatureStruct, FeatureStructBuilder, FeatureValue, Interner, SymbolBits,
};

use pg_snapshot::feature::{
    ClosedFeature, ComplexFeature, FeatureStructure, FeatureSystem, FeatureValueKind,
};
use pg_snapshot::morphology::PartOfSpeech;
use pg_snapshot::{InventoryKey, InventoryKind, IssueClass, SelectionRecorder, Snapshot};

use crate::featsys::{PhonFeatureSystem, RawFeature};
use crate::model::{
    PosDisplayInfo, PosInfo, StemNameDef, StemNameId, SynFeature, SynFeatureKind, SynFeatureSystem,
};
use crate::GrammarError;

/// The part-of-speech tree, flattened three ways: a dense POS symbol bit, the descendant closure used by every required-side POS reference, and an ownership-chain walk for inflection-class defaulting.
pub(crate) struct PosTable {
    bit_of: HashMap<String, u32>,
    children_of: HashMap<String, Vec<String>>,
    parent_of: HashMap<String, String>,
    default_infl_class_of: HashMap<String, Option<String>>,
}

impl PosTable {
    /// A single POS's own bit — the output/assigned convention (stem/lex-entry POS, derivational or compound outcome POS): no descendant expansion.
    pub fn bits_single(&self, guid: &str) -> Option<SymbolBits> {
        self.bit_of.get(guid).map(|&b| {
            let mut s = SymbolBits::EMPTY;
            s.set(b);
            s
        })
    }

    /// A POS plus every descendant — the required convention used by every affix-rule/compound-side/rewrite-subrule POS requirement.
    pub fn bits_with_descendants<'a>(
        &self,
        guids: impl IntoIterator<Item = &'a str>,
    ) -> SymbolBits {
        let mut out = SymbolBits::EMPTY;
        for g in guids {
            self.add_with_descendants(g, &mut out);
        }
        out
    }

    /// Every POS guid in the tree, each with its descendants, self included, in `add_with_descendants` order.
    pub(crate) fn descendant_guids(&self, guid: &str) -> Vec<String> {
        let mut out = Vec::new();
        self.collect_descendant_guids(guid, &mut out);
        out
    }

    fn collect_descendant_guids(&self, guid: &str, out: &mut Vec<String>) {
        if self.bit_of.contains_key(guid) {
            out.push(guid.to_string());
        }
        if let Some(children) = self.children_of.get(guid) {
            for c in children {
                self.collect_descendant_guids(c, out);
            }
        }
    }

    pub(crate) fn guids(&self) -> impl Iterator<Item = &str> {
        self.bit_of.keys().map(String::as_str)
    }

    fn add_with_descendants(&self, guid: &str, out: &mut SymbolBits) {
        if let Some(&b) = self.bit_of.get(guid) {
            out.set(b);
        }
        if let Some(children) = self.children_of.get(guid) {
            for c in children {
                self.add_with_descendants(c, out);
            }
        }
    }

    /// Walks up the POS ownership chain (not the inflection-class subclass chain) from `guid`, returning the first ancestor that declares its own `default_inflection_class`.
    pub fn default_inflection_class(&self, guid: &str) -> Option<String> {
        let mut cur = guid.to_string();
        loop {
            match self.default_infl_class_of.get(&cur) {
                Some(Some(dic)) => return Some(dic.clone()),
                _ => cur = self.parent_of.get(&cur)?.clone(),
            }
        }
    }
}

/// Every part of speech at every depth: FieldWorks subcategories (`SubPossibilitiesOS`) each take their own bit.
fn count_parts_of_speech(items: &[PartOfSpeech]) -> usize {
    items
        .iter()
        .map(|pos| 1 + count_parts_of_speech(&pos.children))
        .sum()
}

fn build_pos_table(
    items: &[PartOfSpeech],
    recorder: &mut SelectionRecorder,
) -> Result<PosTable, GrammarError> {
    let total = count_parts_of_speech(items);
    if total > crate::limits::MAX_PARTS_OF_SPEECH {
        return Err(crate::limits::parts_of_speech(
            total,
            "this project has",
            " including subcategories",
        ));
    }
    let mut bit_of = HashMap::new();
    let mut children_of = HashMap::new();
    let mut parent_of = HashMap::new();
    let mut default_infl_class_of = HashMap::new();
    #[allow(clippy::too_many_arguments)]
    fn walk(
        items: &[PartOfSpeech],
        parent: Option<&str>,
        bit_of: &mut HashMap<String, u32>,
        children_of: &mut HashMap<String, Vec<String>>,
        parent_of: &mut HashMap<String, String>,
        default_infl_class_of: &mut HashMap<String, Option<String>>,
        recorder: &mut SelectionRecorder,
    ) -> Result<(), GrammarError> {
        for pos in items {
            let key = InventoryKey::object(InventoryKind::PartOfSpeech, pos.guid.clone());
            recorder.considered(key.clone());
            let bit = bit_of.len() as u32;
            bit_of.insert(pos.guid.clone(), bit);
            default_infl_class_of.insert(pos.guid.clone(), pos.default_inflection_class.clone());
            if let Some(p) = parent {
                parent_of.insert(pos.guid.clone(), p.to_string());
            }
            children_of.insert(
                pos.guid.clone(),
                pos.children.iter().map(|c| c.guid.clone()).collect(),
            );
            recorder.selected(key.clone());
            recorder.represented(key);
            walk(
                &pos.children,
                Some(&pos.guid),
                bit_of,
                children_of,
                parent_of,
                default_infl_class_of,
                recorder,
            )?;
        }
        Ok(())
    }
    walk(
        items,
        None,
        &mut bit_of,
        &mut children_of,
        &mut parent_of,
        &mut default_infl_class_of,
        recorder,
    )?;
    Ok(PosTable {
        bit_of,
        children_of,
        parent_of,
        default_infl_class_of,
    })
}

/// The FieldWorks GOLD catalog id of Proper noun, as `CatalogSourceId` holds it.
const GOLD_PROPER_NOUN: &str = "ProperNoun";

/// Feature 0 is POS symbols; feature 1 is the head complex feature, always present here (unlike the XML loader's presence gate); LCM has no foot-feature concept, so none is built.
pub(crate) fn build_syn_features(
    snapshot: &Snapshot,
    recorder: &mut SelectionRecorder,
) -> Result<(SynFeatureSystem, PosTable), GrammarError> {
    let pos_table = build_pos_table(&snapshot.morphology.parts_of_speech, recorder)?;

    let mut pos_symbols: Vec<(String, String)> = Vec::new();
    let mut proper_noun_pos: Vec<String> = Vec::new();
    let mut pos_info: Vec<PosInfo> = Vec::new();
    let mut pos_display: Vec<PosDisplayInfo> = Vec::new();
    let clean = |s: &str| {
        let t = s.trim();
        (!t.is_empty()).then(|| t.to_string())
    };
    let descriptions = &snapshot.morphology.descriptions;
    fn collect(
        items: &[PartOfSpeech],
        parent: Option<(u32, &str)>,
        under_proper_noun: bool,
        clean: &dyn Fn(&str) -> Option<String>,
        descriptions: &std::collections::BTreeMap<String, String>,
        out: &mut Vec<(String, String)>,
        proper: &mut Vec<String>,
        info: &mut Vec<PosInfo>,
        display: &mut Vec<PosDisplayInfo>,
    ) {
        for pos in items {
            let is_proper =
                under_proper_noun || pos.catalog_source_id.as_deref() == Some(GOLD_PROPER_NOUN);
            let bit = out.len() as u32;
            out.push((pos.guid.clone(), pos.abbreviation.clone()));
            let abbreviation = clean(&pos.abbreviation);
            let description = descriptions
                .get(&pos.guid)
                .map(String::as_str)
                .and_then(clean);
            if abbreviation.is_some() || description.is_some() {
                display.push(PosDisplayInfo {
                    xml_id: pos.guid.clone(),
                    abbreviation,
                    description,
                });
            }
            if is_proper {
                proper.push(pos.guid.clone());
            }
            info.push(PosInfo {
                bit,
                guid: Some(pos.guid.clone()),
                id: pos.guid.clone(),
                name: (!pos.name.is_empty()).then(|| pos.name.clone()),
                abbreviation: pos.abbreviation.clone(),
                parent_bit: parent.map(|(b, _)| b),
                parent_guid: parent.map(|(_, g)| g.to_string()),
            });
            collect(
                &pos.children,
                Some((bit, pos.guid.as_str())),
                is_proper,
                clean,
                descriptions,
                out,
                proper,
                info,
                display,
            );
        }
    }
    collect(
        &snapshot.morphology.parts_of_speech,
        None,
        false,
        &clean,
        descriptions,
        &mut pos_symbols,
        &mut proper_noun_pos,
        &mut pos_info,
        &mut pos_display,
    );

    let pos_key = InventoryKey::synthetic(InventoryKind::FeatureDefinition, "__pos__");
    recorder.synthesized(pos_key.clone());
    recorder.considered(pos_key.clone());
    recorder.selected(pos_key.clone());
    recorder.represented(pos_key);
    let mut features = vec![SynFeature {
        xml_id: "__pos__".into(),
        name: "partsOfSpeech".into(),
        kind: SynFeatureKind::Symbolic {
            symbols: pos_symbols,
            default_symbol: None,
        },
    }];
    let head = FeatId(features.len() as u16);
    let head_key = InventoryKey::synthetic(InventoryKind::FeatureDefinition, "__head__");
    recorder.synthesized(head_key.clone());
    recorder.considered(head_key.clone());
    recorder.selected(head_key.clone());
    recorder.represented(head_key);
    features.push(SynFeature {
        xml_id: "__head__".into(),
        name: "head".into(),
        kind: SynFeatureKind::Complex,
    });

    load_feature_system_into(
        &snapshot.feature_systems.morphosyntactic,
        &mut features,
        recorder,
    )?;

    let mut system = SynFeatureSystem::new(features, FeatId(0), Some(head), None);
    system.set_proper_noun_pos(proper_noun_pos);
    system.set_pos_info(pos_info);
    system.set_pos_display(pos_display);
    Ok((system, pos_table))
}

fn load_feature_system_into(
    fs: &FeatureSystem,
    features: &mut Vec<SynFeature>,
    recorder: &mut SelectionRecorder,
) -> Result<(), GrammarError> {
    for cf in &fs.closed_features {
        push_closed(cf, features, recorder)?;
    }
    for cf in &fs.complex_features {
        push_complex(cf, features, recorder);
    }
    Ok(())
}

fn push_closed(
    cf: &ClosedFeature,
    features: &mut Vec<SynFeature>,
    recorder: &mut SelectionRecorder,
) -> Result<(), GrammarError> {
    let key = InventoryKey::object(InventoryKind::FeatureDefinition, cf.guid.clone());
    recorder.considered(key.clone());
    crate::limits::check_feature_values(
        "morphosyntactic feature",
        &cf.name,
        &cf.guid,
        cf.values.len(),
    )?;
    let symbols = cf
        .values
        .iter()
        .map(|v| (v.guid.clone(), v.abbreviation.clone()))
        .collect();
    features.push(SynFeature {
        xml_id: cf.guid.clone(),
        name: cf.abbreviation.clone(),
        kind: SynFeatureKind::Symbolic {
            symbols,
            default_symbol: None,
        },
    });
    recorder.selected(key.clone());
    recorder.represented(key);
    for v in &cf.values {
        let vkey = InventoryKey::object(InventoryKind::FeatureValue, v.guid.clone());
        recorder.considered(vkey.clone());
        recorder.selected(vkey.clone());
        recorder.represented(vkey);
    }
    Ok(())
}

fn push_complex(
    cf: &ComplexFeature,
    features: &mut Vec<SynFeature>,
    recorder: &mut SelectionRecorder,
) {
    let key = InventoryKey::object(InventoryKind::FeatureDefinition, cf.guid.clone());
    recorder.considered(key.clone());
    features.push(SynFeature {
        xml_id: cf.guid.clone(),
        name: cf.abbreviation.clone(),
        kind: SynFeatureKind::Complex,
    });
    recorder.selected(key.clone());
    recorder.represented(key);
}

/// Only closed (symbolic) phonological features are representable, matching legacy HC-XML; a snapshot with authored complex features gets a warning and they are dropped.
pub(crate) fn build_phon_features(
    snapshot: &Snapshot,
    recorder: &mut SelectionRecorder,
) -> Result<PhonFeatureSystem, GrammarError> {
    let fs = &snapshot.feature_systems.phonological;
    for cf in &fs.complex_features {
        recorder.considered(InventoryKey::object(
            InventoryKind::FeatureDefinition,
            cf.guid.clone(),
        ));
    }
    if !fs.complex_features.is_empty() {
        for cf in &fs.complex_features {
            let key = InventoryKey::object(InventoryKind::FeatureDefinition, cf.guid.clone());
            recorder.selected(key.clone());
            super::inventory::reject(
                recorder,
                snapshot,
                key,
                ImportWarningCode::PhonComplexFeatureUnsupported,
                IssueClass::UnrepresentableForHc,
                format!(
                    "Complex phonological feature '{}' is not supported and was ignored.",
                    cf.name
                ),
            );
        }
    }
    let mut raw = Vec::with_capacity(fs.closed_features.len());
    for cf in &fs.closed_features {
        let key = InventoryKey::object(InventoryKind::FeatureDefinition, cf.guid.clone());
        recorder.considered(key.clone());
        crate::limits::check_feature_values(
            "phonological feature",
            &cf.name,
            &cf.guid,
            cf.values.len(),
        )?;
        raw.push(RawFeature {
            xml_id: cf.guid.clone(),
            name: cf.abbreviation.clone(),
            symbols: cf
                .values
                .iter()
                .map(|v| (v.guid.clone(), v.abbreviation.clone()))
                .collect(),
            default_symbol: None,
        });
        recorder.selected(key.clone());
        recorder.represented(key);
        for v in &cf.values {
            let vkey = InventoryKey::object(InventoryKind::FeatureValue, v.guid.clone());
            recorder.considered(vkey.clone());
            recorder.selected(vkey.clone());
            recorder.represented(vkey);
        }
    }
    Ok(PhonFeatureSystem::from_raw(raw)?)
}

/// Builds a `{POS, head}` feature struct for the syntactic domain from a resolved POS symbol set and an optional, already-resolved morphosyntactic `FeatureStructure`.
pub(crate) fn build_syn_fs(
    syn: &SynFeatureSystem,
    pos_bits: Option<SymbolBits>,
    ms_features: Option<&FeatureStructure>,
) -> Result<FeatureStruct, String> {
    let mut b = FeatureStructBuilder::new();
    if let Some(bits) = pos_bits {
        b.add(syn.pos, FeatureValue::Symbolic(bits));
    }
    if let (Some(head), Some(fs)) = (syn.head, ms_features) {
        if !fs.values.is_empty() {
            b.add(
                head,
                FeatureValue::Complex(load_syn_feature_structure(fs, syn)?),
            );
        }
    }
    Ok(b.build())
}

/// Port of `LoadFeatureStruct` for the syntactic feature system (recursive complex features).
pub(crate) fn load_syn_feature_structure(
    fs: &FeatureStructure,
    syn: &SynFeatureSystem,
) -> Result<FeatureStruct, String> {
    let mut b = FeatureStructBuilder::new();
    for v in &fs.values {
        let feat_id = syn
            .feature_by_xml_id(&v.feature)
            .ok_or_else(|| format!("unknown morphosyntactic feature {:?}", v.feature))?;
        match &v.value {
            FeatureValueKind::Closed { value } => {
                let idx = syn.symbol_index(feat_id, value).ok_or_else(|| {
                    format!("unknown feature value {value:?} on feature {:?}", v.feature)
                })?;
                let mut bits = SymbolBits::EMPTY;
                bits.set(idx);
                b.add(feat_id, FeatureValue::Symbolic(bits));
            }
            FeatureValueKind::Complex { value } => {
                let nested = load_syn_feature_structure(value, syn)?;
                b.add(feat_id, FeatureValue::Complex(nested));
            }
        }
    }
    Ok(b.build())
}

/// Each non-empty `<StemName>` region becomes a `{POS (self + descendants), head}` feature struct; a `StemName` with zero non-empty regions is dropped entirely.
#[allow(clippy::too_many_arguments)]
pub(crate) fn build_stem_names(
    snapshot: &Snapshot,
    syn: &SynFeatureSystem,
    pos: &PosTable,
    fs_interner: &mut Interner<FeatureStruct>,
    recorder: &mut SelectionRecorder,
) -> (Vec<StemNameDef>, HashMap<String, StemNameId>) {
    let mut defs = Vec::new();
    let mut by_guid = HashMap::new();

    #[allow(clippy::too_many_arguments)]
    fn walk(
        snapshot: &Snapshot,
        items: &[PartOfSpeech],
        syn: &SynFeatureSystem,
        pos: &PosTable,
        fs_interner: &mut Interner<FeatureStruct>,
        defs: &mut Vec<StemNameDef>,
        by_guid: &mut HashMap<String, StemNameId>,
        recorder: &mut SelectionRecorder,
    ) {
        for p in items {
            for sn in &p.stem_names {
                let key = InventoryKey::object(InventoryKind::StemName, sn.guid.clone());
                recorder.considered(key.clone());
                let regions: Vec<_> = sn.regions.iter().filter(|r| !r.values.is_empty()).collect();
                if regions.is_empty() {
                    recorder.selected(key.clone());
                    super::inventory::reject(
                        recorder,
                        snapshot,
                        key,
                        ImportWarningCode::StemNameEmptyRegions,
                        IssueClass::UnrepresentableForHc,
                        "stem name has zero non-empty regions",
                    );
                    continue;
                }
                recorder.selected(key.clone());
                let pos_bits = pos.bits_with_descendants(std::iter::once(p.guid.as_str()));
                let mut region_ids = Vec::with_capacity(regions.len());
                let mut ok = true;
                for r in regions {
                    match build_syn_fs(syn, Some(pos_bits), Some(r)) {
                        Ok(fs) => region_ids.push(fs_interner.intern(fs)),
                        Err(e) => {
                            super::inventory::reject(
                                recorder,
                                snapshot,
                                key.clone(),
                                ImportWarningCode::StemNameBuildFailed,
                                IssueClass::UnrepresentableForHc,
                                format!("stem name {:?}: {e}; skipped", sn.guid),
                            );
                            ok = false;
                            break;
                        }
                    }
                }
                if !ok {
                    continue;
                }
                let id = StemNameId(defs.len() as u32);
                by_guid.insert(sn.guid.clone(), id);
                defs.push(StemNameDef {
                    xml_id: sn.guid.clone(),
                    name: Some(sn.name.clone()),
                    regions: region_ids,
                });
                recorder.represented(key);
            }
            walk(
                snapshot,
                &p.children,
                syn,
                pos,
                fs_interner,
                defs,
                by_guid,
                recorder,
            );
        }
    }
    walk(
        snapshot,
        &snapshot.morphology.parts_of_speech,
        syn,
        pos,
        fs_interner,
        &mut defs,
        &mut by_guid,
        recorder,
    );
    (defs, by_guid)
}
