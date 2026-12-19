//! Restricted HC reparses, one per pin group: the confirm step the cascade analyzer shares.
//!
//! Split out of `confirm` so the cascade does not depend on the quarantined propose-then-confirm
//! machinery (ADR 0019).

use rustc_hash::FxHashSet as HashSet;

use pg_grammar::model::{Grammar, LexEntryId, MRuleId};
use pg_parse::pins::rule_is_allowed;
use pg_parse::{Morpher, ParseOptions, ParseOutcome, ParseRun, WordAnalysis as EngineAnalysis};
use pg_rules::stratum::RuleRef;

/// The one checked restricted reparse, shared by `confirm_batch_impl` and `confirm_pin_groups` so the two entries cannot disagree on whether a word stopped. The stop expression is `ParseOutcome::stop_reasons`, exactly as `confirm_batch_impl` read it before this helper existed; `None` filters mean an unfiltered parse.
pub(crate) fn checked_reparse(
    morpher: &Morpher,
    word: &str,
    lex_entry_filter: Option<&dyn Fn(LexEntryId) -> bool>,
    rule_filter: Option<pg_rules::stratum::RuleFilter>,
    budget: &pg_rules::stratum::WordBudget,
) -> (ParseOutcome, pg_parse::StopReasons) {
    let (outcome, _) = morpher.parse_word_run(
        word,
        &ParseOptions::default(),
        &ParseRun::default()
            .select(lex_entry_filter, rule_filter)
            .budget(budget),
    );
    let stopped = outcome.stop_reasons();
    (outcome, stopped)
}

/// One pin group: the head roots and rule ids a restricted reparse admits. Strata, templates and compounding rules are always allowed (`rule_is_allowed`); non-head roots are not filtered by HC.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PinGroup {
    /// Head roots only. A head root must be in exactly one group of one `confirm_pin_groups` call.
    pub roots: HashSet<LexEntryId>,
    pub rules: HashSet<MRuleId>,
}

/// Result of `confirm_pin_groups` or `confirm_unfiltered`.
pub struct PinnedConfirmation {
    /// Every analysis the reparses returned, concatenated in group order, never de-duplicated: HC's multiset is kept. Empty whenever `stop.any()`.
    pub analyses: Vec<(EngineAnalysis, String, String)>,
    /// The union of the stop flags of every reparse, always computed; `stop.any()` means `analyses` was emptied.
    pub stop: pg_parse::StopReasons,
    /// The allowance's final cumulative work count (`WordBudget::work_steps`), not a sum over groups.
    pub work_steps: u64,
    /// How many reparses ran.
    pub reparses: usize,
}

impl PinnedConfirmation {
    pub const fn incomplete(&self) -> bool {
        self.stop.any()
    }
}

/// Restricted reparses of `word`, one per pin group, sharing the caller's `budget`.
///
/// Groups run in ascending order of their smallest root id (a group without roots sorts last, ties by position), so which groups ran before a cap never depends on hashing. Head roots must be disjoint across groups (asserted): the lexical-entry filter acts only at head lookup, so an analysis headed by root `r` comes from exactly the one reparse whose group holds `r`, with its full multiplicity, and the results are concatenated. Every analysis returned is one plain HC returns for `word`; recall rests on the caller's groups covering a derivation's head root and rules.
///
/// On any stop `analyses` is empty, as on #400's single-word path: a prefix of HC's analyses is never returned. The stop reasons of all groups are unioned. An empty `groups` slice runs no reparse and returns no analyses and no stop; that is not a rejection unless the proposal that produced the groups was itself complete.
///
/// Additive to `confirm_batch`: nothing there changes behaviour.
pub fn confirm_pin_groups(
    g: &Grammar,
    morpher: &Morpher,
    word: &str,
    groups: &[PinGroup],
    budget: &pg_rules::stratum::WordBudget,
) -> PinnedConfirmation {
    let mut result = reparse_groups(g, morpher, word, groups, &mut |_| budget);
    result.work_steps = budget.work_steps() as u64;
    result
}

/// The group loop behind `confirm_pin_groups`; `budget_for(k)` names the allowance of the k-th reparse in run order, so a test can give groups separate allowances. `work_steps` is left 0 for the caller.
fn reparse_groups<'b>(
    g: &Grammar,
    morpher: &Morpher,
    word: &str,
    groups: &[PinGroup],
    budget_for: &mut dyn FnMut(usize) -> &'b pg_rules::stratum::WordBudget,
) -> PinnedConfirmation {
    let mut seen: HashSet<LexEntryId> = HashSet::default();
    for group in groups {
        for root in &group.roots {
            assert!(
                seen.insert(*root),
                "confirm_pin_groups: head root {root:?} is in more than one pin group"
            );
        }
    }
    let mut order: Vec<usize> = (0..groups.len()).collect();
    order.sort_by_key(|&i| {
        (
            groups[i]
                .roots
                .iter()
                .map(|r| r.0)
                .min()
                .unwrap_or(u32::MAX),
            i,
        )
    });

    let mut result = PinnedConfirmation {
        analyses: Vec::new(),
        stop: pg_parse::StopReasons::default(),
        work_steps: 0,
        reparses: 0,
    };
    for (k, i) in order.into_iter().enumerate() {
        let group = &groups[i];
        let lex_entry_filter = |le: LexEntryId| group.roots.contains(&le);
        let rule_filter = |r: RuleRef| rule_is_allowed(g, &group.rules, r);
        let (outcome, stopped) = checked_reparse(
            morpher,
            word,
            Some(&lex_entry_filter),
            Some(&rule_filter),
            budget_for(k),
        );
        result.reparses += 1;
        result.stop = result.stop.union(stopped);
        result.analyses.extend(
            outcome
                .structured
                .into_iter()
                .zip(outcome.analyses)
                .map(|(wa, (join, surface))| (wa, join, surface)),
        );
    }
    if result.stop.any() {
        result.analyses.clear();
    }
    result
}

/// The unfiltered call: one reparse with no lexical or rule filter (plain HC through the same checked helper), for a caller that decides a restricted parse would prune nothing worth a filter.
pub fn confirm_unfiltered(
    morpher: &Morpher,
    word: &str,
    budget: &pg_rules::stratum::WordBudget,
) -> PinnedConfirmation {
    let (outcome, stop) = checked_reparse(morpher, word, None, None, budget);
    PinnedConfirmation {
        analyses: if stop.any() {
            Vec::new()
        } else {
            outcome
                .structured
                .into_iter()
                .zip(outcome.analyses)
                .map(|(wa, (join, surface))| (wa, join, surface))
                .collect()
        },
        stop,
        work_steps: budget.work_steps() as u64,
        reparses: 1,
    }
}

#[cfg(test)]
mod tests;
