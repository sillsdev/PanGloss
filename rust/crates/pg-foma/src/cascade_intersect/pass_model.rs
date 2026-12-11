//! The feature-structure states between template passes (the pass zone's `PassModel`).
//!
//! HermitCrab opens a template only when the stem's syntactic feature structure unifies with the template's
//! requirement, and each rule takes `f` to `priority_union(unify(req, f), out)` when `is_unifiable(req, f)`
//! (`SynthesisAffixTemplatesRule`, `SynthesisAffixProcessRule`). The model is the closure of those steps over the
//! structures the roots start with, projected onto the features some requirement names (as [`super::head_class`]),
//! ignoring order, counts and every other condition, so it only ever has more moves than HermitCrab.

use std::collections::{BTreeSet, HashMap};

use pg_featstruct::{is_unifiable, priority_union, unify, FeatureStruct};
use pg_grammar::model::{Grammar, MRuleId, MorphRuleDef};

use super::head_class::{mention, project};
use super::zone::{PassModel, PassTemplate};

/// Most feature structures the closure may hold before the model falls back to one state.
pub const MODEL_STATE_CAP: usize = 256;

/// Why a model is one state when feature structures could have been tracked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlatReason {
    /// The closure passed [`MODEL_STATE_CAP`] structures.
    StateCap,
    /// A lexical family has two entries: `ChooseInflectionalStem` may swap the stem for a sibling mid-derivation.
    Families,
}

/// The model, and why it tracks nothing when it does not.
pub struct Modelled {
    pub model: PassModel,
    pub flat: Option<FlatReason>,
}

type Step = (FeatureStruct, FeatureStruct);

fn step_of(g: &Grammar, id: MRuleId, keep: &BTreeSet<pg_featstruct::FeatId>) -> Step {
    let proj = |fs| project(g.fs_interner.get(fs), keep);
    match &g.mrules[id.0 as usize] {
        MorphRuleDef::AffixProcess(a) => (proj(a.required_syn_fs), proj(a.out_syn_fs)),
        MorphRuleDef::Realizational(a) => (proj(a.required_syn_fs), proj(a.real_fs)),
        MorphRuleDef::Compounding(c) => (proj(c.head_required_syn_fs), proj(c.out_syn_fs)),
    }
}

fn apply(step: &Step, f: &FeatureStruct) -> Option<FeatureStruct> {
    if !is_unifiable(&step.0, f) {
        return None;
    }
    let u = unify(&step.0, f)?;
    Some(priority_union(&u, &step.1))
}

