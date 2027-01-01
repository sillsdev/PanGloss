//! Grammar-native root n-gram fallback for `suggest` when screening caps exhaustive edit-2.

use std::cmp::Reverse;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{Arc, OnceLock};

use pg_analyzer::rewrite::is_turkic_locale;
use pg_grammar::chardef::{CharDefId, CharDefKind, CharDefTable};
use pg_grammar::model::{
    AffixAllomorphDef, Grammar, LexEntryDef, MorphRuleDef, OutputAction, PartRef, SegmentedText,
    TableId,
};
use pg_parse::RootAuthority;
use unicode_normalization::UnicodeNormalization;

use super::super::suggest_dictionary::classify;
use super::{Costing, Search, Suggestion, SuggestionKind};
use crate::candidates::{self, Candidate, Kind};
use crate::cost_table::{self, CostTable};
use crate::edit_metric::{base_and_spans, base_letters, osa_distance_le, weighted_osa_units};
use crate::ops::suggest_budget::SuggestStage;
use crate::session::Session;
use crate::StopReason;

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
/// Most Pass C single-margin affix candidates generated per root per distance bucket (d=1, d=2).
const PER_ROOT_PASS_C_CAP: usize = 32;
/// Most Pass C dual-margin (prefix + suffix) candidates generated from a single root match.
const PER_ROOT_DUAL_MARGIN_CAP: usize = 32;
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

/// Identifies a root in either the immutable base index or the overlay delta.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum RootRef {
    Base(usize),
    Overlay(usize),
}

/// Result of bounded fallback candidate generation.
#[derive(Debug)]
struct GenerateResult {
    candidates: Vec<(String, SuggestionKind, u8)>,
    capped: bool,
    stopped: bool,
}

/// Casing-keyed immutable base root n-gram indices (`None` vs `"tr"`).
#[derive(Debug, Default)]
pub(crate) struct BaseRootNgrams {
    default: OnceLock<RootNgramIndex>,
    turkic: OnceLock<RootNgramIndex>,
}

impl BaseRootNgrams {
    /// Returns the cached immutable base index for `locale`'s casing rule, building it on first use.
    pub(crate) fn get_or_build(&self, grammar: &Grammar, locale: Option<&str>) -> &RootNgramIndex {
        if is_turkic_locale(locale) {
            self.turkic
                .get_or_init(|| RootNgramIndex::build(grammar, Some("tr")))
        } else {
            self.default
                .get_or_init(|| RootNgramIndex::build(grammar, None))
        }
    }
}

/// Revision-keyed delta of active supplied roots and fully suppressed base roots.
#[derive(Debug, Default)]
pub(crate) struct OverlayRootNgrams {
    roots: Vec<ShapeEntry>,
    postings: HashMap<Gram, Vec<u32>>,
    suppressed_base_ids: HashSet<usize>,
}

impl OverlayRootNgrams {
    /// Builds the overlay delta of supplied roots not in `base` and base roots wholly suppressed by overrides.
    pub(crate) fn build(
        grammar: &Grammar,
        base: &RootNgramIndex,
        snapshot: &pg_lexicon::LexiconSnapshot,
        locale: Option<&str>,
    ) -> Option<Self> {
        let overlay = snapshot.overlay();
        if overlay.is_empty() {
            return None;
        }
        let casing = is_turkic_locale(locale).then_some("tr");
        let mut supplied_set: BTreeSet<String> = BTreeSet::new();
        let mut has_overrides = false;
        for root in snapshot.active_roots().values() {
            if matches!(root.authority, RootAuthority::SuppliedOverride { .. }) {
                has_overrides = true;
            }
            let norm = candidates::lower_nfd(&root.lexical_spelling, casing);
            if !norm.is_empty() && !has_sentinel(&norm) {
                supplied_set.insert(norm);
            }
        }
        let mut suppressed_base_ids: HashSet<usize> = HashSet::new();
        if has_overrides {
            let mut maybe_suppressed: HashSet<String> = HashSet::new();
            let mut still_live: HashSet<String> = HashSet::new();
            for_each_root_nfd(grammar, casing, |entry, norm| {
                if overlay.suppresses(&entry.authored_id) {
                    maybe_suppressed.insert(norm);
                } else {
                    still_live.insert(norm);
                }
            });
            for norm in maybe_suppressed {
                if still_live.contains(&norm) || supplied_set.contains(&norm) {
                    continue;
                }
                if let Ok(base_id) = base
                    .roots
                    .binary_search_by(|r| r.nfd.as_str().cmp(norm.as_str()))
                {
                    suppressed_base_ids.insert(base_id);
                }
            }
        }
        let mut roots: Vec<ShapeEntry> = Vec::new();
        let mut postings: HashMap<Gram, Vec<u32>> = HashMap::new();
        for nfd in supplied_set {
            if base
                .roots
                .binary_search_by(|r| r.nfd.as_str().cmp(nfd.as_str()))
                .is_ok()
            {
                continue;
            }
            let base_chars = base_letters(&nfd);
            if base_chars.is_empty() {
                continue;
            }
            let Ok(local_id) = u32::try_from(roots.len()) else {
                break;
            };
            let mut grams = HashSet::new();
            collect_grams(&base_chars, &mut grams);
            for gram in grams {
                postings.entry(gram).or_default().push(local_id);
            }
            roots.push(ShapeEntry {
                nfd,
                base: base_chars,
            });
        }
        for list in postings.values_mut() {
            list.shrink_to_fit();
        }
        postings.shrink_to_fit();
        if roots.is_empty() && suppressed_base_ids.is_empty() {
            return None;
        }
        Some(Self {
            roots,
            postings,
            suppressed_base_ids,
        })
    }

