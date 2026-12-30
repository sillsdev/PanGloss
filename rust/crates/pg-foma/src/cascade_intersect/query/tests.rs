//! The id rules of docs/formats/screen.md "Queries", on a grammar compiled from a code-built FieldWorks snapshot.

use pg_grammar::compile::test_support::compile_grammar;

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
        catalog_source_id: None,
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
            writing_systems: Vec::new(),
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
            homograph_numbers: Default::default(),
            missing_lexeme_forms: Default::default(),
            entries: {
                let mut entries = vec![stem, suffix, variant];
                edit(&mut entries);
                entries
            },
        },
    );
    compile_grammar(&snapshot).expect("the fixture compiles").0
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
    resolve(g, &[], &spec)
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
    // the inflection type resolves the null affix AND the variant copy; null-rule reachability narrows `null-affix#{INFL_TYPE}` to the variant entry
    let t = one(&g, "affix", Some(INFL_TYPE), false);
    assert_eq!(t.status, MemberStatus::Followed);
    assert!(rule_keys(&g, &t).is_empty());
    assert_eq!(t.expands.rules, 1);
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

/// The defaults exist only while the project has no compounding rule, so a compounding rule absent from a grammar that has them (added in the other run, or deleted from this one) marks them: the words that gain or lose a parse through the defaults use no rule the query names.
#[test]
fn an_absent_compound_rule_marks_the_defaults_that_switch_with_it() {
    let defaults = build(false, false);
    let q = one(&defaults, "compound-rule", Some("gone"), true);
    assert_eq!(q.members[0].status, MemberStatus::Absent);
    assert_eq!(q.status, MemberStatus::Followed, "the defaults are marked");
    assert_eq!(
        rule_keys(&defaults, &q),
        vec![
            "Default Left Head Compounding".to_string(),
            "Default Right Head Compounding".to_string()
        ]
    );
    // no defaults in the grammar (authored rules, or the project turned them off): nothing to displace
    for g in [grammar(false), build(true, false)] {
        let q = one(&g, "compound-rule", Some("gone"), true);
        assert_eq!(q.status, MemberStatus::Absent);
    }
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
    );
    assert_eq!(mixed.status, MemberStatus::Followed);
    assert_eq!(rule_keys(&g, &mixed), vec![SUFFIX_MSA.to_string()]);
}

