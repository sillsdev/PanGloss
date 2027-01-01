//! Multi-segment deletion unapplication pruning (`multi_once`, `redundant_deletion_gap`) at `DelReapps >= 1`.

#[path = "common/mod.rs"]
mod common;

use common::{char_def, ctx, ctx_var, feat, load_probe_grammar, nat_class, table};
use pg_grammar_model::chardef::CharDefId;
use pg_grammar_model::model::{
    Dir, Grammar, MprSet, PRuleId, Pattern, PatternNode, PhonRuleDef, RewriteMode, RewriteRuleDef,
    RewriteSubruleDef,
};
use pg_rules::cache::RuleCache;
use pg_rules::rewrite::analysis::{analyze_cached_traced, analyze_with};
use pg_rules::rewrite::synthesis::synthesize;
use pg_rules::shape_feat::segment_with_features;
use pg_rules::trace::{TraceSink, TreeTraceSink};
use pg_shape::{NodeFlags, NodeKind, Shape, ShapeBuilder};

const TAM_STYLE_XML: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>TamStyle</Name>
    <PartsOfSpeech><PartOfSpeech id="posV"><Name>V</Name></PartOfSpeech></PartsOfSpeech>
    <CharacterDefinitionTable id="table1">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="char_a"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="char_b"><Representations><Representation>b</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="char_c"><Representations><Representation>c</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="char_x"><Representations><Representation>x</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
      <BoundaryDefinitions>
        <BoundaryDefinition id="char_bnd"><Representations><Representation>+</Representation></Representations></BoundaryDefinition>
      </BoundaryDefinitions>
    </CharacterDefinitionTable>
    <NaturalClasses>
      <SegmentNaturalClass id="nc_ab"><Name>AB</Name>
        <Segment segment="char_a" /><Segment segment="char_b" />
      </SegmentNaturalClass>
      <SegmentNaturalClass id="nc_all"><Name>Any</Name>
        <Segment segment="char_a" /><Segment segment="char_b" /><Segment segment="char_c" /><Segment segment="char_x" />
      </SegmentNaturalClass>
    </NaturalClasses>
  </Language>
</HermitCrabInput>
"#;

fn load_tam_grammar(del_reapps: u32) -> Grammar {
    let mut g = pg_grammar::load(TAM_STYLE_XML).expect("tam-style grammar loads");
    g.deletion_reapplications = del_reapps;
    g
}

fn seg(g: &Grammar, word: &str) -> Shape {
    segment_with_features(g, table(g), word).expect("word segments")
}

fn pat_chars(g: &Grammar, ids: &[&str]) -> Pattern {
    Pattern {
        nodes: ids
            .iter()
            .map(|id| PatternNode::CharDef(char_def(g, id)))
            .collect(),
    }
}

fn subrule(left: Option<Pattern>, right: Option<Pattern>) -> RewriteSubruleDef {
    RewriteSubruleDef {
        required_pos: None,
        required_mpr: MprSet::EMPTY,
        excluded_mpr: MprSet::EMPTY,
        rhs: Pattern::default(),
        left_env: left,
        right_env: right,
        self_opaquing: false,
    }
}

fn del_rule(
    lhs: Pattern,
    subrules: Vec<RewriteSubruleDef>,
    mode: RewriteMode,
    dir: Dir,
) -> RewriteRuleDef {
    RewriteRuleDef {
        xml_id: "multi_del".into(),
        name: Some("multi_del".into()),
        mode,
        dir,
        vars: Default::default(),
        lhs,
        subrules,
    }
}

fn optional_segs(s: &Shape) -> Vec<(u32, bool)> {
    (0..s.len())
        .filter(|&i| s.kind(i) == NodeKind::Segment && s.flags(i).is_optional())
        .map(|i| (s.char_def(i), s.flags(i).is_iterative()))
        .collect()
}

fn surface_segs(s: &Shape) -> Vec<u32> {
    (0..s.len())
        .filter(|&i| s.kind(i) == NodeKind::Segment)
        .map(|i| s.char_def(i))
        .collect()
}

fn shape_accepts(analyzed: &Shape, word: &Shape) -> bool {
    let pat: Vec<usize> = (0..analyzed.len())
        .filter(|&i| analyzed.kind(i) == NodeKind::Segment)
        .collect();
    let tgt: Vec<usize> = (0..word.len())
        .filter(|&i| word.kind(i) == NodeKind::Segment)
        .collect();
    let matches = |pi: usize, ti: usize| {
        let p_lanes = analyzed.node_lanes(pi);
        let t_lanes = word.node_lanes(ti);
        if p_lanes.len() <= 1 {
            (p_lanes.is_empty() || pg_featstruct::flat_unifiable(p_lanes, t_lanes))
                && analyzed.node_cd_set(pi).contains(word.char_def(ti))
        } else {
            // Featured grammars match by lanes; `cd_set` restricts only pinned nodes.
            pg_featstruct::flat_unifiable(p_lanes, t_lanes)
                && (!analyzed.flags(pi).is_pinned()
                    || analyzed.node_cd_set(pi).contains(word.char_def(ti)))
        }
    };
    let mut dp = vec![vec![false; tgt.len() + 1]; pat.len() + 1];
    dp[0][0] = true;
    for i in 0..pat.len() {
        let pi = pat[i];
        let opt = analyzed.flags(pi).is_optional();
        let iter = analyzed.flags(pi).is_iterative();
        for j in 0..=tgt.len() {
            if !dp[i][j] {
                continue;
            }
            if opt {
                dp[i + 1][j] = true;
            }
            if j < tgt.len() && matches(pi, tgt[j]) {
                dp[i + 1][j + 1] = true;
                if iter {
                    dp[i][j + 1] = true;
                }
            }
        }
    }
    dp[pat.len()][tgt.len()]
}

