//! Lexical entries and allomorphs: their environments, gates and forms.

use std::fmt::Write as _;

use pg_snapshot::*;

use super::text::*;
use super::Exporter;
use crate::compile::snapshot_text::{best_ws, format_form, ws_forms};
use crate::nfd::nfd;

impl<'a> Exporter<'a> {
    pub(super) fn allomorph_environments(
        &mut self,
        guids: &[String],
        tag: &str,
        what: &str,
    ) -> String {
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

    pub(super) fn check_allomorph_gates(&mut self, allo: &Allomorph, what: &str) {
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

    pub(super) fn form_text(&mut self, allo: &Allomorph, what: &str) -> Option<String> {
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
    pub(super) fn unsegmentable(&self, text: &str) -> Vec<String> {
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

    pub(super) fn stem_entry(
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
}