#[test]
fn kinds_are_followed_refused_by_name_or_unknown() {
    let g = grammar(false);
    let code = |kind: &str| one(&g, kind, Some("x"), false).code;
    assert_eq!(code("phon-rule"), Some(UNKNOWN_ID));
    assert_eq!(code("template"), Some(UNKNOWN_ID));
    assert_eq!(code("slot"), Some(UNKNOWN_ID));
    assert_eq!(code("category"), Some(UNKNOWN_ID));
    assert_eq!(code("part-of-speech"), Some(UNKNOWN_ID));
    assert_eq!(code("natural-class"), Some(UNKNOWN_ID));
    assert_eq!(code("stratum"), Some("mark.unfollowable.stratum"));
    assert_eq!(code("character-table"), Some("mark.unfollowable.alphabet"));
    assert_eq!(code("flux-capacitor"), Some(UNKNOWN_KIND));
    // a refused kind is refused even when its id is absent and flagged
    let q = one(&g, "stratum", Some("x"), true);
    assert_eq!(q.code, Some("mark.unfollowable.stratum"));
    // a followed kind with an absent, flagged id marks nothing
    for kind in [
        "phon-rule",
        "template",
        "slot",
        "category",
        "part-of-speech",
    ] {
        let q = one(&g, kind, Some("x"), true);
        assert_eq!(q.status, MemberStatus::Absent, "{kind}");
    }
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

// --- Following references: natural class, environment, feature ----------------------------------

mod follow_refs {
    use super::*;
    use pg_featstruct::{FeatId, FeatureStructBuilder, FeatureValue, SymbolBits};
    use pg_grammar::model::{
        CompoundingSubruleDef, Dir, EnvironmentDef, EnvironmentSource, MetathesisRuleDef,
        MprFeatureDef, MprId, NatClassId, NaturalClass, NaturalClassKind, OutputAction, PartRef,
        Pattern, PatternNode, PhonRuleDef, RewriteMode, RewriteRuleDef, RewriteSubruleDef,
        SimpleContext, SynFeature, SynFeatureKind, VarTable,
    };

    fn context(class: u32) -> PatternNode {
        PatternNode::Context(SimpleContext {
            nat_class: NatClassId(class),
            vars: Vec::new(),
        })
    }

    /// A pattern that names `class` only inside a quantifier, so a walk that skips nested nodes misses it.
    fn nested(class: u32) -> Pattern {
        Pattern {
            nodes: vec![PatternNode::Quantifier {
                min: 0,
                max: None,
                children: vec![context(class)],
            }],
        }
    }

    fn with_class(g: &mut Grammar, id: &str) -> u32 {
        g.natural_classes.push(NaturalClass {
            xml_id: id.to_string(),
            name: None,
            full_name: None,
            kind: NaturalClassKind::Segments(Vec::new()),
        });
        (g.natural_classes.len() - 1) as u32
    }

    fn rule_index(g: &Grammar, key: &str) -> usize {
        g.mrules
            .iter()
            .position(|r| match r {
                MorphRuleDef::Compounding(c) => c.xml_id == key,
                other => g.morphemes[other.morpheme().unwrap().0 as usize].xml_key == key,
            })
            .unwrap_or_else(|| panic!("no rule {key}"))
    }

    fn entry_index(g: &Grammar, key: &str) -> usize {
        g.entries
            .iter()
            .position(|e| g.morphemes[e.morpheme.0 as usize].xml_key == key)
            .unwrap_or_else(|| panic!("no entry {key}"))
    }

    fn affix_allomorph<'a>(
        g: &'a mut Grammar,
        key: &str,
    ) -> &'a mut pg_grammar::model::AffixAllomorphDef {
        let i = rule_index(g, key);
        match &mut g.mrules[i] {
            MorphRuleDef::AffixProcess(a) => &mut a.allomorphs[0],
            _ => panic!("not an affix process"),
        }
    }

    fn resolved(g: &Grammar, kind: &str, id: &str) -> ResolvedQuery {
        one(g, kind, Some(id), false)
    }

    fn only(g: &Grammar, q: &ResolvedQuery, entries: &[&str], rules: &[&str]) {
        assert_eq!(q.status, MemberStatus::Followed, "{:?}", q.members);
        assert_eq!(entry_ids(g, q), entries, "entries");
        assert_eq!(rule_keys(g, q), rules, "rules");
    }

    fn env_with(class: u32, guid: Option<&str>) -> EnvironmentDef {
        let mut e = EnvironmentDef::new(true, Some(nested(class)), None);
        e.source = Some(EnvironmentSource {
            id: guid.map(str::to_string),
            guid: guid.map(str::to_string),
            text: None,
        });
        e
    }

    #[test]
    fn a_class_in_an_entry_allomorph_environment_marks_that_entry_only() {
        let mut g = grammar(false);
        let c = with_class(&mut g, "nc-entry");
        let e = entry_index(&g, STEM_MSA);
        g.entries[e].allomorphs[0]
            .environments
            .push(env_with(c, None));
        let q = resolved(&g, "natural-class", "nc-entry");
        only(&g, &q, &[STEM_MSA], &[]);
        assert_eq!(q.members[0].matched, 1);
        // a class named nowhere marks nothing and is still followed (a present object with no referrer)
        with_class(&mut g, "nc-unused");
        let u = resolved(&g, "natural-class", "nc-unused");
        only(&g, &u, &[], &[]);
    }

    #[test]
    fn a_class_in_each_affix_holder_marks_that_rule_only() {
        for holder in ["environment", "lhs", "modify", "insert"] {
            let mut g = grammar(false);
            let c = with_class(&mut g, "nc-affix");
            let a = affix_allomorph(&mut g, SUFFIX_MSA);
            let sc = SimpleContext {
                nat_class: NatClassId(c),
                vars: Vec::new(),
            };
            match holder {
                "environment" => a.environments.push(env_with(c, None)),
                "lhs" => a.lhs.push(nested(c)),
                "modify" => a.rhs.push(OutputAction::Modify(PartRef::Input(0), sc)),
                _ => a.rhs.push(OutputAction::InsertContext(sc)),
            }
            let q = resolved(&g, "natural-class", "nc-affix");
            only(&g, &q, &[], &[SUFFIX_MSA]);
        }
    }

    #[test]
    fn a_class_in_a_compounding_subrule_marks_that_rule_only() {
        for holder in ["head", "non-head", "rhs"] {
            let mut g = grammar(false);
            let c = with_class(&mut g, "nc-cmp");
            let i = rule_index(&g, "endo#Endo");
            let MorphRuleDef::Compounding(rule) = &mut g.mrules[i] else {
                panic!()
            };
            let mut sub = CompoundingSubruleDef {
                vars: VarTable::default(),
                required_mpr: Default::default(),
                excluded_mpr: Default::default(),
                out_mpr: Default::default(),
                head_lhs: Vec::new(),
                non_head_lhs: Vec::new(),
                rhs: Vec::new(),
            };
            match holder {
                "head" => sub.head_lhs.push(nested(c)),
                "non-head" => sub.non_head_lhs.push(nested(c)),
                _ => sub.rhs.push(OutputAction::InsertContext(SimpleContext {
                    nat_class: NatClassId(c),
                    vars: Vec::new(),
                })),
            }
            rule.subrules.push(sub);
            let q = resolved(&g, "natural-class", "nc-cmp");
            only(&g, &q, &[], &["endo#Endo"]);
        }
    }

    fn rewrite(class: u32, place: &str) -> PhonRuleDef {
        let sub = |left: Option<Pattern>, right: Option<Pattern>, rhs: Pattern| RewriteSubruleDef {
            required_pos: None,
            required_mpr: Default::default(),
            excluded_mpr: Default::default(),
            rhs,
            left_env: left,
            right_env: right,
            self_opaquing: false,
        };
        let empty = Pattern::default();
        let (lhs, subrule) = match place {
            "lhs" => (nested(class), sub(None, None, empty)),
            "rhs" => (empty, sub(None, None, nested(class))),
            "left" => (empty, sub(Some(nested(class)), None, Pattern::default())),
            _ => (empty, sub(None, Some(nested(class)), Pattern::default())),
        };
        PhonRuleDef::Rewrite(RewriteRuleDef {
            xml_id: "pr".to_string(),
            name: None,
            mode: RewriteMode::Iterative,
            dir: Dir::LeftToRight,
            vars: VarTable::default(),
            lhs,
            subrules: vec![subrule],
        })
    }

    #[test]
    fn a_class_in_a_phonological_rule_marks_the_rule() {
        for place in ["lhs", "rhs", "left", "right", "metathesis"] {
            let mut g = grammar(false);
            let c = with_class(&mut g, "nc-phon");
            g.prules.push(if place == "metathesis" {
                PhonRuleDef::Metathesis(MetathesisRuleDef {
                    xml_id: "pr".to_string(),
                    name: None,
                    dir: Dir::LeftToRight,
                    pattern: nested(c),
                    left_switch: 0,
                    right_switch: 0,
                })
            } else {
                rewrite(c, place)
            });
            // the rule's layer is the mark; no layer is placed here so the query is undecided, never `no`
            let spec = QuerySpec {
                name: "q".to_string(),
                objects: vec![obj("natural-class", Some("nc-phon"), false)],
            };
            let f = resolve(&g, &[], &spec);
            assert_eq!(f.status, MemberStatus::Followed, "{place}");
            assert_eq!(f.expands.phon_rules, 1, "{place}");
            assert_eq!(f.undecided, Some(PHONOLOGY_NOT_MODELLED), "{place}");
        }
    }

    #[test]
    fn a_class_resolves_by_the_class_and_not_by_its_neighbour() {
        let mut g = grammar(false);
        let a = with_class(&mut g, "nc-a");
        let b = with_class(&mut g, "nc-b");
        let e = entry_index(&g, STEM_MSA);
        g.entries[e].allomorphs[0]
            .environments
            .push(env_with(a, None));
        affix_allomorph(&mut g, SUFFIX_MSA)
            .environments
            .push(env_with(b, None));
        only(&g, &resolved(&g, "natural-class", "nc-a"), &[STEM_MSA], &[]);
        only(
            &g,
            &resolved(&g, "natural-class", "nc-b"),
            &[],
            &[SUFFIX_MSA],
        );
    }

    #[test]
    fn classes_that_share_a_name_are_refused_by_name_because_a_by_name_reference_can_move() {
        let mut g = grammar(false);
        let a = with_class(&mut g, "nc-a");
        let b = with_class(&mut g, "nc-b");
        let q = resolved(&g, "natural-class", "nc-a");
        assert_eq!(q.status, MemberStatus::Followed);
        g.natural_classes[a as usize].name = Some("V".into());
        g.natural_classes[b as usize].name = Some("V".into());
        for id in ["nc-a", "nc-b"] {
            let q = resolved(&g, "natural-class", id);
            assert_eq!(
                (q.status, q.code),
                (MemberStatus::Refused, Some(REFERENCE_UNRESOLVED))
            );
        }
    }

    #[test]
    fn an_unknown_class_is_refused_unless_flagged_and_a_class_id_under_another_kind_is_a_mismatch()
    {
        let mut g = grammar(false);
        with_class(&mut g, "nc-here");
        let q = resolved(&g, "natural-class", "nc-nowhere");
        assert_eq!(
            (q.status, q.code),
            (MemberStatus::Refused, Some(UNKNOWN_ID))
        );
        let f = one(&g, "natural-class", Some("nc-nowhere"), true);
        assert_eq!(f.status, MemberStatus::Absent);
        let m = resolved(&g, "environment", "nc-here");
        assert_eq!(
            (m.status, m.code),
            (MemberStatus::Refused, Some(KIND_MISMATCH))
        );
        let m = one(&g, "feature", Some("nc-here"), true);
        assert_eq!(
            (m.status, m.code),
            (MemberStatus::Refused, Some(KIND_MISMATCH))
        );
    }

    #[test]
    fn a_grammar_that_dropped_a_construct_refuses_every_reference_kind_by_name() {
        let mut g = grammar(false);
        with_class(&mut g, "nc-x");
        g.rejected_kinds
            .insert(pg_snapshot::InventoryKind::Environment);
        for (kind, id) in [
            ("natural-class", "nc-x"),
            ("environment", "env-x"),
            ("feature", "f-x"),
        ] {
            let q = one(&g, kind, Some(id), true);
            assert_eq!(
                (q.status, q.code),
                (MemberStatus::Refused, Some(REFERENCE_UNRESOLVED)),
                "{kind}"
            );
        }
        // a rejected kind that cannot hide a reference does not refuse
        let mut g = grammar(false);
        with_class(&mut g, "nc-x");
        g.rejected_kinds.insert(pg_snapshot::InventoryKind::Phoneme);
        assert_eq!(
            resolved(&g, "natural-class", "nc-x").status,
            MemberStatus::Followed
        );
    }

    #[test]
    fn an_environment_marks_the_owners_of_every_object_it_names() {
        let mut g = grammar(false);
        let c = with_class(&mut g, "nc-any");
        let e = entry_index(&g, STEM_MSA);
        g.entries[e].allomorphs[0]
            .environments
            .push(env_with(c, Some("env-1")));
        affix_allomorph(&mut g, SUFFIX_MSA)
            .environments
            .push(env_with(c, Some("env-1")));
        affix_allomorph(&mut g, SUFFIX_MSA)
            .environments
            .push(env_with(c, Some("env-2")));
        let q = resolved(&g, "environment", "env-1");
        only(&g, &q, &[STEM_MSA], &[SUFFIX_MSA]);
        assert_eq!(q.members[0].matched, 2);
        let q = resolved(&g, "environment", "env-2");
        only(&g, &q, &[], &[SUFFIX_MSA]);
    }

    #[test]
    fn an_environment_the_compiler_could_not_place_is_unresolved_never_absent() {
        let mut g = grammar(false);
        g.unplaced_environments.insert("env-lost".to_string());
        let q = one(&g, "environment", Some("env-lost"), true);
        assert_eq!(
            (q.status, q.code),
            (MemberStatus::Refused, Some(REFERENCE_UNRESOLVED))
        );
        let q = one(&g, "environment", Some("env-never"), true);
        assert_eq!(q.status, MemberStatus::Absent);
    }

    fn with_mpr(g: &mut Grammar, id: &str) -> MprId {
        g.mpr_features
            .push(MprFeatureDef::plain(id.to_string(), id.to_string()));
        g.mpr_names.push(id.to_string());
        MprId::try_from(g.mpr_features.len() - 1).unwrap()
    }

    #[test]
    fn an_mpr_feature_marks_each_holder_of_its_bit() {
        for holder in [
            "entry",
            "required",
            "excluded",
            "out",
            "compound-restriction",
            "compound-sub",
        ] {
            let mut g = grammar(false);
            let f = with_mpr(&mut g, "mpr-f");
            let e = entry_index(&g, STEM_MSA);
            let (entries, rules): (&[&str], &[&str]) = match holder {
                "entry" => {
                    g.entries[e].mpr.insert(f);
                    (&[STEM_MSA], &[])
                }
                "required" => {
                    affix_allomorph(&mut g, SUFFIX_MSA).required_mpr.insert(f);
                    (&[], &[SUFFIX_MSA])
                }
                "excluded" => {
                    affix_allomorph(&mut g, SUFFIX_MSA).excluded_mpr.insert(f);
                    (&[], &[SUFFIX_MSA])
                }
                "out" => {
                    affix_allomorph(&mut g, SUFFIX_MSA).out_mpr.insert(f);
                    (&[], &[SUFFIX_MSA])
                }
                "compound-restriction" => {
                    let i = rule_index(&g, "endo#Endo");
                    let MorphRuleDef::Compounding(c) = &mut g.mrules[i] else {
                        panic!()
                    };
                    c.head_prod_restrictions_mpr.insert(f);
                    (&[], &["endo#Endo"])
                }
                _ => {
                    let i = rule_index(&g, "endo#Endo");
                    let MorphRuleDef::Compounding(c) = &mut g.mrules[i] else {
                        panic!()
                    };
                    let mut sub = CompoundingSubruleDef {
                        vars: VarTable::default(),
                        required_mpr: Default::default(),
                        excluded_mpr: Default::default(),
                        out_mpr: Default::default(),
                        head_lhs: Vec::new(),
                        non_head_lhs: Vec::new(),
                        rhs: Vec::new(),
                    };
                    sub.excluded_mpr.insert(f);
                    c.subrules.push(sub);
                    (&[], &["endo#Endo"])
                }
            };
            let q = resolved(&g, "feature", "mpr-f");
            only(&g, &q, entries, rules);
        }
    }

    #[test]
    fn an_mpr_feature_in_a_phonological_subrule_marks_the_rule() {
        let mut g = grammar(false);
        let f = with_mpr(&mut g, "mpr-p");
        let PhonRuleDef::Rewrite(mut r) = rewrite(0, "lhs") else {
            panic!()
        };
        r.subrules[0].excluded_mpr.insert(f);
        g.prules.push(PhonRuleDef::Rewrite(r));
        let q = resolved(&g, "feature", "mpr-p");
        assert_eq!((q.status, q.code), (MemberStatus::Followed, None));
        assert_eq!(q.expands.phon_rules, 1);
    }

    fn with_syn(g: &mut Grammar, id: &str, value: &str, default: bool) -> FeatId {
        g.syn_features.features.push(SynFeature {
            xml_id: id.to_string(),
            name: id.to_string(),
            kind: SynFeatureKind::Symbolic {
                symbols: vec![(value.to_string(), "v".to_string())],
                default_symbol: default.then_some(0),
            },
        });
        FeatId((g.syn_features.features.len() - 1) as u16)
    }

    fn fs_with(g: &mut Grammar, feat: FeatId, nest: bool) -> pg_featstruct::FsId {
        let mut leaf = FeatureStructBuilder::new();
        leaf.add(feat, FeatureValue::Symbolic(SymbolBits(1)));
        let value = leaf.build();
        let mut b = FeatureStructBuilder::new();
        if nest {
            // the head feature holds the struct, as the compiler wraps head features
            let head = g.syn_features.head.unwrap_or(FeatId(0));
            b.add(head, FeatureValue::Complex(value));
        } else {
            b.add(feat, FeatureValue::Symbolic(SymbolBits(1)));
        }
        g.fs_interner.intern(b.build())
    }

    #[test]
    fn a_syntactic_feature_or_value_marks_each_holder_of_a_structure_that_names_it() {
        for holder in [
            "entry",
            "rule-required",
            "rule-out",
            "allomorph",
            "obligatory",
            "nested",
        ] {
            let mut g = grammar(false);
            let f = with_syn(&mut g, "syn-f", "syn-v", false);
            let fs = fs_with(&mut g, f, holder == "nested");
            let e = entry_index(&g, STEM_MSA);
            let i = rule_index(&g, SUFFIX_MSA);
            let (entries, rules): (&[&str], &[&str]) = match holder {
                "entry" | "nested" => {
                    g.entries[e].syn_fs = fs;
                    (&[STEM_MSA], &[])
                }
                "rule-required" | "rule-out" | "obligatory" => {
                    let MorphRuleDef::AffixProcess(a) = &mut g.mrules[i] else {
                        panic!()
                    };
                    match holder {
                        "rule-required" => a.required_syn_fs = fs,
                        "rule-out" => a.out_syn_fs = fs,
                        _ => a.obligatory_features.push(f),
                    }
                    (&[], &[SUFFIX_MSA])
                }
                "allomorph" => {
                    affix_allomorph(&mut g, SUFFIX_MSA).required_syn_fs = fs;
                    (&[], &[SUFFIX_MSA])
                }
                _ => unreachable!(),
            };
            for id in ["syn-f", "syn-v"] {
                if holder == "obligatory" && id == "syn-v" {
                    continue;
                }
                only(&g, &resolved(&g, "feature", id), entries, rules);
            }
        }
    }

    #[test]
    fn a_syntactic_feature_a_compound_rules_non_head_requirement_names_is_refused() {
        let mut g = grammar(false);
        let f = with_syn(&mut g, "syn-n", "syn-nv", false);
        let fs = fs_with(&mut g, f, false);
        let c = rule_index(&g, "endo#Endo");
        let MorphRuleDef::Compounding(r) = &mut g.mrules[c] else {
            panic!()
        };
        r.non_head_required_syn_fs = fs;
        for id in ["syn-n", "syn-nv"] {
            let q = resolved(&g, "feature", id);
            assert_eq!(
                (q.status, q.code),
                (MemberStatus::Refused, Some(UNFOLLOWABLE_NON_HEAD))
            );
        }
    }

    #[test]
    fn a_syntactic_feature_in_a_template_or_with_a_default_or_a_phonological_or_category_id_is_refused(
    ) {
        let mut g = grammar(false);
        let f = with_syn(&mut g, "syn-t", "syn-tv", false);
        let fs = fs_with(&mut g, f, false);
        g.templates[0].required_syn_fs = fs;
        let q = resolved(&g, "feature", "syn-t");
        assert_eq!(
            (q.status, q.code),
            (MemberStatus::Refused, Some(UNFOLLOWABLE_TEMPLATE))
        );
        let mut g = grammar(false);
        with_syn(&mut g, "syn-d", "syn-dv", true);
        let q = resolved(&g, "feature", "syn-d");
        assert_eq!(
            (q.status, q.code),
            (MemberStatus::Refused, Some(REFERENCE_UNRESOLVED))
        );
        let g = grammar(false);
        let pos = &g.syn_features.features[g.syn_features.pos.0 as usize];
        let pos_guid = match &pos.kind {
            SynFeatureKind::Symbolic { symbols, .. } => symbols[0].0.clone(),
            SynFeatureKind::Complex => panic!(),
        };
        let q = resolved(&g, "feature", &pos_guid);
        assert_eq!(
            (q.status, q.code),
            (MemberStatus::Refused, Some(UNFOLLOWABLE_CATEGORY))
        );
        let (id, symbol) = {
            let p = &g.phon_features;
            let flat = pg_grammar::featsys::FlatIndex(0);
            (p.feature_xml_id(flat).to_string(), flat)
        };
        let _ = symbol;
        let q = resolved(&g, "feature", &id);
        assert_eq!(
            (q.status, q.code),
            (MemberStatus::Refused, Some(UNFOLLOWABLE_ALPHABET))
        );
    }
}