fn shape_with_optional(g: &Grammar, spec: &[(&str, bool, bool)]) -> Shape {
    let base = seg(g, "a");
    let mut b = ShapeBuilder::with_features(base.feat_width());
    let open = vec![u64::MAX; base.feat_width() as usize];
    for &(id, opt, is_bnd) in spec {
        let cd: CharDefId = char_def(g, id);
        if is_bnd {
            b.push_boundary_with_lanes(cd.0, &open);
        } else {
            let one = seg(
                g,
                match id {
                    "char_a" => "a",
                    "char_b" => "b",
                    "char_c" => "c",
                    "char_x" => "x",
                    _ => panic!("unexpected id {id}"),
                },
            );
            b.push_segment_with_lanes(cd.0, one.node_lanes(1));
            if opt {
                b.set_last_flags(NodeFlags::OPTIONAL);
            }
        }
    }
    b.finish()
}

fn tam_rule(g: &Grammar, mode: RewriteMode, dir: Dir) -> RewriteRuleDef {
    del_rule(
        pat_chars(g, &["char_a", "char_b"]),
        vec![subrule(None, Some(pat_chars(g, &["char_bnd", "char_c"])))],
        mode,
        dir,
    )
}

#[test]
fn tam_style_ab_before_boundary_c_restores_once_at_delreapps_1_and_2() {
    let a = "char_a";
    let b = "char_b";
    for del_reapps in [1, 2] {
        let g = load_tam_grammar(del_reapps);
        let a_id = char_def(&g, a).0;
        let b_id = char_def(&g, b).0;
        for (mode, dir) in [
            (RewriteMode::Simultaneous, Dir::LeftToRight),
            (RewriteMode::Iterative, Dir::LeftToRight),
        ] {
            let r = tam_rule(&g, mode, dir);
            let input = seg(&g, "xc");
            let pruned = analyze_with(&g, &r, &input, None, true);
            let unpruned = analyze_with(&g, &r, &input, None, false);
            assert_eq!(pruned.len(), 1);
            assert_eq!(unpruned.len(), 1);
            let pruned_opts = optional_segs(&pruned[0]);
            let unpruned_opts = optional_segs(&unpruned[0]);
            assert_eq!(
                pruned_opts,
                vec![(a_id, false), (b_id, false)],
                "DelReapps={del_reapps} {mode:?}/{dir:?}"
            );
            assert!(
                unpruned_opts.len() >= 6,
                "unpruned should blow up at DelReapps={del_reapps}: got {}",
                unpruned_opts.len()
            );
            assert!(shape_accepts(&pruned[0], &seg(&g, "xabc")));
            assert!(shape_accepts(&pruned[0], &seg(&g, "xc")));

            // Two sites: 4 optional segments pruned vs >= 12 unpruned.
            let two_sites = seg(&g, "xcxc");
            let p2 = analyze_with(&g, &r, &two_sites, None, true);
            let u2 = analyze_with(&g, &r, &two_sites, None, false);
            assert_eq!(optional_segs(&p2[0]).len(), 4);
            assert!(optional_segs(&u2[0]).len() >= 12);
            assert!(shape_accepts(&p2[0], &seg(&g, "xabcxabc")));
        }
    }
}

#[test]
fn tam_style_cached_matches_uncached() {
    let mut g = load_tam_grammar(1);
    let r = tam_rule(&g, RewriteMode::Simultaneous, Dir::LeftToRight);
    g.prules.push(PhonRuleDef::Rewrite(r.clone()));
    let cache = RuleCache::build(&g);
    let sink = TreeTraceSink::new();
    let root = sink.generate_words();
    let input = seg(&g, "xc");
    let uncached = analyze_with(&g, &r, &input, None, true);
    let cached = analyze_cached_traced(
        &g,
        PRuleId(0),
        &r,
        &input,
        &cache,
        None,
        &sink,
        root,
        true,
        false,
    );
    assert_eq!(cached.len(), 1);
    assert_eq!(optional_segs(&cached[0]), optional_segs(&uncached[0]));
}

