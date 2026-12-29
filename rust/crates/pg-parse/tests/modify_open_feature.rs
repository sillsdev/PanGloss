//! Undoing a `ModifyFromInput` keeps a feature that an earlier unapplication left open, where hc.dll narrows it (sillsdev/machine#747).

use pg_parse::Morpher;
use std::sync::Arc;

const PREFIX: &str = include_str!("data/modify-open-feature/devoicing-prefix.xml");

#[test]
fn a_devoiced_consonant_is_found_after_a_rule_left_voice_open() {
    let g = Arc::new(pg_grammar::load(PREFIX).expect("the grammar loads"));
    let morpher = Morpher::new(g, usize::MAX);
    assert!(!morpher.parse_word("dpo").analyses.is_empty());
    assert!(morpher.parse_word("dbo").analyses.is_empty());
}
