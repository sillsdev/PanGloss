use pg_featstruct::FeatureStruct;
use pg_grammar_model::model::{PRuleId, StratumId};

use super::*;
use crate::battery::tests::{edits, fs_with, input, printed, shape, slot_output};
use crate::word::FinalTemplateState;
use crate::word_set::WordSet;

fn set_of(base: &Word, arrivals: &[Word]) -> Canonicals {
    let mut set = Canonicals::of_base(base.clone());
    for w in arrivals {
        let key = w.dedup_key();
        if set.position(&key).is_none() {
            set.push_new(&key, w.clone());
        }
    }
    set
}

/// Outputs of one analysis: the input itself, slot outputs, and a word for every way one can differ from the input outside a stored difference.
fn arrivals(input: &Word) -> Vec<Word> {
    let mut arrivals = vec![
        input.clone(),
        slot_output(input, 2, 7),
        slot_output(input, 3, 7),
        slot_output(input, 2, 7),
        slot_output(input, 2, 8),
        input.clone(),
    ];
    let mut state = slot_output(input, 4, 7);
    state.flags.final_template_state = FinalTemplateState::None;
    arrivals.push(state);
    // Equal by key to an earlier arrival but with other syntactic features: the first one stays.
    let mut same_key = slot_output(input, 2, 7);
    same_key.syn_fs = FeatureStruct::EMPTY;
    arrivals.push(same_key);
    for edit in edits() {
        let mut w = slot_output(input, 2, 7);
        edit(&mut w);
        arrivals.push(w.clone());
        arrivals.push(w);
    }
    arrivals
}

fn printed_all(words: &[Word]) -> Vec<String> {
    words.iter().map(printed).collect()
}

#[test]
fn a_stored_word_is_at_most_56_bytes() {
    assert!(std::mem::size_of::<Stored>() <= 56);
}

#[test]
fn a_set_keeps_what_a_word_set_keeps_in_the_same_order() {
    let input = input();
    let arrivals = arrivals(&input);
    let set = set_of(&input, &arrivals);
    let mut words = WordSet::default();
    for w in &arrivals {
        words.insert(w.clone());
    }
    assert_eq!(set.len(), words.len());
    assert!(matches!(set.words[0], Stored::Delta(_)));
    assert!(matches!(set.words[1], Stored::Delta(_)));
    assert!(set.words.iter().any(|w| matches!(w, Stored::Whole(_))));
    let expected = printed_all(&words.into_vec());
    let one_by_one: Vec<Word> = (0..set.len()).map(|at| set.word(at)).collect();
    assert_eq!(printed_all(&one_by_one), expected);
    assert_eq!(printed_all(&set.words().collect::<Vec<_>>()), expected);
    let strata: Vec<StratumId> = set.strata().collect();
    assert_eq!(strata.len(), expected.len());
    assert_eq!(printed_all(&set.into_words()), expected);
}

#[test]
fn reading_in_place_agrees_with_the_word() {
    let input = input();
    let arrivals = arrivals(&input);
    let set = set_of(&input, &arrivals);
    for at in 0..set.len() {
        let w = set.word(at);
        assert_eq!(WordKey::of(&set.key_fields(at)), w.dedup_key());
        assert_eq!(*set.syn_fs(at), w.syn_fs);
        assert_eq!(set.alternatives(at).len(), w.alternatives.len());
        assert_eq!(set.key_fields(at).rest.obligatory, w.obligatory);
        for b in &arrivals {
            let key = b.dedup_key();
            assert_eq!(set.position(&key) == Some(at), key == w.dedup_key());
        }
    }
}

#[test]
fn folding_and_widening_change_the_stored_word_as_they_change_a_word() {
    let input = input();
    let arrivals = arrivals(&input);
    let mut set = set_of(&input, &arrivals);
    let mut words = set.words().collect::<Vec<_>>();
    for (at, word) in words.iter_mut().enumerate() {
        // One alternative that is stored as a trail and one that is held whole.
        let mut by_trail = word.clone_without_alternatives();
        by_trail.applied_phonological_rules_mut().clear();
        by_trail.trail.push(None, None);
        let mut whole = by_trail.clone();
        whole.shape = shape(9);
        for alternative in [by_trail, whole] {
            set.fold_alternative(at, alternative.clone());
            word.fold_alternative(alternative);
        }
        *set.syn_fs_mut(at) = fs_with(0b111);
        word.syn_fs = fs_with(0b111);
    }
    for (at, w) in words.iter().enumerate() {
        let stored = set.word(at);
        assert_eq!(printed(&stored), printed(w));
        assert_eq!(stored.alternatives.len(), 2);
        let rebuilt: Vec<String> = stored
            .alternatives
            .iter()
            .map(|alternative| printed(&alternative.word(&stored)))
            .collect();
        let expected: Vec<String> = w
            .alternatives
            .iter()
            .map(|alternative| printed(&alternative.word(w)))
            .collect();
        assert_eq!(rebuilt, expected);
    }
    assert_eq!(printed_all(&set.into_words()), printed_all(&words));
}