#[test]
fn tam_style_prunes_gap_before_optional_neighbour_that_breaks_right_env() {
    let g = load_tam_grammar(1);
    let r = tam_rule(&g, RewriteMode::Simultaneous, Dir::LeftToRight);
    let input = shape_with_optional(&g, &[("char_x", true, false), ("char_c", false, false)]);
    let pruned = analyze_with(&g, &r, &input, None, true);
    let unpruned = analyze_with(&g, &r, &input, None, false);
    assert_eq!(pruned.len(), 1);
    assert_eq!(unpruned.len(), 1);
    // Only the original `x?` plus one `a? b?` right before `c`.
    assert_eq!(optional_segs(&pruned[0]).len(), 3);
    assert!(optional_segs(&unpruned[0]).len() > 10);
    assert!(shape_accepts(&pruned[0], &seg(&g, "xabc")));
    assert!(shape_accepts(&pruned[0], &seg(&g, "abc")));
    assert!(shape_accepts(&pruned[0], &seg(&g, "c")));
}

#[test]
fn multi_segment_pruning_keeps_gap_after_boundary_for_left_test() {
    let g = load_tam_grammar(1);
    let r = del_rule(
        pat_chars(&g, &["char_a", "char_b"]),
        vec![subrule(Some(pat_chars(&g, &["char_x"])), None)],
        RewriteMode::Simultaneous,
        Dir::RightToLeft,
    );
    let no_bnd = shape_with_optional(&g, &[("char_x", false, false), ("char_c", true, false)]);
    let with_bnd = shape_with_optional(
        &g,
        &[
            ("char_x", false, false),
            ("char_c", true, false),
            ("char_bnd", false, true),
        ],
    );
    let p_no_bnd = analyze_with(&g, &r, &no_bnd, None, true);
    let p_with_bnd = analyze_with(&g, &r, &with_bnd, None, true);
    // Without a boundary: `x | c?` kept (1 pair = 2 opts) + original `c?` = 3.
    assert_eq!(optional_segs(&p_no_bnd[0]).len(), 3);
    // With a boundary between `c?` and the gap: left test skipped, so both gaps kept = 5.
    assert_eq!(optional_segs(&p_with_bnd[0]).len(), 5);
}

#[test]
fn multi_segment_disjoint_subrules_both_restore_once() {
    let g = load_tam_grammar(1);
    let r = del_rule(
        pat_chars(&g, &["char_a", "char_b"]),
        vec![
            subrule(None, Some(pat_chars(&g, &["char_bnd", "char_c"]))),
            subrule(None, Some(pat_chars(&g, &["char_bnd", "char_x"]))),
        ],
        RewriteMode::Simultaneous,
        Dir::LeftToRight,
    );
    let input = seg(&g, "cx");
    let pruned = analyze_with(&g, &r, &input, None, true);
    assert_eq!(pruned.len(), 1);
    assert_eq!(optional_segs(&pruned[0]).len(), 4);
    assert!(shape_accepts(&pruned[0], &seg(&g, "abcabx")));
}

#[test]
fn multi_segment_feeding_sibling_subrule_falls_back_safely() {
    let g = load_tam_grammar(1);
    // Non-subsuming siblings in `Iterative LtR`: `sr0` (`x _ a`) feeds `sr1` (`x _ c`), which alone would satisfy `multi_once`.
    let r = del_rule(
        pat_chars(&g, &["char_a", "char_b"]),
        vec![
            subrule(
                Some(pat_chars(&g, &["char_x"])),
                Some(pat_chars(&g, &["char_a"])),
            ),
            subrule(
                Some(pat_chars(&g, &["char_x"])),
                Some(pat_chars(&g, &["char_c"])),
            ),
        ],
        RewriteMode::Iterative,
        Dir::LeftToRight,
    );
    // Each subrule fires on its own site, and on `xababc` `sr0` feeds `sr1`.
    assert_eq!(
        surface_segs(&synthesize(&g, &r, &seg(&g, "xaba"))[0]),
        surface_segs(&seg(&g, "xa"))
    );
    assert_eq!(
        surface_segs(&synthesize(&g, &r, &seg(&g, "xabc"))[0]),
        surface_segs(&seg(&g, "xc"))
    );
    let underlying = seg(&g, "xababc");
    let synth = synthesize(&g, &r, &underlying);
    assert_eq!(surface_segs(&synth[0]), surface_segs(&seg(&g, "xc")));
    let pruned = analyze_with(&g, &r, &synth[0], None, true);
    let unpruned = analyze_with(&g, &r, &synth[0], None, false);
    assert!(shape_accepts(&unpruned[0], &underlying));
    assert!(shape_accepts(&pruned[0], &underlying));
    // `sr0` uses `group_star` (1 iter node); `sr1` must not collapse to `multi_once`'s single pair (2 non-iter nodes).
    let opts = optional_segs(&pruned[0]);
    let non_iter = opts.iter().filter(|&&(_, iter)| !iter).count();
    assert_eq!(non_iter, 8, "sr1 must keep multi-pass recovery: {opts:?}");
    assert!(optional_segs(&unpruned[0]).len() > opts.len());
}

