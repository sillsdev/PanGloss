//! The id rules of docs/formats/screen.md "Queries", on a grammar compiled from a code-built FieldWorks snapshot.

use pg_grammar::model::{Grammar, MorphRuleDef};
use pg_snapshot::feature::FeatureSystems;
use pg_snapshot::lexicon::{Allomorph, EntryRef, LexEntry, Lexicon, Msa, RefType, Sense};
use pg_snapshot::morphology::{
    AffixSlot, AffixTemplate, CompoundConstituentRequirement, CompoundOutcome, CompoundRule,
    LexEntryInflType, MorphType, Morphology, PartOfSpeech,
};
use pg_snapshot::phonology::{BoundaryMarker, Phoneme, Phonology};
use pg_snapshot::project::Project;
use pg_snapshot::{Snapshot, WsForm};

use super::*;

fn ws(form: &str) -> WsForm {
    WsForm {
        ws: "sen".to_string(),
        form: form.to_string(),
    }
}

fn allomorph(guid: &str, morph_type: MorphType, form: &str) -> Allomorph {
    Allomorph {
        guid: guid.to_string(),
        morph_type,
        is_abstract: false,
        forms: vec![ws(form)],
        environments: Vec::new(),
        positions: Vec::new(),
        stem_name: None,
        inflection_classes: Vec::new(),
        ms_env_features: None,
        ms_env_part_of_speech: None,
        process: None,
    }
}

fn phoneme(rep: &str) -> Phoneme {
    Phoneme {
        guid: format!("ph-{rep}"),
        name: rep.to_string(),
        representations: vec![ws(rep)],
        features: None,
        basic_ipa_symbol: None,
    }
}

const SLOT: &str = "slot-pl";
const STEM_ENTRY: &str = "entry-stem";
const STEM_MSA: &str = "msa-stem";
const SUFFIX_ENTRY: &str = "entry-suffix";
const SUFFIX_MSA: &str = "msa-suffix";
const VARIANT_ENTRY: &str = "entry-variant";
const INFL_TYPE: &str = "infl-irregular";
const ENDO: &str = "compound-endo";
const EXO: &str = "compound-exo";

/// A noun with a stem, a suffix, a variant of the stem, a null affix and two compounds.
fn grammar(no_default_compounding: bool) -> Grammar {
    build(no_default_compounding, true)
}

fn build(no_default_compounding: bool, authored_compounds: bool) -> Grammar {
    build_with(no_default_compounding, authored_compounds, |_| {})
}

