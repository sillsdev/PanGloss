//! Names and guids for the morphemes and allomorphs a why-not answer mentions: labels, form text, FieldWorks guids, authored environment sources, and the id lookups between morphemes, rules and allomorphs.

use super::*;

impl Searcher<'_> {
    pub(super) fn morpheme_name(&self, m: MorphemeId) -> Option<String> {
        let key = &self.g.morphemes.get(m.0 as usize)?.xml_key;
        (!key.is_empty()).then(|| key.clone())
    }

    pub(super) fn morph_ref(
        &self,
        morpheme: MorphemeId,
        allomorph: Option<AllomorphId>,
    ) -> Option<MorphRef> {
        Some(MorphRef {
            morpheme: self.morpheme_name(morpheme)?,
            allomorph: allomorph.and_then(|a| self.g.allomorph_xml_key(a).map(str::to_string)),
            guid: super::super::morpheme_guid(self.g, morpheme),
            form_guid: allomorph.and_then(|a| self.form_guid(a)),
        })
    }

    /// The FieldWorks `MoForm` guid of an allomorph; `None` for HC XML and for an allomorph without a source form.
    pub(super) fn form_guid(&self, a: AllomorphId) -> Option<String> {
        self.g
            .allomorph_sources
            .get(a.0 as usize)?
            .form_guids
            .iter()
            .flatten()
            .next()
            .cloned()
    }

    /// The authored source of the `index`th environment of an allomorph.
    pub(super) fn environment_source(
        &self,
        a: AllomorphId,
        index: Option<u32>,
    ) -> Option<&EnvironmentSource> {
        let envs = match *self.g.allomorph_owners.get(a.0 as usize)? {
            AllomorphOwner::Root(le, i) => {
                &self
                    .g
                    .entries
                    .get(le.0 as usize)?
                    .allomorphs
                    .get(i as usize)?
                    .environments
            }
            AllomorphOwner::Affix(rule, i) => {
                &self
                    .g
                    .mrules
                    .get(rule.0 as usize)?
                    .affix_allomorphs()?
                    .get(i as usize)?
                    .environments
            }
        };
        envs.get(index? as usize)?.source.as_ref()
    }

    /// Whether a morpheme was built from a FieldWorks model, whose ids are opaque guids that must not reach a sentence.
    pub(super) fn is_snapshot_morpheme(&self, m: MorphemeId) -> bool {
        self.g
            .morphemes
            .get(m.0 as usize)
            .is_some_and(|i| i.source_msa_guid.is_some() || i.source_infl_type_guid.is_some())
    }

    /// The authored form text of an allomorph (halves of a circumfix joined), else of the morpheme's first allomorph.
    pub(super) fn form_text(
        &self,
        m: MorphemeId,
        allomorph: Option<AllomorphId>,
    ) -> Option<String> {
        let first = || match self.owners.get(m.0 as usize)?.as_ref()? {
            MorphemeOwner::LexEntry(le) => {
                Some(self.g.entries.get(le.0 as usize)?.allomorphs.first()?.id)
            }
            MorphemeOwner::MRule(r) => Some(
                self.g
                    .mrules
                    .get(r.0 as usize)?
                    .affix_allomorphs()?
                    .first()?
                    .id,
            ),
        };
        let a = allomorph.or_else(first)?;
        let texts: Vec<&str> = self
            .g
            .allomorph_sources
            .get(a.0 as usize)?
            .form_texts
            .iter()
            .flatten()
            .map(String::as_str)
            .collect();
        (!texts.is_empty()).then(|| texts.join(" ... "))
    }

    /// A snapshot-route morph for `plain`: its form text and gloss (`-ak 'PL'`), the form alone without a gloss.
    pub(super) fn snapshot_label(&self, m: MorphemeId, allomorph: Option<AllomorphId>) -> String {
        let gloss = self
            .g
            .morphemes
            .get(m.0 as usize)
            .and_then(|i| i.gloss.as_deref())
            .filter(|g| !g.is_empty())
            .map(|g| format!("'{}'", g.replace('\\', "\\\\").replace('\'', "\\'")));
        match (self.form_text(m, allomorph), gloss) {
            (Some(form), Some(gloss)) => format!("{form} {gloss}"),
            (Some(form), None) => form,
            (None, Some(gloss)) => gloss,
            (None, None) => "a morph with no form text or gloss".to_string(),
        }
    }

    /// A morpheme for `plain`: on a snapshot its form text and gloss; else its grammar.xml id, then its gloss (else its `MorphemeId` text) when that adds something.
    pub(super) fn label(&self, m: MorphemeId) -> String {
        if self.is_snapshot_morpheme(m) {
            return self.snapshot_label(m, None);
        }
        let Some(info) = self.g.morphemes.get(m.0 as usize) else {
            return String::new();
        };
        let name = [info.gloss.as_deref(), info.morph_id.as_deref()]
            .into_iter()
            .flatten()
            .find(|n| !n.is_empty() && *n != info.xml_key);
        match name {
            Some(n) => format!(
                "{} (\"{}\")",
                info.xml_key,
                n.replace('\\', "\\\\").replace('"', "\\\"")
            ),
            None => info.xml_key.clone(),
        }
    }

    pub(super) fn label_with(&self, m: MorphemeId, allomorph: Option<AllomorphId>) -> String {
        if self.is_snapshot_morpheme(m) {
            return self.snapshot_label(m, allomorph);
        }
        match allomorph.and_then(|a| self.g.allomorph_xml_key(a)) {
            Some(a) => format!("{} [{a}]", self.label(m)),
            None => self.label(m),
        }
    }

    /// The pinned morpheme a rule realizes; `None` for a rule no morpheme is built from.
    pub(super) fn morpheme_of_rule(&self, rule: MRuleId) -> Option<MorphemeId> {
        self.owners
            .iter()
            .position(|o| matches!(o, Some(MorphemeOwner::MRule(r)) if *r == rule))
            .map(|i| MorphemeId(i as u32))
    }

    pub(super) fn morpheme_of_allomorph(&self, a: AllomorphId) -> Option<MorphemeId> {
        super::super::allomorph_morpheme(self.g, a)
    }
}