    #[cfg(test)]
    pub(crate) fn is_base_suppressed(&self, base_id: usize) -> bool {
        self.suppressed_base_ids.contains(&base_id)
    }
}

/// Immutable per-grammar character n-gram index over finite root/stem allomorphs.
#[derive(Debug, Default)]
pub(crate) struct RootNgramIndex {
    roots: Vec<ShapeEntry>,
    postings: HashMap<Gram, Vec<u32>>,
    prefixes: Vec<ShapeEntry>,
    suffixes: Vec<ShapeEntry>,
    prefixes_capped: bool,
    suffixes_capped: bool,
}

impl RootNgramIndex {
    /// Builds the index strictly from the grammar's own finite root/stem allomorphs and affix shapes using `locale`'s casing rule.
    pub(crate) fn build(grammar: &Grammar, locale: Option<&str>) -> Self {
        let casing = is_turkic_locale(locale).then_some("tr");
        let mut root_set: BTreeSet<String> = BTreeSet::new();
        for_each_root_nfd(grammar, casing, |_, norm| {
            root_set.insert(norm);
        });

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

        let (prefixes, suffixes, prefixes_capped, suffixes_capped) =
            collect_affix_margins(grammar, casing);
        Self {
            roots,
            postings,
            prefixes,
            suffixes,
            prefixes_capped,
            suffixes_capped,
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

    fn root_entry<'a>(
        &'a self,
        overlay: Option<&'a OverlayRootNgrams>,
        root_ref: RootRef,
    ) -> &'a ShapeEntry {
        match root_ref {
            RootRef::Base(id) => &self.roots[id],
            RootRef::Overlay(id) => &overlay.expect("overlay root requires overlay").roots[id],
        }
    }

    fn active_root_count(&self, overlay: Option<&OverlayRootNgrams>) -> usize {
        let suppressed = overlay.map_or(0, |o| o.suppressed_base_ids.len());
        let added = overlay.map_or(0, |o| o.roots.len());
        self.roots
            .len()
            .saturating_sub(suppressed)
            .saturating_add(added)
    }

