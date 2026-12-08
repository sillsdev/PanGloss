//! Bottom-up envelope composition and the compile decision lattice.

use super::*;

/// The lattice, made explicit: `Refuse` dominates `ConfirmOnly` dominates `Admit`/`Proven` —
/// `meet(a, b)` is this lattice's greatest-lower-bound over the total order `Admit < ConfirmOnly <
/// Refuse`.
///
/// ```text
/// meet(Admit,       Admit)       = Admit
/// meet(Admit,       ConfirmOnly) = ConfirmOnly
/// meet(ConfirmOnly, ConfirmOnly) = ConfirmOnly
/// meet(_,           Refuse(d2))  = Refuse(d1 ++ d2, content-deduplicated)  -- Refuse always wins
/// meet(Refuse(d1),  _)           = Refuse(d1 ++ d2, content-deduplicated)
/// ```
/// Two `Refuse`s meet to a `Refuse` carrying the UNION of both sides' diagnostics, content-
/// deduplicated: the same `CapabilityDiagnostic` can be reached via two different DAG paths to a
/// shared node (content-addressed sharing means a single offending leaf can be a descendant of
/// several parents), and it must not appear twice in the final report merely because it was visited
/// twice.
pub fn meet(a: CompileDecision, b: CompileDecision) -> CompileDecision {
    match (a, b) {
        (CompileDecision::Refuse(mut left), CompileDecision::Refuse(right)) => {
            for diag in right {
                if !left.contains(&diag) {
                    left.push(diag);
                }
            }
            CompileDecision::Refuse(left)
        }
        (CompileDecision::Refuse(d), _) | (_, CompileDecision::Refuse(d)) => {
            CompileDecision::Refuse(d)
        }
        (CompileDecision::ConfirmOnly, _) | (_, CompileDecision::ConfirmOnly) => {
            CompileDecision::ConfirmOnly
        }
        (CompileDecision::Admit, CompileDecision::Admit) => CompileDecision::Admit,
    }
}

/// Widens a single-diagnostic `PredicateVerdict` into a `CompileDecision` so it can be `meet`-folded.
pub(super) fn verdict_to_decision(verdict: PredicateVerdict) -> CompileDecision {
    match verdict {
        PredicateVerdict::Admit => CompileDecision::Admit,
        PredicateVerdict::ConfirmOnly => CompileDecision::ConfirmOnly,
        PredicateVerdict::Refuse(diag) => CompileDecision::Refuse(vec![diag]),
    }
}

/// The decision floor for an observed, non-`Proven` kind no registered predicate discharges at all.
/// See docs/research/pg-foma-capability-design-notes.md.
pub(super) fn disposition_floor(disposition: Disposition) -> CompileDecision {
    match disposition {
        Disposition::Proven => CompileDecision::Admit,
        Disposition::ConfigPredicate | Disposition::ConfirmOnly => CompileDecision::ConfirmOnly,
    }
}

/// Computes `node_id`'s bottom-up `CompileDecision`, memoized by `NodeId` so shared DAG nodes are evaluated exactly once.
/// See docs/research/pg-foma-capability-design-notes.md.
pub(super) fn node_decision(
    grammar: &Grammar,
    plan: &Plan,
    profile: &CharacteristicsProfile,
    predicates: &[&dyn CapabilityPredicate],
    relevant_kinds: &HashSet<CharacteristicKind>,
    node_id: NodeId,
    cache: &mut HashMap<NodeId, CompileDecision>,
) -> CompileDecision {
    if let Some(cached) = cache.get(&node_id) {
        return cached.clone();
    }
    // A dangling id is a caller/plan-construction bug, not a capability judgment; fold in as Admit rather than panic.
    let Some(kind) = plan.get(node_id) else {
        return CompileDecision::Admit;
    };

    let mut decision = CompileDecision::Admit;
    for &child in kind.children() {
        decision = meet(
            decision,
            node_decision(
                grammar,
                plan,
                profile,
                predicates,
                relevant_kinds,
                child,
                cache,
            ),
        );
    }
    for predicate in predicates {
        if predicate
            .discharges()
            .iter()
            .any(|k| relevant_kinds.contains(k))
        {
            decision = meet(
                decision,
                verdict_to_decision(predicate.evaluate(grammar, profile, kind)),
            );
        }
    }

    cache.insert(node_id, decision.clone());
    decision
}