#[test]
fn multi_segment_rtl_without_left_env_stays_group_star_and_disjoint_left_uses_multi_once() {
    let g = load_tam_grammar(1);
    let rtl_open_left = tam_rule(&g, RewriteMode::Iterative, Dir::RightToLeft);
    let input = seg(&g, "xc");
    let out_open = analyze_with(&g, &rtl_open_left, &input, None, true);
    let opts = optional_segs(&out_open[0]);
    assert_eq!(opts.len(), 1);
    assert!(opts[0].1, "open-left RtL stays a run-capable group star");
    assert!(shape_accepts(&out_open[0], &seg(&g, "xababc")));

    let rtl_blocked_left = del_rule(
        pat_chars(&g, &["char_a", "char_b"]),
        vec![subrule(
            Some(pat_chars(&g, &["char_x"])),
            Some(pat_chars(&g, &["char_bnd", "char_c"])),
        )],
        RewriteMode::Iterative,
        Dir::RightToLeft,
    );
    let out_blocked = analyze_with(&g, &rtl_blocked_left, &input, None, true);
    let opts_blocked = optional_segs(&out_blocked[0]);
    assert_eq!(opts_blocked.len(), 2);
    assert!(opts_blocked.iter().all(|&(_, iter)| !iter));
    assert!(shape_accepts(&out_blocked[0], &seg(&g, "xabc")));
}

#[test]
fn overlapping_lhs_aa_and_aba_with_disjoint_right_env() {
    let g = load_tam_grammar(1);
    for (lhs, underlying) in [
        (vec!["char_a", "char_a"], "xaac"),
        (vec!["char_a", "char_b", "char_a"], "xabac"),
    ] {
        for mode in [RewriteMode::Simultaneous, RewriteMode::Iterative] {
            let r = del_rule(
                pat_chars(&g, &lhs),
                vec![subrule(None, Some(pat_chars(&g, &["char_c"])))],
                mode,
                Dir::LeftToRight,
            );
            let input = seg(&g, "xc");
            let pruned = analyze_with(&g, &r, &input, None, true);
            assert_eq!(optional_segs(&pruned[0]).len(), lhs.len());
            assert!(shape_accepts(&pruned[0], &seg(&g, underlying)));
        }
    }
}

#[test]
fn embedded_ab_between_a_and_b_keeps_gap_1_and_matches_unpruned() {
    let g = load_tam_grammar(1);
    let a_id = char_def(&g, "char_a").0;
    let b_id = char_def(&g, "char_b").0;
    let r = del_rule(
        pat_chars(&g, &["char_a", "char_b"]),
        vec![subrule(
            Some(pat_chars(&g, &["char_a"])),
            Some(pat_chars(&g, &["char_b"])),
        )],
        RewriteMode::Iterative,
        Dir::RightToLeft,
    );
    let underlying = seg(&g, "xaaabbb");
    // One Iterative RtL pass moves cursor to `first - 1`, deleting only the inner `ab`.
    let synth = synthesize(&g, &r, &underlying);
    assert_eq!(surface_segs(&synth[0]), surface_segs(&seg(&g, "xaabb")));
    let pruned = analyze_with(&g, &r, &synth[0], None, true);
    let unpruned = analyze_with(&g, &r, &synth[0], None, false);
    assert!(shape_accepts(&unpruned[0], &underlying));
    assert!(shape_accepts(&pruned[0], &underlying));
    // Pass 1 restores `a? b?`; Pass 2 keeps only the middle gap (`a? | b?`) instead of all 3.
    let two_pairs = vec![(a_id, false), (a_id, false), (b_id, false), (b_id, false)];
    assert_eq!(optional_segs(&pruned[0]), two_pairs);
    assert_eq!(optional_segs(&unpruned[0]).len(), 8);

    // Also verify the 2-step surface `xab` at DelReapps=1 keeps only the middle gap and still accepts `xaaabbb`.
    let two_step = synthesize(&g, &r, &synth[0]);
    assert_eq!(surface_segs(&two_step[0]), surface_segs(&seg(&g, "xab")));
    let p2 = analyze_with(&g, &r, &two_step[0], None, true);
    let u2 = analyze_with(&g, &r, &two_step[0], None, false);
    assert!(shape_accepts(&u2[0], &underlying));
    assert!(shape_accepts(&p2[0], &underlying));
    assert_eq!(optional_segs(&p2[0]), two_pairs);
    assert_eq!(optional_segs(&u2[0]).len(), 8);
}

