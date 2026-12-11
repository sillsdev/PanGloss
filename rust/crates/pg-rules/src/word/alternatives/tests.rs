use super::*;
use crate::trail::Trail;
use pg_shape::ShapeBuilder;

fn w() -> Word {
    Word::new(ShapeBuilder::new().finish(), StratumId(0))
}

#[test]
fn analysis_allomorphs_survive_dedup_and_alternative_expansion() {
    let mut source = w();
    source.trail = Trail::from_slots([(Some(MRuleId(1)), Some(AllomorphId(10)))]);
    let mut alternative = source.clone();
    alternative.trail = Trail::from_slots([(Some(MRuleId(1)), Some(AllomorphId(11)))]);
    assert_ne!(source.dedup_key(), alternative.dedup_key());
    source.fold_alternative(alternative);

    let mut descendant = source.clone_without_alternatives();
    descendant.source = Some(Rc::new(source));
    descendant
        .trail
        .push(Some(MRuleId(2)), Some(AllomorphId(12)));
    let expanded = descendant.expand_alternatives();
    assert_eq!(expanded.len(), 2);
    let mut trails: Vec<_> = expanded.into_iter().map(|w| w.trail.allomorphs()).collect();
    trails.sort();
    assert_eq!(
        trails,
        vec![
            vec![Some(AllomorphId(10)), Some(AllomorphId(12))],
            vec![Some(AllomorphId(11)), Some(AllomorphId(12))]
        ]
    );
}

#[test]
fn shared_alternative_tree_cannot_expand_past_the_search_cap() {
    let mut branch = w();
    for _ in 0..12 {
        let child = branch;
        branch = w();
        branch.fold_alternative(child.clone());
        branch.fold_alternative(child);
    }
    let budget = pg_fst::work::WorkBudget::new(32);
    let _scope = budget.enter();
    let expanded = branch.expand_alternatives();
    assert!(
        expanded.is_empty(),
        "interrupted expansion must discard its partial list"
    );
    assert!(budget.capped());
    assert_eq!(budget.used(), 32);
}
