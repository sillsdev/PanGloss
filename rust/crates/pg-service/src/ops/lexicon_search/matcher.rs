//! NFD unit tokenization, diacritic/case folding, and bounded weighted Damerau-Levenshtein matching.

use pg_analyzer::rewrite::lowercase_for_locale;
use unicode_normalization::char::is_combining_mark;
use unicode_normalization::UnicodeNormalization;

use super::{IndexedRow, MatchKind, MatchedField, MatchedSpan};
use crate::candidates::EditOp;
use crate::cost_table::{self, CostTable};
use crate::script::is_indic_mark;

/// One unit (base scalar + trailing combining marks) with its exact UTF-8 byte span in the source text.
#[derive(Debug, Clone)]
pub(super) struct TextUnit {
    byte_start: usize,
    byte_end: usize,
    /// Case/diacritic-folded text preserving Indic dependent vowel signs and viramas.
    folded: String,
    /// Same unit with all combining marks stripped, used only in the fallback edit-tier pass.
    folded_base: String,
    is_token_char: bool,
}

/// How a text is compared: with its case, or lowercased by the casing of its language.
#[derive(Debug, Clone, Copy)]
pub(super) struct Fold<'a> {
    pub(super) match_case: bool,
    /// The language of the text, `None` for the analysis language's glosses and features.
    pub(super) language: Option<&'a str>,
}

impl Fold<'_> {
    fn lowercase(self, text: &str) -> String {
        lowercase_for_locale(text, self.language)
    }
}

fn fold_unit(slice: &str, case: Fold<'_>) -> (String, String, bool) {
    let fold = |s: &str, keep_indic: bool| -> String {
        s.nfd()
            .filter(|c| !is_combining_mark(*c) || (keep_indic && is_indic_mark(*c)))
            .collect()
    };
    let (folded, folded_base) = if case.match_case {
        (fold(slice, true), fold(slice, false))
    } else {
        let lower = case.lowercase(slice);
        (fold(&lower, true), fold(&lower, false))
    };
    let is_token_char = folded_base
        .chars()
        .next()
        .or_else(|| slice.chars().next())
        .is_some_and(char::is_alphanumeric);
    (folded, folded_base, is_token_char)
}

