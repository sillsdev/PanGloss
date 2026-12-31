//! Deletion unapplication: what is decided once at load ([`DeletionPlan`]) and how one word's deleted segments are put back
//! ([`unapply_deletion`], then the joint pass).

use crate::cache::PruleCacheEntry;
use crate::grammar_facts::GrammarFacts;
use pg_grammar_model::model::Grammar;

mod deletion_condition;
pub(super) mod deletion_shapes;
pub(super) mod deletion_star;
pub(super) mod deletion_tail;
mod deletion_unapply;
pub(super) mod joint_deletion;
pub(super) mod star_set;
mod suffix_order;

pub use deletion_shapes::unsound_rules;
pub use deletion_tail::{DeletionTailReport, TailOff};

pub(crate) use deletion_star::StarFacts;
pub(in crate::rewrite) use deletion_star::{star_bound, StarBound};
pub(in crate::rewrite) use deletion_tail::DeletionTail;
pub(in crate::rewrite) use deletion_unapply::unapply_deletion;
pub(in crate::rewrite) use joint_deletion::{joint_cached, joint_pairs, joint_uncached};
pub(in crate::rewrite) use star_set::Ends;
pub(crate) use star_set::{Pass, StarSets};

/// What deletion unapplication decides once for a grammar.
pub(crate) struct DeletionPlan {
    report: DeletionTailReport,
}

impl DeletionPlan {
    /// Has `compile` build the rule caches with the grammar's star facts, then installs the tail tests on them.
    pub(crate) fn build(
        g: &Grammar,
        facts: &GrammarFacts,
        compile: impl FnOnce(Option<&StarFacts>) -> Vec<PruleCacheEntry>,
    ) -> (Vec<PruleCacheEntry>, DeletionPlan) {
        let mut prules = compile(StarFacts::of(g).as_ref());
        let report = deletion_tail::install(g, &mut prules, facts);
        (prules, DeletionPlan { report })
    }

    pub(crate) fn report(&self) -> &DeletionTailReport {
        &self.report
    }

    /// Whether a parse that uses the deletion filter (`tails`) holds one star per gap.
    pub(crate) fn star_sets(&self, tails: bool) -> StarSets {
        StarSets::decide(tails && self.report.acts())
    }

    /// Whether roots from outside the grammar, which hold the segments `held`, leave every tail test installed on `prules` true.
    pub(crate) fn admits(&self, prules: &[PruleCacheEntry], held: &pg_shape::CdBits) -> bool {
        !prules.iter().any(|p| match p {
            PruleCacheEntry::Rewrite(r) => r
                .subrules
                .iter()
                .filter_map(|s| s.tail.as_ref())
                .any(|t| t.limits_any(held)),
            PruleCacheEntry::Metathesis(_) => false,
        })
    }
}
