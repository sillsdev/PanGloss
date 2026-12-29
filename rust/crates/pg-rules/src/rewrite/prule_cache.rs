use super::analysis_narrowing::{ana_epenthesis_target_lanes, ana_feature_target_lanes};
use super::deletion_star::{star_bound, StarBound, StarFacts};
use super::deletion_tail::DeletionTail;
use super::env::{
    compile_env, compile_env_analysis, compile_lane_fst, compile_lane_fst_grouped, EnvFst,
};
use super::gating::{classify, subrule_applicable, Kind};
use super::joint_deletion::joint_pairs;
use super::mut_shape::MutShape;
use super::site_filter::SiteFilter;
use super::synthesis::{synthesis_envs, synthesize_sites, SubruleOutcome};
use super::{dir_of, lhs_fst, lhs_pattern, reverse};
use crate::bridge::AgreementNode;
use pg_featstruct::FeatureStruct;
use pg_fst::Fst;
use pg_grammar_model::model::{Grammar, MprSet, PRuleId, RewriteRuleDef, TableId};
use std::sync::Arc;

/// Per-subrule precompiled matchers. Every field mirrors exactly one compile call the uncached
/// `synthesize_with_mpr`/`analyze` would otherwise make per subrule per call: `syn_left`/
/// `syn_right` serve `synthesize_sites` for every rewrite kind; `ana_left`/`ana_right`
/// likewise serve `ana_feature`/`ana_narrow_deletion`/`ana_narrow_general`/`ana_epenthesis`;
/// `ana_target` is `Some` for `Kind::Feature`, `Kind::Epenthesis` (when its RHS is non-empty), and
/// `Kind::Narrow` when its RHS is non-empty (`ana_narrow_general` — the deletion case,
/// `ana_narrow_deletion`, walks raw LHS pattern nodes directly and never compiles a target FST).
pub(crate) struct SubruleCache {
    pub(crate) syn_left: Option<EnvFst>,
    pub(crate) syn_right: Option<EnvFst>,
    pub(crate) ana_left: Option<EnvFst>,
    pub(crate) ana_right: Option<EnvFst>,
    pub(crate) ana_target: Option<Fst>,
    /// `Some` (one name per `ana_target` row, "g0".."g{N-1}") for `Kind::Feature` and every
    /// non-deletion `Kind::Narrow` subrule (narrowing and expansion); see `compile_lane_fst_grouped`'s
    /// doc and their per-position capture paths. `None` for epenthesis and deletion.
    pub(crate) ana_target_names: Option<Vec<String>>,
    /// The deletion star this subrule re-inserts when it deletes one segment, whether or not the pruning is on (`star_bound` filters on that); `None` otherwise.
    pub(crate) star: Option<StarBound>,
    /// Where the segment this deletion subrule puts back can stand, when suffixes alone hold it.
    pub(crate) tail: Option<Arc<DeletionTail>>,
}

/// Per-phonological-rule precompiled matchers. `syn_target` is the rule-level synthesis LHS target
/// (`lhs_fst(rule.lhs, dir_of(rule), true)`) — identical for every `Kind::Feature`/`Kind::Narrow`
/// subrule of this rule (both call it with the exact same arguments, since the LHS pattern lives on
/// the *rule*, not the subrule), so it is compiled once per rule, not once per subrule. `None` iff
/// `rule.lhs` is empty (every subrule is then `Kind::Epenthesis`, which never reads `syn_target`).
pub(crate) struct PruleCache {
    pub(crate) syn_target: Option<Fst>,
    pub(crate) subrules: Vec<SubruleCache>,
    /// The ordered pairs of subrules of a simultaneous deletion rule that can stand side by side in a joint run (`joint_pairs`); empty for every other rule.
    pub(crate) joint: Vec<(usize, usize)>,
    /// `None` when the rule has joint pairs.
    pub(crate) ana_sites: Option<SiteFilter>,
    /// `None` when the target is not a row of single segments.
    pub(crate) syn_sites: Option<SiteFilter>,
}

