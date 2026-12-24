//! Which pinned conformance grammars use an unsupported rule shape: every listed rule, no other.

use pg_conformance_fixtures::{discover_scoped, ConformanceScope};
use pg_grammar::unsupported_rules::unsupported_rule_findings;
use std::collections::BTreeSet;

/// `(fixture label, grammar.xml rule id, shape id)`; matches `declined-rules.tsv`.
const MUST_FLAG: &[(&str, &str, &str)] = &[(
    "machine:edge-cases/epenthesis-fed-merge",
    "prEpenthesis",
    "insert-many",
)];

#[test]
fn exactly_the_listed_conformance_rules_are_flagged() {
    let fixtures = discover_scoped(ConformanceScope::All);
    assert!(!fixtures.is_empty());
    let mut flagged = BTreeSet::new();
    for fixture in &fixtures {
        let Ok(grammar) = pg_grammar::load(&fixture.load_grammar_xml()) else {
            continue;
        };
        for finding in unsupported_rule_findings(&grammar) {
            flagged.insert((fixture.label(), finding.rule_id, finding.shape.to_string()));
        }
    }
    let listed: BTreeSet<_> = MUST_FLAG
        .iter()
        .map(|(fixture, rule, shape)| (fixture.to_string(), rule.to_string(), shape.to_string()))
        .collect();
    let missing: Vec<_> = listed.difference(&flagged).collect();
    let extra: Vec<_> = flagged.difference(&listed).collect();
    assert!(
        missing.is_empty() && extra.is_empty(),
        "unsupported rules differ from the list\nmissing (listed, not flagged): {missing:#?}\nextra (flagged, not listed): {extra:#?}"
    );
}