/// Composes the capability
/// envelope bottom-up over `plan` (the reified compilation plan `crate::enumerate::
/// enumerate_default` builds) and returns the overall `CompileDecision` — connecting
/// `characterize` (the profile) and `enumerate_default` (the plan) through
/// `registry`.
///
/// # Algorithm
/// 1. `characterize` projects `g` into a `CharacteristicsProfile`.
/// 2. Every observed `CharacteristicKind` whose disposition is NOT `Disposition::Proven` is
///    collected into a `relevant_kinds` set (`node_decision`'s own doc explains why).
/// 3. `plan`'s root is walked bottom-up via `node_decision`: the meet of every node's children's
///    decisions and its own applicable registered predicates.
/// 4. Separately, every OBSERVED non-`Proven` kind that NO registered predicate discharges at all
///    (so step 3 never had an `evaluate` call to make for it — e.g. [`CharacteristicKind::
///    CoOccurrenceConstraint`], which `default_registry` intentionally leaves undischarged since
///    `ConfirmOnly` is already its own resting disposition) is folded in via `disposition_floor`,
///    so a grammar-wide characteristic with no registered predicate at all still pulls the overall
///    decision down.
/// 5. The two folds `meet` into the final, overall `CompileDecision`.
///
/// # Judgment call: constructs with no distinct plan node
/// Several `ConfigPredicate` characteristics (`CharacteristicKind::Compounding`,
/// `CharacteristicKind::UnorderedMorphRuleApplication`, `CharacteristicKind::MprGroupAppend`,
/// `CharacteristicKind::MprGroupOverwrite`) have NO corresponding `crate::plan::PlanNodeKind`
/// in today's `enumerate_default` shape at all — that module's own doc: it only ever mints leaves
/// for the lexicon (per gate group), one per rewrite rule, and the two composite-emission markers,
/// nothing addressed by `MRuleId`/`StratumId`/an mpr-group index. All four now have real predicates
/// (`CompoundingRecursionSafePredicate`, `UnorderedOrderingUnionPredicate`,
/// `MprGroupAppendNonNarrowingPredicate`, `MprGroupOverwritePredicate`) that each scan
/// `CharacteristicsProfile` directly rather than unconditionally refusing. Which specific node
/// the predicate is evaluated against is behaviorally irrelevant here (every one of these
/// predicates ignores `plan_node` and reaches the SAME verdict regardless), and
/// `node_decision`'s per-node walk (which calls every relevant-kind predicate at EVERY node)
/// already folds the result in correctly without needing a `ModelLocation -> NodeId` lookup table
/// for these kinds at all. This is this step's "representative node" case: no lookup was built
/// because none would change the outcome, not because one was skipped for convenience — documented
/// here rather than silently.
///
/// `CharacteristicKind::Epenthesis` is a related but DISTINCT case, corrected here: its own
/// `ModelLocation` (a `PhonRuleDef::Rewrite` rule) DOES get an ordinary
/// `Leaf { fragment: FragmentSpec::RewriteRule { rule }, .. }` (minted unconditionally for every
/// `PRuleId` in `prules_in_order`, regardless of LHS shape — no special-casing excludes an
/// empty-LHS rule from `rule_children` below). `EpenthesisStructuralRoutePredicate` still ignores
/// `plan_node` and scans observations directly (same mechanics as the four above), but for a
/// different reason: its own subject matter is not "is THIS rule's own leaf faithfully compiled"
/// (the question `RightToLeftRewriteFaithfulReversalPredicate`/`MetathesisFaithfulSwapPredicate`
/// ask at that exact leaf) — it is the GRAMMAR-WIDE side effect the rule's mere presence has on
/// OTHER rules' own propose route (`crate::emit::probe_would_refuse`/[`crate::emit::
/// structural_candidate_rules`], that predicate's own doc), which no single leaf address captures
/// even though one exists.
/// `CharacteristicKind::CircumfixOutputAction` and `CharacteristicKind::Reduplication` are the
/// SAME "no distinct plan node" shape (peeling and structural-composite resynthesis both happen
/// entirely OUTSIDE the compiled FST, so there is genuinely no plan node to address either by):
/// `CircumfixStructuralCompositePredicate`
/// and `ReduplicationPeelSupportedPredicate`
/// ALSO ignore `plan_node` (same reasoning), but each
/// own `evaluate` reads real per-allomorph structural facts rather than unconditionally refusing —
/// see either predicate's own "Node applicability" doc. `CharacteristicKind::SimultaneousRewrite`
/// is the one kind that DOES need (and gets, via the plan walk itself) a SPECIFIC node — see
/// `node_decision`'s own doc for how that mapping actually happens.
///
/// # Deriving the profile
/// This entry point derives a fresh `crate::grammar_semantics::GrammarSemantics` (and therefore a
/// fresh `characterize` walk) for `g` on every call. A caller that evaluates SEVERAL plans against
/// ONE grammar -- `crate::selection::select_plan` is exactly that -- must call
/// `compose_envelope_with_semantics` with a semantics it derived once, or it pays for the whole
/// grammar walk, real `Simultaneous` FST construction included, per candidate.
pub fn compose_envelope(g: &Grammar, plan: &Plan, registry: &PredicateRegistry) -> CompileDecision {
    compose_envelope_with_semantics(&GrammarSemantics::derive(g), plan, registry)
}

