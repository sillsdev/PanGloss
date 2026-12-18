//! Opt-in per-class "looks like" examples for `stems` choices (#1262).
//!
//! Uses `Morpher::synthesize_resolved_stem_bounded` on the session's existing `Morpher` (never rebuilding a morpher
//! per choice) over a bounded set of morphological probes, selecting forms where candidate classes differ.

use std::collections::BTreeMap;

use pg_featstruct::is_unifiable;
use pg_grammar::model::{Grammar, MRuleId, MorphRuleDef};
use pg_lexicon::{ClassCatalog, ResolvedSignature, SignatureId, SuppliedLexiconRuntime};
use pg_parse::{Morpher, SynthesisBudget};
use serde::Serialize;
use unicode_normalization::UnicodeNormalization;

use super::stems::{Run, StemChoice};
use crate::stop::StopReason;

pub(crate) const DEFAULT_DETAIL_LIMIT: usize = 5;
pub(crate) const MAX_DETAIL_LIMIT: usize = 50;
pub(crate) const MAX_DETAIL_STEMS: usize = 50;
const MAX_DETAIL_CLASSES_PER_CHOICE: usize = 16;
const MAX_SINGLE_PROBES: usize = 48;
const MAX_TEMPLATE_PROBES: usize = 24;
const MAX_PROBES_PER_CHOICE: usize = 64;
pub(crate) const MAX_DISTINGUISHING_FORMS: usize = 6;
const MAX_SINGLE_CLASS_FORMS: usize = 3;
const DEFAULT_DETAIL_WORK_PER_CHOICE: usize = 50_000;
const MAX_DETAIL_CANDIDATES_PER_CHOICE: usize = 2_000;

/// Opt-in per-class "looks like" derivations for one [`StemChoice`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct StemChoiceDetail {
    /// True when every targeted class and bounded probe finished; false when a work, candidate, class, deadline or cancel bound cut it short.
    pub complete: bool,
    /// Why detail generation stopped early when `complete` is false.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stop_reason: Option<StopReason>,
    /// Example forms keyed by candidate `classes[].id`. For 2+ classes: forms from probes where the candidate classes differ; for 1 class: up to 3 representative inflected forms (empty when none exist).
    pub by_class: BTreeMap<SignatureId, Vec<StemDetailForm>>,
}

/// One generated surface form for a candidate class under a sequence of morphological rules.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct StemDetailForm {
    /// Authored keys of the non-root morphemes applied, in application order (the same key vocabulary `parse.morphemes` and `morphemeInfo` use; empty for a bare stem).
    pub morphemes: Vec<String>,
    /// Generated surface form in NFC.
    pub surface: String,
}

struct Probe {
    /// Rules in application order (`[inner, ..., outer]`).
    rules: Vec<MRuleId>,
    /// Same rules in LIFO order for `Morpher::synthesize_resolved_stem_bounded`.
    queued_rules: Vec<MRuleId>,
    /// `(xml_key, morpheme_id)` for each rule in `rules`.
    keys: Vec<(String, u32)>,
    /// Minimum stratum index among `rules` (0 when empty).
    min_stratum: u8,
}

pub(super) enum DetailTarget<'a> {
    Top(usize),
    Stems(&'a [String]),
}

pub(super) fn populate_detail(
    grammar: &Grammar,
    lexicon: &SuppliedLexiconRuntime,
    morpher: &Morpher,
    run: &mut Run<'_>,
    choices: &mut [StemChoice],
    target: DetailTarget<'_>,
    used_morphemes: &mut Vec<(String, u32)>,
) {
    let target_set: Option<Vec<String>> = match target {
        DetailTarget::Stems(stems) => {
            Some(stems.iter().map(|s| s.nfc().collect::<String>()).collect())
        }
        DetailTarget::Top(_) => None,
    };
    let limit = match target {
        DetailTarget::Top(n) => n,
        DetailTarget::Stems(_) => 0,
    };
    let mut targeted = 0usize;

    for choice in choices.iter_mut() {
        let selected = match &target_set {
            Some(names) => names.iter().any(|n| n == &choice.stem),
            None => targeted < limit,
        };
        if !selected {
            continue;
        }
        targeted += 1;
        if let Some(ended) = run.request_ended() {
            run.stop = Some(ended);
            choice.detail = Some(StemChoiceDetail {
                complete: false,
                stop_reason: Some(ended),
                by_class: BTreeMap::new(),
            });
            break;
        }
        choice.detail = Some(detail_for_choice(
            grammar,
            lexicon.catalog(),
            morpher,
            run,
            choice,
            used_morphemes,
        ));
        if run.request_ended().is_some()
            || matches!(
                choice.detail.as_ref().and_then(|d| d.stop_reason),
                Some(StopReason::Deadline | StopReason::Cancelled)
            )
        {
            break;
        }
    }
}