fn build_with(
    no_default_compounding: bool,
    authored_compounds: bool,
    edit: impl FnOnce(&mut Vec<LexEntry>),
) -> Grammar {
    let noun = PartOfSpeech {
        guid: "pos-noun".to_string(),
        name: "Noun".to_string(),
        abbreviation: "n".to_string(),
        children: Vec::new(),
        inflection_classes: Vec::new(),
        default_inflection_class: None,
        inflectable_features: Vec::new(),
        stem_names: Vec::new(),
        affix_slots: vec![AffixSlot {
            guid: SLOT.to_string(),
            name: "Pl".to_string(),
            optional: false,
        }],
        affix_templates: vec![AffixTemplate {
            guid: "tmpl".to_string(),
            name: "T".to_string(),
            disabled: false,
            prefix_slots: Vec::new(),
            suffix_slots: vec![SLOT.to_string()],
            is_final: true,
        }],
    };
    let stem = LexEntry {
        guid: STEM_ENTRY.to_string(),
        citation_form: vec![ws("kuma")],
        lexeme_morph_type: MorphType::Stem,
        allomorphs: vec![allomorph("allo-stem", MorphType::Stem, "kuma")],
        msas: vec![Msa::Stem {
            guid: STEM_MSA.to_string(),
            part_of_speech: Some("pos-noun".to_string()),
            inflection_class: None,
            features: None,
            exception_features: Vec::new(),
            from_parts_of_speech: Vec::new(),
            slots: Vec::new(),
        }],
        senses: vec![Sense {
            guid: "sense-stem".to_string(),
            gloss: vec![WsForm {
                ws: "en".to_string(),
                form: "dog".to_string(),
            }],
            definition: Vec::new(),
            msa: Some(STEM_MSA.to_string()),
        }],
        entry_refs: Vec::new(),
    };
    let suffix = LexEntry {
        guid: SUFFIX_ENTRY.to_string(),
        citation_form: vec![ws("-ta")],
        lexeme_morph_type: MorphType::Suffix,
        allomorphs: vec![allomorph("allo-suffix", MorphType::Suffix, "ta")],
        msas: vec![Msa::Inflectional {
            guid: SUFFIX_MSA.to_string(),
            part_of_speech: Some("pos-noun".to_string()),
            slots: vec![SLOT.to_string()],
            features: None,
            exception_features: Vec::new(),
        }],
        senses: vec![Sense {
            guid: "sense-suffix".to_string(),
            gloss: vec![WsForm {
                ws: "en".to_string(),
                form: "PL".to_string(),
            }],
            definition: Vec::new(),
            msa: Some(SUFFIX_MSA.to_string()),
        }],
        entry_refs: Vec::new(),
    };
    let variant = LexEntry {
        guid: VARIANT_ENTRY.to_string(),
        citation_form: vec![ws("kumi")],
        lexeme_morph_type: MorphType::Stem,
        allomorphs: vec![allomorph("allo-variant", MorphType::Stem, "kumi")],
        msas: Vec::new(),
        senses: Vec::new(),
        entry_refs: vec![EntryRef::Variant {
            ref_type: RefType::Variant,
            guid: "entryref-variant".to_string(),
            component_lexemes: vec![STEM_ENTRY.to_string()],
            variant_entry_types: vec![INFL_TYPE.to_string()],
        }],
    };
    let mut morphology = Morphology {
        parts_of_speech: vec![noun],
        lex_entry_infl_types: vec![LexEntryInflType {
            guid: INFL_TYPE.to_string(),
            name: "Irregular".to_string(),
            abbreviation: "irr".to_string(),
            gloss_prepend: String::new(),
            gloss_append: ".IRR".to_string(),
            slots: vec![SLOT.to_string()],
            inflection_features: None,
        }],
        compound_rules: if !authored_compounds {
            Vec::new()
        } else {
            vec![
                CompoundRule::Endocentric {
                    guid: ENDO.to_string(),
                    name: "Endo".to_string(),
                    disabled: false,
                    head_last: true,
                    left: CompoundConstituentRequirement::default(),
                    right: CompoundConstituentRequirement::default(),
                    overriding: CompoundOutcome::default(),
                },
                CompoundRule::Exocentric {
                    guid: EXO.to_string(),
                    name: "Exo".to_string(),
                    disabled: false,
                    left: CompoundConstituentRequirement::default(),
                    right: CompoundConstituentRequirement::default(),
                    to: CompoundOutcome {
                        part_of_speech: Some("pos-noun".to_string()),
                        ..CompoundOutcome::default()
                    },
                },
            ]
        },
        ..Morphology::default()
    };
    morphology.parser_parameters.no_default_compounding = no_default_compounding;
    let snapshot = Snapshot::new(
        Project {
            name: "Test".to_string(),
            vernacular_writing_systems: vec!["sen".to_string()],
            analysis_writing_systems: vec!["en".to_string()],
            exemplar_characters: Vec::new(),
        },
        FeatureSystems::default(),
        Phonology {
            phonemes: ["k", "t", "m", "s", "a", "i", "u"]
                .iter()
                .map(|p| phoneme(p))
                .collect(),
            boundary_markers: vec![BoundaryMarker {
                guid: "bd-plus".to_string(),
                name: "+".to_string(),
                representations: vec![ws("+")],
            }],
            ..Phonology::default()
        },
        morphology,
        Lexicon {
            msa_equality: None,
            entries: {
                let mut entries = vec![stem, suffix, variant];
                edit(&mut entries);
                entries
            },
        },
    );
    pg_grammar::compile_project(&snapshot)
        .expect("the fixture compiles")
        .0
}

fn obj(kind: &str, id: Option<&str>, may_be_absent: bool) -> QueryObject {
    QueryObject {
        kind: kind.to_string(),
        id: id.map(str::to_string),
        may_be_absent,
    }
}

