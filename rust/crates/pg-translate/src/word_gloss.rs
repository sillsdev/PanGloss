//! Human-approved `WfiGloss` merging while preserving metadata and syncing native IR rows.

use crate::lexicon::Lexicon;
use crate::readings::{Reading, Source, TranslateMode, Translation, MAX_READINGS};
use crate::sorted::insert_new;

pub(crate) fn merge_wfi_glosses(
    mut translation: Translation,
    lexicon: &Lexicon,
    word: &str,
    analyses_len: usize,
    mode: TranslateMode,
) -> Translation {
    let raw_glosses = lexicon.wfi_glosses(word);
    if raw_glosses.is_empty() {
        return translation;
    }

    let mut deduped: Vec<String> = Vec::new();
    for gloss in raw_glosses {
        let trimmed = gloss.trim();
        if !trimmed.is_empty() && !deduped.iter().any(|existing| existing == trimmed) {
            deduped.push(trimmed.to_string());
        }
    }
    if deduped.is_empty() {
        return translation;
    }

    let default_analyses: Vec<usize> = (0..analyses_len).collect();
    let mut merged: Vec<Reading> = Vec::with_capacity(deduped.len() + translation.readings.len());
    #[cfg(not(target_family = "wasm"))]
    let mut ir_entries: Vec<(Vec<usize>, bool)> = Vec::new();
    for text in deduped {
        let mut reading_analyses = default_analyses.clone();
        let existing = translation
            .readings
            .iter()
            .position(|r| r.text == text)
            .map(|pos| translation.readings.remove(pos));
        let (senses, uncertain, not_said, dropped, per_analysis, explain) = match existing {
            Some(ex) => {
                for a in ex.analyses {
                    insert_new(&mut reading_analyses, a);
                }
                (
                    ex.senses,
                    ex.uncertain,
                    ex.not_said,
                    ex.dropped,
                    ex.per_analysis,
                    ex.explain,
                )
            }
            None => (
                Vec::new(),
                Vec::new(),
                Vec::new(),
                Vec::new(),
                Vec::new(),
                None,
            ),
        };
        #[cfg(not(target_family = "wasm"))]
        if mode == TranslateMode::Ir {
            ir_entries.push((reading_analyses.clone(), !uncertain.is_empty()));
        }
        merged.push(Reading {
            text,
            source: Source::WordGloss,
            analyses: reading_analyses,
            senses,
            uncertain,
            not_said,
            dropped,
            per_analysis,
            explain,
        });
    }
    #[cfg(not(target_family = "wasm"))]
    if mode == TranslateMode::Ir {
        crate::ir_export::prepend_word_gloss_ir_readings(&mut translation.ir_readings, &ir_entries);
    }
    #[cfg(target_family = "wasm")]
    let _ = mode;
    merged.extend(translation.readings);
    if merged.len() > MAX_READINGS {
        merged.truncate(MAX_READINGS);
        translation.truncated = true;
    }
    translation.readings = merged;
    translation
}
