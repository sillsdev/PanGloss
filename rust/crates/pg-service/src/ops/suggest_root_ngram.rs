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
        let readings_ref = &readings;
        // Priority key: (distance, tier, root_rank, start_offset).
        let mut best: HashMap<String, (u8, u8, usize, usize)> = HashMap::new();
        let mut best_capped = false;
        let mut capped = false;
        let mut stopped = false;
        let mut consider = |cand: String, key: (u8, u8, usize, usize)| {
            if cand.is_empty() || readings_ref.iter().any(|r| r == &cand) || seen.contains(&cand) {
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
            best_capped = true;
            false
        };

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
                    consider(root.nfd.clone(), (d as u8, 0, root_rank, 0));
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
                        consider(cand, (d_root as u8, 1, root_rank, s));
                        if d_root < max_edits {
                            pass_c_spans.push((d_root, root_rank, root_ref, s, e));
                        }
                    }
                }
            }

            // Pass C: affix-margin stripping and re-attachment, lower root distance first and capped per root.
            pass_c_spans.sort_unstable();
            let mut per_root_c: HashMap<RootRef, usize> = HashMap::new();
            let mut affix_checks = 0u64;
            for (d_root, root_rank, root_ref, s, e) in pass_c_spans {
                if stop_now() {
                    stopped = true;
                    break 'readings;
                }
                let count = per_root_c.entry(root_ref).or_insert(0);
                if *count >= PER_ROOT_PASS_C_CAP {
                    capped = true;
                    continue;
                }
                let root = self.root_entry(overlay, root_ref);
                let rem = max_edits - d_root;
                let pre_end = q_spans[s].0;
                let suf_start = q_spans[e - 1].1;
                let prefix = &reading[..pre_end];
                let suffix = &reading[suf_start..];
                let pre_len = s;
                let suf_len = q_len - e;
                if pre_len > 0 && pre_len <= rem {
                    let stripped = candidates::join_nfd(&[&root.nfd, suffix]);
                    if consider(stripped, ((d_root + pre_len) as u8, 2, root_rank, s)) {
                        *count += 1;
                    }
                }
                if *count >= PER_ROOT_PASS_C_CAP {
                    if (suf_len > 0 && suf_len <= rem)
                        || (pre_len > 0 && !self.prefixes.is_empty())
                        || (suf_len > 0 && !self.suffixes.is_empty())
                    {
                        capped = true;
                    }
                    continue;
                }
                if suf_len > 0 && suf_len <= rem {
                    let stripped = candidates::join_nfd(&[prefix, &root.nfd]);
                    if consider(stripped, ((d_root + suf_len) as u8, 2, root_rank, s)) {
                        *count += 1;
                    }
                }
                if pre_len > 0 && !self.prefixes.is_empty() {
                    if self.prefixes_capped {
                        capped = true;
                    }
                    for p in &self.prefixes {
                        if affix_checks.is_multiple_of(16) && stop_now() {
                            stopped = true;
                            break 'readings;
                        }
                        affix_checks += 1;
                        if *count >= PER_ROOT_PASS_C_CAP {
                            capped = true;
                            break;
                        }
                        if let Some(d_pre) = osa_distance_le(&q_base[..s], &p.base, rem, &mut rows)
                        {
                            if d_pre == 0 {
                                continue;
                            }
                            let reattached = candidates::join_nfd(&[&p.nfd, &root.nfd, suffix]);
                            if consider(reattached, ((d_root + d_pre) as u8, 2, root_rank, s)) {
                                *count += 1;
                            }
                        }
                    }
                }
                if suf_len > 0 && !self.suffixes.is_empty() {
                    if self.suffixes_capped {
                        capped = true;
                    }
                    for sf in &self.suffixes {
                        if affix_checks.is_multiple_of(16) && stop_now() {
                            stopped = true;
                            break 'readings;
                        }
                        affix_checks += 1;
                        if *count >= PER_ROOT_PASS_C_CAP {
                            capped = true;
                            break;
                        }
                        if let Some(d_suf) = osa_distance_le(&q_base[e..], &sf.base, rem, &mut rows)
                        {
                            if d_suf == 0 {
                                continue;
                            }
                            let reattached = candidates::join_nfd(&[prefix, &root.nfd, &sf.nfd]);
                            if consider(reattached, ((d_root + d_suf) as u8, 2, root_rank, s)) {
                                *count += 1;
                            }
                        }
                    }
                }
            }
        }
        drop(consider);
        capped |= best_capped;
        if stopped {
            return GenerateResult {
                candidates: Vec::new(),
                capped,
                stopped: true,
            };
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
