//! Rule cascades (M4b) — faithful ports of `src/SIL.Machine/Rules/{Linear,Permutation,
//! Combination}RuleCascade.cs` + their base `RuleCascade.cs`.
//!
//! A cascade drives repeated rule application to a fixpoint, accumulating every reachable
//! result into a deduplicated set. HermitCrab's analysis stratum uses:
//! - `LinearRuleCascade` for phonological rules (fixed order),
//! - `PermutationRuleCascade` (multi-application) for `Linear` morphological-rule strata, and
//! - `CombinationRuleCascade` (multi-application) for `Unordered` strata — the k!-walk over rule
//!   subsets the plan's memoization (M6) later collapses. The `Parallel*` variants are NOT ported
//!   (plan §7: within-word parallelism has no Rust descendant; the sequential Combination cascade
//!   is the SINGLE_THREADED branch of `AnalysisStratumRule`).
//!
//! ## Generic over the data + a dedup key
//! The C# classes are generic over `TData` with an `IEqualityComparer<TData>`. Here the cascade is
//! generic over `T` (the in-flight datum, e.g. `crate::word::Word`) with:
//! - `apply_rule: Fn(usize, &T) -> Vec<T>` — C# `RuleCascade.ApplyRule(rule, index, input)` (the
//!   default `rule.Apply(input)`; the stratum passes a closure dispatching to the compiled rule),
//! - `key: Fn(&T) -> K` where `K: Hash + Eq` — C# `IEqualityComparer<TData>` (`FreezableEquality`),
//!   used both to dedup the output set and for the `input == result` self-loop guard.
//!
//! ## Invocation cap (M4b addition; not in C#)
//! The multi-application cascades terminate only when rules stop producing *new* (non-input-equal)
//! results. Unmemoized on real grammars that can be a 158k-expansion k!-walk (the exact cost M6
//! memoizes). A `Cascade::cap` on total `apply_rule` invocations makes tests/gates terminate,
//! returning partial results (C# has no such cap — it relies on `MaxUnapplications` bounding the
//! stratum's output count instead). The cap is a safety valve, not a semantic change: when it does
//! not fire, output is byte-identical to the uncapped C# walk.

use std::any::Any;
use std::hash::Hash;

use crate::stratum::analyzer::twins::guard::{
    CAPPED as GUARD_CAPPED, DEDUP as GUARD_DEDUP, FREE as GUARD_FREE,
};
use crate::stratum::analyzer::twins::{
    count_guard, weakened, CascadeGroup, CascadeState, CascadeTwins,
};
use rustc_hash::FxHashMap as HashMap;

/// Cascade configuration + the shared accumulator threaded through the recursion.
pub struct Cascade<'a> {
    /// C# `MultipleApplication`: a rule may re-apply to its own output (recurse at the same index
    /// / no applied-rule blocking) rather than only to later rules.
    pub multi_app: bool,
    /// Max total `apply_rule` invocations before the walk bails with partial results (see module
    /// docs). `usize::MAX` = uncapped (C# behavior).
    pub cap: usize,
    work_owner: Option<CascadeWorkOwner<'a>>,
    twins: Option<CascadeTwins<'a>>,
}

struct CascadeWorkOwner<'a> {
    stats: &'a crate::stats::StatsCollector,
    stratum: pg_grammar_model::model::StratumId,
    rules: &'a [pg_grammar_model::model::MRuleId],
    direction: crate::stats::Direction,
}

/// Accumulated output: a dedup set keyed by `K`, preserving first-seen insertion order.
struct Acc<T, K: Hash + Eq> {
    seen: HashMap<K, usize>,
    items: Vec<T>,
    steps: usize,
    /// Set once the cap fires so the caller can report/log truncation (plan: "no silent caps").
    capped: bool,
    memory: pg_fst::work::WordMemory,
    /// Adds attempted so far, those the accumulator kept or not.
    attempts: usize,
    /// Whether a first twin's recursion is running, so no group nests in it.
    recording: bool,
}