/// The one guid every candidate rule carries; `None` when there is none or the candidates differ, because the trace cannot say which of several equal rules fired.
pub(super) fn unique_guid<'a>(mut guids: impl Iterator<Item = Option<&'a str>>) -> Option<String> {
    let first = guids.next()??;
    guids.all(|g| g == Some(first)).then(|| first.to_string())
}

#[cfg(test)]
mod tests {
    use super::super::test_support::*;
    use super::*;
    use crate::why_not::{why_not, Candidate, ExpectedMorph, WhyNotRequest};
    use pg_grammar_model::model::MorphemeOwner as Owner;
    use std::sync::Arc;

    fn request(word: &str, positions: &[&str]) -> WhyNotRequest<'static> {
        let word: &'static str = Box::leak(word.to_string().into_boxed_str());
        WhyNotRequest {
            word,
            candidates: vec![Candidate {
                positions: positions
                    .iter()
                    .map(|p| vec![ExpectedMorph::new(*p)])
                    .collect(),
            }],
            root_index: None,
        }
    }

    #[test]
    fn morphs_carry_the_fieldworks_guids_the_grammar_has() {
        let mut g = load("why-not-environments.xml");
        let sal = g.entries[entry(&g, "eSal")].morpheme.0 as usize;
        g.morphemes[sal].owner = Some(Owner {
            entry_guid: "11111111-1111-1111-1111-111111111111".into(),
            keys_by_infl_type: false,
        });
        g.morphemes[sal].source_msa_guid = Some("22222222-2222-2222-2222-222222222222".into());
        let morpher = Morpher::new(Arc::new(g), 5_000_000);
        let report = why_not(&morpher, &request("salk", &["eSal", "mrSufK"])).unwrap();
        let WhyNotOutcome::Rejected(f) = &report.results[0].outcome else {
            panic!("{:?}", report.results[0].outcome)
        };
        let guid = f.morphs[0].guid.as_ref().expect("the entry has guids");
        assert_eq!(
            guid.entry_guid.as_deref(),
            Some("11111111-1111-1111-1111-111111111111")
        );
        assert_eq!(
            guid.msa_guid.as_deref(),
            Some("22222222-2222-2222-2222-222222222222")
        );
        let ok = why_not(&morpher, &request("salt", &["eSal", "mrSufT"])).unwrap();
        let WhyNotOutcome::Accepted(a) = &ok.results[0].outcome else {
            panic!("{:?}", ok.results[0].outcome)
        };
        assert_eq!(a.used[0].guid, a.analysis.morphs[0].guid);
        assert!(a.used[0].guid.is_some());
        assert!(a.used[1].guid.is_none(), "the suffix has no guids");
    }

    #[test]
    fn a_hand_written_grammar_has_no_guids_and_says_nothing_instead() {
        let morpher = Morpher::new(Arc::new(load("why-not-environments.xml")), 5_000_000);
        let report = why_not(&morpher, &request("salk", &["eSal", "mrSufK"])).unwrap();
        let WhyNotOutcome::Rejected(f) = &report.results[0].outcome else {
            panic!()
        };
        let morphs = serde_json::to_string(&f.morphs).unwrap();
        assert!(!morphs.contains("guid"), "{morphs}");
    }

    #[test]
    fn plain_names_a_morpheme_by_its_id_and_morpheme_id_text() {
        let morpher = Morpher::new(Arc::new(load("why-not-environments.xml")), 5_000_000);
        let report = why_not(&morpher, &request("salk", &["eSal", "mrSufK"])).unwrap();
        let WhyNotOutcome::Rejected(f) = &report.results[0].outcome else {
            panic!()
        };
        assert!(f.plain.contains("aSal of eSal (\"SAL\")"), "{}", f.plain);
    }

    #[test]
    fn quotes_in_a_gloss_are_escaped_in_plain() {
        let mut g = load("why-not-environments.xml");
        let sal = g.entries[entry(&g, "eSal")].morpheme.0 as usize;
        g.morphemes[sal].gloss = Some("say \"hi\" \\".into());
        let morpher = Morpher::new(Arc::new(g), 5_000_000);
        let report = why_not(&morpher, &request("salk", &["eSal", "mrSufK"])).unwrap();
        let WhyNotOutcome::Rejected(f) = &report.results[0].outcome else {
            panic!()
        };
        assert!(f.plain.contains(r#"eSal ("say \"hi\" \\")"#), "{}", f.plain);
    }

    fn snapshot_morpheme(forms: &[Option<&str>], gloss: Option<&str>) -> String {
        let mut g = load("why-not-environments.xml");
        let e = entry(&g, "eSal");
        let (m, a) = (g.entries[e].morpheme, g.entries[e].allomorphs[0].id);
        g.morphemes[m.0 as usize].source_msa_guid = Some("msa".into());
        g.morphemes[m.0 as usize].gloss = gloss.map(str::to_string);
        g.allomorph_sources[a.0 as usize].form_texts =
            forms.iter().map(|f| f.map(str::to_string)).collect();
        let morpher = Morpher::new(Arc::new(g), 5_000_000);
        Searcher::new(morpher.grammar(), &morpher).label_with(m, Some(a))
    }

    #[test]
    fn a_circumfix_names_both_halves_in_order() {
        let both = snapshot_morpheme(&[Some("ka-"), Some("-ta")], Some("CIRC"));
        assert_eq!(both, "ka- ... -ta 'CIRC'");
    }

    #[test]
    fn a_snapshot_morph_falls_back_to_gloss_then_to_a_fixed_phrase() {
        assert_eq!(snapshot_morpheme(&[], Some("PL")), "'PL'");
        assert_eq!(snapshot_morpheme(&[Some("-ak")], None), "-ak");
        assert_eq!(
            snapshot_morpheme(&[], None),
            "a morph with no form text or gloss"
        );
    }
}
