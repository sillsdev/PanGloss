//! Which roots can head a compounding rule (#832): one closure, used by the query's `Lex` restriction
//! and by the refusal that guards it.
//!
//! In synthesis a head starts as its root entry's syntactic feature structure `f` and then passes
//! through rules: an affix rule or a realizational rule with requirement `req` and output `out`
//! (`real_fs` for a realizational rule) takes `f` to `priority_union(unify(req, f), out)` when
//! `is_unifiable(req, f)`; a compounding rule does the same with its head requirement and `out`
//! (`synth_syn_fs`; HC `SynthesisAffixProcessRule`, `SynthesisCompoundingRule`,
//! `SynthesisRealizationalAffixProcessRule`). `F(e)` is every `f` reachable from `e`, ignoring order,
//! strata, application counts and MPR (a superset). Rule `r` is in `sig(e)` when some `f` in `F(e)`
//! unifies with `r`'s head requirement, so every derivation HC makes with head root `e` and compound `r`
//! has `r` in `sig(e)`.
//!
//! Every structure is projected onto the features some requirement names (`is_unifiable(req, f)` reads
//! only those paths, and `unify` and `priority_union` commute with the projection), so the inflection
//! features that slot affixes write do not multiply the states. A start whose closure passes
//! [`CLOSURE_CAP`] states falls back to "every rule" and is counted in [`HeadClasses::cap_fallbacks`].

use std::collections::{BTreeSet, HashMap, HashSet};

use pg_featstruct::{
    is_unifiable, priority_union, unify, FeatId, FeatureStruct, FeatureStructBuilder, FeatureValue,
};
use pg_grammar::model::{Grammar, MorphRuleDef};

/// Most feature structures one start may reach before the closure gives up and admits every rule.
pub const CLOSURE_CAP: usize = 4096;

fn mention(fs: &FeatureStruct, out: &mut BTreeSet<FeatId>) {
    for (f, v) in fs.entries() {
        out.insert(*f);
        if let FeatureValue::Complex(inner) = v {
            mention(inner, out);
        }
    }
}

fn project(fs: &FeatureStruct, keep: &BTreeSet<FeatId>) -> FeatureStruct {
    let mut b = FeatureStructBuilder::new();
    for (f, v) in fs.entries() {
        if !keep.contains(f) {
            continue;
        }
        match v {
            FeatureValue::Symbolic(_) => b.add(*f, v.clone()),
            FeatureValue::Complex(inner) => b.add(*f, FeatureValue::Complex(project(inner, keep))),
        };
    }
    b.build()
}

/// The compounding rules each root can head.
#[derive(Clone, Debug)]
pub struct HeadClasses {
    /// Every compounding rule of the grammar, by `mrules` index.
    all: BTreeSet<u32>,
    /// Class of each entry.
    entry_class: Vec<usize>,
    /// The rules each class can head.
    classes: Vec<BTreeSet<u32>>,
    cap_fallbacks: usize,
}

impl HeadClasses {
    pub fn build(g: &Grammar) -> Self {
        Self::build_capped(g, CLOSURE_CAP)
    }

    /// [`HeadClasses::build`] with a given closure cap (tests lower it).
    pub fn build_capped(g: &Grammar, cap: usize) -> Self {
        let mut gates: BTreeSet<FeatId> = BTreeSet::new();
        for r in &g.mrules {
            match r {
                MorphRuleDef::AffixProcess(a) => {
                    mention(g.fs_interner.get(a.required_syn_fs), &mut gates)
                }
                MorphRuleDef::Realizational(a) => {
                    mention(g.fs_interner.get(a.required_syn_fs), &mut gates)
                }
                MorphRuleDef::Compounding(c) => {
                    mention(g.fs_interner.get(c.head_required_syn_fs), &mut gates)
                }
            }
        }
        let proj = |id| project(g.fs_interner.get(id), &gates);
        let mut steps: Vec<(FeatureStruct, FeatureStruct)> = Vec::new();
        let mut heads: Vec<(u32, FeatureStruct)> = Vec::new();
        let mut all = BTreeSet::new();
        for (i, r) in g.mrules.iter().enumerate() {
            match r {
                MorphRuleDef::AffixProcess(a) => {
                    steps.push((proj(a.required_syn_fs), proj(a.out_syn_fs)));
                }
                MorphRuleDef::Realizational(a) => {
                    steps.push((proj(a.required_syn_fs), proj(a.real_fs)));
                }
                MorphRuleDef::Compounding(c) => {
                    let req = proj(c.head_required_syn_fs);
                    steps.push((req.clone(), proj(c.out_syn_fs)));
                    heads.push((i as u32, req));
                    all.insert(i as u32);
                }
            }
        }
        let mut by_start: HashMap<FeatureStruct, usize> = HashMap::new();
        let mut by_rules: HashMap<BTreeSet<u32>, usize> = HashMap::new();
        let mut classes: Vec<BTreeSet<u32>> = Vec::new();
        let mut entry_class = Vec::with_capacity(g.entries.len());
        let mut cap_fallbacks = 0;
        for e in &g.entries {
            let start = proj(e.syn_fs);
            let class = match by_start.get(&start) {
                Some(&c) => c,
                None => {
                    let (rules, capped) = closure(&start, &steps, &heads, &all, cap);
                    cap_fallbacks += usize::from(capped);
                    let c = *by_rules.entry(rules).or_insert_with_key(|rules| {
                        classes.push(rules.clone());
                        classes.len() - 1
                    });
                    by_start.insert(start, c);
                    c
                }
            };
            entry_class.push(class);
        }
        HeadClasses {
            all,
            entry_class,
            classes,
            cap_fallbacks,
        }
    }