impl<T: 'static, K: Hash + Eq> Acc<T, K> {
    fn new() -> Self {
        Acc {
            seen: HashMap::default(),
            items: Vec::new(),
            steps: 0,
            capped: false,
            memory: pg_fst::work::WordMemory::active(),
            attempts: 0,
            recording: false,
        }
    }

    /// C# `HashSet<TData>.Add` under the comparer: insert iff no equal element is present.
    fn add(&mut self, key: K, item: T) {
        self.attempts += 1;
        if let std::collections::hash_map::Entry::Vacant(e) = self.seen.entry(key) {
            if let Some(word) = (&item as &dyn Any).downcast_ref::<crate::word::Word>() {
                if !self
                    .memory
                    .charge(crate::word::bytes::retained_word_bytes(word))
                {
                    self.capped = true;
                    return;
                }
            }
            e.insert(self.items.len());
            self.items.push(item);
        }
    }
}

/// The result of a cascade run: the deduplicated reachable set and whether the work cap fired.
pub struct CascadeOutput<T> {
    pub words: Vec<T>,
    pub capped: bool,
    pub(crate) memory: pg_fst::work::WordMemory,
}

impl<'a> Cascade<'a> {
    pub fn new(multi_app: bool, cap: usize) -> Self {
        Cascade {
            multi_app,
            cap,
            work_owner: None,
            twins: None,
        }
    }

    /// Replay the first twin's recursion for the other twins among one rule's results (see `CascadeTwins`).
    pub(crate) fn with_twins(mut self, twins: CascadeTwins<'a>) -> Self {
        self.twins = Some(twins);
        self
    }

    /// Attribute each successful cascade reservation to the rule it is about to try.
    pub fn with_rule_work_owner(
        mut self,
        stats: Option<&'a crate::stats::StatsCollector>,
        stratum: pg_grammar_model::model::StratumId,
        rules: &'a [pg_grammar_model::model::MRuleId],
        direction: crate::stats::Direction,
    ) -> Self {
        self.work_owner = stats.map(|stats| CascadeWorkOwner {
            stats,
            stratum,
            rules,
            direction,
        });
        self
    }

