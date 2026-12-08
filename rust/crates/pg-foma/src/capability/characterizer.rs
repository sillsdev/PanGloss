//! The per-construct detectors and the `characterize` driver that builds a `CharacteristicsProfile`.

use super::*;

/// Re-runs `compile_rewrite_rule_subset`'s own admission floor structurally, `Dir`-agnostic.
/// See docs/research/pg-foma-capability-design-notes.md.
pub(super) fn rtl_reversal_construction_attempted(
    g: &Grammar,
    r: &pg_grammar::model::RewriteRuleDef,
) -> bool {
    rtl_reversal_diagnosis(g, r).is_ok()
}

/// Names the specific failing shape, checked in the same order the real compiler checks it in.
/// See docs/research/pg-foma-capability-design-notes.md.
pub(super) fn rtl_reversal_diagnosis(
    g: &Grammar,
    r: &pg_grammar::model::RewriteRuleDef,
) -> Result<(), Option<crate::lower::UnsupportedPatternNode>> {
    use crate::lower::{diagnose_unsupported, PatternLowerScope};
    let scope = PatternLowerScope::RewriteRuleCompile;
    let Some(table) = crate::replace::owning_table(g, r) else {
        return Err(None);
    };
    for sr in &r.subrules {
        // Mirrors `compile_rewrite_rule_subset`'s own loop: a fresh occurrence counter per subrule.
        let mut next_occurrence = 0usize;
        if crate::replace::pattern_slots(g, table, &r.lhs, &mut next_occurrence, scope).is_none() {
            return Err(Some(diagnose_unsupported(g, table, &r.lhs, scope)));
        }
        if crate::replace::pattern_slots(g, table, &sr.rhs, &mut next_occurrence, scope).is_none() {
            return Err(Some(diagnose_unsupported(g, table, &sr.rhs, scope)));
        }
        if let Some(p) = &sr.left_env {
            let environment_scope = PatternLowerScope::RewriteEnvironment;
            if crate::replace::pattern_slots(g, table, p, &mut next_occurrence, environment_scope)
                .is_none()
            {
                return Err(Some(diagnose_unsupported(g, table, p, environment_scope)));
            }
        }
        if let Some(p) = &sr.right_env {
            let environment_scope = PatternLowerScope::RewriteEnvironment;
            if crate::replace::pattern_slots(g, table, p, &mut next_occurrence, environment_scope)
                .is_none()
            {
                return Err(Some(diagnose_unsupported(g, table, p, environment_scope)));
            }
        }
    }
    Ok(())
}

/// Re-runs `compile_metathesis_rule`'s own structural admission floor, genuinely `Dir`-agnostic now.
/// See docs/research/pg-foma-capability-design-notes.md.
pub(super) fn metathesis_swap_construction_attempted(
    g: &Grammar,
    m: &pg_grammar::model::MetathesisRuleDef,
) -> bool {
    let Some(table) = crate::replace::owning_table_for_metathesis(g, m) else {
        return false;
    };
    if m.left_switch == m.right_switch {
        return false;
    }
    let mut next_occurrence = 0usize;
    // Must stay the identical scope `compile_metathesis_rule` passes; see this fn's own doc.
    let scope = crate::lower::PatternLowerScope::RewriteRuleCompile;
    let Some(slots) =
        crate::replace::pattern_slots(g, table, &m.pattern, &mut next_occurrence, scope)
    else {
        return false;
    };
    let (li, ri) = (m.left_switch as usize, m.right_switch as usize);
    if li >= slots.len() || ri >= slots.len() {
        return false;
    }
    !slots.iter().any(|s| {
        matches!(
            s,
            crate::replace::Slot::Alpha { .. } | crate::replace::Slot::Repeat { .. }
        )
    })
}

/// `true` iff `nodes` contains a `PatternNode::Quantifier` at any nesting depth, exhaustively matched.
pub(super) fn nodes_have_quantifier(nodes: &[pg_grammar::model::PatternNode]) -> bool {
    use pg_grammar::model::PatternNode;
    nodes.iter().any(|n| match n {
        PatternNode::Quantifier { .. } => true,
        PatternNode::Context(_)
        | PatternNode::CharDef(_)
        | PatternNode::Segments { .. }
        | PatternNode::Anchor(_) => false,
    })
}

