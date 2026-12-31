//! Affix and compounding rules, and the `RuleOut` the later writers keep.

use std::fmt::Write as _;

use pg_snapshot::*;

use super::text::*;
use super::Exporter;

/// The space-separated MPR ids every subrule of one rule carries.
pub(super) struct SubruleMpr {
    required: String,
    excluded: String,
    out: String,
}

/// One affix rule, kept until strata and templates are written.
pub(super) struct RuleOut {
    pub(super) id: String,
    pub(super) xml: String,
    pub(super) slots: Vec<String>,
    pub(super) stratum_rule: bool,
    pub(super) clitic: bool,
}

impl<'a> Exporter<'a> {
    /// One rule from `entry`'s forms under an analysis of `main`, which differs from `entry` for a variant.
    pub(super) fn affix_rule(
        &mut self,
        entry: &LexEntry,
        main: &LexEntry,
        msa: &Msa,
        affix_allos: &[&Allomorph],
        clitic: bool,
    ) -> Option<RuleOut> {
        let guid = msa.guid().to_string();
        let what = format!("affix MSA {guid:?}");
        let rule_id = self.unique_id(xml_id("mr", &format!("{}_{guid}", entry.guid)));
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
            // A stem analysis on proclitic or enclitic forms (`LoadCliticAffixProcessRule`).
            Msa::Stem {
                from_parts_of_speech,
                ..
            } => {
                if !from_parts_of_speech.is_empty() {
                    let refs: Vec<&str> = from_parts_of_speech.iter().map(String::as_str).collect();
                    let list = self.pos_list(&refs, true, &what);
                    let _ = write!(attrs, " requiredPartsOfSpeech=\"{list}\"");
                }
                required_mpr = String::new();
                out_mpr = String::new();
            }
        }
        let excluded_mpr = self.excluded_infl_types(&slots, &what);
        let mpr = SubruleMpr {
            required: required_mpr,
            excluded: excluded_mpr,
            out: out_mpr,
        };
        let subrules = if entry.lexeme_morph_type == MorphType::Circumfix {
            self.circumfix_subrules(entry, affix_allos, &mpr)
        } else {
            self.concatenative_subrules(affix_allos, &mpr)
        };
        if subrules.is_empty() {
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
            .gloss_of(main, &guid)
            .map(|g| format!("<Gloss>{}</Gloss>", esc(&g)))
            .unwrap_or_default();
        let xml = format!(
            "<MorphologicalRule{attrs}><Name>{}</Name><MorphologicalSubrules>{subrules}</MorphologicalSubrules>{head_tail}<MorphemeId>{}</MorphemeId>{gloss}</MorphologicalRule>\n",
            esc(&name),
            esc(&guid)
        );
        self.morpheme_ids
            .entry(guid)
            .or_default()
            .push(rule_id.clone());
        Some(RuleOut {
            id: rule_id,
            xml,
            slots,
            stratum_rule,
            clitic,
        })
    }

    /// One pass per environment or position, or one unconditioned pass when the allomorph has neither.
    pub(super) fn environment_passes(
        &mut self,
        allo: &Allomorph,
        what: &str,
    ) -> Vec<Option<(String, String)>> {
        let mut passes = Vec::new();
        for g in allo.environments.iter().chain(&allo.positions) {
            if let Some(sides) = self.environment_sides(g, what) {
                passes.push(Some(sides));
            }
        }
        if allo.environments.is_empty() && allo.positions.is_empty() {
            passes.push(None);
        }
        passes
    }

    /// Writes subrule `sub_{n}`, registered as a copy of the allomorph `guid`.
    pub(super) fn subrule(
        &mut self,
        n: usize,
        guid: &str,
        mpr: &SubruleMpr,
        lhs: &str,
        output: &str,
        env: &str,
    ) -> String {
        let id = format!("sub_{n}");
        self.allomorph_ids
            .entry(guid.to_string())
            .or_default()
            .push(id.clone());
        let attr = |name: &str, ids: &str| {
            if ids.is_empty() {
                String::new()
            } else {
                format!(" {name}=\"{ids}\"")
            }
        };
        let required = attr("requiredMPRFeatures", &mpr.required);
        let excluded = attr("excludedMPRFeatures", &mpr.excluded);
        let out = attr("MPRFeatures", &mpr.out);
        let env = if env.is_empty() {
            String::new()
        } else {
            format!("<RequiredEnvironments><Environment>{env}</Environment></RequiredEnvironments>")
        };
        format!(
            "<MorphologicalSubrule id=\"{id}\"><MorphologicalInput{required}{excluded}><PhoneticSequence id=\"stem_{n}\">{lhs}</PhoneticSequence></MorphologicalInput><MorphologicalOutput{out}>{output}</MorphologicalOutput>{env}</MorphologicalSubrule>"
        )
    }

    fn concatenative_subrules(&mut self, affix_allos: &[&Allomorph], mpr: &SubruleMpr) -> String {
        let mut subrules = String::new();
        for allo in affix_allos {
            let awhat = format!("allomorph {:?}", allo.guid);
            self.check_allomorph_gates(allo, &awhat);
            let Some(text) = self.form_text(allo, &awhat) else {
                continue;
            };
            let suffix = match allo.morph_type {
                MorphType::Suffix | MorphType::Enclitic => true,
                MorphType::Prefix | MorphType::Proclitic => false,
                other => {
                    self.refuse(
                        "morph_type_unsupported",
                        format!("{awhat}: morph type {other:?} is not written as an affix rule"),
                    );
                    continue;
                }
            };
            for pass in self.environment_passes(allo, &awhat) {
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
                    let output = format!(
                        "<CopyFromInput index=\"{stem_id}\" /><InsertSegments><PhoneticShape>+{}</PhoneticShape></InsertSegments>",
                        esc(&text)
                    );
                    let env = if right.is_empty() {
                        String::new()
                    } else {
                        let t = self.side_template(&right, false, &awhat);
                        format!("<RightEnvironment>{t}</RightEnvironment>")
                    };
                    (lhs, output, env)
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
                    let output = format!(
                        "<InsertSegments><PhoneticShape>{}+</PhoneticShape></InsertSegments><CopyFromInput index=\"{stem_id}\" />",
                        esc(&text)
                    );
                    let env = if left.is_empty() {
                        String::new()
                    } else {
                        let t = self.side_template(&left, true, &awhat);
                        format!("<LeftEnvironment>{t}</LeftEnvironment>")
                    };
                    (lhs, output, env)
                };
                subrules.push_str(&self.subrule(n, &allo.guid, mpr, &lhs, &output, &env));
            }
        }
        subrules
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
