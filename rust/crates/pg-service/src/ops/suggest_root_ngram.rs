//! Grammar-native root n-gram fallback for `suggest` when screening caps exhaustive edit-2.

use std::cmp::Reverse;
use std::collections::{BTreeSet, HashMap, HashSet};

use pg_grammar::chardef::{CharDefId, CharDefKind, CharDefTable};
use pg_grammar::model::{
    AffixAllomorphDef, Grammar, MorphRuleDef, OutputAction, PartRef, SegmentedText, TableId,
};
use unicode_normalization::char::is_combining_mark;
use unicode_normalization::UnicodeNormalization;

use super::super::suggest_dictionary::classify;
use super::{Costing, Search, Suggestion, SuggestionKind};
use crate::candidates::{self, Candidate, EditOp, Kind};
use crate::cost_table::{self, CostTable};
use crate::session::Session;

/// Sentinel marking the start of a padded root or query n-gram.
const PAD_START: char = '\u{1}';
/// Sentinel marking the end of a padded root or query n-gram.
const PAD_END: char = '\u{2}';
/// Most top-ranked root allomorphs pulled from the n-gram index per query.
const MAX_TOP_ROOTS: usize = 64;
/// Most unique fallback candidates verified through HermitCrab per query.
const MAX_FALLBACK_CANDIDATES: usize = 256;
/// Most posting entries visited for a single 2-gram so common pairs stay bounded.
const MAX_BIGRAM_POSTINGS: usize = 4_096;
/// Most posting entries visited for a single 3-gram.
const MAX_TRIGRAM_POSTINGS: usize = 16_384;
/// Most deduplicated finite prefix or suffix shapes retained for affix-margin re-attachment.
const MAX_AFFIX_MARGINS: usize = 512;
/// Most Pass C affix-margin candidates generated from a single root match.
const PER_ROOT_PASS_C_CAP: usize = 32;
/// Fixed-point numerator used for deterministic integer IDF weighting.
const IDF_NUMERATOR: u32 = 1 << 16;

/// Packed character 2-gram or 3-gram key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Gram {
    Bi(char, char),
    Tri(char, char, char),
}

/// One normalized finite root or affix shape extracted from the grammar.
#[derive(Debug, Clone)]
struct ShapeEntry {
    nfd: String,
    base: Vec<char>,
}

/// Immutable per-grammar character n-gram index over finite root/stem allomorphs.
#[derive(Debug, Default)]
pub(crate) struct RootNgramIndex {
    roots: Vec<ShapeEntry>,
    postings: HashMap<Gram, Vec<u32>>,
    prefixes: Vec<ShapeEntry>,
    suffixes: Vec<ShapeEntry>,
}

impl RootNgramIndex {
    /// Builds the index strictly from the grammar's own finite root/stem allomorphs and affix shapes.
    pub(crate) fn build(grammar: &Grammar) -> Self {
        let mut entry_table: Vec<Option<TableId>> = vec![None; grammar.entries.len()];
        for stratum in &grammar.strata {
            for &entry_id in &stratum.entries {
                if let Some(slot) = entry_table.get_mut(entry_id.0 as usize) {
                    slot.get_or_insert(stratum.table);
                }
            }
        }
        let fallback_table = grammar.char_tables.first();

        let mut root_set: BTreeSet<String> = BTreeSet::new();
        for (idx, entry) in grammar.entries.iter().enumerate() {
            if !entry.is_root_morph() {
                continue;
            }
            let table = entry_table
                .get(idx)
                .copied()
                .flatten()
                .and_then(|id| grammar.char_tables.get(id.0 as usize))
                .or(fallback_table);
            for allo in &entry.allomorphs {
                if allo.is_pattern {
                    continue;
                }
                if let Some(raw) = literal_shape_text(&allo.shape, table) {
                    let norm = candidates::lower_nfd(&raw, None);
                    if !norm.is_empty() && !has_sentinel(&norm) {
                        root_set.insert(norm);
                    }
                }
            }
        }

        let mut roots = Vec::with_capacity(root_set.len());
        let mut postings: HashMap<Gram, Vec<u32>> = HashMap::new();
        for nfd in root_set {
            let base = base_letters(&nfd);
            if base.is_empty() {
                continue;
            }
            let Ok(root_id) = u32::try_from(roots.len()) else {
                break;
            };
            let mut grams = HashSet::new();
            collect_grams(&base, &mut grams);
            for gram in grams {
                postings.entry(gram).or_default().push(root_id);
            }
            roots.push(ShapeEntry { nfd, base });
        }
        for list in postings.values_mut() {
            list.shrink_to_fit();
        }
        postings.shrink_to_fit();

        let (prefixes, suffixes) = collect_affix_margins(grammar);
        Self {
            roots,
            postings,
            prefixes,
            suffixes,
        }
    }

