//! Soundness and precision tests for `template`, `slot`, and `category` (`part-of-speech`) queries against HermitCrab and the cascade screen.

use std::sync::Arc;

use pg_cascade::{with_query_screen, BuildMeter, QueryAnswer, QueryCaps, Token};
use pg_grammar::compile::test_support::compile_grammar;
use pg_grammar::model::{FamilyDef, Grammar, LexEntryId};
use pg_parse::{Morpher, ParseOptions};
use pg_snapshot::feature::FeatureSystems;
use pg_snapshot::lexicon::{Allomorph, EntryRef, LexEntry, Lexicon, Msa, RefType, Sense};
use pg_snapshot::morphology::{
    AffixSlot, AffixTemplate, CompoundConstituentRequirement, CompoundOutcome, CompoundRule,
    LexEntryInflType, MorphType, Morphology, PartOfSpeech,
};
use pg_snapshot::phonology::{BoundaryMarker, Phoneme, Phonology};
use pg_snapshot::project::Project;
use pg_snapshot::{Snapshot, WsForm};

use super::super::build_cascade;
use super::super::head_class::restricted_layers;
use super::reach::{pos_bits, reach_target_capped, resolve_templates_capped};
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
