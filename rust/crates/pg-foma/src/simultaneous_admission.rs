//! The simultaneous-rule overlap proof `replace` consults when it compiles a rewrite rule.
//!
//! Split out of `capability` so the cascade path does not depend on the quarantined proposer's
//! capability gate (ADR 0019); `capability` re-uses the same decision, so the gate and the compiler
//! cannot disagree.
use pg_grammar::model::{Grammar, MprSet, RewriteMode};

/// Per-subrule gate/opacity facts one simultaneous rule carries, and the whole of what
/// `SimultaneousSubruleOverlapPredicate` reads from the profile.
///
/// Gate flags are facts about the grammar and belong in a characteristics projection. A
/// lowered span is a compiled artifact and does not: the predicate lowers what it needs, when
/// it needs it, from the grammar it is now handed. See `CONTEXT.md`, Artifact and Lowering.
#[derive(Debug, Clone)]
pub struct SubruleGateInfo {
    pub index: usize,
    pub required_mpr: MprSet,
    pub excluded_mpr: MprSet,
    pub self_opaquing: bool,
}

/// The cheap orthogonality early-out: a sufficient, not necessary, condition for MPR-gate disjointness.
fn mpr_gates_disjoint(a: &SubruleGateInfo, b: &SubruleGateInfo) -> bool {
    a.required_mpr.overlaps(&b.excluded_mpr) || b.required_mpr.overlaps(&a.excluded_mpr)
}

/// The per-pair decision, shared by the gate and the compiler so the two cannot disagree.
/// Spans lower on demand, one memo slot each -- docs/research/pg-foma-capability-design-notes.md
pub(crate) fn subrules_pairwise_verdict(
    g: &Grammar,
    rule: &pg_grammar::model::RewriteRuleDef,
    subrules: &[SubruleGateInfo],
) -> Result<(), (usize, usize, String)> {
    let mut lowered: Vec<Option<Result<(foma::types::Fsm, foma::types::Fsm), String>>> =
        (0..subrules.len()).map(|_| None).collect();
    for i in 0..subrules.len() {
        for j in (i + 1)..subrules.len() {
            let a = &subrules[i];
            let b = &subrules[j];

            // If either subrule is self_opaquing, do not attempt Admit; checked before the mpr-gate early-out.
            if a.self_opaquing || b.self_opaquing {
                return Err((
                    a.index,
                    b.index,
                    format!(
                        "subrule {} and/or {} is self_opaquing (analysis fixpoint reapply); \
                         D3 rounds any self-opaquing pair to Refuse rather than attempt Admit",
                        a.index, b.index
                    ),
                ));
            }

            if mpr_gates_disjoint(a, b) {
                continue;
            }

            // This pair survived both early-outs, so it genuinely needs both spans.
            for slot in [i, j] {
                if lowered[slot].is_none() {
                    let sr = &rule.subrules[subrules[slot].index];
                    lowered[slot] = Some(lower_subrule_span(g, rule, sr));
                }
            }
            // A span that will not lower rounds to Refuse, naming the construct, never silently admitting.
            let opts = foma::options::FomaOptions::default();
            let (span_of_a, span_of_b) = (&lowered[i], &lowered[j]);
            match (span_of_a.as_ref(), span_of_b.as_ref()) {
                (Some(Ok(span_a)), Some(Ok(span_b))) => {
                    let overlaps = crate::lower::spans_overlap(&opts, span_a, span_b);
                    if overlaps {
                        return Err((
                            a.index,
                            b.index,
                            format!(
                                "subrules {} and {} are not mpr-gate-disjoint, and their \
                                 lowered left_env/lhs_focus/right_env spans (Stage 1B, \
                                 crate::lower) genuinely intersect at a shared focus \
                                 position -- a real overlap witness, not an unproven \
                                 approximation",
                                a.index, b.index
                            ),
                        ));
                    }
                    // Proven non-overlapping: fall through to the next pair.
                }
                (Some(Err(reason)), _) | (_, Some(Err(reason))) => {
                    return Err((
                        a.index,
                        b.index,
                        format!(
                            "subrules {} and {} are not mpr-gate-disjoint, and at least one \
                             span could not be lowered (Stage 1B, crate::lower): {reason}; \
                             conservatively rounding toward overlap-possible",
                            a.index, b.index
                        ),
                    ));
                }
                // Both slots were just filled, so neither can still be empty.
                (None, _) | (_, None) => unreachable!("both spans are lowered above"),
            }
        }
    }

    Ok(())
}