    #[cfg(test)]
    pub(crate) fn root_count(&self) -> usize {
        self.roots.len()
    }

    #[cfg(test)]
    pub(crate) fn contains_root(&self, nfd: &str) -> bool {
        self.roots.iter().any(|r| r.nfd == nfd)
    }

    /// Returns the deterministic top-K root indices ranked by IDF-weighted 3-gram/2-gram overlap.
    fn top_roots(&self, q_base: &[char], max_edits: usize, limit: usize) -> Vec<usize> {
        if self.roots.is_empty() || q_base.is_empty() || limit == 0 {
            return Vec::new();
        }
        let max_root_len = q_base.len().saturating_add(max_edits);
        let mut q_grams = HashSet::new();
        collect_grams(q_base, &mut q_grams);

        let mut scores: HashMap<u32, u32> = HashMap::new();
        for gram in q_grams {
            let Some(list) = self.postings.get(&gram) else {
                continue;
            };
            let (cap, mult) = match gram {
                Gram::Tri(_, _, _) => (MAX_TRIGRAM_POSTINGS, 3u32),
                Gram::Bi(_, _) => (MAX_BIGRAM_POSTINGS, 1u32),
            };
            if list.len() > cap {
                continue;
            }
            let df = list.len() as u32;
            let weight = (IDF_NUMERATOR / (df + 1)).max(1).saturating_mul(mult);
            for &root_id in list {
                let root_len = self.roots[root_id as usize].base.len();
                if root_len > max_root_len {
                    continue;
                }
                *scores.entry(root_id).or_insert(0) += weight;
            }
        }

        let mut ranked: Vec<(u32, usize)> = scores
            .into_iter()
            .map(|(id, score)| (score, id as usize))
            .collect();
        ranked.sort_by_key(|&(score, id)| {
            (
                Reverse(score),
                self.roots[id].base.len().abs_diff(q_base.len()),
                id,
            )
        });
        ranked.truncate(limit);

        let mut out: Vec<usize> = ranked.into_iter().map(|(_, id)| id).collect();
        // For tiny grammars, include remaining eligible roots so short d=2 typos with zero shared grams still recover.
        if self.roots.len() <= limit && out.len() < self.roots.len() {
            let mut present = vec![false; self.roots.len()];
            for &id in &out {
                present[id] = true;
            }
            for (id, root) in self.roots.iter().enumerate() {
                if !present[id] && root.base.len() <= max_root_len {
                    out.push(id);
                }
            }
        }
        out
    }

