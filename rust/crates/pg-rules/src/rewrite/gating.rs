use super::synthesis::RewriteGateObserver;
use crate::observations::MprGateOwner;
use crate::stats::PRuleStatsCtx;
use crate::trace::FailureReason;
use pg_featstruct::{FeatureStruct, FeatureValue};
use pg_grammar_model::model::{Grammar, MprSet, RewriteRuleDef, RewriteSubruleDef};

#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub(super) enum Kind {
    Feature,
    Narrow, // deletion (rhs empty) or narrowing/expansion
    Epenthesis,
}

pub(super) fn classify(rule: &RewriteRuleDef, sr: &RewriteSubruleDef) -> Kind {
    let t = rule.lhs.nodes.len();
    let r = sr.rhs.nodes.len();
    if t == 0 {
        Kind::Epenthesis
    } else if t == r {
        Kind::Feature
    } else {
        Kind::Narrow
    }
}

/// C# `SynthesisRewriteSubruleSpec.IsApplicable`: required-POS plus required/excluded MPR gating,
/// checked dynamically against the *word currently being synthesized* — not a static property of
/// the subrule. Treating either half as static makes every subrule declaring one unconditionally
/// inapplicable, which is silent: the subrule simply never fires, and the resynthesized surface
/// then cannot equal the input, so the whole parse fails however correct the rest of it was.
///
/// **Synthesis only.** C#'s analysis-side subrule spec does not override the base `IsApplicable`,
/// which returns true unconditionally, so unapplication is never MPR- or POS-gated. `analyze` must
/// not call this.
///
/// `pub` because `pg_foma` calls it at grammar-compile time to partition lexical entries into
/// groups agreeing on every gated subrule. Reusing the engine's own predicate is what makes the
/// two paths provably agree rather than re-deriving MPR match-types and the POS vacuous-pass rule.
pub fn subrule_applicable(
    g: &Grammar,
    sr: &RewriteSubruleDef,
    syn_fs: &FeatureStruct,
    mpr: &MprSet,
) -> bool {
    subrule_gate_reason(g, sr, syn_fs, mpr, None, None).is_none()
}

/// The POS half of `subrule_applicable`: vacuously satisfied unless both sides are present, in which case they must share at least one symbol; the mask argument is unused on that arm, hence the `0`.
fn required_pos_ok(
    g: &Grammar,
    required_pos: &Option<pg_featstruct::SymbolBits>,
    syn_fs: &FeatureStruct,
) -> bool {
    let Some(req) = required_pos else { return true };
    match syn_fs.get(g.syn_features.pos) {
        None => true,
        Some(FeatureValue::Symbolic(bits)) => bits.overlaps(false, *req, false, 0),
        Some(FeatureValue::Complex(_)) => {
            debug_assert!(
                false,
                "the syntactic POS feature must be symbolic, never complex"
            );
            true
        }
    }
}

/// Evaluate the shared gates in trace order; `None` means every gate passed.
pub(super) fn subrule_gate_reason(
    g: &Grammar,
    sr: &RewriteSubruleDef,
    syn_fs: &FeatureStruct,
    mpr: &MprSet,
    stats: Option<PRuleStatsCtx>,
    observation: Option<(&RewriteGateObserver<'_>, usize)>,
) -> Option<FailureReason> {
    let pos_ok = required_pos_ok(g, &sr.required_pos, syn_fs);
    if let (Some(ctx), Some(pos)) = (stats, sr.required_pos) {
        ctx.stats.record_gate(
            crate::stats::ObjectKind::PhonRule,
            ctx.id.0,
            crate::stats::GateFeature::Pos(pos.0),
            pos_ok,
        );
    }
    if !pos_ok {
        return Some(FailureReason::RequiredSyntacticFeatureStruct);
    }
    let stats_owner = stats.map(|ctx| (ctx.stats, crate::stats::ObjectKind::PhonRule, ctx.id.0));
    if let Some((observation, subrule)) = observation {
        crate::gates::mpr_reason_recorded(
            g,
            &sr.required_mpr,
            &sr.excluded_mpr,
            observation.word,
            stats_owner,
            observation.recorder,
            MprGateOwner::RewriteSubrule {
                rule: observation.rule,
                subrule,
            },
        )
    } else {
        crate::gates::mpr_reason(g, &sr.required_mpr, &sr.excluded_mpr, mpr, stats_owner)
    }
}

/// The reapplications a deletion subrule gets. With the deletion pruning on, a one-segment deletion re-inserts a Kleene star (any number of copies) in one pass, so it gets none (`docs/divergences/141-deletion-star.md`).
pub(super) fn del_reapps(
    g: &Grammar,
    rule: &RewriteRuleDef,
    sr: &RewriteSubruleDef,
    prune: bool,
) -> u32 {
    if star_deletion(rule, sr, prune) {
        0
    } else {
        g.deletion_reapplications
    }
}

/// A deletion of exactly one segment, with the deletion pruning (and so the star) on.
pub(super) fn star_deletion(rule: &RewriteRuleDef, sr: &RewriteSubruleDef, prune: bool) -> bool {
    prune && sr.rhs.nodes.is_empty() && rule.lhs.nodes.len() == 1
}

/// C# `ReapplyType.Deletion`: one pass, then up to `reapplications` more while the previous pass matched. A star deletion whose restored copies can be part of its own environment (`StarBound::feeds_itself`) repeats until a pass adds nothing: a place holds at most `StarBound::copies` stars, so the stars only grow and the loop ends.
pub(super) fn reapply_deletion(
    reapplications: u32,
    to_fixpoint: bool,
    mut pass: impl FnMut() -> bool,
) -> bool {
    let mut applied = false;
    let reapplications = if to_fixpoint {
        u32::MAX
    } else {
        reapplications
    };
    for _ in 0..=reapplications {
        if !pass() {
            break;
        }
        applied = true;
    }
    applied
}
