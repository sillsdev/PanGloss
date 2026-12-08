use crate::grammar_health::check_grammar_health;
use crate::grammar_health::code::diagnostic_advice;
use crate::grammar_health::code::GrammarHealthCode;
use crate::grammar_health::subject::GrammarHealthSubject;
use crate::grammar_health::test_support::grammar;
use crate::grammar_health::test_support::DISTINCT_BUNDLES_XML;
use crate::grammar_health::test_support::TWO_SEGMENTS_SHARE_BUNDLE_XML;
use crate::grammar_health::test_support::ZERO_FEATURE_SYSTEM_XML;
use pg_snapshot::*;

#[test]
fn two_segments_share_feature_bundle_reports_both_by_name() {
    let g = grammar(TWO_SEGMENTS_SHARE_BUNDLE_XML);
    let diagnostics = check_grammar_health(&g, None).expect("grammar-health checks");
    assert_eq!(diagnostics.len(), 1);
    let diagnostic = &diagnostics[0];
    assert_eq!(diagnostic.code, GrammarHealthCode::DuplicateFeatureBundle);
    assert_eq!(diagnostic.level, DiagnosticLevel::Error);
    assert!(diagnostic.message.contains("Phonemes a, b"));
    assert!(diagnostic.message.contains("share the same feature values"));
    assert_eq!(
        diagnostic.guidance.as_deref(),
        Some(diagnostic_advice(&diagnostic.code).unwrap().guidance)
    );
    assert!(matches!(
        &diagnostic.subjects[0],
        GrammarHealthSubject { kind: FwClass::PhPhonemeSet, title, .. } if title == "table1"
    ));
}

#[test]
fn every_segment_has_distinct_feature_bundle_no_diagnostics() {
    let g = grammar(DISTINCT_BUNDLES_XML);
    assert!(check_grammar_health(&g, None)
        .expect("grammar-health checks")
        .is_empty());
}

#[test]
fn no_phonological_feature_system_does_not_flag_trivially_identical_bundles() {
    // No `<PhonologicalFeatureSystem>` at all (the real Sena shape) -- every bundle is the same empty struct, so this must not report a duplicate.
    let g = grammar(ZERO_FEATURE_SYSTEM_XML);
    assert!(check_grammar_health(&g, None)
        .expect("grammar-health checks")
        .is_empty());
}
