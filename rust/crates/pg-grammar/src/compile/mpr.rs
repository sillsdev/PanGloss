//! MPR feature groups: inflection classes, exception features, and lexEntryInflTypes, all populating one shared feature space — the entire set of `MprGroup`s a `compile_project`-built grammar ever has.

use hashbrown::HashMap;

use pg_snapshot::morphology::{InflectionClass, PartOfSpeech};
use pg_snapshot::{InventoryKey, InventoryKind, SelectionRecorder, Snapshot};

use crate::model::{MprFeatureDef, MprGroup, MprGroupMatchType, MprGroupOutput, MprId, MprSet};
use crate::GrammarError;

pub(crate) struct MprTables {
    pub mpr_names: Vec<String>,
    pub mpr_features: Vec<MprFeatureDef>,
    pub mpr_groups: Vec<MprGroup>,
    /// Inflection class guid -> its own bit (HCLoader.cs:571-577 `LoadMprFeature`).
    pub infl_class_bit: HashMap<String, MprId>,
    /// Inflection class guid -> direct subclass guids, for the required side's descendant-closure expansion.
    pub infl_class_children: HashMap<String, Vec<String>>,
    pub exception_feature_bit: HashMap<String, MprId>,
    pub lex_entry_infl_type_bit: HashMap<String, MprId>,
}

impl MprTables {
    /// A single inflection class's own bit, no descendant expansion — the output/to side convention.
    pub fn infl_class_single(&self, guid: &str) -> Option<MprSet> {
        self.infl_class_bit.get(guid).map(|&b| {
            let mut s = MprSet::EMPTY;
            s.insert(b);
            s
        })
    }

    /// An inflection class plus every recursive subclass — the required/from side convention.
    pub fn infl_class_with_descendants(&self, guid: &str) -> Option<MprSet> {
        let bit = *self.infl_class_bit.get(guid)?;
        let mut set = MprSet::EMPTY;
        set.insert(bit);
        self.add_descendants(guid, &mut set);
        Some(set)
    }

    fn add_descendants(&self, guid: &str, set: &mut MprSet) {
        if let Some(children) = self.infl_class_children.get(guid) {
            for child in children {
                if let Some(&bit) = self.infl_class_bit.get(child) {
                    set.insert(bit);
                }
                self.add_descendants(child, set);
            }
        }
    }

    /// An inflection class and its recursive subclasses, self included, as `infl_class_with_descendants` expands them.
    pub(crate) fn infl_class_descendant_guids(&self, guid: &str) -> Vec<String> {
        if !self.infl_class_bit.contains_key(guid) {
            return Vec::new();
        }
        let mut out = vec![guid.to_string()];
        self.collect_infl_class_descendants(guid, &mut out);
        out
    }

    fn collect_infl_class_descendants(&self, guid: &str, out: &mut Vec<String>) {
        if let Some(children) = self.infl_class_children.get(guid) {
            for child in children {
                if self.infl_class_bit.contains_key(child) {
                    out.push(child.clone());
                }
                self.collect_infl_class_descendants(child, out);
            }
        }
    }

    pub(crate) fn infl_class_guids(&self) -> impl Iterator<Item = &str> {
        self.infl_class_bit.keys().map(String::as_str)
    }

    pub fn exception_feature(&self, guid: &str) -> Option<MprSet> {
        self.exception_feature_bit.get(guid).map(|&b| {
            let mut s = MprSet::EMPTY;
            s.insert(b);
            s
        })
    }

    pub fn lex_entry_infl_type(&self, guid: &str) -> Option<MprSet> {
        self.lex_entry_infl_type_bit.get(guid).map(|&b| {
            let mut s = MprSet::EMPTY;
            s.insert(b);
            s
        })
    }

    /// A rule/exception feature reference: resolves against either the inflection-class or exception-feature registry, or `None` for a dangling reference the caller warns and skips.
    pub fn rule_feature(&self, guid: &str) -> Option<MprSet> {
        self.infl_class_single(guid)
            .or_else(|| self.exception_feature(guid))
    }
}

