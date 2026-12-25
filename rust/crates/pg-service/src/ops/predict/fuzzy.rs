//! Damerau-Levenshtein edit-1 prefix verification and optional `pangloss.costTable/1` costing for `predict`.

use pg_grammar::chardef::CharDefId;
use pg_grammar::model::{Grammar, StratumId};
use pg_parse::root_trie::{shape_segment_char_defs, TrieEdit, NO_EDGE_CHAR_DEF};
use pg_rules::shape_feat::segment_with_features;
use unicode_normalization::UnicodeNormalization;

use super::types::PredictKind;
use crate::candidates::{self, EditOp};
use crate::cost_table::{CostTable, UNIT};
use crate::ranking::fold_nfc;

/// Cost of one edit operation under `cost_table`, or flat `UNIT` without one (matching `suggest`).
#[inline]
pub fn op_cost_units(op: EditOp<'_>, cost_table: Option<&CostTable>) -> u64 {
    match cost_table {
        Some(table) => table.cost(op),
        None => UNIT,
    }
}

/// Returns `(edits, kind, edit_cost_units)` for the cheapest `<= 1` Damerau-Levenshtein prefix edit over NFD grapheme units, or `None`.
pub fn best_prefix_edit(
    prefix_folded_nfc: &str,
    word_folded_nfc: &str,
    cost_table: Option<&CostTable>,
) -> Option<(u8, PredictKind, u64)> {
    if prefix_folded_nfc.is_empty() {
        return Some((0, PredictKind::Exact, 0));
    }
    if word_folded_nfc == prefix_folded_nfc {
        return Some((0, PredictKind::Exact, 0));
    }
    if word_folded_nfc.starts_with(prefix_folded_nfc) {
        return Some((0, PredictKind::Prefix, 0));
    }

    let p_nfd: String = prefix_folded_nfc.nfd().collect();
    let w_nfd: String = word_folded_nfc.nfd().collect();
    let p = candidates::units(&p_nfd);
    let w = candidates::units(&w_nfd);
    if w.len() + 1 < p.len() {
        return None;
    }

    // Re-check exact/prefix over NFD grapheme units in case NFC boundaries hid a match.
    let mut lcp = 0;
    while lcp < p.len() && lcp < w.len() && p[lcp] == w[lcp] {
        lcp += 1;
    }
    if lcp == p.len() {
        let kind = if w.len() == p.len() {
            PredictKind::Exact
        } else {
            PredictKind::Prefix
        };
        return Some((0, kind, 0));
    }

    let mut best_cost: Option<u64> = None;
    let mut record = |cost: u64| {
        best_cost = Some(best_cost.map_or(cost, |prev| prev.min(cost)));
    };

    // Only edits at or before `lcp` can repair the mismatch at `lcp`.
    for i in 0..=lcp {
        if i == p.len() {
            break;
        }
        // Delete p[i] (extra grapheme typed in prefix).
        if w.len() >= i && w[i..].starts_with(&p[i + 1..]) {
            record(op_cost_units(EditOp::Delete { unit: p[i] }, cost_table));
        }
        if i < w.len() {
            // Substitute p[i] (typed) -> w[i] (intended).
            if p[i] != w[i] && w[i + 1..].starts_with(&p[i + 1..]) {
                record(op_cost_units(
                    EditOp::Substitute {
                        from: p[i],
                        to: w[i],
                    },
                    cost_table,
                ));
            }
            // Insert w[i] (missing grapheme in prefix).
            if w[i + 1..].starts_with(&p[i..]) {
                record(op_cost_units(EditOp::Insert { unit: w[i] }, cost_table));
            }
            // Transpose p[i], p[i+1] (typed swapped) vs w[i], w[i+1] (intended).
            if i + 1 < p.len()
                && i + 1 < w.len()
                && p[i] != p[i + 1]
                && p[i] == w[i + 1]
                && p[i + 1] == w[i]
                && w[i + 2..].starts_with(&p[i + 2..])
            {
                record(op_cost_units(
                    EditOp::Transpose {
                        first: p[i],
                        second: p[i + 1],
                    },
                    cost_table,
                ));
            }
        }
    }

    best_cost.map(|cost| (1, PredictKind::Edit, cost))
}

/// Extracts lowercased NFD grapheme spellings for each `Segment` node of `residual_nfd` in `stratum`.
pub fn segment_spellings_nfd(
    grammar: &Grammar,
    stratum: StratumId,
    residual_nfd: &str,
    turkish: bool,
) -> Vec<String> {
    let table = &grammar.char_tables[grammar.strata[stratum.0 as usize].table.0 as usize];
    let folded: String = fold_nfc(residual_nfd, turkish).nfd().collect();
    let Ok(shape) = segment_with_features(grammar, table, &folded) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for cd in shape_segment_char_defs(&shape) {
        let s = match cd {
            None => String::new(),
            Some(id) => table
                .get(CharDefId(id))
                .representations_nfd()
                .first()
                .map(|r| fold_nfc(r, turkish).nfd().collect())
                .unwrap_or_default(),
        };
        out.push(s);
    }
    out
}

/// Weighted edit cost (in `UNIT`s) for a trie-walk `TrieEdit`, prioritizing lower-cost edit-1 stems under `maxStems`.
pub fn trie_edit_cost_units(
    grammar: &Grammar,
    stratum: StratumId,
    query_segs: &[String],
    edit: TrieEdit,
    turkish: bool,
    cost_table: Option<&CostTable>,
) -> u64 {
    let Some(table) = cost_table else {
        return match edit {
            TrieEdit::None => 0,
            _ => UNIT,
        };
    };
    let chardef_table = &grammar.char_tables[grammar.strata[stratum.0 as usize].table.0 as usize];
    let edge_str = |cd: u32| -> Option<String> {
        if cd == NO_EDGE_CHAR_DEF {
            return None;
        }
        chardef_table
            .get(CharDefId(cd))
            .representations_nfd()
            .first()
            .map(|r| fold_nfc(r, turkish).nfd().collect())
    };
    match edit {
        TrieEdit::None => 0,
        TrieEdit::Delete { query_idx } => {
            let unit = query_segs.get(query_idx).map(String::as_str).unwrap_or("");
            table.cost(EditOp::Delete { unit })
        }
        TrieEdit::Substitute { query_idx, edge_cd } => {
            let from = query_segs.get(query_idx).map(String::as_str).unwrap_or("");
            let to = edge_str(edge_cd).unwrap_or_default();
            table.cost(EditOp::Substitute { from, to: &to })
        }
        TrieEdit::Insert { edge_cd, .. } => {
            let unit = edge_str(edge_cd).unwrap_or_default();
            table.cost(EditOp::Insert { unit: &unit })
        }
        TrieEdit::Transpose { query_idx } => {
            let first = query_segs.get(query_idx).map(String::as_str).unwrap_or("");
            let second = query_segs
                .get(query_idx + 1)
                .map(String::as_str)
                .unwrap_or("");
            table.cost(EditOp::Transpose { first, second })
        }
    }
}
