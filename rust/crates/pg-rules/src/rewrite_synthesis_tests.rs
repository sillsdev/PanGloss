use crate::bridge::{pattern_var_occurrences, AgreementNode, VarOccur};
use crate::rewrite::agreement::{
    apply_variable_bindings, bind_or_check, resolve_bindings, synthesis_constraint_matches,
    walk_binding_environment, BindingTask, Bindings,
};
use crate::rewrite::analysis::analyze;
use crate::rewrite::deletion::{Ends, Pass, StarSets};
use crate::rewrite::env::{env_input, EnvFst};
use crate::rewrite::mut_shape::{full_mask, segment_full_markers, MutShape};
use crate::rewrite::prule_cache::{probe_apply_rule_cached, ProbeOutcome};
use crate::rewrite::synthesis::{
    synthesize, synthesize_with_mpr_cached_stats, synthesize_with_mpr_cached_traced,
    synthesize_with_mpr_traced,
};
use crate::word::Word;
use pg_featstruct::FeatureStruct;
use pg_fst::{Direction, Segment};
use pg_grammar_model::model::{Grammar, MprSet, PRuleId, Pattern, RewriteRuleDef, StratumId};
use pg_shape::{NodeKind, Shape};

const PLAIN: Pass = Pass::Analysis(StarSets::OFF);

/// Use the grammar-resident rule's compiled matchers.
fn synthesize_with_mpr_cached(
    g: &Grammar,
    pid: PRuleId,
    rule: &RewriteRuleDef,
    input: &Shape,
    syn_fs: &FeatureStruct,
    mpr: &MprSet,
    cache: &crate::cache::RuleCache,
) -> Vec<Shape> {
    synthesize_with_mpr_cached_stats(g, pid, rule, input, syn_fs, mpr, cache, None)
        .map(|rewritten| rewritten.shape)
        .into_iter()
        .collect()
}

#[test]
fn ambiguous_intermediate_context_uses_subsumption_in_synthesis_and_unification_in_analysis() {
    use pg_grammar_model::model::{Dir, PhonRuleDef};
    let xml =
        pg_conformance_fixtures::require_fixture("edge-cases", "permissive-intermediate-class")
            .load_grammar_xml();
    for dir in [Dir::LeftToRight, Dir::RightToLeft] {
        let mut g = pg_grammar::load(&xml).unwrap();
        for rule in &mut g.prules {
            if let PhonRuleDef::Rewrite(rule) = rule {
                rule.dir = dir;
            }
        }
        let PhonRuleDef::Rewrite(make_ambiguous) = &g.prules[0] else {
            panic!("rewrite")
        };
        let PhonRuleDef::Rewrite(flank) = &g.prules[1] else {
            panic!("rewrite")
        };
        let PhonRuleDef::Rewrite(other_flank) = &g.prules[2] else {
            panic!("rewrite")
        };
        let table = &g.char_tables[0];
        let input = crate::shape_feat::segment_with_features(&g, table, "aua").unwrap();
        let ambiguous = synthesize(&g, make_ambiguous, &input).pop().unwrap();
        assert!(
            synthesize(&g, flank, &ambiguous).is_empty(),
            "{dir:?}: [y|u] is not wholly front"
        );
        assert!(
            synthesize(&g, other_flank, &ambiguous).is_empty(),
            "{dir:?}: [y|u] is not wholly back"
        );
        assert!(
            synthesize(&g, make_ambiguous, &ambiguous).is_empty(),
            "{dir:?}: [y|u] is not wholly u"
        );

        for (rule, word, expected) in [(flank, "aya", "iya"), (other_flank, "aua", "auy")] {
            let input = crate::shape_feat::segment_with_features(&g, table, word).unwrap();
            let expected = crate::shape_feat::segment_with_features(&g, table, expected).unwrap();
            let actual = synthesize(&g, rule, &input);
            assert_eq!(actual.len(), 1, "{dir:?} {word}");
            for pos in 0..expected.len() {
                assert_eq!(
                    &actual[0].node_lanes(pos)[..g.phon_features.len()],
                    &expected.node_lanes(pos)[..g.phon_features.len()],
                    "{dir:?} {word} position {pos}"
                );
            }
        }

        let surface = crate::shape_feat::segment_with_features(&g, table, "iua").unwrap();
        let ambiguous_surface = synthesize(&g, make_ambiguous, &surface).pop().unwrap();
        let analyzed = analyze(&g, flank, &ambiguous_surface, None);
        assert_eq!(analyzed.len(), 1, "{dir:?}: [y|u] unifies with front");
        let first = (0..analyzed[0].len())
            .find(|&i| analyzed[0].kind(i) == NodeKind::Segment)
            .unwrap();
        let i = table.lookup_nfd("i").unwrap();
        let a = table.lookup_nfd("a").unwrap();
        for f in 0..g.phon_features.len() {
            let expected = table.get(i).feature_lanes()[f] | table.get(a).feature_lanes()[f];
            assert_eq!(
                analyzed[0].node_lanes(first)[f],
                expected,
                "{dir:?} feature {f}"
            );
        }
        let surface = crate::shape_feat::segment_with_features(&g, table, "auy").unwrap();
        let ambiguous_surface = synthesize(&g, make_ambiguous, &surface).pop().unwrap();
        let analyzed = analyze(&g, other_flank, &ambiguous_surface, None);
        assert_eq!(analyzed.len(), 1, "{dir:?}: [y|u] unifies with back");
        let last = (0..analyzed[0].len())
            .rev()
            .find(|&i| analyzed[0].kind(i) == NodeKind::Segment)
            .unwrap();
        let y = table.lookup_nfd("y").unwrap();
        for f in 0..g.phon_features.len() {
            let expected = table.get(y).feature_lanes()[f] | table.get(a).feature_lanes()[f];
            assert_eq!(
                analyzed[0].node_lanes(last)[f],
                expected,
                "{dir:?} feature {f}"
            );
        }
    }
}

