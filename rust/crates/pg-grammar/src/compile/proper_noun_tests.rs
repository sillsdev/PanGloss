//! Which parts of speech the compiled grammar flags as GOLD ProperNoun.

use pg_snapshot::morphology::PartOfSpeech;

use super::tests::{compile_recording_ok, fixture};

pub(super) fn pos_with_catalog(
    guid: &str,
    catalog: Option<&str>,
    children: Vec<PartOfSpeech>,
) -> PartOfSpeech {
    PartOfSpeech {
        guid: guid.to_string(),
        name: guid.to_string(),
        abbreviation: guid.to_string(),
        catalog_source_id: catalog.map(str::to_string),
        children,
        inflection_classes: Vec::new(),
        default_inflection_class: None,
        inflectable_features: Vec::new(),
        stem_names: Vec::new(),
        affix_slots: Vec::new(),
        affix_templates: Vec::new(),
    }
}

/// A POS is a proper noun when its own catalog id, or an ancestor's, is GOLD ProperNoun; a POS with another id or none is not.
#[test]
fn the_grammar_flags_gold_proper_noun_parts_of_speech_and_their_descendants() {
    let (mut snapshot, _f) = fixture();
    snapshot.morphology.parts_of_speech.push(pos_with_catalog(
        "pos-proper",
        Some("ProperNoun"),
        vec![pos_with_catalog("pos-proper-child", None, Vec::new())],
    ));
    snapshot.morphology.parts_of_speech.push(pos_with_catalog(
        "pos-other",
        Some("Noun"),
        vec![pos_with_catalog("pos-other-child", None, Vec::new())],
    ));
    let (grammar, _warnings, _inventory, _issues) = compile_recording_ok(&snapshot);
    let syn = &grammar.syn_features;
    assert!(syn.is_proper_noun_pos("pos-proper"));
    assert!(syn.is_proper_noun_pos("pos-proper-child"), "a descendant");
    assert!(!syn.is_proper_noun_pos("pos-other"));
    assert!(!syn.is_proper_noun_pos("pos-other-child"));
    assert!(!syn.is_proper_noun_pos("no-such-pos"));
}

/// Without catalog ids no POS is flagged.
#[test]
fn a_grammar_without_catalog_ids_flags_no_part_of_speech() {
    let (snapshot, f) = fixture();
    let (grammar, _warnings, _inventory, _issues) = compile_recording_ok(&snapshot);
    assert!(grammar.syn_features.proper_noun_pos.is_empty());
    assert!(!grammar.syn_features.is_proper_noun_pos(&f.noun_pos));
}