    /// Generates bounded, deduplicated candidate spellings for `typed_nfd` within `max_edits`.
    fn generate_candidates(
        &self,
        typed_nfd: &str,
        locale: Option<&str>,
        max_edits: usize,
        seen: &HashSet<String>,
        max_candidates: usize,
    ) -> Vec<(String, SuggestionKind, u8)> {
        if self.roots.is_empty() || max_edits == 0 || max_candidates == 0 {
            return Vec::new();
        }
        let word_lower = candidates::lower_nfd(typed_nfd, locale);
        let (q_base, q_spans) = base_and_spans(&word_lower);
        if q_base.is_empty() {
            return Vec::new();
        }
        let top = self.top_roots(&q_base, max_edits, MAX_TOP_ROOTS);
        if top.is_empty() {
            return Vec::new();
        }

        // Priority key: (distance, tier, root_rank, start_offset).
        let mut best: HashMap<String, (u8, u8, usize, usize)> = HashMap::new();
        let mut consider = |cand: String, key: (u8, u8, usize, usize)| {
            if cand.is_empty() || cand == word_lower || seen.contains(&cand) {
                return false;
            }
            if let Some(prev) = best.get_mut(&cand) {
                if key < *prev {
                    *prev = key;
                }
                return true;
            }
            // Keep generation bounded without letting wide-affix Pass C starve Pass A or Pass B.
            let cap = if key.1 >= 2 {
                max_candidates.saturating_mul(4)
            } else {
                max_candidates.saturating_mul(16)
            };
            if best.len() < cap {
                best.insert(cand, key);
                return true;
            }
            false
        };

        let mut rows: [Vec<usize>; 3] = [Vec::new(), Vec::new(), Vec::new()];
        let q_len = q_base.len();

        // Pass A: bare root matches across all top roots first.
        for (root_rank, &root_id) in top.iter().enumerate() {
            let root = &self.roots[root_id];
            if root.base.len() > q_len.saturating_add(max_edits) {
                continue;
            }
            if let Some(d) = osa_distance_le(&q_base, &root.base, max_edits, &mut rows) {
                consider(root.nfd.clone(), (d as u8, 0, root_rank, 0));
            }
        }

        // Pass B: surface prefix/suffix splices across all top roots before Pass C runs.
        let mut pass_c_spans: Vec<(usize, usize, usize, usize, usize)> = Vec::new();
        for (root_rank, &root_id) in top.iter().enumerate() {
            let root = &self.roots[root_id];
            let r_len = root.base.len();
            if r_len > q_len.saturating_add(max_edits) {
                continue;
            }
            let min_span = r_len.saturating_sub(max_edits).max(1);
            let max_span = r_len.saturating_add(max_edits).min(q_len);
            if min_span > max_span {
                continue;
            }
            for span_len in min_span..=max_span {
                for s in 0..=q_len.saturating_sub(span_len) {
                    let e = s + span_len;
                    if s == 0 && e == q_len {
                        continue;
                    }
                    let Some(d_root) =
                        osa_distance_le(&q_base[s..e], &root.base, max_edits, &mut rows)
                    else {
                        continue;
                    };
                    let pre_end = q_spans[s].0;
                    let suf_start = q_spans[e - 1].1;
                    let prefix = &word_lower[..pre_end];
                    let suffix = &word_lower[suf_start..];
                    let mut cand =
                        String::with_capacity(prefix.len() + root.nfd.len() + suffix.len());
                    cand.push_str(prefix);
                    cand.push_str(&root.nfd);
                    cand.push_str(suffix);
                    consider(cand, (d_root as u8, 1, root_rank, s));
                    if d_root < max_edits {
                        pass_c_spans.push((d_root, root_rank, root_id, s, e));
                    }
                }
            }
        }

        // Pass C: affix-margin stripping and re-attachment, lower root distance first and capped per root.
        pass_c_spans.sort_unstable();
        let mut per_root_c: HashMap<usize, usize> = HashMap::new();
        for (d_root, root_rank, root_id, s, e) in pass_c_spans {
            let count = per_root_c.entry(root_id).or_insert(0);
            if *count >= PER_ROOT_PASS_C_CAP {
                continue;
            }
            let root = &self.roots[root_id];
            let rem = max_edits - d_root;
            let pre_end = q_spans[s].0;
            let suf_start = q_spans[e - 1].1;
            let prefix = &word_lower[..pre_end];
            let suffix = &word_lower[suf_start..];
            let pre_len = s;
            let suf_len = q_len - e;
            if pre_len > 0 && pre_len <= rem {
                let mut stripped = String::with_capacity(root.nfd.len() + suffix.len());
                stripped.push_str(&root.nfd);
                stripped.push_str(suffix);
                if consider(stripped, ((d_root + pre_len) as u8, 2, root_rank, s)) {
                    *count += 1;
                }
            }
            if *count >= PER_ROOT_PASS_C_CAP {
                continue;
            }
            if suf_len > 0 && suf_len <= rem {
                let mut stripped = String::with_capacity(prefix.len() + root.nfd.len());
                stripped.push_str(prefix);
                stripped.push_str(&root.nfd);
                if consider(stripped, ((d_root + suf_len) as u8, 2, root_rank, s)) {
                    *count += 1;
                }
            }
            if pre_len > 0 && *count < PER_ROOT_PASS_C_CAP {
                for p in &self.prefixes {
                    if *count >= PER_ROOT_PASS_C_CAP {
                        break;
                    }
                    if let Some(d_pre) = osa_distance_le(&q_base[..s], &p.base, rem, &mut rows) {
                        if d_pre == 0 {
                            continue;
                        }
                        let mut reattached =
                            String::with_capacity(p.nfd.len() + root.nfd.len() + suffix.len());
                        reattached.push_str(&p.nfd);
                        reattached.push_str(&root.nfd);
                        reattached.push_str(suffix);
                        if consider(reattached, ((d_root + d_pre) as u8, 2, root_rank, s)) {
                            *count += 1;
                        }
                    }
                }
            }
            if suf_len > 0 && *count < PER_ROOT_PASS_C_CAP {
                for sf in &self.suffixes {
                    if *count >= PER_ROOT_PASS_C_CAP {
                        break;
                    }
                    if let Some(d_suf) = osa_distance_le(&q_base[e..], &sf.base, rem, &mut rows) {
                        if d_suf == 0 {
                            continue;
                        }
                        let mut reattached =
                            String::with_capacity(prefix.len() + root.nfd.len() + sf.nfd.len());
                        reattached.push_str(prefix);
                        reattached.push_str(&root.nfd);
                        reattached.push_str(&sf.nfd);
                        if consider(reattached, ((d_root + d_suf) as u8, 2, root_rank, s)) {
                            *count += 1;
                        }
                    }
                }
            }
        }

        let mut scored: Vec<(u8, u8, usize, usize, String, SuggestionKind)> = best
            .into_iter()
            .filter_map(|(cand, (_, tier, root_rank, start))| {
                let (kind, exact_edits) = classify(typed_nfd, &cand, locale);
                if exact_edits > max_edits {
                    return None;
                }
                Some((exact_edits as u8, tier, root_rank, start, cand, kind))
            })
            .collect();
        scored.sort_by(|a, b| (a.0, a.1, a.2, a.3, &a.4).cmp(&(b.0, b.1, b.2, b.3, &b.4)));
        scored.truncate(max_candidates);
        scored
            .into_iter()
            .map(|(edits, _, _, _, cand, kind)| (cand, kind, edits))
            .collect()
    }
}