#[test]
fn probing_a_mixed_rule_keeps_deleted_nodes_and_matches_synthesis() {
    let xml = pg_conformance_fixtures::require_fixture("edge-cases", "cross-subrule-feeding")
        .load_grammar_xml();
    let mut g = pg_grammar::load(&xml).unwrap();
    let pid = PRuleId(0);
    let pg_grammar_model::model::PhonRuleDef::Rewrite(rule) = &mut g.prules[0] else {
        panic!("rewrite rule")
    };
    rule.subrules[0].rhs = Pattern::default();
    let cache = crate::cache::RuleCache::build(&g);
    let pg_grammar_model::model::PhonRuleDef::Rewrite(rule) = &g.prules[0] else {
        panic!("rewrite rule")
    };
    let input = crate::shape_feat::segment_with_features(&g, &g.char_tables[0], "uuu").unwrap();
    let expected = synthesize(&g, rule, &input).pop().unwrap();
    let mut ms = MutShape::for_rewrite(&g, &g.char_tables[0], &input);
    assert!(matches!(
        probe_apply_rule_cached(
            &g,
            pid,
            rule,
            &mut ms,
            &cache,
            &FeatureStruct::EMPTY,
            &MprSet::EMPTY
        ),
        ProbeOutcome::Applied
    ));
    assert_eq!(ms.nodes.iter().filter(|n| n.deleted).count(), 1);
    let actual = ms.to_shape();
    assert_eq!(actual.len(), expected.len());
    for i in 0..actual.len() {
        assert_eq!(actual.kind(i), expected.kind(i));
        assert_eq!(actual.node_lanes(i), expected.node_lanes(i));
    }
}

/// A three-node simultaneous feature focus pairs its output with the nodes it matched, not with every node of the span (sillsdev/machine#691, PanGloss#1245): a probe-deleted `x` inside the span takes no output.
#[test]
fn probing_a_three_node_feature_focus_skips_a_deleted_node_inside_its_span() {
    let xml = pg_conformance_fixtures::require_fixture(
        "edge-cases",
        "simultaneous-rule-deleted-node-shift",
    )
    .load_grammar_xml();
    let g = pg_grammar::load(&xml).unwrap();
    let cache = crate::cache::RuleCache::build(&g);
    let table = &g.char_tables[0];
    let rewrite = |index: usize| {
        let pg_grammar_model::model::PhonRuleDef::Rewrite(rule) = &g.prules[index] else {
            panic!("rewrite rule")
        };
        rule
    };
    let plain = crate::shape_feat::segment_with_features(&g, table, "ppp").unwrap();
    let expected = synthesize(&g, rewrite(1), &plain).pop().unwrap();
    for root in ["ppxp", "pxpp"] {
        let input = crate::shape_feat::segment_with_features(&g, table, root).unwrap();
        let mut ms = MutShape::for_rewrite(&g, table, &input);
        for index in 0..2 {
            assert!(matches!(
                probe_apply_rule_cached(
                    &g,
                    PRuleId(index as u32),
                    rewrite(index),
                    &mut ms,
                    &cache,
                    &FeatureStruct::EMPTY,
                    &MprSet::EMPTY
                ),
                ProbeOutcome::Applied
            ));
        }
        assert_eq!(ms.nodes.iter().filter(|n| n.deleted).count(), 1, "{root}");
        let live: Vec<_> = ms.nodes.iter().filter(|n| !n.deleted).collect();
        let width = g.phon_features.len();
        let interior: Vec<_> = (0..expected.len())
            .filter(|&i| expected.kind(i) == NodeKind::Segment)
            .collect();
        let live: Vec<_> = live
            .into_iter()
            .filter(|n| n.kind == NodeKind::Segment)
            .collect();
        assert_eq!(live.len(), interior.len(), "{root}");
        for (node, &i) in live.iter().zip(&interior) {
            assert_eq!(
                node.lanes[..width],
                expected.node_lanes(i)[..width],
                "{root} position {i}"
            );
        }
    }
}

#[test]
fn feeding_uses_the_same_result_for_plain_cached_and_traced_synthesis() {
    use crate::trace::{TraceSink, TreeTraceSink};
    let xml = pg_conformance_fixtures::require_fixture("edge-cases", "cross-subrule-feeding")
        .load_grammar_xml();
    let g = pg_grammar::load(&xml).unwrap();
    let pid = PRuleId(0);
    let pg_grammar_model::model::PhonRuleDef::Rewrite(rule) = &g.prules[0] else {
        panic!("rewrite rule")
    };
    let input = crate::shape_feat::segment_with_features(&g, &g.char_tables[0], "uuu").unwrap();
    let cache = crate::cache::RuleCache::build(&g);
    let plain = synthesize(&g, rule, &input);
    let cached = synthesize_with_mpr_cached(
        &g,
        pid,
        rule,
        &input,
        &FeatureStruct::EMPTY,
        &MprSet::EMPTY,
        &cache,
    );
    let sink = TreeTraceSink::new();
    let parent = sink.generate_words();
    let traced = synthesize_with_mpr_traced(
        &g,
        pid,
        rule,
        &input,
        &FeatureStruct::EMPTY,
        &MprSet::EMPTY,
        &sink,
        parent,
    );
    let word = Word::new(input, StratumId(0));
    let cached_traced =
        synthesize_with_mpr_cached_traced(&g, pid, rule, &word, &cache, &sink, parent);
    assert_eq!(plain.len(), 1);
    assert_eq!(plain, cached);
    assert_eq!(plain, traced);
    assert_eq!(plain, cached_traced);
}