mod non_head_sets {
    use super::*;
    use crate::cascade_intersect::lex::{non_head_lexicon, non_head_sets};
    use pg_grammar::model::{LexEntryId, MRuleId, MprId, MprSet, StratumDef, StratumId};

    fn endo(g: &Grammar) -> MRuleId {
        let i = g
            .mrules
            .iter()
            .position(|r| matches!(r, MorphRuleDef::Compounding(c) if c.xml_id == "endo#Endo"))
            .unwrap();
        MRuleId(i as u32)
    }

    fn entries_of(g: &Grammar, stratum: usize, id: MRuleId) -> Vec<u32> {
        let sets = non_head_sets(g, &non_head_lexicon(g));
        let mut out: Vec<u32> = sets[&(stratum, id)].iter().map(|(e, _)| *e).collect();
        out.dedup();
        out
    }

    fn all_entries(g: &Grammar) -> Vec<u32> {
        let mut out: Vec<u32> = non_head_lexicon(g).iter().map(|(e, _)| *e).collect();
        out.dedup();
        out
    }

    #[test]
    fn a_rule_with_no_restriction_takes_every_entry() {
        let g = grammar(true);
        assert_eq!(entries_of(&g, 0, endo(&g)), all_entries(&g));
    }

    #[test]
    fn a_rules_exception_features_leave_the_candidates_wide() {
        let mut g = grammar(true);
        let id = endo(&g);
        for e in &mut g.entries {
            e.mpr = MprSet::EMPTY;
        }
        let stem = g
            .entries
            .iter()
            .position(|e| e.source_guid.as_deref() == Some(STEM_ENTRY))
            .unwrap();
        g.entries[stem].mpr.insert(MprId(0));
        let MorphRuleDef::Compounding(c) = &mut g.mrules[id.0 as usize] else {
            unreachable!()
        };
        c.non_head_prod_restrictions_mpr = MprSet::EMPTY;
        c.non_head_prod_restrictions_mpr.insert(MprId(0));
        assert_eq!(entries_of(&g, 0, id), all_entries(&g));
    }

