//! Precomputed pure-Rust (`wasm32`-clean) 1–2 edge-prefix surface coalescence table (`tu- + a- -> twa-`, `ku- + e- -> kwe-`).

use std::collections::BTreeSet;

use pg_featstruct::unify;
use pg_grammar::model::{Grammar, MRuleId, StratumId};
use pg_parse::{Morpher, SynthesisBudget};
use unicode_normalization::UnicodeNormalization;
use web_time::{Duration, Instant};

use super::prefix_index::EdgePrefixRule;

/// Maximum number of short edge-prefix allomorphs considered per stratum (template prefixes prioritized).
const MAX_COALESCE_PREFIXES_PER_STRATUM: usize = 64;
/// Maximum number of prefix pairs evaluated per grammar across all strata.
const MAX_COALESCE_PAIRS: usize = 400;
/// Maximum surface length (in chars) of a single prefix entering the pair table.
const MAX_PREFIX_CHARS: usize = 4;
/// Deterministic work cap per prefix pair probe.
const COALESCE_PAIR_WORK_CAP: usize = 5_000;
/// Deterministic total work cap across the entire one-time build.
const COALESCE_TOTAL_WORK_CAP: usize = 200_000;
/// Shared wall-clock deadline (ms) for the entire one-time table build inside `OnceLock`.
const COALESCE_TIMEOUT_MS: u64 = 200;

/// One discovered fused 2-prefix realization (`first + second -> surface_nfd != raw_concat`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoalescedPair {
    pub first_rule: MRuleId,
    pub first_surface_nfd: String,
    pub second_rule: MRuleId,
    pub second_surface_nfd: String,
    pub stratum: StratumId,
    /// Realized fused prefix surface in NFD (strictly different from `first_surface_nfd + second_surface_nfd`).
    pub surface_nfd: String,
}

