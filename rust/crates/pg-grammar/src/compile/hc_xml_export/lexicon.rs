//! The per-entry dispatch `HCLoader` makes into stem entries and affix rules of the Morphology and Clitics strata, variant entries included.

use std::collections::HashMap;

use pg_snapshot::*;

use super::affix_rules::RuleOut;
use super::entries::StemSource;
use super::Exporter;
use crate::compile::lexicon::{entry_yields_variant_refs, get_infl_types, lex_entry_form_reason};
use crate::compile::msa_merge::MsaMerge;

/// What the lexicon writes into the two strata.
#[derive(Default)]
pub(super) struct LexiconOut {
    pub(super) entries: String,
    pub(super) clitic_entries: String,
    pub(super) rules: Vec<RuleOut>,
}

/// One entry's forms, split by the stratum and by whether each builds a stem entry or an affix rule.
struct Forms<'a> {
    stems: [Vec<&'a Allomorph>; 2],
    affixes: [Vec<&'a Allomorph>; 2],
}

const CLITIC: [bool; 2] = [false, true];

impl<'a> Exporter<'a> {
    fn forms(&mut self, entry: &'a LexEntry) -> Forms<'a> {
        let mut forms = Forms {
            stems: [Vec::new(), Vec::new()],
            affixes: [Vec::new(), Vec::new()],
        };
        for allo in &entry.allomorphs {
            if allo.is_abstract {
                continue;
            }
            let blank = allo.forms.iter().all(|f| f.form.trim().is_empty());
            if blank && allo.process.is_none() {
                continue;
            }
            // A circumfix is written from its halves; its own form is neither a stem nor a rule form.
            if allo.morph_type == MorphType::Circumfix
                && entry.lexeme_morph_type == MorphType::Circumfix
            {
                continue;
            }
            match allo.morph_type {
                MorphType::Root
                | MorphType::Stem
                | MorphType::BoundRoot
                | MorphType::BoundStem
                | MorphType::Clitic
                | MorphType::Particle => {}
                MorphType::Prefix | MorphType::Suffix => forms.affixes[0].push(allo),
                MorphType::Proclitic | MorphType::Enclitic => forms.affixes[1].push(allo),
                other => self.refuse(
                    "morph_type_unsupported",
                    format!(
                        "allomorph {:?}: morph type {other:?} is not written",
                        allo.guid
                    ),
                ),
            }
            for (bucket, clitic) in CLITIC.into_iter().enumerate() {
                if allo.morph_type != MorphType::Phrase
                    && lex_entry_form_reason(allo, clitic).is_none()
                {
                    forms.stems[bucket].push(allo);
                }
            }
        }
        forms
    }

    pub(super) fn lexicon(&mut self, merge: &MsaMerge<'a>) -> LexiconOut {
        let entries: &'a [LexEntry] = &self.s.lexicon.entries;
        let by_guid: HashMap<&str, &'a LexEntry> =
            entries.iter().map(|e| (e.guid.as_str(), e)).collect();
        let by_sense: HashMap<&str, (&'a LexEntry, &'a Sense)> = entries
            .iter()
            .flat_map(|e| e.senses.iter().map(move |s| (s.guid.as_str(), (e, s))))
            .collect();
        let mut out = LexiconOut::default();
        for entry in entries {
            let forms = self.forms(entry);
            let msas = merge.unique(&entry.msas);
            let has_stem_msa = msas.iter().any(|m| matches!(m, Msa::Stem { .. }));
            if has_stem_msa && !forms.affixes[0].is_empty() {
                self.refuse(
                    "stem_msa_on_affix_forms",
                    format!("entry {:?} has a stem MSA and affix forms", entry.guid),
                );
            }
            for msa in msas {
                for (bucket, clitic) in CLITIC.into_iter().enumerate() {
                    if matches!(msa, Msa::Stem { .. }) && !forms.stems[bucket].is_empty() {
                        let source = StemSource {
                            owner: entry,
                            main: entry,
                            msa,
                            infl_type: None,
                        };
                        self.push_stem(&mut out, source, &forms.stems[bucket], clitic);
                    }
                    if !forms.affixes[bucket].is_empty() {
                        let allos = &forms.affixes[bucket];
                        out.rules
                            .extend(self.affix_rule(entry, entry, msa, allos, clitic));
                    }
                }
            }
            if entry_yields_variant_refs(entry) {
                for entry_ref in &entry.entry_refs {
                    self.variant(
                        &mut out, entry, entry_ref, &forms, &by_guid, &by_sense, merge,
                    );
                }
            }
        }
        out
    }

    fn push_stem(
        &mut self,
        out: &mut LexiconOut,
        source: StemSource<'a>,
        allos: &[&Allomorph],
        clitic: bool,
    ) {
        if let Some(xml) = self.stem_entry(source, allos) {
            if clitic {
                out.clitic_entries.push_str(&xml);
            } else {
                out.entries.push_str(&xml);
            }
        }
    }

    /// A senseless entry's forms under each component's analyses (`HCLoader.LoadLexEntries` and `LoadMorphologicalRules`).
    #[allow(clippy::too_many_arguments)]
    fn variant(
        &mut self,
        out: &mut LexiconOut,
        variant: &'a LexEntry,
        entry_ref: &'a EntryRef,
        forms: &Forms<'a>,
        by_guid: &HashMap<&str, &'a LexEntry>,
        by_sense: &HashMap<&str, (&'a LexEntry, &'a Sense)>,
        merge: &MsaMerge<'a>,
    ) {
        let infl_type_by_guid = self
            .s
            .morphology
            .lex_entry_infl_types
            .iter()
            .map(|t| (t.guid.as_str(), t))
            .collect();
        let infl_types = get_infl_types(entry_ref.variant_entry_types(), &infl_type_by_guid);
        for component in entry_ref.component_lexemes() {
            let (main, msas): (&'a LexEntry, Vec<&'a Msa>) =
                if let Some(&main) = by_guid.get(component.as_str()) {
                    (main, merge.unique(&main.msas))
                } else if let Some(&(main, sense)) = by_sense.get(component.as_str()) {
                    let sense_msa = main
                        .msas
                        .iter()
                        .filter(|m| Some(m.guid()) == sense.msa.as_deref());
                    (main, merge.unique(sense_msa))
                } else {
                    continue;
                };
            for (bucket, clitic) in CLITIC.into_iter().enumerate() {
                if forms.stems[bucket].is_empty() {
                    continue;
                }
                for &infl_type in &infl_types {
                    for &msa in msas.iter().filter(|m| matches!(m, Msa::Stem { .. })) {
                        let source = StemSource {
                            owner: variant,
                            main,
                            msa,
                            infl_type,
                        };
                        self.push_stem(out, source, &forms.stems[bucket], clitic);
                    }
                }
            }
            for (bucket, clitic) in CLITIC.into_iter().enumerate() {
                if forms.affixes[bucket].is_empty() {
                    continue;
                }
                for &msa in &msas {
                    let allos = &forms.affixes[bucket];
                    out.rules
                        .extend(self.affix_rule(variant, main, msa, allos, clitic));
                }
            }
        }
    }
}
