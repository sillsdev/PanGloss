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

use pg_grammar_model::model::{MRuleId, StratumId};
use pg_shape::Shape;
use rustc_hash::FxHashMap;

use crate::word::bytes::estimate_word_bytes;
use crate::word::Word;

/// The rows kept stop growing at this many bytes; a split that is not kept is searched again.
const LIMIT: usize = 1024 * 1024;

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

/// One parse's rows.
#[derive(Default)]
pub struct SplitMemo(RefCell<Rows>);

#[derive(Default)]
struct Rows {
    rows: FxHashMap<Key, Rc<[Split]>>,
    bytes: usize,
}

/// The bytes one row holds, its shapes counted as if held here alone.
fn row_bytes(shape: &Shape, row: &[Split]) -> usize {
    // Three entries cover the table's spare buckets and the old table while it grows.
    let entry = 3 * (std::mem::size_of::<(Key, Rc<[Split]>)>() + 1);
    let slice = 32 + std::mem::size_of_val(row);
    row.iter().fold(
        entry + slice + shape.heap_bytes(),
        |bytes, (head, member)| {
            bytes + head.heap_bytes() + member.shape.heap_bytes() + estimate_word_bytes(member)
        },
    )
}

impl SplitMemo {
    /// The row of `word`'s shape under `rule`, charged to the word; `Some(None)` when the work budget ran out paying for it.
    pub(super) fn get(&self, rule: MRuleId, word: &Word) -> Option<Option<Rc<[Split]>>> {
        let key = (rule, word.stratum, word.shape.clone());
        let row = Rc::clone(self.0.borrow().rows.get(&key)?);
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
        let mut rows = self.0.borrow_mut();
        let bytes = rows.bytes + row_bytes(&word.shape, &row);
        if bytes <= LIMIT {
            rows.bytes = bytes;
            rows.rows
                .insert((rule, word.stratum, word.shape.clone()), row);
        }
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
    fn rows_stop_growing_at_the_limit() {
        let memo = SplitMemo::default();
        for n in 0..10_000 {
            let head = word(n);
            let mut split = head.clone();
            split.non_head_unapplied(word(n));
            memo.keep(MRuleId(0), &head, std::slice::from_ref(&split));
        }
        let rows = memo.0.borrow();
        assert!(rows.bytes <= LIMIT, "{}", rows.bytes);
        assert!(
            !rows.rows.is_empty() && rows.rows.len() < 10_000,
            "{}",
            rows.rows.len()
        );
        drop(rows);
        assert!(memo.get(MRuleId(0), &word(0)).is_some());
        assert!(memo.get(MRuleId(1), &word(0)).is_none());
        assert!(memo.get(MRuleId(0), &word(9_999)).is_none());
    }
}
