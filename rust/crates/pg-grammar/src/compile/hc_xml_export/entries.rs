//! Lexical entries and allomorphs: their environments, gates and forms.

use std::fmt::Write as _;

use pg_snapshot::*;

use super::text::*;
use super::Exporter;
use crate::compile::snapshot_text::{best_ws, format_form, ws_forms};
use crate::nfd::nfd;

/// Where one stem entry's parts come from; a variant takes its forms from `owner` and its analysis from `main`.
#[derive(Clone, Copy)]
pub(super) struct StemSource<'a> {
    pub(super) owner: &'a LexEntry,
    pub(super) main: &'a LexEntry,
    pub(super) msa: &'a Msa,
    pub(super) infl_type: Option<&'a LexEntryInflType>,
}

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
        source: StemSource<'a>,
        stem_allos: &[&Allomorph],
    ) -> Option<String> {
        let StemSource {
            owner,
            main,
            msa,
            infl_type,
        } = source;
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
        let mut rule_features = self.mpr_list(exception_features, &what);
        let mut features = features.clone();
        if let Some(t) = infl_type {
            let id = self.mpr_list(std::slice::from_ref(&t.guid), &what);
            if !rule_features.is_empty() {
                rule_features.push(' ');
            }
            rule_features.push_str(&id);
            if let Some(extra) = t.inflection_features.as_ref() {
                if !extra.values.is_empty() {
                    let base = features.get_or_insert_with(Default::default);
                    base.values.extend(extra.values.iter().cloned());
                }
            }
        }
        let head = self.msa_features(&features, "AssignedHeadFeatures", &what);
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
            let id = self.unique_id(xml_id("al", &format!("{}_{guid}", allo.guid)));
            let _ = write!(
                allos,
                "<Allomorph id=\"{id}\"{}><PhoneticShape>{}</PhoneticShape>{envs}</Allomorph>",
                if bound { " isBound=\"true\"" } else { "" },
                esc(&text)
            );
            self.allomorph_ids
                .entry(allo.guid.clone())
                .or_default()
                .push(id);
        }
        if allos.is_empty() {
            return None;
        }
        let entry_id = self.unique_id(xml_id("le", &format!("{}_{guid}", owner.guid)));
        self.morpheme_ids
            .entry(guid.clone())
            .or_default()
            .push(entry_id.clone());
        let mut attrs = format!(" id=\"{entry_id}\" partOfSpeech=\"{pos_attr}\"");
        if !rule_features.is_empty() {
            let _ = write!(attrs, " ruleFeatures=\"{rule_features}\"");
        }
        let mut gloss = self.gloss_of(main, guid).unwrap_or_default();
        if let Some(t) = infl_type {
            // `***` is LCM's unset gloss affix.
            let part = |s: &str| {
                if s == "***" {
                    String::new()
                } else {
                    s.to_string()
                }
            };
            gloss = part(&t.gloss_prepend) + &gloss + &part(&t.gloss_append);
        }
        let gloss = if gloss.is_empty() {
            String::new()
        } else {
            format!("<Gloss>{}</Gloss>", esc(&gloss))
        };
        Some(format!(
            "<LexicalEntry{attrs}><Allomorphs>{allos}</Allomorphs>{head}<MorphemeId>{}</MorphemeId>{gloss}</LexicalEntry>\n",
            esc(guid)
        ))
    }
}