/// Returns the cached immutable root n-gram index for `slot_idx`, building it on first use.
pub(crate) fn index_of(session: &Session, slot_idx: usize) -> &RootNgramIndex {
    let slot = &session.grammars[slot_idx];
    slot.root_ngrams
        .get_or_init(|| RootNgramIndex::build(&slot.grammar))
}

impl Search<'_> {
    /// Runs the bounded root n-gram fallback when screening capped exhaustive edit-2 with no hits.
    pub(super) fn maybe_run_root_ngram(
        &mut self,
        (word, locale, seen): (&str, Option<&str>, &HashSet<String>),
        requested_max_edits: u64,
        costing: Option<&Costing>,
    ) {
        if requested_max_edits < 2 || !self.found.is_empty() || self.stop_now() {
            return;
        }
        // Preserve strict `maxCost` soundness when a cost table sets a hard ceiling.
        if costing.is_some_and(|c| c.max_cost.is_some()) {
            return;
        }
        let max_edits = usize::try_from(requested_max_edits).unwrap_or(2);
        let index = index_of(self.session, self.slot_idx);
        let candidates =
            index.generate_candidates(word, locale, max_edits, seen, MAX_FALLBACK_CANDIDATES);
        if candidates.is_empty() {
            return;
        }

        let mut held_nfc: HashSet<String> = self.found.iter().map(|s| s.word.clone()).collect();
        let prev_stage = self.stage_now;
        self.stage_now = 2;
        for (idx, (cand_word, kind, edits)) in candidates.iter().enumerate() {
            if self.stop_now() {
                break;
            }
            let cand_nfc: String = cand_word.nfc().collect();
            if held_nfc.contains(&cand_nfc) {
                continue;
            }
            let edit_cost = match kind {
                SuggestionKind::Edit | SuggestionKind::Script => costing.map_or_else(
                    || u64::from(*edits) * cost_table::UNIT,
                    |c| weighted_edit_cost(word, cand_word, locale, &c.table),
                ),
                SuggestionKind::Case | SuggestionKind::Diacritic => 0,
            };
            let cand = Candidate {
                word: cand_word.clone(),
                kind: match kind {
                    SuggestionKind::Case => Kind::Case,
                    SuggestionKind::Diacritic => Kind::Diacritic,
                    SuggestionKind::Script | SuggestionKind::Edit => Kind::Edit,
                },
                edits: *edits,
                cost: edit_cost,
            };
            let Some(accepted) = self.verify(&cand, *kind, cand.cost) else {
                break;
            };
            self.tried += 1;
            let Some((word_nfc, score)) = accepted else {
                continue;
            };
            if !held_nfc.insert(word_nfc.clone()) {
                continue;
            }
            self.found.push(Suggestion {
                word: word_nfc,
                kind: *kind,
                edits: *edits,
                changes: self.swaps.clone(),
                source: None,
                cost_units: score.cost_units,
                base_cost_units: score.base_cost_units,
                penalty_units: score.penalty_units,
                search_index: 0,
                from_grammar: true,
            });
            if *edits >= 2 {
                self.stage2_accepted += 1;
            }
            self.publish();
            if self.may_stop(self.stage_now) {
                if idx + 1 < candidates.len() {
                    self.more_after_full = true;
                }
                break;
            }
        }
        self.stage_now = prev_stage;
    }
}