/// Lowers one `Simultaneous`-mode subrule's span via the rule's own `owning_table`, not `g.char_tables[0]`.
/// See docs/research/pg-foma-capability-design-notes.md.
pub(crate) fn lower_subrule_span(
    g: &Grammar,
    rule: &pg_grammar::model::RewriteRuleDef,
    sr: &pg_grammar::model::RewriteSubruleDef,
) -> Result<(foma::types::Fsm, foma::types::Fsm), String> {
    let table = match crate::replace::owning_table(g, rule) {
        Some(t) => t,
        None => match g.char_tables.len() {
            0 => {
                return Err(
                    "grammar has no CharacterDefinitionTable at all; cannot lower any span"
                        .to_string(),
                );
            }
            1 => &g.char_tables[0],
            n => {
                return Err(format!(
                    "rule {:?} has no owning stratum (owning_table returned None) and the \
                     grammar declares {n} CharacterDefinitionTables -- cannot safely assume \
                     which table's alphabet resolves this rule's natural classes/alpha \
                     variables in a genuinely multi-table grammar; conservatively refusing \
                     rather than guessing table 0 (the fix-multitable-fst-compilation gap this \
                     function used to have)",
                    rule.xml_id
                ));
            }
        },
    };
    let alphabet = crate::replace::SegAlphabet::new(table);
    let opts = foma::options::FomaOptions::default();
    crate::lower::lower_span(
        &opts,
        g,
        &alphabet,
        sr.left_env.as_ref(),
        &rule.lhs,
        sr.right_env.as_ref(),
    )
    .map_err(|reason| reason.to_string())
}

/// `crate::replace`'s own compile-time consumer of the pairwise-overlap proof: `Ok(())` iff `rule`
/// is either not `Simultaneous` at all (nothing for this check to say — `is_fully_supported_shape`'s
/// caller already treats `Iterative` as unconditionally in-shape) or is `Simultaneous` with
/// subrules proven pairwise non-overlapping, in which case the ADMITTED case's own defining
/// property applies: simultaneous application == sequential application, so `crate::replace`'s
/// existing plain/iterative sequential-compose machinery (fold every subrule's compiled branch via
/// `fsm_compose`, unchanged) is CORRECT for it, not merely reused for convenience. `Err(reason)`
/// otherwise — `crate::replace::compile_rewrite_rule_subset` treats that identically to any other
/// unsupported shape (`None`, honest-unsupported, never a wrong compile).
///
/// Computed FRESH against `g`/`rule` directly (no pre-built `CharacteristicsProfile` needed) --
/// this runs at actual COMPILE time (once per rule), not characterization time (once per plan
/// node the walk visits, `node_decision`'s own doc), so re-deriving `SubruleGateInfo` here
/// (rather than requiring a caller to have already run `characterize`) is the right cost
/// tradeoff, and lets a caller ask this question for one rule without characterizing the whole
/// grammar. Reuses `lower_subrule_span` (see that function's own `owning_table` doc) and
/// `subrules_pairwise_verdict` (the SAME overlap algorithm the capability GATE's own
/// `SimultaneousSubruleOverlapPredicate` uses) — one shared proof, two call sites, so the gate
/// and the compiler can never disagree about which configurations are faithful.
///
/// # Stricter than the registered predicate's own pairwise algorithm, by one case
/// The pairwise loop has no PAIR to examine when `rule.subrules.len() < 2`, so
/// `SimultaneousSubruleOverlapPredicate` itself vacuously `Admit`s a *lone* self-opaquing
/// subrule — correct for that predicate's own proof obligation (subrule-vs-subrule overlap only),
/// but not sufficient for this function's SEPARATE obligation (never compile a configuration whose
/// faithfulness against the actual confirm engine cannot be established): a self-opaquing subrule
/// needs `pg_rules::rewrite`'s analysis-side repeat-until-fixpoint wrapper to be faithfully
/// ANALYZED, which the plain/iterative sequential-compose path this function admits into does not
/// reproduce (one pass, never a fixpoint loop) — so this function refuses ANY self-opaquing
/// subrule unconditionally, even one with no peer to overlap with. Strictly MORE conservative than
/// the registered predicate's own algorithm (over-refuses further, never under-refuses) — the same
/// discipline every predicate in this module already holds itself to; that predicate is
/// intentionally left unchanged by this addition, since touching its published algorithm/tests for
/// a case no existing fixture exercises was judged unnecessary risk.
pub(crate) fn simultaneous_rule_admitted_for_compile(
    g: &Grammar,
    rule: &pg_grammar::model::RewriteRuleDef,
) -> Result<(), String> {
    if rule.mode != RewriteMode::Simultaneous {
        return Ok(());
    }

    for (si, sr) in rule.subrules.iter().enumerate() {
        if sr.self_opaquing {
            return Err(format!(
                "subrule {si} is self_opaquing with no peer subrule for D3's own pairwise \
                 overlap check to ever examine (rule has {} subrule(s)) -- the plain/iterative \
                 sequential-compose path this function admits into never reapplies to a \
                 fixpoint (rust/docs/p13-simultaneous-design.md §4.3/§4.4), so a self-opaquing \
                 subrule is refused here even though D3's own pairwise predicate has nothing to \
                 say about a subrule with no peer",
                rule.subrules.len()
            ));
        }
    }

    let subrules: Vec<SubruleGateInfo> = rule
        .subrules
        .iter()
        .enumerate()
        .map(|(si, sr)| SubruleGateInfo {
            index: si,
            required_mpr: sr.required_mpr.clone(),
            excluded_mpr: sr.excluded_mpr.clone(),
            self_opaquing: sr.self_opaquing,
        })
        .collect();

    subrules_pairwise_verdict(g, rule, &subrules)
        .map_err(|(i, j, witness)| format!("subrules {i} and {j}: {witness}"))
}

#[cfg(test)]
mod tests;