/// The model of stratum `si`: pool rules `pool`, templates `templates` (each with its grammar index).
pub fn pass_model(
    g: &Grammar,
    si: usize,
    pool: &[MRuleId],
    templates: &[(PassTemplate, usize)],
    required: bool,
) -> Modelled {
    let flat = |reason| Modelled {
        model: PassModel::flat(pool.len(), templates.len(), required),
        flat: Some(reason),
    };
    if g.families.iter().any(|f| f.entries.len() > 1) {
        return flat(FlatReason::Families);
    }
    let mut keep = BTreeSet::new();
    for r in &g.mrules {
        let req = match r {
            MorphRuleDef::AffixProcess(a) => a.required_syn_fs,
            MorphRuleDef::Realizational(a) => a.required_syn_fs,
            MorphRuleDef::Compounding(c) => c.head_required_syn_fs,
        };
        mention(g.fs_interner.get(req), &mut keep);
    }
    for t in &g.templates {
        mention(g.fs_interner.get(t.required_syn_fs), &mut keep);
    }
    let proj = |fs| project(g.fs_interner.get(fs), &keep);
    let pool_steps: Vec<Step> = pool.iter().map(|&id| step_of(g, id, &keep)).collect();
    let tmpl_req: Vec<FeatureStruct> = templates
        .iter()
        .map(|(_, tid)| proj(g.templates[*tid].required_syn_fs))
        .collect();
    let slot_steps: Vec<Vec<Vec<Step>>> = templates
        .iter()
        .map(|(_, tid)| {
            g.templates[*tid]
                .slots
                .iter()
                .map(|s| s.rules.iter().map(|&id| step_of(g, id, &keep)).collect())
                .collect()
        })
        .collect();
    let mut index: HashMap<FeatureStruct, usize> = HashMap::new();
    let mut list: Vec<FeatureStruct> = Vec::new();
    let intern = |f: FeatureStruct, list: &mut Vec<FeatureStruct>, index: &mut HashMap<_, _>| {
        *index.entry(f.clone()).or_insert_with(|| {
            list.push(f);
            list.len() - 1
        })
    };
    let mut starts: Vec<usize> = Vec::new();
    for e in &g.entries {
        let i = intern(proj(e.syn_fs), &mut list, &mut index);
        if !starts.contains(&i) {
            starts.push(i);
        }
    }
    // A word reaches this stratum having passed every rule and template of the strata before it, in any order.
    let earlier: Vec<Step> = g.strata[..si]
        .iter()
        .flat_map(|s| {
            s.mrules
                .iter()
                .copied()
                .chain(s.templates.iter().flat_map(|&t| {
                    g.templates[t.0 as usize]
                        .slots
                        .iter()
                        .flat_map(|sl| sl.rules.iter().copied())
                }))
        })
        .map(|id| step_of(g, id, &keep))
        .collect();
    if !earlier.is_empty() {
        let mut at = 0;
        let mut seeds = list.clone();
        while at < seeds.len() {
            if seeds.len() > MODEL_STATE_CAP {
                return flat(FlatReason::StateCap);
            }
            let f = seeds[at].clone();
            for st in &earlier {
                if let Some(n) = apply(st, &f) {
                    if !seeds.contains(&n) {
                        seeds.push(n);
                    }
                }
            }
            at += 1;
        }
        for f in seeds {
            let i = intern(f, &mut list, &mut index);
            if !starts.contains(&i) {
                starts.push(i);
            }
        }
    }
    let mut pool_edges: Vec<Vec<(usize, usize)>> = vec![Vec::new(); pool.len()];
    let mut open: Vec<Vec<usize>> = vec![Vec::new(); templates.len()];
    let mut exit: Vec<Vec<usize>> = vec![Vec::new(); templates.len()];
    let mut at = 0;
    while at < list.len() {
        if list.len() > MODEL_STATE_CAP {
            return flat(FlatReason::StateCap);
        }
        let f = list[at].clone();
        for (pi, st) in pool_steps.iter().enumerate() {
            if let Some(n) = apply(st, &f) {
                let ni = intern(n, &mut list, &mut index);
                pool_edges[pi].push((at, ni));
            }
        }
        for ti in 0..templates.len() {
            if !is_unifiable(&tmpl_req[ti], &f) {
                continue;
            }
            open[ti].push(at);
            let mut frontier = vec![f.clone()];
            for slot in &slot_steps[ti] {
                let mut next = frontier.clone();
                for fs in &frontier {
                    for st in slot {
                        if let Some(n) = apply(st, fs) {
                            if !next.contains(&n) {
                                next.push(n);
                            }
                        }
                    }
                }
                frontier = next;
            }
            for fs in frontier {
                let ni = intern(fs, &mut list, &mut index);
                if !exit[ti].contains(&ni) {
                    exit[ti].push(ni);
                }
            }
        }
        at += 1;
    }
    #[cfg(test)]
    match super::zone::PASS_FAULT.with(|c| c.get()) {
        Some(super::zone::PassFault::ModelOpensEverywhere) => {
            open.iter_mut().for_each(|o| *o = (0..list.len()).collect());
        }
        Some(super::zone::PassFault::ModelNoExit) => exit.iter_mut().for_each(Vec::clear),
        _ => {}
    }
    Modelled {
        model: PassModel {
            states: list.len(),
            starts,
            pool_edges,
            open,
            exit,
            required,
        },
        flat: None,
    }
}
