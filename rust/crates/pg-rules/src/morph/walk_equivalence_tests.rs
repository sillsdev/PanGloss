//! The shared allomorph walk against a plain reference loop, on every gate pattern, recorded allomorph and observer state (#1271).

use super::recorded_skip_tests::{load_alpha_grammar, rule, segs, suffix_allomorph};
use super::synthesis_process::AllomorphSite;
use super::transfer::{compile_parts, segs_of};
use super::*;
use crate::cache::RuleCache;
use crate::trail::Trail;
use pg_grammar_model::model::{
    AffixProcessRuleDef, AllomorphOwner, MorphemeId, MprSet, RealizationalRuleDef, TableId,
};

type Answer = Vec<(Vec<u32>, Vec<AllomorphId>)>;

fn answer(out: &[Word]) -> Answer {
    out.iter()
        .map(|w| {
            (
                w.shape.interior().map(|(_, _, cd, _)| cd).collect(),
                w.morphs.iter().map(|m| m.allomorph).collect(),
            )
        })
        .collect()
}

/// The pre-walk semantics written out flat: every allomorph up to the recorded one, MPR gate, first match, emit if recorded, break unless free-fluctuating or constrained.
fn reference(g: &Grammar, word: &Word, rule: &AffixProcessRuleDef) -> Answer {
    let table = TableId(0);
    let (segs, node_of) = segs_of(g, table, &word.shape, true);
    let recorded = word.current_recorded_allomorph();
    let last = recorded.and_then(|id| rule.allomorphs.iter().position(|a| a.id == id));
    let mut out = Vec::new();
    let mut applied: Vec<u16> = Vec::new();
    for (i, allo) in rule.allomorphs.iter().enumerate() {
        if last.is_some_and(|l| i > l) {
            break;
        }
        if mpr_gate_reason(g, &allo.required_mpr, &allo.excluded_mpr, &word.mpr, None).is_some() {
            continue;
        }
        let (fst, names) = compile_parts(g, table, &allo.lhs, "p", true).expect("compiles");
        let new_syn = pg_featstruct::FeatureStruct::EMPTY;
        let site = AllomorphSite {
            g,
            table,
            word,
            morpheme: rule.morpheme,
            obligatory: &rule.obligatory_features,
            partial: (!g.affix_rule_is_clitic(rule)).then_some(rule.is_partial()),
            apply_out_mpr: true,
            segs: &segs,
            node_of: &node_of,
            new_syn: &new_syn,
        };
        let Some(w) = site.synth(allo, &fst, &names, &applied) else {
            continue;
        };
        if recorded.is_none_or(|id| id == allo.id) {
            out.push(w);
        }
        applied.push(i as u16);
        let next_free = (i + 1..rule.allomorphs.len())
            .any(|j| synthesis_affix::affix_free_fluctuates(g, &rule.allomorphs, i, j));
        if !next_free && allo.environments.is_empty() {
            break;
        }
    }
    answer(&out)
}

