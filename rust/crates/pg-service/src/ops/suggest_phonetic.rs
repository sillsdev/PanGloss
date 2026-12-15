//! The phonetic tiers of `suggest` (PanGloss #1188): words from the grammar's own pairs, claimed in the request's one seen-set, sorted `(tier, cost, word)`.

use std::cell::RefCell;
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashSet};

use pg_rules::phonetic_candidates::{mixed, PhoneticGenerator};

#[cfg(feature = "screen")]
use crate::candidates::is_mark;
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
    /// Every letter the grammar's pairs name, when each pair side is exactly one non-mark character; `None` when any side is longer, empty or a mark. A change of one such letter is one unit substitution of the word, so every tier 1.5 word is within two edits of it.
    #[cfg(feature = "screen")]
    letters: Option<Vec<String>>,
}

#[cfg(feature = "screen")]
/// The distinct sides of the session's pairs when every one is a single non-mark character.
fn single_letters(session: &Session) -> Option<Vec<String>> {
    let mut out: Vec<String> = Vec::new();
    for pair in &session.phonetic_pairs().pairs {
        for side in [&pair.from, &pair.to] {
            let mut chars = side.chars();
            match (chars.next(), chars.next()) {
                (Some(c), None) if !is_mark(c) => {
                    if !out.contains(side) {
                        out.push(side.clone());
                    }
                }
                _ => return None,
            }
        }
    }
    Some(out)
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
            #[cfg(feature = "screen")]
            letters: single_letters(session),
        })
    }

    /// Whether the edit-2 ball decides tier 1.5 exactly: every pair side is one letter that the ball's alphabet holds, and the word carries no mark, so each tier 1.5 word is within two unit edits of the word and a word outside the ball cannot be one. A multi-letter, empty or geminate side says no, and so does a mark in the word: an edit unit is a base with its marks, and a changed base would have to be an alphabet unit with those marks. The tier is then screened candidate by candidate.
    #[cfg(feature = "screen")]
    pub(super) fn ball_decides(&self, word: &str, alphabet: &Alphabet) -> bool {
        let marked = crate::candidates::lower_nfd(word).chars().any(is_mark);
        !marked
            && self
                .letters
                .as_ref()
                .is_some_and(|l| l.iter().all(|c| alphabet.unit_list().contains(c)))
    }

    /// Without the screen there is no ball.
    #[cfg(not(feature = "screen"))]
    pub(super) fn ball_decides(&self, _word: &str, _alphabet: &Alphabet) -> bool {
        false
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

    /// Tier 1.5 with a cost table: `two` (the two-change words) and every mixed word the seen-set has not taken at its cheapest, by (cost, word), read lazily. Each parent's ordinary edits are listed and sorted on their own, and a heap merges the lists, so a search that ends early claims only the words it read. A word several parents reach comes out at its cheapest cost, once.
    pub(super) fn costed_lazy<'a>(
        &'a self,
        alphabet: &'a Alphabet,
        asked: &'a Asked,
        table: &'a CostTable,
        max_cost: Option<u64>,
        mut two: Vec<Candidate>,
    ) -> impl Iterator<Item = Candidate> + 'a {
        two.sort_by(|a, b| (a.cost, &a.word).cmp(&(b.cost, &b.word)));
        let lists: Vec<Vec<(u64, String)>> = self
            .parents
            .iter()
            .map(|parent| {
                let row = units(parent);
                let mut list: Vec<(u64, String)> = Vec::new();
                edit1_with(&row, alphabet, &mut |word, op| {
                    let cost = PHONETIC_COST + table.cost(op);
                    if max_cost.is_none_or(|m| cost <= m) {
                        list.push((cost, word));
                    }
                });
                list.sort_by(|a, b| (&a.1, a.0).cmp(&(&b.1, b.0)));
                list.dedup_by(|later, first| later.1 == first.1);
                list.sort();
                list
            })
            .collect();
        let mut heap: BinaryHeap<Reverse<(u64, String, usize, usize)>> = BinaryHeap::new();
        for (at, list) in lists.iter().enumerate() {
            if let Some((cost, word)) = list.first() {
                heap.push(Reverse((*cost, word.clone(), at, 0)));
            }
        }
        let mut two = two.into_iter().peekable();
        std::iter::from_fn(move || {
            // Drop the heap's words the seen-set holds before comparing it with the two-change list.
            while let Some(Reverse((_, word, at, pos))) = heap.peek() {
                if !asked.borrow().contains(word) {
                    break;
                }
                let (at, pos) = (*at, *pos + 1);
                heap.pop();
                if let Some((cost, word)) = lists[at].get(pos) {
                    heap.push(Reverse((*cost, word.clone(), at, pos)));
                }
            }
            let mixed_first = match (heap.peek(), two.peek()) {
                (None, None) => return None,
                (Some(_), None) => true,
                (None, Some(_)) => false,
                (Some(Reverse((cost, word, _, _))), Some(t)) => (*cost, word) < (t.cost, &t.word),
            };
            if !mixed_first {
                return two.next();
            }
            let Reverse((cost, word, at, pos)) = heap.pop()?;
            if let Some((next_cost, next)) = lists[at].get(pos + 1) {
                heap.push(Reverse((*next_cost, next.clone(), at, pos + 1)));
            }
            asked.borrow_mut().insert(word.clone());
            Some(candidate(word, 2, cost))
        })
    }

    /// The eager form of [`Self::costed_lazy`] as it was before it: the oracle its order and set are tested against.
    #[cfg(all(test, feature = "screen"))]
    fn costed_eager(
        &self,
        alphabet: &Alphabet,
        asked: &Asked,
        table: &CostTable,
        max_cost: Option<u64>,
        mut two: Vec<Candidate>,
    ) -> Vec<Candidate> {
        let mut best: std::collections::HashMap<String, u64> = std::collections::HashMap::new();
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
        two.extend(list);
        two.sort_by(|a, b| (a.cost, &a.word).cmp(&(b.cost, &b.word)));
        two
    }
}

