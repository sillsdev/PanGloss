//! Affix and compounding rules, and the `RuleOut` the later writers keep.

use std::fmt::Write as _;

use pg_snapshot::*;

use super::text::*;
use super::Exporter;

/// One affix rule, kept until strata and templates are written.
pub(super) struct RuleOut {
    pub(super) id: String,
    pub(super) xml: String,
    pub(super) slots: Vec<String>,
    pub(super) stratum_rule: bool,
}

impl<'a> Exporter<'a> {
    pub(super) fn affix_rule(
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

    pub(super) fn default_compounding() -> (Vec<String>, String) {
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
}
