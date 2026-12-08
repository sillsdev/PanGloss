//! HC XML (`HermitCrabInput.dtd`) for a snapshot, laid out as `HCLoader.cs` builds the grammar; what XML cannot carry is a named refusal.

use std::collections::HashMap;
use std::fmt::Write as _;

use pg_snapshot::{PhonologicalRule, Snapshot};

mod affix_rules;
mod entries;
mod ids;
mod phonology;
pub(super) mod refusal;
mod strata;
mod templates;
mod text;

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