#[cfg(all(test, feature = "screen"))]
mod tests {
    use std::cell::RefCell;
    use std::collections::HashSet;

    use pg_parse::EngineConfig;
    use serde_json::json;

    use super::*;
    use crate::cost_table::CostTableWire;

    const GRAMMAR: &str = include_str!("../../tests/data/suggest-phonetic.xml");

    fn table(value: serde_json::Value) -> std::sync::Arc<CostTable> {
        serde_json::from_value::<CostTableWire>(value)
            .unwrap()
            .compiled()
            .unwrap()
    }

    fn tables() -> Vec<std::sync::Arc<CostTable>> {
        let defaults = json!({"sub": 1.0, "ins": 1.0, "del": 1.0, "trans": 1.0});
        let head = |id: &str| json!({"schema": "pangloss.costTable", "schemaVersion": 1, "id": id, "version": "1", "source": "user"});
        let mut unit = head("u");
        unit["defaultCosts"] = defaults.clone();
        // Costs that differ by letter, so one word reached from two parents has two prices and the cheaper wins.
        let mut mixed = head("m");
        mixed["defaultCosts"] = json!({"sub": 0.7, "ins": 0.9, "del": 0.4, "trans": 0.5});
        mixed["sub"] = json!({"k": {"c": 0.0, "t": 0.2}, "c": {"h": 0.2}, "a": {"t": 0.3}});
        mixed["ins"] = json!({"a": 0.1, "h": 0.1});
        mixed["del"] = json!({"c": 0.0, "h": 0.2});
        vec![table(unit), table(mixed)]
    }