#[test]
fn walk_matches_the_flat_loop_for_every_gate_pattern_recorded_allomorph_and_observer() {
    let mut cases = 0;
    for mask in 0..8u32 {
        let gated: Vec<bool> = (0..3).map(|i| mask & (1 << i) != 0).collect();
        for stem_mpr in [0u64, 1] {
            for recorded in [None, Some(0u32), Some(1), Some(2), Some(999)] {
                for observed in [false, true] {
                    let mut g = load_alpha_grammar();
                    let allomorphs: Vec<_> = gated
                        .iter()
                        .enumerate()
                        .map(|(i, &req)| suffix_allomorph(&g, i as u32, "n", req))
                        .collect();
                    g.allomorph_owners
                        .extend((0..3).map(|i| AllomorphOwner::Affix(MRuleId(0), i as u16)));
                    g.mrules.push(rule(allomorphs));
                    let g = &g;
                    let r = &g.mrules[0];
                    let MorphRuleDef::AffixProcess(def) = r else {
                        unreachable!()
                    };
                    let mut stem = segs(g, "ata");
                    stem.mpr = MprSet::from_bits(stem_mpr);
                    stem.set_collect_partials(observed);
                    stem.trail = Trail::from_slots([(Some(MRuleId(0)), recorded.map(AllomorphId))]);
                    stem.mrule_app_index = 0;
                    let want = reference(g, &stem, def);
                    let uncached = answer(&synthesize(g, &stem, r));
                    let cache = RuleCache::build(g);
                    let cached = answer(&synthesize_cached(g, MRuleId(0), &stem, r, &cache));
                    let label = format!(
                        "{gated:?} mpr {stem_mpr} recorded {recorded:?} observed {observed}"
                    );
                    assert_eq!(uncached, want, "uncached: {label}");
                    assert_eq!(cached, want, "cached: {label}");
                    cases += 1;
                }
            }
        }
    }
    assert_eq!(cases, 160);
}

/// The realizational loop written flat: every allomorph, MPR gate, first match, always emit, break unless free-fluctuating or constrained. It never reads the trail.
fn reference_realizational(g: &Grammar, word: &Word, rule: &RealizationalRuleDef) -> Answer {
    let table = TableId(0);
    let (segs, node_of) = segs_of(g, table, &word.shape, true);
    let new_syn = pg_featstruct::FeatureStruct::EMPTY;
    let mut out = Vec::new();
    let mut applied: Vec<u16> = Vec::new();
    for (i, allo) in rule.allomorphs.iter().enumerate() {
        if mpr_gate_reason(g, &allo.required_mpr, &allo.excluded_mpr, &word.mpr, None).is_some() {
            continue;
        }
        let (fst, names) = compile_parts(g, table, &allo.lhs, "p", true).expect("compiles");
        let site = AllomorphSite {
            g,
            table,
            word,
            morpheme: rule.morpheme,
            obligatory: &[],
            partial: None,
            apply_out_mpr: false,
            segs: &segs,
            node_of: &node_of,
            new_syn: &new_syn,
        };
        let Some(w) = site.synth(allo, &fst, &names, &applied) else {
            continue;
        };
        out.push(w);
        applied.push(i as u16);
        let next_free = (i + 1..rule.allomorphs.len())
            .any(|j| synthesis_affix::affix_free_fluctuates(g, &rule.allomorphs, i, j));
        if !next_free && allo.environments.is_empty() {
            break;
        }
    }
    answer(&out)
}

#[test]
fn realizational_walk_matches_the_flat_loop_for_every_gate_pattern_and_a_recorded_allomorph() {
    let mut cases = 0;
    for mask in 0..8u32 {
        let gated: Vec<bool> = (0..3).map(|i| mask & (1 << i) != 0).collect();
        for stem_mpr in [0u64, 1] {
            // The trail's recorded allomorph must change nothing: this mode never reads it.
            for recorded in [None, Some(1u32), Some(999)] {
                let mut g = load_alpha_grammar();
                let allomorphs: Vec<_> = gated
                    .iter()
                    .enumerate()
                    .map(|(i, &req)| suffix_allomorph(&g, i as u32, "n", req))
                    .collect();
                g.allomorph_owners
                    .extend((0..3).map(|i| AllomorphOwner::Affix(MRuleId(0), i as u16)));
                g.mrules
                    .push(MorphRuleDef::Realizational(RealizationalRuleDef {
                        morpheme: MorphemeId(200),
                        name: None,
                        blockable: false,
                        required_syn_fs: pg_featstruct::FsId(0),
                        real_fs: pg_featstruct::FsId(0),
                        allomorphs,
                    }));
                let g = &g;
                let r = &g.mrules[0];
                let MorphRuleDef::Realizational(def) = r else {
                    unreachable!()
                };
                let mut stem = segs(g, "ata");
                stem.mpr = MprSet::from_bits(stem_mpr);
                stem.trail = Trail::from_slots([(Some(MRuleId(0)), recorded.map(AllomorphId))]);
                stem.mrule_app_index = 0;
                let want = reference_realizational(g, &stem, def);
                let cache = RuleCache::build(g);
                let label = format!("{gated:?} mpr {stem_mpr} recorded {recorded:?}");
                assert_eq!(answer(&synthesize(g, &stem, r)), want, "uncached: {label}");
                assert_eq!(
                    answer(&synthesize_cached(g, MRuleId(0), &stem, r, &cache)),
                    want,
                    "cached: {label}"
                );
                cases += 1;
            }
        }
    }
    assert_eq!(cases, 48);
}

