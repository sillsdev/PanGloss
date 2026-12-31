//! HC XML (`HermitCrabInput.dtd`) for a snapshot, laid out as `HCLoader.cs` builds the grammar; what XML cannot carry is a named refusal.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;

use pg_snapshot::{LexEntryInflType, Snapshot};

mod adhoc;
mod affix_rules;
mod circumfix;
mod entries;
mod ids;
mod lexicon;
mod metathesis;
mod phonology;
pub(super) mod refusal;
mod strata;
mod templates;
mod text;

use super::msa_merge::MsaMerge;
use ids::FeatureIds;
use refusal::{HcXmlExportError, HcXmlRefusal};
use text::esc;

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
    used_ids: HashSet<String>,
    /// MSA guid to the XML ids of every morpheme written from it.
    morpheme_ids: HashMap<String, Vec<String>>,
    /// Allomorph guid to the XML ids of every allomorph written from it.
    allomorph_ids: HashMap<String, Vec<String>>,
    /// Guids of circumfix halves, which `HCLoader` registers no allomorph under.
    circumfix_halves: HashSet<String>,
    /// Template slot guid to the irregular-inflection types that fill it.
    slot_infl_types: HashMap<&'a str, Vec<&'a LexEntryInflType>>,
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
            used_ids: HashSet::new(),
            morpheme_ids: HashMap::new(),
            allomorph_ids: HashMap::new(),
            circumfix_halves: HashSet::new(),
            slot_infl_types: HashMap::new(),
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

    /// `base`, or `base` with the first free number appended.
    fn unique_id(&mut self, base: String) -> String {
        let mut id = base.clone();
        let mut n = 1;
        while !self.used_ids.insert(id.clone()) {
            n += 1;
            id = format!("{base}_{n}");
        }
        id
    }

    fn run(&mut self) -> String {
        self.check_settings();
        let merge = match MsaMerge::new(self.s) {
            Ok(merge) => merge,
            Err(e) => {
                self.refuse("msa_merge_unsupported", e.to_string());
                return String::new();
            }
        };
        self.fill_slot_infl_types();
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
        let strata = self.strata(&rule_ids, &merge);
        out.push_str(&strata);
        let co_occurrence = self.co_occurrence_rules(&merge);
        out.push_str(&co_occurrence);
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
        // `compoundRuleBeforeCompounding` is omitted from the export: hc.dll does not read it (divergence 143).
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
                !self.s.phonology.feature_constraints.is_empty(),
                "feature_constraints_unsupported",
                "phonological feature constraints (alpha variables)",
            ),
        ];
        let states_member_features = m.compound_rules.iter().any(|r| {
            r.non_head()
                .is_some_and(|non_head| non_head.features.is_some())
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
}