fn one(g: &Grammar, kind: &str, id: Option<&str>, absent_ok: bool) -> ResolvedQuery {
    let spec = QuerySpec {
        name: "q".to_string(),
        objects: vec![obj(kind, id, absent_ok)],
    };
    resolve(g, &[], &spec, ResolveOptions::default())
}

fn entry_ids(g: &Grammar, q: &ResolvedQuery) -> Vec<String> {
    let mut v: Vec<String> = g
        .entries
        .iter()
        .enumerate()
        .filter(|(i, _)| q.mark.tags.contains(&Tag::root(*i as u32)))
        .map(|(_, e)| g.morphemes[e.morpheme.0 as usize].xml_key.clone())
        .collect();
    v.sort();
    v
}

fn rule_keys(g: &Grammar, q: &ResolvedQuery) -> Vec<String> {
    let mut v: Vec<String> = g
        .mrules
        .iter()
        .enumerate()
        .filter(|(i, _)| q.mark.tags.contains(&Tag::rule(*i as u32)))
        .map(|(_, r)| match r {
            MorphRuleDef::Compounding(c) => c.xml_id.clone(),
            other => g.morphemes[other.morpheme().unwrap().0 as usize]
                .xml_key
                .clone(),
        })
        .collect();
    v.sort();
    v
}

#[test]
fn a_root_guid_marks_the_entry_and_the_variant_copy_built_from_its_msa() {
    let g = grammar(false);
    let q = one(&g, "root", Some(STEM_ENTRY), false);
    assert_eq!(q.status, MemberStatus::Followed);
    let mut expected = vec![STEM_MSA.to_string(), format!("{VARIANT_ENTRY}#{STEM_MSA}")];
    expected.sort();
    assert_eq!(
        entry_ids(&g, &q),
        expected,
        "the main entry and its variant copy"
    );
    assert_eq!(q.members[0].matched, 2);
    assert_eq!(q.expands.roots, 2);
    // the variant's own GUID marks the variant copy alone
    let v = one(&g, "root", Some(VARIANT_ENTRY), false);
    assert_eq!(
        entry_ids(&g, &v),
        vec![format!("{VARIANT_ENTRY}#{STEM_MSA}")]
    );
}

#[test]
fn an_affix_msa_guid_marks_its_rule_and_a_null_affix_resolves_through_its_inflection_type() {
    let g = grammar(false);
    let q = one(&g, "affix", Some(SUFFIX_MSA), false);
    assert_eq!(q.status, MemberStatus::Followed);
    assert_eq!(rule_keys(&g, &q), vec![SUFFIX_MSA.to_string()]);
    assert!(entry_ids(&g, &q).is_empty());
    // the inflection type marks the null affix AND the variant copy of that type, both at once
    let t = one(&g, "affix", Some(INFL_TYPE), false);
    assert_eq!(t.status, MemberStatus::Followed);
    assert_eq!(rule_keys(&g, &t), vec![format!("null-affix#{INFL_TYPE}")]);
    assert_eq!(
        entry_ids(&g, &t),
        vec![format!("{VARIANT_ENTRY}#{STEM_MSA}")]
    );
    assert_eq!(t.members[0].matched, 2);
}

#[test]
fn a_compound_rule_guid_marks_both_exocentric_halves_and_the_endocentric_rule() {
    let g = grammar(false);
    let exo = one(&g, "compound-rule", Some(EXO), false);
    assert_eq!(exo.status, MemberStatus::Followed);
    assert_eq!(
        rule_keys(&g, &exo),
        vec!["exo-left#Exo".to_string(), "exo-right#Exo".to_string()]
    );
    assert_eq!(exo.members[0].matched, 2);
    let endo = one(&g, "compound-rule", Some(ENDO), false);
    assert_eq!(rule_keys(&g, &endo), vec!["endo#Endo".to_string()]);
}