    /// Returns the deterministic top-K active root refs ranked by IDF-weighted 3-gram/2-gram overlap, and whether a cap dropped roots or postings.
    fn top_roots(
        &self,
        overlay: Option<&OverlayRootNgrams>,
        q_base: &[char],
        max_edits: usize,
        limit: usize,
    ) -> (Vec<RootRef>, bool) {
        let active_count = self.active_root_count(overlay);
        if active_count == 0 || q_base.is_empty() || limit == 0 {
            return (Vec::new(), false);
        }
        let max_root_len = q_base.len().saturating_add(max_edits);
        let mut q_grams = HashSet::new();
        collect_grams(q_base, &mut q_grams);

        let mut scores: HashMap<RootRef, u32> = HashMap::new();
        let mut capped = false;
        for gram in q_grams {
            let base_list = self.postings.get(&gram);
            let ov_list = overlay.and_then(|o| o.postings.get(&gram));
            let total_len = base_list.map_or(0, Vec::len) + ov_list.map_or(0, Vec::len);
            if total_len == 0 {
                continue;
            }
            let (cap, mult) = match gram {
                Gram::Tri(_, _, _) => (MAX_TRIGRAM_POSTINGS, 3u32),
                Gram::Bi(_, _) => (MAX_BIGRAM_POSTINGS, 1u32),
            };
            if total_len > cap {
                capped = true;
                continue;
            }
            let df = total_len as u32;
            let weight = (IDF_NUMERATOR / (df + 1)).max(1).saturating_mul(mult);
            for &root_id in base_list.into_iter().flatten() {
                let id = root_id as usize;
                if overlay.is_some_and(|o| o.suppressed_base_ids.contains(&id)) {
                    continue;
                }
                if self.roots[id].base.len() <= max_root_len {
                    *scores.entry(RootRef::Base(id)).or_insert(0) += weight;
                }
            }
            if let Some(ov) = overlay {
                for &ov_id in ov_list.into_iter().flatten() {
                    let id = ov_id as usize;
                    if ov.roots[id].base.len() <= max_root_len {
                        *scores.entry(RootRef::Overlay(id)).or_insert(0) += weight;
                    }
                }
            }
        }

        let mut ranked: Vec<(u32, RootRef)> = scores
            .into_iter()
            .map(|(root_ref, score)| (score, root_ref))
            .collect();
        ranked.sort_by(|&(score_a, ref_a), &(score_b, ref_b)| {
            let entry_a = self.root_entry(overlay, ref_a);
            let entry_b = self.root_entry(overlay, ref_b);
            (
                Reverse(score_a),
                entry_a.base.len().abs_diff(q_base.len()),
                entry_a.nfd.as_str(),
            )
                .cmp(&(
                    Reverse(score_b),
                    entry_b.base.len().abs_diff(q_base.len()),
                    entry_b.nfd.as_str(),
                ))
        });
        if ranked.len() > limit {
            capped = true;
            ranked.truncate(limit);
        }

        let mut out: Vec<RootRef> = ranked.into_iter().map(|(_, r)| r).collect();
        // For tiny grammars, include remaining eligible active roots so short d=2 typos with zero shared grams still recover.
        if active_count <= limit && out.len() < active_count {
            let mut present: HashSet<RootRef> = out.iter().copied().collect();
            for (id, root) in self.roots.iter().enumerate() {
                if overlay.is_some_and(|o| o.suppressed_base_ids.contains(&id)) {
                    continue;
                }
                let r = RootRef::Base(id);
                if !present.contains(&r) && root.base.len() <= max_root_len {
                    present.insert(r);
                    out.push(r);
                }
            }
            if let Some(ov) = overlay {
                for (id, root) in ov.roots.iter().enumerate() {
                    let r = RootRef::Overlay(id);
                    if !present.contains(&r) && root.base.len() <= max_root_len {
                        present.insert(r);
                        out.push(r);
                    }
                }
            }
        }
        (out, capped)
    }