    #[test]
    fn an_entry_of_another_stratum_is_left_out_unless_a_stratum_that_lists_the_rule_holds_it() {
        let mut g = grammar(true);
        let id = endo(&g);
        let stem = g
            .entries
            .iter()
            .position(|e| e.source_guid.as_deref() == Some(STEM_ENTRY))
            .unwrap();
        let s0 = &g.strata[0];
        let second = StratumDef {
            name: None,
            table: s0.table,
            mrule_order: s0.mrule_order,
            prules: Vec::new(),
            mrules: Vec::new(),
            templates: Vec::new(),
            entries: vec![LexEntryId(stem as u32)],
        };
        g.strata[0].entries.retain(|e| e.0 as usize != stem);
        g.strata.push(second);
        let morpheme = g.entries[stem].morpheme.0 as usize;
        g.morphemes[morpheme].stratum = StratumId(1);
        assert!(!entries_of(&g, 0, id).contains(&(stem as u32)));
        // a rule the second stratum also lists may be the one HC attaches to it
        g.strata[1].mrules.push(id);
        assert!(entries_of(&g, 1, id).contains(&(stem as u32)));
    }

    #[test]
    fn an_entry_of_an_earlier_stratum_is_admitted_for_a_later_stratum_rule() {
        let mut g = grammar(true);
        let id = endo(&g);
        let stem = g
            .entries
            .iter()
            .position(|e| e.source_guid.as_deref() == Some(STEM_ENTRY))
            .unwrap();
        let s0 = &g.strata[0];
        let second = StratumDef {
            name: None,
            table: s0.table,
            mrule_order: s0.mrule_order,
            prules: Vec::new(),
            mrules: vec![id],
            templates: Vec::new(),
            entries: Vec::new(),
        };
        // Move the compounding rule to the new later stratum while leaving the entry in stratum 0.
        g.strata[0].mrules.retain(|&m| m != id);
        let added = g.strata.len();
        g.strata.push(second);
        assert!(entries_of(&g, added, id).contains(&(stem as u32)));
    }
}

mod head_classes {
    use super::*;
    use crate::cascade_intersect::head_class::HeadClasses;
    use pg_featstruct::{FeatId, FeatureStructBuilder, FeatureValue, SymbolBits};
    use pg_grammar::model::{RealizationalRuleDef, SynFeature, SynFeatureKind};

    /// A feature `A` with values `x` (bit 0) and `y` (bit 1).
    fn feature_a(g: &mut Grammar) -> FeatId {
        g.syn_features.features.push(SynFeature {
            xml_id: "syn-a".to_string(),
            name: "A".to_string(),
            kind: SynFeatureKind::Symbolic {
                symbols: vec![
                    ("syn-ax".to_string(), "x".to_string()),
                    ("syn-ay".to_string(), "y".to_string()),
                ],
                default_symbol: None,
            },
        });
        FeatId((g.syn_features.features.len() - 1) as u16)
    }

    fn fs_of(g: &mut Grammar, feat: FeatId, bits: u32) -> pg_featstruct::FsId {
        let mut b = FeatureStructBuilder::new();
        b.add(feat, FeatureValue::Symbolic(SymbolBits(u64::from(bits))));
        g.fs_interner.intern(b.build())
    }