#[test]
fn compound_default_marks_both_defaults_and_is_absent_when_the_project_turned_them_off() {
    let g = build(false, false);
    let q = one(&g, "compound-default", None, false);
    assert_eq!(q.status, MemberStatus::Followed);
    assert_eq!(
        rule_keys(&g, &q),
        vec![
            "Default Left Head Compounding".to_string(),
            "Default Right Head Compounding".to_string()
        ]
    );
    let off = build(true, false);
    let q = one(&off, "compound-default", None, false);
    assert_eq!(q.status, MemberStatus::Absent, "no flag needed");
    let authored = grammar(false);
    let q = one(&authored, "compound-default", None, false);
    assert_eq!(q.status, MemberStatus::Absent, "no flag needed");
    assert!(q.code.is_none());
    let with_id = one(&g, "compound-default", Some("x"), false);
    assert_eq!(with_id.status, MemberStatus::Refused);
    assert_eq!(with_id.code, Some(UNEXPECTED_ID));
}

#[test]
fn a_guid_of_another_kind_is_a_kind_mismatch_even_when_flagged() {
    let g = grammar(false);
    for (kind, id) in [
        ("root", SUFFIX_MSA),
        ("root", ENDO),
        ("affix", STEM_ENTRY),
        ("affix", STEM_MSA),
        ("affix", EXO),
        ("compound-rule", STEM_ENTRY),
        ("compound-rule", SUFFIX_MSA),
    ] {
        for flagged in [false, true] {
            let q = one(&g, kind, Some(id), flagged);
            assert_eq!(q.status, MemberStatus::Refused, "{kind} {id}");
            assert_eq!(q.code, Some(KIND_MISMATCH), "{kind} {id} flagged {flagged}");
            assert!(q.mark.tags.is_empty());
        }
    }
}

#[test]
fn an_id_nothing_has_is_unknown_unless_flagged_in_which_case_the_member_is_absent() {
    let g = grammar(false);
    for kind in ["root", "affix", "compound-rule"] {
        let unflagged = one(&g, kind, Some("nothing"), false);
        assert_eq!(unflagged.status, MemberStatus::Refused, "{kind}");
        assert_eq!(unflagged.code, Some(UNKNOWN_ID));
        let flagged = one(&g, kind, Some("nothing"), true);
        assert_eq!(flagged.status, MemberStatus::Absent, "{kind}");
        assert!(flagged.code.is_none());
        assert!(flagged.mark.tags.is_empty());
    }
}

#[test]
fn a_flag_is_ignored_when_the_id_matches() {
    let g = grammar(false);
    let q = one(&g, "root", Some(STEM_ENTRY), true);
    assert_eq!(q.status, MemberStatus::Followed);
    assert_eq!(q.members[0].status, MemberStatus::Followed);
}

#[test]
fn one_refused_member_refuses_the_whole_query_and_absent_members_drop_out() {
    let g = grammar(false);
    let spec = |objects: Vec<QueryObject>| QuerySpec {
        name: "q".to_string(),
        objects,
    };
    let refused = resolve(
        &g,
        &[],
        &spec(vec![
            obj("root", Some(STEM_ENTRY), false),
            obj("affix", Some("nothing"), false),
        ]),
        ResolveOptions::default(),
    );
    assert_eq!(refused.status, MemberStatus::Refused);
    assert_eq!(refused.code, Some(UNKNOWN_ID));
    assert!(refused.mark.tags.is_empty(), "never a followed subset");
    assert_eq!(refused.members[0].status, MemberStatus::Followed);
    assert_eq!(refused.members[1].status, MemberStatus::Refused);
    let mixed = resolve(
        &g,
        &[],
        &spec(vec![
            obj("root", Some("nothing"), true),
            obj("affix", Some(SUFFIX_MSA), false),
        ]),
        ResolveOptions::default(),
    );
    assert_eq!(mixed.status, MemberStatus::Followed);
    assert_eq!(rule_keys(&g, &mixed), vec![SUFFIX_MSA.to_string()]);
}

#[test]
fn kinds_are_followed_refused_by_name_or_unknown() {
    let g = grammar(false);
    let code = |kind: &str| one(&g, kind, Some("x"), false).code;
    assert_eq!(code("phon-rule"), Some(UNFOLLOWABLE_PHON_RULE));
    assert_eq!(
        code("template"),
        Some("mark.unfollowable.template-structure")
    );
    assert_eq!(
        code("natural-class"),
        Some("mark.unfollowable.natural-class")
    );
    assert_eq!(code("stratum"), Some("mark.unfollowable.stratum"));
    assert_eq!(code("character-table"), Some("mark.unfollowable.alphabet"));
    assert_eq!(code("category"), Some("mark.unfollowable.category"));
    assert_eq!(code("flux-capacitor"), Some(UNKNOWN_KIND));
    // a refused kind is refused even when its id is absent and flagged
    let q = one(&g, "phon-rule", Some("x"), true);
    assert_eq!(q.code, Some(UNFOLLOWABLE_PHON_RULE));
}

