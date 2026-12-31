//! The readings a `suggest` request asked for, projected from the verdicts its caller hands in; nothing here parses.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use pg_grammar::model::{Grammar, LexEntryId};
use pg_parse::WordAnalysis;
use unicode_normalization::UnicodeNormalization;

use super::{SuggestMorph, SuggestReading, Suggestion};
use crate::ops::predict::synthesize::{extract_pos_abbr, official_root_meta};
use crate::ops::stems::MorphemeDisplayInfo;
use crate::ops::stems_display::morpheme_info_of;
use crate::verdict::{Status, WordVerdict};

/// Gives each suggestion the search judged as a whole word its readings; `verdict_of` answers for its word as searched.
pub(super) fn attach(
    grammar: &Grammar,
    suggestions: &mut [Suggestion],
    mut verdict_of: impl FnMut(&str) -> Option<Arc<WordVerdict>>,
) {
    let verdicts: Vec<Option<Arc<WordVerdict>>> = suggestions
        .iter()
        .map(|s| {
            s.has_verdict
                .then(|| verdict_of(&s.word))
                .flatten()
                .filter(|v| v.status == Status::Accepted)
        })
        .collect();
    let ids: HashSet<u32> = verdicts
        .iter()
        .flatten()
        .flat_map(|v| &v.structured)
        .flat_map(|analysis| analysis.morpheme_ids.iter().copied())
        .filter(|&id| id != u32::MAX)
        .collect();
    let shown = Shown::of(grammar, &ids);
    for (suggestion, verdict) in suggestions.iter_mut().zip(verdicts) {
        let Some(verdict) = verdict else {
            continue;
        };
        let mut readings: Vec<SuggestReading> = Vec::new();
        for analysis in &verdict.structured {
            let reading = shown.reading(analysis);
            if !reading.morphs.is_empty() && !readings.contains(&reading) {
                readings.push(reading);
            }
        }
        suggestion.analyses = (!readings.is_empty()).then_some(readings);
    }
}

/// The display data of the morphemes one group's readings name.
struct Shown<'g> {
    grammar: &'g Grammar,
    info: std::collections::BTreeMap<String, MorphemeDisplayInfo>,
    /// Each named root morpheme's first entry.
    entries: HashMap<u32, usize>,
}

impl<'g> Shown<'g> {
    fn of(grammar: &'g Grammar, ids: &HashSet<u32>) -> Self {
        let info = morpheme_info_of(
            grammar,
            ids.iter().map(|&id| (id.to_string(), id)).collect(),
        );
        let mut entries = HashMap::new();
        for (at, entry) in grammar.entries.iter().enumerate() {
            if ids.contains(&entry.morpheme.0) {
                entries.entry(entry.morpheme.0).or_insert(at);
            }
        }
        Self {
            grammar,
            info,
            entries,
        }
    }

    fn reading(&self, analysis: &WordAnalysis) -> SuggestReading {
        let morphs = analysis
            .morpheme_ids
            .iter()
            .enumerate()
            .filter_map(|(at, &id)| self.morph(analysis, at, id))
            .collect();
        SuggestReading { morphs }
    }

    fn morph(&self, analysis: &WordAnalysis, at: usize, id: u32) -> Option<SuggestMorph> {
        if id == u32::MAX {
            let supplied = analysis
                .morpheme_roots
                .get(at)
                .and_then(Option::as_ref)
                .or(analysis.supplied_root.as_ref())?;
            return Some(SuggestMorph {
                form: supplied.lexical_spelling.nfc().collect(),
                gloss: (!supplied.gloss.is_empty()).then(|| supplied.gloss.nfc().collect()),
                category: extract_pos_abbr(self.grammar, &supplied.syn_fs),
                entry_id: Some(supplied.entry_id.clone()),
            });
        }
        let info = self.info.get(&id.to_string())?;
        let (category, entry_id) = match self.entries.get(&id) {
            Some(&entry) => {
                let (meta, _) = official_root_meta(self.grammar, None, LexEntryId(entry as u32));
                (meta.pos, meta.entry_guid)
            }
            None => (
                None,
                self.grammar
                    .morphemes
                    .get(id as usize)
                    .map(|m| m.xml_key.clone())
                    .filter(|key| !key.is_empty()),
            ),
        };
        Some(SuggestMorph {
            form: info.form.clone(),
            gloss: info.gloss.clone(),
            category,
            entry_id,
        })
    }
}