fn count_infl_classes_in(items: &[PartOfSpeech]) -> usize {
    fn count(ic: &InflectionClass) -> usize {
        1 + ic.children.iter().map(count).sum::<usize>()
    }
    items
        .iter()
        .map(|pos| {
            pos.inflection_classes.iter().map(count).sum::<usize>()
                + count_infl_classes_in(&pos.children)
        })
        .sum()
}

pub(crate) fn build(
    snapshot: &Snapshot,
    recorder: &mut SelectionRecorder,
) -> Result<MprTables, GrammarError> {
    let infl_classes = count_infl_classes_in(&snapshot.morphology.parts_of_speech);
    let exceptions = snapshot.morphology.exception_features.len();
    let entry_types = snapshot.morphology.lex_entry_infl_types.len();
    let total = infl_classes + exceptions + entry_types;
    if total as u64 > crate::limits::MAX_MPR_FEATURES {
        return Err(crate::limits::mpr_features(
            total,
            "this project has",
            &format!(
                " ({infl_classes} inflection classes including subclasses, {exceptions} exception features, {entry_types} entry inflection types)"
            ),
        ));
    }
    let mut mpr_names: Vec<String> = Vec::new();
    let mut mpr_features: Vec<MprFeatureDef> = Vec::new();
    let mut infl_class_bit: HashMap<String, MprId> = HashMap::new();
    let mut infl_class_children: HashMap<String, Vec<String>> = HashMap::new();
    let mut infl_members = MprSet::EMPTY;

    let descriptions = &snapshot.morphology.descriptions;
    walk_pos_infl_classes(
        &snapshot.morphology.parts_of_speech,
        descriptions,
        &mut mpr_names,
        &mut mpr_features,
        &mut infl_class_bit,
        &mut infl_class_children,
        &mut infl_members,
        recorder,
    )?;

    let mut exception_feature_bit: HashMap<String, MprId> = HashMap::new();
    let mut exception_members = MprSet::EMPTY;
    for f in &snapshot.morphology.exception_features {
        let key = InventoryKey::object(InventoryKind::RuleFeature, f.guid.clone());
        recorder.considered(key.clone());
        let id = next_bit(
            &mut mpr_names,
            &mut mpr_features,
            &f.guid,
            &f.name,
            &f.abbreviation,
            descriptions.get(&f.guid).map(String::as_str),
        )?;
        exception_feature_bit.insert(f.guid.clone(), id);
        exception_members.insert(id);
        recorder.selected(key.clone());
        recorder.represented(key);
    }

    let mut lex_entry_infl_type_bit: HashMap<String, MprId> = HashMap::new();
    let mut lex_entry_infl_type_members = MprSet::EMPTY;
    for t in &snapshot.morphology.lex_entry_infl_types {
        let key = InventoryKey::object(InventoryKind::RuleFeature, t.guid.clone());
        recorder.considered(key.clone());
        let id = next_bit(
            &mut mpr_names,
            &mut mpr_features,
            &t.guid,
            &t.name,
            &t.abbreviation,
            descriptions.get(&t.guid).map(String::as_str),
        )?;
        lex_entry_infl_type_bit.insert(t.guid.clone(), id);
        lex_entry_infl_type_members.insert(id);
        recorder.selected(key.clone());
        recorder.represented(key);
    }

    let mut mpr_groups = Vec::new();
    if !infl_members.is_empty() {
        mpr_groups.push(MprGroup {
            name: Some("inflClasses".to_string()),
            match_type: MprGroupMatchType::Any,
            output: MprGroupOutput::Overwrite,
            members: infl_members,
        });
        record_synthesized_mpr_group(recorder, "inflClasses");
    }
    if !exception_members.is_empty() {
        mpr_groups.push(MprGroup {
            name: Some("exceptionFeatures".to_string()),
            match_type: MprGroupMatchType::All,
            output: MprGroupOutput::Overwrite,
            members: exception_members,
        });
        record_synthesized_mpr_group(recorder, "exceptionFeatures");
    }
    if !lex_entry_infl_type_members.is_empty() {
        mpr_groups.push(MprGroup {
            name: Some("lexEntryInflTypes".to_string()),
            match_type: MprGroupMatchType::All,
            output: MprGroupOutput::Overwrite,
            members: lex_entry_infl_type_members,
        });
        record_synthesized_mpr_group(recorder, "lexEntryInflTypes");
    }

    Ok(MprTables {
        mpr_names,
        mpr_features,
        mpr_groups,
        infl_class_bit,
        infl_class_children,
        exception_feature_bit,
        lex_entry_infl_type_bit,
    })
}