#[test]
fn rtl_epenthesis_resumes_before_the_inserted_sequence_in_every_route() {
    use crate::trace::{TraceSink, TreeTraceSink};
    let xml =
        pg_conformance_fixtures::require_fixture("edge-cases", "rtl-epenthesis-cursor-after-apply")
            .load_grammar_xml();
    // The final case makes both internal gaps eligible, so skipping one changes the output.
    for (width, internal_feed, expected) in
        [(1, false, "uyu"), (3, false, "uyyyu"), (3, true, "uyiyiyu")]
    {
        let mut g = pg_grammar::load(&xml).unwrap();
        let pg_grammar_model::model::PhonRuleDef::Rewrite(rule) = &mut g.prules[0] else {
            panic!("rewrite rule")
        };
        if internal_feed {
            rule.subrules[0].right_env = rule.subrules[0].left_env.clone();
        }
        let rhs = &mut rule.subrules[1].rhs.nodes;
        rhs.extend(std::iter::repeat_n(rhs[0].clone(), width - 1));
        let cache = crate::cache::RuleCache::build(&g);
        let pg_grammar_model::model::PhonRuleDef::Rewrite(rule) = &g.prules[0] else {
            panic!("rewrite rule")
        };
        let input = crate::shape_feat::segment_with_features(&g, &g.char_tables[0], "uu").unwrap();
        let expected =
            crate::shape_feat::segment_with_features(&g, &g.char_tables[0], expected).unwrap();
        let sink = TreeTraceSink::new();
        let parent = sink.generate_words();
        let word = Word::new(input.clone(), StratumId(0));
        let routes = [
            synthesize(&g, rule, &input),
            synthesize_with_mpr_cached(
                &g,
                PRuleId(0),
                rule,
                &input,
                &FeatureStruct::EMPTY,
                &MprSet::EMPTY,
                &cache,
            ),
            synthesize_with_mpr_traced(
                &g,
                PRuleId(0),
                rule,
                &input,
                &FeatureStruct::EMPTY,
                &MprSet::EMPTY,
                &sink,
                parent,
            ),
            synthesize_with_mpr_cached_traced(&g, PRuleId(0), rule, &word, &cache, &sink, parent),
        ];
        for (route, result) in routes.iter().enumerate() {
            assert_eq!(result.len(), 1, "width {width}, route {route}");
            let actual = &result[0];
            assert_eq!(actual.len(), expected.len(), "width {width}, route {route}");
            for i in 0..actual.len() {
                assert_eq!(
                    actual.kind(i),
                    expected.kind(i),
                    "width {width}, route {route}"
                );
                assert_eq!(
                    &actual.node_lanes(i)[..g.phon_features.len()],
                    &expected.node_lanes(i)[..g.phon_features.len()],
                    "width {width}, route {route}"
                );
            }
        }
    }
}

#[test]
fn generated_full_intermediate_remains_present_between_rules_in_both_directions() {
    use pg_grammar_model::model::{Dir, PhonRuleDef};
    let xml = pg_conformance_fixtures::require_fixture("edge-cases", "generated-full-intermediate")
        .load_grammar_xml();
    for dir in [Dir::LeftToRight, Dir::RightToLeft] {
        let mut g = pg_grammar::load(&xml).unwrap();
        for rule in &mut g.prules {
            if let PhonRuleDef::Rewrite(rule) = rule {
                rule.dir = dir;
            }
        }
        let PhonRuleDef::Rewrite(merge) = &g.prules[0] else {
            panic!("rewrite")
        };
        let PhonRuleDef::Rewrite(front) = &g.prules[1] else {
            panic!("rewrite")
        };
        let PhonRuleDef::Rewrite(back) = &g.prules[2] else {
            panic!("rewrite")
        };
        let table = &g.char_tables[0];
        let input = crate::shape_feat::segment_with_features(&g, table, "auua").unwrap();
        let middle = synthesize(&g, merge, &input).pop().unwrap();
        assert_eq!(middle.generated_full_features(2).count(), 2, "{dir:?}");
        assert!(synthesize(&g, front, &middle).is_empty(), "{dir:?} front");
        assert!(synthesize(&g, back, &middle).is_empty(), "{dir:?} back");
        let input = crate::shape_feat::segment_with_features(&g, table, "iuua").unwrap();
        let middle = synthesize(&g, merge, &input).pop().unwrap();
        assert!(
            !analyze(&g, front, &middle, None).is_empty(),
            "{dir:?} analysis unifies"
        );
    }
}

#[test]
fn bound_alpha_subsumes_in_synthesis_and_overlaps_in_analysis_in_both_walks() {
    let xml =
        pg_conformance_fixtures::require_fixture("edge-cases", "intermediate-alpha-subsumption")
            .load_grammar_xml();
    let g = pg_grammar::load(&xml).unwrap();
    let feature = 0;
    let plus = VarOccur {
        feature,
        var: 0,
        plus: true,
    };
    let minus = VarOccur {
        feature,
        var: 0,
        plus: false,
    };
    let table = &g.char_tables[0];
    let a = table.get(table.lookup_nfd("a").unwrap()).feature_lanes()[feature];
    let y = table.get(table.lookup_nfd("y").unwrap()).feature_lanes()[feature];
    let ambiguous = a | y;
    for occ in [&plus, &minus] {
        let mut binding = Bindings::default();
        assert!(bind_or_check(
            &g,
            &mut binding,
            occ,
            a,
            Pass::Synthesis,
            false
        ));
        assert!(!bind_or_check(
            &g,
            &mut binding.clone(),
            occ,
            ambiguous,
            Pass::Synthesis,
            false
        ));
        assert!(bind_or_check(
            &g,
            &mut binding.clone(),
            occ,
            ambiguous,
            PLAIN,
            false
        ));
        let mut lanes: Vec<_> = (0..pg_grammar_model::membership::width(&g.phon_features))
            .map(|f| full_mask(&g, f))
            .collect();
        lanes[feature] = ambiguous;
        let segment = Segment::new(lanes);
        let constraint = AgreementNode::Constraint {
            lanes: vec![],
            vars: vec![occ.clone()],
        };
        for reverse in [false, true] {
            for (pass, expected) in [(Pass::Synthesis, false), (PLAIN, true)] {
                let result = walk_binding_environment(
                    &g,
                    &[&segment],
                    reverse,
                    false,
                    1,
                    pass,
                    vec![BindingTask::Node(&constraint)],
                    0,
                    binding.clone(),
                    &mut Some,
                );
                assert_eq!(
                    result.is_some(),
                    expected,
                    "reverse={reverse} pass={pass:?}"
                );
            }
        }
    }
}

