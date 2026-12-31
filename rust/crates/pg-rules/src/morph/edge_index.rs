//! A conservative index of mandatory inserted allomorph edges for analysis rule dispatch.
//!
//! A rule is excluded only when every allomorph fails the existing edge prefilter on the same
//! concrete identity and its authored feature lanes. A row is used only when the real edge's
//! features are equal or narrower, so no excluded allomorph could match. Other feature edits,
//! unknown, optional, or non-concrete edges remain candidates; surviving rules still run the
//! original matcher and confirmation. Every intermediate shape is checked before using a row.
//! Featureless grammars retain identity-only rows with unconstrained feature lanes.

use pg_fst::Segment;
use pg_grammar_model::chardef::CharDefId;
use pg_grammar_model::model::{Grammar, MRuleId, MorphRuleDef, OutputAction, TableId};
use pg_shape::{NodeKind, Shape, NO_CHAR_DEF};

use crate::bridge::{id_lane_width, push_id_lane, StrRepMatcher};
use crate::cache::{owning_table_for_morpheme, RuleCache};

/// Maximum retained index size; oversized grammars use the original unindexed path.
const MAX_BYTES: usize = 1024 * 1024;
/// A rule whose edge cannot be excluded by this index.
const FALLBACK: u32 = u32::MAX;

#[derive(Default)]
/// Character-table edge rows containing packed candidate-rule bits.
pub(crate) struct EdgeIndex {
    offsets: Box<[u32]>,
    tables: Box<[u32]>,
    candidates: Box<[u64]>,
    row_words: usize,
}

impl EdgeIndex {
    pub(crate) fn build(g: &Grammar, cache: &RuleCache) -> Self {
        let row_words = g.mrules.len().div_ceil(64);
        if row_words == 0 {
            return Self::default();
        }
        let mut offsets = Vec::with_capacity(g.char_tables.len() + 1);
        let mut rows = 0usize;
        for table in &g.char_tables {
            let Ok(offset) = u32::try_from(rows) else {
                return Self::default();
            };
            offsets.push(offset);
            let Some(next) = table.len().checked_mul(2).and_then(|n| rows.checked_add(n)) else {
                return Self::default();
            };
            rows = next;
        }
        let Ok(end) = u32::try_from(rows) else {
            return Self::default();
        };
        offsets.push(end);
        let Some(words) = rows.checked_mul(row_words) else {
            return Self::default();
        };
        let Some(bytes) = words.checked_mul(8).and_then(|n| {
            n.checked_add(
                offsets
                    .len()
                    .saturating_add(g.mrules.len())
                    .checked_mul(4)?,
            )
        }) else {
            return Self::default();
        };
        if bytes > MAX_BYTES.saturating_sub(std::mem::size_of::<Self>()) {
            return Self::default();
        }
        let mut tables = vec![FALLBACK; g.mrules.len()];
        let mut candidates = vec![u64::MAX; words];
        for (rule_index, rule) in g.mrules.iter().enumerate() {
            let MorphRuleDef::AffixProcess(rule) = rule else {
                continue;
            };
            if rule.allomorphs.is_empty() {
                continue;
            }
            let table = owning_table_for_morpheme(g, rule.morpheme).unwrap_or(TableId(0));
            let Some(defs) = g.char_tables.get(table.0 as usize) else {
                continue;
            };
            let allos: Option<Vec<_>> = rule
                .allomorphs
                .iter()
                .map(|a| {
                    cache
                        .allomorph(a.id)
                        .ana_lhs
                        .as_deref()
                        .map(|(_, lhs)| (a, lhs))
                })
                .collect();
            let Some(allos) = allos else { continue };
            let mut useful = false;
            for cd in 0..defs.len() {
                let width = pg_grammar_model::membership::width(&g.phon_features);
                let mut lanes = if g.phon_features.is_empty() {
                    Vec::new()
                } else {
                    defs.get(CharDefId(cd as u32)).feature_lanes().to_vec()
                };
                lanes.resize(width, u64::MAX);
                if let Some(w) = id_lane_width(g, table) {
                    push_id_lane(&mut lanes, w, 1u64 << cd);
                } else {
                    StrRepMatcher::identity(g, defs).input(
                        &mut lanes,
                        cd as u32,
                        &pg_shape::CdSet::Unrestricted,
                    );
                }
                let segment = Segment::new(lanes);
                for first in [true, false] {
                    if allos.iter().all(|(allo, lhs)| {
                        let action = if first { allo.rhs.first() } else { allo.rhs.last() };
                        matches!(action, Some(OutputAction::InsertSegments { shape, .. })
                            if shape.shape.interior().any(|(_, kind, _, _)| kind == NodeKind::Segment))
                            && lhs.inserted_edge_rejects_at(&segment, first)
                    })
                    {
                        let row = offsets[table.0 as usize] as usize + cd * 2 + usize::from(!first);
                        candidates[row * row_words + rule_index / 64] &= !(1 << (rule_index % 64));
                        useful = true;
                    }
                }
            }
            if useful {
                tables[rule_index] = u32::from(table.0);
            }
        }
        if tables.iter().all(|table| *table == FALLBACK) {
            return Self::default();
        }
        Self {
            offsets: offsets.into_boxed_slice(),
            tables: tables.into_boxed_slice(),
            candidates: candidates.into_boxed_slice(),
            row_words,
        }
    }

