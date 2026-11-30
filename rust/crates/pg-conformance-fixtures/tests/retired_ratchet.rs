//! `conformance-retired/` is shrinking test input only; see sillsdev/PanGloss#602.

const RETIRED_CASE_CEILING: usize = 133;

#[test]
fn conformance_retired_count_only_shrinks() {
    let count = pg_conformance_fixtures::retired_fixtures().len();
    assert!(
        count <= RETIRED_CASE_CEILING,
        "conformance-retired/ holds {count} cases, above the ceiling {RETIRED_CASE_CEILING}; it may only shrink (sillsdev/PanGloss#602)"
    );
}