#[test]
fn cross_rule_optional_c_does_not_suppress_gap_before_it() {
    let mut g = load_tam_grammar(1);
    // Synthesis `r1` (`ab -> 0 / _ + c`) then `r2` (`c -> 0 / _ c`) restores `c*` directly before `c`.
    let r1 = tam_rule(&g, RewriteMode::Simultaneous, Dir::LeftToRight);
    let r2 = del_rule(
        pat_chars(&g, &["char_c"]),
        vec![subrule(None, Some(pat_chars(&g, &["char_c"])))],
        RewriteMode::Simultaneous,
        Dir::LeftToRight,
    );
    g.prules.push(PhonRuleDef::Rewrite(r1.clone()));
    g.prules.push(PhonRuleDef::Rewrite(r2.clone()));
    let after_r2 = analyze_with(&g, &r2, &seg(&g, "xc"), None, true);
    let pruned = analyze_with(&g, &r1, &after_r2[0], None, true);
    let unpruned = analyze_with(&g, &r1, &after_r2[0], None, false);
    // `x ab c c` -> `x c c` (r1) -> `x c` (r2); `multi_once` must still restore a copy before `c*`.
    let underlying = seg(&g, "xabcc");
    assert!(shape_accepts(&unpruned[0], &underlying));
    assert!(shape_accepts(&pruned[0], &underlying));
    assert!(shape_accepts(&pruned[0], &seg(&g, "xcabc")));
}

#[test]
fn natural_class_alpha_vars_and_quantifier_env_parity() {
    // Disjoint natural-class LHS on featured grammar: VV -> 0 / _ + t.
    let mut g = load_probe_grammar();
    g.deletion_reapplications = 1;
    let vv_del = del_rule(
        Pattern {
            nodes: vec![
                PatternNode::Context(ctx(nat_class(&g, "nc_vowel"))),
                PatternNode::Context(ctx(nat_class(&g, "nc_vowel"))),
            ],
        },
        vec![subrule(
            None,
            Some(Pattern {
                nodes: vec![
                    PatternNode::CharDef(char_def(&g, "char_bnd")),
                    PatternNode::Context(ctx(nat_class(&g, "nc_t"))),
                ],
            }),
        )],
        RewriteMode::Simultaneous,
        Dir::LeftToRight,
    );
    let input = seg(&g, "dt");
    let pruned = analyze_with(&g, &vv_del, &input, None, true);
    assert_eq!(optional_segs(&pruned[0]).len(), 2);
    assert!(shape_accepts(&pruned[0], &seg(&g, "daat")));

    // Alpha variable in LHS and env: falls back cleanly with parity.
    let voi = feat(&g, "feat_voi");
    let alpha_del = del_rule(
        Pattern {
            nodes: vec![
                PatternNode::Context(ctx_var(nat_class(&g, "nc_cons"), voi, 0, true)),
                PatternNode::Context(ctx(nat_class(&g, "nc_vowel"))),
            ],
        },
        vec![subrule(
            Some(Pattern {
                nodes: vec![PatternNode::Context(ctx_var(
                    nat_class(&g, "nc_cons"),
                    voi,
                    0,
                    true,
                ))],
            }),
            Some(Pattern {
                nodes: vec![PatternNode::Context(ctx(nat_class(&g, "nc_t")))],
            }),
        )],
        RewriteMode::Simultaneous,
        Dir::LeftToRight,
    );
    let underlying = seg(&g, "ttat");
    let synth = synthesize(&g, &alpha_del, &underlying);
    let ap = analyze_with(&g, &alpha_del, &synth[0], None, true);
    let au = analyze_with(&g, &alpha_del, &synth[0], None, false);
    assert!(shape_accepts(&au[0], &underlying));
    assert!(shape_accepts(&ap[0], &underlying));

    // Quantifier in left_env: `multi_once` bails out, `redundant_deletion_gap` still prunes.
    let gt = load_tam_grammar(1);
    let quant_del = del_rule(
        pat_chars(&gt, &["char_a", "char_b"]),
        vec![subrule(
            Some(Pattern {
                nodes: vec![PatternNode::Quantifier {
                    min: 1,
                    max: None,
                    children: vec![PatternNode::CharDef(char_def(&gt, "char_x"))],
                }],
            }),
            Some(pat_chars(&gt, &["char_bnd", "char_c"])),
        )],
        RewriteMode::Simultaneous,
        Dir::LeftToRight,
    );
    let q_in = seg(&gt, "xc");
    let qp = analyze_with(&gt, &quant_del, &q_in, None, true);
    let qu = analyze_with(&gt, &quant_del, &q_in, None, false);
    assert!(shape_accepts(&qu[0], &seg(&gt, "xabc")));
    assert!(shape_accepts(&qp[0], &seg(&gt, "xabc")));
    assert!(optional_segs(&qp[0]).len() < optional_segs(&qu[0]).len());
}

