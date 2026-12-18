//! Reachability marks (`Direct(target) ∪ EnteringRules(target)`) for `template`, `slot`, and `category` queries.

use std::collections::{BTreeSet, HashSet};

use pg_featstruct::{
    is_unifiable, priority_union, unify, FeatureStruct, FeatureStructBuilder, FeatureValue, FsId,
    SymbolBits,
};
use pg_grammar::model::{Grammar, MorphRuleDef, PhonRuleDef, SynFeatureKind, TemplateId};

use super::super::head_class::{mention, project, CLOSURE_CAP};

/// Indices in `g.templates` whose `source_guid` equals `id`.
pub(super) fn template_matches(g: &Grammar, id: &str) -> Vec<usize> {
    g.templates
        .iter()
        .enumerate()
        .filter(|(_, t)| t.source_guid.as_deref() == Some(id))
        .map(|(i, _)| i)
        .collect()
}

/// Distinct template indices hosting a slot with `source_guid == id`, and the matched slot count.
pub(super) fn slot_matches(g: &Grammar, id: &str) -> (Vec<usize>, usize) {
    let mut templates = Vec::new();
    let mut matched = 0usize;
    for (ti, t) in g.templates.iter().enumerate() {
        let count = t
            .slots
            .iter()
            .filter(|s| s.source_guid.as_deref() == Some(id))
            .count();
        if count > 0 {
            templates.push(ti);
            matched += count;
        }
    }
    (templates, matched)
}

/// The POS bitmask (including all descendant sub-POSes) and matched symbol count for `id`.
pub(super) fn pos_bits(g: &Grammar, id: &str) -> Option<(SymbolBits, usize)> {
    let pos_info = g.syn_features.pos_info();
    let mut matched = 0usize;
    let mut bits = BTreeSet::new();
    for info in pos_info {
        if info.guid.as_deref() == Some(id) || info.id == id {
            matched += 1;
            bits.insert(info.bit);
        }
    }
    if matched > 0 {
        loop {
            let before = bits.len();
            for info in pos_info {
                if info.parent_bit.is_some_and(|pb| bits.contains(&pb)) {
                    bits.insert(info.bit);
                }
            }
            if bits.len() == before {
                break;
            }
        }
        return Some((bits_from_indices(&bits), matched));
    }

    // Fallback if symbols were appended directly to `syn_features.features[pos]` without `pos_info`.
    let pos_feat = g.syn_features.features.get(g.syn_features.pos.0 as usize)?;
    if let SynFeatureKind::Symbolic { symbols, .. } = &pos_feat.kind {
        for (idx, (sym_id, _)) in symbols.iter().enumerate() {
            if sym_id == id {
                matched += 1;
                bits.insert(idx as u32);
            }
        }
    }
    (matched > 0).then(|| (bits_from_indices(&bits), matched))
}

pub(super) fn pos_matches(g: &Grammar, id: &str) -> usize {
    pos_bits(g, id).map_or(0, |(_, matched)| matched)
}

fn bits_from_indices(indices: &BTreeSet<u32>) -> SymbolBits {
    let mut mask = 0u64;
    for &b in indices {
        if b < 64 {
            mask |= 1u64 << b;
        }
    }
    SymbolBits(mask)
}

/// Resolves a list of template indices to `(entries, rules)` via `Direct(t) ∪ EnteringRules(t)`.
pub(super) fn resolve_templates(g: &Grammar, template_indices: &[usize]) -> (Vec<u32>, Vec<u32>) {
    resolve_templates_capped(g, template_indices, CLOSURE_CAP)
}

pub(super) fn resolve_templates_capped(
    g: &Grammar,
    template_indices: &[usize],
    cap: usize,
) -> (Vec<u32>, Vec<u32>) {
    let mut entries = BTreeSet::new();
    let mut rules = BTreeSet::new();
    for &ti in template_indices {
        let Some(max_si) = g
            .strata
            .iter()
            .enumerate()
            .filter(|(_, s)| s.templates.contains(&TemplateId(ti as u32)))
            .map(|(si, _)| si)
            .max()
        else {
            continue;
        };
        let target = g.fs_interner.get(g.templates[ti].required_syn_fs);
        let (e, r, _) = reach_target_capped(g, max_si, target, cap);
        entries.extend(e);
        rules.extend(r);
    }
    (entries.into_iter().collect(), rules.into_iter().collect())
}

