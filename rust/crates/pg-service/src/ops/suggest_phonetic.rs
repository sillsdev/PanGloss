//! The phonetic tiers of `suggest` (PanGloss #1188): words from the grammar's own pairs, claimed in the request's one seen-set, sorted `(tier, cost, word)`.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use pg_rules::phonetic_candidates::{mixed, PhoneticGenerator};

use crate::candidates::{edit1_with, units, Alphabet, Candidate, Kind};
use crate::cost_table::{CostTable, UNIT};
use crate::session::Session;

/// What one phonetic change costs: half an ordinary edit at the default price, whatever the cost table says (the table prices keyboard slips only, ADR 0022). A mixed candidate adds its ordinary edit's cost, and `maxCost` bounds the whole.
pub(super) const PHONETIC_COST: u64 = UNIT / 2;

/// `limits` code: the grammar had more one-change words than a screen chunk, and the best ones were kept.
pub(super) const ONE_CHANGE_CAPPED: &str = "phonetic_one_change_capped";

/// `limits` code: the grammar had more two-change words than the cap, and the best ones were kept.
pub(super) const TWO_CHANGES_CAPPED: &str = "phonetic_two_changes_capped";

/// `limits`: the longest one-change list kept.
pub(super) use pg_rules::phonetic_candidates::ONE_CHANGE_CAP;
/// `limits`: the longest two-change list kept.
pub(super) use pg_rules::phonetic_candidates::TWO_CHANGE_CAP;

/// The static part of the phonetic contract: the pair sources, the skip reasons and the `limits` codes. What one grammar derived is in the `inventory` answer's `phonetic` block.
pub(super) fn describe() -> serde_json::Value {
    serde_json::json!({
        "pairSources": pg_rules::phonetic_pairs::PairSource::ALL.map(|s| s.as_str()),
        "skipReasons": pg_rules::phonetic_pairs::SkipReason::CODES,
        "limitCodes": [ONE_CHANGE_CAPPED, TWO_CHANGES_CAPPED],
        "perGrammar": "inventory",
    })
}

/// The seen-set of one request and language group: every word a tier has taken, shared by handle so a lazy tier can claim words between items.
pub(super) type Asked = RefCell<HashSet<String>>;

/// The generator for one request, and the one-change words it made.
pub(super) struct Phonetic<'s> {
    generator: PhoneticGenerator<'s>,
    /// Tier 0.5's words in order, before the seen-set cut them: the parents of tier 1.5's mixed part.
    parents: Vec<String>,
}

fn candidate(word: String, edits: u8, cost: u64) -> Candidate {
    Candidate {
        word,
        kind: Kind::Phonetic,
        edits,
        cost,
    }
}

impl<'s> Phonetic<'s> {
    /// The generator over the session's grammar; `None` for a grammar that states no pair, which has no phonetic tiers.
    pub(super) fn new(session: &'s Session) -> Option<Self> {
        let generator = PhoneticGenerator::new(session.grammar(), session.phonetic_pairs());
        (!generator.is_empty()).then(|| Self {
            generator,
            parents: Vec::new(),
        })
    }

    /// Whether tier 1.5 has anything to start from.
    pub(super) fn has_second_tier(&self) -> bool {
        !self.parents.is_empty()
    }

    /// Tier 0.5: every one-change word the seen-set has not taken, in generator order, and whether the cap cut the list. Call once, first.
    pub(super) fn first_tier(
        &mut self,
        word: &str,
        asked: &Asked,
        max_cost: Option<u64>,
    ) -> (Vec<Candidate>, bool) {
        let one = self.generator.one_change(word);
        let capped = one.capped();
        self.parents = one.candidates.iter().map(|c| c.word.clone()).collect();
        if max_cost.is_some_and(|m| PHONETIC_COST > m) {
            return (Vec::new(), capped);
        }
        let mut taken = asked.borrow_mut();
        let list = one
            .candidates
            .into_iter()
            .filter(|c| taken.insert(c.word.clone()))
            .map(|c| candidate(c.word, 1, PHONETIC_COST))
            .collect();
        (list, capped)
    }

    /// Tier 1.5, first part: every two-change word the seen-set has not taken, in generator order, and whether the cap cut the list.
    pub(super) fn two_changes(
        &self,
        word: &str,
        asked: &Asked,
        max_cost: Option<u64>,
    ) -> (Vec<Candidate>, bool) {
        let two = self.generator.two_changes(word);
        let capped = two.capped();
        if max_cost.is_some_and(|m| 2 * PHONETIC_COST > m) {
            return (Vec::new(), capped);
        }
        let mut taken = asked.borrow_mut();
        let list = two
            .candidates
            .into_iter()
            .filter(|c| taken.insert(c.word.clone()))
            .map(|c| candidate(c.word, 2, 2 * PHONETIC_COST))
            .collect();
        (list, capped)
    }

    /// Tier 1.5, second part, without a cost table: each one-change word expanded by one ordinary edit, one parent at a time as the caller reads, so a search that ends early never pays for the rest. Every ordinary edit costs one unit, so the order is parent order, then generation order.
    pub(super) fn mixed_lazy<'a>(
        &'a self,
        alphabet: &'a Alphabet,
        asked: &'a Asked,
    ) -> impl Iterator<Item = Candidate> + 'a {
        let unit = u32::try_from(UNIT).expect("a unit fits in 32 bits");
        mixed(
            &self.parents,
            move |parent| {
                let row = units(parent);
                let mut out = Vec::new();
                edit1_with(&row, alphabet, &mut |word, _| out.push((word, unit)));
                out
            },
            asked,
        )
        .map(|(word, edit)| candidate(word, 2, PHONETIC_COST + u64::from(edit)))
    }

    /// Tier 1.5, second part, with a cost table: every mixed word the seen-set has not taken at its cheapest, by (cost, word). The table prices the ordinary edit, so the order needs all of them.
    pub(super) fn mixed_costed(
        &self,
        alphabet: &Alphabet,
        asked: &Asked,
        table: &CostTable,
        max_cost: Option<u64>,
    ) -> Vec<Candidate> {
        let mut best: HashMap<String, u64> = HashMap::new();
        {
            let taken = asked.borrow();
            for parent in &self.parents {
                let row = units(parent);
                edit1_with(&row, alphabet, &mut |word, op| {
                    let cost = PHONETIC_COST + table.cost(op);
                    if max_cost.is_some_and(|m| cost > m) || taken.contains(&word) {
                        return;
                    }
                    let held = best.entry(word).or_insert(cost);
                    *held = (*held).min(cost);
                });
            }
        }
        let mut list: Vec<Candidate> = best
            .into_iter()
            .map(|(word, cost)| candidate(word, 2, cost))
            .collect();
        list.sort_by(|a, b| (a.cost, &a.word).cmp(&(b.cost, &b.word)));
        asked
            .borrow_mut()
            .extend(list.iter().map(|c| c.word.clone()));
        list
    }
}
