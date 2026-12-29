//! Soundness and precision tests for `template`, `slot`, and `category` (`part-of-speech`) queries against HermitCrab and the cascade screen.

use std::sync::Arc;

use pg_cascade::{with_query_screen, BuildMeter, QueryAnswer, QueryCaps, Token};
use pg_grammar::compile::test_support::compile_grammar;
use pg_grammar::model::{
    AffixAllomorphDef, AllomorphId, FamilyDef, Grammar, LexEntryId, MRuleId, MorphemeId,
    MorphemeInfo, MprId, MprSet, OutputAction, PartRef, Pattern, RealizationalRuleDef,
    ReduplicationHint, VarTable,
};
use pg_parse::{Morpher, ParseOptions};
use pg_snapshot::feature::{
    ClosedFeature, FeatureStructure, FeatureSystems, FeatureValue, FeatureValueKind,
    FeatureValueSymbol,
};
use pg_snapshot::lexicon::{Allomorph, EntryRef, LexEntry, Lexicon, Msa, RefType, Sense};
use pg_snapshot::morphology::{
    AffixSlot, AffixTemplate, CompoundConstituentRequirement, CompoundOutcome, CompoundRule,
    InflectionClass, LexEntryInflType, MorphType, Morphology, PartOfSpeech, StemName,
};
use pg_snapshot::phonology::{BoundaryMarker, Phoneme, Phonology};
use pg_snapshot::project::Project;
use pg_snapshot::{Snapshot, WsForm};

use super::super::build_cascade;
use super::super::head_class::restricted_layers;
use super::reach::{
    is_null_rule, pos_bits, reach_rule_capped, reach_target_capped, resolve_null_rule,
    resolve_templates_capped,
};
use super::*;

const POS_N: &str = "pos-noun";
const POS_ADJ: &str = "pos-adj";
const POS_V: &str = "pos-verb";
const POS_TV: &str = "pos-trverb";
const SLOT_N: &str = "slot-n";
const SLOT_V: &str = "slot-v";
const TMPL_N: &str = "tmpl-n";
const TMPL_V: &str = "tmpl-v";