/// A second analysis' input: another shape and source, as another candidate of the same stratum gives.
fn second_input() -> Word {
    let mut w = input();
    w.shape = shape(2);
    w.source = Some(std::rc::Rc::new(Word::new(shape(2), StratumId(2))));
    w.applied_phonological_rules_mut()
        .push((StratumId(1), PRuleId(5)));
    w
}

#[test]
fn absorbing_keeps_what_inserting_each_word_keeps() {
    for merge in [false, true] {
        let first = input();
        let second = second_input();
        let third = input();
        let mut first_arrivals = arrivals(&first);
        first_arrivals[1].fold_alternative(Word::new(shape(4), StratumId(0)));
        let mut second_arrivals = arrivals(&second);
        // Words the first analysis also gave, some with other applied phonological rules.
        second_arrivals.push(slot_output(&first, 2, 7));
        let mut other_rules = slot_output(&first, 3, 7);
        other_rules
            .applied_phonological_rules_mut()
            .push((StratumId(1), PRuleId(7)));
        second_arrivals.push(other_rules);
        // Every word of the third analysis is held already.
        let third_arrivals = vec![third.clone(), slot_output(&third, 2, 7)];

        let mut set = set_of(&first, &first_arrivals);
        // A word stored as a difference that holds an alternative, which the second analysis' rules then make whole.
        let folded_at = set
            .position(&slot_output(&first, 3, 7).dedup_key())
            .expect("the first analysis gave this word");
        assert!(matches!(set.words[folded_at], Stored::Delta(_)));
        set.fold_alternative(folded_at, Word::new(shape(4), StratumId(0)));
        // `set_of` stores the folded word whole; the same word stored as a difference holds its alternative too.
        let mut words = WordSet::default();
        for w in set.words() {
            words.insert(w);
        }
        for (base, arrivals) in [(&second, &second_arrivals), (&third, &third_arrivals)] {
            let other = set_of(base, arrivals);
            for candidate in other.words() {
                let key = candidate.dedup_key();
                match words.position(&key).filter(|_| merge) {
                    None => {
                        words.insert_with(key, || candidate);
                    }
                    Some(at) => {
                        let stored = words.get_mut(at);
                        for rule in candidate.applied_phonological_rules() {
                            if !stored.applied_phonological_rules().contains(rule) {
                                stored.applied_phonological_rules_mut().push(*rule);
                            }
                        }
                    }
                }
            }
            set.absorb(other, merge);
        }
        assert_eq!(matches!(set.words[folded_at], Stored::Whole(_)), merge);
        assert_eq!(set.alternatives(folded_at).len(), 1);
        // The third analysis gave nothing new, so its input is not held.
        assert_eq!(set.bases.len(), 2);
        assert_eq!(set.len(), words.len());
        for at in 0..set.len() {
            assert_eq!(set.position(&set.word(at).dedup_key()), Some(at));
        }
        assert_eq!(
            printed_all(&set.words().collect::<Vec<_>>()),
            printed_all(&words.into_vec()),
            "merge {merge}"
        );
    }
}

#[test]
fn absorbing_returns_the_charge_of_every_word_it_drops() {
    // Words, keys and bases are built outside the budget's scope so only the sets are charged.
    let batch = || -> (Word, Vec<(WordKey, Word)>) {
        let words = (2..4)
            .map(|rule| slot_output(&input(), rule, 7))
            .map(|w| (w.dedup_key(), w))
            .collect();
        (input(), words)
    };
    let one = crate::word::bytes::retained_word_bytes(&batch().1[0].1);
    // Room for the held words and one more candidate's, not for each candidate's left behind.
    let cap = 4 * one + 10;
    let batches = [batch(), batch(), batch(), batch()];
    let budget = pg_fst::work::WorkBudget::new(usize::MAX).with_word_cap(Some(cap));
    let _scope = budget.enter();
    let charged = || cap - budget.word_headroom().expect("a ceiling is set");
    let fill = |(base, words): (Word, Vec<(WordKey, Word)>)| {
        let mut set = Canonicals::of_base(base);
        for (key, w) in words {
            set.push_new(&key, w);
        }
        set
    };
    let [first, rest @ ..] = batches;
    let mut set = fill(first);
    assert_eq!(set.len(), 2);
    // Each other candidate of the stratum gives the same two words, which are dropped as duplicates.
    for b in rest {
        set.absorb(fill(b), false);
    }
    assert_eq!(set.len(), 2);
    let held: usize = set
        .words()
        .map(|w| crate::word::bytes::retained_word_bytes(&w))
        .sum();
    assert_eq!(charged(), held);
    assert!(!budget.word_capped());
    drop(set);
    assert_eq!(charged(), 0);
}