/// `true` iff `nodes` contains an unbounded `max="-1"` quantifier, recursing into bounded children too since an outer bound alone doesn't prove the whole construct finite.
pub(super) fn nodes_have_unbounded_quantifier(nodes: &[pg_grammar::model::PatternNode]) -> bool {
    use pg_grammar::model::PatternNode;
    nodes.iter().any(|n| match n {
        PatternNode::Quantifier { max: None, .. } => true,
        PatternNode::Quantifier {
            max: Some(_),
            children,
            ..
        } => nodes_have_unbounded_quantifier(children),
        PatternNode::Context(_)
        | PatternNode::CharDef(_)
        | PatternNode::Segments { .. }
        | PatternNode::Anchor(_) => false,
    })
}

/// `true` iff `r` contains a `Quantifier` anywhere; `characterize`'s trigger for `QuantifierPattern`.
pub(super) fn rule_has_quantifier(r: &pg_grammar::model::RewriteRuleDef) -> bool {
    if nodes_have_quantifier(&r.lhs.nodes) {
        return true;
    }
    for sr in &r.subrules {
        if nodes_have_quantifier(&sr.rhs.nodes) {
            return true;
        }
        if let Some(p) = &sr.left_env {
            if nodes_have_quantifier(&p.nodes) {
                return true;
            }
        }
        if let Some(p) = &sr.right_env {
            if nodes_have_quantifier(&p.nodes) {
                return true;
            }
        }
    }
    false
}

/// `true` iff `r` contains a genuinely unbounded `Quantifier`; `all_bounded`'s own negation.
pub(super) fn rule_has_unbounded_quantifier(r: &pg_grammar::model::RewriteRuleDef) -> bool {
    if nodes_have_unbounded_quantifier(&r.lhs.nodes) {
        return true;
    }
    for sr in &r.subrules {
        if nodes_have_unbounded_quantifier(&sr.rhs.nodes) {
            return true;
        }
        if let Some(p) = &sr.left_env {
            if nodes_have_unbounded_quantifier(&p.nodes) {
                return true;
            }
        }
        if let Some(p) = &sr.right_env {
            if nodes_have_unbounded_quantifier(&p.nodes) {
                return true;
            }
        }
    }
    false
}

/// Groups `rhs`'s `Copy(Input(i))`/`Modify(Input(i), _)` occurrences by the input part they
/// reference, mirroring (independently — this crate has no dependency edge onto `pg-rules`'
/// private `morph.rs`, only re-derives the SAME predicate over the SAME frozen `OutputAction`/
/// `PartRef` shapes model.rs already freezes) `pg_rules::morph::redup_part_ref`'s own grouping
/// key. Returns `true` iff some input part is echoed >= 2 times — the actual "true reduplication"
/// trigger (`pg_rules::morph::classify_redup`'s own early-return-empty condition: "if no group has
/// length > 1, nothing here is reduplication at all").
///
/// This is deliberately NOT "does `redup_hint != Implicit`": `ReduplicationHint::Implicit`
/// (model.rs:682) is the DTD's own default value for EVERY non-reduplicating affix subrule
/// (`pg_grammar::load`'s `_ => ReduplicationHint::Implicit` fallback when the `redupMorphType`
/// attribute is simply absent) — treating the hint's mere presence as the trigger would fail-close
/// literally every ordinary affixation grammar ever loaded, which is not what "reduplication"
/// means here and would break the "ordinary grammar characterizes Proven" test.
///
/// # The single authority for "is this reduplication"
/// `pub` because this is now the ONLY definition of the fact in this crate.
/// `crate::backend_registry::Applicability::HasReduplication` and
/// `crate::backend_space::GrammarFacts::reduplicative_allomorphs` each used to carry their own
/// `redup_hint != Implicit || copies > lhs.len()` variant — precisely the hint-keyed trap the
/// paragraph above documents — and so could fire (offering `FAMILY_COPY_BRANCH`, counting
/// reduplicative allomorphs) on grammars where this predicate, `pg_rules::morph::classify_redup`
/// and therefore `crate::peel::ReduplicationPeeler` all agree there is no reduplication at all.
/// Both now consume this function. Note the `pg-grammar` fwdata loader
/// (`pg-grammar/src/compile/affixes.rs`) assigns `ReduplicationHint::Prefix`/`Suffix` from an
/// allomorph's mere MORPH TYPE, so on any fwdata-sourced grammar the old hint-keyed variants fired
/// for every prefix and suffix in the language.
pub fn rhs_has_true_reduplication(rhs: &[OutputAction]) -> bool {
    let mut counts: HashMap<u16, u32> = HashMap::new();
    for action in rhs {
        let part = match action {
            OutputAction::Copy(PartRef::Input(i)) | OutputAction::Modify(PartRef::Input(i), _) => {
                Some(*i)
            }
            _ => None,
        };
        if let Some(i) = part {
            *counts.entry(i).or_insert(0) += 1;
        }
    }
    counts.values().any(|&c| c > 1)
}