fn ws(form: &str) -> WsForm {
    WsForm {
        ws: "sen".to_string(),
        form: form.to_string(),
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

fn stem_entry(guid: &str, pos: &str, form: &str) -> LexEntry {
    let msa = format!("msa-{guid}");
    LexEntry {
        guid: guid.to_string(),
        citation_form: vec![ws(form)],
        lexeme_morph_type: MorphType::Stem,
        allomorphs: vec![allomorph(&format!("allo-{guid}"), MorphType::Stem, form)],
        msas: vec![Msa::Stem {
            guid: msa.clone(),
            part_of_speech: Some(pos.to_string()),
            inflection_class: None,
            features: None,
            exception_features: Vec::new(),
            from_parts_of_speech: Vec::new(),
            slots: Vec::new(),
        }],
        senses: vec![Sense {
            guid: format!("sense-{guid}"),
            gloss: vec![WsForm {
                ws: "en".to_string(),
                form: guid.to_string(),
            }],
            definition: Vec::new(),
            msa: Some(msa),
        }],
        entry_refs: Vec::new(),
    }
}

fn infl_suffix(guid: &str, pos: &str, slot: &str, form: &str) -> LexEntry {
    let msa = format!("msa-{guid}");
    LexEntry {
        guid: guid.to_string(),
        citation_form: vec![ws(form)],
        lexeme_morph_type: MorphType::Suffix,
        allomorphs: vec![allomorph(&format!("allo-{guid}"), MorphType::Suffix, form)],
        msas: vec![Msa::Inflectional {
            guid: msa.clone(),
            part_of_speech: Some(pos.to_string()),
            slots: vec![slot.to_string()],
            features: None,
            exception_features: Vec::new(),
        }],
        senses: vec![Sense {
            guid: format!("sense-{guid}"),
            gloss: vec![WsForm {
                ws: "en".to_string(),
                form: guid.to_string(),
            }],
            definition: Vec::new(),
            msa: Some(msa),
        }],
        entry_refs: Vec::new(),
    }
}

fn deriv_suffix(guid: &str, from_pos: &str, to_pos: &str, form: &str) -> LexEntry {
    let msa = format!("msa-{guid}");
    LexEntry {
        guid: guid.to_string(),
        citation_form: vec![ws(form)],
        lexeme_morph_type: MorphType::Suffix,
        allomorphs: vec![allomorph(&format!("allo-{guid}"), MorphType::Suffix, form)],
        msas: vec![Msa::Derivational {
            guid: msa.clone(),
            from_part_of_speech: Some(from_pos.to_string()),
            to_part_of_speech: Some(to_pos.to_string()),
            from_inflection_class: None,
            to_inflection_class: None,
            from_stem_name: None,
            from_features: None,
            to_features: None,
            from_exception_features: Vec::new(),
            to_exception_features: Vec::new(),
        }],
        senses: vec![Sense {
            guid: format!("sense-{guid}"),
            gloss: vec![WsForm {
                ws: "en".to_string(),
                form: guid.to_string(),
            }],
            definition: Vec::new(),
            msa: Some(msa),
        }],
        entry_refs: Vec::new(),
    }
}

fn pos(guid: &str, name: &str, children: Vec<PartOfSpeech>) -> PartOfSpeech {
    PartOfSpeech {
        guid: guid.to_string(),
        name: name.to_string(),
        abbreviation: name.to_string(),
        children,
        inflection_classes: Vec::new(),
        default_inflection_class: None,
        inflectable_features: Vec::new(),
        stem_names: Vec::new(),
        affix_slots: Vec::new(),
        catalog_source_id: None,
        affix_templates: Vec::new(),
    }
}

fn base_snapshot() -> Snapshot {
    let mut noun = pos(POS_N, "N", Vec::new());
    noun.affix_slots.push(AffixSlot {
        guid: SLOT_N.to_string(),
        name: "NPl".to_string(),
        optional: false,
    });
    noun.affix_templates.push(AffixTemplate {
        guid: TMPL_N.to_string(),
        name: "TN".to_string(),
        disabled: false,
        prefix_slots: Vec::new(),
        suffix_slots: vec![SLOT_N.to_string()],
        is_final: true,
    });

    let adj = pos(POS_ADJ, "Adj", Vec::new());
    let tv = pos(POS_TV, "TV", Vec::new());
    let mut verb = pos(POS_V, "V", vec![tv]);
    verb.affix_slots.push(AffixSlot {
        guid: SLOT_V.to_string(),
        name: "VTense".to_string(),
        optional: false,
    });
    verb.affix_templates.push(AffixTemplate {
        guid: TMPL_V.to_string(),
        name: "TV".to_string(),
        disabled: false,
        prefix_slots: Vec::new(),
        suffix_slots: vec![SLOT_V.to_string()],
        is_final: true,
    });

    let mut morphology = Morphology {
        parts_of_speech: vec![noun, adj, verb],
        ..Morphology::default()
    };
    morphology.parser_parameters.no_default_compounding = true;

    let entries = vec![
        stem_entry("entry-noun", POS_N, "kuma"),
        stem_entry("entry-verb", POS_V, "pala"),
        stem_entry("entry-trverb", POS_TV, "taka"),
        infl_suffix("sfx-n", POS_N, SLOT_N, "ta"),
        infl_suffix("sfx-v", POS_V, SLOT_V, "va"),
        deriv_suffix("deriv-n-adj", POS_N, POS_ADJ, "bi"),
        deriv_suffix("deriv-adj-v", POS_ADJ, POS_V, "ko"),
        deriv_suffix("deriv-n-v", POS_N, POS_V, "ze"),
    ];

    Snapshot::new(
        Project {
            name: "ReachTest".to_string(),
            vernacular_writing_systems: vec!["sen".to_string()],
            analysis_writing_systems: vec!["en".to_string()],
            exemplar_characters: Vec::new(),
            writing_systems: Vec::new(),
        },
        FeatureSystems::default(),
        Phonology {
            phonemes: [
                "k", "u", "m", "a", "p", "l", "t", "v", "b", "i", "o", "z", "e", "s", "n",
            ]
            .into_iter()
            .map(phoneme)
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
            entries,
        },
    )
}

fn tokenize(char_ids: &std::collections::BTreeMap<char, Token>, word: &str) -> Vec<Token> {
    pg_grammar::nfd::nfd(word)
        .chars()
        .map(|c| char_ids[&c])
        .collect()
}

fn one(g: &Grammar, kind: &str, id: Option<&str>, may_be_absent: bool) -> ResolvedQuery {
    let spec = QuerySpec {
        name: "q".to_string(),
        objects: vec![QueryObject {
            kind: kind.to_string(),
            id: id.map(str::to_string),
            may_be_absent,
        }],
    };
    resolve(g, &[], &spec)
}

fn screen_query(
    g: &Arc<Grammar>,
    kind: &str,
    id: &str,
    may_be_absent: bool,
    word: &str,
) -> QueryAnswer {
    let mut meter = BuildMeter::default_limits();
    let (cascade, _) = build_cascade(g, false, &mut meter).expect("cascade builds");
    let tokens = tokenize(&cascade.char_ids, word);
    let spec = QuerySpec {
        name: "q".to_string(),
        objects: vec![QueryObject {
            kind: kind.to_string(),
            id: Some(id.to_string()),
            may_be_absent,
        }],
    };
    let resolved = resolve(g, &cascade.phonology, &spec);
    match resolved.status {
        MemberStatus::Absent => return QueryAnswer::No,
        MemberStatus::Refused => panic!("unexpected refusal: {:?}", resolved.code),
        MemberStatus::Followed => {}
    }
    let caps = QueryCaps::default();
    if let Some(head) = &resolved.head {
        let comp = with_query_screen(
            &restricted_layers(g, &cascade.layers, &head.keep).unwrap(),
            &head.compound,
            caps,
            |s| s.answer(&tokens),
        );
        let other = match &head.other {
            Some(mark) => with_query_screen(&cascade.layers, mark, caps, |s| s.answer(&tokens)),
            None => QueryAnswer::No,
        };
        comp.or(other)
    } else {
        with_query_screen(&cascade.layers, &resolved.mark, caps, |s| s.answer(&tokens))
    }
}

fn hc_parses(g: &Arc<Grammar>, word: &str) -> Vec<String> {
    let morpher = Morpher::new(Arc::clone(g), 100_000);
    let out = morpher.parse_word_opts(word, &ParseOptions::default());
    let pos_info = g.syn_features.pos_info();
    let mut res: Vec<String> = out
        .structured
        .iter()
        .map(|s| {
            let morphs: Vec<&str> = s
                .morpheme_ids
                .iter()
                .map(|&id| g.morphemes[id as usize].xml_key.as_str())
                .collect();
            let pos_guid = s
                .pos_id
                .and_then(|id| pos_info.get(id as usize))
                .map(|p| p.id.as_str());
            format!("{}:{pos_guid:?}", morphs.join("+"))
        })
        .collect();
    res.sort();
    res
}

fn assert_sound_pair(
    before: &Arc<Grammar>,
    after: &Arc<Grammar>,
    kind: &str,
    id: &str,
    words: &[&str],
) {
    let mut changed_count = 0usize;
    for &w in words {
        let pb = hc_parses(before, w);
        let pa = hc_parses(after, w);
        if pb != pa {
            changed_count += 1;
            let qb = screen_query(before, kind, id, true, w);
            let qa = screen_query(after, kind, id, true, w);
            assert!(
                qb != QueryAnswer::No || qa != QueryAnswer::No,
                "FALSE NO on word `{w}` for {kind}={id}: before={pb:?} after={pa:?}, answers=({qb:?}, {qa:?})"
            );
        }
    }
    assert!(changed_count > 0, "edit changed no word parses");
}

#[test]
fn bare_stem_toggled_by_template_disabled_final_and_slot_optional() {
    let words = &["kuma", "kumata", "pala", "palava", "takava"];

    // 1. Toggle Disabled on template TMPL_N: bare noun `kuma` parses only when disabled, `kumata` only when active.
    let before = Arc::new(compile_grammar(&base_snapshot()).unwrap().0);
    let mut s_disabled = base_snapshot();
    s_disabled.morphology.parts_of_speech[0].affix_templates[0].disabled = true;
    let after_disabled = Arc::new(compile_grammar(&s_disabled).unwrap().0);
    assert_sound_pair(&before, &after_disabled, "template", TMPL_N, words);
    // Negative control: verb words are answered `No` for the Noun template.
    assert_eq!(
        screen_query(&before, "template", TMPL_N, false, "palava"),
        QueryAnswer::No
    );
    assert_eq!(
        screen_query(&before, "template", TMPL_N, false, "takava"),
        QueryAnswer::No
    );

    // 2. Toggle Optional on slot SLOT_N: bare noun `kuma` fails before and parses after.
    let mut s_opt = base_snapshot();
    s_opt.morphology.parts_of_speech[0].affix_slots[0].optional = true;
    let after_opt = Arc::new(compile_grammar(&s_opt).unwrap().0);
    assert_sound_pair(&before, &after_opt, "slot", SLOT_N, words);
    assert_eq!(
        screen_query(&before, "slot", SLOT_N, false, "palava"),
        QueryAnswer::No
    );

    // 3. Toggle Final on template TMPL_V with a derivational suffix V->N (`su`) gated by finality.
    let mut s_final_before = base_snapshot();
    s_final_before.morphology.parts_of_speech[2].affix_slots[0].optional = true;
    s_final_before
        .lexicon
        .entries
        .push(deriv_suffix("deriv-v-n", POS_V, POS_N, "su"));
    let g_final_before = Arc::new(compile_grammar(&s_final_before).unwrap().0);
    let mut s_final_after = s_final_before.clone();
    s_final_after.morphology.parts_of_speech[2].affix_templates[0].is_final = false;
    let g_final_after = Arc::new(compile_grammar(&s_final_after).unwrap().0);
    assert_sound_pair(
        &g_final_before,
        &g_final_after,
        "template",
        TMPL_V,
        &["palasu", "palavasuta", "kuma", "kumata"],
    );
}

#[test]
fn single_and_multi_step_derivations_enter_target_template_and_unrelated_words_are_no() {
    let before = Arc::new(compile_grammar(&base_snapshot()).unwrap().0);
    let mut s_disabled_v = base_snapshot();
    s_disabled_v.morphology.parts_of_speech[2].affix_templates[0].disabled = true;
    let after = Arc::new(compile_grammar(&s_disabled_v).unwrap().0);

    // Derived `kumazeva`/`kumabikova` and sub-POS `takava` reach TV; `kumabi`/`kumata` do not.
    assert_sound_pair(
        &before,
        &after,
        "template",
        TMPL_V,
        &[
            "kumazeva",
            "kumabikova",
            "palava",
            "takava",
            "kumabi",
            "kumata",
        ],
    );
    assert_eq!(
        screen_query(&before, "template", TMPL_V, false, "kumazeva"),
        QueryAnswer::Maybe,
        "1-step derivation N->V must be Maybe for V template"
    );
    assert_eq!(
        screen_query(&before, "template", TMPL_V, false, "kumabikova"),
        QueryAnswer::Maybe,
        "2-step derivation N->Adj->V must be Maybe for V template"
    );
    assert_eq!(
        screen_query(&before, "template", TMPL_V, false, "takava"),
        QueryAnswer::Maybe,
        "sub-POS TransitiveVerb must inherit Verb template"
    );
    assert_eq!(
        screen_query(&before, "template", TMPL_V, false, "kumabi"),
        QueryAnswer::No,
        "negative control: N->Adj does not reach V template"
    );
    assert_eq!(
        screen_query(&before, "template", TMPL_V, false, "kumata"),
        QueryAnswer::No,
        "negative control: N noun-inflected does not reach V template"
    );
}

#[test]
fn category_and_part_of_speech_mark_sub_pos_moves_and_stay_sound() {
    let before = Arc::new(compile_grammar(&base_snapshot()).unwrap().0);
    // Simulate `partOfSpeech/moveToOwner`: move `POS_TV` from under `POS_V` to under `POS_N`.
    let mut s_moved = base_snapshot();
    let tv = s_moved.morphology.parts_of_speech[2]
        .children
        .pop()
        .expect("POS_TV child");
    s_moved.morphology.parts_of_speech[0].children.push(tv);
    let after = Arc::new(compile_grammar(&s_moved).unwrap().0);

    let words = &["takava", "takata", "palava", "kumata"];
    for kind in ["category", "part-of-speech"] {
        assert_sound_pair(&before, &after, kind, POS_TV, words);
        assert_eq!(
            screen_query(&before, kind, POS_TV, false, "palava"),
            QueryAnswer::No
        );
        assert_eq!(
            screen_query(&before, kind, POS_TV, false, "kumata"),
            QueryAnswer::No
        );
        assert_eq!(
            screen_query(&after, kind, POS_TV, false, "palava"),
            QueryAnswer::No
        );
        assert_eq!(
            screen_query(&after, kind, POS_TV, false, "kumata"),
            QueryAnswer::No
        );
    }
}

#[test]
fn irregular_infl_type_and_family_swap_enter_template() {
    // 1. LexEntryInflType (null-affix + variant copy) entering TMPL_N.
    let mut s = base_snapshot();
    s.morphology.lex_entry_infl_types.push(LexEntryInflType {
        guid: "infl-irr".to_string(),
        name: "Irr".to_string(),
        abbreviation: "irr".to_string(),
        gloss_prepend: String::new(),
        gloss_append: ".IRR".to_string(),
        slots: vec![SLOT_N.to_string()],
        inflection_features: None,
    });
    s.lexicon.entries.push(LexEntry {
        guid: "entry-var".to_string(),
        citation_form: vec![ws("kumi")],
        lexeme_morph_type: MorphType::Stem,
        allomorphs: vec![allomorph("allo-var", MorphType::Stem, "kumi")],
        msas: Vec::new(),
        senses: Vec::new(),
        entry_refs: vec![EntryRef::Variant {
            ref_type: RefType::Variant,
            guid: "er-var".to_string(),
            component_lexemes: vec!["entry-noun".to_string()],
            variant_entry_types: vec!["infl-irr".to_string()],
        }],
    });
    let before = Arc::new(compile_grammar(&s).unwrap().0);
    let mut s_off = s.clone();
    s_off.morphology.parts_of_speech[0].affix_templates[0].disabled = true;
    let after = Arc::new(compile_grammar(&s_off).unwrap().0);
    assert_sound_pair(
        &before,
        &after,
        "template",
        TMPL_N,
        &["kumi", "kumata", "palava"],
    );
    assert_eq!(
        screen_query(&before, "template", TMPL_N, false, "kumi"),
        QueryAnswer::Maybe
    );
    assert_eq!(
        screen_query(&before, "slot", SLOT_N, false, "kumi"),
        QueryAnswer::Maybe
    );

    // 2. Family swap (`choose_inflectional_stem`): verify `resolve` marks the Verb relative directly.
    let mut g = compile_grammar(&s).unwrap().0;
    let noun_idx = g
        .entries
        .iter()
        .position(|e| e.source_guid.as_deref() == Some("entry-noun"))
        .unwrap();
    let verb_idx = g
        .entries
        .iter()
        .position(|e| e.source_guid.as_deref() == Some("entry-verb"))
        .unwrap();
    let fid = pg_grammar::model::FamilyId(0);
    g.families.push(FamilyDef {
        name: Some("Fam".to_string()),
        entries: vec![LexEntryId(noun_idx as u32), LexEntryId(verb_idx as u32)],
    });
    g.entries[noun_idx].family = Some(fid);
    g.entries[verb_idx].family = Some(fid);
    let resolved_v = one(&g, "template", Some(TMPL_V), false);
    assert_eq!(resolved_v.status, MemberStatus::Followed);
    assert!(resolved_v.mark.tags.contains(&Tag::root(verb_idx as u32)));
    assert!(!resolved_v.mark.tags.contains(&Tag::root(noun_idx as u32)));
}

#[test]
fn compounding_rule_producing_target_pos_enters_template_and_splits_head() {
    let mut s = base_snapshot();
    // Compounding rule: N + N -> V (exocentric).
    s.morphology.compound_rules.push(CompoundRule::Exocentric {
        guid: "cmp-nn-v".to_string(),
        name: "NNtoV".to_string(),
        disabled: false,
        left: CompoundConstituentRequirement {
            part_of_speech: Some(POS_N.to_string()),
            ..CompoundConstituentRequirement::default()
        },
        right: CompoundConstituentRequirement {
            part_of_speech: Some(POS_N.to_string()),
            ..CompoundConstituentRequirement::default()
        },
        to: CompoundOutcome {
            part_of_speech: Some(POS_V.to_string()),
            ..CompoundOutcome::default()
        },
    });
    let before = Arc::new(compile_grammar(&s).unwrap().0);
    let mut s_off = s.clone();
    s_off.morphology.parts_of_speech[2].affix_templates[0].disabled = true;
    let after = Arc::new(compile_grammar(&s_off).unwrap().0);

    // `kuma+kuma+va` compounds N+N->V then inflects in TV.
    assert_sound_pair(
        &before,
        &after,
        "template",
        TMPL_V,
        &["kuma+kumava", "kumata", "palava"],
    );
    assert_eq!(
        screen_query(&before, "template", TMPL_V, false, "kuma+kumava"),
        QueryAnswer::Maybe
    );
    let spec = QuerySpec {
        name: "tv".to_string(),
        objects: vec![QueryObject {
            kind: "template".to_string(),
            id: Some(TMPL_V.to_string()),
            may_be_absent: false,
        }],
    };
    let resolved = resolve(&before, &[], &spec);
    assert!(
        resolved.head.is_some(),
        "compounding entering rule uses head split"
    );
}

#[test]
fn closure_cap_fallback_stays_sound_without_marking_unrelated_rules() {
    let g = compile_grammar(&base_snapshot()).unwrap().0;
    let tmpl_v_idx = g
        .templates
        .iter()
        .position(|t| t.source_guid.as_deref() == Some(TMPL_V))
        .unwrap();
    let (entries_exact, rules_exact) = resolve_templates_capped(&g, &[tmpl_v_idx], 4096);
    // Cap = 1 forces the fallback path before multi-step closure completes.
    let (entries_capped, rules_capped) = resolve_templates_capped(&g, &[tmpl_v_idx], 1);
    assert_eq!(entries_exact, entries_capped);
    for r in &rules_exact {
        assert!(
            rules_capped.contains(r),
            "capped fallback must retain every entering rule (missing rule {r})"
        );
    }
    // Check that unrelated Noun-only suffix `-ta` is NOT marked by the capped fallback for V.
    let sfx_n_idx = g
        .mrules
        .iter()
        .position(|r| {
            r.morpheme()
                .is_some_and(|m| g.morphemes[m.0 as usize].xml_key == "msa-sfx-n")
        })
        .unwrap() as u32;
    assert!(!rules_capped.contains(&sfx_n_idx));

    // Also verify `reach_target_capped` explicitly reports `hit_cap = true` at cap = 1.
    let target = g.fs_interner.get(g.templates[tmpl_v_idx].required_syn_fs);
    let (_, _, hit_cap) = reach_target_capped(&g, g.strata.len() - 1, target, 1);
    assert!(hit_cap);
}

#[test]
fn kind_mismatch_and_multi_stratum_gating_hold() {
    let g = compile_grammar(&base_snapshot()).unwrap().0;

    // Kind mismatches across template / slot / category / root / affix.
    for (kind, wrong_id) in [
        ("template", SLOT_N),
        ("template", POS_N),
        ("template", "entry-noun"),
        ("slot", TMPL_N),
        ("slot", POS_N),
        ("category", TMPL_N),
        ("category", SLOT_N),
        ("category", "entry-noun"),
        ("part-of-speech", TMPL_N),
        ("root", TMPL_N),
        ("affix", SLOT_N),
        ("feature", TMPL_N),
    ] {
        let q = one(&g, kind, Some(wrong_id), true);
        assert_eq!(q.status, MemberStatus::Refused, "{kind} <- {wrong_id}");
        assert_eq!(q.code, Some(KIND_MISMATCH), "{kind} <- {wrong_id}");
    }

    // `pos_bits` returns None for unknown id.
    assert!(pos_bits(&g, "no-such-pos").is_none());

    // Multi-stratum: stratum 1 rule producing POS_N cannot feed stratum 0's TMPL_N.
    let mut g2 = compile_grammar(&base_snapshot()).unwrap().0;
    let mut s1 = pg_grammar::model::StratumDef {
        name: Some("Clitics".to_string()),
        table: g2.strata[0].table,
        mrule_order: g2.strata[0].mrule_order,
        prules: Vec::new(),
        mrules: Vec::new(),
        templates: Vec::new(),
        entries: Vec::new(),
    };
    let deriv_nv = g2
        .mrules
        .iter()
        .position(|r| {
            r.morpheme()
                .is_some_and(|m| g2.morphemes[m.0 as usize].xml_key == "msa-deriv-n-v")
        })
        .unwrap();
    // Move `deriv-n-v` from stratum 0 into stratum 1 and make it target POS_N from POS_V.
    g2.strata[0].mrules.retain(|id| id.0 as usize != deriv_nv);
    s1.mrules.push(pg_grammar::model::MRuleId(deriv_nv as u32));
    g2.strata.push(s1);
    let tmpl_n_idx = g2
        .templates
        .iter()
        .position(|t| t.source_guid.as_deref() == Some(TMPL_N))
        .unwrap();
    let (_, rules_n) = resolve_templates_capped(&g2, &[tmpl_n_idx], 4096);
    assert!(
        !rules_n.contains(&(deriv_nv as u32)),
        "stratum 1 rule must not mark stratum 0 template"
    );
}

fn infl_class(guid: &str, name: &str) -> InflectionClass {
    InflectionClass {
        guid: guid.to_string(),
        name: name.to_string(),
        abbreviation: name.to_string(),
        children: Vec::new(),
    }
}

fn stem_entry_with_class(guid: &str, pos: &str, form: &str, ic: Option<&str>) -> LexEntry {
    let mut e = stem_entry(guid, pos, form);
    if let Some(ic) = ic {
        if let Msa::Stem {
            inflection_class, ..
        } = &mut e.msas[0]
        {
            *inflection_class = Some(ic.to_string());
        }
    }
    e
}

fn deriv_suffix_with_ic(
    guid: &str,
    from_pos: &str,
    to_pos: &str,
    from_ic: Option<&str>,
    to_ic: Option<&str>,
    form: &str,
) -> LexEntry {
    let mut e = deriv_suffix(guid, from_pos, to_pos, form);
    if let Msa::Derivational {
        from_inflection_class,
        to_inflection_class,
        ..
    } = &mut e.msas[0]
    {
        *from_inflection_class = from_ic.map(str::to_string);
        *to_inflection_class = to_ic.map(str::to_string);
    }
    e
}

#[test]
fn null_suffix_with_from_inflection_class_narrows_to_class_and_derivations() {
    let mut s = base_snapshot();
    let ic_a = "ic-a";
    let ic_b = "ic-b";
    let pos_n_sub = "pos-n-sub";
    let sub_noun = pos(pos_n_sub, "NSub", Vec::new());
    s.morphology.parts_of_speech[0].inflection_classes =
        vec![infl_class(ic_a, "A"), infl_class(ic_b, "B")];
    s.morphology.parts_of_speech[0].default_inflection_class = Some(ic_a.to_string());
    s.morphology.parts_of_speech[0].children.push(sub_noun);

    // Replace noun entry with explicit IC-A, inherited-IC-A, and IC-B stems.
    s.lexicon.entries.retain(|e| e.guid != "entry-noun");
    s.lexicon
        .entries
        .push(stem_entry_with_class("entry-a", POS_N, "kuma", Some(ic_a)));
    s.lexicon
        .entries
        .push(stem_entry_with_class("entry-inh", pos_n_sub, "mali", None));
    s.lexicon
        .entries
        .push(stem_entry_with_class("entry-b", POS_N, "pala", Some(ic_b)));
    // Non-null derivation IC-B -> IC-A (`-ze`), plus null rule requiring IC-A (`N -> Adj`).
    s.lexicon.entries.retain(|e| e.guid != "deriv-n-v");
    s.lexicon.entries.push(deriv_suffix_with_ic(
        "deriv-b-a",
        POS_N,
        POS_N,
        Some(ic_b),
        Some(ic_a),
        "ze",
    ));
    s.lexicon.entries.push(deriv_suffix_with_ic(
        "null-appl",
        POS_N,
        POS_ADJ,
        Some(ic_a),
        None,
        "^0",
    ));
    // Make TMPL_N optional so bare stems parse.
    s.morphology.parts_of_speech[0].affix_slots[0].optional = true;
    s.morphology.parts_of_speech[2].affix_slots[0].optional = true;

    let before = Arc::new(compile_grammar(&s).unwrap().0);
    let mut s_without = s.clone();
    s_without.lexicon.entries.retain(|e| e.guid != "null-appl");
    let after = Arc::new(compile_grammar(&s_without).unwrap().0);

    // `kumako` (explicit IC-A), `maliko` (inherited DefaultInflectionClass = IC-A), and `palazeko` (derived IC-B->IC-A) parse only with `null-appl`.
    assert_sound_pair(
        &before,
        &after,
        "affix",
        "msa-null-appl",
        &["kumako", "maliko", "palazeko", "palako", "takava"],
    );
    assert_eq!(
        screen_query(&before, "affix", "msa-null-appl", false, "kumako"),
        QueryAnswer::Maybe
    );
    assert_eq!(
        screen_query(&before, "affix", "msa-null-appl", false, "maliko"),
        QueryAnswer::Maybe
    );
    assert_eq!(
        screen_query(&before, "affix", "msa-null-appl", false, "palazeko"),
        QueryAnswer::Maybe
    );
    // Unrelated IC-B stem `pala` (without `-ze`) and Verb `takava` must be answered `No`.
    assert_eq!(
        screen_query(&before, "affix", "msa-null-appl", false, "palako"),
        QueryAnswer::No
    );
    assert_eq!(
        screen_query(&before, "affix", "msa-null-appl", false, "takava"),
        QueryAnswer::No
    );
}

#[test]
fn null_rule_excluded_mpr_and_overwrite_group_caught_including_under_cap() {
    let mut s = base_snapshot();
    let ic_a = "ic-a";
    let ic_b = "ic-b";
    s.morphology.parts_of_speech[0].inflection_classes =
        vec![infl_class(ic_a, "A"), infl_class(ic_b, "B")];
    s.morphology.parts_of_speech[0].affix_slots[0].optional = true;
    s.morphology.parts_of_speech[2].affix_slots[0].optional = true;

    s.lexicon.entries.retain(|e| e.guid != "entry-noun");
    s.lexicon
        .entries
        .push(stem_entry_with_class("entry-a", POS_N, "kuma", Some(ic_a)));
    s.lexicon
        .entries
        .push(stem_entry_with_class("entry-b", POS_N, "pala", Some(ic_b)));
    s.lexicon.entries.retain(|e| e.guid != "deriv-n-v");
    s.lexicon.entries.push(deriv_suffix_with_ic(
        "deriv-b-a",
        POS_N,
        POS_N,
        Some(ic_b),
        Some(ic_a),
        "ze",
    ));
    s.lexicon
        .entries
        .push(deriv_suffix("null-excl", POS_N, POS_ADJ, "^0"));

    let mut g = compile_grammar(&s).unwrap().0;
    let ic_b_bit = g
        .mpr_features
        .iter()
        .position(|f| f.xml_id == ic_b)
        .expect("ic-b bit");
    let null_idx = g
        .mrules
        .iter()
        .position(|r| {
            r.morpheme()
                .is_some_and(|m| g.morphemes[m.0 as usize].xml_key == "msa-null-excl")
        })
        .expect("null-excl rule");
    if let MorphRuleDef::AffixProcess(a) = &mut g.mrules[null_idx] {
        a.allomorphs[0].excluded_mpr.insert(MprId(ic_b_bit as u32));
    }
    let before = Arc::new(g);
    let mut s_without = s.clone();
    s_without.lexicon.entries.retain(|e| e.guid != "null-excl");
    let after = Arc::new(compile_grammar(&s_without).unwrap().0);

    // `palazeko` (`pala` [excluded IC-B] + `ze` [overwrites IC-B -> IC-A] + `null-excl` + `ko`) parses only when `null-excl` is present.
    assert_sound_pair(
        &before,
        &after,
        "affix",
        "msa-null-excl",
        &["palazeko", "kumako", "pala", "takava"],
    );
    assert_eq!(
        screen_query(&before, "affix", "msa-null-excl", false, "palazeko"),
        QueryAnswer::Maybe
    );
    assert_eq!(
        screen_query(&before, "affix", "msa-null-excl", false, "pala"),
        QueryAnswer::No
    );

    // Under CLOSURE_CAP = 1 fallback, `deriv-b-a` (which overwrites excluded `ic-b` -> `ic-a`) is still caught, while Verb suffix `sfx-v` is not.
    let (direct_cap, entering_cap, hit_cap) = reach_rule_capped(&before, null_idx as u32, 1);
    assert!(hit_cap);
    let deriv_ba_idx = before
        .mrules
        .iter()
        .position(|r| {
            r.morpheme()
                .is_some_and(|m| before.morphemes[m.0 as usize].xml_key == "msa-deriv-b-a")
        })
        .unwrap() as u32;
    let sfx_v_idx = before
        .mrules
        .iter()
        .position(|r| {
            r.morpheme()
                .is_some_and(|m| before.morphemes[m.0 as usize].xml_key == "msa-sfx-v")
        })
        .unwrap() as u32;
    let entry_b_idx = before
        .entries
        .iter()
        .position(|e| e.source_guid.as_deref() == Some("entry-b"))
        .unwrap() as u32;
    assert!(!direct_cap.contains(&entry_b_idx));
    assert!(entering_cap.contains(&deriv_ba_idx));
    assert!(!entering_cap.contains(&sfx_v_idx));
}

#[test]
fn null_rule_required_stem_name_prefilter_excludes_non_matching_roots() {
    let mut s = base_snapshot();
    s.feature_systems.morphosyntactic.closed_features.extend([
        ClosedFeature {
            guid: "feat-num".to_string(),
            name: "Num".to_string(),
            abbreviation: "num".to_string(),
            values: vec![FeatureValueSymbol {
                guid: "val-sg".to_string(),
                name: "Sg".to_string(),
                abbreviation: "sg".to_string(),
                catalog_source_id: None,
                gloss_abbreviation: String::new(),
            }],
            catalog_source_id: None,
            gloss_abbreviation: String::new(),
        },
        ClosedFeature {
            guid: "feat-case".to_string(),
            name: "Case".to_string(),
            abbreviation: "case".to_string(),
            values: vec![FeatureValueSymbol {
                guid: "val-acc".to_string(),
                name: "Acc".to_string(),
                abbreviation: "acc".to_string(),
                catalog_source_id: None,
                gloss_abbreviation: String::new(),
            }],
            catalog_source_id: None,
            gloss_abbreviation: String::new(),
        },
    ]);
    s.morphology.parts_of_speech[0].affix_slots[0].optional = true;
    s.morphology.parts_of_speech[2].affix_slots[0].optional = true;
    let sn_guid = "sn-special";
    s.morphology.parts_of_speech[0].stem_names.push(StemName {
        guid: sn_guid.to_string(),
        name: "Special".to_string(),
        abbreviation: None,
        regions: vec![FeatureStructure {
            values: vec![FeatureValue {
                feature: "feat-num".to_string(),
                value: FeatureValueKind::Closed {
                    value: "val-sg".to_string(),
                },
            }],
        }],
    });
    s.lexicon
        .entries
        .retain(|e| e.guid != "entry-noun" && e.guid != "sfx-n" && e.guid != "deriv-n-v");
    let sg_fs = FeatureStructure {
        values: vec![FeatureValue {
            feature: "feat-num".to_string(),
            value: FeatureValueKind::Closed {
                value: "val-sg".to_string(),
            },
        }],
    };
    let acc_fs = FeatureStructure {
        values: vec![FeatureValue {
            feature: "feat-case".to_string(),
            value: FeatureValueKind::Closed {
                value: "val-acc".to_string(),
            },
        }],
    };
    let mut e_match = stem_entry("entry-sn", POS_N, "kuma");
    if let Msa::Stem { features, .. } = &mut e_match.msas[0] {
        *features = Some(sg_fs.clone());
    }
    e_match.allomorphs[0].stem_name = Some(sn_guid.to_string());
    s.lexicon.entries.push(e_match);
    let mut e_plain = stem_entry("entry-plain", POS_N, "pala");
    if let Msa::Stem { features, .. } = &mut e_plain.msas[0] {
        *features = Some(sg_fs);
    }
    s.lexicon.entries.push(e_plain);
    s.lexicon
        .entries
        .push(deriv_suffix("deriv-n-n", POS_N, POS_N, "ze"));
    let mut deriv_acc = deriv_suffix("deriv-acc", POS_N, POS_N, "ta");
    if let Msa::Derivational { from_features, .. } = &mut deriv_acc.msas[0] {
        *from_features = Some(acc_fs.clone());
    }
    s.lexicon.entries.push(deriv_acc);
    let mut null_sn = deriv_suffix("null-sn", POS_N, POS_N, "^0");
    if let Msa::Derivational {
        from_stem_name,
        to_features,
        ..
    } = &mut null_sn.msas[0]
    {
        *from_stem_name = Some(sn_guid.to_string());
        *to_features = Some(acc_fs);
    }
    s.lexicon.entries.push(null_sn);

    let before = Arc::new(compile_grammar(&s).unwrap().0);
    let mut s_without = s.clone();
    s_without.lexicon.entries.retain(|e| e.guid != "null-sn");
    let after = Arc::new(compile_grammar(&s_without).unwrap().0);

    assert_sound_pair(
        &before,
        &after,
        "affix",
        "msa-null-sn",
        &["kumata", "kumazeta", "palata", "palazeta"],
    );
    assert_eq!(
        screen_query(&before, "affix", "msa-null-sn", false, "kumata"),
        QueryAnswer::Maybe
    );
    assert_eq!(
        screen_query(&before, "affix", "msa-null-sn", false, "palata"),
        QueryAnswer::No
    );
    assert_eq!(
        screen_query(&before, "affix", "msa-null-sn", false, "palazeta"),
        QueryAnswer::No
    );
}

#[test]
fn null_rule_allo_required_syn_fs_soundness_guard() {
    let mut s = base_snapshot();
    s.feature_systems
        .morphosyntactic
        .closed_features
        .push(ClosedFeature {
            guid: "feat-num".to_string(),
            name: "Num".to_string(),
            abbreviation: "num".to_string(),
            values: vec![FeatureValueSymbol {
                guid: "val-pl".to_string(),
                name: "Pl".to_string(),
                abbreviation: "pl".to_string(),
                catalog_source_id: None,
                gloss_abbreviation: String::new(),
            }],
            catalog_source_id: None,
            gloss_abbreviation: String::new(),
        });
    s.morphology.parts_of_speech[0].affix_slots[0].optional = true;
    s.morphology.parts_of_speech[2].affix_slots[0].optional = false;
    // Downstream `sfx-v` (`-va` in `TMPL_V`) sets `feat-num = val-pl`.
    if let Some(sfx_v) = s.lexicon.entries.iter_mut().find(|e| e.guid == "sfx-v") {
        if let Msa::Inflectional { features, .. } = &mut sfx_v.msas[0] {
            *features = Some(FeatureStructure {
                values: vec![FeatureValue {
                    feature: "feat-num".to_string(),
                    value: FeatureValueKind::Closed {
                        value: "val-pl".to_string(),
                    },
                }],
            });
        }
    }
    // Null rule `null-num` (`N -> V`) has `allo.required_syn_fs = {feat-num: val-pl}` (supplied ONLY downstream by `-va`!).
    let mut null_num = deriv_suffix("null-num", POS_N, POS_V, "^0");
    null_num.allomorphs[0].ms_env_features = Some(FeatureStructure {
        values: vec![FeatureValue {
            feature: "feat-num".to_string(),
            value: FeatureValueKind::Closed {
                value: "val-pl".to_string(),
            },
        }],
    });
    s.lexicon.entries.push(null_num);

    let before = Arc::new(compile_grammar(&s).unwrap().0);
    let mut s_without = s.clone();
    s_without.lexicon.entries.retain(|e| e.guid != "null-num");
    let after = Arc::new(compile_grammar(&s_without).unwrap().0);

    // `kumava` (`kuma` + `null-num` + `va`) gets `feat-num=val-pl` only AFTER `null-num`; must NOT be a false `No`.
    assert_sound_pair(
        &before,
        &after,
        "affix",
        "msa-null-num",
        &["kumava", "palava", "kumata"],
    );
    assert_eq!(
        screen_query(&before, "affix", "msa-null-num", false, "kumava"),
        QueryAnswer::Maybe
    );
    assert_eq!(
        screen_query(&before, "affix", "msa-null-num", false, "palava"),
        QueryAnswer::No
    );
}

#[test]
fn chained_and_cyclic_null_entering_rules_expand_without_eps_loop() {
    let mut s = base_snapshot();
    let (ic_a, ic_b, ic_c, ic_d) = ("ic-a", "ic-b", "ic-c", "ic-d");
    s.morphology.parts_of_speech[0].inflection_classes = vec![
        infl_class(ic_a, "A"),
        infl_class(ic_b, "B"),
        infl_class(ic_c, "C"),
        infl_class(ic_d, "D"),
    ];
    s.morphology.parts_of_speech[0].affix_slots[0].optional = true;
    s.morphology.parts_of_speech[2].affix_slots[0].optional = true;
    s.lexicon.entries.retain(|e| e.guid != "entry-noun");
    s.lexicon
        .entries
        .push(stem_entry_with_class("entry-a", POS_N, "kuma", Some(ic_a)));
    s.lexicon
        .entries
        .push(stem_entry_with_class("entry-b", POS_N, "pala", Some(ic_b)));

    // Chain: `entry-a` (`IC-A`) -> `null-1` (`IC-A -> IC-C`) -> `null-2` (`IC-C -> Adj`) -> `ko`.
    s.lexicon.entries.push(deriv_suffix_with_ic(
        "null-1",
        POS_N,
        POS_N,
        Some(ic_a),
        Some(ic_c),
        "^0",
    ));
    s.lexicon.entries.push(deriv_suffix_with_ic(
        "null-2",
        POS_N,
        POS_ADJ,
        Some(ic_c),
        None,
        "^0",
    ));

    let before = Arc::new(compile_grammar(&s).unwrap().0);
    let mut s_without = s.clone();
    s_without.lexicon.entries.retain(|e| e.guid != "null-2");
    let after = Arc::new(compile_grammar(&s_without).unwrap().0);

    assert_sound_pair(
        &before,
        &after,
        "affix",
        "msa-null-2",
        &["kumako", "palako", "takava"],
    );
    assert_eq!(
        screen_query(&before, "affix", "msa-null-2", false, "kumako"),
        QueryAnswer::Maybe
    );
    assert_eq!(
        screen_query(&before, "affix", "msa-null-2", false, "palako"),
        QueryAnswer::No
    );

    // Cycle: `null-cyc1` (`IC-C -> IC-D`) <-> `null-cyc2` (`IC-D -> IC-C`), entered by non-null `deriv-b-c` (`IC-B -> IC-C`, `-ze`).
    let mut s_cyc = base_snapshot();
    s_cyc.morphology.parts_of_speech[0].inflection_classes = vec![
        infl_class(ic_a, "A"),
        infl_class(ic_b, "B"),
        infl_class(ic_c, "C"),
        infl_class(ic_d, "D"),
    ];
    s_cyc.morphology.parts_of_speech[0].affix_slots[0].optional = true;
    s_cyc.morphology.parts_of_speech[2].affix_slots[0].optional = true;
    s_cyc
        .lexicon
        .entries
        .retain(|e| e.guid != "entry-noun" && e.guid != "deriv-n-v");
    s_cyc
        .lexicon
        .entries
        .push(stem_entry_with_class("entry-a", POS_N, "kuma", Some(ic_a)));
    s_cyc
        .lexicon
        .entries
        .push(stem_entry_with_class("entry-b", POS_N, "pala", Some(ic_b)));
    s_cyc.lexicon.entries.push(deriv_suffix_with_ic(
        "deriv-b-c",
        POS_N,
        POS_N,
        Some(ic_b),
        Some(ic_c),
        "ze",
    ));
    s_cyc.lexicon.entries.push(deriv_suffix_with_ic(
        "null-cyc1",
        POS_N,
        POS_N,
        Some(ic_c),
        Some(ic_d),
        "^0",
    ));
    s_cyc.lexicon.entries.push(deriv_suffix_with_ic(
        "null-cyc2",
        POS_N,
        POS_ADJ,
        Some(ic_d),
        Some(ic_c),
        "^0",
    ));

    let g_cyc = Arc::new(compile_grammar(&s_cyc).unwrap().0);
    let mut s_cyc_off = s_cyc.clone();
    s_cyc_off.lexicon.entries.retain(|e| e.guid != "null-cyc2");
    let g_cyc_off = Arc::new(compile_grammar(&s_cyc_off).unwrap().0);

    assert_sound_pair(
        &g_cyc,
        &g_cyc_off,
        "affix",
        "msa-null-cyc2",
        &["palazeko", "kumako", "palako"],
    );
    assert_eq!(
        screen_query(&g_cyc, "affix", "msa-null-cyc2", false, "palazeko"),
        QueryAnswer::Maybe
    );
    assert_eq!(
        screen_query(&g_cyc, "affix", "msa-null-cyc2", false, "kumako"),
        QueryAnswer::No
    );
}

#[test]
fn realizational_null_rule_and_compounding_head_producing_required_mpr() {
    // Part A: Realizational rule ignores `out_mpr`, and null Realizational rule itself narrows via `resolve_null_rule`.
    let mut s_real = base_snapshot();
    s_real.morphology.parts_of_speech[0].inflection_classes =
        vec![infl_class("ic-a", "A"), infl_class("ic-b", "B")];
    s_real.lexicon.entries.retain(|e| e.guid != "entry-noun");
    s_real.lexicon.entries.push(stem_entry_with_class(
        "entry-a",
        POS_N,
        "kuma",
        Some("ic-a"),
    ));
    s_real.lexicon.entries.push(stem_entry_with_class(
        "entry-b",
        POS_N,
        "pala",
        Some("ic-b"),
    ));
    s_real.lexicon.entries.push(deriv_suffix_with_ic(
        "null-a",
        POS_N,
        POS_ADJ,
        Some("ic-a"),
        None,
        "^0",
    ));

    let mut g_real = compile_grammar(&s_real).unwrap().0;
    let ic_a_bit = g_real
        .mpr_features
        .iter()
        .position(|f| f.xml_id == "ic-a")
        .unwrap();
    let ic_b_bit = g_real
        .mpr_features
        .iter()
        .position(|f| f.xml_id == "ic-b")
        .unwrap();
    let mut req_a = MprSet::EMPTY;
    req_a.insert(MprId(ic_a_bit as u32));
    let mut req_b = MprSet::EMPTY;
    req_b.insert(MprId(ic_b_bit as u32));
    let empty_fs = g_real
        .fs_interner
        .intern(pg_featstruct::FeatureStruct::EMPTY);
    let real_morpheme = MorphemeId(g_real.morphemes.len() as u32);
    g_real.morphemes.push(MorphemeInfo {
        xml_key: "real-null".to_string(),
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
    let real_allo_id = AllomorphId(g_real.allomorph_owners.len() as u32);
    let real_mrule_id = MRuleId(g_real.mrules.len() as u32);
    g_real
        .allomorph_owners
        .push(pg_grammar::model::AllomorphOwner::Affix(real_mrule_id, 0));
    let stem_pat = match &g_real.mrules[0] {
        MorphRuleDef::AffixProcess(a) => a.allomorphs[0].lhs[0].clone(),
        _ => Pattern { nodes: Vec::new() },
    };
    g_real
        .mrules
        .push(MorphRuleDef::Realizational(RealizationalRuleDef {
            morpheme: real_morpheme,
            name: Some("real-null".to_string()),
            blockable: true,
            required_syn_fs: empty_fs,
            real_fs: empty_fs,
            allomorphs: vec![AffixAllomorphDef {
                id: real_allo_id,
                xml_key: "real-null-a".to_string(),
                environments: Vec::new(),
                env_guids: Vec::new(),
                co_occurrence: Vec::new(),
                required_syn_fs: empty_fs,
                vars: VarTable::default(),
                required_mpr: req_b,
                excluded_mpr: MprSet::EMPTY,
                out_mpr: req_a,
                redup_hint: ReduplicationHint::Implicit,
                lhs: vec![stem_pat],
                rhs: vec![OutputAction::Copy(PartRef::Input(0))],
                properties: Vec::new(),
            }],
        }));
    g_real.strata[0].mrules.push(real_mrule_id);
    assert!(is_null_rule(
        &g_real,
        &g_real.mrules[real_mrule_id.0 as usize]
    ));

    let null_a_idx = g_real
        .mrules
        .iter()
        .position(|r| {
            r.morpheme()
                .is_some_and(|m| g_real.morphemes[m.0 as usize].xml_key == "msa-null-a")
        })
        .unwrap() as u32;
    let (_, entering_a, _) = reach_rule_capped(&g_real, null_a_idx, 4096);
    assert!(
        !entering_a.contains(&real_mrule_id.0),
        "Realizational rule must ignore `out_mpr` and not enter `null-a`"
    );
    let (real_entries, real_rules) =
        resolve_null_rule(&g_real, real_mrule_id.0).expect("Realizational null rule narrows");
    let entry_a_idx = g_real
        .entries
        .iter()
        .position(|e| e.source_guid.as_deref() == Some("entry-a"))
        .unwrap() as u32;
    let entry_b_idx = g_real
        .entries
        .iter()
        .position(|e| e.source_guid.as_deref() == Some("entry-b"))
        .unwrap() as u32;
    assert!(real_entries.contains(&entry_b_idx));
    assert!(!real_entries.contains(&entry_a_idx));
    assert!(real_rules.is_empty());

    // Part B: Compounding head rule producing `required_mpr` (`IC-B`).
    let mut s_cmp = base_snapshot();
    s_cmp.morphology.parts_of_speech[0].inflection_classes =
        vec![infl_class("ic-a", "A"), infl_class("ic-b", "B")];
    s_cmp.morphology.parts_of_speech[0].affix_slots[0].optional = true;
    s_cmp.morphology.parts_of_speech[2].affix_slots[0].optional = true;
    s_cmp
        .lexicon
        .entries
        .retain(|e| e.guid != "entry-noun" && e.guid != "deriv-n-v");
    s_cmp.lexicon.entries.push(stem_entry_with_class(
        "entry-a",
        POS_N,
        "kuma",
        Some("ic-a"),
    ));
    s_cmp
        .morphology
        .compound_rules
        .push(CompoundRule::Exocentric {
            guid: "cmp-vv-nb".to_string(),
            name: "VVtoNB".to_string(),
            disabled: false,
            left: CompoundConstituentRequirement {
                part_of_speech: Some(POS_V.to_string()),
                ..CompoundConstituentRequirement::default()
            },
            right: CompoundConstituentRequirement {
                part_of_speech: Some(POS_V.to_string()),
                ..CompoundConstituentRequirement::default()
            },
            to: CompoundOutcome {
                part_of_speech: Some(POS_N.to_string()),
                inflection_class: Some("ic-b".to_string()),
            },
        });
    s_cmp.lexicon.entries.push(deriv_suffix_with_ic(
        "null-b",
        POS_N,
        POS_ADJ,
        Some("ic-b"),
        None,
        "^0",
    ));

    let before_cmp = Arc::new(compile_grammar(&s_cmp).unwrap().0);
    let mut s_cmp_off = s_cmp.clone();
    s_cmp_off.lexicon.entries.retain(|e| e.guid != "null-b");
    let after_cmp = Arc::new(compile_grammar(&s_cmp_off).unwrap().0);

    // `taka+takako` compounds V+V -> N[IC-B], then applies `null-b` (`N[IC-B] -> Adj`), then `-ko`.
    assert_sound_pair(
        &before_cmp,
        &after_cmp,
        "affix",
        "msa-null-b",
        &["taka+takako", "kumako", "palava"],
    );
    assert_eq!(
        screen_query(&before_cmp, "affix", "msa-null-b", false, "taka+takako"),
        QueryAnswer::Maybe
    );
    assert_eq!(
        screen_query(&before_cmp, "affix", "msa-null-b", false, "kumako"),
        QueryAnswer::No
    );
}
