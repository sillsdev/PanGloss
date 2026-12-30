//! Human-approved `WfiGloss` merging keyed per analysis with surface-only fallback and IR sync.

use crate::lexicon::{analysis_signature, Lexicon};
use crate::readings::{
    Dropped, Marks, NotSaid, Reading, Source, TranslateMode, Translation, Uncertain, MAX_READINGS,
};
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

fn sense_ids_for_analyses(
    lexicon: &Lexicon,
    analyses: &[Vec<Piece>],
    idxs: &[usize],
) -> Vec<String> {
    let mut ids = Vec::new();
    for &idx in idxs {
        let Some(pieces) = analyses.get(idx) else {
            continue;
        };
        for piece in pieces {
            let entry = lexicon.entry_of(&piece.entry, &piece.msa);
            for sense in lexicon.senses(entry, Some(&piece.msa)) {
                if !ids.contains(&sense.id) {
                    ids.push(sense.id.clone());
                }
            }
        }
    }
    ids
}

fn partition_senses(
    senses: &[String],
    lexicon: &Lexicon,
    analyses: &[Vec<Piece>],
    matching: &[usize],
    remaining: &[usize],
) -> (Vec<String>, Vec<String>) {
    let match_ids = sense_ids_for_analyses(lexicon, analyses, matching);
    let rem_ids = sense_ids_for_analyses(lexicon, analyses, remaining);
    let matched: Vec<String> = senses
        .iter()
        .filter(|id| match_ids.contains(id))
        .cloned()
        .collect();
    let kept: Vec<String> = senses
        .iter()
        .filter(|id| rem_ids.contains(id))
        .cloned()
        .collect();
    // Shared complex-form entry senses do not appear on individual piece MSAs; keep them on both sides.
    if matched.is_empty() && kept.is_empty() && !senses.is_empty() {
        return (senses.to_vec(), senses.to_vec());
    }
    (matched, kept)
}

fn lift_marks(
    marks: &[Marks],
    fallback: &Reading,
) -> (Vec<Uncertain>, Vec<NotSaid>, Vec<Dropped>, Vec<Marks>) {
    if marks.is_empty() {
        return (
            fallback.uncertain.clone(),
            fallback.not_said.clone(),
            fallback.dropped.clone(),
            Vec::new(),
        );
    }
    if marks.len() == 1 {
        let only = &marks[0];
        return (
            only.uncertain.clone(),
            only.not_said.clone(),
            only.dropped.clone(),
            Vec::new(),
        );
    }
    let same = marks.windows(2).all(|w| {
        (&w[0].uncertain, &w[0].not_said, &w[0].dropped)
            == (&w[1].uncertain, &w[1].not_said, &w[1].dropped)
    });
    if same {
        let shared = &marks[0];
        (
            shared.uncertain.clone(),
            shared.not_said.clone(),
            shared.dropped.clone(),
            Vec::new(),
        )
    } else if marks.iter().any(|m| m.uncertain.is_empty()) {
        (Vec::new(), Vec::new(), Vec::new(), marks.to_vec())
    } else {
        let mut all = Vec::new();
        for &each in marks.iter().flat_map(|m| &m.uncertain) {
            insert_new(&mut all, each);
        }
        (all, Vec::new(), Vec::new(), marks.to_vec())
    }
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
            .map(|pos| {
                let target = &translation.readings[pos];
                let shares_other_analysis = target
                    .analyses
                    .iter()
                    .any(|a| !matching_analyses.contains(a));
                if !shares_other_analysis {
                    let removed = translation.readings.remove(pos);
                    for a in &removed.analyses {
                        insert_new(&mut reading_analyses, *a);
                    }
                    (
                        removed.senses,
                        removed.uncertain,
                        removed.not_said,
                        removed.dropped,
                        removed.per_analysis,
                        removed.explain,
                    )
                } else {
                    // Split shared reading so both sides keep only their own senses and marks.
                    let remaining: Vec<usize> = target
                        .analyses
                        .iter()
                        .copied()
                        .filter(|a| !matching_analyses.contains(a))
                        .collect();
                    let (matched_senses, kept_senses) = partition_senses(
                        &target.senses,
                        lexicon,
                        analyses,
                        &matching_analyses,
                        &remaining,
                    );
                    let (matched_marks, kept_marks): (Vec<Marks>, Vec<Marks>) = target
                        .per_analysis
                        .iter()
                        .cloned()
                        .partition(|m| matching_analyses.contains(&m.analysis));
                    let (m_unc, m_ns, m_drop, m_pa) = lift_marks(&matched_marks, target);
                    let (k_unc, k_ns, k_drop, k_pa) = lift_marks(&kept_marks, target);
                    let matched_explain = target.explain.clone();
                    let target_mut = &mut translation.readings[pos];
                    target_mut.analyses = remaining;
                    target_mut.senses = kept_senses;
                    target_mut.uncertain = k_unc;
                    target_mut.not_said = k_ns;
                    target_mut.dropped = k_drop;
                    target_mut.per_analysis = k_pa;
                    (matched_senses, m_unc, m_ns, m_drop, m_pa, matched_explain)
                }
            });
        let (senses, uncertain, not_said, dropped, per_analysis, explain) = existing.unwrap_or((
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            None,
        ));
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
