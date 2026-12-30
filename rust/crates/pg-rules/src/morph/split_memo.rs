//! Compound rows: the splits one parse has found with a compounding rule, so the rule does not search an equal shape again.
//! Listed in docs/development/memoization-exceptions.md.
//!
//! A row is each head shape with its resolved first member, under (rule, stratum, whole shape); `Shape` equality covers every
//! column (kinds, segments, optional, iterative and pinned marks, features, segment sets, rewrite and variable marks). Why the
//! key is enough, input by input of the split:
//!
//! - rule, stratum and shape are the key; the rule's table, matchers and options come with the rule.
//! - The word's syntactic features gate the rule and give the output its features. Both are worked out for every arriving word, and
//!   the row holds neither. Everything else on a head output is cloned from the arriving word.
//! - The first member starts from a new word: its lexicon lookup and affixed pass read only the stratum, the shape and the
//!   rule, never the head word.
//! - The lexicon, supplied roots, lexical-entry and rule selectors and guess options are fixed for one parse, and the memo lives
//!   in that parse's `CompoundMemos`.
//! - Stem count and rule application limits are checked by the caller before the split.
//! - Only analysis reads a row. A tree trace never does. Under a recorder, statistics or partials a repeat pays the row and then
//!   searches again with its reservations suspended.
//!
//! A repeat is charged one unit and one per split, never more than the search costs, and nothing is kept from a search that was
//! stopped or not paid for.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use pg_fst::work::{chunk, MemoTable, OptionalGenCache, WorkBudget};
use pg_grammar_model::model::{MRuleId, StratumId};
use pg_shape::Shape;

use crate::word::bytes::estimate_word_bytes;
use crate::word::Word;

type Key = (MRuleId, StratumId, Shape);

/// One split: the head's shape and the resolved first member.
pub(super) type Split = (Shape, Word);

thread_local! {
    static REUSES: Cell<u64> = const { Cell::new(0) };
}

/// How many splits this thread took from a row; a test reads it before and after a parse.
pub fn reuses() -> u64 {
    REUSES.with(Cell::get)
}

/// One parse's rows in a shared two-generation bounded cache.
pub struct SplitMemo(RefCell<OptionalGenCache<Key, Rc<[Split]>>>);

impl Default for SplitMemo {
    fn default() -> Self {
        Self::new(None)
    }
}

/// The bytes one row holds, its shapes counted as if held here alone.
fn row_bytes(shape: &Shape, row: &[Split]) -> usize {
    let slice = chunk(std::mem::size_of_val(row));
    row.iter().fold(
        slice.saturating_add(shape.heap_bytes()),
        |bytes, (head, member)| {
            bytes
                .saturating_add(head.heap_bytes())
                .saturating_add(member.shape.heap_bytes())
                .saturating_add(estimate_word_bytes(member))
        },
    )
}

impl SplitMemo {
    /// Creates a compound-row memo backed by `memory`'s optional memo pool cap.
    pub fn new(memory: Option<WorkBudget>) -> Self {
        Self(RefCell::new(OptionalGenCache::with_budget(
            MemoTable::SplitMemo,
            memory,
        )))
    }

    /// The row of `word`'s shape under `rule`, charged to the word; `Some(None)` when the work budget ran out paying for it.
    pub(super) fn get(&self, rule: MRuleId, word: &Word) -> Option<Option<Rc<[Split]>>> {
        let key = (rule, word.stratum, word.shape.clone());
        let row = Rc::clone(self.0.borrow().get(&key)?);
        REUSES.with(|c| c.set(c.get() + 1));
        let paid = (0..=row.len()).all(|_| pg_fst::work::consume());
        Some(paid.then_some(row))
    }

