//! HC XML (`HermitCrabInput.dtd`) for a snapshot, laid out as `HCLoader.cs` builds the grammar; what XML cannot carry is a named refusal.

use std::collections::HashMap;
use std::fmt::Write as _;

use pg_snapshot::{
    Allomorph, FeatureStructure, FeatureSystem, FeatureValueKind, LexEntry, MorphType, Msa,
    NaturalClass, PartOfSpeech, PhonContext, PhonologicalRule, RuleDirection, Snapshot,
};

use super::environment::{split_environment_string, tokenize};
use super::{best_ws, format_form, ws_forms};
use crate::nfd::nfd;

/// One reason the snapshot cannot be written as HC XML.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct HcXmlRefusal {
    /// Stable machine-readable code.
    pub code: &'static str,
    /// What was refused and what to change.
    pub message: String,
}

/// Every refusal found; the export either succeeds whole or fails with all of them.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{}", .refusals.iter().map(|r| format!("{}: {}", r.code, r.message)).collect::<Vec<_>>().join("\n"))]
pub struct HcXmlExportError {
    pub refusals: Vec<HcXmlRefusal>,
}

/// Every `code` an [`HcXmlRefusal`] can carry, for `--describe`.
pub const REFUSAL_CODES: &[&str] = &[
    "adhoc_prohibitions_unsupported",
    "affix_process_unsupported",
    "affix_without_form",
    "alpha_variables_unsupported",
    "boundary_without_grapheme",
    "complex_features_unsupported",
    "compound_member_features_unsupported",
    "compound_rules_unsupported",
    "context_boundary_unknown",
    "context_class_unknown",
    "context_phoneme_unknown",
    "entry_refs_unsupported",
    "environment_invalid",
    "environment_unknown",
    "export_does_not_load",
    "feature_constraints_unsupported",
    "feature_value_unsupported",
    "form_not_segmentable",
    "grapheme_collision",
    "infl_types_unsupported",
    "inflection_class_unsupported",
    "inflectional_without_slot",
    "metathesis_unsupported",
    "morph_type_unsupported",
    "morpheme_boundary_missing",
    "ms_environment_unsupported",
    "msa_equality_unsupported",
    "msa_merge_unsupported",
    "natural_class_member_unknown",
    "nested_iteration_unsupported",
    "no_parts_of_speech",
    "no_phonemes",
    "parser_parameter_unsupported",
    "pattern_form_unsupported",
    "phoneme_without_grapheme",
    "pos_detail_unsupported",
    "position_unsupported",
    "reduplication_unsupported",
    "rule_without_subrule",
    "slot_unknown",
    "stem_msa_on_affix_forms",
    "stem_name_unsupported",
    "stem_without_category",
    "unclassified_affix_unsupported",
    "unknown_exception_feature",
    "unknown_part_of_speech",
];

/// Write `snapshot` as HC XML, or refuse naming everything that cannot be expressed.
pub fn export_hc_xml(snapshot: &Snapshot) -> Result<String, HcXmlExportError> {
    let mut ex = Exporter::new(snapshot);
    let xml = ex.run();
    if ex.refusals.is_empty() {
        if let Err(e) = crate::load::load(&xml) {
            ex.refuse(
                "export_does_not_load",
                format!("the XML written does not load: {e}"),
            );
        }
    }
    if ex.refusals.is_empty() {
        Ok(xml)
    } else {
        Err(HcXmlExportError {
            refusals: ex.refusals,
        })
    }
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn xml_id(prefix: &str, guid: &str) -> String {
    let tail: String = guid
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect();
    format!("{prefix}_{tail}")
}

const NULL_BOUNDARY: &[&str] = &["^0", "*0", "&0", "\u{2205}"];
const PLUS: &str = "bdry_plus";
const NULL: &str = "bdry_null";
const ANY: &str = "nc_any";

#[derive(Default)]
struct FeatureIds {
    feature: HashMap<String, String>,
    value: HashMap<String, (String, String)>,
}

/// One affix rule, kept until strata and templates are written.
struct RuleOut {
    id: String,
    xml: String,
    slots: Vec<String>,
    stratum_rule: bool,
}

struct Exporter<'a> {
    s: &'a Snapshot,
    refusals: Vec<HcXmlRefusal>,
    default_ws: Option<&'a str>,
    analysis_ws: Option<&'a str>,
    segment_ids: HashMap<&'a str, String>,
    boundary_ids: HashMap<&'a str, String>,
    has_plus: bool,
    class_ids: HashMap<&'a str, String>,
    class_by_name: HashMap<&'a str, String>,
    pos_ids: HashMap<&'a str, String>,
    pos_family: HashMap<&'a str, Vec<&'a str>>,
    mpr_ids: HashMap<&'a str, String>,
    ms: FeatureIds,
    ph: FeatureIds,
    seq: usize,
}

impl<'a> Exporter<'a> {
    fn new(s: &'a Snapshot) -> Self {
        Exporter {
            s,
            refusals: Vec::new(),
            default_ws: s
                .project
                .vernacular_writing_systems
                .first()
                .map(String::as_str),
            analysis_ws: s
                .project
                .analysis_writing_systems
                .first()
                .map(String::as_str),
            segment_ids: HashMap::new(),
            boundary_ids: HashMap::new(),
            has_plus: false,
            class_ids: HashMap::new(),
            class_by_name: HashMap::new(),
            pos_ids: HashMap::new(),
            pos_family: HashMap::new(),
            mpr_ids: HashMap::new(),
            ms: FeatureIds::default(),
            ph: FeatureIds::default(),
            seq: 0,
        }
    }

    fn refuse(&mut self, code: &'static str, message: impl Into<String>) {
        self.refusals.push(HcXmlRefusal {
            code,
            message: message.into(),
        });
    }

    fn next_seq(&mut self) -> usize {
        self.seq += 1;
        self.seq
    }

    fn run(&mut self) -> String {
        self.check_settings();
        let mut out = String::new();
        out.push_str("<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<HermitCrabInput>\n<Language>\n");
        let _ = writeln!(out, "<Name>{}</Name>", esc(&self.s.project.name));
        let pos = self.parts_of_speech();
        out.push_str(&pos);
        let phon = self.feature_system(true);
        out.push_str(&phon);
        let head = self.feature_system(false);
        out.push_str(&head);
        let mpr = self.mpr_features();
        out.push_str(&mpr);
        let table = self.character_table();
        out.push_str(&table);
        let classes = self.natural_classes();
        out.push_str(&classes);
        let (rules_xml, rule_ids) = self.phonological_rules();
        out.push_str(&rules_xml);
        let strata = self.strata(&rule_ids);
        out.push_str(&strata);
        out.push_str("</Language>\n</HermitCrabInput>\n");
        out
    }