#[derive(Default)]
struct MergeCounter(std::cell::Cell<usize>);

impl crate::observations::Recorder for MergeCounter {
    fn record(&self, _decision: crate::observations::Decision<'_>) {}
    fn record_at(&self, _word: &Word, _decision: crate::observations::Decision<'_>) {}
    fn merged(
        &self,
        _discarded: &Word,
        _retained: Option<crate::trace::TraceHandle>,
        _analysis: bool,
    ) {
        self.0.set(self.0.get() + 1);
    }
}

#[test]
fn absorbing_folded_collision_skips_merged_observation() {
    for merge in [false, true] {
        let base = input();
        let held = slot_output(&base, 2, 7);

        let mut direct_alt = held.clone();
        direct_alt.fold_alternative(Word::new(shape(4), StratumId(0)));
        if merge {
            direct_alt
                .applied_phonological_rules_mut()
                .push((StratumId(1), PRuleId(9)));
        }

        let mut fanning_source = held.clone();
        let mut src = Word::new(shape(2), StratumId(2));
        src.fold_alternative(Word::new(shape(5), StratumId(0)));
        fanning_source.source = Some(std::rc::Rc::new(src));
        if merge {
            fanning_source
                .applied_phonological_rules_mut()
                .push((StratumId(1), PRuleId(10)));
        }

        let mut set = set_of(&base, std::slice::from_ref(&held));
        let counter = MergeCounter::default();
        set.absorb_observed(set_of(&base, &[direct_alt]), merge, &counter);
        assert_eq!(counter.0.get(), 0, "direct alternative, merge={merge}");
        assert_eq!(set.alternatives(0).len(), 1);

        set.absorb_observed(set_of(&base, &[fanning_source]), merge, &counter);
        assert_eq!(counter.0.get(), 0, "fanning-out source, merge={merge}");
        assert_eq!(set.alternatives(0).len(), 2);

        if merge {
            let rules = set.word(0).applied_phonological_rules().to_vec();
            assert!(rules.contains(&(StratumId(1), PRuleId(9))));
            assert!(rules.contains(&(StratumId(1), PRuleId(10))));
        }

        // An unfolded collision still reports a merge.
        set.absorb_observed(set_of(&base, &[held]), merge, &counter);
        assert_eq!(counter.0.get(), 1, "plain collision, merge={merge}");
    }
}

#[test]
fn absorbing_folded_collision_right_at_word_cap_ceiling() {
    let base = input();
    let held = slot_output(&base, 2, 7);
    let mut folded = held.clone();
    folded.fold_alternative(Word::new(shape(4), StratumId(0)));

    let held_bytes = crate::word::bytes::retained_word_bytes(&held);
    let folded_bytes = crate::word::bytes::retained_word_bytes(&folded);
    let cap = held_bytes + folded_bytes;

    // Right at the ceiling: releasing the incoming charge lets the folded alternative re-charge cleanly.
    let budget = pg_fst::work::WorkBudget::new(usize::MAX).with_word_cap(Some(cap));
    let _scope = budget.enter();
    let mut set = Canonicals::of_base(base.clone());
    set.push_new(&held.dedup_key(), held.clone());
    let mut other = Canonicals::of_base(base.clone());
    other.push_new(&folded.dedup_key(), folded.clone());
    let counter = MergeCounter::default();
    set.absorb_observed(other, false, &counter);
    assert!(!budget.word_capped());
    assert_eq!(budget.word_headroom(), Some(0));
    assert_eq!(set.alternatives(0).len(), 1);
    assert_eq!(counter.0.get(), 0);
    drop(set);
    assert_eq!(budget.word_headroom(), Some(cap));

    // When the budget is already capped, folding cannot charge and the observer sees a merge.
    let capped_budget = pg_fst::work::WorkBudget::new(usize::MAX).with_word_cap(Some(cap));
    let _scope2 = capped_budget.enter();
    let mut set2 = Canonicals::of_base(base.clone());
    set2.push_new(&held.dedup_key(), held);
    let mut other2 = Canonicals::of_base(base);
    other2.push_new(&folded.dedup_key(), folded);
    assert!(!capped_budget.charge_word(1));
    assert!(capped_budget.word_capped());
    let counter2 = MergeCounter::default();
    set2.absorb_observed(other2, false, &counter2);
    assert_eq!(set2.alternatives(0).len(), 0);
    assert_eq!(counter2.0.get(), 1);
}