/// `compose_envelope` over an already-derived `GrammarSemantics` -- the primary form, so a
/// caller with several plans for one grammar characterizes ONCE. Behaviorally identical:
/// `compose_envelope` is this function with a freshly derived owner.
///
/// # This is a DERIVED fact
/// There is no such thing as a compiler-independent capability verdict: `Disposition::ConfirmOnly`
/// is defined as *"recall-preserving only if the proposer proposes the superset"*, which is a claim
/// about a proposer. So the primary judgement is per-`crate::enumerate::EmissionStrategy`
/// (`compose_envelope_for_strategy`), and this whole-grammar answer is derived from those:
/// `StrategyEnvelope::global`, i.e. the BEST any compiler can offer, refusing only when every
/// compiler refuses. `StrategyEnvelope::declining` says which compiler declined and why, which a
/// scalar decision cannot. That this derivation returns what the compiler-blind form returned is
/// pinned by `per_strategy_derivation_is_identical_on_every_conformance_fixture`.
pub fn compose_envelope_with_semantics(
    semantics: &GrammarSemantics<'_>,
    plan: &Plan,
    registry: &PredicateRegistry,
) -> CompileDecision {
    baseline_envelope_with_semantics(semantics, plan, registry).global()
}

/// The envelope behind `compose_envelope_with_semantics`, so a caller that reports on it reads the same derivation the scalar join came from.
pub fn baseline_envelope_with_semantics(
    semantics: &GrammarSemantics<'_>,
    plan: &Plan,
    registry: &PredicateRegistry,
) -> StrategyEnvelope {
    let grammar_wide = baseline_grammar_wide_checks();
    compose_envelope_across_strategies(
        semantics,
        plan,
        &CapabilityContributions::new(registry, &grammar_wide),
    )
}

// Narrowing a predicate away lands its kind on the default-disposition floor, never out of account.
pub(super) fn compose_over_predicates(
    semantics: &GrammarSemantics<'_>,
    plan: &Plan,
    predicates: &[&dyn CapabilityPredicate],
) -> CompileDecision {
    let profile = semantics.characteristics();
    let relevant_kinds: HashSet<CharacteristicKind> = profile
        .observations()
        .iter()
        .filter(|o| o.disposition != Disposition::Proven)
        .map(|o| o.kind)
        .collect();

    let mut cache = HashMap::new();
    let mut decision = match plan.root() {
        Some(root) => node_decision(
            semantics.grammar(),
            plan,
            profile,
            predicates,
            &relevant_kinds,
            root,
            &mut cache,
        ),
        None => CompileDecision::Admit,
    };

    for &kind in &relevant_kinds {
        if !predicates.iter().any(|p| p.discharges().contains(&kind)) {
            decision = meet(decision, disposition_floor(kind.default_disposition()));
        }
    }

    decision
}