    fn check_settings(&mut self) {
        let m = &self.s.morphology;
        let p = &m.parser_parameters;
        let mut unsupported = Vec::new();
        if p.accept_unspecified_graphemes {
            unsupported.push("acceptUnspecifiedGraphemes");
        }
        if p.deletion_reapplications != 0 {
            unsupported.push("deletionReapplications");
        }
        if p.max_roots.is_some() {
            unsupported.push("maxRoots");
        }
        if p.make_partials_final {
            unsupported.push("makePartialsFinal");
        }
        if p.strata.as_deref().is_some_and(|s| !s.trim().is_empty()) {
            unsupported.push("strata");
        }
        if !p.compound_rule_max_applications.is_empty() {
            unsupported.push("compoundRuleMaxApplications");
        }
        if !p.compound_rule_before_compounding.is_empty() {
            unsupported.push("compoundRuleBeforeCompounding");
        }
        if !p.affix_rule_max_applications.is_empty() {
            unsupported.push("affixRuleMaxApplications");
        }
        if !p.merge_analyses {
            unsupported.push("mergeAnalyses");
        }
        if !p.guess_roots {
            unsupported.push("guessRoots");
        }
        for name in unsupported {
            self.refuse(
                "parser_parameter_unsupported",
                format!(
                    "parserParameters.{name} changes parsing in a way the HC XML export does not carry"
                ),
            );
        }
        let checks = [
            (
                !m.compound_rules.is_empty(),
                "compound_rules_unsupported",
                "compound rules",
            ),
            (
                !m.adhoc_prohibitions.is_empty()
                    || m.adhoc_prohibition_groups
                        .as_ref()
                        .is_some_and(|g| !g.is_empty()),
                "adhoc_prohibitions_unsupported",
                "ad hoc prohibitions",
            ),
            (
                !m.lex_entry_infl_types.is_empty(),
                "infl_types_unsupported",
                "irregular inflection types",
            ),
            (
                self.s
                    .lexicon
                    .msa_equality
                    .as_ref()
                    .is_some_and(|e| !e.is_empty()),
                "msa_equality_unsupported",
                "explicit MSA equality",
            ),
            (
                self.s
                    .phonology
                    .rules
                    .iter()
                    .any(|r| matches!(r, PhonologicalRule::Metathesis(_))),
                "metathesis_unsupported",
                "metathesis rules",
            ),
            (
                !self.s.phonology.feature_constraints.is_empty(),
                "feature_constraints_unsupported",
                "phonological feature constraints (alpha variables)",
            ),
            (
                self.s
                    .lexicon
                    .entries
                    .iter()
                    .any(|e| !e.entry_refs.is_empty()),
                "entry_refs_unsupported",
                "variant or complex-form entry references",
            ),
        ];
        let states_member_features = m.compound_rules.iter().any(|r| match r {
            pg_snapshot::morphology::CompoundRule::Endocentric {
                left,
                right,
                head_last,
                ..
            } => {
                let non_head = if *head_last { left } else { right };
                non_head.features.is_some()
            }
            pg_snapshot::morphology::CompoundRule::Exocentric { .. } => false,
        });
        if states_member_features {
            self.refuse(
                "compound_member_features_unsupported",
                "a compound rule states inflection features for a member (compoundRule member MsFeatures); \
                 hc.dll can carry them only as NonHeadRequiredHeadFeatures, which gates the rule but does not choose a non-head's stem name, so the export would parse differently (divergence 142)"
                    .to_string(),
            );
        }
        for (present, code, what) in checks {
            if present {
                self.refuse(
                    code,
                    format!("the snapshot has {what}; the HC XML export does not write them"),
                );
            }
        }
    }

