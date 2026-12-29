//! An alpha variable written onto a segment with no value for the feature is filled, where hc.dll leaves it open (sillsdev/machine#746).

use pg_parse::Morpher;
use std::sync::Arc;

const HARMONY: &str = include_str!("data/unbound-alpha/harmony.xml");

#[test]
fn a_suffix_vowel_takes_the_backness_of_the_vowel_before_it() {
    let g = Arc::new(pg_grammar::load(HARMONY).expect("the grammar loads"));
    let morpher = Morpher::new(g, usize::MAX);
    for (word, licensed) in [
        ("ptakla", true),
        ("ptakle", false),
        ("ptekle", true),
        ("ptekla", false),
        ("ptala", true),
        ("ptale", false),
    ] {
        let parsed = !morpher.parse_word(word).analyses.is_empty();
        assert_eq!(parsed, licensed, "{word}");
    }
}