    fn compound_index(g: &Grammar) -> usize {
        g.mrules
            .iter()
            .position(|r| matches!(r, MorphRuleDef::Compounding(_)))
            .unwrap()
    }

    fn suffix_index(g: &Grammar) -> usize {
        g.mrules
            .iter()
            .position(|r| matches!(r, MorphRuleDef::AffixProcess(_)))
            .unwrap()
    }

    /// Every entry holds `A=y`; the first compounding rule needs `A=x` of its head; the suffix needs `A=y` and writes `out`.
    fn setup(out_x: bool, realizational: bool) -> (Grammar, usize) {
        let mut g = grammar(true);
        let a = feature_a(&mut g);
        let (x, y, empty) = (
            fs_of(&mut g, a, 1),
            fs_of(&mut g, a, 2),
            g.fs_interner
                .intern(pg_featstruct::FeatureStruct::default()),
        );
        for e in &mut g.entries {
            e.syn_fs = y;
        }
        let c = compound_index(&g);
        let MorphRuleDef::Compounding(r) = &mut g.mrules[c] else {
            panic!()
        };
        r.head_required_syn_fs = x;
        let out = if out_x { x } else { empty };
        let s = suffix_index(&g);
        if realizational {
            let MorphRuleDef::AffixProcess(a) = &mut g.mrules[s] else {
                panic!()
            };
            let moved = RealizationalRuleDef {
                morpheme: a.morpheme,
                name: a.name.clone(),
                blockable: a.blockable,
                required_syn_fs: y,
                real_fs: out,
                allomorphs: std::mem::take(&mut a.allomorphs),
            };
            g.mrules[s] = MorphRuleDef::Realizational(moved);
        } else {
            let MorphRuleDef::AffixProcess(a) = &mut g.mrules[s] else {
                panic!()
            };
            a.required_syn_fs = y;
            a.out_syn_fs = out;
        }
        (g, c)
    }

    #[test]
    fn a_root_that_cannot_reach_the_head_requirement_is_left_out() {
        let (g, c) = setup(false, false);
        let keep = HeadClasses::build(&g)
            .keep(&[c as u32])
            .expect("every root is excluded");
        assert!(keep.iter().all(|k| !k));
    }

    #[test]
    fn an_affix_that_writes_the_required_value_bridges_the_category() {
        let (g, c) = setup(true, false);
        assert_eq!(HeadClasses::build(&g).keep(&[c as u32]), None);
    }

    #[test]
    fn a_realizational_rule_bridges_through_its_real_fs() {
        let (g, c) = setup(true, true);
        assert_eq!(HeadClasses::build(&g).keep(&[c as u32]), None);
        let (g, c) = setup(false, true);
        assert!(HeadClasses::build(&g).keep(&[c as u32]).is_some());
    }

    /// The first (endocentric) and last (exocentric) compounding rules, by `mrules` index.
    fn both_compounds(g: &Grammar) -> (usize, usize) {
        let v: Vec<usize> = g
            .mrules
            .iter()
            .enumerate()
            .filter(|(_, r)| matches!(r, MorphRuleDef::Compounding(_)))
            .map(|(i, _)| i)
            .collect();
        assert!(v.len() >= 2, "the fixture authors two compounding rules");
        (v[0], v[v.len() - 1])
    }

    #[test]
    fn an_exocentric_out_feeds_a_second_compound_rule() {
        // Roots hold A=y; the second rule needs A=y and writes A=x, which the first needs.
        let (mut g, _) = setup(false, false);
        let a = FeatId((g.syn_features.features.len() - 1) as u16);
        let (x, y) = (fs_of(&mut g, a, 1), fs_of(&mut g, a, 2));
        let (first, second) = both_compounds(&g);
        let MorphRuleDef::Compounding(r) = &mut g.mrules[first] else {
            panic!()
        };
        r.head_required_syn_fs = x;
        let MorphRuleDef::Compounding(r) = &mut g.mrules[second] else {
            panic!()
        };
        r.head_required_syn_fs = y;
        r.out_syn_fs = x;
        let classes = HeadClasses::build(&g);
        assert_eq!(classes.keep(&[first as u32]), None);
        assert_eq!(classes.keep(&[second as u32]), None);
        // Without the bridge no root reaches A=x.
        let MorphRuleDef::Compounding(r) = &mut g.mrules[second] else {
            panic!()
        };
        r.out_syn_fs = g
            .fs_interner
            .intern(pg_featstruct::FeatureStruct::default());
        let keep = HeadClasses::build(&g)
            .keep(&[first as u32])
            .expect("no root reaches A=x");
        assert!(keep.iter().all(|k| !k));
    }

    #[test]
    fn an_entry_with_no_category_heads_every_rule() {
        let (mut g, c) = setup(false, false);
        let empty = g
            .fs_interner
            .intern(pg_featstruct::FeatureStruct::default());
        g.entries[0].syn_fs = empty;
        let keep = HeadClasses::build(&g)
            .keep(&[c as u32])
            .expect("the other roots are excluded");
        assert!(keep[0], "the no-POS entry heads the rule");
        assert!(keep[1..].iter().all(|k| !k));
    }

    #[test]
    fn a_closure_past_the_cap_admits_every_rule_and_is_counted() {
        let (g, c) = setup(true, false);
        let capped = HeadClasses::build_capped(&g, 1);
        assert!(capped.cap_fallbacks() > 0);
        assert_eq!(capped.keep(&[c as u32]), None);
        let (g, _) = setup(true, false);
        assert_eq!(HeadClasses::build(&g).cap_fallbacks(), 0);
    }

    #[test]
    fn a_gate_feature_is_refused_only_while_the_restriction_excludes_roots() {
        let (g, _) = setup(false, false);
        for id in ["syn-a", "syn-ax"] {
            let q = one(&g, "feature", Some(id), false);
            assert_eq!(
                (q.status, q.code),
                (MemberStatus::Refused, Some(UNFOLLOWABLE_CATEGORY_TRACK)),
                "{id}"
            );
        }
        // a trivial partition (the bridge reaches every root) is as wide as before: followable
        let (g, _) = setup(true, false);
        assert_eq!(
            one(&g, "feature", Some("syn-a"), false).status,
            MemberStatus::Followed
        );
        // a feature no requirement names, only an `out` writes, stays followable even while roots are excluded
        let (mut g, _) = setup(false, false);
        g.syn_features.features.push(SynFeature {
            xml_id: "syn-b".to_string(),
            name: "B".to_string(),
            kind: SynFeatureKind::Symbolic {
                symbols: vec![("syn-bx".to_string(), "x".to_string())],
                default_symbol: None,
            },
        });
        let b = FeatId((g.syn_features.features.len() - 1) as u16);
        let out = fs_of(&mut g, b, 1);
        let s = suffix_index(&g);
        let MorphRuleDef::AffixProcess(a) = &mut g.mrules[s] else {
            panic!()
        };
        a.out_syn_fs = out;
        assert_eq!(
            one(&g, "feature", Some("syn-b"), false).status,
            MemberStatus::Followed
        );
    }