/// Resolves a POS bitmask (self + descendants) to `(entries, rules, phons)`.
pub(super) fn resolve_category(
    g: &Grammar,
    pos_bits: SymbolBits,
) -> (Vec<u32>, Vec<u32>, Vec<u32>) {
    resolve_category_capped(g, pos_bits, CLOSURE_CAP)
}

pub(super) fn resolve_category_capped(
    g: &Grammar,
    pos_bits: SymbolBits,
    cap: usize,
) -> (Vec<u32>, Vec<u32>, Vec<u32>) {
    let mut b = FeatureStructBuilder::new();
    b.add(g.syn_features.pos, FeatureValue::Symbolic(pos_bits));
    let target = b.build();

    let (entries, mut rules, _) = if g.strata.is_empty() {
        (BTreeSet::new(), BTreeSet::new(), false)
    } else {
        reach_target_capped(g, g.strata.len() - 1, &target, cap)
    };

    // Mark rules whose own requirement only admits this category (catches `StemWithoutCategory` and category deletion without widening to ancestors).
    for (ri, r) in g.mrules.iter().enumerate() {
        let hit = match r {
            MorphRuleDef::AffixProcess(a) => {
                pos_subset_of(g, g.fs_interner.get(a.required_syn_fs), pos_bits)
                    || a.allomorphs
                        .iter()
                        .any(|x| pos_subset_of(g, g.fs_interner.get(x.required_syn_fs), pos_bits))
                    || a.required_stem_name.is_some_and(|sn| {
                        g.stem_names[sn.0 as usize]
                            .regions
                            .iter()
                            .any(|&reg| pos_subset_of(g, g.fs_interner.get(reg), pos_bits))
                    })
            }
            MorphRuleDef::Realizational(a) => {
                pos_subset_of(g, g.fs_interner.get(a.required_syn_fs), pos_bits)
                    || a.allomorphs
                        .iter()
                        .any(|x| pos_subset_of(g, g.fs_interner.get(x.required_syn_fs), pos_bits))
            }
            MorphRuleDef::Compounding(c) => {
                pos_subset_of(g, g.fs_interner.get(c.head_required_syn_fs), pos_bits)
                    || pos_subset_of(g, g.fs_interner.get(c.non_head_required_syn_fs), pos_bits)
            }
        };
        if hit {
            rules.insert(ri as u32);
        }
    }

    let mut phons = BTreeSet::new();
    for (pi, pr) in g.prules.iter().enumerate() {
        if let PhonRuleDef::Rewrite(rw) = pr {
            if rw.subrules.iter().any(|s| {
                s.required_pos
                    .is_some_and(|bits| bits.0 != 0 && (bits.0 & !pos_bits.0) == 0)
            }) {
                phons.insert(pi as u32);
            }
        }
    }

    (
        entries.into_iter().collect(),
        rules.into_iter().collect(),
        phons.into_iter().collect(),
    )
}

fn pos_subset_of(g: &Grammar, fs: &FeatureStruct, pos_bits: SymbolBits) -> bool {
    match fs.get(g.syn_features.pos) {
        Some(FeatureValue::Symbolic(bits)) => bits.0 != 0 && (bits.0 & !pos_bits.0) == 0,
        _ => false,
    }
}

fn rule_syn_fs(r: &MorphRuleDef) -> (FsId, FsId) {
    match r {
        MorphRuleDef::AffixProcess(a) => (a.required_syn_fs, a.out_syn_fs),
        MorphRuleDef::Realizational(a) => (a.required_syn_fs, a.real_fs),
        MorphRuleDef::Compounding(c) => (c.head_required_syn_fs, c.out_syn_fs),
    }
}

