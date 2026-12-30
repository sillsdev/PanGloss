//! Human-approved `WfiGloss` merging keyed per analysis with surface-only fallback and IR sync.

use crate::lexicon::{analysis_signature, Lexicon};
use crate::readings::{Reading, Source, TranslateMode, Translation, MAX_READINGS};
use crate::sorted::insert_new;
use crate::Piece;

fn dedup_trimmed(raw: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for gloss in raw {
        let trimmed = gloss.trim();
        if !trimmed.is_empty() && !out.iter().any(|existing: &String| existing == trimmed) {
            out.push(trimmed.to_string());
        }
    }
    out
}

pub(crate) fn merge_wfi_glosses(
    mut translation: Translation,
    lexicon: &Lexicon,
    word: &str,
    analyses: &[Vec<Piece>],
    mode: TranslateMode,
) -> Translation {
    let fallback_glosses = dedup_trimmed(lexicon.wfi_glosses(word));
    // Group distinct gloss strings in deterministic order with the exact analysis indices they belong to.
    let mut ordered_glosses: Vec<(String, Vec<usize>)> = Vec::new();
    let mut push_gloss = |text: String, analysis: Option<usize>| {
        if let Some((_, list)) = ordered_glosses.iter_mut().find(|(t, _)| t == &text) {
            if let Some(idx) = analysis {
                insert_new(list, idx);
            }
        } else {
            let list = analysis.into_iter().collect();
            ordered_glosses.push((text, list));
        }
    };

    if analyses.is_empty() {
        for text in fallback_glosses {
            push_gloss(text, None);
        }
    } else {
        for (idx, pieces) in analyses.iter().enumerate() {
            let sig = analysis_signature(lexicon, pieces);
            let specific = dedup_trimmed(lexicon.wfi_glosses_for_analysis(word, &sig));
            let chosen = if !specific.is_empty() {
                specific
            } else {
                fallback_glosses.clone()
            };
            for text in chosen {
                push_gloss(text, Some(idx));
            }
        }
    }

    if ordered_glosses.is_empty() {
        return translation;
    }

    let mut merged: Vec<Reading> =
        Vec::with_capacity(ordered_glosses.len() + translation.readings.len());
    #[cfg(not(target_family = "wasm"))]
    let mut ir_entries: Vec<(Vec<usize>, bool)> = Vec::new();
    for (text, matching_analyses) in ordered_glosses {
        let mut reading_analyses = matching_analyses.clone();
        let existing = translation
            .readings
            .iter()
            .position(|r| r.text == text)
            .and_then(|pos| {
                let target = &translation.readings[pos];
                let shares_other_analysis = target
                    .analyses
                    .iter()
                    .any(|a| !matching_analyses.contains(a));
                if !shares_other_analysis {
                    Some(translation.readings.remove(pos))
                } else {
                    // Preserve non-matching homograph analyses on their own computed reading.
                    let remaining: Vec<usize> = target
                        .analyses
                        .iter()
                        .copied()
                        .filter(|a| !matching_analyses.contains(a))
                        .collect();
                    let target_mut = &mut translation.readings[pos];
                    target_mut.analyses = remaining;
                    target_mut
                        .per_analysis
                        .retain(|m| !matching_analyses.contains(&m.analysis));
                    if target_mut.per_analysis.len() == 1 {
                        let only = target_mut.per_analysis.pop().expect("len checked");
                        target_mut.uncertain = only.uncertain;
                        target_mut.not_said = only.not_said;
                        target_mut.dropped = only.dropped;
                    }
                    None
                }
            });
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
