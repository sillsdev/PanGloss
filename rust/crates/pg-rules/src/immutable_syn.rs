//! Immutable syntactic feature paths and projected `AffixAllomorphDef::required_syn_fs` gates.
//!
//! A syntactic feature path is immutable when no morphological rule's `required_syn_fs`,
//! `out_syn_fs`, `real_fs`, or `head_required_syn_fs` touches it, and no stem family's entries
//! disagree on it. Because synthesis cannot add, narrow, overwrite, or remove such a path, the
//! final validity check `subsumes(allo.required_syn_fs, &word.syn_fs)` can succeed only if the
//! root's own `syn_fs` is subsumed by the immutable projection of `allo.required_syn_fs`.

use pg_featstruct::{FeatId, FeatureStruct};
use pg_grammar_model::model::{AllomorphId, AllomorphOwner, Grammar, MRuleId, MorphRuleDef};

use crate::grammar_facts::GrammarFacts;

/// Precomputed immutable projections of affix allomorph `required_syn_fs` constraints.
#[derive(Default)]
pub struct ImmutableSyn {
    /// Indexed by `MRuleId.0`: generalized immutable constraint common to every allomorph of an affix-process rule.
    rule_req: Vec<FeatureStruct>,
    /// Indexed by `AllomorphId.0`: immutable constraint on each affix-process allomorph (empty for roots and realizational allomorphs).
    allo_req: Vec<FeatureStruct>,
    /// True when at least one affix-process allomorph carries a non-empty immutable constraint.
    has_any_allo_req: bool,
}

impl ImmutableSyn {
    /// Project affix allomorph `required_syn_fs` constraints using mutable paths from `facts`.
    pub(crate) fn build_from_facts(g: &Grammar, facts: &GrammarFacts) -> Self {
        let mutable = facts.mutable_syn_paths();
        let mut allo_req = vec![FeatureStruct::EMPTY; g.allomorph_owners.len()];
        let mut has_any_allo_req = false;
        for (idx, owner) in g.allomorph_owners.iter().enumerate() {
            if let AllomorphOwner::Affix(mr, allo_idx) = *owner {
                if let Some(MorphRuleDef::AffixProcess(def)) = g.mrules.get(mr.0 as usize) {
                    let req = g
                        .fs_interner
                        .get(def.allomorphs[allo_idx as usize].required_syn_fs);
                    let projected = mutable.project_immutable(req);
                    if !projected.is_empty() {
                        has_any_allo_req = true;
                        allo_req[idx] = projected;
                    }
                }
            }
        }

        let mask_of = |f: FeatId| {
            g.syn_features
                .features
                .get(f.0 as usize)
                .map_or(u64::MAX, |_| g.syn_features.mask(f))
        };
        let rule_req = g
            .mrules
            .iter()
            .map(|rule| {
                let MorphRuleDef::AffixProcess(def) = rule else {
                    return FeatureStruct::EMPTY;
                };
                let Some((first, rest)) = def.allomorphs.split_first() else {
                    return FeatureStruct::EMPTY;
                };
                let mut acc = allo_req
                    .get(first.id.0 as usize)
                    .cloned()
                    .unwrap_or(FeatureStruct::EMPTY);
                for allo in rest {
                    if acc.is_empty() {
                        break;
                    }
                    let next = allo_req
                        .get(allo.id.0 as usize)
                        .map_or(&FeatureStruct::EMPTY, |fs| fs);
                    if next.is_empty() {
                        return FeatureStruct::EMPTY;
                    }
                    acc = pg_featstruct::union(&acc, next, &mask_of);
                }
                acc
            })
            .collect();

        Self {
            rule_req,
            allo_req,
            has_any_allo_req,
        }
    }

    /// True when at least one affix-process allomorph has a non-empty immutable `required_syn_fs`.
    #[inline]
    pub fn has_any_allo_req(&self) -> bool {
        self.has_any_allo_req
    }

    /// Generalized immutable `required_syn_fs` shared by every allomorph of `mrid`.
    #[inline]
    pub fn rule(&self, mrid: MRuleId) -> &FeatureStruct {
        self.rule_req
            .get(mrid.0 as usize)
            .unwrap_or(&FeatureStruct::EMPTY)
    }

    /// Immutable projection of `allo.required_syn_fs` for an affix-process allomorph.
    #[inline]
    pub fn allomorph(&self, id: AllomorphId) -> &FeatureStruct {
        self.allo_req
            .get(id.0 as usize)
            .unwrap_or(&FeatureStruct::EMPTY)
    }
}

/// Narrows `syn` with an immutable rule-level constraint, returning `None` on conflict.
#[inline]
pub(crate) fn narrow_syn_fs(syn: FeatureStruct, imm: &FeatureStruct) -> Option<FeatureStruct> {
    if imm.is_empty() {
        Some(syn)
    } else {
        pg_featstruct::unify(&syn, imm)
    }
}