    /// Generates bounded, deduplicated candidate spellings across all `candidates::readings` of `typed_nfd` within `max_edits`.
    #[allow(clippy::too_many_arguments)]
    fn generate_candidates(
        &self,
        overlay: Option<&OverlayRootNgrams>,
        typed_nfd: &str,
        locale: Option<&str>,
        max_edits: usize,
        seen: &HashSet<String>,
        max_candidates: usize,
        stop_now: &dyn Fn() -> bool,
    ) -> GenerateResult {
        if stop_now() {
            return GenerateResult {
                candidates: Vec::new(),
                capped: false,
                stopped: true,
            };
        }
        if self.active_root_count(overlay) == 0 || max_edits == 0 || max_candidates == 0 {
            return GenerateResult {
                candidates: Vec::new(),
                capped: false,
                stopped: false,
            };
        }
        let readings = candidates::readings(typed_nfd, locale);
        let mut pool = CandidatePool::new(&readings, seen, max_candidates);
        let mut capped = false;
        let mut stopped = false;

        let mut rows: [Vec<usize>; 3] = [Vec::new(), Vec::new(), Vec::new()];
        'readings: for reading in &readings {
            if stop_now() {
                stopped = true;
                break 'readings;
            }
            let (q_base, q_spans) = base_and_spans(reading);
            if q_base.is_empty() {
                continue;
            }
            let (top, top_capped) = self.top_roots(overlay, &q_base, max_edits, MAX_TOP_ROOTS);
            capped |= top_capped;
            if top.is_empty() {
                continue;
            }
            let q_len = q_base.len();

            // Pass A: bare root matches across all top roots first.
            for (root_rank, &root_ref) in top.iter().enumerate() {
                if stop_now() {
                    stopped = true;
                    break 'readings;
                }
                let root = self.root_entry(overlay, root_ref);
                if root.base.len() > q_len.saturating_add(max_edits) {
                    continue;
                }
                if let Some(d) = osa_distance_le(&q_base, &root.base, max_edits, &mut rows) {
                    pool.consider(root.nfd.clone(), (d as u8, 0, root_rank, 0));
                }
            }

            // Pass B: surface prefix/suffix splices across all top roots before Pass C runs.
            let mut pass_c_spans: Vec<(usize, usize, RootRef, usize, usize)> = Vec::new();
            let mut span_checks = 0u64;
            for (root_rank, &root_ref) in top.iter().enumerate() {
                if stop_now() {
                    stopped = true;
                    break 'readings;
                }
                let root = self.root_entry(overlay, root_ref);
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
                        if span_checks.is_multiple_of(64) && stop_now() {
                            stopped = true;
                            break 'readings;
                        }
                        span_checks += 1;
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
                        let prefix = &reading[..pre_end];
                        let suffix = &reading[suf_start..];
                        let cand = candidates::join_nfd(&[prefix, &root.nfd, suffix]);
                        pool.consider(cand, (d_root as u8, 1, root_rank, s));
                        if d_root < max_edits {
                            pass_c_spans.push((d_root, root_rank, root_ref, s, e));
                        }
                    }
                }
            }

            // Pass C: affix-margin repair, prioritizing d=1 single-margin before dual-margin d=2 and single-margin d=2.
            pass_c_spans.sort_unstable();
            let mut per_root_c1: HashMap<RootRef, usize> = HashMap::new();
            let mut per_root_c2: HashMap<RootRef, usize> = HashMap::new();
            let mut per_root_dual: HashMap<RootRef, usize> = HashMap::new();
            let mut pre_d1: Vec<usize> = Vec::new();
            let mut pre_d2: Vec<usize> = Vec::new();
            let mut suf_d1: Vec<usize> = Vec::new();
            let mut suf_d2: Vec<usize> = Vec::new();
            let mut affix_checks = 0u64;
            for (d_root, root_rank, root_ref, s, e) in pass_c_spans {
                if stop_now() {
                    stopped = true;
                    break 'readings;
                }
                let root = self.root_entry(overlay, root_ref);
                let rem = max_edits - d_root;
                let pre_end = q_spans[s].0;
                let suf_start = q_spans[e - 1].1;
                let prefix = &reading[..pre_end];
                let suffix = &reading[suf_start..];
                let pre_len = s;
                let suf_len = q_len - e;

                let c1 = per_root_c1.entry(root_ref).or_insert(0);
                let c2 = per_root_c2.entry(root_ref).or_insert(0);
                let dual = per_root_dual.entry(root_ref).or_insert(0);

                let c1_has_room = *c1 < PER_ROOT_PASS_C_CAP;
                let dual_has_room =
                    rem >= 2 && pre_len > 0 && suf_len > 0 && *dual < PER_ROOT_DUAL_MARGIN_CAP;
                let c2_has_room = rem >= 2 && *c2 < PER_ROOT_PASS_C_CAP;
                let c1_open = c1_has_room && pool.has_room(2);
                let dual_open = dual_has_room && pool.has_room(3);
                let c2_open = c2_has_room && pool.has_room(2);
                if (c1_has_room && !c1_open)
                    || (dual_has_room && !dual_open)
                    || (c2_has_room && !c2_open)
                {
                    capped = true;
                }
                if !c1_open && !dual_open && !c2_open {
                    capped = true;
                    continue;
                }
                let scan_rem = if c2_open { rem } else { 1 };

                // Scan margins first so d=1 hits are never starved behind alphabetically earlier d=2 noise.
                pre_d1.clear();
                pre_d2.clear();
                if pre_len > 0 && !self.prefixes.is_empty() {
                    if self.prefixes_capped {
                        capped = true;
                    }
                    if scan_margin_edits(
                        &self.prefixes,
                        &q_base[..s],
                        scan_rem,
                        &mut rows,
                        &mut affix_checks,
                        stop_now,
                        &mut pre_d1,
                        &mut pre_d2,
                    ) {
                        stopped = true;
                        break 'readings;
                    }
                }
                suf_d1.clear();
                suf_d2.clear();
                if suf_len > 0 && !self.suffixes.is_empty() {
                    if self.suffixes_capped {
                        capped = true;
                    }
                    if scan_margin_edits(
                        &self.suffixes,
                        &q_base[e..],
                        scan_rem,
                        &mut rows,
                        &mut affix_checks,
                        stop_now,
                        &mut suf_d1,
                        &mut suf_d2,
                    ) {
                        stopped = true;
                        break 'readings;
                    }
                }

                // Single-margin d=1 strips and interleaved replacements.
                let d1_key = ((d_root + 1) as u8, 2, root_rank, s);
                if pre_len == 1 {
                    let _ = pool.emit_capped(c1, PER_ROOT_PASS_C_CAP, d1_key, &mut capped, || {
                        candidates::join_nfd(&[&root.nfd, suffix])
                    });
                }
                if suf_len == 1 {
                    let _ = pool.emit_capped(c1, PER_ROOT_PASS_C_CAP, d1_key, &mut capped, || {
                        candidates::join_nfd(&[prefix, &root.nfd])
                    });
                }
                if self.emit_margin_replacements(
                    &mut pool,
                    &pre_d1,
                    &suf_d1,
                    prefix,
                    &root.nfd,
                    suffix,
                    c1,
                    d1_key,
                    &mut capped,
                    &mut affix_checks,
                    stop_now,
                ) {
                    stopped = true;
                    break 'readings;
                }

                // Dual-margin d=2 (strip+d1, d1+strip, d1+d1), round-robin across modes for fairness.
                if dual_open {
                    let dual_key = ((d_root + 2) as u8, 3, root_rank, s);
                    let mut strip_pre_idx = if pre_len == 1 { 0 } else { suf_d1.len() };
                    let mut strip_suf_idx = if suf_len == 1 { 0 } else { pre_d1.len() };
                    let mut pair_pi = 0usize;
                    let mut pair_si = 0usize;
                    'dual_emit: while *dual < PER_ROOT_DUAL_MARGIN_CAP {
                        let mut progressed = false;
                        for slot in 0..3 {
                            let has_next = match slot {
                                0 => strip_pre_idx < suf_d1.len(),
                                1 => strip_suf_idx < pre_d1.len(),
                                _ => pair_pi < pre_d1.len() && pair_si < suf_d1.len(),
                            };
                            if !has_next {
                                continue;
                            }
                            if *dual >= PER_ROOT_DUAL_MARGIN_CAP || !pool.has_room(3) {
                                capped = true;
                                break 'dual_emit;
                            }
                            if affix_checks.is_multiple_of(16) && stop_now() {
                                stopped = true;
                                break 'readings;
                            }
                            affix_checks += 1;
                            progressed = true;
                            let emitted = pool.emit_capped(
                                dual,
                                PER_ROOT_DUAL_MARGIN_CAP,
                                dual_key,
                                &mut capped,
                                || match slot {
                                    0 => {
                                        let si = suf_d1[strip_pre_idx];
                                        strip_pre_idx += 1;
                                        candidates::join_nfd(&[&root.nfd, &self.suffixes[si].nfd])
                                    }
                                    1 => {
                                        let pi = pre_d1[strip_suf_idx];
                                        strip_suf_idx += 1;
                                        candidates::join_nfd(&[&self.prefixes[pi].nfd, &root.nfd])
                                    }
                                    _ => {
                                        let pi = pre_d1[pair_pi];
                                        let si = suf_d1[pair_si];
                                        pair_si += 1;
                                        if pair_si == suf_d1.len() {
                                            pair_si = 0;
                                            pair_pi += 1;
                                        }
                                        candidates::join_nfd(&[
                                            &self.prefixes[pi].nfd,
                                            &root.nfd,
                                            &self.suffixes[si].nfd,
                                        ])
                                    }
                                },
                            );
                            if !emitted {
                                break 'dual_emit;
                            }
                        }
                        if !progressed {
                            break;
                        }
                    }
                    if *dual >= PER_ROOT_DUAL_MARGIN_CAP
                        && (strip_pre_idx < suf_d1.len()
                            || strip_suf_idx < pre_d1.len()
                            || (pair_pi < pre_d1.len() && pair_si < suf_d1.len()))
                    {
                        capped = true;
                    }
                }

                // Single-margin d=2 strips and replacements (kept separate so d=2 noise cannot starve d=1).
                if c2_open {
                    let d2_key = ((d_root + 2) as u8, 2, root_rank, s);
                    if pre_len == 2 {
                        let _ =
                            pool.emit_capped(c2, PER_ROOT_PASS_C_CAP, d2_key, &mut capped, || {
                                candidates::join_nfd(&[&root.nfd, suffix])
                            });
                    }
                    if suf_len == 2 {
                        let _ =
                            pool.emit_capped(c2, PER_ROOT_PASS_C_CAP, d2_key, &mut capped, || {
                                candidates::join_nfd(&[prefix, &root.nfd])
                            });
                    }
                    if self.emit_margin_replacements(
                        &mut pool,
                        &pre_d2,
                        &suf_d2,
                        prefix,
                        &root.nfd,
                        suffix,
                        c2,
                        d2_key,
                        &mut capped,
                        &mut affix_checks,
                        stop_now,
                    ) {
                        stopped = true;
                        break 'readings;
                    }
                }
            }
        }
        capped |= pool.capped;
        if stopped {
            return GenerateResult {
                candidates: Vec::new(),
                capped,
                stopped: true,
            };
        }

        let mut scored: Vec<(u8, u8, usize, usize, String, SuggestionKind)> = pool
            .best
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
        if scored.len() > max_candidates {
            capped = true;
            scored.truncate(max_candidates);
        }
        let candidates = scored
            .into_iter()
            .map(|(edits, _, _, _, cand, kind)| (cand, kind, edits))
            .collect();
        GenerateResult {
            candidates,
            capped,
            stopped: false,
        }
    }
}