/// Build the compile-once cache for one phonological rule (`crate::cache::RuleCache::build` calls
/// this once per `g.prules` entry). Faithfully mirrors the uncached functions' own compile calls —
/// see `SubruleCache`'s doc for exactly which kind reads which field.
pub(crate) fn build_prule_cache(
    g: &Grammar,
    table_id: TableId,
    rule: &RewriteRuleDef,
    star_facts: Option<&StarFacts>,
) -> PruleCache {
    let table = &g.char_tables[table_id.0 as usize];
    let syn_target =
        (!rule.lhs.nodes.is_empty()).then(|| lhs_fst(g, table_id, &rule.lhs, dir_of(rule), true));
    let mut ana_targets = Vec::new();
    let subrules: Vec<SubruleCache> = rule
        .subrules
        .iter()
        .map(|sr| {
            let (ana_target, ana_target_names, lanes) = match classify(rule, sr) {
                Kind::Feature => {
                    let lanes = ana_feature_target_lanes(g, table, rule, sr);
                    let (fst, names) =
                        compile_lane_fst_grouped(&lanes, reverse(dir_of(rule)), false);
                    (Some(fst), Some(names), lanes)
                }
                Kind::Epenthesis => {
                    let lanes = ana_epenthesis_target_lanes(g, table, sr);
                    (
                        (!lanes.is_empty())
                            .then(|| compile_lane_fst(&lanes, reverse(dir_of(rule)), false)),
                        None,
                        lanes,
                    )
                }
                // The general-narrowing/expansion case (`ana_narrow_general`) reuses `ana_epenthesis_target_lanes`'s formula ("the RHS segment sequence, FST-facing") rather than duplicating it; the pure-deletion case (`ana_narrow_deletion`) still compiles no FST at all.
                Kind::Narrow => {
                    if sr.rhs.nodes.is_empty() {
                        (None, None, Vec::new())
                    } else {
                        let lanes = ana_epenthesis_target_lanes(g, table, sr);
                        let (fst, names) =
                            compile_lane_fst_grouped(&lanes, reverse(dir_of(rule)), false);
                        (Some(fst), Some(names), lanes)
                    }
                }
            };
            ana_targets.push(
                lanes
                    .into_iter()
                    .map(|lanes| AgreementNode::Constraint {
                        lanes,
                        vars: Vec::new(),
                    })
                    .collect::<Vec<_>>(),
            );
            let star = star_bound(star_facts, g, table, rule, sr, true);
            SubruleCache {
                syn_left: compile_env(g, table_id, sr.left_env.as_ref()),
                syn_right: compile_env(g, table_id, sr.right_env.as_ref()),
                ana_left: compile_env_analysis(g, table_id, sr.left_env.as_ref()),
                ana_right: compile_env_analysis(g, table_id, sr.right_env.as_ref()),
                ana_target,
                ana_target_names,
                star,
                tail: None,
            }
        })
        .collect();
    let joint = joint_pairs(g, table, rule);
    let ana_sites = joint.is_empty().then(|| {
        SiteFilter::new(
            subrules
                .iter()
                .zip(ana_targets)
                .map(|(sc, target)| (&sc.ana_left, target, &sc.ana_right)),
        )
    });
    let target = lhs_pattern(g, table_id, &rule.lhs, true).agreement_nodes;
    let flat = target.iter().all(|node| {
        matches!(
            node,
            AgreementNode::Constraint { .. }
                | AgreementNode::AnyOf { .. }
                | AgreementNode::Alternation(_)
        )
    });
    let syn_sites = flat.then(|| {
        SiteFilter::new(
            subrules
                .iter()
                .map(|sc| (&sc.syn_left, target.clone(), &sc.syn_right)),
        )
    });
    PruleCache {
        syn_target,
        subrules,
        joint,
        ana_sites,
        syn_sites,
    }
}