fn compound_pattern(g: &Grammar, whole: bool) -> Vec<pg_grammar_model::model::Pattern> {
    use pg_grammar_model::model::{NatClassId, Pattern, PatternNode, SimpleContext};
    let nat_class = NatClassId(
        g.natural_classes
            .iter()
            .position(|nc| nc.xml_id == "ncAll")
            .expect("class") as u32,
    );
    let context = PatternNode::Context(SimpleContext {
        nat_class,
        vars: vec![],
    });
    let node = if whole {
        PatternNode::Quantifier {
            min: 1,
            max: None,
            children: vec![context],
        }
    } else {
        // One segment, anchored at both ends: never matches a longer member.
        context
    };
    vec![Pattern { nodes: vec![node] }]
}

/// The compound loop written flat: first subrule whose MPR gate is open and whose head and non-head patterns both match, then stop.
fn reference_compound(
    g: &Grammar,
    head: &Word,
    nh: &Word,
    rule: &pg_grammar_model::model::CompoundingRuleDef,
) -> Answer {
    let table = TableId(0);
    let (head_segs, head_node_of) = segs_of(g, table, &head.shape, true);
    let (nh_segs, nh_node_of) = segs_of(g, table, &nh.shape, true);
    let new_syn =
        analysis_syntactic::synth_syn_fs(g, rule.head_required_syn_fs, rule.out_syn_fs, head)
            .expect("unifies");
    for sr in &rule.subrules {
        if mpr_gate_reason(g, &sr.required_mpr, &sr.excluded_mpr, &head.mpr, None).is_some() {
            continue;
        }
        let (hf, hn) = compile_parts(g, table, &sr.head_lhs, "h", true).expect("compiles");
        let (nf, nn) = compile_parts(g, table, &sr.non_head_lhs, "n", true).expect("compiles");
        if let Ok(w) = synthesis_compound::synth_compound_subrule(
            g,
            table,
            head,
            nh,
            rule,
            sr,
            (&head_segs, &head_node_of),
            (&nh_segs, &nh_node_of),
            &new_syn,
            (&hf, &hn),
            (&nf, &nn),
        ) {
            return answer(&[w]);
        }
    }
    Vec::new()
}

