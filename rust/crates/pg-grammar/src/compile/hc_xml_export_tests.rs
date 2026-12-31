//! Each construct the HC XML export writes, on the shared compile fixture.

use pg_snapshot::lexicon::{EntryRef, LexEntry, Msa, RefType, Sense};
use pg_snapshot::morphology::{AdhocProhibition, Adjacency, LexEntryInflType, MorphType};
use pg_snapshot::phonology::{MetathesisRule, PhonContext, PhonologicalRule, RuleDirection};
use pg_snapshot::Snapshot;

use super::test_support::compile_grammar;
use super::tests::{fixture, simple_allomorph, ws, Fixture};
use crate::model::PhonRuleDef;

/// The exported document, once it loads with as many entries and morphological rules as `compile` builds.
fn exported(snapshot: &Snapshot) -> String {
    let xml = super::export_hc_xml(snapshot).expect("exports");
    let loaded = crate::load(&xml).expect("loads");
    let (compiled, _) = compile_grammar(snapshot).expect("compiles");
    assert_eq!(loaded.entries.len(), compiled.entries.len(), "{xml}");
    assert_eq!(loaded.mrules.len(), compiled.mrules.len(), "{xml}");
    xml
}

fn entry(guid: &str, morph_type: MorphType, form: &str, msas: Vec<Msa>) -> LexEntry {
    let senses = msas
        .iter()
        .map(|msa| Sense {
            guid: format!("sense-{guid}-{}", msa.guid()),
            gloss: vec![ws("en", guid)],
            definition: Vec::new(),
            msa: Some(msa.guid().to_string()),
        })
        .collect();
    LexEntry {
        guid: guid.to_string(),
        citation_form: vec![ws("sen", form)],
        lexeme_morph_type: morph_type,
        allomorphs: vec![simple_allomorph(&format!("allo-{guid}"), morph_type, form)],
        msas,
        senses,
        entry_refs: Vec::new(),
    }
}

fn stem_msa(guid: &str, f: &Fixture) -> Msa {
    Msa::Stem {
        guid: guid.to_string(),
        part_of_speech: Some(f.noun_pos.clone()),
        inflection_class: None,
        features: None,
        exception_features: Vec::new(),
        from_parts_of_speech: Vec::new(),
        slots: Vec::new(),
    }
}

#[test]
fn an_irregular_variant_fills_a_required_slot_and_keeps_its_affix_out() {
    let (mut snapshot, f) = fixture();
    snapshot
        .morphology
        .lex_entry_infl_types
        .push(LexEntryInflType {
            guid: "infl-plural".to_string(),
            name: "Irregular Plural".to_string(),
            abbreviation: "irr.pl".to_string(),
            gloss_prepend: String::new(),
            gloss_append: ".IRR".to_string(),
            slots: vec!["slot-pl".to_string()],
            inflection_features: None,
        });
    let mut variant = entry("variant", MorphType::Stem, "kumi", Vec::new());
    variant.entry_refs = vec![EntryRef::Variant {
        guid: "ref".to_string(),
        ref_type: RefType::Variant,
        component_lexemes: vec![f.stem_entry.clone()],
        variant_entry_types: vec!["infl-plural".to_string()],
    }];
    snapshot.lexicon.entries.push(variant);
    let xml = exported(&snapshot);
    for expected in [
        "<Name>lexEntryInflTypes</Name>",
        "excludedMPRFeatures=",
        "+^0</PhoneticShape>",
        "dog.IRR",
    ] {
        assert!(xml.contains(expected), "{expected}: {xml}");
    }
}

#[test]
fn a_proclitic_is_a_clitic_stratum_entry() {
    let (mut snapshot, f) = fixture();
    snapshot.lexicon.entries.push(entry(
        "proclitic",
        MorphType::Proclitic,
        "mi",
        vec![stem_msa("msa-proclitic", &f)],
    ));
    let xml = exported(&snapshot);
    let clitics = &xml[xml.find("<Name>Clitics</Name>").expect("stratum")..];
    assert!(clitics.contains("<LexicalEntry "), "{xml}");
}

