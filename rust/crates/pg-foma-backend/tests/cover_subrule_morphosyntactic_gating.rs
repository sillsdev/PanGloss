//! Pins the correct behavior for a `PhonologicalSubrule` gated by `requiredPartsOfSpeech` on a POS a `MorphologicalRule` sets within the same derivation: the capability gate's `Admit` verdict, and the oracle's correct disambiguation of the same phonological environment reached via two different derivation states.
//! See `docs/conformance/representative-typology-basis.md` S1.2.7.

use std::fs;

use pg_foma::capability::CompileDecision;
use pg_foma_backend::backend_selection::best_case_for_grammar;
use pg_grammar::model::Grammar;
use pg_parse::{Morpher, ParseOptions};

fn fixture_path() -> std::path::PathBuf {
    pg_conformance_fixtures::require_fixture(
        "edge-cases",
        "subrule-morphosyntactic-gating-linear-order",
    )
    .grammar_path()
}

fn load() -> Grammar {
    let path = fixture_path();
    let xml = fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    pg_grammar::load(&xml).unwrap_or_else(|e| panic!("fixture failed to load: {e}\n{xml}"))
}

/// The capability gate's own verdict: `Admit` -- `SubruleGating` costs nothing extra.
#[test]
fn capability_gate_admits_subrule_gated_grammar() {
    let g = load();
    assert_eq!(
        best_case_for_grammar(&g),
        CompileDecision::Admit,
        "a grammar whose only ConfigPredicate-relevant characteristic is SubruleGating (Proven) \
         must Admit, never Refuse or ConfirmOnly"
    );
}

/// The oracle disambiguates the same phonological environment reached via two different derivation states: `pat` (no derivation, gate blocked) vs. `bat` (derived via `mrDerive`, gate licensed).
#[test]
fn oracle_correctly_gates_the_alternation_by_derivation_state() {
    let g = std::sync::Arc::new(load());
    let morpher = Morpher::new(g.clone(), usize::MAX);

    let bare = morpher.parse_word_opts("pat", &ParseOptions::default());
    assert!(!bare.invalid_shape);
    assert_eq!(
        bare.signature(),
        "ROOT1|pat",
        "the underived word must surface unchanged -- the gate must not fire without mrDerive"
    );

    let derived = morpher.parse_word_opts("bat", &ParseOptions::default());
    assert!(!derived.invalid_shape);
    assert_eq!(
        derived.signature(),
        "ROOT1+DERIVE|bat",
        "the derived word must show the alternation -- the gate must fire once mrDerive sets \
         posDerived"
    );
}