#[test]
fn target_alpha_bindings_follow_the_match_direction() {
    use pg_grammar_model::model::PhonRuleDef;
    let xml = pg_conformance_fixtures::require_fixture("edge-cases", "intermediate-alpha-target")
        .load_grammar_xml();
    let g = pg_grammar::load(&xml).unwrap();
    let PhonRuleDef::Rewrite(make_ambiguous) = &g.prules[0] else {
        panic!("rewrite")
    };
    let PhonRuleDef::Rewrite(target) = &g.prules[1] else {
        panic!("rewrite")
    };
    let table = &g.char_tables[0];
    let input = crate::shape_feat::segment_with_features(&g, table, "aua").unwrap();
    let intermediate = synthesize(&g, make_ambiguous, &input).pop().unwrap();
    let ms = MutShape::for_rewrite(&g, table, &intermediate);
    let (segs, node_of) = ms.segs(true);
    let vars = pattern_var_occurrences(&target.lhs);
    let nodes = &node_of[..2];
    let bindings = |reverse| {
        resolve_bindings(
            &g,
            &ms,
            &node_of,
            nodes,
            &segs,
            Ends::whole(0, 2),
            &vars,
            &None,
            &None,
            &None,
            &None,
            Pass::Synthesis,
            reverse,
        )
    };
    assert!(
        bindings(false).is_none(),
        "singleton binding cannot subsume the ambiguous node"
    );
    assert!(
        bindings(true).is_some(),
        "ambiguous binding subsumes the singleton node"
    );
}

#[test]
fn alpha_output_keeps_absent_and_generated_full_values_distinct() {
    let xml =
        pg_conformance_fixtures::require_fixture("edge-cases", "intermediate-alpha-subsumption")
            .load_grammar_xml();
    let g = pg_grammar::load(&xml).unwrap();
    let table = &g.char_tables[0];
    let shape = crate::shape_feat::segment_with_features(&g, table, "a").unwrap();
    let ms = MutShape::for_rewrite(&g, table, &shape);
    let occ = VarOccur {
        feature: 0,
        var: 0,
        plus: true,
    };
    let mask = full_mask(&g, occ.feature);
    let narrow = table.get(table.lookup_nfd("a").unwrap()).feature_lanes()[occ.feature];
    let mut wanted = vec![u64::MAX; ms.w];
    wanted[occ.feature] = narrow;
    for (absent, expected_match) in [(true, true), (false, false)] {
        let mut bindings = Bindings::default();
        assert!(bind_or_check(
            &g,
            &mut bindings,
            &occ,
            mask,
            Pass::Synthesis,
            absent
        ));
        let mut node = ms.nodes[1].clone();
        apply_variable_bindings(
            &g,
            &mut node,
            std::slice::from_ref(&occ),
            &bindings,
            Pass::Synthesis,
        );
        let segment =
            Segment::new(node.lanes.clone()).with_explicit_full(segment_full_markers(&node));
        assert_eq!(
            synthesis_constraint_matches(&g, &segment, &wanted),
            expected_match
        );
    }
}

fn env_with_defaults(defaults: Vec<(usize, u64, u64)>) -> EnvFst {
    EnvFst {
        fst: pg_fst::CompileInput::new(Vec::new()).compile_with_direction(Direction::LeftToRight),
        anchor_start: false,
        anchor_end: false,
        only_anchor: false,
        node_vars: Vec::new(),
        group_names: Vec::new(),
        agreement: None,
        binding_nodes: None,
        unbound_nodes: Vec::new(),
        defaults,
        absent_sentinels: Vec::new(),
        containment: Vec::new(),
        synthesis: false,
    }
}

/// `env_input` borrows the caller's segments when the environment has no `UseDefaults` features, and otherwise returns an owned copy where a lane equal to its feature's full mask becomes the default unless the segment authored it explicitly; the caller's segments are never touched.
#[test]
fn env_input_borrows_without_defaults_and_copies_with_them() {
    let segs = vec![
        Segment::new(vec![0b11, 0b1]),
        Segment::new(vec![0b01, 0b1]),
        {
            let mut s = Segment::new(vec![0b11, 0b1]);
            s.explicit_full = vec![0];
            s
        },
    ];

    let plain = env_with_defaults(Vec::new());
    let borrowed = env_input(&plain, &segs);
    assert!(matches!(borrowed, std::borrow::Cow::Borrowed(_)));
    assert!(std::ptr::eq(borrowed.as_ptr(), segs.as_ptr()), "no copy");

    let with_defaults = env_with_defaults(vec![(0, 0b11, 0b10)]);
    let owned = env_input(&with_defaults, &segs);
    assert!(matches!(owned, std::borrow::Cow::Owned(_)));
    assert_eq!(
        owned[0].lanes.as_slice(),
        &[0b10, 0b1],
        "full mask defaulted"
    );
    assert_eq!(
        owned[1].lanes.as_slice(),
        &[0b01, 0b1],
        "not the full mask: kept"
    );
    assert_eq!(
        owned[2].lanes.as_slice(),
        &[0b11, 0b1],
        "explicit full: kept"
    );
    assert_eq!(
        segs[0].lanes.as_slice(),
        &[0b11, 0b1],
        "caller's segments untouched"
    );
}

/// An allomorph environment's `env_input` gives a segment lacking a feature the sentinel bit outside the feature's mask, so a pinned value no longer unifies with it, while an authored full value and an unpinned arc are unaffected.
#[test]
fn env_input_marks_absent_features_for_allomorph_environments() {
    let mut env = env_with_defaults(Vec::new());
    env.absent_sentinels = vec![(0, 0b11, 0b100)];
    let mut authored = Segment::new(vec![0b11, 0b1]);
    authored.explicit_full = vec![0];
    let segs = vec![
        Segment::new(vec![0b11, 0b1]),
        Segment::new(vec![0b01, 0b1]),
        authored,
    ];
    let input = env_input(&env, &segs);
    assert_eq!(input[0].lanes.as_slice(), &[0b100, 0b1], "absent: sentinel");
    assert_eq!(input[1].lanes.as_slice(), &[0b01, 0b1], "valued: kept");
    assert_eq!(
        input[2].lanes.as_slice(),
        &[0b11, 0b1],
        "authored full: kept"
    );
    assert!(!pg_featstruct::flat_unifiable(
        &input[0].lanes,
        &[0b01, u64::MAX]
    ));
    assert!(pg_featstruct::flat_unifiable(
        &input[0].lanes,
        &[u64::MAX, u64::MAX]
    ));
}