    #[test]
    fn a_compound_query_with_other_members_splits_and_a_pure_one_does_not() {
        let (g, _) = setup(false, false);
        let compound = resolved_all(&g, &[("compound-rule", "compound-endo")]);
        let head = compound.head.as_ref().expect("roots are excluded");
        assert!(head.other.is_none());
        assert!(head.excluded > 0);
        let mixed = resolved_all(
            &g,
            &[("compound-rule", "compound-endo"), ("root", STEM_ENTRY)],
        );
        let head = mixed.head.as_ref().expect("roots are excluded");
        assert!(
            head.other.is_some(),
            "the root member runs on the full stack"
        );
        let (g, _) = setup(true, false);
        assert!(resolved_all(&g, &[("compound-rule", "compound-endo")])
            .head
            .is_none());
    }

    fn resolved_all(g: &Grammar, members: &[(&str, &str)]) -> ResolvedQuery {
        let spec = QuerySpec {
            name: "q".to_string(),
            objects: members
                .iter()
                .map(|(k, i)| QueryObject {
                    kind: (*k).to_string(),
                    id: Some((*i).to_string()),
                    may_be_absent: false,
                })
                .collect(),
        };
        resolve(g, &[], &spec)
    }
}

mod env_split {
    use super::*;
    use pg_featstruct::{FeatId, FeatureStructBuilder, FeatureValue, SymbolBits};
    use pg_grammar::model::{SynFeature, SynFeatureKind};
    use pg_snapshot::phonology::Environment;

    const ENV_U: &str = "env-u";
    const ENV_Q: &str = "env-q";
    const ENV_WIDE: &str = "env-wide";
    const STEM2_ENTRY: &str = "entry-stem2";
    const STEM2_MSA: &str = "msa-stem2";

    fn env_grammar() -> Grammar {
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
                optional: true,
            }],
            catalog_source_id: None,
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
        let stem2 = LexEntry {
            guid: STEM2_ENTRY.to_string(),
            citation_form: vec![ws("sata")],
            lexeme_morph_type: MorphType::Stem,
            allomorphs: vec![allomorph("allo-stem2", MorphType::Stem, "sata")],
            msas: vec![Msa::Stem {
                guid: STEM2_MSA.to_string(),
                part_of_speech: Some("pos-noun".to_string()),
                inflection_class: None,
                features: None,
                exception_features: Vec::new(),
                from_parts_of_speech: Vec::new(),
                slots: Vec::new(),
            }],
            senses: vec![Sense {
                guid: "sense-stem2".to_string(),
                gloss: vec![WsForm {
                    ws: "en".to_string(),
                    form: "cat".to_string(),
                }],
                definition: Vec::new(),
                msa: Some(STEM2_MSA.to_string()),
            }],
            entry_refs: Vec::new(),
        };
        let mut allo_suf = allomorph("allo-suffix", MorphType::Suffix, "ta");
        allo_suf.environments = vec![ENV_U.to_string(), ENV_Q.to_string()];
        let suffix = LexEntry {
            guid: SUFFIX_ENTRY.to_string(),
            citation_form: vec![ws("-ta")],
            lexeme_morph_type: MorphType::Suffix,
            allomorphs: vec![allo_suf],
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
        let mut allo_wide = allomorph("allo-suffix-wide", MorphType::Suffix, "mi");
        allo_wide.environments = vec![ENV_U.to_string(), ENV_WIDE.to_string()];
        let suffix_wide = LexEntry {
            guid: "entry-suffix-wide".to_string(),
            citation_form: vec![ws("-mi")],
            lexeme_morph_type: MorphType::Suffix,
            allomorphs: vec![allo_wide],
            msas: vec![Msa::Inflectional {
                guid: "msa-suffix-wide".to_string(),
                part_of_speech: Some("pos-noun".to_string()),
                slots: vec![SLOT.to_string()],
                features: None,
                exception_features: Vec::new(),
            }],
            senses: vec![Sense {
                guid: "sense-suffix-wide".to_string(),
                gloss: vec![WsForm {
                    ws: "en".to_string(),
                    form: "WIDE".to_string(),
                }],
                definition: Vec::new(),
                msa: Some("msa-suffix-wide".to_string()),
            }],
            entry_refs: Vec::new(),
        };
        let morphology = Morphology {
            parts_of_speech: vec![noun],
            compound_rules: vec![CompoundRule::Endocentric {
                guid: ENDO.to_string(),
                name: "Endo".to_string(),
                disabled: false,
                head_last: true,
                left: CompoundConstituentRequirement::default(),
                right: CompoundConstituentRequirement::default(),
                overriding: CompoundOutcome::default(),
            }],
            ..Morphology::default()
        };
        let snapshot = Snapshot::new(
            Project {
                name: "EnvSplitTest".to_string(),
                vernacular_writing_systems: vec!["sen".to_string()],
                analysis_writing_systems: vec!["en".to_string()],
                exemplar_characters: Vec::new(),
                writing_systems: Vec::new(),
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
                environments: vec![
                    Environment {
                        guid: ENV_U.to_string(),
                        name: "u".to_string(),
                        representation: "/_m".to_string(),
                    },
                    Environment {
                        guid: ENV_Q.to_string(),
                        name: "q".to_string(),
                        representation: "/_kk".to_string(),
                    },
                    Environment {
                        guid: ENV_WIDE.to_string(),
                        name: "w".to_string(),
                        representation: "/k_".to_string(),
                    },
                ],
                ..Phonology::default()
            },
            morphology,
            Lexicon {
                msa_equality: None,
                homograph_numbers: Default::default(),
                missing_lexeme_forms: Default::default(),
                entries: vec![stem, stem2, suffix, suffix_wide],
            },
        );
        compile_grammar(&snapshot)
            .expect("env split fixture compiles")
            .0
    }

    fn resolved(g: &Grammar, members: &[(&str, &str, bool)]) -> ResolvedQuery {
        let spec = QuerySpec {
            name: "q".to_string(),
            objects: members
                .iter()
                .map(|(k, i, may_be_absent)| QueryObject {
                    kind: (*k).to_string(),
                    id: Some((*i).to_string()),
                    may_be_absent: *may_be_absent,
                })
                .collect(),
        };
        resolve(g, &[], &spec)
    }

    #[test]
    fn mixed_env_and_disjoint_root_emits_env_split_with_gate() {
        let g = env_grammar();
        let pure_e = resolved(&g, &[("environment", ENV_Q, false)]);
        let pure_o = resolved(&g, &[("root", STEM2_ENTRY, false)]);
        let mixed = resolved(
            &g,
            &[("environment", ENV_Q, false), ("root", STEM2_ENTRY, false)],
        );
        assert_eq!(mixed.status, MemberStatus::Followed);
        assert!(mixed.env_gate.is_some());
        assert_eq!(mixed.env_gate, pure_e.env_gate);
        assert_eq!(mixed.env_gate_wide, None);
        let split = mixed.env_split.as_ref().expect("mixed query splits");
        assert_eq!(split.env, pure_e.mark);
        assert_eq!(split.other, pure_o.mark);
        assert_eq!(mixed.mark, union_marks(&pure_e.mark, &pure_o.mark));
    }

    #[test]
    fn mixed_env_whose_mark_is_subset_of_other_does_not_split() {
        let g = env_grammar();
        let mixed = resolved(
            &g,
            &[("environment", ENV_Q, false), ("affix", SUFFIX_MSA, false)],
        );
        assert_eq!(mixed.status, MemberStatus::Followed);
        assert!(mixed.env_split.is_none(), "E.mark is subset of O.mark");
        assert!(mixed.env_gate.is_none());
        assert!(mixed.env_gate_wide.is_none());
    }

    #[test]
    fn mixed_wide_env_falls_back_without_split() {
        let g = env_grammar();
        let mixed = resolved(
            &g,
            &[
                ("environment", ENV_WIDE, false),
                ("root", STEM2_ENTRY, false),
            ],
        );
        assert_eq!(mixed.status, MemberStatus::Followed);
        assert!(mixed.env_split.is_none());
        assert!(mixed.env_gate.is_none());
        assert!(mixed.env_gate_wide.is_none());
    }

    #[test]
    fn mixed_env_preserves_refusal_order_and_handles_absent_parts() {
        let g = env_grammar();
        let refused_other_first = resolved(
            &g,
            &[
                ("root", "missing-root", false),
                ("environment", ENV_Q, false),
            ],
        );
        assert_eq!(refused_other_first.status, MemberStatus::Refused);
        assert_eq!(refused_other_first.code, Some(UNKNOWN_ID));
        assert!(refused_other_first.env_split.is_none());
        assert!(refused_other_first.env_gate.is_none());

        let refused_env_first = resolved(
            &g,
            &[
                ("environment", "missing-env", false),
                ("root", STEM2_ENTRY, false),
            ],
        );
        assert_eq!(refused_env_first.status, MemberStatus::Refused);
        assert_eq!(refused_env_first.code, Some(UNKNOWN_ID));
        assert!(refused_env_first.env_split.is_none());

        // Absent O reduces Q to E cleanly without an empty Other pass.
        let absent_other = resolved(
            &g,
            &[
                ("environment", ENV_Q, false),
                ("root", "missing-root", true),
            ],
        );
        assert_eq!(absent_other.status, MemberStatus::Followed);
        assert!(absent_other.env_split.is_none());
        assert!(absent_other.env_gate.is_some());

        // Absent E falls back to O without an Env pass.
        let absent_env = resolved(
            &g,
            &[
                ("environment", "missing-env", true),
                ("root", STEM2_ENTRY, false),
            ],
        );
        assert_eq!(absent_env.status, MemberStatus::Followed);
        assert!(absent_env.env_split.is_none());
        assert!(absent_env.env_gate.is_none());
    }

    #[test]
    fn mixed_env_and_compound_rule_combines_env_split_with_head_split() {
        let mut g = env_grammar();
        g.syn_features.features.push(SynFeature {
            xml_id: "syn-a".to_string(),
            name: "A".to_string(),
            kind: SynFeatureKind::Symbolic {
                symbols: vec![
                    ("syn-ax".to_string(), "x".to_string()),
                    ("syn-ay".to_string(), "y".to_string()),
                ],
                default_symbol: None,
            },
        });
        let a = FeatId((g.syn_features.features.len() - 1) as u16);
        let mut bx = FeatureStructBuilder::new();
        bx.add(a, FeatureValue::Symbolic(SymbolBits(1)));
        let x = g.fs_interner.intern(bx.build());
        let mut by = FeatureStructBuilder::new();
        by.add(a, FeatureValue::Symbolic(SymbolBits(2)));
        let y = g.fs_interner.intern(by.build());
        g.entries[0].syn_fs = x;
        g.entries[1].syn_fs = y;
        let ci = g
            .mrules
            .iter()
            .position(|r| matches!(r, MorphRuleDef::Compounding(_)))
            .unwrap();
        if let MorphRuleDef::Compounding(c) = &mut g.mrules[ci] {
            c.head_required_syn_fs = x;
        }

        let mixed = resolved(
            &g,
            &[
                ("environment", ENV_Q, false),
                ("compound-rule", ENDO, false),
            ],
        );
        assert_eq!(mixed.status, MemberStatus::Followed);
        assert!(mixed.env_gate.is_some());
        assert!(mixed.env_split.is_some());
        let head = mixed.head.as_ref().expect("compound rule has head split");
        assert!(head.other.is_none());
        assert!(head.excluded > 0);
    }
}

