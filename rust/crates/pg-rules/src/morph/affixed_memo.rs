//! What one parse has already worked out about affixed non-heads, dropped with the parse. Listed in docs/development/memoization-exceptions.md.

use std::cell::{RefCell, RefMut};
use std::rc::Rc;

use pg_grammar_model::model::{MRuleId, StratumId};
use pg_shape::Shape;
use rustc_hash::FxHashMap;

use super::affixed_non_head::FirstMemberEnds;
use crate::word::bytes::estimate_words_bytes;
use crate::word::Word;

/// The answers kept stop growing at this many bytes, each shape counted as if held here alone; what is not kept is worked out again.
const LIMIT: usize = 1024 * 1024;

type Key = (MRuleId, StratumId, Shape);

/// The affixed members of one split, and whether the bound on affixes cut some off.
#[derive(Clone)]
pub(super) struct Members {
    pub(super) words: Rc<[Word]>,
    pub(super) cut: bool,
}

/// One parse's answers by compounding rule, stratum and shape; many states of a word split off the same first members.
#[derive(Default)]
pub struct AffixedMemo(RefCell<Tables>);

#[derive(Default)]
struct Tables {
    ends: FxHashMap<Key, Rc<FirstMemberEnds>>,
    members: FxHashMap<Key, Members>,
    bytes: usize,
}

impl Tables {
    fn admit(&mut self, shape: &Shape, answer: usize) -> bool {
        // An answer found while work is suspended was not paid for, and one the budget cut short is not whole.
        if pg_fst::work::suspended() || pg_fst::work::stopped() {
            return false;
        }
        // Twice the entry allows for the table's spare buckets.
        let entry = 2 * (std::mem::size_of::<(Key, Members)>() + 1);
        let bytes = self.bytes + shape.heap_bytes_upper_bound() + entry + answer;
        if bytes > LIMIT {
            return false;
        }
        self.bytes = bytes;
        true
    }
}

impl AffixedMemo {
    fn tables(&self) -> RefMut<'_, Tables> {
        self.0.borrow_mut()
    }

    pub(super) fn ends(&self, key: &Key) -> Option<Rc<FirstMemberEnds>> {
        self.tables().ends.get(key).cloned()
    }

    pub(super) fn keep_ends(&self, key: Key, ends: &Rc<FirstMemberEnds>) {
        let mut tables = self.tables();
        if tables.admit(&key.2, ends.bytes()) {
            tables.ends.insert(key, Rc::clone(ends));
        }
    }

    pub(super) fn members(&self, key: &Key) -> Option<Members> {
        self.tables().members.get(key).cloned()
    }

    pub(super) fn keep_members(&self, key: Key, members: &Members) {
        let mut tables = self.tables();
        if tables.admit(&key.2, estimate_words_bytes(&members.words)) {
            tables.members.insert(key, members.clone());
        }
    }
}