    fn parts_of_speech(&mut self) -> String {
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

    fn feature_system(&mut self, phonological: bool) -> String {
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

    fn feature_values(&mut self, fs: &FeatureStructure, phonological: bool, what: &str) -> String {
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

    fn mpr_features(&mut self) -> String {
        let features = &self.s.morphology.exception_features;
        if features.is_empty() {
            return String::new();
        }
        let mut out = String::from("<MorphologicalPhonologicalRuleFeatures>\n");
        for f in features {
            let id = xml_id("mpr", &f.guid);
            let _ = writeln!(
                out,
                "<MorphologicalPhonologicalRuleFeature id=\"{id}\">{}</MorphologicalPhonologicalRuleFeature>",
                esc(&f.name)
            );
            self.mpr_ids.insert(f.guid.as_str(), id);
        }
        out.push_str("</MorphologicalPhonologicalRuleFeatures>\n");
        out
    }

    fn mpr_list(&mut self, guids: &[String], what: &str) -> String {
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

    fn pos_list(&mut self, guids: &[&str], descendants: bool, what: &str) -> String {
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

    fn representations(reps: &[String]) -> String {
        reps.iter()
            .map(|r| format!("<Representation>{}</Representation>", esc(r)))
            .collect()
    }

    fn character_table(&mut self) -> String {
        let mut out = String::from(
            "<CharacterDefinitionTable id=\"table\">\n<Name>Main</Name>\n<SegmentDefinitions>\n",
        );
        let mut seen: HashMap<String, String> = HashMap::new();
        let mut collisions = Vec::new();
        let mut note = |reps: &[String], who: &str| {
            for r in reps {
                if let Some(other) = seen.insert(nfd(r), who.to_string()) {
                    collisions.push(format!("{who} and {other} share the grapheme {r:?}"));
                }
            }
        };
        let phonemes = &self.s.phonology.phonemes;
        if phonemes.is_empty() {
            self.refuse("no_phonemes", "HC XML needs at least one phoneme");
        }
        for ph in phonemes {
            let reps: Vec<String> = ws_forms(&ph.representations, self.default_ws)
                .into_iter()
                .map(str::to_string)
                .collect();
            if reps.is_empty() {
                self.refuse(
                    "phoneme_without_grapheme",
                    format!("phoneme {:?} has no grapheme", ph.name),
                );
                continue;
            }
            note(&reps, &format!("phoneme {:?}", ph.name));
            let id = xml_id("seg", &ph.guid);
            let values = match &ph.features {
                Some(fs) => self.feature_values(fs, true, &format!("phoneme {:?}", ph.name)),
                None => String::new(),
            };
            let _ = writeln!(
                out,
                "<SegmentDefinition id=\"{id}\"><Representations>{}</Representations>{values}</SegmentDefinition>",
                Self::representations(&reps)
            );
            self.segment_ids.insert(ph.guid.as_str(), id);
        }
        out.push_str("</SegmentDefinitions>\n<BoundaryDefinitions>\n");
        for b in &self.s.phonology.boundary_markers {
            let reps: Vec<String> = ws_forms(&b.representations, self.default_ws)
                .into_iter()
                .map(str::to_string)
                .collect();
            if reps.is_empty() {
                self.refuse(
                    "boundary_without_grapheme",
                    format!("boundary marker {:?} has no grapheme", b.name),
                );
                continue;
            }
            note(&reps, &format!("boundary marker {:?}", b.name));
            let id = if reps.iter().any(|r| r == "+") {
                self.has_plus = true;
                PLUS.to_string()
            } else {
                xml_id("bdry", &b.guid)
            };
            let _ = writeln!(
                out,
                "<BoundaryDefinition id=\"{id}\"><Representations>{}</Representations></BoundaryDefinition>",
                Self::representations(&reps)
            );
            self.boundary_ids.insert(b.guid.as_str(), id);
        }
        if !self.has_plus {
            self.refuse(
                "morpheme_boundary_missing",
                "the snapshot has no '+' boundary marker, which every affix needs",
            );
        }
        let null_reps: Vec<String> = NULL_BOUNDARY.iter().map(|s| s.to_string()).collect();
        note(&null_reps, "the null boundary");
        note(&[".".to_string()], "the '.' boundary");
        let _ = writeln!(
            out,
            "<BoundaryDefinition id=\"{NULL}\"><Representations>{}</Representations></BoundaryDefinition>",
            Self::representations(&null_reps)
        );
        out.push_str("<BoundaryDefinition id=\"bdry_dot\"><Representations><Representation>.</Representation></Representations></BoundaryDefinition>\n");
        out.push_str("</BoundaryDefinitions>\n</CharacterDefinitionTable>\n");
        for c in collisions {
            self.refuse("grapheme_collision", c);
        }
        out
    }

    fn natural_classes(&mut self) -> String {
        let mut out = format!(
            "<NaturalClasses>\n<FeatureNaturalClass id=\"{ANY}\"><Name>Any</Name></FeatureNaturalClass>\n"
        );
        for nc in &self.s.phonology.natural_classes {
            match nc {
                NaturalClass::Segments {
                    guid,
                    name,
                    phonemes,
                    ..
                } => {
                    let id = xml_id("nc", guid);
                    let mut members = String::new();
                    for p in phonemes {
                        match self.segment_ids.get(p.as_str()) {
                            Some(seg) => {
                                let _ = write!(members, "<Segment segment=\"{seg}\" />");
                            }
                            None => self.refuse(
                                "natural_class_member_unknown",
                                format!(
                                    "natural class {name:?} lists phoneme {p:?} that has no grapheme"
                                ),
                            ),
                        }
                    }
                    let _ = writeln!(
                        out,
                        "<SegmentNaturalClass id=\"{id}\"><Name>{}</Name>{members}</SegmentNaturalClass>",
                        esc(name)
                    );
                    self.class_ids.insert(guid.as_str(), id.clone());
                    self.class_by_name.insert(name.as_str(), id);
                }
                NaturalClass::Features {
                    guid,
                    name,
                    features,
                    ..
                } => {
                    let id = xml_id("nc", guid);
                    let values =
                        self.feature_values(features, true, &format!("natural class {name:?}"));
                    let _ = writeln!(
                        out,
                        "<FeatureNaturalClass id=\"{id}\"><Name>{}</Name>{values}</FeatureNaturalClass>",
                        esc(name)
                    );
                    self.class_ids.insert(guid.as_str(), id.clone());
                    self.class_by_name.insert(name.as_str(), id);
                }
            }
        }
        out.push_str("</NaturalClasses>\n");
        out
    }

    fn context_node(&mut self, c: &PhonContext, out: &mut Vec<String>, what: &str) {
        match c {
            PhonContext::Sequence { members } => {
                for m in members {
                    self.context_node(m, out, what);
                }
            }
            PhonContext::Iteration { min, max, member } => {
                let mut inner = Vec::new();
                self.context_node(member, &mut inner, what);
                if inner
                    .iter()
                    .any(|n| n.starts_with("<OptionalSegmentSequence"))
                {
                    self.refuse(
                        "nested_iteration_unsupported",
                        format!("{what}: an iteration inside an iteration"),
                    );
                }
                if !inner.is_empty() {
                    out.push(format!(
                        "<OptionalSegmentSequence min=\"{}\" max=\"{}\">{}</OptionalSegmentSequence>",
                        (*min).max(0),
                        if *max < 0 { -1 } else { *max },
                        inner.concat()
                    ));
                }
            }
            PhonContext::Segment { phoneme } => match self.segment_ids.get(phoneme.as_str()) {
                Some(id) => out.push(format!("<Segment segment=\"{id}\" />")),
                None => self.refuse(
                    "context_phoneme_unknown",
                    format!("{what}: phoneme {phoneme:?} has no grapheme"),
                ),
            },
            PhonContext::NaturalClass {
                natural_class,
                plus_variables,
                minus_variables,
            } => {
                if !plus_variables.is_empty() || !minus_variables.is_empty() {
                    self.refuse(
                        "alpha_variables_unsupported",
                        format!("{what}: a natural class context with feature variables"),
                    );
                }
                match self.class_ids.get(natural_class.as_str()) {
                    Some(id) => out.push(format!("<SimpleContext naturalClass=\"{id}\" />")),
                    None => self.refuse(
                        "context_class_unknown",
                        format!("{what}: natural class {natural_class:?} is not in the snapshot"),
                    ),
                }
            }
            PhonContext::Boundary { marker } => match self.boundary_ids.get(marker.as_str()) {
                Some(id) => out.push(format!("<BoundaryMarker boundary=\"{id}\" />")),
                None => self.refuse(
                    "context_boundary_unknown",
                    format!("{what}: boundary marker {marker:?} has no grapheme"),
                ),
            },
            PhonContext::WordBoundary => {}
            PhonContext::Variable => self.refuse(
                "alpha_variables_unsupported",
                format!("{what}: a feature variable context"),
            ),
        }
    }

    fn sequence(&mut self, contexts: &[PhonContext], what: &str) -> String {
        let mut nodes = Vec::new();
        for c in contexts {
            self.context_node(c, &mut nodes, what);
        }
        nodes.concat()
    }

    fn context_template(&mut self, c: &PhonContext, left: bool, what: &str) -> String {
        let mut nodes = Vec::new();
        self.context_node(c, &mut nodes, what);
        let flag = match (left, edge_is_boundary(c, left)) {
            (true, true) => " initialBoundaryCondition=\"true\"",
            (false, true) => " finalBoundaryCondition=\"true\"",
            _ => "",
        };
        format!(
            "<PhoneticTemplate{flag}><PhoneticSequence>{}</PhoneticSequence></PhoneticTemplate>",
            nodes.concat()
        )
    }

    fn phonological_rules(&mut self) -> (String, Vec<String>) {
        let mut ids = Vec::new();
        let mut body = String::new();
        let rules: Vec<&PhonologicalRule> = self.s.phonology.rules.iter().collect();
        for rule in rules {
            let PhonologicalRule::Rewrite(r) = rule else {
                continue;
            };
            let what = format!("phonological rule {:?}", r.name);
            if !r.feature_constraint_variables.is_empty() {
                self.refuse(
                    "alpha_variables_unsupported",
                    format!("{what} uses feature variables"),
                );
            }
            let id = xml_id("pr", &r.guid);
            let order = match r.direction {
                RuleDirection::LeftToRight => "leftToRightIterative",
                RuleDirection::RightToLeft => "rightToLeftIterative",
                RuleDirection::Simultaneous => "simultaneous",
            };
            let input = self.sequence(&r.structural_description, &what);
            let _ = write!(
                body,
                "<PhonologicalRule id=\"{id}\" multipleApplicationOrder=\"{order}\">\n<Name>{}</Name>\n<PhoneticInput>",
                esc(&r.name)
            );
            if !input.is_empty() {
                let _ = write!(body, "<PhoneticSequence>{input}</PhoneticSequence>");
            }
            body.push_str("</PhoneticInput>\n<PhonologicalSubrules>\n");
            if r.right_hand_sides.is_empty() {
                self.refuse(
                    "rule_without_subrule",
                    format!("{what} has no right-hand side"),
                );
            }
            for rhs in &r.right_hand_sides {
                let mut attrs = String::new();
                if !rhs.required_parts_of_speech.is_empty() {
                    let refs: Vec<&str> = rhs
                        .required_parts_of_speech
                        .iter()
                        .map(String::as_str)
                        .collect();
                    let list = self.pos_list(&refs, true, &what);
                    let _ = write!(attrs, " requiredPartsOfSpeech=\"{list}\"");
                }
                if !rhs.required_rule_features.is_empty() {
                    let list = self.mpr_list(&rhs.required_rule_features, &what);
                    let _ = write!(attrs, " requiredMPRFeatures=\"{list}\"");
                }
                if !rhs.excluded_rule_features.is_empty() {
                    let list = self.mpr_list(&rhs.excluded_rule_features, &what);
                    let _ = write!(attrs, " excludedMPRFeatures=\"{list}\"");
                }
                let output = self.sequence(&rhs.structural_change, &what);
                let _ = write!(body, "<PhonologicalSubrule{attrs}>\n<PhoneticOutput>");
                if !output.is_empty() {
                    let _ = write!(body, "<PhoneticSequence>{output}</PhoneticSequence>");
                }
                body.push_str("</PhoneticOutput>\n");
                if rhs.left_context.is_some() || rhs.right_context.is_some() {
                    body.push_str("<Environment>");
                    if let Some(left) = &rhs.left_context {
                        let t = self.context_template(left, true, &what);
                        let _ = write!(body, "<LeftEnvironment>{t}</LeftEnvironment>");
                    }
                    if let Some(right) = &rhs.right_context {
                        let t = self.context_template(right, false, &what);
                        let _ = write!(body, "<RightEnvironment>{t}</RightEnvironment>");
                    }
                    body.push_str("</Environment>\n");
                }
                body.push_str("</PhonologicalSubrule>\n");
            }
            body.push_str("</PhonologicalSubrules>\n</PhonologicalRule>\n");
            ids.push(id);
        }
        if body.is_empty() {
            return (String::new(), ids);
        }
        (
            format!("<PhonologicalRuleDefinitions>\n{body}</PhonologicalRuleDefinitions>\n"),
            ids,
        )
    }

    fn boundary_pair(first: &str, second: &str) -> String {
        format!(
            "<OptionalSegmentSequence min=\"0\" max=\"-1\"><BoundaryMarker boundary=\"{first}\" /><BoundaryMarker boundary=\"{second}\" /></OptionalSegmentSequence>"
        )
    }

    fn prefix_null() -> String {
        Self::boundary_pair(NULL, PLUS)
    }

    fn suffix_null() -> String {
        Self::boundary_pair(PLUS, NULL)
    }

    fn any_run(min: u32) -> String {
        format!(
            "<OptionalSegmentSequence min=\"{min}\" max=\"-1\"><SimpleContext naturalClass=\"{ANY}\" /></OptionalSegmentSequence>"
        )
    }

    fn any_plus() -> String {
        format!(
            "{}{}{}",
            Self::prefix_null(),
            Self::any_run(1),
            Self::suffix_null()
        )
    }

    fn any_star() -> String {
        format!(
            "{}{}{}",
            Self::prefix_null(),
            Self::any_run(0),
            Self::suffix_null()
        )
    }

    /// The pattern nodes of one environment side as `HCLoader` tokenizes it; the `#` anchors are flags, not nodes.
    fn side_nodes(&mut self, text: &str, what: &str) -> String {
        match tokenize(text) {
            Ok(tokens) => self.token_nodes(&tokens, false, what),
            Err(e) => {
                self.refuse(
                    "environment_invalid",
                    format!("{what}: environment side {text:?}: {e}"),
                );
                String::new()
            }
        }
    }

    fn token_nodes(&mut self, tokens: &[String], nested: bool, what: &str) -> String {
        let mut out = String::new();
        for tok in tokens {
            match tok.chars().next() {
                Some('#') | None => {}
                Some('[') => {
                    let inner = tok[1..tok.len() - 1].trim();
                    let name = match inner.split_once('^') {
                        Some((class, _)) => {
                            self.refuse(
                                "reduplication_unsupported",
                                format!(
                                    "{what}: class token {tok:?} carries a reduplication index"
                                ),
                            );
                            class.trim()
                        }
                        None => inner,
                    };
                    match self.class_by_name.get(name) {
                        Some(id) => {
                            let _ = write!(out, "<SimpleContext naturalClass=\"{id}\" />");
                        }
                        None => self.refuse(
                            "environment_invalid",
                            format!("{what}: unknown natural class {name:?} in an environment"),
                        ),
                    }
                }
                Some('(') => {
                    if nested {
                        self.refuse(
                            "nested_iteration_unsupported",
                            format!("{what}: an optional group inside an optional group"),
                        );
                        continue;
                    }
                    let inner = tok[1..tok.len() - 1].trim();
                    match tokenize(inner) {
                        Ok(inner_tokens) => {
                            let nodes = self.token_nodes(&inner_tokens, true, what);
                            let _ = write!(
                                out,
                                "<OptionalSegmentSequence min=\"0\" max=\"1\">{nodes}</OptionalSegmentSequence>"
                            );
                        }
                        Err(e) => self.refuse(
                            "environment_invalid",
                            format!("{what}: optional group {tok:?}: {e}"),
                        ),
                    }
                }
                Some(_) => {
                    let _ = write!(
                        out,
                        "<Segments><PhoneticShape>{}</PhoneticShape></Segments>",
                        esc(tok.trim())
                    );
                }
            }
        }
        out
    }

    fn side_template(&mut self, text: &str, left: bool, what: &str) -> String {
        let flag = if left && text.starts_with('#') {
            " initialBoundaryCondition=\"true\""
        } else if !left && text.ends_with('#') {
            " finalBoundaryCondition=\"true\""
        } else {
            ""
        };
        let nodes = self.side_nodes(text, what);
        format!(
            "<PhoneticTemplate{flag}><PhoneticSequence>{nodes}</PhoneticSequence></PhoneticTemplate>"
        )
    }

    /// The `(left, right)` sides of one environment string; a side is empty when the environment leaves it open.
    fn environment_sides(&mut self, env_guid: &str, what: &str) -> Option<(String, String)> {
        let Some(env) = self
            .s
            .phonology
            .environments
            .iter()
            .find(|e| e.guid == env_guid)
        else {
            self.refuse(
                "environment_unknown",
                format!("{what}: environment {env_guid:?} is not in the snapshot"),
            );
            return None;
        };
        match split_environment_string(&env.representation) {
            Ok(sides) => Some(sides),
            Err(e) => {
                self.refuse("environment_invalid", format!("{what}: {e}"));
                None
            }
        }
    }

    fn allomorph_environments(&mut self, guids: &[String], tag: &str, what: &str) -> String {
        let mut envs = String::new();
        for g in guids {
            let Some((left, right)) = self.environment_sides(g, what) else {
                continue;
            };
            envs.push_str("<Environment>");
            if !left.is_empty() {
                let t = self.side_template(&left, true, what);
                let _ = write!(envs, "<LeftEnvironment>{t}</LeftEnvironment>");
            }
            if !right.is_empty() {
                let t = self.side_template(&right, false, what);
                let _ = write!(envs, "<RightEnvironment>{t}</RightEnvironment>");
            }
            envs.push_str("</Environment>");
        }
        if envs.is_empty() {
            String::new()
        } else {
            format!("<{tag}>{envs}</{tag}>")
        }
    }

    fn check_allomorph_gates(&mut self, allo: &Allomorph, what: &str) {
        if allo.process.is_some() {
            self.refuse(
                "affix_process_unsupported",
                format!("{what}: an affix process allomorph is not written"),
            );
        }
        if allo.stem_name.is_some() {
            self.refuse(
                "stem_name_unsupported",
                format!("{what}: a stem name gate is not written"),
            );
        }
        if !allo.inflection_classes.is_empty() {
            self.refuse(
                "inflection_class_unsupported",
                format!("{what}: an inflection class gate is not written"),
            );
        }
        if allo.ms_env_features.is_some() || allo.ms_env_part_of_speech.is_some() {
            self.refuse(
                "ms_environment_unsupported",
                format!("{what}: a morphosyntactic environment gate is not written"),
            );
        }
    }

    fn form_text(&mut self, allo: &Allomorph, what: &str) -> Option<String> {
        let text = format_form(best_ws(&allo.forms, self.default_ws)?);
        if text.is_empty() {
            return None;
        }
        if text.contains(['[', ']', '(', ')', '^']) {
            self.refuse(
                "pattern_form_unsupported",
                format!("{what}: form {text:?} is a pattern, not literal text"),
            );
            return None;
        }
        let bad = self.unsegmentable(&text);
        if !bad.is_empty() {
            self.refuse(
                "form_not_segmentable",
                format!(
                    "{what}: form {text:?} has {bad:?}, which no phoneme or boundary spells; HC XML cannot carry provisional segments"
                ),
            );
            return None;
        }
        Some(text)
    }

    /// Each distinct character of `text` that the segment and boundary graphemes cannot spell, matching longest grapheme first.
    fn unsegmentable(&self, text: &str) -> Vec<String> {
        let mut bad: Vec<String> = Vec::new();
        let mut graphemes: Vec<String> = Vec::new();
        for ph in &self.s.phonology.phonemes {
            graphemes.extend(
                ws_forms(&ph.representations, self.default_ws)
                    .iter()
                    .map(|g| nfd(g)),
            );
        }
        for b in &self.s.phonology.boundary_markers {
            graphemes.extend(
                ws_forms(&b.representations, self.default_ws)
                    .iter()
                    .map(|g| nfd(g)),
            );
        }
        let text = nfd(text);
        let mut rest = text.as_str();
        while let Some(c) = rest.chars().next() {
            match graphemes
                .iter()
                .filter(|g| !g.is_empty() && rest.starts_with(g.as_str()))
                .map(|g| g.len())
                .max()
            {
                Some(n) => rest = &rest[n..],
                None => {
                    if !bad.contains(&c.to_string()) {
                        bad.push(c.to_string());
                    }
                    rest = &rest[c.len_utf8()..];
                }
            }
        }
        bad
    }

    fn gloss_of(&self, entry: &LexEntry, msa: &str) -> Option<String> {
        entry
            .senses
            .iter()
            .find(|s| s.msa.as_deref() == Some(msa))
            .and_then(|s| best_ws(&s.gloss, self.analysis_ws))
            .map(str::to_string)
    }

    fn msa_features(&mut self, fs: &Option<FeatureStructure>, tag: &str, what: &str) -> String {
        match fs {
            Some(fs) if !fs.values.is_empty() => {
                let values = self.feature_values(fs, false, what);
                format!("<{tag}>{values}</{tag}>")
            }
            _ => String::new(),
        }
    }

    fn stem_entry(
        &mut self,
        entry: &LexEntry,
        msa: &Msa,
        stem_allos: &[&Allomorph],
    ) -> Option<String> {
        let Msa::Stem {
            guid,
            part_of_speech,
            inflection_class,
            features,
            exception_features,
            ..
        } = msa
        else {
            return None;
        };
        let what = format!("stem MSA {guid:?}");
        if inflection_class.is_some() {
            self.refuse(
                "inflection_class_unsupported",
                format!("{what}: an inflection class is not written"),
            );
        }
        let Some(pos) = part_of_speech else {
            self.refuse(
                "stem_without_category",
                format!("{what} has no part of speech (HC loads it as a partial entry)"),
            );
            return None;
        };
        let pos_attr = self.pos_list(&[pos.as_str()], false, &what);
        let rule_features = self.mpr_list(exception_features, &what);
        let head = self.msa_features(features, "AssignedHeadFeatures", &what);
        let mut allos = String::new();
        for allo in stem_allos {
            let awhat = format!("allomorph {:?}", allo.guid);
            self.check_allomorph_gates(allo, &awhat);
            if !allo.positions.is_empty() {
                self.refuse(
                    "position_unsupported",
                    format!("{awhat}: positions apply to infixes only"),
                );
            }
            let Some(text) = self.form_text(allo, &awhat) else {
                continue;
            };
            let bound = matches!(allo.morph_type, MorphType::BoundRoot | MorphType::BoundStem);
            let envs =
                self.allomorph_environments(&allo.environments, "RequiredEnvironments", &awhat);
            let _ = write!(
                allos,
                "<Allomorph id=\"{}\"{}><PhoneticShape>{}</PhoneticShape>{envs}</Allomorph>",
                xml_id("al", &format!("{}_{guid}", allo.guid)),
                if bound { " isBound=\"true\"" } else { "" },
                esc(&text)
            );
        }
        let mut attrs = format!(
            " id=\"{}\" partOfSpeech=\"{pos_attr}\"",
            xml_id("le", &format!("{}_{guid}", entry.guid))
        );
        if !rule_features.is_empty() {
            let _ = write!(attrs, " ruleFeatures=\"{rule_features}\"");
        }
        let gloss = self
            .gloss_of(entry, guid)
            .map(|g| format!("<Gloss>{}</Gloss>", esc(&g)))
            .unwrap_or_default();
        Some(format!(
            "<LexicalEntry{attrs}><Allomorphs>{allos}</Allomorphs>{head}<MorphemeId>{}</MorphemeId>{gloss}</LexicalEntry>\n",
            esc(guid)
        ))
    }

    fn affix_rule(
        &mut self,
        entry: &LexEntry,
        msa: &Msa,
        affix_allos: &[&Allomorph],
    ) -> Option<RuleOut> {
        let guid = msa.guid().to_string();
        let what = format!("affix MSA {guid:?}");
        let rule_id = xml_id("mr", &format!("{}_{guid}", entry.guid));
        let mut attrs = format!(" id=\"{rule_id}\"");
        let mut head_tail = String::new();
        let required_mpr;
        let out_mpr;
        let mut slots = Vec::new();
        let mut stratum_rule = true;
        match msa {
            Msa::Derivational {
                from_part_of_speech,
                to_part_of_speech,
                from_features,
                to_features,
                from_inflection_class,
                to_inflection_class,
                from_exception_features,
                to_exception_features,
                from_stem_name,
                ..
            } => {
                if from_inflection_class.is_some() || to_inflection_class.is_some() {
                    self.refuse(
                        "inflection_class_unsupported",
                        format!("{what}: an inflection class is not written"),
                    );
                }
                if from_stem_name.is_some() {
                    self.refuse(
                        "stem_name_unsupported",
                        format!("{what}: a required stem name is not written"),
                    );
                }
                if let Some(p) = from_part_of_speech {
                    let list = self.pos_list(&[p.as_str()], true, &what);
                    let _ = write!(attrs, " requiredPartsOfSpeech=\"{list}\"");
                }
                if let Some(p) = to_part_of_speech {
                    let list = self.pos_list(&[p.as_str()], false, &what);
                    let _ = write!(attrs, " outputPartOfSpeech=\"{list}\"");
                }
                head_tail.push_str(&self.msa_features(to_features, "OutputHeadFeatures", &what));
                head_tail.push_str(&self.msa_features(
                    from_features,
                    "RequiredHeadFeatures",
                    &what,
                ));
                required_mpr = self.mpr_list(from_exception_features, &what);
                out_mpr = self.mpr_list(to_exception_features, &what);
            }
            Msa::Inflectional {
                part_of_speech,
                slots: msa_slots,
                features,
                exception_features,
                ..
            } => {
                if msa_slots.is_empty() {
                    self.refuse(
                        "inflectional_without_slot",
                        format!("{what} has no template slot (HC loads it as a partial rule)"),
                    );
                    return None;
                }
                if let Some(p) = part_of_speech {
                    let list = self.pos_list(&[p.as_str()], true, &what);
                    let _ = write!(attrs, " requiredPartsOfSpeech=\"{list}\"");
                }
                head_tail.push_str(&self.msa_features(features, "RequiredHeadFeatures", &what));
                required_mpr = self.mpr_list(exception_features, &what);
                out_mpr = String::new();
                slots = msa_slots.clone();
                stratum_rule = false;
            }
            Msa::Unclassified { .. } => {
                self.refuse(
                    "unclassified_affix_unsupported",
                    format!("{what} is unclassified (HC loads it as a partial rule)"),
                );
                return None;
            }
            Msa::Stem { .. } => return None,
        }
        let mut subrules = String::new();
        let mut any = false;
        for allo in affix_allos {
            let awhat = format!("allomorph {:?}", allo.guid);
            self.check_allomorph_gates(allo, &awhat);
            let Some(text) = self.form_text(allo, &awhat) else {
                continue;
            };
            let suffix = match allo.morph_type {
                MorphType::Suffix => true,
                MorphType::Prefix => false,
                other => {
                    self.refuse(
                        "morph_type_unsupported",
                        format!("{awhat}: morph type {other:?} is not written as an affix rule"),
                    );
                    continue;
                }
            };
            let mut passes: Vec<Option<(String, String)>> = Vec::new();
            for g in allo.environments.iter().chain(&allo.positions) {
                if let Some(sides) = self.environment_sides(g, &awhat) {
                    passes.push(Some(sides));
                }
            }
            if allo.environments.is_empty() && allo.positions.is_empty() {
                passes.push(None);
            }
            for pass in passes {
                any = true;
                let n = self.next_seq();
                let stem_id = format!("stem_{n}");
                let (left, right) = pass.unwrap_or_default();
                let (lhs, output, env) = if suffix {
                    let lhs = if left.is_empty() {
                        Self::any_plus()
                    } else {
                        let head = if left.starts_with('#') {
                            Self::prefix_null()
                        } else {
                            Self::any_star()
                        };
                        format!(
                            "{head}{}{}",
                            self.side_nodes(&left, &awhat),
                            Self::suffix_null()
                        )
                    };
                    let out = format!(
                        "<CopyFromInput index=\"{stem_id}\" /><InsertSegments><PhoneticShape>+{}</PhoneticShape></InsertSegments>",
                        esc(&text)
                    );
                    let env = if right.is_empty() {
                        String::new()
                    } else {
                        let t = self.side_template(&right, false, &awhat);
                        format!("<RequiredEnvironments><Environment><RightEnvironment>{t}</RightEnvironment></Environment></RequiredEnvironments>")
                    };
                    (lhs, out, env)
                } else {
                    let lhs = if right.is_empty() {
                        Self::any_plus()
                    } else {
                        let tail = if right.ends_with('#') {
                            Self::suffix_null()
                        } else {
                            Self::any_star()
                        };
                        format!(
                            "{}{}{tail}",
                            Self::prefix_null(),
                            self.side_nodes(&right, &awhat)
                        )
                    };
                    let out = format!(
                        "<InsertSegments><PhoneticShape>{}+</PhoneticShape></InsertSegments><CopyFromInput index=\"{stem_id}\" />",
                        esc(&text)
                    );
                    let env = if left.is_empty() {
                        String::new()
                    } else {
                        let t = self.side_template(&left, true, &awhat);
                        format!("<RequiredEnvironments><Environment><LeftEnvironment>{t}</LeftEnvironment></Environment></RequiredEnvironments>")
                    };
                    (lhs, out, env)
                };
                let req = if required_mpr.is_empty() {
                    String::new()
                } else {
                    format!(" requiredMPRFeatures=\"{required_mpr}\"")
                };
                let outm = if out_mpr.is_empty() {
                    String::new()
                } else {
                    format!(" MPRFeatures=\"{out_mpr}\"")
                };
                let _ = write!(
                    subrules,
                    "<MorphologicalSubrule id=\"sub_{n}\"><MorphologicalInput{req}><PhoneticSequence id=\"{stem_id}\">{lhs}</PhoneticSequence></MorphologicalInput><MorphologicalOutput{outm}>{output}</MorphologicalOutput>{env}</MorphologicalSubrule>"
                );
            }
        }
        if !any {
            self.refuse(
                "affix_without_form",
                format!("{what} has no writable allomorph"),
            );
            return None;
        }
        let name = entry
            .citation_form
            .first()
            .map(|f| f.form.clone())
            .unwrap_or_default();
        let gloss = self
            .gloss_of(entry, &guid)
            .map(|g| format!("<Gloss>{}</Gloss>", esc(&g)))
            .unwrap_or_default();
        let xml = format!(
            "<MorphologicalRule{attrs}><Name>{}</Name><MorphologicalSubrules>{subrules}</MorphologicalSubrules>{head_tail}<MorphemeId>{}</MorphemeId>{gloss}</MorphologicalRule>\n",
            esc(&name),
            esc(&guid)
        );
        Some(RuleOut {
            id: rule_id,
            xml,
            slots,
            stratum_rule,
        })
    }

    fn default_compounding() -> (Vec<String>, String) {
        let mut ids = Vec::new();
        let mut xml = String::new();
        for (name, head_first) in [
            ("Default Left Head Compounding", true),
            ("Default Right Head Compounding", false),
        ] {
            let id = xml_id("cr", name);
            let (first, second) = if head_first {
                ("hd", "nh")
            } else {
                ("nh", "hd")
            };
            let _ = writeln!(
                xml,
                "<CompoundingRule id=\"{id}\"><Name>{name}</Name><CompoundingSubrules><CompoundingSubrule><HeadMorphologicalInput><PhoneticSequence id=\"hd_{id}\">{}</PhoneticSequence></HeadMorphologicalInput><NonHeadMorphologicalInput><PhoneticSequence id=\"nh_{id}\">{}</PhoneticSequence></NonHeadMorphologicalInput><MorphologicalOutput><CopyFromInput index=\"{first}_{id}\" /><InsertSegments><PhoneticShape>+</PhoneticShape></InsertSegments><CopyFromInput index=\"{second}_{id}\" /></MorphologicalOutput></CompoundingSubrule></CompoundingSubrules></CompoundingRule>",
                Self::any_plus(),
                Self::any_plus()
            );
            ids.push(id);
        }
        (ids, xml)
    }

    fn templates(&mut self, rules: &[RuleOut]) -> String {
        let mut slot_rules: HashMap<&str, Vec<&str>> = HashMap::new();
        for r in rules {
            for s in &r.slots {
                slot_rules
                    .entry(s.as_str())
                    .or_default()
                    .push(r.id.as_str());
            }
        }
        type Registry<'a> = HashMap<&'a str, (&'a str, bool)>;
        type Order<'a> = Vec<(&'a PartOfSpeech, &'a pg_snapshot::AffixTemplate)>;
        fn walk<'a>(items: &'a [PartOfSpeech], registry: &mut Registry<'a>, order: &mut Order<'a>) {
            for pos in items {
                for s in &pos.affix_slots {
                    registry.insert(s.guid.as_str(), (s.name.as_str(), s.optional));
                }
                for t in &pos.affix_templates {
                    order.push((pos, t));
                }
                walk(&pos.children, registry, order);
            }
        }
        let mut registry: Registry<'_> = HashMap::new();
        let mut order: Order<'_> = Vec::new();
        walk(
            &self.s.morphology.parts_of_speech,
            &mut registry,
            &mut order,
        );
        for r in rules {
            for slot in &r.slots {
                if !registry.contains_key(slot.as_str()) {
                    self.refuse(
                        "slot_unknown",
                        format!(
                            "rule {:?} names slot {slot:?} that no part of speech defines",
                            r.id
                        ),
                    );
                }
            }
        }
        let mut out = String::new();
        for (pos, tmpl) in order {
            if tmpl.disabled {
                continue;
            }
            let mut combined: Vec<&str> = tmpl.suffix_slots.iter().map(String::as_str).collect();
            combined.extend(tmpl.prefix_slots.iter().rev().map(String::as_str));
            let mut slots_xml = String::new();
            for slot in combined {
                let Some(&(name, optional)) = registry.get(slot) else {
                    self.refuse(
                        "slot_unknown",
                        format!(
                            "template {:?} names slot {slot:?} that no part of speech defines",
                            tmpl.name
                        ),
                    );
                    continue;
                };
                let Some(rs) = slot_rules.get(slot) else {
                    continue;
                };
                let _ = write!(
                    slots_xml,
                    "<Slot morphologicalRules=\"{}\" optional=\"{optional}\"><Name>{}</Name></Slot>",
                    rs.join(" "),
                    esc(name)
                );
            }
            if slots_xml.is_empty() {
                continue;
            }
            let pos_attr = self.pos_list(
                &[pos.guid.as_str()],
                true,
                &format!("template {:?}", tmpl.name),
            );
            let _ = writeln!(
                out,
                "<AffixTemplate id=\"{}\" requiredPartsOfSpeech=\"{pos_attr}\" final=\"{}\"><Name>{}</Name>{slots_xml}</AffixTemplate>",
                xml_id("tpl", &tmpl.guid),
                tmpl.is_final,
                esc(&tmpl.name)
            );
        }
        if out.is_empty() {
            String::new()
        } else {
            format!("<AffixTemplates>\n{out}</AffixTemplates>\n")
        }
    }

    fn strata(&mut self, prule_ids: &[String]) -> String {
        let params = &self.s.morphology.parser_parameters;
        let (no_default, not_on_clitics, merge_msas) = (
            params.no_default_compounding,
            params.not_on_clitics,
            params.merge_msas,
        );
        let mut rule_defs = String::new();
        let mut stratum_rules: Vec<String> = Vec::new();
        if !no_default {
            let (ids, xml) = Self::default_compounding();
            rule_defs.push_str(&xml);
            stratum_rules.extend(ids);
        }
        let mut entries_xml = String::new();
        let mut built: Vec<RuleOut> = Vec::new();
        let entries: Vec<&LexEntry> = self.s.lexicon.entries.iter().collect();
        for entry in entries {
            let mut stem_allos: Vec<&Allomorph> = Vec::new();
            let mut affix_allos: Vec<&Allomorph> = Vec::new();
            for allo in &entry.allomorphs {
                if allo.is_abstract {
                    continue;
                }
                let blank = allo.forms.iter().all(|f| f.form.trim().is_empty());
                if blank && allo.process.is_none() {
                    continue;
                }
                match allo.morph_type {
                    MorphType::Root
                    | MorphType::Stem
                    | MorphType::BoundRoot
                    | MorphType::BoundStem => stem_allos.push(allo),
                    MorphType::Prefix | MorphType::Suffix => affix_allos.push(allo),
                    other => self.refuse(
                        "morph_type_unsupported",
                        format!(
                            "allomorph {:?}: morph type {other:?} is not written",
                            allo.guid
                        ),
                    ),
                }
            }
            let stem_msas: Vec<&Msa> = entry
                .msas
                .iter()
                .filter(|m| matches!(m, Msa::Stem { .. }))
                .collect();
            let rule_msas: Vec<&Msa> = entry
                .msas
                .iter()
                .filter(|m| !matches!(m, Msa::Stem { .. }))
                .collect();
            if merge_msas && (stem_msas.len() > 1 || rule_msas.len() > 1) {
                self.refuse(
                    "msa_merge_unsupported",
                    format!(
                        "entry {:?} has several MSAs of one kind and mergeMsas is on; set mergeMsas=false so each one is its own morpheme",
                        entry.guid
                    ),
                );
            }
            if !stem_msas.is_empty() && !affix_allos.is_empty() {
                self.refuse(
                    "stem_msa_on_affix_forms",
                    format!("entry {:?} has a stem MSA and affix forms", entry.guid),
                );
            }
            if !stem_allos.is_empty() {
                for msa in &stem_msas {
                    if let Some(x) = self.stem_entry(entry, msa, &stem_allos) {
                        entries_xml.push_str(&x);
                    }
                }
            }
            if !affix_allos.is_empty() {
                for msa in &rule_msas {
                    if let Some(rule) = self.affix_rule(entry, msa, &affix_allos) {
                        built.push(rule);
                    }
                }
            }
        }
        for rule in &built {
            rule_defs.push_str(&rule.xml);
            if rule.stratum_rule {
                stratum_rules.push(rule.id.clone());
            }
        }
        let templates = self.templates(&built);
        let table = "characterDefinitionTable=\"table\"";
        let prules = if prule_ids.is_empty() {
            String::new()
        } else {
            format!(" phonologicalRules=\"{}\"", prule_ids.join(" "))
        };
        let (morph_prules, clitic_prules) = if not_on_clitics {
            (prules, String::new())
        } else {
            (String::new(), prules)
        };
        let mrules = if stratum_rules.is_empty() {
            String::new()
        } else {
            format!(" morphologicalRules=\"{}\"", stratum_rules.join(" "))
        };
        let defs = if rule_defs.is_empty() {
            String::new()
        } else {
            format!("<MorphologicalRuleDefinitions>\n{rule_defs}</MorphologicalRuleDefinitions>\n")
        };
        let lex = if entries_xml.is_empty() {
            String::new()
        } else {
            format!("<LexicalEntries>\n{entries_xml}</LexicalEntries>\n")
        };
        format!(
            "<Strata>\n<Stratum {table} morphologicalRuleOrder=\"unordered\"{mrules}{morph_prules}>\n<Name>Morphology</Name>\n{defs}{templates}{lex}</Stratum>\n<Stratum {table} morphologicalRuleOrder=\"unordered\"{clitic_prules}><Name>Clitics</Name></Stratum>\n<Stratum {table} morphologicalRuleOrder=\"linear\"><Name>Surface</Name></Stratum>\n</Strata>\n"
        )
    }
}

fn edge_is_boundary(c: &PhonContext, first: bool) -> bool {
    match c {
        PhonContext::WordBoundary => true,
        PhonContext::Sequence { members } => {
            let edge = if first {
                members.first()
            } else {
                members.last()
            };
            matches!(edge, Some(PhonContext::WordBoundary))
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::REFUSAL_CODES;

    /// The codes the source passes to `refuse`, read from its own text.
    fn emitted() -> Vec<String> {
        let source = include_str!("hc_xml_export.rs");
        let body = &source[..source.find("#[cfg(test)]").unwrap()];
        let mut found = Vec::new();
        let lines: Vec<&str> = body.lines().collect();
        for (i, line) in lines.iter().enumerate() {
            let t = line.trim();
            let literal = |s: &str| {
                let s = s.trim().trim_end_matches(',');
                let code = s.strip_prefix('"')?.strip_suffix('"')?;
                (!code.is_empty() && code.chars().all(|c| c.is_ascii_lowercase() || c == '_'))
                    .then(|| code.to_string())
            };
            if let Some(rest) = t.split("refuse(").nth(1) {
                let rest = rest.trim();
                if rest.is_empty() {
                    found.extend(lines.get(i + 1).and_then(|l| literal(l)));
                } else if let Some(end) = rest.find("\",") {
                    found.extend(literal(&rest[..end + 1]));
                }
            } else if t.starts_with('"')
                && t.ends_with("\",")
                && t.matches('"').count() == 2
                && t.contains('_')
            {
                found.extend(literal(t));
            }
        }
        found.sort();
        found.dedup();
        found
    }

    #[test]
    fn the_declared_refusal_codes_are_the_emitted_ones() {
        let mut declared: Vec<String> = REFUSAL_CODES.iter().map(|c| c.to_string()).collect();
        declared.sort();
        assert_eq!(declared, emitted());
    }
}
