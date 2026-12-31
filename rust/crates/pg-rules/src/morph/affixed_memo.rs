//! What one parse has already worked out about affixed non-heads, dropped with the parse. Listed in docs/development/memoization-exceptions.md.

use std::cell::{Ref, RefCell, RefMut};
use std::rc::Rc;

use pg_featstruct::FsId;
use pg_fst::work::{Equivalent, MemoTable, OptionalGenCache, WorkBudget};
use pg_grammar_model::model::{CompoundingRuleDef, MRuleId, MprSet, StratumId};
use pg_shape::Shape;

use super::affixed_non_head::FirstMemberEnds;
use crate::word::bytes::estimate_words_bytes;
use crate::word::Word;

/// Non-head specification determining a compounding rule's affixed prefix ends within one stratum.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct NonHeadSpec {
    non_head_required_syn_fs: FsId,
    non_head_prod_restrictions_mpr: MprSet,
    inflect_before_compounding: bool,
    derive_before_compounding: bool,
    require_affixed_non_head: bool,
}

impl NonHeadSpec {
    pub(super) fn from_rule(rule: &CompoundingRuleDef) -> Self {
        Self {
            non_head_required_syn_fs: rule.non_head_required_syn_fs,
            non_head_prod_restrictions_mpr: rule.non_head_prod_restrictions_mpr.clone(),
            inflect_before_compounding: rule.inflect_before_compounding,
            derive_before_compounding: rule.derive_before_compounding,
            require_affixed_non_head: rule.require_affixed_non_head,
        }
    }
}

type EndsKey = (NonHeadSpec, StratumId, Shape);
type MembersKey = (MRuleId, StratumId, Shape);

#[derive(Clone, PartialEq, Eq, Hash)]
enum MemoKey {
    Ends(EndsKey),
    Members(MembersKey),
}

#[derive(Hash)]
enum LookupKey<'a> {
    Ends(&'a EndsKey),
    Members(&'a MembersKey),
}

impl Equivalent<MemoKey> for LookupKey<'_> {
    fn equivalent(&self, key: &MemoKey) -> bool {
        match (self, key) {
            (Self::Ends(a), MemoKey::Ends(b)) => *a == b,
            (Self::Members(a), MemoKey::Members(b)) => *a == b,
            _ => false,
        }
    }
}

/// The affixed members of one split, and whether the bound on affixes cut some off.
#[derive(Clone)]
pub(super) struct Members {
    pub(super) words: Rc<[Word]>,
    pub(super) cut: bool,
}

enum Entry {
    Ends(Rc<FirstMemberEnds>),
    Members(Members),
}

/// One parse's answers by compounding rule, stratum and shape in a shared two-generation bounded cache.
pub struct AffixedMemo(RefCell<OptionalGenCache<MemoKey, Entry>>);

impl Default for AffixedMemo {
    fn default() -> Self {
        Self::new(None)
    }
}

impl AffixedMemo {
    /// Creates an affixed-non-head memo backed by `memory`'s optional memo pool cap.
    pub fn new(memory: Option<WorkBudget>) -> Self {
        Self(RefCell::new(OptionalGenCache::with_budget(
            MemoTable::AffixedMemo,
            memory,
        )))
    }