// Positions, not references, so two strategies' predicate sets compare cheaply for walk reuse.
pub(super) fn constraining_predicate_indices(
    registry: &PredicateRegistry,
    strategy: EmissionStrategy,
) -> Vec<usize> {
    registry
        .predicates()
        .iter()
        .enumerate()
        .filter(|(_, p)| p.constrains_strategies().contains(&strategy))
        .map(|(i, _)| i)
        .collect()
}

// `Proven` kinds are folded in too: a compiler that cannot emit an affix has not earned `Proven`.
pub(super) fn with_strategy_coverage(
    semantics: &GrammarSemantics<'_>,
    strategy: EmissionStrategy,
    mut decision: CompileDecision,
) -> CompileDecision {
    let observed: HashSet<CharacteristicKind> = semantics
        .characteristics()
        .observations()
        .iter()
        .map(|o| o.kind)
        .collect();

    // `CharacteristicKind::ALL` order, not the set's: a `Refuse`'s diagnostic `Vec` order is observable.
    for &kind in CharacteristicKind::ALL {
        if !observed.contains(&kind) {
            continue;
        }
        decision = meet(decision, strategy_floor(strategy, kind));
    }

    decision
}

/// Folds every `checks` entry scoped to `strategy` into `decision` via `meet`.
pub(super) fn fold_grammar_wide_checks(
    mut decision: CompileDecision,
    semantics: &GrammarSemantics<'_>,
    plan: &Plan,
    strategy: EmissionStrategy,
    checks: &[Box<dyn GrammarWideCheck>],
) -> CompileDecision {
    for check in checks.iter().filter(|c| c.strategy() == strategy) {
        if let Some(refusal) = check.evaluate(semantics, plan) {
            decision = meet(decision, refusal);
        }
    }
    decision
}

/// One compiler's verdict for one grammar+plan: the primary unit of capability judgement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StrategyVerdict {
    pub strategy: EmissionStrategy,
    pub decision: CompileDecision,
}

/// Every `crate::enumerate::EmissionStrategy`'s own verdict for one grammar+plan, and the
/// whole-grammar verdict derived from them.
///
/// This is the shape the capability gate actually has, made explicit. A single scalar decision
/// cannot express "this grammar is compilable, but not by the compiler you were about to use" nor
/// "no compiler can do this, and here is what each one choked on" — both of which are ordinary
/// states for a three-compiler crate, and the second of which is what a caller needs to act on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StrategyEnvelope {
    verdicts: Vec<StrategyVerdict>,
}

impl StrategyEnvelope {
    /// An envelope from explicit verdicts, so a reporter's tests can name which compilers decline.
    #[cfg(test)]
    pub(crate) fn from_verdicts(verdicts: Vec<StrategyVerdict>) -> Self {
        Self { verdicts }
    }

    /// Every strategy's verdict, in `crate::strategy_coverage::ALL_STRATEGIES` order.
    pub fn verdicts(&self) -> &[StrategyVerdict] {
        &self.verdicts
    }

    /// `strategy`'s own verdict, or `None` if it was not composed — which cannot happen for an
    /// `ALL_STRATEGIES` member of an envelope from `compose_envelope_across_strategies`;
    /// pinned by `per_strategy_derivation_is_identical_on_every_conformance_fixture`.
    pub fn decision_for(&self, strategy: EmissionStrategy) -> Option<&CompileDecision> {
        self.verdicts
            .iter()
            .find(|v| v.strategy == strategy)
            .map(|v| &v.decision)
    }

    /// Every strategy that refused, with its diagnostics — the "which compiler declined, for what
    /// reason" report `global`'s scalar answer cannot carry.
    pub fn declining(&self) -> Vec<(EmissionStrategy, &[CapabilityDiagnostic])> {
        self.verdicts
            .iter()
            .filter_map(|v| match &v.decision {
                CompileDecision::Refuse(diagnostics) => Some((v.strategy, diagnostics.as_slice())),
                CompileDecision::Admit | CompileDecision::ConfirmOnly => None,
            })
            .collect()
    }