#[test]
fn a_hc_xml_grammar_without_source_guids_is_addressed_by_its_authored_ids() {
    let mut g = grammar(false);
    for e in &mut g.entries {
        e.source_guid = None;
    }
    for m in &mut g.morphemes {
        m.source_msa_guid = None;
        m.source_infl_type_guid = None;
        m.owner = None;
    }
    for r in &mut g.mrules {
        if let MorphRuleDef::Compounding(c) = r {
            c.source_guid = None;
        }
    }
    // entries by their authored id (a GUID in this fixture), rules by their morpheme key, compounds by xml id
    let root = one(&g, "root", Some(STEM_ENTRY), false);
    assert_eq!(root.status, MemberStatus::Followed);
    assert_eq!(root.members[0].matched, 1);
    let affix = one(&g, "affix", Some(SUFFIX_MSA), false);
    assert_eq!(affix.status, MemberStatus::Followed);
    let compound = one(&g, "compound-rule", Some("endo#Endo"), false);
    assert_eq!(compound.status, MemberStatus::Followed);
    let default = one(
        &g,
        "compound-rule",
        Some("Default Left Head Compounding"),
        false,
    );
    assert_eq!(default.code, Some(UNKNOWN_ID), "a default has no id");
}

const CLITIC_ENTRY: &str = "entry-clitic";
const CLITIC_MSA: &str = "msa-clitic";

fn stem_msa(guid: &str) -> Msa {
    Msa::Stem {
        guid: guid.to_string(),
        part_of_speech: Some("pos-noun".to_string()),
        inflection_class: None,
        features: None,
        exception_features: Vec::new(),
        from_parts_of_speech: Vec::new(),
        slots: Vec::new(),
    }
}

fn clitic_entry(guid: &str, msa: &str, morph_type: MorphType, form: &str) -> LexEntry {
    LexEntry {
        guid: guid.to_string(),
        citation_form: vec![ws(form)],
        lexeme_morph_type: morph_type,
        allomorphs: vec![allomorph(&format!("allo-{guid}"), morph_type, form)],
        msas: vec![stem_msa(msa)],
        senses: vec![Sense {
            guid: format!("sense-{guid}"),
            gloss: vec![WsForm {
                ws: "en".to_string(),
                form: "CL".to_string(),
            }],
            definition: Vec::new(),
            msa: Some(msa.to_string()),
        }],
        entry_refs: Vec::new(),
    }
}

fn clitic_rules(g: &Grammar) -> usize {
    g.mrules
        .iter()
        .filter(|r| {
            matches!(r, MorphRuleDef::AffixProcess(_))
                && r.morpheme().is_some_and(|m| {
                    g.morphemes[m.0 as usize].source_msa_guid.as_deref() == Some(CLITIC_MSA)
                })
        })
        .count()
}

#[test]
fn a_root_guid_also_marks_the_affix_process_rule_built_from_a_clitic_entrys_stem_msa() {
    let g = build_with(false, true, |entries| {
        entries.push(clitic_entry(
            CLITIC_ENTRY,
            CLITIC_MSA,
            MorphType::Enclitic,
            "ke",
        ));
    });
    assert!(clitic_rules(&g) > 0, "the fixture builds a clitic rule");
    let q = one(&g, "root", Some(CLITIC_ENTRY), false);
    assert_eq!(q.status, MemberStatus::Followed);
    assert_eq!(
        rule_keys(&g, &q),
        vec![CLITIC_MSA.to_string()],
        "the clitic rule is marked"
    );
    assert_eq!(q.expands.rules, clitic_rules(&g));
    // the stem MSA names no affix of its own: still refused as another kind
    let a = one(&g, "affix", Some(CLITIC_MSA), true);
    assert_eq!(a.code, Some(KIND_MISMATCH));
}