mod bulk_index {
    use std::time::Instant;

    use super::*;
    use pg_grammar::model::MorphemeId;

    fn synthetic_large_grammar(n_entries: usize) -> (Grammar, Vec<String>) {
        let mut g = grammar(true);
        let base_syn_fs = g.entries[0].syn_fs;
        let base_mpr = g.entries[0].mpr.clone();
        let base_morph_type = g.entries[0].lexeme_morph_type;
        let base_morph = g.morphemes[g.entries[0].morpheme.0 as usize].clone();
        let mut ids = Vec::with_capacity(n_entries);
        for i in 0..n_entries {
            let entry_id = format!("bulk-entry-{i}");
            let msa_id = format!("bulk-msa-{i}");
            let mid = g.morphemes.len() as u32;
            let mut m = base_morph.clone();
            m.xml_key = format!("bulk-xml-{i}");
            m.source_msa_guid = Some(msa_id.clone());
            if let Some(owner) = m.owner.as_mut() {
                owner.entry_guid = entry_id.clone();
            }
            g.morphemes.push(m);
            g.entries.push(pg_grammar::model::LexEntryDef {
                authored_id: entry_id.clone(),
                source_guid: Some(entry_id.clone()),
                morpheme: MorphemeId(mid),
                syn_fs: base_syn_fs,
                mpr: base_mpr.clone(),
                partial_reason: None,
                allomorphs: Vec::new(),
                family: None,
                lexeme_morph_type: base_morph_type,
            });
            g.sense_msas
                .insert(format!("bulk-sense-{i}"), (entry_id.clone(), msa_id));
            ids.push(entry_id);
        }
        (g, ids)
    }

    fn broad_root_query(ids: &[String]) -> QuerySpec {
        QuerySpec {
            name: "broad".to_string(),
            objects: ids
                .iter()
                .map(|id| QueryObject {
                    kind: KIND_ROOT.to_string(),
                    id: Some(id.clone()),
                    may_be_absent: false,
                })
                .collect(),
        }
    }