/// `true` iff `allo` has a multi-part LHS with a dropped part, not merely any `OutputAction` at all.
pub(super) fn allomorph_drops_lhs_material(allo: &AffixAllomorphDef) -> bool {
    if allo.lhs.len() <= 1 {
        return false;
    }
    let mut copied: std::collections::HashSet<u16> = std::collections::HashSet::new();
    for action in &allo.rhs {
        if let OutputAction::Copy(PartRef::Input(i)) = action {
            copied.insert(*i);
        }
    }
    (0..allo.lhs.len() as u16).any(|i| !copied.contains(&i))
}

/// Exhaustively matched purely for the no-catch-all discipline; the real trigger is `allomorph_drops_lhs_material`'s structural test, not a per-variant capability difference.
pub(super) fn output_action_label(action: &OutputAction) -> &'static str {
    match action {
        OutputAction::Copy(_) => "copy",
        OutputAction::InsertSegments { .. } => "insert-segments",
        OutputAction::Modify(_, _) => "modify",
        OutputAction::InsertContext(_) => "insert-context",
    }
}

/// Exhaustively matched purely for the discipline; every variant folds into the same `ConfirmOnly` outcome.
pub(super) fn co_occurrence_adjacency_label(
    adjacency: pg_grammar::model::CoOccurrenceAdjacency,
) -> &'static str {
    use pg_grammar::model::CoOccurrenceAdjacency as Adj;
    match adjacency {
        Adj::Anywhere => "anywhere",
        Adj::SomewhereToLeft => "somewhere-to-left",
        Adj::SomewhereToRight => "somewhere-to-right",
        Adj::AdjacentToLeft => "adjacent-to-left",
        Adj::AdjacentToRight => "adjacent-to-right",
    }
}

/// Computes `MultiTableDetail`: checks every pair of `char_tables` for a shared NFD representation.
pub(super) fn multi_table_detail(g: &Grammar) -> MultiTableDetail {
    let table_count = g.char_tables.len();
    let rep_sets: Vec<HashSet<&str>> = g
        .char_tables
        .iter()
        .map(|t| {
            t.iter()
                .flat_map(|(id, _)| t.get(id).representations_nfd().iter().map(String::as_str))
                .collect()
        })
        .collect();

    let mut witness: Option<String> = None;
    'outer: for i in 0..rep_sets.len() {
        for j in (i + 1)..rep_sets.len() {
            if let Some(shared) = rep_sets[i].iter().find(|r| rep_sets[j].contains(*r)) {
                witness = Some(format!(
                    "tables {} and {} both claim representation {shared:?}",
                    g.char_tables[i].xml_id(),
                    g.char_tables[j].xml_id()
                ));
                break 'outer;
            }
        }
    }

    MultiTableDetail {
        table_count,
        representations_pairwise_disjoint: witness.is_none(),
        shared_representation_witness: witness,
    }
}