/// With one pin on feature 0 (value set `0b01`), `env_input` recodes a segment's lane to the pin it lies inside: a segment with values `0b11` is not inside `0b01`, so an arc pinned to `0b01` (bit 0 after encoding) no longer matches it, while a single-valued segment inside the pin does, a feature-less all-ones lane is left alone, and an unpinned arc matches every segment (#634).
#[test]
fn env_input_recodes_a_multi_valued_segment_so_a_pin_must_contain_it() {
    let mut env = env_with_defaults(Vec::new());
    env.containment = vec![(0, vec![0b01])];
    let segs = vec![
        Segment::new(vec![0b11, 0b1]),
        Segment::new(vec![0b01, 0b1]),
        Segment::new(vec![0b10, 0b1]),
        Segment::new(vec![u64::MAX, 0b1]),
    ];
    let input = env_input(&env, &segs);
    let pin = [0b01, u64::MAX];
    let unpinned = [u64::MAX, u64::MAX];
    assert!(!pg_featstruct::flat_unifiable(&input[0].lanes, &pin));
    assert!(pg_featstruct::flat_unifiable(&input[1].lanes, &pin));
    assert!(!pg_featstruct::flat_unifiable(&input[2].lanes, &pin));
    assert!(
        pg_featstruct::flat_unifiable(&input[3].lanes, &pin),
        "a feature-less shape's all-ones lane keeps matching"
    );
    for segment in input.iter() {
        assert!(pg_featstruct::flat_unifiable(&segment.lanes, &unpinned));
    }
}

/// Two different pins on one feature (`[place:lab]` is `0b01`, `[place:lab cor]` is `0b11`) get arcs `1 << 0` and `1 << 1`: a segment inside both sets passes both arcs, a segment with both values passes only the wider pin, and one with a value outside both passes neither (#634).
#[test]
fn env_input_distinguishes_two_pins_on_one_feature() {
    let mut env = env_with_defaults(Vec::new());
    env.containment = vec![(0, vec![0b001, 0b011])];
    let segs = vec![
        Segment::new(vec![0b001, 0b1]),
        Segment::new(vec![0b011, 0b1]),
        Segment::new(vec![0b110, 0b1]),
    ];
    let input = env_input(&env, &segs);
    let narrow = [1 << 0, u64::MAX];
    let wide = [1 << 1, u64::MAX];
    let passes = |i: usize, arc: &[u64; 2]| pg_featstruct::flat_unifiable(&input[i].lanes, arc);
    assert!(passes(0, &narrow) && passes(0, &wide), "inside both pins");
    assert!(
        !passes(1, &narrow) && passes(1, &wide),
        "both values pass only the wider pin"
    );
    assert!(
        !passes(2, &narrow) && !passes(2, &wide),
        "a value in neither pin fails both"
    );
}

/// A segment lacking feature 0 (its lane is the full mask) and holding two values of feature 1 gets the absent sentinel on feature 0 first, so no pin contains it, and feature 1 is recoded by containment: the pinned arc on feature 0 fails, the pinned arc on feature 1 fails because `0b11` is not inside `0b01`, and an unpinned arc passes (#629 then #634).
#[test]
fn env_input_applies_the_absent_sentinel_before_containment_on_the_same_segment() {
    let mut env = env_with_defaults(Vec::new());
    env.absent_sentinels = vec![(0, 0b11, 0b100)];
    env.containment = vec![(0, vec![0b01]), (1, vec![0b01, 0b11])];
    let segs = vec![Segment::new(vec![0b11, 0b11])];
    let input = env_input(&env, &segs);
    let lanes = &input[0].lanes;
    assert!(!pg_featstruct::flat_unifiable(lanes, &[1 << 0, u64::MAX]));
    assert!(!pg_featstruct::flat_unifiable(lanes, &[u64::MAX, 1 << 0]));
    assert!(pg_featstruct::flat_unifiable(lanes, &[u64::MAX, 1 << 1]));
    assert!(pg_featstruct::flat_unifiable(lanes, &[u64::MAX, u64::MAX]));
}

/// One feature can pin at most 62 distinct value sets and must leave bit 63 free; past that `encode_containment` keeps overlap matching for the feature (documented on `containment_encodable`, which has no diagnostic channel to report through in this crate).
#[test]
fn containment_encoding_limits_are_stated_by_a_test() {
    use crate::bridge::containment_encodable;
    assert!(containment_encodable(0b111, 62));
    assert!(!containment_encodable(0b111, 63), "63 pins need bit 63");
    assert!(
        !containment_encodable(1 << 63 | 0b1, 1),
        "a mask using bit 63 collides with the reserved bit"
    );
}

