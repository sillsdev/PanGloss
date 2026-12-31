//! Character table, natural classes, phonological rules and the environment patterns they share.

use std::collections::HashMap;
use std::fmt::Write as _;

use pg_snapshot::*;

use super::text::*;
use super::Exporter;
use crate::compile::environment::{split_environment_string, tokenize};
use crate::compile::snapshot_text::ws_forms;
use crate::nfd::nfd;

impl<'a> Exporter<'a> {
    pub(super) fn character_table(&mut self) -> String {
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

    pub(super) fn natural_classes(&mut self) -> String {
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

    pub(super) fn context_node(&mut self, c: &PhonContext, out: &mut Vec<String>, what: &str) {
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

    pub(super) fn sequence(&mut self, contexts: &[PhonContext], what: &str) -> String {
        let mut nodes = Vec::new();
        for c in contexts {
            self.context_node(c, &mut nodes, what);
        }
        nodes.concat()
    }

    pub(super) fn context_template(&mut self, c: &PhonContext, left: bool, what: &str) -> String {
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

    pub(super) fn phonological_rules(&mut self) -> (String, Vec<String>) {
        let mut ids = Vec::new();
        let mut body = String::new();
        let rules: Vec<&PhonologicalRule> = self.s.phonology.rules.iter().collect();
        for rule in rules {
            let r = match rule {
                PhonologicalRule::Rewrite(r) => r,
                PhonologicalRule::Metathesis(m) => {
                    if let Some((id, xml)) = self.metathesis_rule(m) {
                        ids.push(id);
                        body.push_str(&xml);
                    }
                    continue;
                }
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

    /// The pattern nodes of one environment side as `HCLoader` tokenizes it; the `#` anchors are flags, not nodes.
    pub(super) fn side_nodes(&mut self, text: &str, what: &str) -> String {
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

    pub(super) fn token_nodes(&mut self, tokens: &[String], nested: bool, what: &str) -> String {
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

    pub(super) fn side_template(&mut self, text: &str, left: bool, what: &str) -> String {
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
    pub(super) fn environment_sides(
        &mut self,
        env_guid: &str,
        what: &str,
    ) -> Option<(String, String)> {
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
}