/// Returns the cached immutable root n-gram index for `slot_idx` and `locale`, building it on first use.
pub(crate) fn index_of<'a>(
    session: &'a Session,
    slot_idx: usize,
    locale: Option<&str>,
) -> &'a RootNgramIndex {
    let slot = &session.grammars[slot_idx];
    slot.root_ngrams.get_or_build(&slot.grammar, locale)
}

/// Returns the cached revision-keyed overlay delta for `slot_idx` and `locale`, if any.
pub(crate) fn overlay_of(
    session: &Session,
    slot_idx: usize,
    base: &RootNgramIndex,
    locale: Option<&str>,
) -> Option<Arc<OverlayRootNgrams>> {
    let slot = &session.grammars[slot_idx];
    session
        .overlay
        .overlay_root_ngrams_of(slot_idx, slot, base, locale)
}

/// Summary of a root n-gram pass so callers running later edit-2 tiers can defer `root_ngram_capped`.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct RootNgramRun {
    pub(super) capped: bool,
    pub(super) stopped: bool,
    pub(super) filled: bool,
}

impl Search<'_> {
    /// Runs the bounded root n-gram fallback when screening capped exhaustive edit-2 before filling `max`.
    pub(super) fn maybe_run_root_ngram(
        &mut self,
        (word, locale, seen): (&str, Option<&str>, &HashSet<String>),
        requested_max_edits: u64,
        costing: Option<&Costing>,
    ) {
        if requested_max_edits < 2 || self.found.len() >= self.max || self.stop_now() {
            return;
        }
        let gen = self.generate_root_ngram(word, locale, seen, requested_max_edits);
        if gen.capped {
            self.note("root_ngram_capped".to_string());
            if self.pool_cut.is_none() {
                self.pool_cut = Some(StopReason::WorkLimit);
            }
        }
        if gen.stopped {
            self.latch_root_ngram_stop();
            return;
        }
        if gen.candidates.is_empty() {
            return;
        }
        self.verify_root_ngram_candidates(
            word,
            locale,
            costing,
            &gen.candidates,
            false,
            None,
            true,
        );
    }

    /// Runs the bounded root n-gram fallback before a later edit-2 tier, recording verified words in `seen` and deferring `root_ngram_capped`.
    pub(super) fn maybe_run_root_ngram_deferred(
        &mut self,
        (word, locale, seen): (&str, Option<&str>, &mut HashSet<String>),
        requested_max_edits: u64,
        costing: Option<&Costing>,
        later_tiers: bool,
        record_accepted_in_seen: bool,
    ) -> RootNgramRun {
        if requested_max_edits < 2 || self.found.len() >= self.max || self.stop_now() {
            return RootNgramRun {
                stopped: self.stop.is_some(),
                ..RootNgramRun::default()
            };
        }
        let gen = self.generate_root_ngram(word, locale, seen, requested_max_edits);
        if gen.stopped {
            self.latch_root_ngram_stop();
            return RootNgramRun {
                capped: gen.capped,
                stopped: true,
                filled: false,
            };
        }
        if gen.candidates.is_empty() {
            return RootNgramRun {
                capped: gen.capped,
                stopped: false,
                filled: false,
            };
        }
        let mut run = self.verify_root_ngram_candidates(
            word,
            locale,
            costing,
            &gen.candidates,
            later_tiers,
            Some(seen),
            record_accepted_in_seen,
        );
        run.capped = gen.capped;
        run
    }

    fn generate_root_ngram(
        &self,
        word: &str,
        locale: Option<&str>,
        seen: &HashSet<String>,
        requested_max_edits: u64,
    ) -> GenerateResult {
        let max_edits = usize::try_from(requested_max_edits).unwrap_or(2);
        let index = index_of(self.session, self.slot_idx, locale);
        let overlay = overlay_of(self.session, self.slot_idx, index, locale);
        let bounds = self.bounds;
        let started = self.started;
        let timeout = self.timeout;
        let work_reached = self.budget.remaining_for(SuggestStage::RootNgram) == 0;
        let stop = || work_reached || bounds.is_cancelled() || started.elapsed() >= timeout;
        index.generate_candidates(
            overlay.as_deref(),
            word,
            locale,
            max_edits,
            seen,
            MAX_FALLBACK_CANDIDATES,
            &stop,
        )
    }

    fn latch_root_ngram_stop(&mut self) {
        if self.bounds.is_cancelled() {
            self.stop = Some(StopReason::Cancelled);
        } else if self.remaining().is_zero() {
            self.stop = Some(StopReason::Deadline);
        } else {
            self.stop = Some(StopReason::WorkLimit);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn verify_root_ngram_candidates(
        &mut self,
        word: &str,
        locale: Option<&str>,
        costing: Option<&Costing>,
        candidates: &[(String, SuggestionKind, u8)],
        later_tiers: bool,
        mut seen: Option<&mut HashSet<String>>,
        record_accepted_in_seen: bool,
    ) -> RootNgramRun {
        let mut run = RootNgramRun::default();
        let mut held_nfc: HashSet<String> = self.found.iter().map(|s| s.word.clone()).collect();
        let mut cost_rows: [Vec<u64>; 3] = Default::default();
        let prev_stage = self.stage_now;
        let prev_budget_stage = self.budget_stage;
        self.stage_now = 2;
        self.budget_stage = SuggestStage::RootNgram;
        for (idx, (cand_word, kind, edits)) in candidates.iter().enumerate() {
            if self.stop_now() {
                run.stopped = true;
                break;
            }
            let cand_nfc: String = cand_word.nfc().collect();
            if held_nfc.contains(&cand_nfc) {
                continue;
            }
            let edit_cost = match kind {
                SuggestionKind::Edit | SuggestionKind::Script => costing.map_or_else(
                    || u64::from(*edits) * cost_table::UNIT,
                    |c| weighted_edit_cost(word, cand_word, locale, &c.table, &mut cost_rows),
                ),
                SuggestionKind::Case | SuggestionKind::Diacritic => 0,
            };
            if costing
                .and_then(|c| c.max_cost)
                .is_some_and(|m| edit_cost > m)
            {
                continue;
            }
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
                run.stopped = true;
                break;
            };
            if !self.charge_parse() {
                run.stopped = self.stop.is_some();
                break;
            }
            // Record rejected words always; accepted words only when later tiers cannot undercut the OSA cost.
            if let Some(s) = seen.as_deref_mut() {
                if accepted.is_none() || record_accepted_in_seen {
                    s.insert(cand_word.clone());
                }
            }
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
                from_override: false,
                log_prob: score.log_prob,
                analyses: None,
                has_verdict: true,
            });
            if *edits >= 2 {
                self.stage2_accepted += 1;
            }
            self.publish();
            if self.may_stop(self.stage_now) {
                if later_tiers || idx + 1 < candidates.len() {
                    self.more_after_full = true;
                }
                run.filled = true;
                break;
            }
        }
        self.stage_now = prev_stage;
        self.budget_stage = prev_budget_stage;
        run
    }
}