    /// The twin classes among `results` of one rule application, unless a twin's recursion is already being logged.
    fn twin_group<T: 'static, K: Hash + Eq>(
        &self,
        input: &T,
        results: &[T],
        acc: &Acc<T, K>,
    ) -> Option<CascadeGroup> {
        if acc.recording {
            return None;
        }
        self.twins?.group(input, results)
    }

    /// Run `recurse` for result `result`, the `idx`th of its group: the first twin of a class searches while `acc` logs what it adds, a later one adds the logged words under its own trail, charged `1 + words` work units and never more than the first's search cost.
    fn run_member<T, K, F, R>(
        &self,
        group: &mut Option<CascadeGroup>,
        idx: usize,
        result: &T,
        acc: &mut Acc<T, K>,
        key: &F,
        recurse: R,
    ) where
        T: Clone + 'static,
        K: Hash + Eq,
        F: Fn(&T) -> K,
        R: FnOnce(&mut Acc<T, K>),
    {
        let (Some(twins), Some(group)) = (self.twins, group.as_mut()) else {
            return recurse(acc);
        };
        let Some(class) = group.of[idx] else {
            return recurse(acc);
        };
        let Some(word) = (result as &dyn Any).downcast_ref::<crate::word::Word>() else {
            return recurse(acc);
        };
        match &group.states[class] {
            CascadeState::Dead => recurse(acc),
            CascadeState::Fresh => {
                let spent = twins.budget.work_steps();
                let (steps, attempts, start) = (acc.steps, acc.attempts, acc.items.len());
                acc.recording = true;
                recurse(acc);
                acc.recording = false;
                // Every add the recursion attempted must be an item of its range: an add that a word from before it had already taken would be new under another twin's trail.
                let deduplicated = acc.attempts - attempts != acc.items.len() - start;
                if deduplicated {
                    count_guard(0);
                }
                if acc.capped {
                    count_guard(1);
                }
                let complete = (weakened(GUARD_DEDUP) || !deduplicated)
                    && (weakened(GUARD_CAPPED) || !acc.capped)
                    && !twins.budget.over_budget()
                    && !twins.budget.word_capped()
                    && !pg_fst::work::stopped();
                group.states[class] = if complete {
                    CascadeState::Ready {
                        base: word.trail.clone(),
                        items: start..acc.items.len(),
                        charge: (1 + acc.items.len() - start)
                            .min(twins.budget.work_steps() - spent),
                        steps: acc.steps - steps,
                    }
                } else {
                    CascadeState::Dead
                };
            }
            CascadeState::Ready {
                base,
                items,
                charge,
                steps,
            } => {
                // A replay must not run past the invocation cap that the search would have hit mid-way.
                if acc.steps.saturating_add(*steps) > self.cap {
                    return recurse(acc);
                }
                let charge = if weakened(GUARD_FREE) { 0 } else { *charge };
                let mut charged = 0u64;
                for _ in 0..charge {
                    if !pg_fst::work::consume() {
                        if crate::branch_census::enabled() {
                            crate::branch_census::record_twin_replay(charged);
                        }
                        acc.capped = true;
                        return;
                    }
                    charged += 1;
                }
                if crate::branch_census::enabled() {
                    crate::branch_census::record_twin_replay(charged);
                }
                if twins.observed {
                    let _free =
                        pg_fst::work::active_budget().map(|budget| budget.suspend_counted());
                    recurse(acc);
                } else {
                    count_guard(2);
                    acc.steps += steps;
                    // One item at a time: nothing is copied before the accumulator has charged it.
                    for at in items.clone() {
                        let mut item = acc.items[at].clone();
                        (&mut item as &mut dyn Any)
                            .downcast_mut::<crate::word::Word>()
                            .and_then(|w| {
                                let added = w.trail.steps_since(base)?;
                                w.trail = word.trail.clone();
                                w.trail.push_steps(&added);
                                Some(())
                            })
                            .expect("a recorded item extends the first twin's trail");
                        acc.add(key(&item), item);
                    }
                }
            }
        }
    }

    fn consume_attempt(&self, index: usize) -> bool {
        let _owner = self.work_owner.as_ref().map(|owner| {
            owner.stats.time_enter(
                crate::stats::ObjectKind::MorphRule,
                owner.stratum,
                owner.rules[index].0,
                crate::stats::ALLOMORPH_NONE,
                owner.direction,
            )
        });
        let ok = pg_fst::work::consume();
        if ok && self.twins.is_some() && crate::branch_census::enabled() {
            crate::branch_census::record_cascade_work(1);
        }
        ok
    }

    /// Port of `LinearRuleCascade.Apply` (LinearRuleCascade.cs:25-56).
    pub fn linear<T, K, A, F>(
        &self,
        rule_count: usize,
        input: T,
        apply_rule: &A,
        key: &F,
    ) -> CascadeOutput<T>
    where
        T: Clone + 'static,
        K: Hash + Eq,
        A: Fn(usize, &T) -> Vec<T>,
        F: Fn(&T) -> K,
    {
        self.linear_at(input, &|_| 0..rule_count, apply_rule, key)
    }

    /// `linear` where `positions` names, per input, the ascending rule indices worth attempting; the rest are never attempted or charged.
    pub fn linear_at<T, K, A, F, C, I>(
        &self,
        input: T,
        positions: &C,
        apply_rule: &A,
        key: &F,
    ) -> CascadeOutput<T>
    where
        T: Clone + 'static,
        K: Hash + Eq,
        A: Fn(usize, &T) -> Vec<T>,
        F: Fn(&T) -> K,
        C: Fn(&T) -> I,
        I: IntoIterator<Item = usize>,
    {
        let mut acc = Acc::new();
        self.linear_rec(&input, 0, positions, apply_rule, key, &mut acc);
        CascadeOutput {
            words: acc.items,
            capped: acc.capped,
            memory: acc.memory,
        }
    }

    /// `LinearRuleCascade.ApplyRules` -- returns `true` iff no rule applied at or after `rule_index`.
    #[allow(clippy::too_many_arguments)]
    fn linear_rec<T, K, A, F, C, I>(
        &self,
        input: &T,
        rule_index: usize,
        positions: &C,
        apply_rule: &A,
        key: &F,
        acc: &mut Acc<T, K>,
    ) -> bool
    where
        T: Clone + 'static,
        K: Hash + Eq,
        A: Fn(usize, &T) -> Vec<T>,
        F: Fn(&T) -> K,
        C: Fn(&T) -> I,
        I: IntoIterator<Item = usize>,
    {
        for i in positions(input).into_iter().filter(|&i| i >= rule_index) {
            if acc.steps >= self.cap || !self.consume_attempt(i) {
                acc.capped = true;
                return false;
            }
            acc.steps += 1;
            let results = apply_rule(i, input);
            let mut applied = false;
            for result in results {
                // avoid infinite loop (LinearRuleCascade.cs:40)
                if !self.multi_app || key(input) != key(&result) {
                    let next = if self.multi_app { i } else { i + 1 };
                    if self.linear_rec(&result, next, positions, apply_rule, key, acc) {
                        acc.add(key(&result), result);
                    }
                } else {
                    acc.add(key(&result), result);
                }
                applied = true;
            }
            if applied {
                return false;
            }
        }
        true
    }

    /// Port of `PermutationRuleCascade.Apply` (PermutationRuleCascade.cs:25-44): index-ordered
    /// subsets, every intermediate result added.
    pub fn permutation<T, K, A, F>(
        &self,
        rule_count: usize,
        input: T,
        apply_rule: &A,
        key: &F,
    ) -> CascadeOutput<T>
    where
        T: Clone + 'static,
        K: Hash + Eq,
        A: Fn(usize, &T) -> Vec<T>,
        F: Fn(&T) -> K,
    {
        self.permutation_prepared(
            rule_count,
            input,
            &|_, _, _| (),
            &|i, w, &()| apply_rule(i, w),
            key,
        )
    }

    pub fn permutation_prepared<T, K, P, A, F, B>(
        &self,
        rule_count: usize,
        input: T,
        prepare: &B,
        apply_rule: &A,
        key: &F,
    ) -> CascadeOutput<T>
    where
        T: Clone + 'static,
        K: Hash + Eq,
        A: Fn(usize, &T, &P) -> Vec<T>,
        F: Fn(&T) -> K,
        B: Fn(&T, usize, Option<&[bool]>) -> P,
    {
        self.permutation_at(
            rule_count,
            input,
            &|_| 0..rule_count,
            prepare,
            apply_rule,
            key,
        )
    }

    /// `permutation_prepared` where `positions` names, per input, the rule indices worth attempting (ascending); the rest are never attempted or charged.
    pub fn permutation_at<T, K, P, A, F, B, C, I>(
        &self,
        _rule_count: usize,
        input: T,
        positions: &C,
        prepare: &B,
        apply_rule: &A,
        key: &F,
    ) -> CascadeOutput<T>
    where
        T: Clone + 'static,
        K: Hash + Eq,
        A: Fn(usize, &T, &P) -> Vec<T>,
        F: Fn(&T) -> K,
        B: Fn(&T, usize, Option<&[bool]>) -> P,
        C: Fn(&T) -> I,
        I: IntoIterator<Item = usize>,
    {
        let mut acc = Acc::new();
        self.permutation_rec(positions, &input, 0, prepare, apply_rule, key, &mut acc);
        CascadeOutput {
            words: acc.items,
            capped: acc.capped,
            memory: acc.memory,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn permutation_rec<T, K, P, A, F, B, C, I>(
        &self,
        positions: &C,
        input: &T,
        rule_index: usize,
        prepare: &B,
        apply_rule: &A,
        key: &F,
        acc: &mut Acc<T, K>,
    ) where
        T: Clone + 'static,
        K: Hash + Eq,
        A: Fn(usize, &T, &P) -> Vec<T>,
        F: Fn(&T) -> K,
        B: Fn(&T, usize, Option<&[bool]>) -> P,
        C: Fn(&T) -> I,
        I: IntoIterator<Item = usize>,
    {
        let prepared = prepare(input, rule_index, None);
        for i in positions(input).into_iter().filter(|&i| i >= rule_index) {
            if acc.steps >= self.cap || !self.consume_attempt(i) {
                acc.capped = true;
                return;
            }
            acc.steps += 1;
            let results = apply_rule(i, input, &prepared);
            let mut group = self.twin_group(input, &results, acc);
            for (idx, result) in results.into_iter().enumerate() {
                // avoid infinite loop (PermutationRuleCascade.cs:39)
                if !self.multi_app || key(input) != key(&result) {
                    let next = if self.multi_app { i } else { i + 1 };
                    self.run_member(&mut group, idx, &result, acc, key, |acc| {
                        self.permutation_rec(
                            positions, &result, next, prepare, apply_rule, key, acc,
                        )
                    });
                }
                acc.add(key(&result), result);
            }
        }
    }

    /// Port of `CombinationRuleCascade.Apply` (CombinationRuleCascade.cs:25-54): recurse from rule
    /// 0 each level, skipping already-applied rules (tracked in `applied` — `None` when
    /// `multi_app`, so nothing is blocked). This is the unordered k!-walk over rule subsets.
    pub fn combination<T, K, A, F>(
        &self,
        rule_count: usize,
        input: T,
        apply_rule: &A,
        key: &F,
    ) -> CascadeOutput<T>
    where
        T: Clone + 'static,
        K: Hash + Eq,
        A: Fn(usize, &T) -> Vec<T>,
        F: Fn(&T) -> K,
    {
        self.combination_at(
            rule_count,
            input,
            &|_| 0..rule_count,
            &|_, _, _| (),
            &|i, w, &()| apply_rule(i, w),
            key,
        )
    }

    /// `combination_prepared` where `positions` names, per input, the rule indices worth attempting (ascending); the rest are never attempted or charged.
    pub fn combination_at<T, K, P, A, F, B, C, I>(
        &self,
        rule_count: usize,
        input: T,
        positions: &C,
        prepare: &B,
        apply_rule: &A,
        key: &F,
    ) -> CascadeOutput<T>
    where
        T: Clone + 'static,
        K: Hash + Eq,
        A: Fn(usize, &T, &P) -> Vec<T>,
        F: Fn(&T) -> K,
        B: Fn(&T, usize, Option<&[bool]>) -> P,
        C: Fn(&T) -> I,
        I: IntoIterator<Item = usize>,
    {
        let mut acc = Acc::new();
        // C#: `!MultipleApplication ? new HashSet<int>() : null`.
        let applied: Option<Vec<bool>> = if self.multi_app {
            None
        } else {
            Some(vec![false; rule_count])
        };
        self.combination_rec(
            &input, applied, positions, prepare, apply_rule, key, &mut acc,
        );
        CascadeOutput {
            words: acc.items,
            capped: acc.capped,
            memory: acc.memory,
        }
    }

    pub fn combination_prepared<T, K, P, A, F, B>(
        &self,
        rule_count: usize,
        input: T,
        prepare: &B,
        apply_rule: &A,
        key: &F,
    ) -> CascadeOutput<T>
    where
        T: Clone + 'static,
        K: Hash + Eq,
        A: Fn(usize, &T, &P) -> Vec<T>,
        F: Fn(&T) -> K,
        B: Fn(&T, usize, Option<&[bool]>) -> P,
    {
        self.combination_at(
            rule_count,
            input,
            &|_| 0..rule_count,
            prepare,
            apply_rule,
            key,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn combination_rec<T, K, P, A, F, B, C, I>(
        &self,
        input: &T,
        applied: Option<Vec<bool>>,
        positions: &C,
        prepare: &B,
        apply_rule: &A,
        key: &F,
        acc: &mut Acc<T, K>,
    ) where
        T: Clone + 'static,
        K: Hash + Eq,
        A: Fn(usize, &T, &P) -> Vec<T>,
        F: Fn(&T) -> K,
        B: Fn(&T, usize, Option<&[bool]>) -> P,
        C: Fn(&T) -> I,
        I: IntoIterator<Item = usize>,
    {
        let prepared = prepare(input, 0, applied.as_deref());
        for i in positions(input) {
            if applied.as_ref().is_none_or(|a| !a[i]) {
                if acc.steps >= self.cap || !self.consume_attempt(i) {
                    acc.capped = true;
                    return;
                }
                acc.steps += 1;
                let results = apply_rule(i, input, &prepared);
                let mut group = self.twin_group(input, &results, acc);
                for (idx, result) in results.into_iter().enumerate() {
                    // avoid infinite loop (CombinationRuleCascade.cs:41)
                    if key(input) != key(&result) {
                        let next = applied.as_ref().map(|a| {
                            let mut a2 = a.clone();
                            a2[i] = true;
                            a2
                        });
                        self.run_member(&mut group, idx, &result, acc, key, |acc| {
                            self.combination_rec(
                                &result, next, positions, prepare, apply_rule, key, acc,
                            )
                        });
                    }
                    acc.add(key(&result), result);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
