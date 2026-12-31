//! Ids for parts of speech, features and MPR features, and the elements that declare them.

use std::collections::HashMap;
use std::fmt::Write as _;

use pg_snapshot::{FeatureStructure, FeatureSystem, FeatureValueKind, LexEntry, PartOfSpeech};

use super::text::{esc, xml_id};
use super::Exporter;
use crate::compile::snapshot_text::best_ws;

#[derive(Default)]
pub(super) struct FeatureIds {
    pub(super) feature: HashMap<String, String>,
    pub(super) value: HashMap<String, (String, String)>,
}

impl<'a> Exporter<'a> {
    pub(super) fn parts_of_speech(&mut self) -> String {
        fn walk<'a>(
            pos: &'a PartOfSpeech,
            order: &mut Vec<&'a PartOfSpeech>,
            family: &mut HashMap<&'a str, Vec<&'a str>>,
        ) -> Vec<&'a str> {
            order.push(pos);
            let mut all = vec![pos.guid.as_str()];
            for child in &pos.children {
                all.extend(walk(child, order, family));
            }
            family.insert(pos.guid.as_str(), all.clone());
            all
        }
        let mut order = Vec::new();
        let mut family = HashMap::new();
        for pos in &self.s.morphology.parts_of_speech {
            walk(pos, &mut order, &mut family);
        }
        self.pos_family = family;
        if order.is_empty() {
            self.refuse(
                "no_parts_of_speech",
                "HC XML needs at least one part of speech",
            );
        }
        let mut out = String::from("<PartsOfSpeech>\n");
        for pos in order {
            let id = xml_id("pos", &pos.guid);
            let _ = writeln!(
                out,
                "<PartOfSpeech id=\"{id}\"><Name>{}</Name></PartOfSpeech>",
                esc(&pos.name)
            );
            self.pos_ids.insert(pos.guid.as_str(), id);
            if !pos.inflection_classes.is_empty()
                || pos.default_inflection_class.is_some()
                || !pos.stem_names.is_empty()
            {
                self.refuse(
                    "pos_detail_unsupported",
                    format!(
                        "part of speech {:?} has inflection classes or stem names",
                        pos.name
                    ),
                );
            }
        }
        out.push_str("</PartsOfSpeech>\n");
        out
    }

    pub(super) fn feature_system(&mut self, phonological: bool) -> String {
        let system: &FeatureSystem = if phonological {
            &self.s.feature_systems.phonological
        } else {
            &self.s.feature_systems.morphosyntactic
        };
        let (fp, vp, tag, label) = if phonological {
            ("pf", "pfv", "PhonologicalFeatureSystem", "phonological")
        } else {
            ("hf", "hfv", "HeadFeatures", "morphosyntactic")
        };
        if !system.complex_features.is_empty() {
            self.refuse(
                "complex_features_unsupported",
                format!("the {label} feature system has complex features"),
            );
        }
        if system.closed_features.is_empty() {
            return String::new();
        }
        let mut ids = FeatureIds::default();
        let mut out = format!("<{tag}>\n");
        for f in &system.closed_features {
            let fid = xml_id(fp, &f.guid);
            let _ = write!(
                out,
                "<SymbolicFeature id=\"{fid}\"><Name>{}</Name><Symbols>",
                esc(&f.abbreviation)
            );
            for v in &f.values {
                let vid = xml_id(vp, &v.guid);
                let _ = write!(
                    out,
                    "<Symbol id=\"{vid}\">{}</Symbol>",
                    esc(&v.abbreviation)
                );
                ids.value.insert(v.guid.clone(), (fid.clone(), vid));
            }
            out.push_str("</Symbols></SymbolicFeature>\n");
            ids.feature.insert(f.guid.clone(), fid);
        }
        let _ = writeln!(out, "</{tag}>");
        if phonological {
            self.ph = ids;
        } else {
            self.ms = ids;
        }
        out
    }

    pub(super) fn feature_values(
        &mut self,
        fs: &FeatureStructure,
        phonological: bool,
        what: &str,
    ) -> String {
        let mut out = String::new();
        for v in &fs.values {
            let ids = if phonological { &self.ph } else { &self.ms };
            let feature_id = ids.feature.get(&v.feature).cloned();
            let value = match &v.value {
                FeatureValueKind::Closed { value } => ids.value.get(value).cloned(),
                FeatureValueKind::Complex { .. } => None,
            };
            match (feature_id, value) {
                (Some(f), Some((owner, sym))) if owner == f => {
                    let _ = write!(
                        out,
                        "<FeatureValue feature=\"{f}\" symbolValues=\"{sym}\" />"
                    );
                }
                _ => self.refuse(
                    "feature_value_unsupported",
                    format!(
                        "{what}: feature {:?} is complex, unknown or paired with a value of another feature",
                        v.feature
                    ),
                ),
            }
        }
        out
    }

    /// Exception features and irregular inflection types, each in the group `HCLoader` matches them by.
    pub(super) fn mpr_features(&mut self) -> String {
        let m = &self.s.morphology;
        let exception: Vec<(&'a str, &'a str)> = m
            .exception_features
            .iter()
            .map(|f| (f.guid.as_str(), f.name.as_str()))
            .collect();
        let infl_types: Vec<(&'a str, &'a str)> = m
            .lex_entry_infl_types
            .iter()
            .map(|t| (t.guid.as_str(), t.name.as_str()))
            .collect();
        let mut features = String::new();
        let mut groups = String::new();
        for (group, members) in [
            ("exceptionFeatures", exception),
            ("lexEntryInflTypes", infl_types),
        ] {
            let mut ids = Vec::new();
            for (guid, name) in members {
                let id = xml_id("mpr", guid);
                let _ = writeln!(
                    features,
                    "<MorphologicalPhonologicalRuleFeature id=\"{id}\">{}</MorphologicalPhonologicalRuleFeature>",
                    esc(name)
                );
                self.mpr_ids.insert(guid, id.clone());
                ids.push(id);
            }
            if !ids.is_empty() {
                let _ = writeln!(
                    groups,
                    "<MorphologicalPhonologicalRuleFeatureGroup matchType=\"all\" features=\"{}\"><Name>{group}</Name></MorphologicalPhonologicalRuleFeatureGroup>",
                    ids.join(" ")
                );
            }
        }
        if features.is_empty() {
            return String::new();
        }
        format!("<MorphologicalPhonologicalRuleFeatures>\n{features}{groups}</MorphologicalPhonologicalRuleFeatures>\n")
    }

    pub(super) fn mpr_list(&mut self, guids: &[String], what: &str) -> String {
        let mut ids = Vec::new();
        for g in guids {
            match self.mpr_ids.get(g.as_str()) {
                Some(id) => ids.push(id.clone()),
                None => self.refuse(
                    "unknown_exception_feature",
                    format!("{what}: exception feature {g:?} is not in the snapshot"),
                ),
            }
        }
        ids.join(" ")
    }

    pub(super) fn pos_list(&mut self, guids: &[&str], descendants: bool, what: &str) -> String {
        let mut ids: Vec<String> = Vec::new();
        for g in guids {
            let members: Vec<&str> = if descendants {
                self.pos_family.get(g).cloned().unwrap_or_default()
            } else if self.pos_ids.contains_key(g) {
                vec![*g]
            } else {
                Vec::new()
            };
            if members.is_empty() {
                self.refuse(
                    "unknown_part_of_speech",
                    format!("{what}: part of speech {g:?} is not in the snapshot"),
                );
            }
            for m in members {
                if let Some(id) = self.pos_ids.get(m) {
                    if !ids.contains(id) {
                        ids.push(id.clone());
                    }
                }
            }
        }
        ids.join(" ")
    }

    pub(super) fn gloss_of(&self, entry: &LexEntry, msa: &str) -> Option<String> {
        entry
            .senses
            .iter()
            .find(|s| s.msa.as_deref() == Some(msa))
            .and_then(|s| best_ws(&s.gloss, self.analysis_ws))
            .map(str::to_string)
    }

    pub(super) fn msa_features(
        &mut self,
        fs: &Option<FeatureStructure>,
        tag: &str,
        what: &str,
    ) -> String {
        match fs {
            Some(fs) if !fs.values.is_empty() => {
                let values = self.feature_values(fs, false, what);
                format!("<{tag}>{values}</{tag}>")
            }
            _ => String::new(),
        }
    }
}
