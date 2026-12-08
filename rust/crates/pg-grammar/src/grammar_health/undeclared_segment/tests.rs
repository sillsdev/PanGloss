use super::*;
use crate::grammar_health::check_grammar_health;
use crate::grammar_health::code::diagnostic_advice;
use crate::grammar_health::code::GrammarHealthCode;
use crate::grammar_health::test_support::grammar;
use crate::grammar_health::test_support::insert_segments_shape_mut;
use crate::grammar_health::test_support::undeclared_shape;
use crate::grammar_health::test_support::AFFIX_INSERT_SEGMENTS_XML;
use crate::grammar_health::test_support::CLEAN_LEXICON_XML;
use crate::grammar_health::test_support::COMPOUNDING_INSERT_SEGMENTS_XML;
use pg_snapshot::*;

#[test]
fn clean_grammar_no_diagnostics_at_all() {
    let g = grammar(CLEAN_LEXICON_XML);
    assert!(check_grammar_health(&g, None)
        .expect("grammar-health checks")
        .is_empty());
}

/// A hand-built `Shape` bypassing the table's own validated segmentation -- mirrors C#'s own test note that direct object-model construction need not go through it.

#[test]
fn lexical_entry_uses_segment_no_table_declares_reports_diagnostic() {
    let mut g = grammar(CLEAN_LEXICON_XML);
    g.entries[0].allomorphs[0].shape.shape = undeclared_shape();

    let diagnostics = check_grammar_health(&g, None).expect("grammar-health checks");
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(diagnostics[0].code, GrammarHealthCode::UndeclaredSegment);
    assert_eq!(diagnostics[0].level, DiagnosticLevel::Warning);
    assert!(diagnostics[0].message.contains("Lexical entry 'ab'"));
    assert!(diagnostics[0]
        .message
        .contains("missing from the phoneme inventory"));
    let guidance = diagnostics[0]
        .guidance
        .as_deref()
        .expect("FieldWorks guidance");
    assert!(guidance.contains("Grammar > Phonemes"));
}

/// Finds the sole `InsertSegments` action inside `grammar.mrules[0]`'s single allomorph.

#[test]
fn affix_process_rule_insert_segments_undeclared_reports_diagnostic() {
    let mut g = grammar(AFFIX_INSERT_SEGMENTS_XML);
    *insert_segments_shape_mut(&mut g) = undeclared_shape();

    let diagnostics = check_grammar_health(&g, None).expect("grammar-health checks");
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(diagnostics[0].code, GrammarHealthCode::UndeclaredSegment);
    assert_eq!(
        diagnostics[0].message,
        "Inflectional affix 'plural' uses a phoneme that is missing from the phoneme inventory."
    );
    assert_eq!(
        diagnostics[0].guidance.as_deref(),
        Some(diagnostic_advice(&diagnostics[0].code).unwrap().guidance)
    );
}

#[test]
fn affix_description_uses_the_source_msa_class() {
    for (class, label) in [
        (FwClass::MoDerivAffMsa, "Derivational affix"),
        (FwClass::MoUnclassifiedAffixMsa, "Unclassified affix"),
    ] {
        let mut g = grammar(AFFIX_INSERT_SEGMENTS_XML);
        *insert_segments_shape_mut(&mut g) = undeclared_shape();
        let MorphRuleDef::AffixProcess(def) = &g.mrules[0] else {
            panic!("expected an AffixProcess rule");
        };
        g.morphemes[def.morpheme.0 as usize].source_msa_class = Some(class);

        let diagnostics = check_grammar_health(&g, None).expect("grammar-health checks");
        assert_eq!(diagnostics.len(), 1);
        assert_eq!(
            diagnostics[0].message,
            format!("{label} 'plural' uses a phoneme that is missing from the phoneme inventory.")
        );
        assert_eq!(diagnostics[0].subjects[1].kind, class);
    }
}

#[test]
fn compounding_rule_insert_segments_undeclared_reports_diagnostic() {
    let mut g = grammar(COMPOUNDING_INSERT_SEGMENTS_XML);
    let MorphRuleDef::Compounding(def) = &mut g.mrules[0] else {
        panic!("expected a Compounding rule");
    };
    let mut replaced = false;
    for action in &mut def.subrules[0].rhs {
        if let OutputAction::InsertSegments { shape, .. } = action {
            shape.shape = undeclared_shape();
            replaced = true;
        }
    }
    assert!(replaced, "fixture must contain an InsertSegments action");

    let diagnostics = check_grammar_health(&g, None).expect("grammar-health checks");
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(diagnostics[0].code, GrammarHealthCode::UndeclaredSegment);
    assert_eq!(
        diagnostics[0].message,
        "Compound rule 'compound1' uses a phoneme that is missing from the phoneme inventory."
    );
    assert_eq!(
        diagnostics[0].guidance.as_deref(),
        Some(diagnostic_advice(&diagnostics[0].code).unwrap().guidance)
    );
}
