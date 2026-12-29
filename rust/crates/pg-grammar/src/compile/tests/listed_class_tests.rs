//! A segment list in a FieldWorks project whose sounds have features, as HCLoader builds it: `StrRep` only for a phoneme with no features (#1895).
use super::*;

use crate::model::{Grammar, NaturalClassKind};
use crate::widened_class_warnings;

fn compiled(classes: &[(&str, &[&str])]) -> Grammar {
    let (mut snapshot, _) = fixture();
    let frontness = add_front_feature_class_and_rewrite_rule(&mut snapshot);
    add_explicit_feature_valued_segment(&mut snapshot, "q", &frontness);
    add_explicit_featureless_segment(&mut snapshot, "w");
    for (name, phonemes) in classes {
        snapshot
            .phonology
            .natural_classes
            .push(SnapNaturalClass::Segments {
                guid: name.to_string(),
                name: name.to_string(),
                display_name: None,
                phonemes: phonemes.iter().map(|p| p.to_string()).collect(),
            });
    }
    compile_output(&snapshot).unwrap().grammar
}

fn members(grammar: &Grammar, name: &str) -> String {
    let class = grammar
        .natural_classes
        .iter()
        .find(|class| class.name.as_deref() == Some(name))
        .unwrap();
    let table = &grammar.char_tables[0];
    crate::segment::nat_class_member_ids(table, class)
        .into_iter()
        .map(|id| table.get(id).representations()[0].clone())
        .collect()
}

#[test]
fn one_featured_member_makes_the_list_its_shared_features() {
    let grammar = compiled(&[
        ("back", &["ph-valued-q"]),
        ("mixed", &["ph-valued-q", "ph-k"]),
    ]);
    // Sounds with no features fit any value; `q` is the only one authored back.
    let back = members(&grammar, "back");
    assert!(
        back.contains('q') && back.contains('k') && back.contains('w'),
        "{back}"
    );
    // `k` has no feature, so nothing is shared and every sound fits.
    let mixed = members(&grammar, "mixed");
    assert_eq!(mixed, members(&grammar, "back"));
    assert!(grammar
        .natural_classes
        .iter()
        .filter(|class| matches!(class.name.as_deref(), Some("back" | "mixed")))
        .all(|class| matches!(class.kind, NaturalClassKind::SharedFeatures { .. })));
}

#[test]
fn a_list_of_featureless_phonemes_also_takes_every_featured_sound() {
    let grammar = compiled(&[("plain", &["ph-k"])]);
    let plain = members(&grammar, "plain");
    assert!(plain.contains('k') && plain.contains('q'), "{plain}");
    assert!(!plain.contains('w') && !plain.contains('t'), "{plain}");
    let warnings = widened_class_warnings(&compiled(&[("plain", &["ph-k"])]));
    assert!(
        warnings[0]
            .message
            .contains(r#""plain" lists k; the parser also matches"#),
        "{warnings:?}"
    );
}

#[test]
fn a_project_without_features_keeps_the_list() {
    let (mut snapshot, _) = fixture();
    snapshot
        .phonology
        .natural_classes
        .push(SnapNaturalClass::Segments {
            guid: "plain".to_string(),
            name: "plain".to_string(),
            display_name: None,
            phonemes: vec!["ph-k".to_string()],
        });
    let grammar = compile_output(&snapshot).unwrap().grammar;
    assert_eq!(members(&grammar, "plain"), "k");
}