fn detail_for_choice(
    grammar: &Grammar,
    catalog: &ClassCatalog,
    morpher: &Morpher,
    run: &mut Run<'_>,
    choice: &StemChoice,
    used_morphemes: &mut Vec<(String, u32)>,
) -> StemChoiceDetail {
    let total_classes = choice.classes.len();
    let truncated_classes = total_classes > MAX_DETAIL_CLASSES_PER_CHOICE;
    let resolved_classes: Vec<&ResolvedSignature> = choice
        .classes
        .iter()
        .take(MAX_DETAIL_CLASSES_PER_CHOICE)
        .filter_map(|c| catalog.resolved(&c.signature.id))
        .collect();

    let mut by_class = BTreeMap::new();
    for r in &resolved_classes {
        by_class.insert(r.signature.id.clone(), Vec::new());
    }

    if resolved_classes.is_empty() {
        return StemChoiceDetail {
            complete: true,
            stop_reason: None,
            by_class,
        };
    }

    let (probes, truncated_probes) = build_probes(grammar, &resolved_classes);
    let stem_nfd: String = choice.stem.nfd().collect();
    let work_cap = run
        .bounds
        .work_or(DEFAULT_DETAIL_WORK_PER_CHOICE)
        .min(DEFAULT_DETAIL_WORK_PER_CHOICE);
    let budget = SynthesisBudget::new(work_cap, MAX_DETAIL_CANDIDATES_PER_CHOICE, run.remaining());

    let mut probe_outcomes: Vec<Vec<Option<String>>> = Vec::with_capacity(probes.len());
    let mut stop_reason: Option<StopReason> = None;

    for probe in &probes {
        let mut row: Vec<Option<String>> = Vec::with_capacity(resolved_classes.len());
        let mut stopped = false;
        for resolved in &resolved_classes {
            if run.bounds.is_cancelled() {
                run.stop = Some(StopReason::Cancelled);
                stop_reason = Some(StopReason::Cancelled);
                stopped = true;
                break;
            }
            if run.remaining().is_zero() {
                run.stop = Some(StopReason::Deadline);
                stop_reason = Some(StopReason::Deadline);
                stopped = true;
                break;
            }
            let surface = if probe_compatible_with_class(grammar, probe, resolved) {
                let surfaces = morpher.synthesize_resolved_stem_bounded(
                    &stem_nfd,
                    resolved.syn_fs,
                    &resolved.mpr,
                    resolved.stratum,
                    &probe.queued_rules,
                    &budget,
                );
                surfaces
                    .into_iter()
                    .next()
                    .map(|s| s.nfc().collect::<String>())
            } else {
                None
            };
            row.push(surface);
            if budget.timed_out() {
                if run.remaining().is_zero() {
                    run.stop = Some(StopReason::Deadline);
                }
                stop_reason = Some(StopReason::Deadline);
                stopped = true;
                break;
            }
            if budget.work_capped() || budget.candidate_capped() {
                stop_reason = Some(StopReason::WorkLimit);
                stopped = true;
                break;
            }
        }
        if stopped {
            break;
        }
        probe_outcomes.push(row);
    }

    if stop_reason.is_none() && (truncated_classes || truncated_probes) {
        stop_reason = Some(StopReason::WorkLimit);
    }

    let selected_indices = if resolved_classes.len() >= 2 {
        select_distinguishing_probes(&probes, &probe_outcomes, resolved_classes.len())
    } else {
        select_single_class_probes(&probes, &probe_outcomes, &choice.stem)
    };

    for probe_idx in selected_indices {
        let probe = &probes[probe_idx];
        let row = &probe_outcomes[probe_idx];
        let morphemes: Vec<String> = probe.keys.iter().map(|(k, _)| k.clone()).collect();
        let mut any_used = false;
        for (class_idx, surface_opt) in row.iter().enumerate() {
            if let Some(surface) = surface_opt {
                any_used = true;
                let id = &resolved_classes[class_idx].signature.id;
                if let Some(forms) = by_class.get_mut(id) {
                    forms.push(StemDetailForm {
                        morphemes: morphemes.clone(),
                        surface: surface.clone(),
                    });
                }
            }
        }
        if any_used {
            used_morphemes.extend(probe.keys.iter().cloned());
        }
    }

    StemChoiceDetail {
        complete: stop_reason.is_none(),
        stop_reason,
        by_class,
    }
}

