//! One word's answers to "does any root match this shape?" for its last-analysed stratum, held until the word ends.

use pg_fst::work::{MemoTable, OptionalGenCache, WorkBudget};
use pg_grammar_model::model::StratumId;
use pg_shape::Shape;

/// The search steps all of one word's checks may spend between them; past it a check says yes without searching, the safe answer.
pub(crate) const STEP_LIMIT: usize = 16 * 1024 * 1024;

/// The answers one parse has had for one stratum, by full shape, in a two-generation bounded cache.
pub(crate) struct RootAnswers {
    stratum: StratumId,
    cache: OptionalGenCache<Shape, bool>,
    /// Search steps the checks of this word may still spend.
    steps_left: usize,
}

impl RootAnswers {
    pub(crate) fn new(stratum: StratumId, memory: Option<WorkBudget>) -> Self {
        Self {
            stratum,
            cache: OptionalGenCache::with_budget(MemoTable::RootAnswers, memory),
            steps_left: STEP_LIMIT,
        }
    }

    pub(crate) fn steps_left(&self) -> usize {
        self.steps_left
    }

    pub(crate) fn spend_steps(&mut self, steps: usize) {
        self.steps_left = self.steps_left.saturating_sub(steps);
    }

    pub(crate) fn get(&self, stratum: StratumId, shape: &Shape) -> Option<bool> {
        if stratum != self.stratum {
            return None;
        }
        self.cache.get(shape).copied()
    }

    pub(crate) fn insert(&mut self, stratum: StratumId, shape: &Shape, has_root: bool) {
        if stratum != self.stratum || self.cache.contains_key(shape) {
            return;
        }
        let entry_bytes = shape.heap_bytes();
        self.cache.insert(shape.clone(), has_root, entry_bytes);
    }

    #[cfg(test)]
    pub(crate) fn bytes(&self) -> usize {
        self.cache.bytes()
    }

    #[cfg(test)]
    pub(crate) fn cap(&self) -> usize {
        self.cache.cap()
    }

    #[cfg(test)]
    pub(crate) fn rollovers(&self) -> usize {
        self.cache.rollovers()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shape(cd: u32) -> Shape {
        let mut builder = pg_shape::ShapeBuilder::new();
        builder.push_segment(cd);
        builder.finish()
    }

    #[test]
    fn an_answer_is_held_for_its_shape_and_stratum_only() {
        let mut answers = RootAnswers::new(StratumId(0), None);
        answers.insert(StratumId(0), &shape(1), true);
        answers.insert(StratumId(0), &shape(2), false);
        answers.insert(StratumId(1), &shape(3), true);
        assert_eq!(answers.get(StratumId(0), &shape(1)), Some(true));
        assert_eq!(answers.get(StratumId(0), &shape(2)), Some(false));
        assert_eq!(answers.get(StratumId(0), &shape(3)), None);
        assert_eq!(answers.get(StratumId(1), &shape(1)), None);
    }

    #[test]
    fn the_table_rolls_over_at_its_limit_instead_of_freezing_and_flags_overflow() {
        let budget = WorkBudget::new(usize::MAX).with_memo_cap(Some(8 * 1024));
        let mut answers = RootAnswers::new(StratumId(0), Some(budget.clone()));
        let mut first_rollover = None;
        let mut last = 0u32;
        for cd in 0u32..5_000 {
            let before = answers.rollovers();
            answers.insert(StratumId(0), &shape(cd), cd % 2 == 0);
            assert!(answers.bytes() <= answers.cap());
            if answers.rollovers() > before {
                if first_rollover.is_none() {
                    first_rollover = Some(cd);
                } else {
                    last = cd;
                    break;
                }
            }
        }
        assert!(first_rollover.is_some(), "expected two-generation rollover");
        assert!(budget.memo_capped());
        assert!(budget.memo_overflow().has(MemoTable::RootAnswers));
        // Second rollover evicted the earliest generation while keeping the newest answer.
        assert_eq!(answers.get(StratumId(0), &shape(0)), None);
        assert_eq!(
            answers.get(StratumId(0), &shape(last)),
            Some(last.is_multiple_of(2))
        );
        drop(answers);
        assert_eq!(budget.optional_bytes(), 0);
    }

    #[test]
    fn a_refused_memory_charge_leaves_the_search_running_and_flags_memo_capped() {
        let budget = WorkBudget::new(usize::MAX).with_word_cap(Some(1));
        let mut answers = RootAnswers::new(StratumId(0), Some(budget.clone()));
        answers.insert(StratumId(0), &shape(1), true);
        assert_eq!(answers.get(StratumId(0), &shape(1)), None);
        assert!(!budget.word_capped());
        assert!(budget.memo_capped());
        assert!(budget.memo_overflow().has(MemoTable::RootAnswers));
        let roomy = WorkBudget::new(usize::MAX).with_word_cap(Some(1 << 20));
        let mut answers = RootAnswers::new(StratumId(0), Some(roomy.clone()));
        answers.insert(StratumId(0), &shape(1), true);
        assert_eq!(answers.get(StratumId(0), &shape(1)), Some(true));
        assert!(roomy.word_headroom().is_some());
        drop(answers);
        assert_eq!(roomy.optional_bytes(), 0);
        // The charge is returned: a fresh table can take the same bytes again.
        let mut again = RootAnswers::new(StratumId(0), Some(roomy));
        again.insert(StratumId(0), &shape(1), true);
        assert_eq!(again.get(StratumId(0), &shape(1)), Some(true));
    }
}
