//! Shared-template parse identities from the Machine conformance grammar.

use pg_conformance_fixtures::{assert_matches_oracle, SuiteCell};
use pg_parse::Morpher;

#[test]
fn shared_template_unconstrained_suffix_preserves_every_identity_in_both_orders() {
    // The `sharedsuffix` cell of the suite case `optional-template-composite`.
    let cell = SuiteCell {
        case: "optional-template-composite",
        suffix: "sharedsuffix",
        letters: &[],
    };
    let label_base = format!("{}#sharedsuffix", cell.fixture().label());
    let mut words = cell.load_words_yaml();
    words.words.retain(|w| {
        w.note
            .as_deref()
            .is_some_and(|n| n.starts_with("[cell sharedsuffix]"))
    });
    assert_eq!(words.words.len(), 10, "the oracle corpus must not shrink");
    assert!(words.skip_in_generic_replay().is_none());

    for reversed in [false, true] {
        let mut grammar =
            pg_grammar::load(&cell.load_grammar_xml()).expect("Machine grammar loads");
        assert_eq!(grammar.strata.len(), 1);
        // The suite gives templates no id, so the isolated cell keeps the three of the `composite` cell beside its own two.
        assert_eq!(grammar.strata[0].templates.len(), 5);
        if reversed {
            grammar.strata[0].templates.reverse();
        }
        let grammar = std::sync::Arc::new(grammar);
        let morpher = Morpher::new(grammar.clone(), usize::MAX);
        let label = format!("{label_base} reversed={reversed}");
        assert_eq!(assert_matches_oracle(&label, &words, &morpher), 10);
    }
}