#[test]
fn featured_segment_class_lane_union_matching_env_does_not_trigger_multi_once() {
    const XML: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>FeaturedUnion</Name>
    <PartsOfSpeech><PartOfSpeech id="posV"><Name>V</Name></PartOfSpeech></PartsOfSpeech>
    <PhonologicalFeatureSystem>
      <SymbolicFeature id="feat_voi"><Name>voi</Name>
        <Symbols><Symbol id="sym_vp">+</Symbol><Symbol id="sym_vm">-</Symbol></Symbols>
      </SymbolicFeature>
      <SymbolicFeature id="feat_hi"><Name>hi</Name>
        <Symbols><Symbol id="sym_hp">+</Symbol><Symbol id="sym_hm">-</Symbol></Symbols>
      </SymbolicFeature>
    </PhonologicalFeatureSystem>
    <CharacterDefinitionTable id="table1">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="char_a"><Representations><Representation>a</Representation></Representations>
          <FeatureValue feature="feat_voi" symbolValues="sym_vm" />
          <FeatureValue feature="feat_hi" symbolValues="sym_hp" />
        </SegmentDefinition>
        <SegmentDefinition id="char_b"><Representations><Representation>b</Representation></Representations>
          <FeatureValue feature="feat_voi" symbolValues="sym_vp" />
          <FeatureValue feature="feat_hi" symbolValues="sym_hm" />
        </SegmentDefinition>
        <SegmentDefinition id="char_c"><Representations><Representation>c</Representation></Representations>
          <FeatureValue feature="feat_voi" symbolValues="sym_vp" />
          <FeatureValue feature="feat_hi" symbolValues="sym_hp" />
        </SegmentDefinition>
        <SegmentDefinition id="char_x"><Representations><Representation>x</Representation></Representations>
          <FeatureValue feature="feat_voi" symbolValues="sym_vm" />
          <FeatureValue feature="feat_hi" symbolValues="sym_hm" />
        </SegmentDefinition>
      </SegmentDefinitions>
    </CharacterDefinitionTable>
    <NaturalClasses>
      <SegmentNaturalClass id="nc_ab"><Name>AB</Name>
        <Segment segment="char_a" /><Segment segment="char_b" />
      </SegmentNaturalClass>
    </NaturalClasses>
  </Language>
</HermitCrabInput>
"#;
    let mut g = pg_grammar::load(XML).expect("featured union grammar loads");
    g.deletion_reapplications = 1;
    let nc_ab = nat_class(&g, "nc_ab");
    let r = del_rule(
        Pattern {
            nodes: vec![
                PatternNode::Context(ctx(nc_ab)),
                PatternNode::Context(ctx(nc_ab)),
            ],
        },
        vec![subrule(None, Some(pat_chars(&g, &["char_c"])))],
        RewriteMode::Iterative,
        Dir::LeftToRight,
    );
    let underlying = seg(&g, "xccccc");
    let synth = synthesize(&g, &r, &underlying);
    // `nc_ab`'s lane union matches every segment, so Iterative LtR deletes `xc` then `cc`.
    assert_eq!(surface_segs(&synth[0]), surface_segs(&seg(&g, "cc")));
    let pruned = analyze_with(&g, &r, &synth[0], None, true);
    let unpruned = analyze_with(&g, &r, &synth[0], None, false);
    assert!(shape_accepts(&unpruned[0], &underlying));
    assert!(shape_accepts(&pruned[0], &underlying));
    // With authored features, `nc_ab` compiles to `SharedFeatures`, so `group_star` fires instead of `multi_once`.
    let pruned_opts = optional_segs(&pruned[0]);
    assert_eq!(pruned_opts.len(), 2);
    assert!(
        pruned_opts.iter().all(|&(_, iter)| iter),
        "expected group_star (iterative), not multi_once: {pruned_opts:?}"
    );
    assert!(optional_segs(&unpruned[0]).len() > pruned_opts.len());
}