fn rule_info(grammar: &Grammar, id: MRuleId) -> Option<(pg_featstruct::FsId, String, u32, u8)> {
    match &grammar.mrules[id.0 as usize] {
        MorphRuleDef::AffixProcess(rule) if !rule.is_partial() => {
            let m = &grammar.morphemes[rule.morpheme.0 as usize];
            (!m.xml_key.is_empty()).then(|| {
                (
                    rule.required_syn_fs,
                    m.xml_key.clone(),
                    rule.morpheme.0,
                    m.stratum.0,
                )
            })
        }
        MorphRuleDef::Realizational(rule) => {
            let m = &grammar.morphemes[rule.morpheme.0 as usize];
            (!m.xml_key.is_empty()).then(|| {
                (
                    rule.required_syn_fs,
                    m.xml_key.clone(),
                    rule.morpheme.0,
                    m.stratum.0,
                )
            })
        }
        _ => None,
    }
}

fn rule_priority_tier(grammar: &Grammar, id: MRuleId) -> u8 {
    match &grammar.mrules[id.0 as usize] {
        MorphRuleDef::AffixProcess(rule) => {
            if rule
                .allomorphs
                .iter()
                .any(|a| !a.required_mpr.is_empty() || !a.excluded_mpr.is_empty())
            {
                0
            } else if rule.is_template_rule {
                1
            } else {
                2
            }
        }
        MorphRuleDef::Realizational(_) => 2,
        MorphRuleDef::Compounding(_) => 3,
    }
}

fn probe_from_rules(grammar: &Grammar, rules: Vec<MRuleId>) -> Option<Probe> {
    let mut keys = Vec::with_capacity(rules.len());
    let mut min_stratum = u8::MAX;
    for &id in &rules {
        let (_, key, mid, stratum) = rule_info(grammar, id)?;
        keys.push((key, mid));
        min_stratum = min_stratum.min(stratum);
    }
    let min_stratum = if rules.is_empty() { 0 } else { min_stratum };
    let queued_rules = rules.iter().copied().rev().collect();
    Some(Probe {
        rules,
        queued_rules,
        keys,
        min_stratum,
    })
}

fn probe_compatible_with_class(
    grammar: &Grammar,
    probe: &Probe,
    resolved: &ResolvedSignature,
) -> bool {
    let Some(&first) = probe.rules.first() else {
        return true;
    };
    if resolved.stratum.0 > probe.min_stratum {
        return false;
    }
    let Some((req_fs, _, _, _)) = rule_info(grammar, first) else {
        return false;
    };
    is_unifiable(
        grammar.fs_interner.get(req_fs),
        grammar.fs_interner.get(resolved.syn_fs),
    )
}