    /// Keep what a search of `word`'s shape found.
    pub(super) fn keep(&self, rule: MRuleId, word: &Word, found: &[Word]) {
        // A search the budget cut short is not whole, and one made while work is suspended was not paid for.
        if pg_fst::work::suspended() || pg_fst::work::stopped() {
            return;
        }
        let row: Rc<[Split]> = found
            .iter()
            .filter_map(|w| Some((w.shape.clone(), w.non_heads().last()?.clone())))
            .collect();
        debug_assert_eq!(row.len(), found.len(), "a split has a first member");
        let entry_bytes = row_bytes(&word.shape, &row);
        let key = (rule, word.stratum, word.shape.clone());
        let mut cache = self.0.borrow_mut();
        if cache.contains_key(&key) {
            return;
        }
        cache.insert(key, row, entry_bytes);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pg_shape::{CdBits, CdSet, NodeFlags, ShapeBuilder};

    fn word(n: u32) -> Word {
        let mut builder = ShapeBuilder::new();
        for bit in 0..16 {
            builder.push_segment((n >> bit) & 1);
        }
        Word::new(builder.finish(), StratumId(0))
    }

    /// One unspecified segment over `set`, changed by `mark`.
    fn marked(set: CdSet, mark: impl FnOnce(&mut ShapeBuilder, usize)) -> Word {
        let mut builder = ShapeBuilder::new();
        builder.push_segment_with_lanes_and_set(&[], set);
        let node = builder.len() - 1;
        mark(&mut builder, node);
        Word::new(builder.finish(), StratumId(0))
    }

    #[test]
    fn a_shape_that_differs_in_one_mark_misses() {
        let set = || CdSet::Members(CdBits::from_ids([1]));
        let plain = marked(set(), |_, _| {});
        let memo = SplitMemo::default();
        let mut split = plain.clone();
        split.non_head_unapplied(word(1));
        memo.keep(MRuleId(0), &plain, std::slice::from_ref(&split));
        assert!(memo.get(MRuleId(0), &plain).is_some());

        let flag = |bit| marked(set(), move |b, _| b.set_last_flags(bit));
        let others = [
            ("optional", flag(NodeFlags::OPTIONAL)),
            ("iterative", flag(NodeFlags::ITERATIVE)),
            ("pinned", flag(NodeFlags::PINNED)),
            (
                "segment set",
                marked(CdSet::Members(CdBits::from_ids([2])), |_, _| {}),
            ),
            (
                "rewrite mark",
                marked(set(), |b, node| b.set_generated_full(node, &[0])),
            ),
            (
                "variable mark",
                marked(set(), |b, node| b.set_unresolved_variables(node, &[0])),
            ),
        ];
        let hit: Vec<&str> = others
            .iter()
            .filter(|(_, other)| memo.get(MRuleId(0), other).is_some())
            .map(|(name, _)| *name)
            .collect();
        assert!(hit.is_empty(), "read the row of another shape: {hit:?}");
    }

    #[test]
    fn rows_roll_over_within_budget_and_release_on_drop() {
        let budget = WorkBudget::new(usize::MAX).with_memo_cap(Some(32 * 1024));
        let memo = SplitMemo::new(Some(budget.clone()));
        let mut first_rollover = None;
        let mut last = 0u32;
        for n in 0..1_000 {
            let head = word(n);
            let mut split = head.clone();
            split.non_head_unapplied(word(n));
            let before = memo.0.borrow().rollovers();
            memo.keep(MRuleId(0), &head, std::slice::from_ref(&split));
            let cache = memo.0.borrow();
            assert!(cache.bytes() <= 8 * 1024, "{}", cache.bytes());
            assert_eq!(budget.memo_optional_bytes(), cache.bytes());
            assert_eq!(budget.optional_bytes(), cache.bytes());
            if cache.rollovers() > before {
                if first_rollover.is_none() {
                    first_rollover = Some(n);
                } else {
                    last = n;
                    break;
                }
            }
        }
        assert!(first_rollover.is_some(), "expected two-generation rollover");
        assert!(budget.memo_capped());
        assert!(budget.memo_overflow().has(MemoTable::SplitMemo));
        assert!(memo.get(MRuleId(0), &word(0)).is_none());
        assert!(memo.get(MRuleId(1), &word(last)).is_none());
        assert!(memo.get(MRuleId(0), &word(last)).is_some());
        drop(memo);
        assert_eq!(budget.memo_optional_bytes(), 0);
        assert_eq!(budget.optional_bytes(), 0);
    }

    #[test]
    fn refused_charge_sets_memo_capped_without_latching_word_capped() {
        let budget = WorkBudget::new(usize::MAX)
            .with_word_cap(Some(1))
            .with_memo_cap(Some(8 * 1024));
        let memo = SplitMemo::new(Some(budget.clone()));
        let head = word(1);
        let mut split = head.clone();
        split.non_head_unapplied(word(1));
        memo.keep(MRuleId(0), &head, std::slice::from_ref(&split));
        assert!(memo.get(MRuleId(0), &head).is_none());
        assert!(!budget.word_capped());
        assert!(budget.memo_capped());
        assert!(budget.memo_overflow().has(MemoTable::SplitMemo));
        assert_eq!(budget.memo_optional_bytes(), 0);
        assert_eq!(budget.optional_bytes(), 0);
    }
}