pub(super) fn characterize_allomorph(
    observations: &mut Vec<CharacteristicObservation>,
    g: &Grammar,
    rule: MRuleId,
    allomorph_index: usize,
    allo: &AffixAllomorphDef,
) {
    // Exhaustive match, unconditional, so a new variant breaks this build regardless of fixtures.
    let _hint_label = match allo.redup_hint {
        ReduplicationHint::Prefix => "prefix",
        ReduplicationHint::Suffix => "suffix",
        ReduplicationHint::Implicit => "implicit",
    };
    if rhs_has_true_reduplication(&allo.rhs) {
        // Re-derives `ReduplicationPeeler::is_reduplication_rule`'s own peel-eligibility test.
        let peel_eligible_rule_kind =
            matches!(g.mrules[rule.0 as usize], MorphRuleDef::AffixProcess(_));
        let peel_attempted = crate::emit::reduplication_rule_is_peelable(g, rule);
        let structural_composite_attempted = crate::emit::is_structural_rule(g, rule);
        observations.push(CharacteristicObservation::new(
            CharacteristicKind::Reduplication,
            ModelLocation::AffixAllomorph {
                rule,
                allomorph_index,
            },
            ObservationDetail::Reduplication(ReduplicationDetail {
                rule,
                allomorph_index,
                peel_eligible_rule_kind,
                peel_attempted,
                structural_composite_attempted,
            }),
        ));
    }

    // Exhaustive match per action, discipline-only; see `output_action_label`'s own doc.
    for action in &allo.rhs {
        let _ = output_action_label(action);
    }
    // `allomorph_drops_lhs_material` cannot see this: it returns early on the single-part ablaut shape.
    if crate::emit::classify_affix(&allo.rhs) == crate::emit::Role::Process {
        observations.push(CharacteristicObservation::new(
            CharacteristicKind::ProcessMorphology,
            ModelLocation::AffixAllomorph {
                rule,
                allomorph_index,
            },
            ObservationDetail::None,
        ));
    }
    if allomorph_drops_lhs_material(allo) {
        observations.push(CharacteristicObservation::new(
            CharacteristicKind::CircumfixOutputAction,
            ModelLocation::AffixAllomorph {
                rule,
                allomorph_index,
            },
            ObservationDetail::CircumfixOutputAction(CircumfixOutputActionDetail {
                rule,
                allomorph_index,
                structural_composite_attempted: crate::emit::is_structural_rule(g, rule),
            }),
        ));
    }

    for co in &allo.co_occurrence {
        let _ = co_occurrence_adjacency_label(co.adjacency);
        observations.push(CharacteristicObservation::new(
            CharacteristicKind::CoOccurrenceConstraint,
            ModelLocation::AllomorphCoOccurrence(allo.id),
            ObservationDetail::None,
        ));
    }
}

/// The stratum index owning `mid`, directly or via a template slot; `None` if not found anywhere.
pub(super) fn mrule_stratum_rank(g: &Grammar, mid: MRuleId) -> Option<usize> {
    for (si, sd) in g.strata.iter().enumerate() {
        if sd.mrules.contains(&mid) {
            return Some(si);
        }
        for &tid in &sd.templates {
            if g.templates[tid.0 as usize]
                .slots
                .iter()
                .any(|slot| slot.rules.contains(&mid))
            {
                return Some(si);
            }
        }
    }
    None
}

/// The `compounding.non-recursive` vs `compounding.recursive` reachability pass, deliberately coarse.
/// See docs/research/pg-foma-capability-design-notes.md.
pub(super) fn compounding_recursive(g: &Grammar) -> HashSet<MRuleId> {
    let compounding_rules: Vec<(MRuleId, &pg_grammar::model::CompoundingRuleDef)> = g
        .mrules
        .iter()
        .enumerate()
        .filter_map(|(i, m)| match m {
            MorphRuleDef::Compounding(def) => Some((MRuleId(i as u32), def)),
            _ => None,
        })
        .collect();

    let mut recursive = HashSet::new();
    for &(mid, def) in &compounding_rules {
        if def.max_apps > 1 {
            recursive.insert(mid);
            continue;
        }
        let Some(rank) = mrule_stratum_rank(g, mid) else {
            recursive.insert(mid);
            continue;
        };
        for &(mid2, _) in &compounding_rules {
            if mid2 == mid {
                continue;
            }
            let is_recursive = match mrule_stratum_rank(g, mid2) {
                Some(rank2) => rank2 <= rank,
                None => true,
            };
            if is_recursive {
                recursive.insert(mid);
                break;
            }
        }
    }
    recursive
}