    /// The whole-grammar verdict: the BEST any compiler offers, so `Refuse` iff EVERY strategy
    /// refuses — pinned by `global_refuses_only_when_every_strategy_refuses`. The dual of `meet` —
    /// a join, because a grammar one compiler can handle is compilable even if another cannot.
    ///
    /// A refusing result carries the diagnostics EVERY refusing strategy shares — the reasons that
    /// hold no matter which compiler is chosen, which is exactly the claim a whole-grammar refusal
    /// makes. When the strategies refuse for entirely disjoint reasons that intersection is empty,
    /// and an empty-diagnostic refusal would be unactionable, so the union is reported instead;
    /// `declining` keeps the per-strategy attribution either way.
    pub fn global(&self) -> CompileDecision {
        let mut refusals: Vec<&[CapabilityDiagnostic]> = Vec::new();
        let mut confirm_only = false;
        for verdict in &self.verdicts {
            match &verdict.decision {
                CompileDecision::Admit => return CompileDecision::Admit,
                CompileDecision::ConfirmOnly => confirm_only = true,
                CompileDecision::Refuse(diagnostics) => refusals.push(diagnostics),
            }
        }
        if confirm_only {
            return CompileDecision::ConfirmOnly;
        }
        // No strategies at all is vacuous, not a refusal -- there is no compiler to have declined.
        let Some((first, rest)) = refusals.split_first() else {
            return CompileDecision::Admit;
        };
        let shared: Vec<CapabilityDiagnostic> = first
            .iter()
            .filter(|&d| rest.iter().all(|other| other.contains(d)))
            .cloned()
            .collect();
        if !shared.is_empty() {
            return CompileDecision::Refuse(shared);
        }
        let mut union: Vec<CapabilityDiagnostic> = Vec::new();
        for diagnostics in &refusals {
            for d in *diagnostics {
                if !union.contains(d) {
                    union.push(d.clone());
                }
            }
        }
        CompileDecision::Refuse(union)
    }
}

/// THE primary capability judgement: every compiler's own verdict for `plan`, each computed
/// DIRECTLY from the predicates that constrain that compiler met with that compiler's
/// `crate::strategy_coverage` rows.
///
/// # Why this is not a global verdict, narrowed
/// It used to be. `compose_envelope_for_strategy` computed a strategy-BLIND decision first and
/// `meet`-narrowed the per-strategy rows into it, which meant a per-compiler answer could only ever
/// be worse than the blind one — a predicate that describes a shape only a PROTOTYPE compiler can
/// exhibit still refused the mainline compiler, and no amount of per-strategy evidence could undo
/// it. Composing each strategy from its own predicate set removes that floor: the blind verdict is
/// not an input to any per-strategy answer any more, it is `StrategyEnvelope::global`'s output.
///
/// # Cost
/// The plan walk is run once per DISTINCT predicate set, not once per strategy. With every
/// predicate at `CapabilityPredicate::constrains_strategies`'s default (all strategies) there is
/// exactly one such set, so this costs the same single walk the strategy-blind form did — the
/// per-candidate cost `crate::selection` and `crate::grammar_semantics` care about does not move
/// until a predicate is genuinely reclassified.
pub fn compose_envelope_across_strategies(
    semantics: &GrammarSemantics<'_>,
    plan: &Plan,
    contributions: &CapabilityContributions<'_>,
) -> StrategyEnvelope {
    let mut walked: Vec<(Vec<usize>, CompileDecision)> = Vec::new();
    let mut verdicts = Vec::with_capacity(ALL_STRATEGIES.len());

    for &strategy in ALL_STRATEGIES {
        let indices = constraining_predicate_indices(contributions.predicates, strategy);
        let base = match walked.iter().find(|(seen, _)| *seen == indices) {
            Some((_, decision)) => decision.clone(),
            None => {
                let predicates: Vec<&dyn CapabilityPredicate> = indices
                    .iter()
                    .map(|&i| contributions.predicates.predicates()[i].as_ref())
                    .collect();
                let decision = compose_over_predicates(semantics, plan, &predicates);
                walked.push((indices, decision.clone()));
                decision
            }
        };
        let decision = with_strategy_coverage(semantics, strategy, base);
        let decision = fold_grammar_wide_checks(
            decision,
            semantics,
            plan,
            strategy,
            contributions.grammar_wide,
        );
        verdicts.push(StrategyVerdict { strategy, decision });
    }

    StrategyEnvelope { verdicts }
}