/// Computes `Direct(target) ∪ EnteringRules(target)` up through stratum `max_si`.
pub(super) fn reach_target_capped(
    g: &Grammar,
    max_si: usize,
    target: &FeatureStruct,
    cap: usize,
) -> (BTreeSet<u32>, BTreeSet<u32>, bool) {
    let mut eligible_entry = vec![false; g.entries.len()];
    for (ei, e) in g.entries.iter().enumerate() {
        if (g.morphemes[e.morpheme.0 as usize].stratum.0 as usize) <= max_si {
            eligible_entry[ei] = true;
        }
    }
    for sd in &g.strata[..=max_si] {
        for &eid in &sd.entries {
            if let Some(slot) = eligible_entry.get_mut(eid.0 as usize) {
                *slot = true;
            }
        }
    }

    let mut eligible_rules = BTreeSet::new();
    for sd in &g.strata[..=max_si] {
        for &rid in &sd.mrules {
            eligible_rules.insert(rid.0);
        }
        for &tid in &sd.templates {
            for slot in &g.templates[tid.0 as usize].slots {
                for &rid in &slot.rules {
                    eligible_rules.insert(rid.0);
                }
            }
        }
    }

    let mut gates = BTreeSet::new();
    mention(target, &mut gates);
    for &ri in &eligible_rules {
        let (req_id, _) = rule_syn_fs(&g.mrules[ri as usize]);
        mention(g.fs_interner.get(req_id), &mut gates);
    }

    let proj = |id| project(g.fs_interner.get(id), &gates);
    let mut steps: Vec<(u32, FeatureStruct, FeatureStruct)> = Vec::new();
    for &ri in &eligible_rules {
        let (req_id, out_id) = rule_syn_fs(&g.mrules[ri as usize]);
        let req = proj(req_id);
        let out = proj(out_id);
        if !req.is_empty() || !out.is_empty() {
            steps.push((ri, req, out));
        }
    }

    let mut direct = BTreeSet::new();
    let mut seen: HashSet<FeatureStruct> = HashSet::new();
    let mut todo: Vec<FeatureStruct> = Vec::new();
    for (ei, e) in g.entries.iter().enumerate() {
        if !eligible_entry[ei] {
            continue;
        }
        let fs = g.fs_interner.get(e.syn_fs);
        if is_unifiable(target, fs) {
            direct.insert(ei as u32);
        }
        let start = project(fs, &gates);
        if seen.insert(start.clone()) {
            todo.push(start);
        }
    }

    let mut entering = BTreeSet::new();
    if seen.len() > cap {
        fallback_entering(target, &steps, &mut entering);
        return (direct, entering, true);
    }

    while let Some(f) = todo.pop() {
        let f_in_target = is_unifiable(target, &f);
        for (ri, req, out) in &steps {
            if !is_unifiable(req, &f) {
                continue;
            }
            let Some(u) = unify(req, &f) else {
                continue;
            };
            let next = priority_union(&u, out);
            if !f_in_target && is_unifiable(target, &next) {
                entering.insert(*ri);
            }
            if !seen.contains(&next) {
                if seen.len() >= cap {
                    fallback_entering(target, &steps, &mut entering);
                    return (direct, entering, true);
                }
                seen.insert(next.clone());
                todo.push(next);
            }
        }
    }

    (direct, entering, false)
}

/// Sound fallback when the closure hits `cap`: mark every rule whose `out` writes a unifiable value on a path of `target`.
fn fallback_entering(
    target: &FeatureStruct,
    steps: &[(u32, FeatureStruct, FeatureStruct)],
    entering: &mut BTreeSet<u32>,
) {
    for (ri, _, out) in steps {
        if overwrites_any_target_path(target, out) && is_unifiable(target, out) {
            entering.insert(*ri);
        }
    }
}

fn overwrites_any_target_path(target: &FeatureStruct, out: &FeatureStruct) -> bool {
    for (f, tv) in target.entries() {
        let Some(ov) = out.get(*f) else {
            continue;
        };
        match (tv, ov) {
            (FeatureValue::Complex(tc), FeatureValue::Complex(oc)) => {
                if overwrites_any_target_path(tc, oc) {
                    return true;
                }
            }
            _ => return true,
        }
    }
    false
}