    #[test]
    fn broad_root_query_matches_single_object_union_on_mixed_grammar() {
        let mut g = grammar(true);
        // Add a sense-only alias pointing at the main stem's MSA.
        g.sense_msas.insert(
            "sense-alias".to_string(),
            ("entry-sense-only".to_string(), STEM_MSA.to_string()),
        );
        // Add an unowned XML-key affix morpheme on a second copy of the grammar.
        let mut g_hc = grammar(true);
        let base_rule = g_hc
            .mrules
            .iter()
            .position(|r| matches!(r, MorphRuleDef::AffixProcess(_)))
            .expect("grammar has an affix rule");
        let xml_mid = g_hc.morphemes.len() as u32;
        g_hc.morphemes.push(pg_grammar::model::MorphemeInfo {
            xml_key: "hc-affix-key".to_string(),
            source_msa_guid: None,
            source_msa_class: None,
            source_infl_type_guid: None,
            owner: None,
            morph_id: None,
            gloss: None,
            stratum: pg_grammar::model::StratumId(0),
            properties: Vec::new(),
            co_occurrence: Vec::new(),
        });
        if let MorphRuleDef::AffixProcess(ref mut a) = g_hc.mrules[base_rule] {
            a.morpheme = MorphemeId(xml_mid);
        }

        let sup_tag_active = Tag::root(g.entries.len() as u32);
        let sup_tag_override = Tag::root(g.entries.len() as u32 + 1);
        let supplied = vec![
            SuppliedQueryEntry {
                id: "pgl_active".to_string(),
                state: SuppliedQueryState::Active {
                    tag: sup_tag_active,
                    overrides_official_id: None,
                    realizations: Vec::new(),
                },
            },
            SuppliedQueryEntry {
                id: "pgl_override".to_string(),
                state: SuppliedQueryState::Active {
                    tag: sup_tag_override,
                    overrides_official_id: Some(STEM_ENTRY.to_uppercase()),
                    realizations: Vec::new(),
                },
            },
            SuppliedQueryEntry {
                id: "pgl_superseded".to_string(),
                state: SuppliedQueryState::Superseded {
                    official_entry_id: STEM_ENTRY.to_string(),
                },
            },
            SuppliedQueryEntry {
                id: "pgl_inactive".to_string(),
                state: SuppliedQueryState::Inactive,
            },
        ];

        let objects = vec![
            QueryObject {
                kind: KIND_ROOT.to_string(),
                id: Some(STEM_ENTRY.to_string()),
                may_be_absent: false,
            },
            QueryObject {
                kind: KIND_ROOT.to_string(),
                id: Some(VARIANT_ENTRY.to_string()),
                may_be_absent: false,
            },
            QueryObject {
                kind: KIND_ROOT.to_string(),
                id: Some("entry-sense-only".to_string()),
                may_be_absent: false,
            },
            QueryObject {
                kind: KIND_ROOT.to_string(),
                id: Some("pgl_active".to_string()),
                may_be_absent: false,
            },
            QueryObject {
                kind: KIND_ROOT.to_string(),
                id: Some("pgl_superseded".to_string()),
                may_be_absent: false,
            },
            QueryObject {
                kind: KIND_ROOT.to_string(),
                id: Some("pgl_inactive".to_string()),
                may_be_absent: false,
            },
            QueryObject {
                kind: KIND_AFFIX.to_string(),
                id: Some(SUFFIX_MSA.to_string()),
                may_be_absent: false,
            },
            QueryObject {
                kind: KIND_AFFIX.to_string(),
                id: Some(INFL_TYPE.to_string()),
                may_be_absent: false,
            },
            QueryObject {
                kind: KIND_ROOT.to_string(),
                id: Some("missing-root".to_string()),
                may_be_absent: true,
            },
        ];

        let batch = resolve_with_supplied(
            &g,
            &[],
            &QuerySpec {
                name: "batch".to_string(),
                objects: objects.clone(),
            },
            &supplied,
        );
        let singles: Vec<ResolvedQuery> = objects
            .iter()
            .map(|obj| {
                resolve_with_supplied(
                    &g,
                    &[],
                    &QuerySpec {
                        name: "single".to_string(),
                        objects: vec![obj.clone()],
                    },
                    &supplied,
                )
            })
            .collect();

        assert_eq!(batch.status, MemberStatus::Followed);
        assert_eq!(batch.code, None);
        assert_eq!(batch.members.len(), singles.len());
        let mut expected_tags = std::collections::BTreeSet::new();
        for (bm, s) in batch.members.iter().zip(singles.iter()) {
            assert_eq!(bm, &s.members[0], "member report mismatch for {:?}", bm.id);
            expected_tags.extend(s.mark.tags.iter().copied());
        }
        let actual_tags: std::collections::BTreeSet<_> = batch.mark.tags.iter().copied().collect();
        assert_eq!(actual_tags, expected_tags);

        let hc_objects = vec![
            QueryObject {
                kind: KIND_AFFIX.to_string(),
                id: Some("hc-affix-key".to_string()),
                may_be_absent: false,
            },
            QueryObject {
                kind: KIND_AFFIX.to_string(),
                id: Some(INFL_TYPE.to_string()),
                may_be_absent: false,
            },
        ];
        let hc_batch = resolve_with_supplied(
            &g_hc,
            &[],
            &QuerySpec {
                name: "hc-batch".to_string(),
                objects: hc_objects.clone(),
            },
            &[],
        );
        let mut hc_expected = std::collections::BTreeSet::new();
        for (bm, obj) in hc_batch.members.iter().zip(hc_objects.iter()) {
            let s = resolve_with_supplied(
                &g_hc,
                &[],
                &QuerySpec {
                    name: "single".to_string(),
                    objects: vec![obj.clone()],
                },
                &[],
            );
            assert_eq!(bm, &s.members[0]);
            hc_expected.extend(s.mark.tags.iter().copied());
        }
        let hc_actual: std::collections::BTreeSet<_> = hc_batch.mark.tags.iter().copied().collect();
        assert_eq!(hc_actual, hc_expected);
        let root_idx = RootIndex::build(&g);
        for id in [
            STEM_ENTRY,
            VARIANT_ENTRY,
            SUFFIX_ENTRY,
            "entry-sense-only",
            "missing-root",
        ] {
            assert_eq!(
                root_idx.marks(&g, id),
                root_marks(&g, id),
                "RootIndex mismatch for {id}"
            );
        }
        let affix_idx = AffixIndex::build(&g_hc);
        for id in [SUFFIX_MSA, INFL_TYPE, "hc-affix-key", "missing-affix"] {
            let ms = affix_morphemes(&g_hc, id);
            let expected_rules: Vec<u32> = g_hc
                .mrules
                .iter()
                .enumerate()
                .filter(|(_, r)| r.morpheme().is_some_and(|m| ms.contains(&m.0)))
                .map(|(i, _)| i as u32)
                .collect();
            let expected_entries: Vec<u32> = g_hc
                .entries
                .iter()
                .enumerate()
                .filter(|(_, e)| ms.contains(&e.morpheme.0))
                .map(|(i, _)| i as u32)
                .collect();
            assert_eq!(
                affix_idx.marks(&g_hc, id),
                (expected_entries, expected_rules),
                "AffixIndex mismatch for {id}"
            );
        }
    }

    #[test]
    fn broad_root_query_scales_linearly_on_large_grammar() {
        for n in [4_000usize, 10_000usize] {
            let (g, ids) = synthetic_large_grammar(n);
            let spec = broad_root_query(&ids[..n / 2]);
            let start = Instant::now();
            let res = resolve_with_supplied(&g, &[], &spec, &[]);
            let elapsed = start.elapsed();
            eprintln!(
                "broad_root_query(n={n}, k={}): {:.2} ms",
                n / 2,
                elapsed.as_secs_f64() * 1000.0
            );
            assert_eq!(res.status, MemberStatus::Followed);
            assert_eq!(res.expands.roots, n / 2);
            assert_eq!(res.members.len(), n / 2);
            assert!(res.members.iter().all(|m| m.matched == 1));
            assert!(
                elapsed.as_secs_f64() < 2.0,
                "broad_root_query(n={n}) took too long: {elapsed:?}"
            );
        }
    }

    #[test]
    fn broad_supplied_root_query_scales_linearly() {
        let g = grammar(true);
        let n = 4_000usize;
        let supplied: Vec<SuppliedQueryEntry> = (0..n)
            .map(|i| SuppliedQueryEntry {
                id: format!("pgl_bulk_{i}"),
                state: SuppliedQueryState::Active {
                    tag: Tag::root((g.entries.len() + i) as u32),
                    overrides_official_id: None,
                    realizations: Vec::new(),
                },
            })
            .collect();
        let ids: Vec<String> = supplied.iter().map(|e| e.id.clone()).collect();
        let spec = broad_root_query(&ids);
        let start = Instant::now();
        let res = resolve_with_supplied(&g, &[], &spec, &supplied);
        let elapsed = start.elapsed();
        eprintln!(
            "broad_supplied_root_query(n={n}): {:.2} ms",
            elapsed.as_secs_f64() * 1000.0
        );
        assert_eq!(res.status, MemberStatus::Followed);
        assert_eq!(res.expands.roots, n);
        assert!(elapsed.as_secs_f64() < 2.0);
    }
}