#[test]
fn prefix_plus_whole_root_narrow_rewrite_sets_order_and_gaps_and_preserves_span_owner() {
    use crate::rewrite::synthesis::synthesize_with_mpr_cached_traced_stats;
    use crate::trace::{TraceSink, TreeTraceSink};
    use crate::word::{MorphRecord, MorphStatus, SegmentOwner};
    use pg_grammar_model::model::{AllomorphId, MorphemeId, PhonRuleDef};

    let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput><Language><Name>PrefixNarrow</Name>
<PartsOfSpeech><PartOfSpeech id="v"><Name>v</Name></PartOfSpeech></PartsOfSpeech>
<PhonologicalFeatureSystem>
<SymbolicFeature id="f"><Name>f</Name><Symbols><Symbol id="fP">+</Symbol><Symbol id="fM">-</Symbol></Symbols></SymbolicFeature>
<SymbolicFeature id="g"><Name>g</Name><Symbols><Symbol id="gP">+</Symbol><Symbol id="gM">-</Symbol></Symbols></SymbolicFeature>
</PhonologicalFeatureSystem>
<CharacterDefinitionTable id="t"><Name>t</Name><SegmentDefinitions>
<SegmentDefinition id="c_a"><Representations><Representation>a</Representation></Representations><FeatureValue feature="f" symbolValues="fP"/><FeatureValue feature="g" symbolValues="gP"/></SegmentDefinition>
<SegmentDefinition id="c_d"><Representations><Representation>d</Representation></Representations><FeatureValue feature="f" symbolValues="fM"/><FeatureValue feature="g" symbolValues="gP"/></SegmentDefinition>
<SegmentDefinition id="c_p"><Representations><Representation>p</Representation></Representations><FeatureValue feature="f" symbolValues="fM"/><FeatureValue feature="g" symbolValues="gM"/></SegmentDefinition>
</SegmentDefinitions><BoundaryDefinitions/></CharacterDefinitionTable>
<NaturalClasses><FeatureNaturalClass id="ncAny"><Name>Any</Name></FeatureNaturalClass></NaturalClasses>
<PhonologicalRuleDefinitions>
<PhonologicalRule id="P1" multipleApplicationOrder="leftToRightIterative"><Name>P1</Name>
<PhoneticInput><PhoneticSequence><Segment segment="c_a"/><Segment segment="c_a"/></PhoneticSequence></PhoneticInput>
<PhonologicalSubrules><PhonologicalSubrule><PhoneticOutput><PhoneticSequence><Segment segment="c_d"/></PhoneticSequence></PhoneticOutput><Environment/></PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>
<PhonologicalRule id="P1r" multipleApplicationOrder="rightToLeftIterative"><Name>P1r</Name>
<PhoneticInput><PhoneticSequence><Segment segment="c_a"/><Segment segment="c_a"/></PhoneticSequence></PhoneticInput>
<PhonologicalSubrules><PhonologicalSubrule><PhoneticOutput><PhoneticSequence><Segment segment="c_d"/></PhoneticSequence></PhoneticOutput><Environment/></PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>
<PhonologicalRule id="P1s" multipleApplicationOrder="simultaneous"><Name>P1s</Name>
<PhoneticInput><PhoneticSequence><Segment segment="c_a"/><Segment segment="c_a"/></PhoneticSequence></PhoneticInput>
<PhonologicalSubrules><PhonologicalSubrule><PhoneticOutput><PhoneticSequence><Segment segment="c_d"/></PhoneticSequence></PhoneticOutput><Environment/></PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>
</PhonologicalRuleDefinitions>
<Strata><Stratum characterDefinitionTable="t" morphologicalRuleOrder="unordered" phonologicalRuleOrder="linear" phonologicalRules="P1 P1r P1s"><Name>S1</Name></Stratum></Strata>
</Language></HermitCrabInput>"#;
    let g = pg_grammar::load(xml).expect("load");
    let cache = crate::cache::RuleCache::build(&g);
    let shape =
        crate::shape_feat::segment_with_features(&g, &g.char_tables[0], "paa").expect("shape");
    let sink = TreeTraceSink::new();
    let parent = sink.generate_words();

    for (idx, mode_name) in ["ltr", "rtl", "sim"].into_iter().enumerate() {
        let PhonRuleDef::Rewrite(rule) = &g.prules[idx] else {
            panic!("rewrite rule");
        };
        let mut word = Word::new(shape.clone(), StratumId(0));
        word.morphs
            .push(MorphRecord::new(AllomorphId(1), MorphemeId(1), 0));
        word.morphs
            .push(MorphRecord::new(AllomorphId(2), MorphemeId(2), 1));
        word.set_track_spans(true);

        let rewritten = synthesize_with_mpr_cached_traced_stats(
            &g,
            PRuleId(idx as u32),
            rule,
            &word,
            &cache,
            &sink,
            parent,
            None,
        )
        .expect("rule applies");
        assert_eq!(
            rewritten.anchor_keys.as_deref(),
            Some(&[2, 7][..]),
            "{mode_name}"
        );
        assert_eq!(
            rewritten.span_keys.as_deref(),
            Some(&[2, 4][..]),
            "{mode_name}"
        );

        let ak = rewritten.anchor_keys.unwrap();
        let sk = rewritten.span_keys.unwrap();
        word.note_rewrite_spans(&rewritten.shape, &ak, &sk, PRuleId(idx as u32));
        word.remap_morph_orders(word.shape.len(), &ak);
        word.shape = rewritten.shape;

        assert_eq!(word.morphs[0].order, 0, "{mode_name}: prefix order");
        assert_eq!(word.morphs[0].status, MorphStatus::Real, "{mode_name}");
        assert_eq!(word.morphs[1].order, 1, "{mode_name}: root order");
        assert_eq!(word.morphs[1].status, MorphStatus::Floating, "{mode_name}");
        assert_eq!(
            word.extras.deleted_gaps(),
            &[1],
            "{mode_name}: deleted gaps"
        );
        assert_eq!(word.extras.bare_nodes(), &[1], "{mode_name}: bare nodes");

        let attr = word.span_attribution();
        assert_eq!(
            attr.owners,
            vec![SegmentOwner::Record(0), SegmentOwner::Record(1)],
            "{mode_name}: replacement stays attributed to emptied root"
        );
        assert!(attr.poisoned.is_none(), "{mode_name}");

        // Follow through a directed reduplication (copy has Origin::Affix, base has Origin::Head(1)).
        word.extras
            .span_marks_mut()
            .follow(&[None, Some(0), Some(1)]);
        assert_eq!(
            word.extras.span_marks().unwrap().replaced,
            vec![(2, (AllomorphId(2), 0, 0))],
            "{mode_name}: replaced follows base"
        );
        // An ambiguous 2-target copy drops replaced without poisoning.
        word.extras.span_marks_mut().follow(&[Some(2), Some(2)]);
        assert!(
            word.extras.span_marks().unwrap().replaced.is_empty(),
            "{mode_name}"
        );
        assert!(
            word.extras.span_marks().unwrap().poisoned.is_none(),
            "{mode_name}"
        );
    }
}

#[test]
fn span_marks_replaced_counts_as_non_empty_and_remaps_across_metathesis() {
    use pg_grammar_model::model::AllomorphId;
    let mut builder = pg_shape::ShapeBuilder::new();
    builder.push_segment(0);
    builder.push_segment(1);
    let mut word = Word::new(builder.finish(), StratumId(0));
    word.set_track_spans(true);
    assert!(word.extras.span_marks().is_none());
    let marks = word.extras.span_marks_mut();
    marks.replaced.push((0, (AllomorphId(9), 0, 0)));
    marks.inserted.push((1, PRuleId(3)));
    assert!(!marks.is_empty());
    word.note_metathesis_spans(&[0, 2, 1, 3], PRuleId(4));
    let marks = word.extras.span_marks().unwrap();
    assert_eq!(marks.replaced, vec![(1, (AllomorphId(9), 0, 0))]);
    assert_eq!(marks.inserted, vec![(0, PRuleId(3))]);
}