fn has_sentinel(s: &str) -> bool {
    s.chars().any(|c| c == PAD_START || c == PAD_END)
}

fn literal_shape_text(segmented: &SegmentedText, table: Option<&CharDefTable>) -> Option<String> {
    let Some(table) = table else {
        return Some(segmented.text.clone());
    };
    let mut has_boundary = false;
    for (_, _, id, _) in segmented.shape.interior() {
        let idx = id as usize;
        if idx >= table.len() {
            return None;
        }
        if table.get(CharDefId(id)).kind() == CharDefKind::Boundary {
            has_boundary = true;
        }
    }
    if !has_boundary {
        return Some(segmented.text.clone());
    }
    let mut out = String::new();
    for (_, _, id, _) in segmented.shape.interior() {
        let def = table.get(CharDefId(id));
        if def.kind() != CharDefKind::Segment {
            continue;
        }
        let rep = def.representations_nfd().first()?;
        out.push_str(rep);
    }
    Some(out)
}

fn collect_affix_margins(grammar: &Grammar) -> (Vec<ShapeEntry>, Vec<ShapeEntry>) {
    let mut prefix_set: BTreeSet<String> = BTreeSet::new();
    let mut suffix_set: BTreeSet<String> = BTreeSet::new();
    let mut collect_allomorphs = |allomorphs: &[AffixAllomorphDef]| {
        for sub in allomorphs {
            let Some(first_copy) = sub
                .rhs
                .iter()
                .position(|a| matches!(a, OutputAction::Copy(PartRef::Input(_))))
            else {
                continue;
            };
            let Some(last_copy) = sub
                .rhs
                .iter()
                .rposition(|a| matches!(a, OutputAction::Copy(PartRef::Input(_))))
            else {
                continue;
            };
            for (pos, action) in sub.rhs.iter().enumerate() {
                let OutputAction::InsertSegments { table, shape } = action else {
                    continue;
                };
                let char_table = grammar.char_tables.get(table.0 as usize);
                let Some(raw) = literal_shape_text(shape, char_table) else {
                    continue;
                };
                let norm = candidates::lower_nfd(&raw, None);
                if norm.is_empty() || has_sentinel(&norm) {
                    continue;
                }
                if pos < first_copy && prefix_set.len() < MAX_AFFIX_MARGINS {
                    prefix_set.insert(norm);
                } else if pos > last_copy && suffix_set.len() < MAX_AFFIX_MARGINS {
                    suffix_set.insert(norm);
                }
            }
        }
    };
    for rule in &grammar.mrules {
        match rule {
            MorphRuleDef::AffixProcess(affix) => collect_allomorphs(&affix.allomorphs),
            MorphRuleDef::Realizational(real) => collect_allomorphs(&real.allomorphs),
            MorphRuleDef::Compounding(_) => {}
        }
    }
    let to_entries = |set: BTreeSet<String>| {
        set.into_iter()
            .filter_map(|nfd| {
                let base = base_letters(&nfd);
                (!base.is_empty()).then_some(ShapeEntry { nfd, base })
            })
            .collect()
    };
    (to_entries(prefix_set), to_entries(suffix_set))
}

fn base_letters(lower_nfd: &str) -> Vec<char> {
    lower_nfd
        .chars()
        .filter(|c| !is_combining_mark(*c) || crate::script::is_indic_mark(*c))
        .collect()
}

fn base_and_spans(lower_nfd: &str) -> (Vec<char>, Vec<(usize, usize)>) {
    let mut base = Vec::new();
    let mut spans: Vec<(usize, usize)> = Vec::new();
    for (idx, ch) in lower_nfd.char_indices() {
        let end = idx + ch.len_utf8();
        if is_combining_mark(ch) && !crate::script::is_indic_mark(ch) {
            if let Some(last) = spans.last_mut() {
                last.1 = end;
            }
            continue;
        }
        base.push(ch);
        spans.push((idx, end));
    }
    (base, spans)
}