/// Builds the bounded per-grammar prefix-pair coalescence table lazily via `morpher` (empty when no stratum has phonological rules).
pub fn build_coalescence_table(
    grammar: &Grammar,
    morpher: &Morpher,
    edge_prefixes: &[EdgePrefixRule],
) -> Vec<CoalescedPair> {
    if edge_prefixes.len() < 2 {
        return Vec::new();
    }
    let active_strata: Vec<usize> = (0..grammar.strata.len())
        .filter(|&s| !grammar.strata[s].prules.is_empty())
        .collect();
    if active_strata.is_empty() {
        return Vec::new();
    }

    let deadline = Instant::now() + Duration::from_millis(COALESCE_TIMEOUT_MS);
    let mut out = Vec::new();
    let mut seen: BTreeSet<(u32, String, u32, String)> = BTreeSet::new();
    let mut total_work = 0usize;
    let mut remaining_strata = active_strata.len();
    let mut remaining_pairs = MAX_COALESCE_PAIRS;

    for s_idx in active_strata {
        let Some(remaining_time) = deadline.checked_duration_since(Instant::now()) else {
            return out;
        };
        if remaining_time.is_zero() || total_work >= COALESCE_TOTAL_WORK_CAP || remaining_pairs == 0
        {
            return out;
        }
        // Split remaining pair budget evenly across remaining active strata so one stratum cannot starve later ones.
        let stratum_pair_cap = (remaining_pairs / remaining_strata.max(1)).max(1);
        remaining_strata -= 1;

        let stratum = StratumId(s_idx as u8);
        let mut stratum_prefixes: Vec<&EdgePrefixRule> = edge_prefixes
            .iter()
            .filter(|e| e.stratum == stratum && e.surface_nfd.chars().count() <= MAX_PREFIX_CHARS)
            .collect();
        if stratum_prefixes.len() < 2 {
            continue;
        }
        // Prioritize template prefix-slot rules ahead of unslotted rules so late-alphabet Bantu CV prefixes survive the cap.
        stratum_prefixes.sort_by(|a, b| {
            a.template_idx
                .is_none()
                .cmp(&b.template_idx.is_none())
                .then_with(|| {
                    a.surface_nfd
                        .chars()
                        .count()
                        .cmp(&b.surface_nfd.chars().count())
                })
                .then_with(|| a.surface_nfd.cmp(&b.surface_nfd))
                .then_with(|| a.rule.0.cmp(&b.rule.0))
        });
        stratum_prefixes.truncate(MAX_COALESCE_PREFIXES_PER_STRATUM);

        let probe_roots: Vec<(String, &pg_grammar::model::LexEntryDef)> = grammar.strata[s_idx]
            .entries
            .iter()
            .filter_map(|&le_id| {
                let entry = &grammar.entries[le_id.0 as usize];
                let allo = entry.allomorphs.iter().find(|a| !a.is_pattern)?;
                let nfd: String = allo.shape.text.nfd().collect();
                (!nfd.is_empty()).then_some((nfd, entry))
            })
            .collect();
        if probe_roots.is_empty() {
            continue;
        }

        let mut stratum_pairs = 0usize;
        'pairs: for &e1 in &stratum_prefixes {
            for &e2 in &stratum_prefixes {
                if stratum_pairs >= stratum_pair_cap || total_work >= COALESCE_TOTAL_WORK_CAP {
                    break 'pairs;
                }
                if deadline.checked_duration_since(Instant::now()).is_none() {
                    return out;
                }
                if e1.rule == e2.rule {
                    continue;
                }
                // Respect prefix template slot ordering (outer -> inner decreases `slot_idx`).
                if let (Some((t1, s1)), Some((t2, s2))) = (
                    e1.template_idx.zip(e1.slot_idx),
                    e2.template_idx.zip(e2.slot_idx),
                ) {
                    if t1 != t2 || s2 >= s1 {
                        continue;
                    }
                }
                // Reject MPR-incompatible pairs.
                if e1.required_mpr.overlaps(&e2.excluded_mpr)
                    || e2.required_mpr.overlaps(&e1.excluded_mpr)
                {
                    continue;
                }
                let combined_fs = if e1.required_syn_fs.is_empty() {
                    e2.required_syn_fs.clone()
                } else if e2.required_syn_fs.is_empty() {
                    e1.required_syn_fs.clone()
                } else {
                    let Some(u) = unify(&e1.required_syn_fs, &e2.required_syn_fs) else {
                        continue;
                    };
                    u
                };
                let key = (
                    e1.rule.0,
                    e1.surface_nfd.clone(),
                    e2.rule.0,
                    e2.surface_nfd.clone(),
                );
                if seen.contains(&key) {
                    continue;
                }

                // Probe up to two distinct-initial roots so `_#` and single-root stem-initial rules are rejected.
                let probes = select_distinct_probes(grammar, &probe_roots, &combined_fs);
                if probes.is_empty() {
                    continue;
                }
                stratum_pairs += 1;
                remaining_pairs = remaining_pairs.saturating_sub(1);

                let raw = format!("{}{}", e1.surface_nfd, e2.surface_nfd);
                let mpr = e1.required_mpr.union(&e2.required_mpr);
                let mut agreed: Option<String> = None;
                let mut all_ok = true;
                for (stem_nfd, entry) in probes {
                    let Some(rem_time) = deadline.checked_duration_since(Instant::now()) else {
                        return out;
                    };
                    let rem_work = COALESCE_TOTAL_WORK_CAP.saturating_sub(total_work);
                    if rem_time.is_zero() || rem_work == 0 {
                        return out;
                    }
                    let budget =
                        SynthesisBudget::new(rem_work.min(COALESCE_PAIR_WORK_CAP), 4, rem_time);
                    let probed = format!("{raw}{stem_nfd}");
                    let probe_mpr = mpr.union(&entry.mpr);
                    let realized = morpher
                        .apply_phonological_stratum_bounded(stratum, &probed, &probe_mpr, &budget);
                    total_work = total_work.saturating_add(budget.work_steps());
                    let prefix_out = realized
                        .map(|s| s.nfd().collect::<String>())
                        .and_then(|s| s.strip_suffix(stem_nfd).map(str::to_string))
                        .filter(|p| !p.is_empty() && *p != raw);
                    match (&agreed, prefix_out) {
                        (None, Some(p)) => agreed = Some(p),
                        (Some(prev), Some(p)) if *prev == p => {}
                        _ => {
                            all_ok = false;
                            break;
                        }
                    }
                }

                if all_ok {
                    if let Some(surface_nfd) = agreed {
                        seen.insert(key);
                        out.push(CoalescedPair {
                            first_rule: e1.rule,
                            first_surface_nfd: e1.surface_nfd.clone(),
                            second_rule: e2.rule,
                            second_surface_nfd: e2.surface_nfd.clone(),
                            stratum,
                            surface_nfd,
                        });
                    }
                }
            }
        }
    }

    out
}

/// Picks up to two shortest FS-compatible roots whose initial characters differ (when two exist).
fn select_distinct_probes<'a>(
    grammar: &Grammar,
    roots: &'a [(String, &'a pg_grammar::model::LexEntryDef)],
    combined_fs: &pg_featstruct::FeatureStruct,
) -> Vec<(&'a str, &'a pg_grammar::model::LexEntryDef)> {
    let mut compat: Vec<(&'a str, &'a pg_grammar::model::LexEntryDef)> = roots
        .iter()
        .filter(|(_, entry)| {
            combined_fs.is_empty()
                || unify(combined_fs, grammar.fs_interner.get(entry.syn_fs)).is_some()
        })
        .map(|(text, entry)| (text.as_str(), *entry))
        .collect();
    compat.sort_by(|a, b| a.0.len().cmp(&b.0.len()).then_with(|| a.0.cmp(b.0)));
    let Some(first) = compat.first().copied() else {
        return Vec::new();
    };
    let first_ch = first.0.chars().next();
    let mut out = vec![first];
    if let Some(second) = compat
        .into_iter()
        .skip(1)
        .find(|(text, _)| text.chars().next() != first_ch)
    {
        out.push(second);
    }
    out
}