/// Extends `compounding_recursive`'s one-hop boolean into a finite max-depth bound: a rule-count ceiling, not a typological nesting depth (the operative bound is `max_stem_count`, not this).
/// See docs/research/pg-foma-capability-design-notes.md.
pub(super) fn compounding_max_depth(g: &Grammar, r: MRuleId) -> usize {
    let compounding_rules: Vec<(MRuleId, &pg_grammar::model::CompoundingRuleDef)> = g
        .mrules
        .iter()
        .enumerate()
        .filter_map(|(i, m)| match m {
            MorphRuleDef::Compounding(def) => Some((MRuleId(i as u32), def)),
            _ => None,
        })
        .collect();

    let max_apps_of = |mid: MRuleId| -> u16 {
        compounding_rules
            .iter()
            .find(|&&(id, _)| id == mid)
            .map(|&(_, def)| def.max_apps)
            .unwrap_or(0)
    };

    // Same one-hop relation `compounding_recursive` tests, factored out to avoid drift between the two.
    let feeds_one_hop = |r2: MRuleId, r: MRuleId| -> bool {
        if r2 == r {
            return max_apps_of(r2) > 1;
        }
        match (mrule_stratum_rank(g, r2), mrule_stratum_rank(g, r)) {
            (Some(rank2), Some(rank)) => rank2 <= rank,
            _ => true,
        }
    };

    // Transitive closure BFS over distinct predecessors; terminates on any finite graph, cycles included.
    let mut ancestors: HashSet<MRuleId> = HashSet::new();
    let mut frontier: Vec<MRuleId> = vec![r];
    while let Some(cur) = frontier.pop() {
        for &(r2, _) in &compounding_rules {
            if r2 != cur && feeds_one_hop(r2, cur) && ancestors.insert(r2) {
                frontier.push(r2);
            }
        }
    }
    // A genuine cycle can rediscover `r` as its own ancestor; remove it to avoid double-counting.
    ancestors.remove(&r);
    let ancestor_sum: usize = ancestors.iter().map(|&r2| max_apps_of(r2) as usize).sum();
    1 + max_apps_of(r) as usize + ancestor_sum
}

