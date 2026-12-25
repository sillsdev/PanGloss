//! Precomputed pure-Rust (`wasm32`-clean) 1–2 edge-prefix surface coalescence table (`tu- + a- -> twa-`, `ku- + e- -> kwe-`).

use std::collections::BTreeSet;

use pg_featstruct::unify;
use pg_grammar::model::{Grammar, MRuleId, StratumId};
use pg_parse::{Morpher, SynthesisBudget};
use unicode_normalization::UnicodeNormalization;
use web_time::Duration;

use super::prefix_index::EdgePrefixRule;

/// Maximum number of short edge-prefix allomorphs considered per stratum.
const MAX_COALESCE_PREFIXES_PER_STRATUM: usize = 20;
/// Maximum number of prefix pairs evaluated per grammar.
const MAX_COALESCE_PAIRS: usize = 400;
/// Maximum surface length (in chars) of a single prefix entering the pair table.
const MAX_PREFIX_CHARS: usize = 4;
/// Deterministic work cap per prefix pair.
const COALESCE_PAIR_WORK_CAP: usize = 5_000;
/// Deterministic total work cap across all pairs.
const COALESCE_TOTAL_WORK_CAP: usize = 200_000;
/// Wall-clock guard for the one-time table build.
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
    if edge_prefixes.len() < 2 || grammar.strata.iter().all(|s| s.prules.is_empty()) {
        return Vec::new();
    }

    let mut out = Vec::new();
    let mut seen: BTreeSet<(u32, String, u32, String)> = BTreeSet::new();
    let mut total_pairs = 0usize;
    let mut total_work = 0usize;

    for s_idx in 0..grammar.strata.len() {
        let stratum = StratumId(s_idx as u8);
        if grammar.strata[s_idx].prules.is_empty() {
            continue;
        }
        let mut stratum_prefixes: Vec<&EdgePrefixRule> = edge_prefixes
            .iter()
            .filter(|e| e.stratum == stratum && e.surface_nfd.chars().count() <= MAX_PREFIX_CHARS)
            .collect();
        if stratum_prefixes.len() < 2 {
            continue;
        }
        // Prefer shorter prefixes deterministically so core Bantu CV/V prefixes fit inside the cap.
        stratum_prefixes.sort_by(|a, b| {
            a.surface_nfd
                .chars()
                .count()
                .cmp(&b.surface_nfd.chars().count())
                .then_with(|| a.surface_nfd.cmp(&b.surface_nfd))
                .then_with(|| a.rule.0.cmp(&b.rule.0))
        });
        stratum_prefixes.truncate(MAX_COALESCE_PREFIXES_PER_STRATUM);

        // Pick one short probe root from the stratum in case a rule needs a following stem segment.
        let probe_roots: Vec<(&str, &pg_grammar::model::LexEntryDef)> = grammar.strata[s_idx]
            .entries
            .iter()
            .filter_map(|&le_id| {
                let entry = &grammar.entries[le_id.0 as usize];
                let allo = entry.allomorphs.iter().find(|a| !a.is_pattern)?;
                (!allo.shape.text.is_empty()).then_some((allo.shape.text.as_str(), entry))
            })
            .collect();

        for &e1 in &stratum_prefixes {
            for &e2 in &stratum_prefixes {
                if total_pairs >= MAX_COALESCE_PAIRS || total_work >= COALESCE_TOTAL_WORK_CAP {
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
                total_pairs += 1;

                let raw = format!("{}{}", e1.surface_nfd, e2.surface_nfd);
                let mpr = e1.required_mpr.union(&e2.required_mpr);
                let budget = SynthesisBudget::new(
                    COALESCE_PAIR_WORK_CAP,
                    4,
                    Duration::from_millis(COALESCE_TIMEOUT_MS),
                );
                let mut coalesced = morpher
                    .apply_phonological_stratum_bounded(stratum, &raw, &mpr, &budget)
                    .map(|s| s.nfd().collect::<String>())
                    .filter(|s| !s.is_empty() && *s != raw);
                total_work = total_work.saturating_add(budget.work_steps());

                // Fallback probe with a compatible stem if the rule requires following stem context.
                if coalesced.is_none() && total_work < COALESCE_TOTAL_WORK_CAP {
                    let probe = probe_roots
                        .iter()
                        .filter(|(_, entry)| {
                            combined_fs.is_empty()
                                || unify(&combined_fs, grammar.fs_interner.get(entry.syn_fs))
                                    .is_some()
                        })
                        .min_by_key(|(text, _)| text.len());
                    if let Some((stem_text, entry)) = probe {
                        let stem_nfd: String = stem_text.nfd().collect();
                        let probed = format!("{raw}{stem_nfd}");
                        let probe_mpr = mpr.union(&entry.mpr);
                        let pbudget = SynthesisBudget::new(
                            COALESCE_PAIR_WORK_CAP,
                            4,
                            Duration::from_millis(COALESCE_TIMEOUT_MS),
                        );
                        if let Some(realized) = morpher.apply_phonological_stratum_bounded(
                            stratum, &probed, &probe_mpr, &pbudget,
                        ) {
                            let realized_nfd: String = realized.nfd().collect();
                            if let Some(prefix_out) = realized_nfd.strip_suffix(&stem_nfd) {
                                if !prefix_out.is_empty() && prefix_out != raw {
                                    coalesced = Some(prefix_out.to_string());
                                }
                            }
                        }
                        total_work = total_work.saturating_add(pbudget.work_steps());
                    }
                }

                if let Some(surface_nfd) = coalesced {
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

    out
}