    fn setup(word: &str) -> (Session, Alphabet) {
        let session =
            Session::open_hc_xml(GRAMMAR, EngineConfig::cli().with_guess(Some(true))).unwrap();
        let alphabet = Alphabet::new(["a", "t", "k", "c", "h", "ch"]);
        let _ = word;
        (session, alphabet)
    }

    fn seen(word: &str) -> Asked {
        RefCell::new(HashSet::from([word.to_string()]))
    }

    /// The lazy table path reads the same words in the same order at the same costs as the eager one it replaces, for every cost table and `maxCost`.
    #[test]
    fn the_lazy_costed_tier_is_the_eager_one_in_order_and_cost() {
        let mut compared = 0;
        for word in ["cac", "chat", "hhh", "tak", "cchh", "ktc", "hacah"] {
            let (session, alphabet) = setup(word);
            for table in tables() {
                for max_cost in [None, Some(2 * UNIT), Some(UNIT + UNIT / 2), Some(0)] {
                    let mut eager_side = Phonetic::new(&session).unwrap();
                    let asked_eager = seen(word);
                    eager_side.first_tier(word, &asked_eager, max_cost);
                    let (two, _) = eager_side.two_changes(word, &asked_eager, max_cost);
                    let want =
                        eager_side.costed_eager(&alphabet, &asked_eager, &table, max_cost, two);

                    let mut lazy_side = Phonetic::new(&session).unwrap();
                    let asked_lazy = seen(word);
                    lazy_side.first_tier(word, &asked_lazy, max_cost);
                    let (two, _) = lazy_side.two_changes(word, &asked_lazy, max_cost);
                    let got: Vec<Candidate> = lazy_side
                        .costed_lazy(&alphabet, &asked_lazy, &table, max_cost, two)
                        .collect();

                    let rows = |l: &[Candidate]| -> Vec<(String, u64, u8)> {
                        l.iter()
                            .map(|c| (c.word.clone(), c.cost, c.edits))
                            .collect()
                    };
                    assert_eq!(rows(&got), rows(&want), "{word} {max_cost:?}");
                    assert_eq!(*asked_lazy.borrow(), *asked_eager.borrow(), "{word}");
                    compared += got.len();
                }
            }
        }
        assert!(compared > 500, "{compared} words compared");
    }

    /// A word two parents reach at two prices comes out once, at the cheaper price, and its claim is the only one.
    #[test]
    fn a_word_two_parents_reach_comes_out_once_at_its_cheapest_cost() {
        let (session, alphabet) = setup("cac");
        let table = tables().pop().unwrap();
        let mut p = Phonetic::new(&session).unwrap();
        let asked = seen("cac");
        p.first_tier("cac", &asked, None);
        assert!(p.parents.len() > 1, "{:?}", p.parents);
        let got: Vec<Candidate> = p
            .costed_lazy(&alphabet, &asked, &table, None, Vec::new())
            .collect();
        let distinct: HashSet<&String> = got.iter().map(|c| &c.word).collect();
        assert_eq!(distinct.len(), got.len());
        assert!(got
            .windows(2)
            .all(|w| (w[0].cost, &w[0].word) < (w[1].cost, &w[1].word)));
    }

    /// A request that ends inside tier 1.5 claims only the words it read; the eager list claimed them all up front.
    #[test]
    fn the_lazy_costed_tier_claims_only_the_words_it_reads() {
        let (session, alphabet) = setup("cac");
        let table = tables().remove(0);
        let mut p = Phonetic::new(&session).unwrap();
        let asked = seen("cac");
        p.first_tier("cac", &asked, None);
        let before = asked.borrow().len();
        let mut tier = p.costed_lazy(&alphabet, &asked, &table, None, Vec::new());
        let read: Vec<Candidate> = tier.by_ref().take(5).collect();
        assert_eq!(read.len(), 5);
        assert_eq!(asked.borrow().len() - before, 5);
        let rest = tier.count();
        assert!(rest > 50, "{rest} more words stood unread");
    }
}