#[test]
fn compound_walk_matches_the_flat_loop_for_every_gate_and_pattern_mask() {
    use pg_grammar_model::model::{
        CompoundingRuleDef, CompoundingSubruleDef, OutputAction, PartRef, VarTable,
    };
    let mut cases = 0;
    for gate_mask in 0..8u32 {
        for match_mask in 0..8u32 {
            for stem_mpr in [0u64, 1] {
                let mut g = load_alpha_grammar();
                let subrules = (0..3)
                    .map(|i| CompoundingSubruleDef {
                        vars: VarTable::default(),
                        required_mpr: if gate_mask & (1 << i) != 0 {
                            MprSet::from_bits(1)
                        } else {
                            MprSet::EMPTY
                        },
                        excluded_mpr: MprSet::EMPTY,
                        out_mpr: MprSet::EMPTY,
                        head_lhs: compound_pattern(&g, match_mask & (1 << i) != 0),
                        non_head_lhs: compound_pattern(&g, true),
                        rhs: vec![
                            OutputAction::Copy(PartRef::Head(0)),
                            OutputAction::Copy(PartRef::NonHead(0)),
                        ],
                    })
                    .collect();
                g.mrules.push(MorphRuleDef::Compounding(CompoundingRuleDef {
                    xml_id: "c".into(),
                    source_guid: None,
                    name: None,
                    blockable: false,
                    max_apps: 1,
                    inflect_before_compounding: false,
                    derive_before_compounding: false,
                    require_affixed_non_head: false,
                    head_required_syn_fs: pg_featstruct::FsId(0),
                    non_head_required_syn_fs: pg_featstruct::FsId(0),
                    out_syn_fs: pg_featstruct::FsId(0),
                    head_prod_restrictions_mpr: MprSet::EMPTY,
                    non_head_prod_restrictions_mpr: MprSet::EMPTY,
                    output_prod_restrictions_mpr: MprSet::EMPTY,
                    obligatory_features: vec![],
                    subrules,
                }));
                let g = &g;
                let r = &g.mrules[0];
                let MorphRuleDef::Compounding(def) = r else {
                    unreachable!()
                };
                let mut head = segs(g, "ata");
                head.mpr = MprSet::from_bits(stem_mpr);
                head.non_head_unapplied(segs(g, "nt"));
                let nh = head.current_non_head().cloned().expect("member");
                let want = reference_compound(g, &head, &nh, def);
                let cache = RuleCache::build(g);
                let label =
                    format!("gates {gate_mask:03b} matches {match_mask:03b} mpr {stem_mpr}");
                assert_eq!(answer(&synthesize(g, &head, r)), want, "uncached: {label}");
                assert_eq!(
                    answer(&synthesize_cached(g, MRuleId(0), &head, r, &cache)),
                    want,
                    "cached: {label}"
                );
                cases += 1;
            }
        }
    }
    assert_eq!(cases, 128);
}

/// The uncached twin takes the recorded-allomorph exit exactly as the cached path does: the same answer, no FST run when it fires, and the exit off for an observed word.
#[test]
fn uncached_affix_takes_the_recorded_allomorph_exit_and_stays_off_for_observed_words() {
    use super::synthesis_affix::recorded_skip_probe as probe;
    let mut g = load_alpha_grammar();
    let allomorphs: Vec<_> = [false, false, true]
        .iter()
        .enumerate()
        .map(|(i, &req)| suffix_allomorph(&g, i as u32, "n", req))
        .collect();
    g.allomorph_owners
        .extend((0..3).map(|i| AllomorphOwner::Affix(MRuleId(0), i as u16)));
    g.mrules.push(rule(allomorphs));
    let g = &g;
    let r = &g.mrules[0];
    let cache = RuleCache::build(g);
    let mut stem = segs(g, "ata");
    // The recorded allomorph 2 needs MPR bit 0, which the stem lacks.
    stem.trail = Trail::from_slots([(Some(MRuleId(0)), Some(AllomorphId(2)))]);
    stem.mrule_app_index = 0;
    for observed in [false, true] {
        stem.set_collect_partials(observed);
        probe::take();
        let uncached = answer(&synthesize(g, &stem, r));
        let (skipped, fst_runs) = probe::take();
        let cached = answer(&synthesize_cached(g, MRuleId(0), &stem, r, &cache));
        probe::take();
        assert_eq!(uncached, cached, "observed {observed}");
        assert!(
            uncached.is_empty(),
            "the gated recorded allomorph yields nothing"
        );
        if observed {
            assert_eq!(skipped, 0, "an observed word keeps the exit off");
            assert!(
                fst_runs > 0,
                "the earlier allomorphs still run for the observer"
            );
        } else {
            assert_eq!(
                (skipped, fst_runs),
                (1, 0),
                "the exit fires before any FST run"
            );
        }
    }
}