#[test]
fn a_variant_of_a_clitic_entry_marks_its_clitic_rule_through_the_stem_msa() {
    let g = build_with(false, true, |entries| {
        entries.push(clitic_entry(
            CLITIC_ENTRY,
            CLITIC_MSA,
            MorphType::Stem,
            "ke",
        ));
        let mut v = clitic_entry("entry-clitic-variant", "unused", MorphType::Enclitic, "ge");
        v.msas.clear();
        v.senses.clear();
        v.entry_refs = vec![EntryRef::Variant {
            ref_type: RefType::Variant,
            guid: "entryref-clitic-variant".to_string(),
            component_lexemes: vec![CLITIC_ENTRY.to_string()],
            variant_entry_types: vec![INFL_TYPE.to_string()],
        }];
        entries.push(v);
    });
    for id in [CLITIC_ENTRY, "entry-clitic-variant"] {
        let q = one(&g, "root", Some(id), false);
        assert_eq!(q.status, MemberStatus::Followed, "{id}");
        assert!(
            rule_keys(&g, &q).iter().any(|k| k == CLITIC_MSA),
            "{id} marks the clitic rule: {:?}",
            rule_keys(&g, &q)
        );
    }
}

#[test]
fn an_affix_msa_also_marks_the_rule_built_from_an_unmerged_msa_naming_it_as_representative() {
    let mut g = grammar(false);
    g.representative_msas
        .insert(SUFFIX_MSA.to_string(), "msa-merged".to_string());
    let q = one(&g, "affix", Some(SUFFIX_MSA), false);
    assert_eq!(q.status, MemberStatus::Followed);
    assert_eq!(rule_keys(&g, &q), vec![SUFFIX_MSA.to_string()]);
    let r = one(&g, "affix", Some("msa-merged"), false);
    assert_eq!(rule_keys(&g, &r), vec![SUFFIX_MSA.to_string()]);
}

#[test]
fn a_flagged_root_with_no_built_entry_resolves_through_the_senses_to_its_variant_copies() {
    // the main entry has no eligible stem form, so no stem entry is built for it
    let mut g = grammar(false);
    g.entries.retain(|e| entry_key(e) != STEM_ENTRY);
    assert!(!g.entries.iter().any(|e| entry_key(e) == STEM_ENTRY));
    let q = one(&g, "root", Some(STEM_ENTRY), true);
    assert_eq!(q.status, MemberStatus::Followed, "not absent");
    assert_eq!(
        entry_ids(&g, &q),
        vec![format!("{VARIANT_ENTRY}#{STEM_MSA}")]
    );
}

#[test]
fn a_variant_of_an_affix_entry_follows_through_root_and_is_refused_as_affix() {
    let g = build_with(false, true, |entries| {
        let mut v = clitic_entry("entry-suffix-variant", "unused", MorphType::Suffix, "tu");
        v.msas.clear();
        v.senses.clear();
        v.entry_refs = vec![EntryRef::Variant {
            ref_type: RefType::Variant,
            guid: "entryref-suffix-variant".to_string(),
            component_lexemes: vec![SUFFIX_ENTRY.to_string()],
            variant_entry_types: vec![INFL_TYPE.to_string()],
        }];
        entries.push(v);
    });
    let root = one(&g, "root", Some("entry-suffix-variant"), false);
    assert_eq!(
        root.status,
        MemberStatus::Followed,
        "the variant owns its affix rule"
    );
    let affix = one(&g, "affix", Some("entry-suffix-variant"), false);
    assert_eq!(affix.status, MemberStatus::Refused);
    assert_eq!(affix.code, Some(KIND_MISMATCH));
}

#[test]
fn a_root_guid_marks_every_rule_the_entry_owns_whatever_its_msa_class() {
    let g = grammar(false);
    // a pure affix entry owns its affix rule, so `root` follows it
    let pure = one(&g, "root", Some(SUFFIX_ENTRY), false);
    assert_eq!(pure.status, MemberStatus::Followed);
    assert_eq!(rule_keys(&g, &pure), vec![SUFFIX_MSA.to_string()]);
    // the mixed stem+affix entry is covered end to end by the `.fwdata` CLI test
}