fn clean_opt(s: Option<&str>) -> Option<String> {
    s.map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_string)
}

fn next_bit(
    mpr_names: &mut Vec<String>,
    mpr_features: &mut Vec<MprFeatureDef>,
    xml_id: &str,
    name: &str,
    abbreviation: &str,
    description: Option<&str>,
) -> Result<MprId, GrammarError> {
    let id = MprId::try_from(mpr_names.len())
        .map_err(|_| crate::limits::mpr_features(mpr_names.len(), "this project has", ""))?;
    mpr_names.push(name.to_string());
    mpr_features.push(MprFeatureDef {
        xml_id: xml_id.to_string(),
        name: name.to_string(),
        abbreviation: clean_opt(Some(abbreviation)),
        description: clean_opt(description),
    });
    Ok(id)
}

#[allow(clippy::too_many_arguments)]
fn walk_pos_infl_classes(
    items: &[PartOfSpeech],
    descriptions: &std::collections::BTreeMap<String, String>,
    mpr_names: &mut Vec<String>,
    mpr_features: &mut Vec<MprFeatureDef>,
    bit: &mut HashMap<String, MprId>,
    children: &mut HashMap<String, Vec<String>>,
    members: &mut MprSet,
    recorder: &mut SelectionRecorder,
) -> Result<(), GrammarError> {
    for pos in items {
        for ic in &pos.inflection_classes {
            add_infl_class(
                ic,
                descriptions,
                mpr_names,
                mpr_features,
                bit,
                children,
                members,
                recorder,
            )?;
        }
        walk_pos_infl_classes(
            &pos.children,
            descriptions,
            mpr_names,
            mpr_features,
            bit,
            children,
            members,
            recorder,
        )?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn add_infl_class(
    ic: &InflectionClass,
    descriptions: &std::collections::BTreeMap<String, String>,
    mpr_names: &mut Vec<String>,
    mpr_features: &mut Vec<MprFeatureDef>,
    bit: &mut HashMap<String, MprId>,
    children: &mut HashMap<String, Vec<String>>,
    members: &mut MprSet,
    recorder: &mut SelectionRecorder,
) -> Result<(), GrammarError> {
    let key = InventoryKey::object(InventoryKind::InflectionClass, ic.guid.clone());
    recorder.considered(key.clone());
    let id = next_bit(
        mpr_names,
        mpr_features,
        &ic.guid,
        &ic.name,
        &ic.abbreviation,
        descriptions.get(&ic.guid).map(String::as_str),
    )?;
    bit.insert(ic.guid.clone(), id);
    members.insert(id);
    children.insert(
        ic.guid.clone(),
        ic.children.iter().map(|c| c.guid.clone()).collect(),
    );
    recorder.selected(key.clone());
    recorder.represented(key);
    for c in &ic.children {
        add_infl_class(
            c,
            descriptions,
            mpr_names,
            mpr_features,
            bit,
            children,
            members,
            recorder,
        )?;
    }
    Ok(())
}

/// The synthesized MPR-group composite (`"inflClasses"`/`"exceptionFeatures"`/`"lexEntryInflTypes"`), distinct from the individual inflection-class/rule-feature atoms folded into it; the group itself has no authored GUID.
fn record_synthesized_mpr_group(recorder: &mut SelectionRecorder, name: &str) {
    let key = InventoryKey::synthetic(InventoryKind::RuleFeature, name);
    recorder.synthesized(key.clone());
    recorder.considered(key.clone());
    recorder.selected(key.clone());
    recorder.represented(key);
}