#[test]
fn featured_underspecified_table_segment_blocks_multi_once_and_round_trips() {
    const XML: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>FeaturedUnderspec</Name>
    <PartsOfSpeech><PartOfSpeech id="posV"><Name>V</Name></PartOfSpeech></PartsOfSpeech>
    <PhonologicalFeatureSystem>
      <SymbolicFeature id="feat_voi"><Name>voi</Name>
        <Symbols><Symbol id="sym_vp">+</Symbol><Symbol id="sym_vm">-</Symbol></Symbols>
      </SymbolicFeature>
      <SymbolicFeature id="feat_hi"><Name>hi</Name>
        <Symbols><Symbol id="sym_hp">+</Symbol><Symbol id="sym_hm">-</Symbol></Symbols>
      </SymbolicFeature>
    </PhonologicalFeatureSystem>
    <CharacterDefinitionTable id="table1">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="char_a"><Representations><Representation>a</Representation></Representations>
          <FeatureValue feature="feat_voi" symbolValues="sym_vm" />
          <FeatureValue feature="feat_hi" symbolValues="sym_hp" />
        </SegmentDefinition>
        <SegmentDefinition id="char_b"><Representations><Representation>b</Representation></Representations>
          <FeatureValue feature="feat_voi" symbolValues="sym_vp" />
          <FeatureValue feature="feat_hi" symbolValues="sym_hm" />
        </SegmentDefinition>
        <SegmentDefinition id="char_c"><Representations><Representation>c</Representation></Representations>
          <FeatureValue feature="feat_voi" symbolValues="sym_vp" />
          <FeatureValue feature="feat_hi" symbolValues="sym_hp" />
        </SegmentDefinition>
        <SegmentDefinition id="char_u"><Representations><Representation>u</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="char_v"><Representations><Representation>v</Representation></Representations>
          <FeatureValue feature="feat_hi" symbolValues="sym_hp" />
        </SegmentDefinition>
        <SegmentDefinition id="char_w"><Representations><Representation>w</Representation></Representations>
          <FeatureValue feature="feat_voi" symbolValues="sym_vp" />
        </SegmentDefinition>
      </SegmentDefinitions>
    </CharacterDefinitionTable>
    <NaturalClasses>
      <SegmentNaturalClass id="nc_c"><Name>C</Name>
        <Segment segment="char_c" />
      </SegmentNaturalClass>
    </NaturalClasses>
  </Language>
</HermitCrabInput>
"#;
    let mut g = pg_grammar::load(XML).expect("featured underspec grammar loads");
    g.deletion_reapplications = 1;
    let nc_c = nat_class(&g, "nc_c");
    // `a` and `nc_c` differ on `voi` (no `group_star`), yet `u`, `v=[+hi]`, and `w=[+voi]` match both target and env.
    for (mode, word, expected_surface) in [
        (RewriteMode::Iterative, "uuuuu", "u"),
        (RewriteMode::Iterative, "vwvwv", "v"),
        (RewriteMode::Simultaneous, "uuuu", "u"),
    ] {
        let r = del_rule(
            pat_chars(&g, &["char_a", "char_b"]),
            vec![subrule(
                None,
                Some(Pattern {
                    nodes: vec![PatternNode::Context(ctx(nc_c))],
                }),
            )],
            mode,
            Dir::LeftToRight,
        );
        let underlying = seg(&g, word);
        let synth = synthesize(&g, &r, &underlying);
        assert!(!synth.is_empty(), "{mode:?} {word} did not synthesize");
        assert_eq!(
            surface_segs(&synth[0]),
            surface_segs(&seg(&g, expected_surface)),
            "{mode:?} {word}"
        );
        let pruned = analyze_with(&g, &r, &synth[0], None, true);
        let unpruned = analyze_with(&g, &r, &synth[0], None, false);
        assert!(shape_accepts(&unpruned[0], &underlying), "{mode:?} {word}");
        assert!(shape_accepts(&pruned[0], &underlying), "{mode:?} {word}");
        // Neither `group_star`, `multi_once`, nor `redundant_deletion_gap` fires here.
        assert_eq!(
            optional_segs(&pruned[0]),
            optional_segs(&unpruned[0]),
            "{mode:?} {word}"
        );
    }

    // Two-pass nested deletion `vvwwv -> vwv -> v` must also stay accepted with pruning on.
    let iter = del_rule(
        pat_chars(&g, &["char_a", "char_b"]),
        vec![subrule(
            None,
            Some(Pattern {
                nodes: vec![PatternNode::Context(ctx(nc_c))],
            }),
        )],
        RewriteMode::Iterative,
        Dir::LeftToRight,
    );
    let nested = seg(&g, "vvwwv");
    let step1 = synthesize(&g, &iter, &nested);
    let step2 = synthesize(&g, &iter, &step1[0]);
    assert_eq!(surface_segs(&step2[0]), surface_segs(&seg(&g, "v")));
    let pruned = analyze_with(&g, &iter, &step2[0], None, true);
    let unpruned = analyze_with(&g, &iter, &step2[0], None, false);
    assert!(shape_accepts(&unpruned[0], &nested));
    assert!(shape_accepts(&pruned[0], &nested));
    assert_eq!(optional_segs(&pruned[0]), optional_segs(&unpruned[0]));
}