/// ONE compiler's capability verdict for `plan`: the predicates that constrain `strategy`, met with
/// `strategy`'s own rows in the per-strategy construct account `crate::strategy_coverage` owns.
///
/// # Why the judgement is per-compiler
/// `Disposition::ConfirmOnly`'s own definition is *"Recall-preserving only if the proposer
/// proposes the superset."* That precondition is a claim about a PROPOSER, so there is no
/// compiler-independent verdict to be had: a disposition checked without a strategy in hand is
/// being checked against the UNION of every compiler's abilities. `Compounding` rested at a
/// non-refusing disposition on the strength of `crate::emit`'s compilers while a second
/// lexicon emitter could not propose a compound at all. The hole survived because nothing could
/// express the question.
///
/// # Composed, not narrowed
/// This function does NOT compute a whole-grammar decision and then restrict it. The predicate set
/// is filtered by `CapabilityPredicate::constrains_strategies` FIRST and the plan is walked with
/// that set, so a predicate that constrains only some compilers cannot refuse the others. The
/// whole-grammar answer runs the other way: `compose_envelope_with_semantics` is
/// `StrategyEnvelope::global` over these verdicts.
///
/// # What the coverage account contributes
/// Every OBSERVED `CharacteristicKind` is looked up in
/// `crate::strategy_coverage::representation_of` and folded in via `meet`:
/// `crate::strategy_coverage::StrategyRepresentation::Represents` contributes `Admit`,
/// `RepresentsWithKnownGap` contributes `CompileDecision::ConfirmOnly`, and `CannotRepresent`
/// contributes a `CompileDecision::Refuse` naming the strategy, the construct and the citation.
///
/// # Memoization
/// Takes the SAME `GrammarSemantics` every strategy shares. The grammar-only
/// `GrammarSemantics::characteristics` memo is deliberately NOT re-keyed on the strategy: see
/// `crate::strategy_coverage`'s module doc for the full argument (in short -- `characterize`
/// answers "which constructs does the grammar contain", which cannot vary by compiler, while the
/// strategy-dependent half has no grammar input at all, so the two are split rather than merged).
pub fn compose_envelope_for_strategy(
    semantics: &GrammarSemantics<'_>,
    plan: &Plan,
    strategy: EmissionStrategy,
    registry: &PredicateRegistry,
) -> CompileDecision {
    let predicates: Vec<&dyn CapabilityPredicate> =
        constraining_predicate_indices(registry, strategy)
            .into_iter()
            .map(|i| registry.predicates()[i].as_ref())
            .collect();
    let base = compose_over_predicates(semantics, plan, &predicates);
    let decision = with_strategy_coverage(semantics, strategy, base);
    fold_grammar_wide_checks(
        decision,
        semantics,
        plan,
        strategy,
        &baseline_grammar_wide_checks(),
    )
}

/// Refusal identifier for the per-strategy representation account.
pub(crate) const STRATEGY_FLOOR_NOT_REPRESENTABLE_PREDICATE: &str =
    "strategy-coverage.construct-not-representable";
// The per-strategy account's contribution alone; `compose_over_predicates` folds in the dispositions.
pub(super) fn strategy_floor(
    strategy: EmissionStrategy,
    kind: CharacteristicKind,
) -> CompileDecision {
    use crate::strategy_coverage::StrategyRepresentation;

    let row = crate::strategy_coverage::representation_of(strategy, kind);
    match row.representation {
        StrategyRepresentation::Represents => CompileDecision::Admit,
        StrategyRepresentation::RepresentsWithKnownGap => CompileDecision::ConfirmOnly,
        StrategyRepresentation::CannotRepresent => {
            CompileDecision::Refuse(vec![CapabilityDiagnostic {
                refusal: CapabilityRefusal::StrategyCoverage,
                predicate: STRATEGY_FLOOR_NOT_REPRESENTABLE_PREDICATE,
                construct: format!("{kind:?}"),
                witness: format!(
                    "EmissionStrategy::{strategy:?} ({}) cannot represent {kind:?}: its proposer \
                     emits nothing for this construct, so the ConfirmOnly precondition (\"the \
                     proposer proposes the superset\") is FALSE for this compiler and confirm has \
                     no candidate to prune. Evidence: {}. Another strategy may well represent it \
                     -- that is exactly the inheritance this account exists to stop.",
                    strategy.label(),
                    row.evidence
                ),
            }])
        }
    }
}