/// Splits `text` into base-plus-combining-mark units so `ccc=0` marks (`Mc`, e.g. `\u{0bbe}`) attach alike on query and target.
pub(super) fn tokenize_units(text: &str, case: Fold<'_>) -> Vec<TextUnit> {
    let mut spans: Vec<(usize, usize)> = Vec::new();
    for (byte_pos, ch) in text.char_indices() {
        let end = byte_pos + ch.len_utf8();
        if is_combining_mark(ch) {
            if let Some(last) = spans.last_mut() {
                last.1 = end;
                continue;
            }
        }
        spans.push((byte_pos, end));
    }
    spans
        .into_iter()
        .map(|(byte_start, byte_end)| {
            let (folded, folded_base, is_token_char) = fold_unit(&text[byte_start..byte_end], case);
            TextUnit {
                byte_start,
                byte_end,
                folded,
                folded_base,
                is_token_char,
            }
        })
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum FoldMatchLevel {
    ExactNfd = 0,
    CaseFolded = 1,
    DiacriticFolded = 2,
}

impl FoldMatchLevel {
    fn penalty(self) -> f64 {
        match self {
            Self::ExactNfd => 0.0,
            Self::CaseFolded => 0.01,
            Self::DiacriticFolded => 0.05,
        }
    }
}

fn text_match_level(target_slice: &str, q_nfd: &str, case: Fold<'_>) -> FoldMatchLevel {
    if target_slice.nfd().eq(q_nfd.chars()) {
        return FoldMatchLevel::ExactNfd;
    }
    if !case.match_case
        && case
            .lowercase(target_slice)
            .nfd()
            .eq(case.lowercase(q_nfd).nfd())
    {
        return FoldMatchLevel::CaseFolded;
    }
    FoldMatchLevel::DiacriticFolded
}

fn span_of(units: &[TextUnit], start: usize, end: usize) -> MatchedSpan {
    MatchedSpan {
        start: units[start].byte_start,
        end: units[end - 1].byte_end,
    }
}

fn slice_folded_match(
    target: &[TextUnit],
    query: &[TextUnit],
    target_text: &str,
    q_nfd: &str,
    case: Fold<'_>,
    ignore_indic_marks: bool,
) -> Option<FoldMatchLevel> {
    if target.len() != query.len() {
        return None;
    }
    let eq = if ignore_indic_marks {
        target
            .iter()
            .zip(query)
            .all(|(t, q)| t.folded_base == q.folded_base)
    } else {
        target.iter().zip(query).all(|(t, q)| t.folded == q.folded)
    };
    if !eq {
        return None;
    }
    let span = span_of(target, 0, target.len());
    Some(text_match_level(
        &target_text[span.start..span.end],
        q_nfd,
        case,
    ))
}

fn token_ranges(units: &[TextUnit]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut start = None;
    for (idx, u) in units.iter().enumerate() {
        if u.is_token_char {
            if start.is_none() {
                start = Some(idx);
            }
        } else if let Some(s) = start.take() {
            out.push((s, idx));
        }
    }
    if let Some(s) = start {
        out.push((s, units.len()));
    }
    out
}

/// Weighted Optimal String Alignment (restricted Damerau-Levenshtein) bounded by `max_edits`.
#[allow(clippy::too_many_arguments)]
fn weighted_osa(
    q_nfd: &str,
    query: &[TextUnit],
    target_text: &str,
    target: &[TextUnit],
    max_edits: usize,
    table: &CostTable,
    has_cost_table: bool,
    scratch: &mut [Vec<(u8, u64)>; 3],
) -> Option<u64> {
    if query.len().abs_diff(target.len()) > max_edits {
        return None;
    }
    let (q_lower, t_lower): (Vec<String>, Vec<String>) = if has_cost_table {
        (
            query
                .iter()
                .map(|u| {
                    q_nfd[u.byte_start..u.byte_end]
                        .to_lowercase()
                        .nfd()
                        .collect()
                })
                .collect(),
            target
                .iter()
                .map(|u| {
                    target_text[u.byte_start..u.byte_end]
                        .to_lowercase()
                        .nfd()
                        .collect()
                })
                .collect(),
        )
    } else {
        (Vec::new(), Vec::new())
    };
    let q_unit = |i: usize| -> &str {
        if has_cost_table {
            &q_lower[i]
        } else {
            ""
        }
    };
    let t_unit = |j: usize| -> &str {
        if has_cost_table {
            &t_lower[j]
        } else {
            ""
        }
    };

    let inf_edits = (max_edits + 1) as u8;
    let [prev2, prev, cur] = scratch;
    prev.clear();
    prev.push((0, 0));
    let mut acc_ins = 0u64;
    for j in 0..target.len() {
        acc_ins = acc_ins.saturating_add(table.cost(EditOp::Insert { unit: t_unit(j) }));
        prev.push(((j + 1).min(inf_edits as usize) as u8, acc_ins));
    }
    prev2.clear();

    for i in 1..=query.len() {
        cur.clear();
        let del_cost = prev[0].1.saturating_add(table.cost(EditOp::Delete {
            unit: q_unit(i - 1),
        }));
        cur.push((i.min(inf_edits as usize) as u8, del_cost));

        for j in 1..=target.len() {
            let mut best = (inf_edits, u64::MAX);
            let consider = |best: &mut (u8, u64), cand: (u8, u64)| {
                if cand.0 <= max_edits as u8
                    && (cand.1 < best.1 || (cand.1 == best.1 && cand.0 < best.0))
                {
                    *best = cand;
                }
            };

            if query[i - 1].folded == target[j - 1].folded {
                consider(&mut best, prev[j - 1]);
            } else {
                let sub = table.cost(EditOp::Substitute {
                    from: q_unit(i - 1),
                    to: t_unit(j - 1),
                });
                consider(
                    &mut best,
                    (
                        prev[j - 1].0.saturating_add(1),
                        prev[j - 1].1.saturating_add(sub),
                    ),
                );
            }

            let del = table.cost(EditOp::Delete {
                unit: q_unit(i - 1),
            });
            consider(
                &mut best,
                (prev[j].0.saturating_add(1), prev[j].1.saturating_add(del)),
            );

            let ins = table.cost(EditOp::Insert {
                unit: t_unit(j - 1),
            });
            consider(
                &mut best,
                (
                    cur[j - 1].0.saturating_add(1),
                    cur[j - 1].1.saturating_add(ins),
                ),
            );

            if i > 1
                && j > 1
                && query[i - 1].folded == target[j - 2].folded
                && query[i - 2].folded == target[j - 1].folded
                && query[i - 1].folded != query[i - 2].folded
            {
                let trans = table.cost(EditOp::Transpose {
                    first: q_unit(i - 2),
                    second: q_unit(i - 1),
                });
                consider(
                    &mut best,
                    (
                        prev2[j - 2].0.saturating_add(1),
                        prev2[j - 2].1.saturating_add(trans),
                    ),
                );
            }

            cur.push(best);
        }

        if cur.iter().all(|(e, _)| *e as usize > max_edits) {
            return None;
        }
        std::mem::swap(prev2, prev);
        std::mem::swap(prev, cur);
    }

    let (edits, cost) = prev[target.len()];
    (edits as usize <= max_edits).then_some(cost)
}

#[derive(Debug, Clone)]
pub(super) struct FieldMatch {
    pub(super) score: f64,
    pub(super) match_kind: MatchKind,
    pub(super) spans: Vec<MatchedSpan>,
    pub(super) is_fuzzy: bool,
    pub(super) suggestion: String,
}

fn tier_match_kind(is_fuzzy: bool, non_fuzzy: MatchKind) -> MatchKind {
    if is_fuzzy {
        MatchKind::Fuzzy
    } else {
        non_fuzzy
    }
}

#[allow(clippy::too_many_arguments)]
fn match_units_tier(
    t_units: &[TextUnit],
    query_units: &[TextUnit],
    tokens: &[(usize, usize)],
    target_text: &str,
    q_nfd: &str,
    case: Fold<'_>,
    whole_word: bool,
    ignore_indic_marks: bool,
    score_offset: f64,
    is_fuzzy: bool,
) -> Option<FieldMatch> {
    let q_len = query_units.len();
    if let Some(level) = slice_folded_match(
        t_units,
        query_units,
        target_text,
        q_nfd,
        case,
        ignore_indic_marks,
    ) {
        return Some(FieldMatch {
            score: score_offset + level.penalty(),
            match_kind: tier_match_kind(is_fuzzy, MatchKind::Exact),
            spans: vec![MatchedSpan {
                start: 0,
                end: target_text.len(),
            }],
            is_fuzzy,
            suggestion: target_text.to_string(),
        });
    }

    let mut best_token_level: Option<FoldMatchLevel> = None;
    let mut token_spans = Vec::new();
    for &(ts, te) in tokens {
        if let Some(level) = slice_folded_match(
            &t_units[ts..te],
            query_units,
            target_text,
            q_nfd,
            case,
            ignore_indic_marks,
        ) {
            best_token_level = Some(match best_token_level {
                Some(prev) => prev.min(level),
                None => level,
            });
            token_spans.push(span_of(t_units, ts, te));
        }
    }
    if let Some(level) = best_token_level {
        return Some(FieldMatch {
            score: score_offset + 0.10 + level.penalty(),
            match_kind: tier_match_kind(is_fuzzy, MatchKind::Exact),
            spans: token_spans,
            is_fuzzy,
            suggestion: target_text.to_string(),
        });
    }

    if whole_word {
        return None;
    }

    if t_units.len() > q_len {
        if let Some(level) = slice_folded_match(
            &t_units[..q_len],
            query_units,
            target_text,
            q_nfd,
            case,
            ignore_indic_marks,
        ) {
            return Some(FieldMatch {
                score: score_offset + 0.20 + level.penalty(),
                match_kind: tier_match_kind(is_fuzzy, MatchKind::Prefix),
                spans: vec![span_of(t_units, 0, q_len)],
                is_fuzzy,
                suggestion: target_text.to_string(),
            });
        }
    }

    let mut best_tp_level: Option<FoldMatchLevel> = None;
    let mut tp_spans = Vec::new();
    for &(ts, te) in tokens {
        if te - ts > q_len {
            if let Some(level) = slice_folded_match(
                &t_units[ts..ts + q_len],
                query_units,
                target_text,
                q_nfd,
                case,
                ignore_indic_marks,
            ) {
                best_tp_level = Some(match best_tp_level {
                    Some(prev) => prev.min(level),
                    None => level,
                });
                tp_spans.push(span_of(t_units, ts, ts + q_len));
            }
        }
    }
    if let Some(level) = best_tp_level {
        return Some(FieldMatch {
            score: score_offset + 0.30 + level.penalty(),
            match_kind: tier_match_kind(is_fuzzy, MatchKind::Prefix),
            spans: tp_spans,
            is_fuzzy,
            suggestion: target_text.to_string(),
        });
    }

    if t_units.len() > q_len {
        let mut best_sub_level: Option<FoldMatchLevel> = None;
        let mut sub_spans = Vec::new();
        let mut idx = 0;
        while idx + q_len <= t_units.len() {
            if let Some(level) = slice_folded_match(
                &t_units[idx..idx + q_len],
                query_units,
                target_text,
                q_nfd,
                case,
                ignore_indic_marks,
            ) {
                best_sub_level = Some(match best_sub_level {
                    Some(prev) => prev.min(level),
                    None => level,
                });
                sub_spans.push(span_of(t_units, idx, idx + q_len));
                idx += q_len;
            } else {
                idx += 1;
            }
        }
        if let Some(level) = best_sub_level {
            return Some(FieldMatch {
                score: score_offset + 0.40 + level.penalty(),
                match_kind: tier_match_kind(is_fuzzy, MatchKind::Substring),
                spans: sub_spans,
                is_fuzzy,
                suggestion: target_text.to_string(),
            });
        }
    }
    None
}

#[allow(clippy::too_many_arguments)]
fn match_text(
    target_text: &str,
    q_nfd: &str,
    query_units: &[TextUnit],
    case: Fold<'_>,
    whole_word: bool,
    cost_table: &CostTable,
    has_cost_table: bool,
    scratch: &mut [Vec<(u8, u64)>; 3],
) -> Option<FieldMatch> {
    if target_text.is_empty() || query_units.is_empty() {
        return None;
    }
    let t_units = tokenize_units(target_text, case);
    let q_len = query_units.len();
    let tokens = token_ranges(&t_units);

    // 1. Exact whole-field match.
    if let Some(hit) = match_units_tier(
        &t_units,
        query_units,
        &tokens,
        target_text,
        q_nfd,
        case,
        whole_word,
        false,
        0.0,
        false,
    ) {
        return Some(hit);
    }

    // 2. Vowel-sign-stripped fallback (Indic scripts only): ranked as an edit behind typed-vowel matches.
    let has_indic = t_units.iter().any(|u| u.folded != u.folded_base)
        || query_units.iter().any(|u| u.folded != u.folded_base);
    if has_indic {
        if let Some(hit) = match_units_tier(
            &t_units,
            query_units,
            &tokens,
            target_text,
            q_nfd,
            case,
            whole_word,
            true,
            1.0,
            true,
        ) {
            return Some(hit);
        }
    }

    // 3. Fuzzy match (Damerau-Levenshtein), bounded by query length.
    let max_edits = match q_len {
        0 | 1 => return None,
        2..=4 => 1,
        _ => 2,
    };

    let mut best_fuzzy: Option<(u64, MatchedSpan)> = None;
    let mut try_fuzzy = |start: usize, end: usize| {
        if let Some(cost_units) = weighted_osa(
            q_nfd,
            query_units,
            target_text,
            &t_units[start..end],
            max_edits,
            cost_table,
            has_cost_table,
            scratch,
        ) {
            let span = span_of(&t_units, start, end);
            if best_fuzzy
                .as_ref()
                .is_none_or(|(best_cost, _)| cost_units < *best_cost)
            {
                best_fuzzy = Some((cost_units, span));
            }
        }
    };

    if !whole_word || tokens.len() <= 1 {
        try_fuzzy(0, t_units.len());
    }
    for &(ts, te) in &tokens {
        try_fuzzy(ts, te);
    }

    best_fuzzy.map(|(cost_units, span)| {
        let suggestion = target_text[span.start..span.end].to_string();
        FieldMatch {
            score: 1.0 + (cost_units as f64 / cost_table::UNIT as f64),
            match_kind: MatchKind::Fuzzy,
            spans: vec![span],
            is_fuzzy: true,
            suggestion,
        }
    })
}

#[allow(clippy::too_many_arguments)]
pub(super) fn match_row(
    row: &IndexedRow,
    selected_gloss: Option<&str>,
    q_nfd: &str,
    vernacular: (&[TextUnit], Fold<'_>),
    analysis: (&[TextUnit], Fold<'_>),
    whole_word: bool,
    cost_table: &CostTable,
    has_cost_table: bool,
    scratch: &mut [Vec<(u8, u64)>; 3],
) -> Option<(MatchedField, FieldMatch)> {
    let mut best: Option<(MatchedField, FieldMatch)> = None;
    let mut consider = |field: MatchedField, candidate: Option<FieldMatch>| {
        let Some(cand) = candidate else { return };
        if best.as_ref().is_none_or(|(_, cur)| cand.score < cur.score) {
            best = Some((field, cand));
        }
    };

    consider(
        MatchedField::Form,
        match_text(
            &row.form,
            q_nfd,
            vernacular.0,
            vernacular.1,
            whole_word,
            cost_table,
            has_cost_table,
            scratch,
        ),
    );
    if let Some(citation) = &row.citation_form {
        if citation != &row.form {
            consider(
                MatchedField::CitationForm,
                match_text(
                    citation,
                    q_nfd,
                    vernacular.0,
                    vernacular.1,
                    whole_word,
                    cost_table,
                    has_cost_table,
                    scratch,
                ),
            );
        }
    }
    for allo in &row.allomorphs {
        if allo == &row.form {
            continue;
        }
        consider(
            MatchedField::Allomorph,
            match_text(
                allo,
                q_nfd,
                vernacular.0,
                vernacular.1,
                whole_word,
                cost_table,
                has_cost_table,
                scratch,
            ),
        );
    }
    if let Some(gloss) = selected_gloss {
        consider(
            MatchedField::Gloss,
            match_text(
                gloss,
                q_nfd,
                analysis.0,
                analysis.1,
                whole_word,
                cost_table,
                has_cost_table,
                scratch,
            ),
        );
    }
    for feat in &row.features {
        consider(
            MatchedField::Feature,
            match_text(
                feat,
                q_nfd,
                analysis.0,
                analysis.1,
                whole_word,
                cost_table,
                has_cost_table,
                scratch,
            ),
        );
    }
    best
}