#[test]
fn span_attribution_resolves_replaced_owner_to_subsumed_child() {
    use crate::word::{MorphRecord, MorphStatus, SegmentOwner};
    use pg_grammar_model::model::{AllomorphId, MorphemeId};

    let mut builder = pg_shape::ShapeBuilder::new();
    builder.push_segment(0);
    builder.push_segment(1);
    let mut word = Word::new(builder.finish(), StratumId(0));
    word.set_track_spans(true);
    let mut child = MorphRecord::new(AllomorphId(1), MorphemeId(1), 0);
    child.status = MorphStatus::SubsumedChild;
    word.morphs.push(child);
    word.morphs
        .push(MorphRecord::new(AllomorphId(2), MorphemeId(2), 0));
    word.extras.set_shape_marks(vec![], vec![0]);
    word.extras
        .span_marks_mut()
        .replaced
        .push((0, (AllomorphId(1), 0, 0)));

    let attr = word.span_attribution();
    assert!(attr.records[0].nested);
    assert!(attr.records[1].nested);
    assert_eq!(
        attr.owners,
        vec![SegmentOwner::Record(0), SegmentOwner::Record(1)]
    );
}

#[test]
fn note_rewrite_spans_preserves_original_owner_across_chained_replacement() {
    use crate::word::{MorphRecord, MorphStatus, SegmentOwner};
    use pg_grammar_model::model::{AllomorphId, MorphemeId};

    let mut builder = pg_shape::ShapeBuilder::new();
    builder.push_segment(0);
    let shape_a = builder.finish();
    let mut builder = pg_shape::ShapeBuilder::new();
    builder.push_segment(1);
    let shape_b = builder.finish();
    let mut builder = pg_shape::ShapeBuilder::new();
    builder.push_segment(2);
    let shape_c = builder.finish();

    let mut word = Word::new(shape_a, StratumId(0));
    word.set_track_spans(true);
    word.morphs
        .push(MorphRecord::new(AllomorphId(5), MorphemeId(5), 0));

    // Rewrite 1: a -> b (replaces node 0; anchor_key=1, span_key=2).
    word.note_rewrite_spans(&shape_b, &[1], &[2], PRuleId(1));
    word.remap_morph_orders(word.shape.len(), &[1]);
    word.shape = shape_b;
    assert_eq!(word.morphs[0].status, MorphStatus::Floating);
    assert_eq!(
        word.extras.span_marks().unwrap().replaced,
        vec![(0, (AllomorphId(5), 0, 0))]
    );

    // Rewrite 2: b -> c (replaces node 0 again; anchor_key=1, span_key=2).
    word.note_rewrite_spans(&shape_c, &[1], &[2], PRuleId(2));
    word.remap_morph_orders(word.shape.len(), &[1]);
    word.shape = shape_c;
    assert_eq!(
        word.extras.span_marks().unwrap().replaced,
        vec![(0, (AllomorphId(5), 0, 0))]
    );
    assert_eq!(
        word.span_attribution().owners,
        vec![SegmentOwner::Record(0)]
    );
}

#[test]
fn note_rewrite_spans_keeps_inserted_rule_when_inserted_node_is_later_replaced() {
    use crate::word::{MorphRecord, SegmentOwner};
    use pg_grammar_model::model::{AllomorphId, MorphemeId};

    let mut builder = pg_shape::ShapeBuilder::new();
    builder.push_segment(0);
    let shape_a = builder.finish();
    let mut builder = pg_shape::ShapeBuilder::new();
    builder.push_segment(0);
    builder.push_segment(1);
    let shape_ab = builder.finish();
    let mut builder = pg_shape::ShapeBuilder::new();
    builder.push_segment(0);
    builder.push_segment(2);
    let shape_ac = builder.finish();

    let mut word = Word::new(shape_a, StratumId(0));
    word.set_track_spans(true);
    word.morphs
        .push(MorphRecord::new(AllomorphId(1), MorphemeId(1), 0));

    // Rule 1 inserts node 1 after node 0 (anchor_key=3, span_key=1).
    word.note_rewrite_spans(&shape_ab, &[2, 3], &[2, 1], PRuleId(1));
    word.remap_morph_orders(word.shape.len(), &[2, 3]);
    word.shape = shape_ab;
    assert_eq!(
        word.extras.span_marks().unwrap().inserted,
        vec![(1, PRuleId(1))]
    );

    // Rule 2 replaces inserted node 1 (anchor_key=3, span_key=4).
    word.note_rewrite_spans(&shape_ac, &[2, 3], &[2, 4], PRuleId(2));
    word.remap_morph_orders(word.shape.len(), &[2, 3]);
    word.shape = shape_ac;
    let marks = word.extras.span_marks().unwrap();
    assert_eq!(marks.inserted, vec![(1, PRuleId(1))]);
    assert!(marks.replaced.is_empty());
    assert_eq!(
        word.span_attribution().owners,
        vec![SegmentOwner::Record(0), SegmentOwner::Inserted(PRuleId(1))]
    );
}

#[test]
fn note_rewrite_spans_marks_lose_on_replaced_only_floating_morph() {
    use crate::word::{MorphRecord, MorphStatus, SegmentOwner};
    use pg_grammar_model::model::{AllomorphId, MorphemeId};

    let mut builder = pg_shape::ShapeBuilder::new();
    builder.push_segment(0);
    builder.push_segment(1);
    let shape_pd = builder.finish();
    let mut builder = pg_shape::ShapeBuilder::new();
    builder.push_segment(2);
    let shape_t = builder.finish();

    let mut word = Word::new(shape_pd, StratumId(0));
    word.set_track_spans(true);
    word.morphs
        .push(MorphRecord::new(AllomorphId(1), MorphemeId(1), 0));
    let mut floating = MorphRecord::new(AllomorphId(2), MorphemeId(2), 1);
    floating.status = MorphStatus::Floating;
    word.morphs.push(floating);
    word.extras.set_shape_marks(vec![], vec![1]);
    word.extras
        .span_marks_mut()
        .replaced
        .push((1, (AllomorphId(2), 0, 0)));

    // Delete morph 0's segment (old node 0) while morph 1's replaced segment (old node 1) changes to char_def 2.
    word.note_rewrite_spans(&shape_t, &[4], &[4], PRuleId(7));
    word.remap_morph_orders(word.shape.len(), &[4]);
    word.shape = shape_t;

    let attr = word.span_attribution();
    assert_eq!(attr.owners, vec![SegmentOwner::Record(1)]);
    assert_eq!(attr.records[1].lost, Some(PRuleId(7)));
}