// docs/research/rewrite-probe-position-stability.md
// Probing-only synthesis for `hc_hybrid::surface`'s `SurfacePhonology` port: soft-deletes instead of physically removing nodes, since C# never removes a node either.

/// Outcome of applying one `RewriteRuleDef`'s subrules to a probing `MutShape` (`probe_apply_rule_cached`).
pub(crate) enum ProbeOutcome {
    NoMatch,
    Applied,
    /// An empty-LHS (`Kind::Epenthesis`) rule was reached; refused rather than approximated, since no reference grammar exercises this shape -- see the module note above.
    Refused,
}

/// Apply the shared synthesis loop while retaining deleted nodes for position tracking.
pub(crate) fn probe_apply_rule_cached(
    g: &Grammar,
    pid: PRuleId,
    rule: &RewriteRuleDef,
    ms: &mut MutShape,
    cache: &crate::cache::RuleCache,
    syn_fs: &FeatureStruct,
    mpr: &MprSet,
) -> ProbeOutcome {
    let table_id = crate::cache::owning_table_for_prule(g, pid).unwrap_or(TableId(0));
    let table = &g.char_tables[table_id.0 as usize];
    let pc = cache.prule_rewrite(pid);
    if rule.lhs.nodes.is_empty() {
        return if rule
            .subrules
            .iter()
            .any(|sr| subrule_applicable(g, sr, syn_fs, mpr))
        {
            ProbeOutcome::Refused
        } else {
            ProbeOutcome::NoMatch
        };
    }
    let outcomes = synthesize_sites(
        g,
        table,
        rule,
        ms,
        pc.syn_target.as_ref(),
        &synthesis_envs(pc),
        syn_fs,
        mpr,
        true,
        None,
        None,
    );
    if outcomes
        .iter()
        .any(|o| matches!(o, SubruleOutcome::Applied))
    {
        ProbeOutcome::Applied
    } else {
        ProbeOutcome::NoMatch
    }
}

/// Run every phonological rule of one stratum over a probing `MutShape`, in declaration order --
/// the probing analog of a `LinearRuleCascade<Word,int>`'s single-pass-per-rule application. Every
/// forward rule this port's `synthesize`/`synthesize_with_mpr` can apply yields AT MOST ONE result
/// (`vec![ms.to_shape()]` or empty, never a branching set), so `LinearRuleCascade`'s general
/// recursive "first terminal derivation" (`SurfacePhonology.cs`'s `cascade.Apply(word).
/// DefaultIfEmpty(word).First()`) degenerates to a straight sequential fold here -- there is no
/// branching to search, so applying each rule once, in order, to the SAME persistent `ms` already
/// computes exactly that "first" result. `dirty` is reset before each rule (matching every real
/// call site's `MutShape::from_shape`, which always starts `dirty: false`); `deleted` is NEVER
/// reset -- that is the entire point of this probing path (module note above).
pub(crate) fn probe_synthesize_stratum(
    g: &Grammar,
    prules: &[pg_grammar_model::model::PRuleId],
    ms: &mut MutShape,
    cache: &crate::cache::RuleCache,
    syn_fs: &FeatureStruct,
    mpr: &MprSet,
) -> ProbeOutcome {
    for &pid in prules {
        for n in ms.nodes.iter_mut() {
            n.dirty = false;
        }
        match &g.prules[pid.0 as usize] {
            pg_grammar_model::model::PhonRuleDef::Rewrite(r) => {
                if let ProbeOutcome::Refused =
                    probe_apply_rule_cached(g, pid, r, ms, cache, syn_fs, mpr)
                {
                    return ProbeOutcome::Refused;
                }
            }
            pg_grammar_model::model::PhonRuleDef::Metathesis(_) => {
                // Unreachable on the three reference grammars (verified: zero `<MetathesisRule>`s); refuse rather than silently mis-track positions if one is ever added.
                return ProbeOutcome::Refused;
            }
        }
    }
    ProbeOutcome::NoMatch // caller only inspects `Refused` vs. not; see `probe_synthesize_all_strata`.
}