fn build_probes(grammar: &Grammar, classes: &[&ResolvedSignature]) -> (Vec<Probe>, bool) {
    let mut probes: Vec<Probe> = Vec::new();
    let mut seen_rules: Vec<Vec<u32>> = Vec::new();
    let mut truncated = false;

    let min_class_stratum = classes.iter().map(|c| c.stratum.0).min().unwrap_or(u8::MAX);

    if classes.len() >= 2 {
        seen_rules.push(Vec::new());
        probes.push(Probe {
            rules: Vec::new(),
            queued_rules: Vec::new(),
            keys: Vec::new(),
            min_stratum: 0,
        });
    }

    // Collect compatible single-rule candidates grouped by priority tier (already in stratum/rule order).
    let mut buckets: [Vec<MRuleId>; 3] = [Vec::new(), Vec::new(), Vec::new()];
    let mut total_single = 0usize;
    for (s_idx, stratum) in grammar.strata.iter().enumerate() {
        if (s_idx as u8) < min_class_stratum {
            continue;
        }
        for &rule_id in &stratum.mrules {
            let Some((req_fs, _, _, rule_stratum)) = rule_info(grammar, rule_id) else {
                continue;
            };
            let req = grammar.fs_interner.get(req_fs);
            let compatible = classes.iter().any(|c| {
                c.stratum.0 <= rule_stratum && is_unifiable(req, grammar.fs_interner.get(c.syn_fs))
            });
            if compatible {
                let tier = (rule_priority_tier(grammar, rule_id) as usize).min(2);
                buckets[tier].push(rule_id);
                total_single += 1;
            }
        }
    }
    if total_single > MAX_SINGLE_PROBES {
        truncated = true;
    }
    let mut added_single = 0usize;
    for bucket in buckets {
        for rule_id in bucket {
            if added_single >= MAX_SINGLE_PROBES {
                break;
            }
            let seq = vec![rule_id.0];
            if !seen_rules.contains(&seq) {
                seen_rules.push(seq);
                if let Some(probe) = probe_from_rules(grammar, vec![rule_id]) {
                    probes.push(probe);
                    added_single += 1;
                }
            }
        }
    }

    // Multi-slot obligatory template probes (2..=4 non-optional slots) so template-gated classes also surface forms.
    let mut template_count = 0usize;
    for (s_idx, stratum) in grammar.strata.iter().enumerate() {
        if (s_idx as u8) < min_class_stratum {
            continue;
        }
        if template_count >= MAX_TEMPLATE_PROBES {
            break;
        }
        for &tid in &stratum.templates {
            if template_count >= MAX_TEMPLATE_PROBES {
                truncated = true;
                break;
            }
            let tmpl = &grammar.templates[tid.0 as usize];
            let tmpl_req = grammar.fs_interner.get(tmpl.required_syn_fs);
            let matching_classes: Vec<&ResolvedSignature> = classes
                .iter()
                .copied()
                .filter(|c| {
                    c.stratum.0 <= s_idx as u8
                        && is_unifiable(tmpl_req, grammar.fs_interner.get(c.syn_fs))
                })
                .collect();
            if matching_classes.is_empty() {
                continue;
            }
            let req_slots: Vec<_> = tmpl.slots.iter().filter(|slot| !slot.optional).collect();
            if !(2..=4).contains(&req_slots.len()) {
                continue;
            }
            let slot_rules: Option<Vec<Vec<MRuleId>>> = req_slots
                .iter()
                .map(|slot| {
                    let rules: Vec<MRuleId> = slot
                        .rules
                        .iter()
                        .copied()
                        .filter(|&rid| {
                            rule_info(grammar, rid).is_some_and(|(req_fs, _, _, _)| {
                                let req = grammar.fs_interner.get(req_fs);
                                matching_classes
                                    .iter()
                                    .any(|c| is_unifiable(req, grammar.fs_interner.get(c.syn_fs)))
                            })
                        })
                        .collect();
                    (!rules.is_empty()).then_some(rules)
                })
                .collect();
            let Some(slot_rules) = slot_rules else {
                continue;
            };
            let defaults: Vec<MRuleId> = slot_rules.iter().map(|r| r[0]).collect();
            for (slot_pos, rules) in slot_rules.iter().enumerate() {
                for &rid in rules.iter().take(6) {
                    if template_count >= MAX_TEMPLATE_PROBES {
                        truncated = true;
                        break;
                    }
                    let mut combo = defaults.clone();
                    combo[slot_pos] = rid;
                    let key: Vec<u32> = combo.iter().map(|id| id.0).collect();
                    if !seen_rules.contains(&key) {
                        seen_rules.push(key);
                        if let Some(probe) = probe_from_rules(grammar, combo) {
                            probes.push(probe);
                            template_count += 1;
                        }
                    }
                }
            }
        }
    }

    if probes.len() > MAX_PROBES_PER_CHOICE {
        truncated = true;
        probes.truncate(MAX_PROBES_PER_CHOICE);
    }
    (probes, truncated)
}