    pub(crate) fn allocated_bytes(&self) -> usize {
        self.offsets.len() * 4 + self.tables.len() * 4 + self.candidates.len() * 8
    }

    pub(crate) fn candidates(
        &self,
        g: &Grammar,
        table: TableId,
        shape: &Shape,
    ) -> Option<EdgeCandidates<'_>> {
        let table = table.0 as usize;
        let start = *self.offsets.get(table)? as usize;
        let end = *self.offsets.get(table + 1)? as usize;
        let mut edges = (0..shape.len()).filter(|&i| shape.kind(i) == NodeKind::Segment);
        let first = edges.next()?;
        let last = edges.next_back().unwrap_or(first);
        let mut rows = [None, None];
        for (side, i) in [first, last].into_iter().enumerate() {
            let cd = shape.char_def(i);
            if shape.flags(i).is_optional() || cd == NO_CHAR_DEF {
                continue;
            }
            let row = start + cd as usize * 2 + side;
            if row >= end {
                continue;
            }
            // Identity can survive feature edits. A stale id must not select a more restrictive row than the actual edge.
            let authored = g.char_tables[table].get(CharDefId(cd)).feature_lanes();
            let actual = shape.node_lanes(i);
            if !g.phon_features.is_empty()
                && (actual.len() < authored.len()
                    || authored
                        .iter()
                        .zip(actual)
                        .any(|(&expected, &value)| value & !expected != 0))
            {
                continue;
            }
            let bits = &self.candidates[row * self.row_words..(row + 1) * self.row_words];
            if bits.iter().any(|&word| word != u64::MAX) {
                rows[side] = Some(bits);
            }
        }
        if rows.iter().all(Option::is_none) {
            return None;
        }
        Some(EdgeCandidates {
            tables: &self.tables,
            table: table as u32,
            rows,
        })
    }
}

/// Borrowed rows for one current shape.
pub(crate) struct EdgeCandidates<'a> {
    tables: &'a [u32],
    table: u32,
    rows: [Option<&'a [u64]>; 2],
}

impl EdgeCandidates<'_> {
    pub(crate) fn rejects(&self, rule: MRuleId) -> bool {
        let i = rule.0 as usize;
        if self.tables.get(i).copied() != Some(self.table) {
            return false;
        }
        self.rows
            .iter()
            .flatten()
            .any(|bits| bits[i / 64] & (1 << (i % 64)) == 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pg_grammar_model::model::{AffixProcessRuleDef, MorphemeId};

    #[test]
    fn oversized_grammar_falls_back_to_empty_index() {
        let mut g = crate::morph::recorded_skip_tests::load_alpha_grammar();
        // Enough rules that 2 * chars * row_words * 8 bytes exceeds MAX_BYTES (1 MiB).
        let rules_needed = (MAX_BYTES / (g.char_tables[0].len() * 2 * 8) + 2) * 64;
        g.mrules.reserve(rules_needed);
        for _ in 0..rules_needed {
            g.mrules
                .push(MorphRuleDef::AffixProcess(AffixProcessRuleDef {
                    morpheme: MorphemeId(0),
                    name: None,
                    blockable: false,
                    partial_reason: None,
                    max_apps: 1,
                    required_syn_fs: pg_featstruct::FsId(0),
                    out_syn_fs: pg_featstruct::FsId(0),
                    required_stem_name: None,
                    obligatory_features: Vec::new(),
                    allomorphs: Vec::new(),
                    is_template_rule: false,
                    is_clitic_rule: Some(false),
                }));
        }
        let cache = RuleCache::build(&g);
        let index = EdgeIndex::build(&g, &cache);
        assert!(index.candidates.is_empty());
        assert_eq!(index.tables.len(), 0);
    }
}