#[test]
fn a_circumfix_is_one_rule_from_its_halves() {
    let (mut snapshot, _) = fixture();
    let mut circumfix = entry(
        "circumfix",
        MorphType::Circumfix,
        "mi",
        vec![Msa::Derivational {
            guid: "msa-circumfix".to_string(),
            from_part_of_speech: Some("pos-noun".to_string()),
            to_part_of_speech: Some("pos-noun".to_string()),
            from_features: None,
            to_features: None,
            from_inflection_class: None,
            to_inflection_class: None,
            from_exception_features: Vec::new(),
            to_exception_features: Vec::new(),
            from_stem_name: None,
        }],
    );
    circumfix.allomorphs = vec![
        simple_allomorph("allo-lead", MorphType::Prefix, "si"),
        simple_allomorph("allo-trail", MorphType::Suffix, "mu"),
        simple_allomorph("allo-whole", MorphType::Circumfix, "si mu"),
    ];
    snapshot.lexicon.entries.push(circumfix);
    let xml = exported(&snapshot);
    assert!(
        xml.contains("si+</PhoneticShape>") && xml.contains("+mu</PhoneticShape>"),
        "{xml}"
    );
}

#[test]
fn several_stem_msas_of_one_entry_are_several_entries() {
    let (mut snapshot, f) = fixture();
    let second = stem_msa("msa-second", &f);
    let stem = &mut snapshot.lexicon.entries[0];
    stem.senses.push(Sense {
        guid: "sense-second".to_string(),
        gloss: vec![ws("en", "hound")],
        definition: Vec::new(),
        msa: Some("msa-second".to_string()),
    });
    stem.msas.push(second);
    snapshot.lexicon.msa_equality = Some(Vec::new());
    let xml = exported(&snapshot);
    assert_eq!(xml.matches("<LexicalEntry ").count(), 2, "{xml}");
}

fn prohibition(allomorph: bool, disabled: bool, others: &[&str]) -> AdhocProhibition {
    let others = others.iter().map(|o| o.to_string()).collect();
    let (guid, adjacency) = ("adhoc".to_string(), Adjacency::Anywhere);
    if allomorph {
        AdhocProhibition::Allomorph {
            guid,
            disabled,
            primary: "allo-stem".to_string(),
            others,
            adjacency,
        }
    } else {
        AdhocProhibition::Morpheme {
            guid,
            disabled,
            primary: "msa-stem".to_string(),
            others,
            adjacency,
        }
    }
}

#[test]
fn ad_hoc_prohibitions_are_co_occurrence_rules() {
    let (mut snapshot, _) = fixture();
    snapshot.morphology.adhoc_prohibitions = vec![
        prohibition(false, false, &["msa-suffix"]),
        prohibition(true, false, &["allo-suffix"]),
        prohibition(true, true, &["allo-suffix"]),
    ];
    let xml = exported(&snapshot);
    for element in ["<MorphemeCoOccurrenceRule ", "<AllomorphCoOccurrenceRule "] {
        assert_eq!(xml.matches(element).count(), 1, "{element}: {xml}");
    }
}

#[test]
fn a_prohibition_naming_something_unwritten_is_refused() {
    let (mut snapshot, _) = fixture();
    snapshot.morphology.adhoc_prohibitions = vec![prohibition(true, false, &["allo-gone"])];
    let refusal = super::export_hc_xml(&snapshot).expect_err("refused");
    assert!(
        refusal
            .refusals
            .iter()
            .any(|r| r.code == "adhoc_prohibitions_unsupported"),
        "{refusal}"
    );
}

#[test]
fn a_metathesis_rule_keeps_the_switches_compile_gives_it() {
    let (mut snapshot, _) = fixture();
    let segment = |phoneme: &str| PhonContext::Segment {
        phoneme: phoneme.to_string(),
    };
    snapshot
        .phonology
        .rules
        .push(PhonologicalRule::Metathesis(MetathesisRule {
            guid: "swap".to_string(),
            name: "Swap".to_string(),
            direction: RuleDirection::LeftToRight,
            structural_description: vec![segment("ph-k"), segment("ph-t")],
            left_switch_index: 0,
            right_switch_index: 1,
        }));
    let loaded = crate::load(&exported(&snapshot)).expect("loads");
    let (compiled, _) = compile_grammar(&snapshot).expect("compiles");
    let switches = |rules: &[PhonRuleDef]| match rules {
        [PhonRuleDef::Metathesis(rule)] => (rule.left_switch, rule.right_switch),
        other => panic!("{other:?}"),
    };
    assert_eq!(switches(&loaded.prules), switches(&compiled.prules));
}
