//! `suggest` with a cost table: the tiers are made and verified one at a time (#1259).

use web_time::{Duration, Instant};

use super::suggest_phonetic::{self, Asked, Phonetic};
use super::{pool_cut_reason, Costing, Search};
use crate::candidates::{self, Alphabet};

#[cfg(test)]
thread_local! {
    /// A test's deterministic budget: each verification and each edit-2 parent expanded spends one tick, and none left is the deadline. `None` is no budget.
    pub(super) static TICKS: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
}

/// Spends a tick; true when the test's budget is already spent. Never true outside a test.
#[cfg(test)]
pub(super) fn out_of_ticks() -> bool {
    TICKS.with(|ticks| match ticks.get() {
        Some(0) => true,
        Some(left) => {
            ticks.set(Some(left - 1));
            false
        }
        None => false,
    })
}

#[cfg(not(test))]
pub(super) fn out_of_ticks() -> bool {
    false
}

/// What the costed tiers read from the request: the searched word, the alphabet, the tier-0 words, and the limits.
pub(super) struct Tiers<'a> {
    pub(super) word: &'a str,
    pub(super) alphabet: &'a Alphabet,
    pub(super) seen: &'a std::collections::HashSet<String>,
    pub(super) max_edits: u64,
    pub(super) max_cost: Option<u64>,
    pub(super) asked: &'a Asked,
}

/// Runs the edit-1, tier-1.5 and edit-2 tiers with `costing`, each verified before the next is generated. The caller reads the answer off `search`.
pub(super) fn run(
    search: &mut Search<'_>,
    costing: &Costing,
    tiers: &Tiers<'_>,
    phonetic: Option<&Phonetic<'_>>,
) {
    let Tiers {
        word,
        alphabet,
        seen,
        max_edits,
        max_cost,
        asked,
    } = *tiers;
    // Tier by tier (#1259): edit 1 is costed and verified before any edit-2 word is made, so a table never spends the deadline ahead of the first answers.
    let one = candidates::costed_edit1(word, alphabet, seen, &costing.table, max_cost);
    let mut edit1 = one.candidates.clone();
    let second_tier_ran = phonetic.is_some() && max_edits >= 2;
    if phonetic.is_some() {
        // Edit-1 drops the words tier 0.5 took and takes the rest.
        let mut taken = asked.borrow_mut();
        edit1.retain(|c| taken.insert(c.word.clone()));
    }
    if !search.run_tier(edit1.into_iter(), max_edits >= 2) || max_edits < 2 {
        return;
    }
    if second_tier_ran {
        // Tier 1.5: two phonetic changes, then one plus an ordinary edit, cheapest first. Its words are no longer edit-2 words.
        search.drop_ball();
        let p = phonetic.expect("tier 1.5 needs the phonetic tiers");
        let (mut tier, cut) = p.two_changes(word, asked, max_cost);
        if cut {
            search.note(suggest_phonetic::TWO_CHANGES_CAPPED.to_string());
        }
        tier.extend(p.mixed_costed(alphabet, asked, &costing.table, max_cost));
        tier.sort_by(|a, b| (a.cost, &a.word).cmp(&(b.cost, &b.word)));
        if !search.run_tier(tier.into_iter(), true) {
            return;
        }
    }
    // Edit 2 is made only now. Generation may take half of the time left, so the other half verifies the cheapest words it found.
    if search.stop_now() {
        return;
    }
    let (bounds, generation_ends) = (search.bounds, Instant::now() + search.remaining() / 2);
    let pool = candidates::costed_edit2(
        alphabet,
        seen,
        &costing.table,
        &one,
        candidates::CostLimits {
            max_cost,
            max_edits: max_edits as u8,
            cap: costing.pool_cap,
        },
        &mut || bounds.is_cancelled() || Instant::now() >= generation_ends || out_of_ticks(),
    );
    if pool.capped {
        search.note("cost_candidates_capped".to_string());
    }
    if pool.stopped {
        search.note("cost_generation_stopped".to_string());
    }
    search.pool_cut = pool_cut_reason(pool.capped, pool.stopped, bounds.is_cancelled());
    let mut edit2 = pool.candidates;
    if phonetic.is_some() {
        edit2.retain(|c| !asked.borrow().contains(&c.word));
    }
    if edit2.is_empty() {
        return;
    }
    search.ball_screen(word, alphabet, 2, Duration::MAX);
    search.run_tier(edit2.into_iter(), false);
}