fn collect_grams(base: &[char], out: &mut HashSet<Gram>) {
    let len = base.len();
    if len == 0 {
        return;
    }
    // Padded boundary 2-grams capture single edge letters on short roots.
    out.insert(Gram::Bi(PAD_START, base[0]));
    out.insert(Gram::Bi(base[len - 1], PAD_END));
    for w in base.windows(2) {
        out.insert(Gram::Bi(w[0], w[1]));
    }
    if len >= 2 {
        out.insert(Gram::Tri(PAD_START, base[0], base[1]));
        out.insert(Gram::Tri(base[len - 2], base[len - 1], PAD_END));
    } else {
        out.insert(Gram::Tri(PAD_START, base[0], PAD_END));
    }
    for w in base.windows(3) {
        out.insert(Gram::Tri(w[0], w[1], w[2]));
    }
}

/// Optimal-string-alignment distance bounded by `cap`, returning `None` if it exceeds `cap`.
fn osa_distance_le(
    a: &[char],
    b: &[char],
    cap: usize,
    rows: &mut [Vec<usize>; 3],
) -> Option<usize> {
    if a.len().abs_diff(b.len()) > cap {
        return None;
    }
    let [prev2, prev, cur] = rows;
    prev.clear();
    prev.extend(0..=b.len());
    prev2.clear();
    for i in 1..=a.len() {
        cur.clear();
        cur.push(i);
        let mut row_min = i;
        for j in 1..=b.len() {
            let same = usize::from(a[i - 1] != b[j - 1]);
            let mut best = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + same);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                best = best.min(prev2[j - 2] + 1);
            }
            if best < row_min {
                row_min = best;
            }
            cur.push(best);
        }
        if row_min > cap {
            return None;
        }
        std::mem::swap(prev2, prev);
        std::mem::swap(prev, cur);
    }
    let d = prev[b.len()];
    (d <= cap).then_some(d)
}

/// Minimum weighted OSA edit cost in cost-table units from `typed` to `cand`.
fn weighted_edit_cost(typed: &str, cand: &str, locale: Option<&str>, table: &CostTable) -> u64 {
    let cand_lower = candidates::lower_nfd(cand, locale);
    let to = candidates::units(&cand_lower);
    let mut best = u64::MAX;
    for reading in candidates::readings(typed, locale) {
        let from = candidates::units(&reading);
        let cost = weighted_osa_units(&from, &to, table);
        if cost < best {
            best = cost;
        }
    }
    best
}

fn weighted_osa_units(from: &[&str], to: &[&str], table: &CostTable) -> u64 {
    let m = from.len();
    let n = to.len();
    let mut prev2 = vec![0u64; n + 1];
    let mut prev = vec![0u64; n + 1];
    let mut cur = vec![0u64; n + 1];
    for j in 1..=n {
        prev[j] = prev[j - 1].saturating_add(table.cost(EditOp::Insert { unit: to[j - 1] }));
    }
    for i in 1..=m {
        cur[0] = prev[0].saturating_add(table.cost(EditOp::Delete { unit: from[i - 1] }));
        for j in 1..=n {
            let del = prev[j].saturating_add(table.cost(EditOp::Delete { unit: from[i - 1] }));
            let ins = cur[j - 1].saturating_add(table.cost(EditOp::Insert { unit: to[j - 1] }));
            let sub = if from[i - 1] == to[j - 1] {
                prev[j - 1]
            } else {
                prev[j - 1].saturating_add(table.cost(EditOp::Substitute {
                    from: from[i - 1],
                    to: to[j - 1],
                }))
            };
            let mut cell = del.min(ins).min(sub);
            if i > 1 && j > 1 && from[i - 1] == to[j - 2] && from[i - 2] == to[j - 1] {
                let trans = prev2[j - 2].saturating_add(table.cost(EditOp::Transpose {
                    first: from[i - 2],
                    second: from[i - 1],
                }));
                cell = cell.min(trans);
            }
            cur[j] = cell;
        }
        std::mem::swap(&mut prev2, &mut prev);
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[n]
}

#[cfg(test)]
#[path = "suggest_root_ngram_tests.rs"]
mod tests;