fn select_distinguishing_probes(
    probes: &[Probe],
    outcomes: &[Vec<Option<String>>],
    _class_count: usize,
) -> Vec<usize> {
    let mut candidates: Vec<usize> = outcomes
        .iter()
        .enumerate()
        .filter(|(_, row)| row_differs(row))
        .map(|(idx, _)| idx)
        .collect();
    if candidates.is_empty() {
        return Vec::new();
    }

    let mut selected = Vec::new();
    let mut separated = [0u16; MAX_DETAIL_CLASSES_PER_CHOICE];
    let mut covered_mask = 0u16;

    while selected.len() < MAX_DISTINGUISHING_FORMS && !candidates.is_empty() {
        let mut best_pos = 0usize;
        let mut best_score = (0usize, 0usize, 0u8, 0usize, isize::MIN);
        for (pos, &probe_idx) in candidates.iter().enumerate() {
            let row = &outcomes[probe_idx];
            let new_pairs = newly_separated_count(row, &separated);
            let mut new_covered = 0usize;
            let mut surface_count = 0usize;
            let mut first_surface: Option<&str> = None;
            let mut has_contrast = 0u8;
            for (c_idx, s) in row.iter().enumerate() {
                if let Some(surf) = s.as_deref() {
                    surface_count += 1;
                    if (covered_mask & (1u16 << c_idx)) == 0 {
                        new_covered += 1;
                    }
                    match first_surface {
                        None => first_surface = Some(surf),
                        Some(f) if f != surf => has_contrast = 1,
                        _ => {}
                    }
                }
            }
            let rule_penalty = -(probes[probe_idx].rules.len() as isize);
            let score = (
                new_pairs,
                new_covered,
                has_contrast,
                surface_count,
                rule_penalty,
            );
            if pos == 0 || score > best_score {
                best_score = score;
                best_pos = pos;
            }
        }
        let chosen = candidates.remove(best_pos);
        let row = &outcomes[chosen];
        for i in 0..row.len() {
            if row[i].is_some() {
                covered_mask |= 1u16 << i;
            }
            for j in (i + 1)..row.len() {
                if row[i] != row[j] {
                    separated[i] |= 1u16 << j;
                }
            }
        }
        selected.push(chosen);
    }
    selected
}

fn row_differs(row: &[Option<String>]) -> bool {
    row.len() >= 2 && row.windows(2).any(|w| w[0] != w[1])
}

fn newly_separated_count(
    row: &[Option<String>],
    already: &[u16; MAX_DETAIL_CLASSES_PER_CHOICE],
) -> usize {
    let mut count = 0usize;
    for i in 0..row.len() {
        for j in (i + 1)..row.len() {
            if (already[i] & (1u16 << j)) == 0 && row[i] != row[j] {
                count += 1;
            }
        }
    }
    count
}

fn select_single_class_probes(
    probes: &[Probe],
    outcomes: &[Vec<Option<String>>],
    stem: &str,
) -> Vec<usize> {
    let mut selected = Vec::with_capacity(MAX_SINGLE_CLASS_FORMS);
    for _ in 0..MAX_SINGLE_CLASS_FORMS {
        let mut best: Option<(u8, usize, usize)> = None;
        for (idx, row) in outcomes.iter().enumerate() {
            if probes[idx].rules.is_empty() || selected.contains(&idx) {
                continue;
            }
            let Some(surface) = row.first().and_then(Option::as_deref) else {
                continue;
            };
            let differs = u8::from(surface != stem);
            let len = probes[idx].rules.len();
            let better = match best {
                None => true,
                Some((b_diff, b_len, _)) => {
                    (differs, usize::MAX - len) > (b_diff, usize::MAX - b_len)
                }
            };
            if better {
                best = Some((differs, len, idx));
            }
        }
        match best {
            Some((_, _, idx)) => selected.push(idx),
            None => break,
        }
    }
    selected
}