#[test]
fn unbound_output_variable_opens_feature_in_synthesis_only() {
    let xml =
        pg_conformance_fixtures::require_fixture("edge-cases", "intermediate-alpha-subsumption")
            .load_grammar_xml();
    let g = pg_grammar::load(&xml).unwrap();
    let table = &g.char_tables[0];
    let shape = crate::shape_feat::segment_with_features(&g, table, "a").unwrap();
    let ms = MutShape::for_rewrite(&g, table, &shape);
    let occ = VarOccur {
        feature: 0,
        var: 99,
        plus: true,
    };
    let mask = full_mask(&g, occ.feature);
    let original_lane = ms.nodes[1].lanes[occ.feature];
    assert_ne!(original_lane, mask);

    let mut analysis_node = ms.nodes[1].clone();
    analysis_node.generated_full.push(occ.feature as u32);
    apply_variable_bindings(
        &g,
        &mut analysis_node,
        std::slice::from_ref(&occ),
        &Bindings::default(),
        PLAIN,
    );
    assert_eq!(analysis_node.lanes[occ.feature], original_lane);
    assert!(analysis_node.generated_full.contains(&(occ.feature as u32)));
    assert!(analysis_node.unresolved_variables.is_empty());

    let mut synth_node = ms.nodes[1].clone();
    synth_node.generated_full.push(occ.feature as u32);
    apply_variable_bindings(
        &g,
        &mut synth_node,
        &[occ.clone(), occ.clone()],
        &Bindings::default(),
        Pass::Synthesis,
    );
    assert_eq!(synth_node.lanes[occ.feature], mask);
    assert!(!synth_node.generated_full.contains(&(occ.feature as u32)));
    assert_eq!(synth_node.unresolved_variables, vec![occ.feature as u32]);
}

#[test]
fn output_only_feature_variable_opens_input_value_in_synthesis() {
    let xml = r#"<HermitCrabInput><Language><Name>OutputOnlyAlpha</Name>
<PartsOfSpeech><PartOfSpeech id="n"><Name>n</Name></PartOfSpeech></PartsOfSpeech>
<PhonologicalFeatureSystem>
<SymbolicFeature id="f_back"><Name>back</Name><Symbols>
<Symbol id="back_p">p</Symbol><Symbol id="back_m">m</Symbol>
</Symbols></SymbolicFeature>
<SymbolicFeature id="f_height"><Name>height</Name><Symbols>
<Symbol id="h_lo">lo</Symbol><Symbol id="h_hi">hi</Symbol>
</Symbols></SymbolicFeature>
</PhonologicalFeatureSystem>
<CharacterDefinitionTable id="t"><Name>T</Name><SegmentDefinitions>
<SegmentDefinition id="cd"><Representations><Representation>d</Representation></Representations>
<FeatureValue feature="f_back" symbolValues="back_p"/>
<FeatureValue feature="f_height" symbolValues="h_hi"/></SegmentDefinition>
<SegmentDefinition id="co"><Representations><Representation>o</Representation></Representations>
<FeatureValue feature="f_back" symbolValues="back_m"/>
<FeatureValue feature="f_height" symbolValues="h_lo"/></SegmentDefinition>
</SegmentDefinitions></CharacterDefinitionTable>
<NaturalClasses>
<FeatureNaturalClass id="ncAny"><Name>Any</Name></FeatureNaturalClass>
</NaturalClasses>
<PhonologicalRuleDefinitions>
<PhonologicalRule id="p0" multipleApplicationOrder="leftToRightIterative"><Name>p0</Name>
<VariableFeatures><VariableFeature id="v1" name="a" phonologicalFeature="f_back"/></VariableFeatures>
<PhoneticInput><PhoneticSequence><Segment segment="cd"/></PhoneticSequence></PhoneticInput>
<PhonologicalSubrules><PhonologicalSubrule>
<PhoneticOutput><PhoneticSequence><SimpleContext naturalClass="ncAny">
<AlphaVariables><AlphaVariable variableFeature="v1"/></AlphaVariables>
</SimpleContext></PhoneticSequence></PhoneticOutput>
</PhonologicalSubrule></PhonologicalSubrules>
</PhonologicalRule>
</PhonologicalRuleDefinitions>
<Strata><Stratum characterDefinitionTable="t" morphologicalRuleOrder="unordered" phonologicalRules="p0"><Name>S</Name>
<MorphologicalRuleDefinitions></MorphologicalRuleDefinitions><AffixTemplates></AffixTemplates><LexicalEntries></LexicalEntries>
</Stratum></Strata></Language></HermitCrabInput>"#;
    let g = pg_grammar::load(xml).unwrap();
    let table = &g.char_tables[0];
    let back = g
        .phon_features
        .iter()
        .position(|(_, name, _)| name == "back")
        .unwrap();
    let pg_grammar_model::model::PhonRuleDef::Rewrite(rule) = &g.prules[0] else {
        panic!("expected rewrite rule");
    };
    let shape = crate::shape_feat::segment_with_features(&g, table, "d").unwrap();
    let shapes = crate::rewrite::synthesis::synthesize(&g, rule, &shape);
    assert_eq!(shapes.len(), 1);
    let node_lanes = shapes[0].node_lanes(1);
    assert_eq!(node_lanes[back], full_mask(&g, back));
    assert!(
        shapes[0]
            .unresolved_variable_features(1)
            .any(|f| f as usize == back),
        "expected unbound output variable feature to be recorded as unresolved"
    );
}
