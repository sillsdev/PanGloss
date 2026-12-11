//! Human display names and internal ids for lexical entries and morphological rules.

use super::*;

fn human_title_parts(
    primary: Option<&str>,
    secondary: Option<&str>,
    fallback: &str,
) -> (String, Option<String>) {
    let primary = nonempty(primary);
    let secondary = nonempty(secondary).filter(|value| Some(*value) != primary);
    (
        primary.or(secondary).unwrap_or(fallback).to_string(),
        primary.and(secondary).map(str::to_string),
    )
}

fn morpheme_title_parts(
    grammar: &Grammar,
    morpheme: MorphemeId,
    primary: Option<&str>,
    fallback: &str,
) -> Result<(String, Option<String>), crate::ModelError> {
    let info = grammar.morphemes.get(morpheme.0 as usize).ok_or_else(|| {
        crate::ModelError::Semantic(format!(
            "morpheme id {} is out of range while naming a subject",
            morpheme.0
        ))
    })?;
    Ok(human_title_parts(
        primary.or_else(|| nonempty(info.morph_id.as_deref())),
        nonempty(info.gloss.as_deref()),
        fallback,
    ))
}

fn human_title(primary: Option<&str>, secondary: Option<&str>, fallback: &str) -> String {
    let primary = nonempty(primary);
    let secondary = nonempty(secondary).filter(|value| Some(*value) != primary);
    match (primary, secondary) {
        (Some(primary), Some(secondary)) => format!("{primary} - {secondary}"),
        (Some(primary), None) => primary.to_string(),
        (None, Some(secondary)) => secondary.to_string(),
        (None, None) => fallback.to_string(),
    }
}

fn morpheme_title(
    grammar: &Grammar,
    morpheme: MorphemeId,
    primary: Option<&str>,
    fallback: &str,
) -> Result<String, crate::ModelError> {
    let info = grammar.morphemes.get(morpheme.0 as usize).ok_or_else(|| {
        crate::ModelError::Semantic(format!(
            "morpheme id {} is out of range while naming a subject",
            morpheme.0
        ))
    })?;
    Ok(human_title(
        primary,
        nonempty(info.gloss.as_deref()).or_else(|| nonempty(info.morph_id.as_deref())),
        fallback,
    ))
}

impl Grammar {
    pub fn lex_entry_display_parts(
        &self,
        id: LexEntryId,
    ) -> Result<(String, Option<String>), crate::ModelError> {
        let entry = self.entries.get(id.0 as usize).ok_or_else(|| {
            crate::ModelError::Semantic(format!("lexical entry id {} is out of range", id.0))
        })?;
        let info = self
            .morphemes
            .get(entry.morpheme.0 as usize)
            .ok_or_else(|| {
                crate::ModelError::Semantic(format!(
                    "morpheme id {} is out of range while naming a subject",
                    entry.morpheme.0
                ))
            })?;
        let citation = entry
            .allomorphs
            .iter()
            .map(|allomorph| allomorph.shape.text.trim())
            .find(|text| !text.is_empty());
        Ok(human_title_parts(
            citation.or_else(|| nonempty(info.morph_id.as_deref())),
            nonempty(info.gloss.as_deref()),
            "unnamed lexical entry",
        ))
    }

    pub fn morph_rule_display_parts(
        &self,
        id: MRuleId,
    ) -> Result<(String, Option<String>), crate::ModelError> {
        let def = self.mrules.get(id.0 as usize).ok_or_else(|| {
            crate::ModelError::Semantic(format!("morphological rule id {} is out of range", id.0))
        })?;
        match def.morpheme() {
            Some(morpheme) => morpheme_title_parts(
                self,
                morpheme,
                def.authored_name(),
                "unnamed morphological rule",
            ),
            None => Ok(human_title_parts(
                def.authored_name(),
                None,
                "unnamed morphological rule",
            )),
        }
    }

    pub fn lex_entry_display_name(&self, id: LexEntryId) -> Result<String, crate::ModelError> {
        let entry = self.entries.get(id.0 as usize).ok_or_else(|| {
            crate::ModelError::Semantic(format!("lexical entry id {} is out of range", id.0))
        })?;
        let info = self.morphemes.get(entry.morpheme.0 as usize);
        let citation = entry
            .allomorphs
            .iter()
            .map(|allomorph| allomorph.shape.text.trim())
            .find(|text| !text.is_empty());
        let lexeme = info.and_then(|info| nonempty(info.morph_id.as_deref()));
        morpheme_title(
            self,
            entry.morpheme,
            citation.or(lexeme),
            "unnamed lexical entry",
        )
    }

    pub fn morph_rule_display_name(&self, id: MRuleId) -> Result<String, crate::ModelError> {
        let def = self.mrules.get(id.0 as usize).ok_or_else(|| {
            crate::ModelError::Semantic(format!("morphological rule id {} is out of range", id.0))
        })?;
        let name = def.authored_name();
        match def.morpheme() {
            Some(morpheme) => morpheme_title(self, morpheme, name, "unnamed morphological rule"),
            None => Ok(human_title(name, None, "unnamed morphological rule")),
        }
    }

    pub fn lex_entry_internal_id(&self, id: LexEntryId) -> Result<String, crate::ModelError> {
        let entry = self.entries.get(id.0 as usize).ok_or_else(|| {
            crate::ModelError::Semantic(format!("lexical entry id {} is out of range", id.0))
        })?;
        Ok(format!("lex_entry#{}:{}", id.0, entry.authored_id))
    }

    pub fn morph_rule_internal_id(&self, id: MRuleId) -> Result<String, crate::ModelError> {
        let def = self.mrules.get(id.0 as usize).ok_or_else(|| {
            crate::ModelError::Semantic(format!("morphological rule id {} is out of range", id.0))
        })?;
        let key = match (def, def.morpheme()) {
            (MorphRuleDef::Compounding(def), _) => def.xml_id.trim(),
            (_, None) => "",
            (_, Some(morpheme)) => self
                .morphemes
                .get(morpheme.0 as usize)
                .ok_or_else(|| {
                    crate::ModelError::Semantic(format!(
                        "morpheme id {} is out of range while naming morphological rule {}",
                        morpheme.0, id.0
                    ))
                })?
                .xml_key
                .trim(),
        };
        Ok(if key.is_empty() {
            format!("morph_rule#{}", id.0)
        } else {
            format!("morph_rule#{}:{key}", id.0)
        })
    }
}