impl RootNgramIndex {
    #[allow(clippy::too_many_arguments)]
    fn emit_margin_replacements(
        &self,
        pool: &mut CandidatePool<'_>,
        pre_hits: &[usize],
        suf_hits: &[usize],
        prefix: &str,
        root_nfd: &str,
        suffix: &str,
        count: &mut usize,
        key: (u8, u8, usize, usize),
        capped: &mut bool,
        affix_checks: &mut u64,
        stop_now: &dyn Fn() -> bool,
    ) -> bool {
        let max_len = pre_hits.len().max(suf_hits.len());
        for i in 0..max_len {
            for (is_pre, opt) in [(true, pre_hits.get(i)), (false, suf_hits.get(i))] {
                let Some(&idx) = opt else {
                    continue;
                };
                if *count >= PER_ROOT_PASS_C_CAP || !pool.has_room(key.1) {
                    *capped = true;
                    return false;
                }
                if affix_checks.is_multiple_of(16) && stop_now() {
                    return true;
                }
                *affix_checks += 1;
                let emitted = pool.emit_capped(count, PER_ROOT_PASS_C_CAP, key, capped, || {
                    if is_pre {
                        candidates::join_nfd(&[&self.prefixes[idx].nfd, root_nfd, suffix])
                    } else {
                        candidates::join_nfd(&[prefix, root_nfd, &self.suffixes[idx].nfd])
                    }
                });
                if !emitted {
                    return false;
                }
            }
        }
        false
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ConsiderOutcome {
    Inserted,
    Duplicate,
    CapReached,
}

/// Bounded candidate map keyed by NFD word with priority `(distance, tier, root_rank, start_offset)`.
struct CandidatePool<'a> {
    best: HashMap<String, (u8, u8, usize, usize)>,
    capped: bool,
    readings: &'a [String],
    seen: &'a HashSet<String>,
    tier01_cap: usize,
    tier2_cap: usize,
    tier3_cap: usize,
}

impl<'a> CandidatePool<'a> {
    fn new(readings: &'a [String], seen: &'a HashSet<String>, max_candidates: usize) -> Self {
        Self {
            best: HashMap::new(),
            capped: false,
            readings,
            seen,
            tier01_cap: max_candidates.saturating_mul(16),
            tier2_cap: max_candidates.saturating_mul(4),
            tier3_cap: max_candidates.saturating_mul(3),
        }
    }