    fn cache(&self) -> Ref<'_, OptionalGenCache<MemoKey, Entry>> {
        self.0.borrow()
    }

    fn cache_mut(&self) -> RefMut<'_, OptionalGenCache<MemoKey, Entry>> {
        self.0.borrow_mut()
    }

    pub(super) fn ends(&self, key: &EndsKey) -> Option<Rc<FirstMemberEnds>> {
        match self.cache().get(&LookupKey::Ends(key))? {
            Entry::Ends(ends) => Some(Rc::clone(ends)),
            Entry::Members(_) => None,
        }
    }

    pub(super) fn keep_ends(&self, key: EndsKey, ends: &Rc<FirstMemberEnds>) {
        // An answer found while work is suspended was not paid for, and one the budget cut short is not whole.
        if pg_fst::work::suspended() || pg_fst::work::stopped() {
            return;
        }
        let mut cache = self.cache_mut();
        if cache.contains_key(&LookupKey::Ends(&key)) {
            return;
        }
        let entry_bytes = key.2.heap_bytes().saturating_add(ends.bytes());
        cache.insert(
            MemoKey::Ends(key),
            Entry::Ends(Rc::clone(ends)),
            entry_bytes,
        );
    }

    pub(super) fn members(&self, key: &MembersKey) -> Option<Members> {
        match self.cache().get(&LookupKey::Members(key))? {
            Entry::Members(members) => Some(members.clone()),
            Entry::Ends(_) => None,
        }
    }

    pub(super) fn keep_members(&self, key: MembersKey, members: &Members) {
        // An answer found while work is suspended was not paid for, and one the budget cut short is not whole.
        if pg_fst::work::suspended() || pg_fst::work::stopped() {
            return;
        }
        let mut cache = self.cache_mut();
        if cache.contains_key(&LookupKey::Members(&key)) {
            return;
        }
        let entry_bytes = key
            .2
            .heap_bytes()
            .saturating_add(estimate_words_bytes(&members.words));
        cache.insert(
            MemoKey::Members(key),
            Entry::Members(members.clone()),
            entry_bytes,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pg_shape::ShapeBuilder;

    fn shape(n: u32) -> Shape {
        let mut builder = ShapeBuilder::new();
        for bit in 0..16 {
            builder.push_segment((n >> bit) & 1);
        }
        builder.finish()
    }

    fn ends_key(spec_fs: u32, n: u32) -> EndsKey {
        (
            NonHeadSpec {
                non_head_required_syn_fs: FsId(spec_fs),
                non_head_prod_restrictions_mpr: MprSet::EMPTY,
                inflect_before_compounding: true,
                derive_before_compounding: false,
                require_affixed_non_head: false,
            },
            StratumId(0),
            shape(n),
        )
    }

    fn members_key(rule: u32, n: u32) -> MembersKey {
        (MRuleId(rule), StratumId(0), shape(n))
    }

    fn sample_ends() -> Rc<FirstMemberEnds> {
        Rc::new(FirstMemberEnds {
            outermost: Vec::new(),
            bare: Some(vec![true; 64]),
        })
    }

    fn sample_members(n: u32) -> Members {
        Members {
            words: vec![Word::new(shape(n), StratumId(0))].into(),
            cut: false,
        }
    }

    #[test]
    fn charges_optional_pool_rolls_over_and_releases_on_drop() {
        let budget = WorkBudget::new(usize::MAX).with_memo_cap(Some(32 * 1024));
        let memo = AffixedMemo::new(Some(budget.clone()));
        let mut first_rollover = None;
        let mut last = 0u32;
        for n in 0u32..500 {
            let before = memo.cache().rollovers();
            if n.is_multiple_of(2) {
                memo.keep_ends(ends_key(0, n), &sample_ends());
            } else {
                memo.keep_members(members_key(0, n), &sample_members(n));
            }
            assert_eq!(budget.memo_optional_bytes(), memo.cache().bytes());
            assert_eq!(budget.optional_bytes(), memo.cache().bytes());
            assert!(memo.cache().bytes() <= 8 * 1024);
            if memo.cache().rollovers() > before {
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
        assert!(budget.memo_overflow().has(MemoTable::AffixedMemo));
        assert!(memo.ends(&ends_key(0, 0)).is_none());
        if last.is_multiple_of(2) {
            assert!(memo.ends(&ends_key(0, last)).is_some());
        } else {
            assert!(memo.members(&members_key(0, last)).is_some());
        }
        drop(memo);
        assert_eq!(budget.memo_optional_bytes(), 0);
        assert_eq!(budget.optional_bytes(), 0);
    }

    #[test]
    fn refused_charge_sets_memo_capped_without_latching_word_capped() {
        let budget = WorkBudget::new(usize::MAX)
            .with_word_cap(Some(1))
            .with_memo_cap(Some(8 * 1024));
        let memo = AffixedMemo::new(Some(budget.clone()));
        memo.keep_ends(ends_key(0, 1), &sample_ends());
        assert!(memo.ends(&ends_key(0, 1)).is_none());
        assert!(!budget.word_capped());
        assert!(budget.memo_capped());
        assert!(budget.memo_overflow().has(MemoTable::AffixedMemo));
        assert_eq!(budget.memo_optional_bytes(), 0);
        assert_eq!(budget.optional_bytes(), 0);
    }

    #[test]
    fn compound_memos_share_active_budget_pool_cap() {
        let pool_cap = 16 * 1024;
        let budget = WorkBudget::new(usize::MAX).with_memo_cap(Some(pool_cap));
        let _scope = budget.enter();
        let memos = crate::stratum::CompoundMemos::new(true);
        let affixed = memos.affixed().expect("affixed memo active");
        let splits = memos.splits().expect("split memo active");
        for n in 0u32..200 {
            affixed.keep_ends(ends_key(0, n), &sample_ends());
            let head = Word::new(shape(n), StratumId(0));
            let mut split = head.clone();
            split.non_head_unapplied(Word::new(shape(n), StratumId(0)));
            splits.keep(MRuleId(0), &head, std::slice::from_ref(&split));
            assert!(
                budget.memo_optional_bytes() <= pool_cap,
                "combined compound memos {} exceeded pool cap {pool_cap}",
                budget.memo_optional_bytes()
            );
            assert_eq!(budget.optional_bytes(), budget.memo_optional_bytes());
        }
        assert!(budget.memo_optional_peak() > 0 && budget.memo_optional_peak() <= pool_cap);
        assert!(budget.memo_capped());
        drop(memos);
        assert_eq!(budget.memo_optional_bytes(), 0);
        assert_eq!(budget.optional_bytes(), 0);
    }

    #[test]
    fn ends_key_shares_identical_non_head_specs_and_separates_distinct_ones() {
        let memo = AffixedMemo::default();
        let base = NonHeadSpec {
            non_head_required_syn_fs: FsId(1),
            non_head_prod_restrictions_mpr: MprSet::from_bits(1),
            inflect_before_compounding: true,
            derive_before_compounding: false,
            require_affixed_non_head: false,
        };
        let key_a = (base.clone(), StratumId(0), shape(7));
        memo.keep_ends(key_a.clone(), &sample_ends());
        assert!(memo.ends(&key_a).is_some());

        let same_spec_other_rule = (base.clone(), StratumId(0), shape(7));
        assert!(memo.ends(&same_spec_other_rule).is_some());

        let diff_fs = NonHeadSpec {
            non_head_required_syn_fs: FsId(2),
            ..base.clone()
        };
        let diff_mpr = NonHeadSpec {
            non_head_prod_restrictions_mpr: MprSet::from_bits(2),
            ..base.clone()
        };
        let diff_inflect = NonHeadSpec {
            inflect_before_compounding: false,
            ..base.clone()
        };
        let diff_derive = NonHeadSpec {
            derive_before_compounding: true,
            ..base.clone()
        };
        let diff_require = NonHeadSpec {
            require_affixed_non_head: true,
            ..base
        };
        for other in [diff_fs, diff_mpr, diff_inflect, diff_derive, diff_require] {
            assert!(memo.ends(&(other, StratumId(0), shape(7))).is_none());
        }
    }
}