thread_local! {
    /// How many times `characterize` has run on this thread, kept thread-local since tests run in parallel.
    /// See docs/research/pg-foma-capability-design-notes.md.
    static CHARACTERIZE_CALLS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// How many times `characterize` has run on the current thread (see `CHARACTERIZE_CALLS`).
/// Test-support only, so a counter no production code needs stays out of the product interface.
#[cfg(feature = "test-support")]
pub fn characterize_call_count() -> u64 {
    CHARACTERIZE_CALLS.with(std::cell::Cell::get)
}

/// Zeroes the current thread's `characterize_call_count`, so a caller can measure one scoped
/// operation rather than a running total. Test-support only, same reasoning as that function.
#[cfg(feature = "test-support")]
pub fn reset_characterize_call_count() {
    CHARACTERIZE_CALLS.with(|c| c.set(0));
}

/// The exhaustive default-deny characterizer: walks `g` and matches EVERY variant of EVERY
/// `model.rs` enum, with no catch-all arm.
///
/// **Not cheap, and not memoized here.** This walk builds real `foma::types::Fsm` networks for
/// every `Simultaneous`-mode subrule (via `lower_subrule_span`). Callers that need the profile
/// more than once -- or need it once per candidate plan -- must go through
/// `crate::grammar_semantics::GrammarSemantics::characteristics`, which computes it exactly once.
/// Every call here is counted in `characterize_call_count`.
pub fn characterize(g: &Grammar) -> CharacteristicsProfile {
    CHARACTERIZE_CALLS.with(|c| c.set(c.get().saturating_add(1)));
    let mut observations = Vec::new();

    // A rule-graph reachability pass, computed once grammar-wide, not a per-rule check.
    let compounding_recursive_set = compounding_recursive(g);
    // The depth-BOUND sibling pass, computed alongside the boolean one above (never replacing it).

    // --- MorphRuleDef (model.rs:542) --------------------------------------------------------
    for (i, mrule) in g.mrules.iter().enumerate() {
        let id = MRuleId(i as u32);
        match mrule {
            MorphRuleDef::AffixProcess(_) => {
                observations.push(CharacteristicObservation::new(
                    CharacteristicKind::Affixation,
                    ModelLocation::MorphRule(id),
                    ObservationDetail::None,
                ));
            }
            MorphRuleDef::Compounding(_) => {
                // `CompoundingRecursionSafePredicate` reads this detail to decide `ConfirmOnly` vs `Refuse`.
                observations.push(CharacteristicObservation::new(
                    CharacteristicKind::Compounding,
                    ModelLocation::MorphRule(id),
                    ObservationDetail::Compounding(CompoundingDetail {
                        rule: id,
                        recursive: compounding_recursive_set.contains(&id),
                        max_depth: compounding_max_depth(g, id),
                    }),
                ));
            }
            MorphRuleDef::Realizational(_) => {
                observations.push(CharacteristicObservation::new(
                    CharacteristicKind::RealizationalMorphology,
                    ModelLocation::MorphRule(id),
                    ObservationDetail::None,
                ));
            }
        }

        // `AffixProcess`/`Realizational` share one allomorph shape; walk it once via the uniform accessor.
        if let Some(allomorphs) = mrule.affix_allomorphs() {
            for (ai, allo) in allomorphs.iter().enumerate() {
                characterize_allomorph(&mut observations, g, id, ai, allo);
            }
        }

        // Matched exhaustively for discipline; mints no new characteristic (`Compounding` is already captured at the rule level above).
        if let MorphRuleDef::Compounding(def) = mrule {
            for sub in &def.subrules {
                for action in &sub.rhs {
                    let _ = output_action_label(action);
                }
            }
        }
    }

    // --- MorphRuleOrder (model.rs:1057), per stratum ----------------------------------------
    for (i, stratum) in g.strata.iter().enumerate() {
        let id = StratumId(i as u8);
        match stratum.mrule_order {
            MorphRuleOrder::Linear => observations.push(CharacteristicObservation::new(
                CharacteristicKind::OrderedMorphRuleApplication,
                ModelLocation::Stratum(id),
                ObservationDetail::None,
            )),
            MorphRuleOrder::Unordered => observations.push(CharacteristicObservation::new(
                CharacteristicKind::UnorderedMorphRuleApplication,
                ModelLocation::Stratum(id),
                ObservationDetail::UnorderedStratum({
                    let m = crate::unordered::stratum_metrics(id, stratum);
                    UnorderedStratumDetail {
                        stratum: m.stratum,
                        rule_count: m.rule_count,
                    }
                }),
            )),
        }
    }

    // --- MprGroup / MprGroupOutput (model.rs:824-842) ---------------------------------------
    for (i, group) in g.mpr_groups.iter().enumerate() {
        // `MprGroupMatchType` has no disposition of its own; matched anyway so a third variant is forced through this file rather than silently ignored.
        match group.match_type {
            MprGroupMatchType::All | MprGroupMatchType::Any => {}
        }
        match group.output {
            MprGroupOutput::Append => observations.push(CharacteristicObservation::new(
                CharacteristicKind::MprGroupAppend,
                ModelLocation::MprGroup(i),
                ObservationDetail::None,
            )),
            MprGroupOutput::Overwrite => observations.push(CharacteristicObservation::new(
                CharacteristicKind::MprGroupOverwrite,
                ModelLocation::MprGroup(i),
                ObservationDetail::None,
            )),
        }
    }

    // --- PhonRuleDef / RewriteMode / Dir / RewriteSubruleDef (model.rs:402-453) -------------
    for (i, prule) in g.prules.iter().enumerate() {
        let id = PRuleId(i as u32);
        match prule {
            PhonRuleDef::Rewrite(r) => {
                match r.mode {
                    RewriteMode::Iterative => observations.push(CharacteristicObservation::new(
                        CharacteristicKind::IterativeRewrite,
                        ModelLocation::PhonRule(id),
                        ObservationDetail::None,
                    )),
                    RewriteMode::Simultaneous => {
                        let subrules: Vec<SubruleGateInfo> = r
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
                        observations.push(CharacteristicObservation::new(
                            CharacteristicKind::SimultaneousRewrite,
                            ModelLocation::PhonRule(id),
                            ObservationDetail::SimultaneousRewrite(SimultaneousRewriteDetail {
                                rule: id,
                                subrules,
                            }),
                        ));
                    }
                }
                match r.dir {
                    Dir::LeftToRight => observations.push(CharacteristicObservation::new(
                        CharacteristicKind::LeftToRightRewrite,
                        ModelLocation::PhonRule(id),
                        ObservationDetail::None,
                    )),
                    Dir::RightToLeft => {
                        // One call, one shared source of truth: the two fields below can never disagree.
                        let diagnosis = rtl_reversal_diagnosis(g, r);
                        observations.push(CharacteristicObservation::new(
                            CharacteristicKind::RightToLeftRewrite,
                            ModelLocation::PhonRule(id),
                            ObservationDetail::RightToLeftRewrite(RightToLeftRewriteDetail {
                                rule: id,
                                reversal_construction_attempted: diagnosis.is_ok(),
                                unsupported_reason: diagnosis.err().flatten(),
                            }),
                        ));
                    }
                }
                // "Epenthesis" is an empty-`lhs` RULE, on `RewriteRuleDef.lhs`, not a subrule field.
                if r.lhs.nodes.is_empty() {
                    observations.push(CharacteristicObservation::new(
                        CharacteristicKind::Epenthesis,
                        ModelLocation::PhonRule(id),
                        ObservationDetail::None,
                    ));
                }
                for (si, sr) in r.subrules.iter().enumerate() {
                    if sr.required_pos.is_some()
                        || !sr.required_mpr.is_empty()
                        || !sr.excluded_mpr.is_empty()
                    {
                        observations.push(CharacteristicObservation::new(
                            CharacteristicKind::SubruleGating,
                            ModelLocation::RewriteSubrule {
                                rule: id,
                                subrule_index: si,
                            },
                            ObservationDetail::None,
                        ));
                    }
                }
                // A grammar-level structural fact about pattern nodes used, independent of `RewriteMode`/`Dir` (both already characterized above).
                if rule_has_quantifier(r) {
                    observations.push(CharacteristicObservation::new(
                        CharacteristicKind::QuantifierPattern,
                        ModelLocation::PhonRule(id),
                        ObservationDetail::QuantifierPattern(QuantifierPatternDetail {
                            rule: id,
                            all_bounded: !rule_has_unbounded_quantifier(r),
                            compile_attempted: rtl_reversal_construction_attempted(g, r),
                        }),
                    ));
                }
            }
            PhonRuleDef::Metathesis(m) => observations.push(CharacteristicObservation::new(
                CharacteristicKind::Metathesis,
                ModelLocation::PhonRule(id),
                ObservationDetail::Metathesis(MetathesisDetail {
                    rule: id,
                    swap_construction_attempted: metathesis_swap_construction_attempted(g, m),
                }),
            )),
        }
    }

    // --- NaturalClassKind (model.rs:361) ----------------------------------------------------
    for (i, nc) in g.natural_classes.iter().enumerate() {
        let id = NatClassId(i as u32);
        match &nc.kind {
            NaturalClassKind::Feature(_) => observations.push(CharacteristicObservation::new(
                CharacteristicKind::NaturalClassDefinition,
                ModelLocation::NaturalClass(id),
                ObservationDetail::None,
            )),
            NaturalClassKind::Segments(_) => observations.push(CharacteristicObservation::new(
                CharacteristicKind::NaturalClassDefinition,
                ModelLocation::NaturalClass(id),
                ObservationDetail::None,
            )),
        }
    }

    // --- MorphemeCoOccurrenceRuleDef (model.rs:508/521), per morpheme -----------------------
    for (i, morpheme) in g.morphemes.iter().enumerate() {
        for co in &morpheme.co_occurrence {
            let _ = co_occurrence_adjacency_label(co.adjacency);
            observations.push(CharacteristicObservation::new(
                CharacteristicKind::CoOccurrenceConstraint,
                ModelLocation::MorphemeCoOccurrence(i),
                ObservationDetail::None,
            ));
        }
    }

    // Root allomorphs; affix-allomorph co-occurrence is already covered by `characterize_allomorph`.
    for entry in &g.entries {
        for allo in &entry.allomorphs {
            for co in &allo.co_occurrence {
                let _ = co_occurrence_adjacency_label(co.adjacency);
                observations.push(CharacteristicObservation::new(
                    CharacteristicKind::CoOccurrenceConstraint,
                    ModelLocation::AllomorphCoOccurrence(allo.id),
                    ObservationDetail::None,
                ));
            }
            if allo.stem_name.is_some() {
                observations.push(CharacteristicObservation::new(
                    CharacteristicKind::StemName,
                    ModelLocation::RootAllomorph(allo.id),
                    ObservationDetail::None,
                ));
            }
        }
        // Attributed to the first equal pair found (document order), via the real `root_constraints_equal`.
        'pairs: for (i, a) in entry.allomorphs.iter().enumerate() {
            for b in &entry.allomorphs[i + 1..] {
                if pg_rules::validity::root_constraints_equal(a, b) {
                    observations.push(CharacteristicObservation::new(
                        CharacteristicKind::FreeFluctuation,
                        ModelLocation::RootAllomorph(a.id),
                        ObservationDetail::None,
                    ));
                    break 'pairs;
                }
            }
        }
    }

    // Attributed to the first stratum whose table differs from the base, though the detail below is grammar-wide.
    if g.char_tables.len() > 1 {
        let detail = multi_table_detail(g);
        let location = g
            .strata
            .iter()
            .enumerate()
            .find(|(_, s)| s.table != g.strata[0].table)
            .map(|(i, _)| ModelLocation::Stratum(StratumId(i as u8)))
            .unwrap_or(ModelLocation::Stratum(StratumId(0)));
        observations.push(CharacteristicObservation::new(
            CharacteristicKind::MultiTable,
            location,
            ObservationDetail::MultiTable(detail),
        ));
    }

    // One root per observation, through the emitter's own `cross_table_respelling`: the final table's rendering of the root's own bundles, no cascade, so a root both tables spell alike is not flagged however a later rule changes it.
    if g.char_tables.len() > 1 {
        let surface = crate::emit::surface_table(g);
        for sd in &g.strata {
            let table = &g.char_tables[sd.table.0 as usize];
            if std::ptr::eq(table, surface) {
                continue;
            }
            for &entry_id in &sd.entries {
                for allo in &g.entries[entry_id.0 as usize].allomorphs {
                    if allo.is_pattern {
                        continue;
                    }
                    if let Some(surface_spelling) =
                        crate::emit::allomorph_text::cross_table_respelling(
                            g,
                            table,
                            &allo.shape.text,
                        )
                    {
                        observations.push(CharacteristicObservation::new(
                            CharacteristicKind::CrossTableRespelling,
                            ModelLocation::RootAllomorph(allo.id),
                            ObservationDetail::CrossTableRespelling(CrossTableRespellingDetail {
                                allomorph: allo.id,
                                own_spelling: allo.shape.text.clone(),
                                surface_spelling,
                            }),
                        ));
                    }
                }
            }
        }
    }

    let cardinality = GrammarCardinality {
        entry_count: g.entries.len(),
        morpheme_count: g.morphemes.len(),
        mrule_count: g.mrules.len(),
        prule_count: g.prules.len(),
        stratum_count: g.strata.len(),
        max_derivation_chain_depth: None,
    };

    CharacteristicsProfile {
        observations,
        cardinality,
    }
}