    fn tier_cap(&self, tier: u8) -> usize {
        // Keep generation bounded without letting Pass C starve Pass A/B, or dual-margin starve single-margin.
        match tier {
            0 | 1 => self.tier01_cap,
            2 => self.tier2_cap,
            _ => self.tier3_cap,
        }
    }

    fn has_room(&self, tier: u8) -> bool {
        self.best.len() < self.tier_cap(tier)
    }

    fn consider(&mut self, cand: String, key: (u8, u8, usize, usize)) -> ConsiderOutcome {
        if cand.is_empty() || self.readings.iter().any(|r| r == &cand) || self.seen.contains(&cand)
        {
            return ConsiderOutcome::Duplicate;
        }
        if let Some(prev) = self.best.get_mut(&cand) {
            if key < *prev {
                *prev = key;
            }
            return ConsiderOutcome::Duplicate;
        }
        if self.best.len() < self.tier_cap(key.1) {
            self.best.insert(cand, key);
            return ConsiderOutcome::Inserted;
        }
        self.capped = true;
        ConsiderOutcome::CapReached
    }

    fn emit_capped(
        &mut self,
        count: &mut usize,
        cap: usize,
        key: (u8, u8, usize, usize),
        capped: &mut bool,
        make: impl FnOnce() -> String,
    ) -> bool {
        if *count >= cap || !self.has_room(key.1) {
            *capped = true;
            return false;
        }
        match self.consider(make(), key) {
            ConsiderOutcome::Inserted => {
                *count += 1;
                true
            }
            ConsiderOutcome::CapReached => {
                *capped = true;
                false
            }
            ConsiderOutcome::Duplicate => true,
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn scan_margin_edits(
    margins: &[ShapeEntry],
    query_slice: &[char],
    rem: usize,
    rows: &mut [Vec<usize>; 3],
    affix_checks: &mut u64,
    stop_now: &dyn Fn() -> bool,
    out_d1: &mut Vec<usize>,
    out_d2: &mut Vec<usize>,
) -> bool {
    let q_len = query_slice.len();
    for (idx, shape) in margins.iter().enumerate() {
        if affix_checks.is_multiple_of(16) && stop_now() {
            return true;
        }
        *affix_checks += 1;
        if q_len.abs_diff(shape.base.len()) > rem {
            continue;
        }
        if let Some(d) = osa_distance_le(query_slice, &shape.base, rem, rows) {
            match d {
                0 => {}
                1 => out_d1.push(idx),
                2 => out_d2.push(idx),
                _ => {}
            }
        }
    }
    false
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

fn for_each_root_nfd(
    grammar: &Grammar,
    casing: Option<&str>,
    mut f: impl FnMut(&LexEntryDef, String),
) {
    let mut entry_table: Vec<Option<TableId>> = vec![None; grammar.entries.len()];
    for stratum in &grammar.strata {
        for &entry_id in &stratum.entries {
            if let Some(slot) = entry_table.get_mut(entry_id.0 as usize) {
                slot.get_or_insert(stratum.table);
            }
        }
    }
    let fallback_table = grammar.char_tables.first();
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
                let norm = candidates::lower_nfd(&raw, casing);
                if !norm.is_empty() && !has_sentinel(&norm) {
                    f(entry, norm);
                }
            }
        }
    }
}

fn collect_affix_margins(
    grammar: &Grammar,
    casing: Option<&str>,
) -> (Vec<ShapeEntry>, Vec<ShapeEntry>, bool, bool) {
    let mut prefix_set: BTreeSet<String> = BTreeSet::new();
    let mut suffix_set: BTreeSet<String> = BTreeSet::new();
    let mut prefixes_capped = false;
    let mut suffixes_capped = false;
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
                let norm = candidates::lower_nfd(&raw, casing);
                if norm.is_empty() || has_sentinel(&norm) {
                    continue;
                }
                if pos < first_copy {
                    if prefix_set.len() < MAX_AFFIX_MARGINS {
                        prefix_set.insert(norm);
                    } else if !prefix_set.contains(&norm) {
                        prefixes_capped = true;
                    }
                } else if pos > last_copy {
                    if suffix_set.len() < MAX_AFFIX_MARGINS {
                        suffix_set.insert(norm);
                    } else if !suffix_set.contains(&norm) {
                        suffixes_capped = true;
                    }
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
    (
        to_entries(prefix_set),
        to_entries(suffix_set),
        prefixes_capped,
        suffixes_capped,
    )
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

/// Minimum weighted OSA edit cost in cost-table units from `typed` to `cand`.
fn weighted_edit_cost(
    typed: &str,
    cand: &str,
    locale: Option<&str>,
    table: &CostTable,
    rows: &mut [Vec<u64>; 3],
) -> u64 {
    let cand_lower = candidates::lower_nfd(cand, locale);
    let to = candidates::units(&cand_lower);
    let mut best = u64::MAX;
    for reading in candidates::readings(typed, locale) {
        let from = candidates::units(&reading);
        let cost = weighted_osa_units(&from, &to, table, rows);
        if cost < best {
            best = cost;
        }
    }
    best
}

#[cfg(test)]
#[path = "suggest_root_ngram_tests.rs"]
mod tests;