    /// Whether some root cannot head some compounding rule: the restriction then removes roots.
    pub fn excludes_roots(&self) -> bool {
        self.classes.iter().any(|c| *c != self.all) && !self.entry_class.is_empty()
    }

    /// Starts whose closure passed the cap and admit every rule.
    pub fn cap_fallbacks(&self) -> usize {
        self.cap_fallbacks
    }

    /// The roots that can head at least one of `rules`, or `None` when that is every root.
    pub fn keep(&self, rules: &[u32]) -> Option<Vec<bool>> {
        let keep: Vec<bool> = self
            .entry_class
            .iter()
            .map(|&c| rules.iter().any(|r| self.classes[c].contains(r)))
            .collect();
        keep.iter().any(|k| !k).then_some(keep)
    }
}

/// The rules some feature structure reachable from `start` satisfies the head requirement of, and whether the cap was hit.
fn closure(
    start: &FeatureStruct,
    steps: &[(FeatureStruct, FeatureStruct)],
    heads: &[(u32, FeatureStruct)],
    all: &BTreeSet<u32>,
    cap: usize,
) -> (BTreeSet<u32>, bool) {
    let mut seen: HashSet<FeatureStruct> = HashSet::new();
    seen.insert(start.clone());
    let mut todo = vec![start.clone()];
    let mut rules = BTreeSet::new();
    while let Some(f) = todo.pop() {
        for (id, req) in heads {
            if is_unifiable(req, &f) {
                rules.insert(*id);
            }
        }
        if rules.len() == all.len() {
            break;
        }
        for (req, out) in steps {
            if !is_unifiable(req, &f) {
                continue;
            }
            let Some(u) = unify(req, &f) else { continue };
            let next = priority_union(&u, out);
            if seen.len() >= cap {
                return (all.clone(), true);
            }
            if seen.insert(next.clone()) {
                todo.push(next);
            }
        }
    }
    (rules, false)
}

/// Which affix templates some root can ever open (#1083): `result.0[t]` is false only when no feature structure reachable from any entry unifies with template `t`'s required structure, so HC never applies `t` (`SynthesisAffixTemplatesRule.cs:94`). The closure is the head-class one (every affix, realizational and compounding rule as a step, every entry a start, order and counts ignored, so a stem-swap relative is a start too). `.1` counts starts whose closure passed [`CLOSURE_CAP`] and keep every template.
pub fn reachable_templates(g: &Grammar) -> (Vec<bool>, usize) {
    let n = g.templates.len();
    if n == 0 {
        return (Vec::new(), 0);
    }
    let mut gates: BTreeSet<FeatId> = BTreeSet::new();
    for r in &g.mrules {
        match r {
            MorphRuleDef::AffixProcess(a) => {
                mention(g.fs_interner.get(a.required_syn_fs), &mut gates)
            }
            MorphRuleDef::Realizational(a) => {
                mention(g.fs_interner.get(a.required_syn_fs), &mut gates)
            }
            MorphRuleDef::Compounding(c) => {
                mention(g.fs_interner.get(c.head_required_syn_fs), &mut gates)
            }
        }
    }
    for t in &g.templates {
        mention(g.fs_interner.get(t.required_syn_fs), &mut gates);
    }
    let proj = |id| project(g.fs_interner.get(id), &gates);
    let mut steps: Vec<(FeatureStruct, FeatureStruct)> = Vec::new();
    for r in &g.mrules {
        match r {
            MorphRuleDef::AffixProcess(a) => {
                steps.push((proj(a.required_syn_fs), proj(a.out_syn_fs)));
            }
            MorphRuleDef::Realizational(a) => {
                steps.push((proj(a.required_syn_fs), proj(a.real_fs)));
            }
            MorphRuleDef::Compounding(c) => {
                steps.push((proj(c.head_required_syn_fs), proj(c.out_syn_fs)));
            }
        }
    }
    let heads: Vec<(u32, FeatureStruct)> = g
        .templates
        .iter()
        .enumerate()
        .map(|(i, t)| (i as u32, proj(t.required_syn_fs)))
        .collect();
    let all: BTreeSet<u32> = (0..n as u32).collect();
    let mut seen_starts: HashSet<FeatureStruct> = HashSet::new();
    let mut open = vec![false; n];
    let mut capped = 0;
    for e in &g.entries {
        let start = proj(e.syn_fs);
        if !seen_starts.insert(start.clone()) {
            continue;
        }
        let (reached, was_capped) = closure(&start, &steps, &heads, &all, CLOSURE_CAP);
        capped += usize::from(was_capped);
        for t in reached {
            open[t as usize] = true;
        }
    }
    (open, capped)
}

/// The cascade's layers with `Lex` replaced by one holding only the roots `keep` marks. `None` when it
/// cannot be built within the default budget: the caller then runs the full stack, which is wider.
pub fn restricted_layers(
    g: &Grammar,
    layers: &[pg_cascade::NfaLayer],
    keep: &[bool],
) -> Option<Vec<pg_cascade::NfaLayer>> {
    let universe = layers.first()?.universe();
    let mut meter = pg_cascade::BuildMeter::default_limits();
    let lex = super::lex::build_lex_of(g, universe, Some(keep), &mut meter).ok()?;
    let mut stack = layers.to_vec();
    stack[0] = lex.layer;
    Some(stack)
}