#[test]
fn featured_fully_specified_table_uses_multi_once() {
    const XML: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>FeaturedFull</Name>
    <PartsOfSpeech><PartOfSpeech id="posV"><Name>V</Name></PartOfSpeech></PartsOfSpeech>
    <PhonologicalFeatureSystem>
      <SymbolicFeature id="feat_voi"><Name>voi</Name>
        <Symbols><Symbol id="sym_vp">+</Symbol><Symbol id="sym_vm">-</Symbol></Symbols>
      </SymbolicFeature>
      <SymbolicFeature id="feat_hi"><Name>hi</Name>
        <Symbols><Symbol id="sym_hp">+</Symbol><Symbol id="sym_hm">-</Symbol></Symbols>
      </SymbolicFeature>
    </PhonologicalFeatureSystem>
    <CharacterDefinitionTable id="table1">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="char_a"><Representations><Representation>a</Representation></Representations>
          <FeatureValue feature="feat_voi" symbolValues="sym_vm" />
          <FeatureValue feature="feat_hi" symbolValues="sym_hp" />
        </SegmentDefinition>
        <SegmentDefinition id="char_b"><Representations><Representation>b</Representation></Representations>
          <FeatureValue feature="feat_voi" symbolValues="sym_vp" />
          <FeatureValue feature="feat_hi" symbolValues="sym_hm" />
        </SegmentDefinition>
        <SegmentDefinition id="char_c"><Representations><Representation>c</Representation></Representations>
          <FeatureValue feature="feat_voi" symbolValues="sym_vp" />
          <FeatureValue feature="feat_hi" symbolValues="sym_hp" />
        </SegmentDefinition>
        <SegmentDefinition id="char_x"><Representations><Representation>x</Representation></Representations>
          <FeatureValue feature="feat_voi" symbolValues="sym_vm" />
          <FeatureValue feature="feat_hi" symbolValues="sym_hm" />
        </SegmentDefinition>
      </SegmentDefinitions>
    </CharacterDefinitionTable>
    <NaturalClasses>
      <SegmentNaturalClass id="nc_c"><Name>C</Name>
        <Segment segment="char_c" />
      </SegmentNaturalClass>
    </NaturalClasses>
  </Language>
</HermitCrabInput>
"#;
    let mut g = pg_grammar::load(XML).expect("featured full grammar loads");
    g.deletion_reapplications = 1;
    let a_id = char_def(&g, "char_a").0;
    let b_id = char_def(&g, "char_b").0;
    let nc_c = nat_class(&g, "nc_c");
    for mode in [RewriteMode::Simultaneous, RewriteMode::Iterative] {
        let r = del_rule(
            pat_chars(&g, &["char_a", "char_b"]),
            vec![subrule(
                None,
                Some(Pattern {
                    nodes: vec![PatternNode::Context(ctx(nc_c))],
                }),
            )],
            mode,
            Dir::LeftToRight,
        );
        let input = seg(&g, "xc");
        let pruned = analyze_with(&g, &r, &input, None, true);
        let unpruned = analyze_with(&g, &r, &input, None, false);
        assert_eq!(
            optional_segs(&pruned[0]),
            vec![(a_id, false), (b_id, false)],
            "{mode:?}: no table segment matches both c and a/b"
        );
        assert!(optional_segs(&unpruned[0]).len() >= 6, "{mode:?}");
        assert!(shape_accepts(&pruned[0], &seg(&g, "xabc")));
        assert!(shape_accepts(&pruned[0], &seg(&g, "xc")));
    }
}

#[test]
fn sweep_pruned_accepts_every_synthesized_word_unpruned_accepts() {
    let alphabet = ['a', 'b', 'c', 'x'];
    let mut words = Vec::new();
    let mut buf = String::new();
    fn gen(alphabet: &[char], max_len: usize, buf: &mut String, out: &mut Vec<String>) {
        if !buf.is_empty() {
            out.push(buf.clone());
        }
        if buf.len() == max_len {
            return;
        }
        for &ch in alphabet {
            buf.push(ch);
            gen(alphabet, max_len, buf, out);
            buf.pop();
        }
    }
    gen(&alphabet, 5, &mut buf, &mut words);

    let g = load_tam_grammar(1);
    let rules = [
        tam_rule(&g, RewriteMode::Simultaneous, Dir::LeftToRight),
        tam_rule(&g, RewriteMode::Iterative, Dir::LeftToRight),
        tam_rule(&g, RewriteMode::Iterative, Dir::RightToLeft),
        del_rule(
            pat_chars(&g, &["char_a", "char_a"]),
            vec![subrule(None, Some(pat_chars(&g, &["char_c"])))],
            RewriteMode::Simultaneous,
            Dir::LeftToRight,
        ),
        del_rule(
            pat_chars(&g, &["char_a", "char_b", "char_a"]),
            vec![subrule(None, Some(pat_chars(&g, &["char_c"])))],
            RewriteMode::Simultaneous,
            Dir::LeftToRight,
        ),
        del_rule(
            pat_chars(&g, &["char_a", "char_b"]),
            vec![subrule(
                Some(pat_chars(&g, &["char_a"])),
                Some(pat_chars(&g, &["char_b"])),
            )],
            RewriteMode::Iterative,
            Dir::RightToLeft,
        ),
        del_rule(
            pat_chars(&g, &["char_a", "char_b"]),
            vec![subrule(None, Some(pat_chars(&g, &["char_bnd", "char_a"])))],
            RewriteMode::Simultaneous,
            Dir::LeftToRight,
        ),
        del_rule(
            pat_chars(&g, &["char_a", "char_b"]),
            vec![subrule(
                Some(pat_chars(&g, &["char_x"])),
                Some(pat_chars(&g, &["char_c"])),
            )],
            RewriteMode::Simultaneous,
            Dir::LeftToRight,
        ),
    ];

    for (ri, r) in rules.iter().enumerate() {
        for w in &words {
            let ws = seg(&g, w);
            let synth = synthesize(&g, r, &ws);
            let Some(surface) = synth.first() else {
                continue;
            };
            let unpruned = analyze_with(&g, r, surface, None, false);
            let pruned = analyze_with(&g, r, surface, None, true);
            if let Some(u) = unpruned.first() {
                if shape_accepts(u, &ws) {
                    let p = pruned
                        .first()
                        .unwrap_or_else(|| panic!("rule {ri} word {w}: pruned returned empty"));
                    assert!(
                        shape_accepts(p, &ws),
                        "rule {ri} word {w}: pruned rejected word that unpruned accepted"
                    );
                }
            }
        }
    }
}
