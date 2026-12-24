//! Rewrite apply/unapply on hand-built rules against hand-reasoned expected shapes, cross-checked against the C# `RewriteRuleTests.cs` method each test cites.

#[path = "common/mod.rs"]
mod common;

use common::*;
use pg_featstruct::FeatureStruct;
use pg_grammar_model::chardef::CharDefId;
use pg_grammar_model::model::AnchorSide;
use pg_grammar_model::model::{
    Dir, Grammar, NatClassId, Pattern, PatternNode, RewriteMode, RewriteRuleDef, RewriteSubruleDef,
};
use pg_grammar_model::model::{MprId, MprSet, PRuleId};
use pg_rules::trace::{FailureReason, TraceSink, TraceType, TreeTraceSink};
use pg_shape::{NodeKind, Shape};

// ---- rule builders -----------------------------------------------------------------------------

fn subrule(rhs: Pattern, left: Option<Pattern>, right: Option<Pattern>) -> RewriteSubruleDef {
    RewriteSubruleDef {
        required_pos: None,
        required_mpr: pg_grammar_model::model::MprSet::EMPTY,
        excluded_mpr: pg_grammar_model::model::MprSet::EMPTY,
        rhs,
        left_env: left,
        right_env: right,
        self_opaquing: false, // every rule this file builds is Iterative-mode (`rule()`'s default)
    }
}

fn rule(lhs: Pattern, sr: RewriteSubruleDef) -> RewriteRuleDef {
    RewriteRuleDef {
        xml_id: "test".into(),
        name: None,
        mode: RewriteMode::Iterative,
        dir: Dir::LeftToRight,
        vars: Default::default(),
        lhs,
        subrules: vec![sr],
    }
}

/// `rule`'s direction-parameterized sibling, used only by the LtR/RtL pick-order tests below.
fn rule_dir(lhs: Pattern, sr: RewriteSubruleDef, dir: Dir) -> RewriteRuleDef {
    RewriteRuleDef {
        xml_id: "test-dir".into(),
        name: None,
        mode: RewriteMode::Iterative,
        dir,
        vars: Default::default(),
        lhs,
        subrules: vec![sr],
    }
}

/// `rule`'s multi-subrule, mode-parameterized sibling, used only by the Simultaneous multi-subrule disjunction test below.
fn rule_multi(lhs: Pattern, subrules: Vec<RewriteSubruleDef>, mode: RewriteMode) -> RewriteRuleDef {
    RewriteRuleDef {
        xml_id: "test-multi".into(),
        name: None,
        mode,
        dir: Dir::LeftToRight,
        vars: Default::default(),
        lhs,
        subrules,
    }
}

fn pat_ctx(nc: NatClassId) -> Pattern {
    Pattern {
        nodes: vec![PatternNode::Context(ctx(nc))],
    }
}
fn pat_char(cd: CharDefId) -> Pattern {
    Pattern {
        nodes: vec![PatternNode::CharDef(cd)],
    }
}

/// The interior of a shape as `(NodeKind, char_def, lanes, optional)`.
fn interior(s: &Shape) -> Vec<(NodeKind, u32, Vec<u64>, bool)> {
    (0..s.len())
        .filter(|&i| !matches!(s.kind(i), NodeKind::LeftAnchor | NodeKind::RightAnchor))
        .map(|i| {
            (
                s.kind(i),
                s.char_def(i),
                s.node_lanes(i).to_vec(),
                s.flags(i).is_optional(),
            )
        })
        .collect()
}

fn seg(g: &pg_grammar_model::model::Grammar, word: &str) -> Shape {
    pg_rules::shape_feat::segment_with_features(g, table(g), word).unwrap()
}

fn phonological_lanes<'a>(g: &Grammar, lanes: &'a [u64]) -> &'a [u64] {
    &lanes[..g.phon_features.len()]
}

fn char_feature_lanes(g: &Grammar, xml_id: &str) -> Vec<u64> {
    table(g).get(char_def(g, xml_id)).feature_lanes().to_vec()
}

fn default_probe_grammar() -> Grammar {
    let xml = GRAMMAR_XML
        .replace(
            "<SymbolicFeature id=\"feat_voi\">",
            "<SymbolicFeature id=\"feat_voi\" defaultSymbol=\"sym_vm\">",
        )
        .replacen(
            "          <FeatureValue feature=\"feat_voi\" symbolValues=\"sym_vp\" />\n",
            "",
            1,
        );
    pg_grammar::load(&xml).expect("default probe grammar loads")
}

#[test]
fn defaults_reject_unspecified_rewrite_environment() {
    let g = default_probe_grammar();
    let r = rule(
        pat_char(char_def(&g, "char_t")),
        subrule(
            Pattern::default(),
            Some(pat_ctx(nat_class(&g, "nc_voi"))),
            None,
        ),
    );
    assert!(pg_rules::rewrite::synthesis::synthesize(&g, &r, &seg(&g, "at")).is_empty());
    assert!(!pg_rules::rewrite::synthesis::synthesize(&g, &r, &seg(&g, "dt")).is_empty());
}

#[test]
fn defaults_reject_unspecified_narrow_synthesis_target() {
    let g = default_probe_grammar();
    let mut r = rule(
        pat_ctx(nat_class(&g, "nc_voi")),
        subrule(Pattern::default(), None, None),
    );
    for mode in [RewriteMode::Iterative, RewriteMode::Simultaneous] {
        r.mode = mode;
        assert!(pg_rules::rewrite::synthesis::synthesize(&g, &r, &seg(&g, "a")).is_empty());
        assert!(!pg_rules::rewrite::synthesis::synthesize(&g, &r, &seg(&g, "d")).is_empty());
    }
}

#[test]
fn defaults_reject_unspecified_epenthesis_analysis_target() {
    let g = default_probe_grammar();
    let mut r = rule(
        Pattern::default(),
        subrule(pat_ctx(nat_class(&g, "nc_voi")), None, None),
    );
    for mode in [RewriteMode::Iterative, RewriteMode::Simultaneous] {
        r.mode = mode;
        let out = pg_rules::rewrite::analysis::analyze(&g, &r, &seg(&g, "a"), None);
        assert!(out.is_empty());
        let out = pg_rules::rewrite::analysis::analyze(&g, &r, &seg(&g, "d"), None);
        assert!(out.iter().any(|shape| interior(shape)[0].3));
    }
}

#[test]
fn defaults_reject_unspecified_narrow_analysis_target() {
    let g = default_probe_grammar();
    let r = rule(
        Pattern {
            nodes: vec![
                PatternNode::CharDef(char_def(&g, "char_t")),
                PatternNode::CharDef(char_def(&g, "char_t")),
            ],
        },
        subrule(pat_ctx(nat_class(&g, "nc_voi")), None, None),
    );
    let out = pg_rules::rewrite::analysis::analyze(&g, &r, &seg(&g, "a"), None);
    assert!(out.is_empty());
    let out = pg_rules::rewrite::analysis::analyze(&g, &r, &seg(&g, "d"), None);
    assert!(out.iter().any(|shape| interior(shape).len() > 1));
}

#[test]
fn defaults_apply_when_target_binds_an_alpha_variable() {
    let g = default_probe_grammar();
    let voice = feat(&g, "feat_voi");
    let var = || PatternNode::Context(ctx_var(nat_class(&g, "nc_voi"), voice, 0, true));
    let r = rule(
        Pattern { nodes: vec![var()] },
        subrule(
            Pattern::default(),
            None,
            Some(Pattern { nodes: vec![var()] }),
        ),
    );
    assert!(pg_rules::rewrite::synthesis::synthesize(&g, &r, &seg(&g, "ad")).is_empty());
    assert!(!pg_rules::rewrite::synthesis::synthesize(&g, &r, &seg(&g, "at")).is_empty());
    assert!(pg_rules::rewrite::synthesis::synthesize(&g, &r, &seg(&g, "da")).is_empty());
    assert!(!pg_rules::rewrite::synthesis::synthesize(&g, &r, &seg(&g, "dd")).is_empty());
}

#[test]
fn defaults_apply_to_quantified_right_environment_in_analysis() {
    let g = default_probe_grammar();
    let env = Pattern {
        nodes: vec![PatternNode::Quantifier {
            min: 1,
            max: None,
            children: vec![PatternNode::Context(ctx(nat_class(&g, "nc_voi")))],
        }],
    };
    let r = rule(
        pat_char(char_def(&g, "char_t")),
        subrule(Pattern::default(), None, Some(env)),
    );
    let out = pg_rules::rewrite::analysis::analyze(&g, &r, &seg(&g, "a"), None);
    assert!(out.is_empty());
    let out = pg_rules::rewrite::analysis::analyze(&g, &r, &seg(&g, "d"), None);
    assert!(out.iter().any(|shape| interior(shape).len() > 1));
}

#[test]
fn defaults_allow_matching_the_declared_default_and_absent_default() {
    let xml = GRAMMAR_XML.replacen(
        "          <FeatureValue feature=\"feat_voi\" symbolValues=\"sym_vp\" />\n",
        "",
        1,
    );
    let with_default = pg_grammar::load(&xml.replace(
        "<SymbolicFeature id=\"feat_voi\">",
        "<SymbolicFeature id=\"feat_voi\" defaultSymbol=\"sym_vp\">",
    ))
    .unwrap();
    let r = rule(
        pat_ctx(nat_class(&with_default, "nc_voi")),
        subrule(Pattern::default(), None, None),
    );
    assert!(
        !pg_rules::rewrite::synthesis::synthesize(&with_default, &r, &seg(&with_default, "a"))
            .is_empty()
    );
    let without_default = pg_grammar::load(&xml).unwrap();
    let r = rule(
        pat_ctx(nat_class(&without_default, "nc_voi")),
        subrule(Pattern::default(), None, None),
    );
    // Divergence 129 (partial-feature grammars): a pinned feature the node lacks, with no default, still matches (unification); hc.dll's synthesis subsumption would fail it.
    assert!(!pg_rules::rewrite::synthesis::synthesize(
        &without_default,
        &r,
        &seg(&without_default, "a")
    )
    .is_empty());
}

/// `default_probe_grammar` with `a` authoring `voi` as the full set {+,-} instead of omitting it, a present value C# `UseDefaults` leaves alone; C# verdicts are in docs/research/rewrite-explicit-full-set-csharp-probe.md.
fn full_set_probe_grammar() -> Grammar {
    let xml = GRAMMAR_XML
        .replace(
            "<SymbolicFeature id=\"feat_voi\">",
            "<SymbolicFeature id=\"feat_voi\" defaultSymbol=\"sym_vm\">",
        )
        .replacen(
            "          <FeatureValue feature=\"feat_voi\" symbolValues=\"sym_vp\" />\n",
            "          <FeatureValue feature=\"feat_voi\" symbolValues=\"sym_vp sym_vm\" />\n",
            1,
        );
    pg_grammar::load(&xml).expect("full-set probe grammar loads")
}

#[test]
fn explicit_full_set_unifies_with_environment_and_target_pins_that_an_absent_default_rejects() {
    let absent = default_probe_grammar();
    let full = full_set_probe_grammar();
    for g in [&absent, &full] {
        assert_eq!(
            g.phon_features.default_bits(feat(g, "feat_voi")),
            Some(0b10)
        );
    }
    // Environment unification: voi=+ before t.
    let env_rule = |g: &Grammar| {
        rule(
            pat_char(char_def(g, "char_t")),
            subrule(
                Pattern::default(),
                Some(pat_ctx(nat_class(g, "nc_voi"))),
                None,
            ),
        )
    };
    assert!(pg_rules::rewrite::synthesis::synthesize(
        &absent,
        &env_rule(&absent),
        &seg(&absent, "at")
    )
    .is_empty());
    assert!(
        !pg_rules::rewrite::synthesis::synthesize(&full, &env_rule(&full), &seg(&full, "at"))
            .is_empty()
    );
    // Target unification: delete a voi=+ segment, both modes.
    for mode in [RewriteMode::Iterative, RewriteMode::Simultaneous] {
        let target_rule = |g: &Grammar| {
            let mut r = rule(
                pat_ctx(nat_class(g, "nc_voi")),
                subrule(Pattern::default(), None, None),
            );
            r.mode = mode;
            r
        };
        assert!(pg_rules::rewrite::synthesis::synthesize(
            &absent,
            &target_rule(&absent),
            &seg(&absent, "a")
        )
        .is_empty());
        assert!(!pg_rules::rewrite::synthesis::synthesize(
            &full,
            &target_rule(&full),
            &seg(&full, "a")
        )
        .is_empty());
    }
    // Analysis target unification: an epenthesised voi=+ node.
    let ana_rule = |g: &Grammar| {
        rule(
            Pattern::default(),
            subrule(pat_ctx(nat_class(g, "nc_voi")), None, None),
        )
    };
    assert!(pg_rules::rewrite::analysis::analyze(
        &absent,
        &ana_rule(&absent),
        &seg(&absent, "a"),
        None
    )
    .is_empty());
    assert!(
        !pg_rules::rewrite::analysis::analyze(&full, &ana_rule(&full), &seg(&full, "a"), None)
            .is_empty()
    );
}

#[test]
fn explicit_full_set_keeps_its_whole_set_when_binding_an_alpha_variable() {
    let absent = default_probe_grammar();
    let full = full_set_probe_grammar();
    let rule_for = |g: &Grammar| {
        let voice = feat(g, "feat_voi");
        let var = || PatternNode::Context(ctx_var(nat_class(g, "nc_voi"), voice, 0, true));
        rule(
            Pattern { nodes: vec![var()] },
            subrule(
                Pattern::default(),
                None,
                Some(Pattern { nodes: vec![var()] }),
            ),
        )
    };
    // Absent `a` binds the default -, which disagrees with + on d; explicit {+,-} binds the whole set, which agrees with both.
    assert!(pg_rules::rewrite::synthesis::synthesize(
        &absent,
        &rule_for(&absent),
        &seg(&absent, "ad")
    )
    .is_empty());
    assert!(!pg_rules::rewrite::synthesis::synthesize(
        &absent,
        &rule_for(&absent),
        &seg(&absent, "at")
    )
    .is_empty());
    assert!(
        !pg_rules::rewrite::synthesis::synthesize(&full, &rule_for(&full), &seg(&full, "ad"))
            .is_empty()
    );
    assert!(
        !pg_rules::rewrite::synthesis::synthesize(&full, &rule_for(&full), &seg(&full, "at"))
            .is_empty()
    );
}

/// Pins current behaviour (GH#85): a rule re-derives `explicit_full` from `char_def`, so a featured rewrite's node reads as absent to the next rule; C# keeps it present; docs/research/rewrite-explicit-full-set-csharp-probe.md.
#[test]
fn explicit_full_set_is_dropped_between_rules_once_a_featured_rewrite_cleared_the_char_def() {
    let full = full_set_probe_grammar();
    // Rule 1 changes only `cons` on `a`; `voi` stays the authored full set {+,-}.
    let featured = rule(
        pat_char(char_def(&full, "char_a")),
        subrule(pat_ctx(nat_class(&full, "nc_cons")), None, None),
    );
    // Rule 2 deletes a voi=+ segment, which the explicit full set unifies with and an absent default rejects.
    let reads_default = rule(
        pat_ctx(nat_class(&full, "nc_voi")),
        subrule(Pattern::default(), None, None),
    );
    let input = seg(&full, "a");
    assert!(!pg_rules::rewrite::synthesis::synthesize(&full, &reads_default, &input).is_empty());
    let after = pg_rules::rewrite::synthesis::synthesize(&full, &featured, &input);
    assert_eq!(after.len(), 1);
    assert!(pg_rules::rewrite::synthesis::synthesize(&full, &reads_default, &after[0]).is_empty());
}

// Feature-change: t -> [+voice] / V _ V (C# FeatureSynthesisRewriteSubruleSpec.ApplyRhs / FeatureAnalysisRewriteRuleSpec.Unapply)

fn voicing_rule(g: &pg_grammar_model::model::Grammar) -> RewriteRuleDef {
    rule(
        pat_char(char_def(g, "char_t")),
        subrule(
            pat_ctx(nat_class(g, "nc_voi")),
            Some(pat_ctx(nat_class(g, "nc_vowel"))),
            Some(pat_ctx(nat_class(g, "nc_vowel"))),
        ),
    )
}

#[test]
fn feature_change_synthesis_voices_t_between_vowels() {
    let g = load_probe_grammar();
    let r = voicing_rule(&g);
    // "ata": the medial t is voiced to d's lanes; char_def resets to NO_CHAR_DEF since a feature-changed node's literal identity is no longer authoritative, matching C#'s GetMatchingStrReps re-deriving from FeatureStruct rather than trusting a stale identity.
    let out = pg_rules::rewrite::synthesis::synthesize(&g, &r, &seg(&g, "ata"));
    assert_eq!(out.len(), 1, "rule applied");
    let got = interior(&out[0]);
    assert_eq!(got.len(), 3);
    assert_eq!(
        phonological_lanes(&g, &got[0].2),
        char_feature_lanes(&g, "char_a")
    );
    assert_eq!(
        phonological_lanes(&g, &got[2].2),
        char_feature_lanes(&g, "char_a")
    );
    assert_eq!(
        phonological_lanes(&g, &got[1].2),
        char_feature_lanes(&g, "char_d")
    );
    assert_eq!(
        got[1].1,
        pg_shape::NO_CHAR_DEF,
        "char_def reset: identity now feature-driven, not stale char_t"
    );
}

#[test]
fn feature_change_synthesis_iterates_over_all_targets() {
    let g = load_probe_grammar();
    let r = voicing_rule(&g);
    // "atata": both medial t's are between vowels -> both voiced (iterative application).
    let out = pg_rules::rewrite::synthesis::synthesize(&g, &r, &seg(&g, "atata"));
    let got = interior(&out[0]);
    let lanes: Vec<Vec<u64>> = got
        .iter()
        .map(|x| phonological_lanes(&g, &x.2).to_vec())
        .collect();
    assert_eq!(
        lanes,
        vec![
            char_feature_lanes(&g, "char_a"),
            char_feature_lanes(&g, "char_d"),
            char_feature_lanes(&g, "char_a"),
            char_feature_lanes(&g, "char_d"),
            char_feature_lanes(&g, "char_a"),
        ]
    );
}

#[test]
fn feature_change_synthesis_needs_both_environments() {
    let g = load_probe_grammar();
    let r = voicing_rule(&g);
    // "at": t has a left vowel but no right vowel -> right env fails -> rule does not apply.
    let out = pg_rules::rewrite::synthesis::synthesize(&g, &r, &seg(&g, "at"));
    assert!(out.is_empty(), "no right-hand vowel: rule must not fire");
}

#[test]
fn feature_change_analysis_underspecifies_voice() {
    let g = load_probe_grammar();
    let r = voicing_rule(&g);
    // Analyze "ada": Unapply underspecifies the changed voice feature to the full mask (0b11) so lexical lookup can match either t or d.
    let out = pg_rules::rewrite::analysis::analyze(&g, &r, &seg(&g, "ada"), None);
    assert_eq!(out.len(), 1, "unapplied");
    let got = interior(&out[0]);
    assert_eq!(
        phonological_lanes(&g, &got[1].2),
        vec![0b01, 0b11, 0b01],
        "d -> [cons+, voi underspecified, Type=Segment]"
    );
}

#[test]
fn feature_change_round_trip_recovers_superset() {
    let g = load_probe_grammar();
    let r = voicing_rule(&g);
    let orig = seg(&g, "ata");
    let synth = pg_rules::rewrite::synthesis::synthesize(&g, &r, &orig)
        .pop()
        .unwrap();
    let ana = pg_rules::rewrite::analysis::analyze(&g, &r, &synth, None)
        .pop()
        .unwrap();
    // The analyzed medial node must unify with the original t (superset containment).
    let ana_mid = &interior(&ana)[1].2;
    let orig_mid = &interior(&orig)[1].2;
    assert!(
        pg_featstruct::flat_unifiable(ana_mid, orig_mid),
        "analysis {ana_mid:?} must be a superset of original {orig_mid:?}"
    );
}

// Analysis feature-reversal uses C#'s AntiFeatureStruct negation (L ∪ R via mask & !bits), not a blanket full-unconstrain; needs a >=3-symbol feature since a 2-symbol feature's negation always degenerates to full_mask. C# analog: RewriteRuleTests.CommonFeatureRules.

fn place_rule(g: &pg_grammar_model::model::Grammar) -> RewriteRuleDef {
    // p -> [vel] (place feature), no environment (fires unconditionally).
    rule(
        pat_char(char_def(g, "char_p")),
        subrule(pat_ctx(nat_class(g, "nc_vel")), None, None),
    )
}

#[test]
fn feature_change_analysis_reversal_excludes_the_third_symbol() {
    let g = common::load_anti_fs_grammar();
    let r = place_rule(&g);
    // Analyze "k": reversal sets place to {lab, vel} (L ∪ R), never the full-unconstrained {lab, cor, vel} — "cor" was never a possible value on either side and must stay excluded.
    let out = pg_rules::rewrite::analysis::analyze(&g, &r, &seg(&g, "k"), None);
    assert_eq!(out.len(), 1, "unapplied");
    let place = feat(&g, "feat_place").0 as usize;
    let lab = 0b001u64;
    let cor = 0b010u64;
    let vel = 0b100u64;
    let got = interior(&out[0])[0].2[place];
    assert_eq!(
        got,
        lab | vel,
        "place must be {{lab, vel}} (L ∪ R), excluding the untouched 'cor' symbol"
    );
    assert_ne!(
        got,
        lab | cor | vel,
        "must NOT be the old full-unconstrain bug"
    );
}

// Deletion: t -> 0 / a _ a (C# NarrowSynthesisRewriteSubruleSpec.ApplyRhs / NarrowAnalysisRewriteRuleSpec.Unapply, reapply=Deletion)

fn deletion_rule(g: &pg_grammar_model::model::Grammar) -> RewriteRuleDef {
    rule(
        pat_char(char_def(g, "char_t")),
        subrule(
            Pattern::default(), // empty RHS => deletion
            Some(pat_ctx(nat_class(g, "nc_vowel"))),
            Some(pat_ctx(nat_class(g, "nc_vowel"))),
        ),
    )
}

#[test]
fn deletion_synthesis_removes_t_between_vowels() {
    let g = load_probe_grammar();
    let r = deletion_rule(&g);
    // "ata" -> "aa": the medial t (RHS empty) is deleted.
    let out = pg_rules::rewrite::synthesis::synthesize(&g, &r, &seg(&g, "ata"));
    let got = interior(&out[0]);
    assert_eq!(got.len(), 2, "t deleted");
    assert_eq!(
        got.iter()
            .map(|x| phonological_lanes(&g, &x.2).to_vec())
            .collect::<Vec<_>>(),
        vec![
            char_feature_lanes(&g, "char_a"),
            char_feature_lanes(&g, "char_a"),
        ]
    );
}

#[test]
fn deletion_analysis_reinserts_optional_t() {
    let g = load_probe_grammar();
    let r = deletion_rule(&g);
    // Analyze "aa": NarrowAnalysis re-inserts the deleted t as OPTIONAL, so lexical lookup can recover both "aa" and "ata".
    let out = pg_rules::rewrite::analysis::analyze(&g, &r, &seg(&g, "aa"), None);
    let got = interior(&out[0]);
    assert_eq!(got.len(), 3, "optional t re-inserted");
    assert_eq!(
        phonological_lanes(&g, &got[1].2),
        char_feature_lanes(&g, "char_t"),
        "re-inserted segment is t"
    );
    assert!(got[1].3, "re-inserted deletion segment is OPTIONAL");
    assert!(!got[0].3 && !got[2].3, "the vowels stay non-optional");
}

#[test]
fn deletion_round_trip_recovers_original() {
    let g = load_probe_grammar();
    let r = deletion_rule(&g);
    let synth = pg_rules::rewrite::synthesis::synthesize(&g, &r, &seg(&g, "ata"))
        .pop()
        .unwrap(); // "aa"
    let ana = pg_rules::rewrite::analysis::analyze(&g, &r, &synth, None)
        .pop()
        .unwrap(); // "a(t)a"
                   // Taking the optional t recovers the original interior a t a.
    let got = interior(&ana);
    assert_eq!(got.len(), 3);
    assert_eq!(
        phonological_lanes(&g, &got[1].2),
        char_feature_lanes(&g, "char_t")
    );
    assert!(got[1].3, "optional");
}

// Word-initial deletion: t -> 0 / # _ a — the word-initial gap must be a matchable analysis-unapply site, not just "after each segment".

fn word_initial_deletion_rule(g: &pg_grammar_model::model::Grammar) -> RewriteRuleDef {
    rule(
        pat_char(char_def(g, "char_t")),
        subrule(
            Pattern::default(), // empty RHS => deletion
            Some(Pattern {
                nodes: vec![PatternNode::Anchor(AnchorSide::Left)],
            }),
            Some(pat_ctx(nat_class(g, "nc_vowel"))),
        ),
    )
}

#[test]
fn word_initial_deletion_synthesis_removes_leading_t() {
    let g = load_probe_grammar();
    let r = word_initial_deletion_rule(&g);
    // "ta" -> "a": the word-initial t (before the vowel a) is deleted.
    let out = pg_rules::rewrite::synthesis::synthesize(&g, &r, &seg(&g, "ta"));
    assert_eq!(out.len(), 1, "rule applied");
    let got = interior(&out[0]);
    assert_eq!(got.len(), 1, "t deleted");
    assert_eq!(
        phonological_lanes(&g, &got[0].2),
        char_feature_lanes(&g, "char_a")
    );
}

#[test]
fn word_initial_deletion_analysis_reinserts_optional_t_at_word_start() {
    let g = load_probe_grammar();
    let r = word_initial_deletion_rule(&g);
    // Analyze "a": ana_narrow treats the shape's own left-anchor node as a legitimate deletion-unapply site, matching C#'s RewriteRuleSpec.MatchSubrule _isTargetEmpty branch.
    let out = pg_rules::rewrite::analysis::analyze(&g, &r, &seg(&g, "a"), None);
    assert_eq!(out.len(), 1, "unapplied");
    let got = interior(&out[0]);
    assert_eq!(got.len(), 2, "optional t re-inserted before the vowel");
    assert_eq!(
        phonological_lanes(&g, &got[0].2),
        char_feature_lanes(&g, "char_t"),
        "re-inserted segment is t"
    );
    assert!(got[0].3, "re-inserted deletion segment is OPTIONAL");
    assert_eq!(
        phonological_lanes(&g, &got[1].2),
        char_feature_lanes(&g, "char_a")
    );
    assert!(!got[1].3, "the vowel stays non-optional");
}

#[test]
fn word_initial_deletion_round_trip_recovers_original() {
    let g = load_probe_grammar();
    let r = word_initial_deletion_rule(&g);
    let synth = pg_rules::rewrite::synthesis::synthesize(&g, &r, &seg(&g, "ta"))
        .pop()
        .unwrap(); // "a"
    let ana = pg_rules::rewrite::analysis::analyze(&g, &r, &synth, None)
        .pop()
        .unwrap(); // "(t)a"
    let got = interior(&ana);
    assert_eq!(got.len(), 2);
    assert_eq!(
        phonological_lanes(&g, &got[0].2),
        char_feature_lanes(&g, "char_t")
    );
    assert!(got[0].3, "optional");
}

// Narrowing (RHS non-empty, LHS/RHS node counts differ): tt -> n / a _ a (C# NarrowSynthesisRewriteSubruleSpec.ApplyRhs); the inserted RHS must be non-optional, only dirty, so it can never be treated as skippable downstream.

fn narrowing_rule(g: &pg_grammar_model::model::Grammar) -> RewriteRuleDef {
    rule(
        Pattern {
            nodes: vec![
                PatternNode::CharDef(char_def(g, "char_t")),
                PatternNode::CharDef(char_def(g, "char_t")),
            ],
        },
        subrule(
            pat_char(char_def(g, "char_n")),
            Some(pat_ctx(nat_class(g, "nc_vowel"))),
            Some(pat_ctx(nat_class(g, "nc_vowel"))),
        ),
    )
}

#[test]
fn narrow_synthesis_replacement_segment_is_not_optional() {
    let g = load_probe_grammar();
    let r = narrowing_rule(&g);
    // "atta" -> "ana": genuine narrowing (2 LHS nodes to 1 RHS node) via the RHS insertion path; the coalesced "n" must not be OPTIONAL, matching C#'s AddAfter/SetDirty split which never conflates the two flags.
    let out = pg_rules::rewrite::synthesis::synthesize(&g, &r, &seg(&g, "atta"));
    assert_eq!(out.len(), 1, "rule applied");
    let got = interior(&out[0]);
    assert_eq!(got.len(), 3, "tt coalesced to a single n");
    assert_eq!(
        phonological_lanes(&g, &got[0].2),
        char_feature_lanes(&g, "char_a"),
        "left a unchanged"
    );
    assert_eq!(
        phonological_lanes(&g, &got[2].2),
        char_feature_lanes(&g, "char_a"),
        "right a unchanged"
    );
    assert_eq!(got[1].1, char_def(&g, "char_n").0, "coalesced segment is n");
    assert_eq!(
        phonological_lanes(&g, &got[1].2),
        char_feature_lanes(&g, "char_d"),
        "n shares d's [cons+, voi+] lanes"
    );
    assert!(
        !got[1].3,
        "the narrowed RHS segment must NOT be optional (R1)"
    );
}

// Narrowing RHS alpha-variable resolution: the synthesis RHS build resolves an alpha variable bound from a merged LHS segment instead of leaving it fully unconstrained. C# analog: RewriteRuleTests.AlphaVariableRules x MergeRules.

fn merge_with_alpha_voice_rule(g: &pg_grammar_model::model::Grammar) -> RewriteRuleDef {
    let voi = feat(g, "feat_voi");
    // [C, var1=voice] [C] -> [C, var1=voice]: two consonants merge to one whose voice comes from the first LHS node's captured value via alpha var 1.
    rule(
        Pattern {
            nodes: vec![
                PatternNode::Context(ctx_var(nat_class(g, "nc_cons"), voi, 1, true)),
                PatternNode::Context(ctx(nat_class(g, "nc_cons"))),
            ],
        },
        subrule(
            Pattern {
                nodes: vec![PatternNode::Context(ctx_var(
                    nat_class(g, "nc_cons"),
                    voi,
                    1,
                    true,
                ))],
            },
            None,
            None,
        ),
    )
}

#[test]
fn narrow_synthesis_resolves_rhs_alpha_variable_from_lhs() {
    let g = load_probe_grammar();
    let r = merge_with_alpha_voice_rule(&g);
    // "td" -> coalesces to one consonant whose voice comes from the captured first LHS node via alpha var 1, not the unresolved full-mask default nc_cons alone would leave it at.
    let out = pg_rules::rewrite::synthesis::synthesize(&g, &r, &seg(&g, "td"));
    assert_eq!(out.len(), 1, "rule applied");
    let got = interior(&out[0]);
    assert_eq!(got.len(), 1, "coalesced to a single consonant");
    assert_eq!(
        phonological_lanes(&g, &got[0].2),
        char_feature_lanes(&g, "char_t"),
        "voice resolved from the captured LHS var ('t'), not left unconstrained"
    );
}

// Epenthesis: 0 -> t / a _ a (C# EpenthesisSynthesisRewriteSubruleSpec.ApplyRhs / EpenthesisAnalysisRewriteRuleSpec.Unapply)

fn epenthesis_rule(g: &pg_grammar_model::model::Grammar) -> RewriteRuleDef {
    rule(
        Pattern::default(), // empty LHS => epenthesis
        subrule(
            pat_char(char_def(g, "char_t")),
            Some(pat_ctx(nat_class(g, "nc_vowel"))),
            Some(pat_ctx(nat_class(g, "nc_vowel"))),
        ),
    )
}

#[test]
fn epenthesis_synthesis_inserts_t_between_vowels() {
    let g = load_probe_grammar();
    let r = epenthesis_rule(&g);
    // "aa" -> "ata": a t is inserted in the vowel-vowel gap.
    let out = pg_rules::rewrite::synthesis::synthesize(&g, &r, &seg(&g, "aa"));
    let got = interior(&out[0]);
    assert_eq!(got.len(), 3, "one segment epenthesized");
    assert_eq!(
        got.iter()
            .map(|x| phonological_lanes(&g, &x.2).to_vec())
            .collect::<Vec<_>>(),
        vec![
            char_feature_lanes(&g, "char_a"),
            char_feature_lanes(&g, "char_t"),
            char_feature_lanes(&g, "char_a"),
        ]
    );
    assert!(!got[1].3, "synthesized epenthetic segment is not optional");
}

#[test]
fn epenthesis_synthesis_word_initial_site() {
    let g = load_probe_grammar();
    // 0 -> t / # _ a: the word-initial gap is an ordinary application site, since an empty-LHS pattern matches the shape's own left-anchor annotation, matching C#'s RewriteRuleSpec.MatchSubrule _isTargetEmpty branch.
    let r = rule(
        Pattern::default(),
        subrule(
            pat_char(char_def(&g, "char_t")),
            Some(Pattern {
                nodes: vec![PatternNode::Anchor(AnchorSide::Left)],
            }),
            Some(pat_ctx(nat_class(&g, "nc_vowel"))),
        ),
    );
    // "aa" -> "taa": fires only at the word-initial gap; elsewhere the left/right environments can't both hold, so there's no medial double-firing.
    let out = pg_rules::rewrite::synthesis::synthesize(&g, &r, &seg(&g, "aa"));
    assert_eq!(out.len(), 1, "rule applied");
    let got = interior(&out[0]);
    assert_eq!(
        got.iter()
            .map(|x| phonological_lanes(&g, &x.2).to_vec())
            .collect::<Vec<_>>(),
        vec![
            char_feature_lanes(&g, "char_t"),
            char_feature_lanes(&g, "char_a"),
            char_feature_lanes(&g, "char_a"),
        ],
        "t inserted word-initially, exactly once"
    );
}

#[test]
fn epenthesis_analysis_marks_epenthetic_segment_optional() {
    let g = load_probe_grammar();
    let r = epenthesis_rule(&g);
    // Analyze "ata": the medial t is marked OPTIONAL (EpenthesisAnalysis.Unapply) rather than deleted.
    let out = pg_rules::rewrite::analysis::analyze(&g, &r, &seg(&g, "ata"), None);
    let got = interior(&out[0]);
    assert_eq!(got.len(), 3);
    assert!(got[1].3, "epenthetic t marked OPTIONAL on unapply");
    assert_eq!(
        phonological_lanes(&g, &got[1].2),
        char_feature_lanes(&g, "char_t")
    );
}

#[test]
fn epenthesis_analysis_multi_node_target_matches_document_order() {
    let g = load_probe_grammar();
    // 0 -> t d: the analysis matcher runs reversed, but compile_lane_fst reorders so an RtL matcher still matches the pattern's document-order substring ("td"), not its reversal.
    let r = rule(
        Pattern::default(),
        subrule(
            Pattern {
                nodes: vec![
                    PatternNode::CharDef(char_def(&g, "char_t")),
                    PatternNode::CharDef(char_def(&g, "char_d")),
                ],
            },
            None,
            None,
        ),
    );
    // "tda": the document-order substring t,d at (0,2) is marked optional; the final a is not.
    let out = pg_rules::rewrite::analysis::analyze(&g, &r, &seg(&g, "tda"), None);
    assert_eq!(out.len(), 1, "unapply fired on the document-order match");
    let got = interior(&out[0]);
    assert_eq!(
        got.iter().map(|x| x.3).collect::<Vec<_>>(),
        vec![true, true, false],
        "t,d marked optional (document order), a untouched"
    );
    // "dta" contains only the REVERSED sequence d,t — C# would not match it, and neither may we.
    let out = pg_rules::rewrite::analysis::analyze(&g, &r, &seg(&g, "dta"), None);
    assert!(
        out.is_empty(),
        "reversed physical sequence must NOT match the analysis target"
    );
}

#[test]
fn epenthesis_round_trip_recovers_superset() {
    let g = load_probe_grammar();
    let r = epenthesis_rule(&g);
    let synth = pg_rules::rewrite::synthesis::synthesize(&g, &r, &seg(&g, "aa"))
        .pop()
        .unwrap(); // "ata"
    let ana = pg_rules::rewrite::analysis::analyze(&g, &r, &synth, None)
        .pop()
        .unwrap(); // "a(t)a"
                   // Skipping the optional t recovers the original "aa".
    let got = interior(&ana);
    assert!(got[1].3, "optional t: skipping it recovers the original aa");
}

// Width-mismatch guard: a multi-node LHS abutting a BoundaryMarker can let a nondeterministic FST match transparently skip an Optional segment and report an ENTIRE_MATCH span wider than the compiled pattern; no existing C# test exercises this combination.

/// Re-flags the interior node at interior_idx as OPTIONAL (delete+reinsert, mirroring MutShape::to_shape) — builds the fixture where an Optional real segment, not just a boundary, can widen an ENTIRE_MATCH span.
fn mark_optional(shape: &Shape, interior_idx: usize) -> Shape {
    let idx = interior_idx + 1; // +1 for the left anchor
    let char_def = shape.char_def(idx);
    let lanes = shape.node_lanes(idx).to_vec();
    let mut m = pg_shape::ShapeBuilder::from_shape(shape);
    m.delete(idx);
    m.insert(
        idx,
        NodeKind::Segment,
        char_def,
        pg_shape::NodeFlags(pg_shape::NodeFlags::OPTIONAL),
        &lanes,
    );
    m.freeze()
}

fn double_t_feature_change_rule(g: &pg_grammar_model::model::Grammar) -> RewriteRuleDef {
    // tt -> [+voice][+voice]: a 2-node LHS/RHS feature-change rule with no environment.
    rule(
        Pattern {
            nodes: vec![
                PatternNode::CharDef(char_def(g, "char_t")),
                PatternNode::CharDef(char_def(g, "char_t")),
            ],
        },
        subrule(
            Pattern {
                nodes: vec![
                    PatternNode::Context(ctx(nat_class(g, "nc_voi"))),
                    PatternNode::Context(ctx(nat_class(g, "nc_voi"))),
                ],
            },
            None,
            None,
        ),
    )
}

#[test]
fn feature_change_synthesis_rejects_an_over_wide_optional_skip_span() {
    let g = load_probe_grammar();
    let r = double_t_feature_change_rule(&g);
    // "tat" with the medial 'a' re-flagged OPTIONAL: pg_fst's Optional-skip mechanism (Transduce::advance) can skip a real Segment-kind Optional node exactly as it would a boundary, so the only span all_spans reports is the over-wide [0,3), with no width-correct "tt" span at all.
    let base = seg(&g, "tat");
    let input = mark_optional(&base, 1);
    let out = pg_rules::rewrite::synthesis::synthesize(&g, &r, &input);
    // No width-correct "tt" span exists once 'a' is excluded, so the guard rejects the only (over-wide) candidate; the regression check is that this returns instead of panicking.
    assert!(
        out.is_empty(),
        "no width-correct match exists; the over-wide span must be rejected, not applied"
    );
}

fn double_t_narrow_rule(g: &pg_grammar_model::model::Grammar) -> RewriteRuleDef {
    // tt -> n (narrowing: 2 LHS nodes coalesce to 1 RHS node), no environment.
    rule(
        Pattern {
            nodes: vec![
                PatternNode::CharDef(char_def(g, "char_t")),
                PatternNode::CharDef(char_def(g, "char_t")),
            ],
        },
        subrule(pat_char(char_def(g, "char_n")), None, None),
    )
}

#[test]
fn narrow_synthesis_rejects_an_over_wide_optional_skip_span() {
    let g = load_probe_grammar();
    let r = double_t_narrow_rule(&g);
    // Same fixture as the feature rewrite sibling above; without the width guard, narrowing deletion would swallow the over-wide [0,3) span's extra node ('a') along with the two real targets.
    let base = seg(&g, "tat");
    let input = mark_optional(&base, 1);
    let out = pg_rules::rewrite::synthesis::synthesize(&g, &r, &input);
    assert!(
        out.is_empty(),
        "no width-correct match exists; the over-wide span must be rejected, not applied"
    );
}

// Direction-aware Iterative pick order: matching C#'s IterativePhonologicalPatternRule.Apply, a LeftToRight rule must find its leftmost remaining candidate first and a RightToLeft rule its rightmost, never both directions picking the same leftmost match.

fn double_t_narrow_rule_dir(g: &pg_grammar_model::model::Grammar, dir: Dir) -> RewriteRuleDef {
    rule_dir(
        Pattern {
            nodes: vec![
                PatternNode::CharDef(char_def(g, "char_t")),
                PatternNode::CharDef(char_def(g, "char_t")),
            ],
        },
        subrule(pat_char(char_def(g, "char_n")), None, None),
        dir,
    )
}

#[test]
fn narrow_synthesis_pick_order_witness_leftmost_then_rightmost() {
    // tt -> n on "ttt": the raw FST reports two overlapping candidates sharing the middle node, (t0,t1) and (t1,t2), so which one an Iterative loop merges first determines which single t survives unmerged.
    let g = load_probe_grammar();

    let ltr = pg_rules::rewrite::synthesis::synthesize(
        &g,
        &double_t_narrow_rule_dir(&g, Dir::LeftToRight),
        &seg(&g, "ttt"),
    );
    assert_eq!(ltr.len(), 1, "LtR: rule applied");
    let got = interior(&ltr[0]);
    assert_eq!(got.len(), 2, "one pair merged, one t left over");
    assert_eq!(
        (got[0].1, got[1].1),
        (char_def(&g, "char_n").0, char_def(&g, "char_t").0),
        "LtR merges the LEFTMOST pair (t0,t1) -> n t"
    );

    let rtl = pg_rules::rewrite::synthesis::synthesize(
        &g,
        &double_t_narrow_rule_dir(&g, Dir::RightToLeft),
        &seg(&g, "ttt"),
    );
    assert_eq!(rtl.len(), 1, "RtL: rule applied");
    let got = interior(&rtl[0]);
    assert_eq!(got.len(), 2, "one pair merged, one t left over");
    assert_eq!(
        (got[0].1, got[1].1),
        (char_def(&g, "char_t").0, char_def(&g, "char_n").0),
        "RtL merges the RIGHTMOST pair (t1,t2) -> t n -- the MIRROR IMAGE of LtR, not the same \
         result under both directions (the pre-fix bug)"
    );
}

#[test]
fn narrow_synthesis_pick_order_with_environment_changes_final_result() {
    // t t -> n / _ t on "tttt": the environment eliminates the (t2,t3) window in either direction, leaving two overlapping env-satisfying candidates, (t0,t1) and (t1,t2), for direction to arbitrate.
    let g = load_probe_grammar();
    let env_rule = |dir: Dir| {
        rule_dir(
            Pattern {
                nodes: vec![
                    PatternNode::CharDef(char_def(&g, "char_t")),
                    PatternNode::CharDef(char_def(&g, "char_t")),
                ],
            },
            subrule(
                pat_char(char_def(&g, "char_n")),
                None,
                Some(pat_char(char_def(&g, "char_t"))),
            ),
            dir,
        )
    };
    let cds = |shape: &Shape| -> Vec<u32> { interior(shape).iter().map(|n| n.1).collect() };

    let ltr =
        pg_rules::rewrite::synthesis::synthesize(&g, &env_rule(Dir::LeftToRight), &seg(&g, "tttt"));
    assert_eq!(ltr.len(), 1, "LtR: rule applied");
    assert_eq!(
        cds(&ltr[0]),
        vec![
            char_def(&g, "char_n").0,
            char_def(&g, "char_t").0,
            char_def(&g, "char_t").0,
        ],
        "LtR merges the LEFTMOST env-satisfying pair (t0,t1) -> n t t"
    );

    let rtl =
        pg_rules::rewrite::synthesis::synthesize(&g, &env_rule(Dir::RightToLeft), &seg(&g, "tttt"));
    assert_eq!(rtl.len(), 1, "RtL: rule applied");
    assert_eq!(
        cds(&rtl[0]),
        vec![
            char_def(&g, "char_t").0,
            char_def(&g, "char_n").0,
            char_def(&g, "char_t").0,
        ],
        "RtL merges the RIGHTMOST env-satisfying pair (t1,t2) -> t n t -- a DIFFERENT final surface \
         from LtR, driven jointly by direction and a real (non-vacuous) environment"
    );
}

fn double_t_feature_change_rule_dir(
    g: &pg_grammar_model::model::Grammar,
    dir: Dir,
) -> RewriteRuleDef {
    rule_dir(
        Pattern {
            nodes: vec![
                PatternNode::CharDef(char_def(g, "char_t")),
                PatternNode::CharDef(char_def(g, "char_t")),
            ],
        },
        subrule(
            Pattern {
                nodes: vec![
                    PatternNode::Context(ctx(nat_class(g, "nc_voi"))),
                    PatternNode::Context(ctx(nat_class(g, "nc_voi"))),
                ],
            },
            None,
            None,
        ),
        dir,
    )
}

#[test]
fn feature_change_analysis_pick_order_depends_on_direction() {
    // The analysis counterpart (ana_feature): AnalysisRewriteRule's own matcher direction is the OPPOSITE of rule.dir, so un-application is the mirror image of application, not a copy of it — a LeftToRight-declared rule's analysis scans right-to-left and vice versa.
    let g = load_probe_grammar();
    let unconstrained_voi = vec![0b01u64, 0b11, 0b01]; // cons+ (from d), voi now full-mask (t|d)

    let out_ltr = pg_rules::rewrite::analysis::analyze(
        &g,
        &double_t_feature_change_rule_dir(&g, Dir::LeftToRight),
        &seg(&g, "ddd"),
        None,
    );
    assert_eq!(out_ltr.len(), 1, "LtR-declared rule: unapplied");
    let got = interior(&out_ltr[0]);
    assert_eq!(got.len(), 3);
    assert_eq!(
        phonological_lanes(&g, &got[0].2),
        char_feature_lanes(&g, "char_d"),
        "leftmost d untouched -- a LtR-declared rule's analysis scans RtL"
    );
    assert_eq!(
        phonological_lanes(&g, &got[1].2),
        unconstrained_voi,
        "middle d unapplied (part of the rightmost pair)"
    );
    assert_eq!(
        phonological_lanes(&g, &got[2].2),
        unconstrained_voi,
        "rightmost d unapplied (part of the rightmost pair)"
    );

    let out_rtl = pg_rules::rewrite::analysis::analyze(
        &g,
        &double_t_feature_change_rule_dir(&g, Dir::RightToLeft),
        &seg(&g, "ddd"),
        None,
    );
    assert_eq!(out_rtl.len(), 1, "RtL-declared rule: unapplied");
    let got = interior(&out_rtl[0]);
    assert_eq!(got.len(), 3);
    assert_eq!(
        phonological_lanes(&g, &got[0].2),
        unconstrained_voi,
        "leftmost d unapplied (part of the leftmost pair)"
    );
    assert_eq!(
        phonological_lanes(&g, &got[1].2),
        unconstrained_voi,
        "middle d unapplied (part of the leftmost pair)"
    );
    assert_eq!(
        phonological_lanes(&g, &got[2].2),
        char_feature_lanes(&g, "char_d"),
        "rightmost d untouched -- a RtL-declared rule's analysis scans LtR"
    );
}

// Anchor environment: t -> [+voice] / a _ # (C# AnchorRules — a word-boundary right environment)

#[test]
fn feature_change_word_final_anchor_environment() {
    let g = load_probe_grammar();
    // t -> [+voi] / a _ #  (voice a t only word-finally).
    let r = rule(
        pat_char(char_def(&g, "char_t")),
        subrule(
            pat_ctx(nat_class(&g, "nc_voi")),
            Some(pat_ctx(nat_class(&g, "nc_vowel"))),
            Some(Pattern {
                nodes: vec![PatternNode::Anchor(AnchorSide::Right)],
            }),
        ),
    );
    // "at": t is word-final and preceded by a vowel -> voiced.
    let out = pg_rules::rewrite::synthesis::synthesize(&g, &r, &seg(&g, "at"));
    assert_eq!(out.len(), 1, "word-final t voiced");
    let got = interior(&out[0]);
    assert_eq!(
        phonological_lanes(&g, &got[1].2),
        char_feature_lanes(&g, "char_d")
    );

    // "ata": the t is NOT word-final (an a follows) -> rule must not fire.
    let out2 = pg_rules::rewrite::synthesis::synthesize(&g, &r, &seg(&g, "ata"));
    assert!(
        out2.is_empty(),
        "medial t is not word-final: no application"
    );
}

// Simultaneous disjunction selects the first matching subrule at each site.

/// Two Simultaneous subrules over nc_cons: subrule 1 voices before another consonant, subrule 2 is an unconditional catch-all — on "td", both environments hold at position 0, a genuine same-position overlap; only subrule 2 can apply at position 1.
fn disjunctive_simultaneous_rule(g: &pg_grammar_model::model::Grammar) -> RewriteRuleDef {
    rule_multi(
        pat_ctx(nat_class(g, "nc_cons")),
        vec![
            subrule(
                pat_ctx(nat_class(g, "nc_voi")),
                None,
                Some(pat_ctx(nat_class(g, "nc_cons"))),
            ),
            subrule(pat_ctx(nat_class(g, "nc_t")), None, None),
        ],
        RewriteMode::Simultaneous,
    )
}

#[test]
fn simultaneous_multi_subrule_disjunction_first_subrule_wins_at_overlapping_position() {
    let g = load_probe_grammar();
    let r = disjunctive_simultaneous_rule(&g);
    // Both subrules match the first position; C# selects the first one.
    let out = pg_rules::rewrite::synthesis::synthesize(&g, &r, &seg(&g, "td"));
    assert_eq!(out.len(), 1, "rule applied");
    let got = interior(&out[0]);
    assert_eq!(
        got.len(),
        2,
        "no nodes added/removed (Feature-kind rewrite)"
    );
    assert_eq!(
        phonological_lanes(&g, &got[0].2),
        char_feature_lanes(&g, "char_d"),
        "position 0: the first matching subrule wins"
    );
    assert_eq!(
        phonological_lanes(&g, &got[1].2),
        char_feature_lanes(&g, "char_t"),
        "position 1: only subrule 2's catch-all applies (subrule 1's RightEnvironment fails at \
         word end), forcing 'd' to t's exact (voiceless) lanes"
    );
}

// Simultaneous narrowing selects every site from the original shape.

fn simultaneous_narrowing_rule(g: &pg_grammar_model::model::Grammar) -> RewriteRuleDef {
    // tt -> n / V _ V, tagged Simultaneous — the Iterative form of this same rule is narrowing_rule, tested elsewhere via a single site.
    rule_multi(
        Pattern {
            nodes: vec![
                PatternNode::CharDef(char_def(g, "char_t")),
                PatternNode::CharDef(char_def(g, "char_t")),
            ],
        },
        vec![subrule(
            pat_char(char_def(g, "char_n")),
            Some(pat_ctx(nat_class(g, "nc_vowel"))),
            Some(pat_ctx(nat_class(g, "nc_vowel"))),
        )],
        RewriteMode::Simultaneous,
    )
}

#[test]
fn simultaneous_narrow_synthesis_merges_two_non_overlapping_sites_in_one_pass() {
    let g = load_probe_grammar();
    let r = simultaneous_narrowing_rule(&g);
    // Both non-overlapping targets are selected before either is changed.
    let out = pg_rules::rewrite::synthesis::synthesize(&g, &r, &seg(&g, "attatta"));
    assert_eq!(out.len(), 1, "rule applied");
    let got = interior(&out[0]);
    assert_eq!(
        got.len(),
        5,
        "both tt pairs coalesced to a single n each (7 nodes -> 5)"
    );
    assert_eq!(
        got.iter()
            .map(|x| phonological_lanes(&g, &x.2).to_vec())
            .collect::<Vec<_>>(),
        vec![
            char_feature_lanes(&g, "char_a"),
            char_feature_lanes(&g, "char_d"),
            char_feature_lanes(&g, "char_a"),
            char_feature_lanes(&g, "char_d"),
            char_feature_lanes(&g, "char_a"),
        ],
        "\"anana\": both non-overlapping tt sites narrowed in one Simultaneous pass"
    );
    for (i, node) in got.iter().enumerate() {
        if i % 2 == 1 {
            assert_eq!(
                node.1,
                char_def(&g, "char_n").0,
                "narrowed segment at index {i} is n"
            );
            assert!(
                !node.3,
                "the narrowed RHS segment must NOT be optional (same invariant as iterative narrowing)"
            );
        }
    }
}

// Phonological rule tracing: synthesize_with_mpr_traced/analyze_traced's subrule outcome side channel, Pattern fallback, the three gate reasons, and the multi-subrule readout order/early-stop, matching C#'s SynthesisRewriteRule.Apply.

fn children_of(
    sink: &TreeTraceSink,
    h: pg_rules::trace::TraceHandle,
) -> Vec<pg_rules::trace::TraceHandle> {
    sink.node(h).children.clone()
}

#[test]
fn traced_synthesis_pattern_fallback_when_nothing_matches() {
    let g = load_probe_grammar();
    let r = voicing_rule(&g);
    let sink = TreeTraceSink::new();
    let root = sink.generate_words();
    // "aaa": no "t" anywhere, so subrule 0's LHS never matches — the generic Pattern fallback, since this rule declares no MPR/POS restriction.
    let out = pg_rules::rewrite::synthesis::synthesize_with_mpr_traced(
        &g,
        PRuleId(0),
        &r,
        &seg(&g, "aaa"),
        &FeatureStruct::EMPTY,
        &MprSet::EMPTY,
        &sink,
        root,
    );
    assert!(out.is_empty(), "rule doesn't apply to an all-vowel input");
    let children = children_of(&sink, root);
    assert_eq!(
        children.len(),
        1,
        "exactly one trace event, for the rule's one subrule"
    );
    let ev = sink.node(children[0]);
    assert_eq!(ev.type_, TraceType::PhonologicalRuleSynthesis);
    assert_eq!(ev.subrule_index, Some(0));
    assert_eq!(ev.failure_reason, Some(FailureReason::Pattern));
}

#[test]
fn traced_synthesis_applied_carries_no_reason_and_the_rewritten_output() {
    let g = load_probe_grammar();
    let r = voicing_rule(&g);
    let sink = TreeTraceSink::new();
    let root = sink.generate_words();
    let out = pg_rules::rewrite::synthesis::synthesize_with_mpr_traced(
        &g,
        PRuleId(0),
        &r,
        &seg(&g, "ata"),
        &FeatureStruct::EMPTY,
        &MprSet::EMPTY,
        &sink,
        root,
    );
    assert_eq!(out.len(), 1, "rule applies");
    let children = children_of(&sink, root);
    assert_eq!(children.len(), 1);
    let ev = sink.node(children[0]);
    assert_eq!(ev.type_, TraceType::PhonologicalRuleSynthesis);
    assert_eq!(ev.subrule_index, Some(0));
    assert_eq!(
        ev.failure_reason, None,
        "Applied carries no FailureReason (TraceManager.cs:174-184)"
    );
    let out_word = ev.output.expect("Applied records the output word");
    assert_eq!(
        interior(&out_word.shape),
        interior(&out[0]),
        "trace output matches the returned shape"
    );
}

/// The RequiredMprFeatures gate is checked, and its reason reported, before the pattern is ever tried — matching C#'s IsApplicable-before-MatchSubrule order.
#[test]
fn traced_synthesis_required_mpr_gate_reports_reason_before_the_pattern_is_tried() {
    let g = load_probe_grammar();
    let mut sr = subrule(
        pat_ctx(nat_class(&g, "nc_voi")),
        Some(pat_ctx(nat_class(&g, "nc_vowel"))),
        Some(pat_ctx(nat_class(&g, "nc_vowel"))),
    );
    let mut required = MprSet::EMPTY;
    required.insert(MprId(0));
    sr.required_mpr = required;
    let r = rule(pat_char(char_def(&g, "char_t")), sr);
    let sink = TreeTraceSink::new();
    let root = sink.generate_words();
    let budget = pg_fst::work::WorkBudget::new(usize::MAX);
    let guard = budget.enter();
    let out = pg_rules::rewrite::synthesis::synthesize_with_mpr_traced(
        &g,
        PRuleId(1),
        &r,
        &seg(&g, "ata"),
        &FeatureStruct::EMPTY,
        &MprSet::EMPTY, // the synthesizing word has NONE of the required MPR features
        &sink,
        root,
    );
    drop(guard);
    assert_eq!(
        budget.used(),
        0,
        "a fully gated rule must not traverse the target"
    );
    assert!(
        out.is_empty(),
        "gate fails, so the rule cannot apply regardless of the pattern"
    );
    let ev = sink.node(children_of(&sink, root)[0]);
    assert_eq!(ev.failure_reason, Some(FailureReason::RequiredMprFeatures));
}

#[test]
fn traced_synthesis_retains_indices_when_an_earlier_subrule_is_gated() {
    let g = load_probe_grammar();
    let mut gated = subrule(pat_char(char_def(&g, "char_d")), None, None);
    gated.required_mpr.insert(MprId(0));
    let eligible = subrule(pat_char(char_def(&g, "char_d")), None, None);
    let r = rule_multi(
        pat_char(char_def(&g, "char_t")),
        vec![gated, eligible],
        RewriteMode::Iterative,
    );
    let sink = TreeTraceSink::new();
    let root = sink.generate_words();
    let out = pg_rules::rewrite::synthesis::synthesize_with_mpr_traced(
        &g,
        PRuleId(0),
        &r,
        &seg(&g, "ata"),
        &FeatureStruct::EMPTY,
        &MprSet::EMPTY,
        &sink,
        root,
    );
    assert_eq!(out.len(), 1);
    let events = children_of(&sink, root);
    assert_eq!(events.len(), 2);
    let first = sink.node(events[0]);
    assert_eq!(first.subrule_index, Some(0));
    assert_eq!(
        first.failure_reason,
        Some(FailureReason::RequiredMprFeatures)
    );
    let second = sink.node(events[1]);
    assert_eq!(second.subrule_index, Some(1));
    assert_eq!(second.failure_reason, None);
    let lanes = |shape: &Shape| {
        interior(shape)
            .into_iter()
            .map(|n| phonological_lanes(&g, &n.2).to_vec())
            .collect::<Vec<_>>()
    };
    assert_eq!(lanes(&out[0]), lanes(&seg(&g, "ada")));
}

/// The dual gate (`ExcludedMprFeatures`, C# `SynthesisRewriteSubruleSpec.cs:61-74`).
#[test]
fn traced_synthesis_excluded_mpr_gate_reports_reason() {
    let g = load_probe_grammar();
    let mut sr = subrule(
        pat_ctx(nat_class(&g, "nc_voi")),
        Some(pat_ctx(nat_class(&g, "nc_vowel"))),
        Some(pat_ctx(nat_class(&g, "nc_vowel"))),
    );
    let mut excluded = MprSet::EMPTY;
    excluded.insert(MprId(0));
    sr.excluded_mpr = excluded;
    let r = rule(pat_char(char_def(&g, "char_t")), sr);
    let sink = TreeTraceSink::new();
    let root = sink.generate_words();
    let mut have = MprSet::EMPTY;
    have.insert(MprId(0)); // the synthesizing word HAS the excluded feature
    let out = pg_rules::rewrite::synthesis::synthesize_with_mpr_traced(
        &g,
        PRuleId(2),
        &r,
        &seg(&g, "ata"),
        &FeatureStruct::EMPTY,
        &have,
        &sink,
        root,
    );
    assert!(out.is_empty());
    let ev = sink.node(children_of(&sink, root)[0]);
    assert_eq!(ev.failure_reason, Some(FailureReason::ExcludedMprFeatures));
}

/// Two subrules sharing one LHS with different environments: both trace events fire, in subrule-index order, and the readout stops at the first Applied — matching C#'s SynthesisRewriteRule readout discipline.
#[test]
fn traced_synthesis_multi_subrule_readout_reports_failure_then_applied_in_order() {
    let g = load_probe_grammar();
    let r = rule_multi(
        pat_char(char_def(&g, "char_t")),
        vec![
            // subrule 0: requires a preceding consonant, never true in "ata" — Pattern fallback.
            subrule(
                pat_ctx(nat_class(&g, "nc_voi")),
                Some(pat_ctx(nat_class(&g, "nc_cons"))),
                None,
            ),
            // subrule 1: the ordinary intervocalic voicing rule -- matches.
            subrule(
                pat_ctx(nat_class(&g, "nc_voi")),
                Some(pat_ctx(nat_class(&g, "nc_vowel"))),
                Some(pat_ctx(nat_class(&g, "nc_vowel"))),
            ),
        ],
        RewriteMode::Iterative,
    );
    let sink = TreeTraceSink::new();
    let root = sink.generate_words();
    let out = pg_rules::rewrite::synthesis::synthesize_with_mpr_traced(
        &g,
        PRuleId(3),
        &r,
        &seg(&g, "ata"),
        &FeatureStruct::EMPTY,
        &MprSet::EMPTY,
        &sink,
        root,
    );
    assert_eq!(out.len(), 1, "subrule 1 applies");
    let children = children_of(&sink, root);
    assert_eq!(
        children.len(),
        2,
        "subrule 0 (failed) then subrule 1 (applied) -- both reported"
    );
    let ev0 = sink.node(children[0]);
    assert_eq!(ev0.subrule_index, Some(0));
    assert_eq!(ev0.failure_reason, Some(FailureReason::Pattern));
    let ev1 = sink.node(children[1]);
    assert_eq!(ev1.subrule_index, Some(1));
    assert_eq!(
        ev1.failure_reason, None,
        "the first Applied index -- readout stops here"
    );
}

/// Analysis side (analyze_traced): no gate and no FailureReason either way, just Unapplied/NotUnapplied fired inline per subrule.
#[test]
fn traced_analysis_reports_unapplied_and_not_unapplied() {
    let g = load_probe_grammar();
    let r = deletion_rule(&g);

    // "aa": the deleted t round-trips (analysis re-inserts it optionally) — Unapplied.
    let sink = TreeTraceSink::new();
    let root = sink.generate_words();
    let out = pg_rules::rewrite::analysis::analyze_traced(
        &g,
        PRuleId(4),
        &r,
        &seg(&g, "aa"),
        None,
        &sink,
        root,
        true,
    );
    assert_eq!(out.len(), 1);
    let children = children_of(&sink, root);
    assert_eq!(children.len(), 1);
    let ev = sink.node(children[0]);
    assert_eq!(ev.type_, TraceType::PhonologicalRuleAnalysis);
    assert_eq!(ev.subrule_index, Some(0));
    assert_eq!(
        ev.failure_reason, None,
        "analysis events never carry a FailureReason (ITraceManager.cs:42-43)"
    );

    // "at": no vowel-t-vowel deletion site exists at all -- NotUnapplied.
    let sink2 = TreeTraceSink::new();
    let root2 = sink2.generate_words();
    let out2 = pg_rules::rewrite::analysis::analyze_traced(
        &g,
        PRuleId(4),
        &r,
        &seg(&g, "at"),
        None,
        &sink2,
        root2,
        true,
    );
    assert!(out2.is_empty());
    let ev2 = sink2.node(children_of(&sink2, root2)[0]);
    assert_eq!(ev2.type_, TraceType::PhonologicalRuleAnalysis);
    assert_eq!(ev2.subrule_index, Some(0));
    assert_eq!(ev2.failure_reason, None);
}

/// analyze_cached_traced's only exercise: confirms the RuleCache-backed dispatch path fires identical events to its uncached sibling.
#[test]
fn traced_analysis_cached_matches_uncached() {
    let mut g = load_probe_grammar();
    // deletion_rule builds a fresh RewriteRuleDef each call; one copy is registered for RuleCache::build and a second is held here, matching the real (pid, rule) contract that rule must describe what pid indexes.
    let for_cache = deletion_rule(&g);
    g.prules
        .push(pg_grammar_model::model::PhonRuleDef::Rewrite(for_cache));
    let cache = pg_rules::cache::RuleCache::build(&g);
    let r = deletion_rule(&g);

    let sink = TreeTraceSink::new();
    let root = sink.generate_words();
    let out = pg_rules::rewrite::analysis::analyze_cached_traced(
        &g,
        PRuleId(0),
        &r,
        &seg(&g, "aa"),
        &cache,
        None,
        &sink,
        root,
        true,
        true,
    );
    assert_eq!(out.len(), 1);
    let ev = sink.node(children_of(&sink, root)[0]);
    assert_eq!(ev.type_, TraceType::PhonologicalRuleAnalysis);
    assert_eq!(ev.subrule_index, Some(0));
    assert_eq!(ev.failure_reason, None);
}

// A bounded Quantifier occupying the whole LHS/RHS has no defined C# behavior (it crashes there); this pins the current safe behavior instead — the quantifier's own multiplicity is invisible, since every individual occurrence of its child pattern independently satisfies min=1 as its own width-1 site.

#[test]
fn quantifier_as_whole_lhs_ignores_its_own_multiplicity_but_never_crashes_or_misgroups() {
    let g = load_probe_grammar();
    // LHS = (a){1,2} as the entire LHS pattern, RHS a single fixed segment: classify sees l == r == 1 => Kind::Feature, same dispatch a plain a -> t rule gets — the quantifier envelope changes only what the FST structurally matches, not which spec function runs.
    let lhs = Pattern {
        nodes: vec![PatternNode::Quantifier {
            min: 1,
            max: Some(2),
            children: vec![PatternNode::CharDef(char_def(&g, "char_a"))],
        }],
    };
    let r = rule(lhs, subrule(pat_char(char_def(&g, "char_t")), None, None));

    // One, two, and three a's: every single a is independently rewritten to t — the quantifier's 1..2 bound is never enforced as a group.
    for (word, want_len) in [("a", 1), ("aa", 2), ("aaa", 3)] {
        let out = pg_rules::rewrite::synthesis::synthesize(&g, &r, &seg(&g, word));
        assert_eq!(
            out.len(),
            1,
            "{word:?}: rule applies (no crash, no silent no-op)"
        );
        let got = interior(&out[0]);
        assert_eq!(
            got.len(),
            want_len,
            "{word:?}: node count preserved (no over-wide consumption)"
        );
        for (i, node) in got.iter().enumerate() {
            assert_eq!(
                phonological_lanes(&g, &node.2),
                char_feature_lanes(&g, "char_t"),
                "{word:?}: position {i} independently rewritten to t's lanes"
            );
        }
    }
}

// Pins natural-class (PatternNode::Context) RHS epenthesis with a two-sided environment round-tripping in both directions, distinct from the epenthesis_* gates above, which all use a concrete CharDef RHS.

fn ctx_epenthesis_rule(g: &pg_grammar_model::model::Grammar, dir: Dir) -> RewriteRuleDef {
    rule_dir(
        Pattern::default(), // empty LHS => epenthesis
        subrule(
            pat_ctx(nat_class(g, "nc_n")), // RHS: a natural-class reference, not a concrete segment
            Some(pat_ctx(nat_class(g, "nc_vowel"))), // left env: a
            Some(pat_ctx(nat_class(g, "nc_t"))), // right env: t (excludes the inserted n itself)
        ),
        dir,
    )
}

#[test]
fn epenthesis_natural_class_rhs_round_trips_with_environment() {
    let g = load_probe_grammar();
    for dir in [Dir::LeftToRight, Dir::RightToLeft] {
        let r = ctx_epenthesis_rule(&g, dir);

        // "at" -> "ant": obligatory insertion of the nc_n-class segment between the vowel and t.
        let synth = pg_rules::rewrite::synthesis::synthesize(&g, &r, &seg(&g, "at"));
        assert_eq!(synth.len(), 1, "{dir:?}: epenthesis must fire (env holds)");
        let got = interior(&synth[0]);
        assert_eq!(got.len(), 3, "{dir:?}: one segment epenthesized");
        assert_eq!(
            phonological_lanes(&g, &got[0].2),
            char_feature_lanes(&g, "char_a"),
            "{dir:?}: left a unchanged"
        );
        assert_eq!(
            phonological_lanes(&g, &got[2].2),
            char_feature_lanes(&g, "char_t"),
            "{dir:?}: right t unchanged"
        );
        // The inserted segment carries nc_n's own lanes (same bundle as d) but char_def is NO_CHAR_DEF, since a Context RHS has no single concrete identity — the shape this test targets, distinct from the concrete-CharDef epenthesis gates above.
        assert_eq!(
            phonological_lanes(&g, &got[1].2),
            char_feature_lanes(&g, "char_d"),
            "{dir:?}: inserted segment carries nc_n's own lanes"
        );
        assert_eq!(
            got[1].1,
            pg_shape::NO_CHAR_DEF,
            "{dir:?}: Context RHS has no concrete char-def identity"
        );
        assert!(
            !got[1].3,
            "{dir:?}: synthesized epenthetic segment is not optional"
        );

        // Analysis must recover the pre-insertion form: the medial inserted segment is marked OPTIONAL (never deleted), flanking a/t untouched, round-tripping correctly in both directions.
        let ana = pg_rules::rewrite::analysis::analyze(&g, &r, &synth[0], None);
        assert_eq!(
            ana.len(),
            1,
            "{dir:?}: unapplication must fire (nonvacuous: the segment is not yet optional)"
        );
        let got = interior(&ana[0]);
        assert_eq!(
            got.iter().map(|x| x.3).collect::<Vec<_>>(),
            vec![false, true, false],
            "{dir:?}: only the epenthetic medial segment is marked optional"
        );
    }
}

#[test]
fn mixed_subrules_feed_at_the_next_site_but_simultaneous_reads_the_original() {
    let g = load_probe_grammar();
    let t = char_def(&g, "char_t");
    let a = char_def(&g, "char_a");
    let d = char_def(&g, "char_d");
    let rules = || {
        vec![
            subrule(pat_char(d), Some(pat_char(a)), None),
            subrule(
                Pattern {
                    nodes: vec![PatternNode::CharDef(a), PatternNode::CharDef(a)],
                },
                Some(pat_char(t)),
                None,
            ),
        ]
    };
    for (mode, expected) in [
        (RewriteMode::Iterative, "taad"),
        (RewriteMode::Simultaneous, "taaaa"),
    ] {
        let r = rule_multi(pat_char(t), rules(), mode);
        let actual = pg_rules::rewrite::synthesis::synthesize(&g, &r, &seg(&g, "ttt"));
        assert_eq!(actual.len(), 1);
        let lanes = |s: &Shape| {
            interior(s)
                .into_iter()
                .map(|n| phonological_lanes(&g, &n.2).to_vec())
                .collect::<Vec<_>>()
        };
        assert_eq!(lanes(&actual[0]), lanes(&seg(&g, expected)), "{mode:?}");
    }
}

#[test]
fn multiple_epenthesis_subrules_select_by_site() {
    let g = load_probe_grammar();
    let a = char_def(&g, "char_a");
    let t = char_def(&g, "char_t");
    let d = char_def(&g, "char_d");
    let rules = || {
        vec![
            subrule(pat_char(d), Some(pat_char(a)), Some(pat_char(t))),
            subrule(pat_char(t), Some(pat_char(a)), Some(pat_char(a))),
        ]
    };
    for mode in [RewriteMode::Iterative, RewriteMode::Simultaneous] {
        let r = rule_multi(Pattern::default(), rules(), mode);
        let actual = pg_rules::rewrite::synthesis::synthesize(&g, &r, &seg(&g, "aata"));
        assert_eq!(actual.len(), 1);
        let lanes = |s: &Shape| {
            interior(s)
                .into_iter()
                .map(|n| phonological_lanes(&g, &n.2).to_vec())
                .collect::<Vec<_>>()
        };
        assert_eq!(lanes(&actual[0]), lanes(&seg(&g, "atadta")), "{mode:?}");
    }
    for (mode, dir, expected) in [
        (RewriteMode::Iterative, Dir::LeftToRight, "atda"),
        (RewriteMode::Iterative, Dir::RightToLeft, "ata"),
        (RewriteMode::Simultaneous, Dir::LeftToRight, "ata"),
        (RewriteMode::Simultaneous, Dir::RightToLeft, "ata"),
    ] {
        let mut r = rule_multi(
            Pattern::default(),
            vec![
                subrule(pat_char(d), Some(pat_char(t)), Some(pat_char(a))),
                subrule(pat_char(t), Some(pat_char(a)), Some(pat_char(a))),
            ],
            mode,
        );
        r.dir = dir;
        let actual = pg_rules::rewrite::synthesis::synthesize(&g, &r, &seg(&g, "aa"));
        assert_eq!(actual.len(), 1);
        let lanes = |s: &Shape| {
            interior(s)
                .into_iter()
                .map(|n| phonological_lanes(&g, &n.2).to_vec())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            lanes(&actual[0]),
            lanes(&seg(&g, expected)),
            "{mode:?} {dir:?}"
        );
    }
}

#[test]
fn simultaneous_overlapping_narrow_matches_keep_original_node_references() {
    let g = load_probe_grammar();
    let t = char_def(&g, "char_t");
    let a = char_def(&g, "char_a");
    let r = rule_multi(
        Pattern {
            nodes: vec![PatternNode::CharDef(t), PatternNode::CharDef(t)],
        },
        vec![subrule(pat_char(a), None, None)],
        RewriteMode::Simultaneous,
    );
    let actual = pg_rules::rewrite::synthesis::synthesize(&g, &r, &seg(&g, "ttt"));
    assert_eq!(actual.len(), 1);
    let got = interior(&actual[0]);
    assert_eq!(got.len(), 1);
    assert_eq!(
        phonological_lanes(&g, &got[0].2),
        char_feature_lanes(&g, "char_a")
    );
}

#[test]
fn expansion_cascade_preserves_symbolic_captured_output() {
    let xml = pg_conformance_fixtures::require_fixture("edge-cases", "cascade-symbolic-output")
        .load_grammar_xml();
    let grammar = pg_grammar::load(&xml).unwrap();
    let mut shape =
        pg_rules::shape_feat::segment_with_features(&grammar, &grammar.char_tables[0], "uuuu")
            .unwrap();
    for def in grammar.prules.iter().rev() {
        let pg_grammar_model::model::PhonRuleDef::Rewrite(rule) = def else {
            panic!("rewrite")
        };
        let results = pg_rules::rewrite::analysis::analyze(&grammar, rule, &shape, None);
        shape = results.into_iter().next().expect("rule applies");
    }
    assert_eq!(shape.len(), 12, "C# retains ten segments and two anchors");
}

// Redundant-deletion pruning (Machine #655 `RedundantMatch`) next to a boundary: a boundary between an optional re-inserted segment and the gap disables the left test.

fn after_t_deletion_rule(g: &Grammar) -> RewriteRuleDef {
    rule(
        pat_char(char_def(g, "char_a")),
        subrule(
            Pattern::default(),
            Some(pat_ctx(nat_class(g, "nc_t"))),
            None,
        ),
    )
}

/// `t`, an optional `d`, and a boundary when `with_boundary`.
fn t_optional_d_shape(g: &Grammar, with_boundary: bool) -> Shape {
    let base = seg(g, "td");
    let mut b = pg_shape::ShapeBuilder::with_features(base.feat_width());
    b.push_segment_with_lanes(base.char_def(1), base.node_lanes(1));
    b.push_segment_with_lanes(base.char_def(2), base.node_lanes(2));
    b.set_last_flags(pg_shape::NodeFlags::OPTIONAL);
    if with_boundary {
        let open = vec![u64::MAX; base.feat_width() as usize];
        b.push_boundary_with_lanes(char_def(g, "char_bnd").0, &open);
    }
    b.finish()
}

/// The probe grammar with `after_t_deletion_rule` among its rules: the deletion star reads the grammar's own rules.
fn probe_grammar_with_t_deletion() -> Grammar {
    let mut g = load_probe_grammar();
    let rule = after_t_deletion_rule(&g);
    g.prules
        .push(pg_grammar_model::model::PhonRuleDef::Rewrite(rule));
    g
}

fn reinserted_a_count(g: &Grammar, prune: bool, with_boundary: bool) -> usize {
    let a = char_def(g, "char_a").0;
    let out = pg_rules::rewrite::analysis::analyze_with(
        g,
        &after_t_deletion_rule(g),
        &t_optional_d_shape(g, with_boundary),
        None,
        prune,
    );
    interior(&out[0])
        .iter()
        .filter(|n| n.0 == NodeKind::Segment && n.1 == a && n.3)
        .count()
}

#[test]
fn pruning_drops_the_gap_after_an_optional_neighbour_that_breaks_the_left_environment() {
    let g = probe_grammar_with_t_deletion();
    assert_eq!(reinserted_a_count(&g, false, false), 2);
    assert_eq!(reinserted_a_count(&g, true, false), 1);
}

#[test]
fn pruning_keeps_the_gap_when_a_boundary_sits_between_the_optional_segment_and_the_gap() {
    let g = probe_grammar_with_t_deletion();
    assert_eq!(reinserted_a_count(&g, false, true), 2);
    assert_eq!(
        reinserted_a_count(&g, true, true),
        2,
        "C# takes the raw previous node, a boundary, as the left neighbour; PanGloss must not prune more than that"
    );
}

/// The restored nodes of undoing the first rewrite rule of `xml` over `word`, as (optional, iterative) pairs; the nodes the word spells are not optional.
fn restored_nodes(xml: &str, word: &str) -> Vec<(bool, bool)> {
    let g = pg_grammar::load(xml).unwrap();
    let Some(pg_grammar_model::model::PhonRuleDef::Rewrite(rule)) = g.prules.first() else {
        panic!("a rewrite rule")
    };
    let shape = seg(&g, word);
    let out = pg_rules::rewrite::analysis::analyze_with(&g, rule, &shape, None, true);
    let s = &out[0];
    (0..s.len())
        .filter(|&i| s.kind(i) == NodeKind::Segment && s.flags(i).is_optional())
        .map(|i| (true, s.flags(i).is_iterative()))
        .collect()
}

/// A deletion that cannot delete two adjacent copies in one application restores a plain optional node at a place, and one that can restores a star that holds any number of copies (divergence 141, run gating): `t` deleted anywhere can take a run, `i` deleted only before `t i` or `k i` cannot, since its right neighbour is not an `i`.
#[test]
fn a_deletion_that_cannot_delete_a_run_restores_a_plain_optional_copy() {
    let anywhere = restored_nodes(
        include_str!("../../pg-parse/tests/data/deletion-star/affix-two-copies.xml"),
        "ka",
    );
    assert!(
        !anywhere.is_empty() && anywhere.iter().all(|n| n.1),
        "{anywhere:?}"
    );
    let before_ti = restored_nodes(
        include_str!("../../pg-parse/tests/data/deletion-star/restored-copy-new-site.xml"),
        "atki",
    );
    assert!(
        !before_ti.is_empty() && before_ti.iter().all(|n| !n.1),
        "{before_ti:?}"
    );
}

// A same-length focus that overlaps itself (machine#727, PanGloss#1544): analysis unapplies every site of a Simultaneous rule from the surface shape, so an odd run is recovered whole.

/// `tt -> dd` (both nodes voiced), no environment, in `mode`.
fn self_overlapping_voicing_rule(
    g: &pg_grammar_model::model::Grammar,
    mode: RewriteMode,
) -> RewriteRuleDef {
    let t = || PatternNode::CharDef(char_def(g, "char_t"));
    let voiced = || PatternNode::Context(ctx(nat_class(g, "nc_voi")));
    rule_multi(
        Pattern {
            nodes: vec![t(), t()],
        },
        vec![subrule(
            Pattern {
                nodes: vec![voiced(), voiced()],
            },
            None,
            None,
        )],
        mode,
    )
}

fn unapplied_phonology(g: &Grammar, rule: &RewriteRuleDef, word: &str) -> Option<Vec<Vec<u64>>> {
    let out = pg_rules::rewrite::analysis::analyze(g, rule, &seg(g, word), None);
    let shape = out.first()?;
    Some(
        interior(shape)
            .iter()
            .map(|n| phonological_lanes(g, &n.2).to_vec())
            .collect(),
    )
}

#[test]
fn simultaneous_self_overlapping_focus_unapplies_odd_and_even_runs_whole() {
    let g = load_probe_grammar();
    let r = self_overlapping_voicing_rule(&g, RewriteMode::Simultaneous);
    let even = unapplied_phonology(&g, &r, "dd").expect("an even run unapplies");
    let unapplied = even[0].clone();
    assert_eq!(even, vec![unapplied.clone(); 2]);
    assert_ne!(
        unapplied,
        char_feature_lanes(&g, "char_d"),
        "t's bits were added back"
    );
    for run in ["ddd", "dddd", "ddddd"] {
        let got =
            unapplied_phonology(&g, &r, run).unwrap_or_else(|| panic!("{run}: no unapplication"));
        assert_eq!(
            got,
            vec![unapplied.clone(); run.len()],
            "{run}: every node unapplied"
        );
    }
}

#[test]
fn simultaneous_non_overlapping_sites_are_unapplied_and_the_rest_left_alone() {
    let g = load_probe_grammar();
    let r = self_overlapping_voicing_rule(&g, RewriteMode::Simultaneous);
    let got = unapplied_phonology(&g, &r, "ddadd").expect("two sites unapply");
    assert_eq!(
        got[2],
        char_feature_lanes(&g, "char_a"),
        "the vowel is untouched"
    );
    assert_eq!(got[0], got[1]);
    assert_eq!(got[3], got[4]);
    assert_eq!(got[0], got[3]);
    assert_ne!(got[0], char_feature_lanes(&g, "char_d"));
    assert!(unapplied_phonology(&g, &r, "dad").is_none());
}

#[test]
fn iterative_self_overlapping_focus_still_consumes_each_site_once() {
    let g = load_probe_grammar();
    let r = self_overlapping_voicing_rule(&g, RewriteMode::Iterative);
    let got = unapplied_phonology(&g, &r, "ddd").expect("the first site unapplies");
    // An iterative rule scans right to left and consumes the nodes of the site it takes.
    assert_eq!(
        got[0],
        char_feature_lanes(&g, "char_d"),
        "an iterative rule does not reuse a node"
    );
    assert_ne!(got[2], char_feature_lanes(&g, "char_d"));
}

// Analysis accepts what synthesis generates (machine#727 owner ruling): every underlying word the rule rewrites, unapplied from its own surface form, gives back a shape that admits the underlying word.

/// `t^width -> d^width` (every node voiced), Simultaneous, no environment.
fn voicing_run_rule(g: &Grammar, width: usize) -> RewriteRuleDef {
    let t = || PatternNode::CharDef(char_def(g, "char_t"));
    let voiced = || PatternNode::Context(ctx(nat_class(g, "nc_voi")));
    rule_multi(
        Pattern {
            nodes: (0..width).map(|_| t()).collect(),
        },
        vec![subrule(
            Pattern {
                nodes: (0..width).map(|_| voiced()).collect(),
            },
            None,
            None,
        )],
        RewriteMode::Simultaneous,
    )
}

fn char_name(c: char) -> &'static str {
    match c {
        't' => "char_t",
        'd' => "char_d",
        'a' => "char_a",
        _ => panic!("no probe char {c}"),
    }
}

/// Synthesis rewrites `underlying`; analysis of the result must admit `underlying` node by node. Returns whether synthesis changed the word.
fn assert_analysis_admits_synthesis(g: &Grammar, r: &RewriteRuleDef, underlying: &str) -> bool {
    let synthesized = pg_rules::rewrite::synthesis::synthesize(g, r, &seg(g, underlying));
    let Some(surface) = synthesized.first() else {
        // Synthesis left the word alone: analysis of the word itself must not invent a site.
        assert!(
            pg_rules::rewrite::analysis::analyze(g, r, &seg(g, underlying), None).is_empty(),
            "{underlying}: synthesis does not rewrite it, analysis must not either"
        );
        return false;
    };
    let unapplied = pg_rules::rewrite::analysis::analyze(g, r, surface, None);
    let unapplied = unapplied.first().unwrap_or_else(|| {
        panic!("{underlying}: synthesis generated a form analysis cannot unapply")
    });
    let got = interior(unapplied);
    assert_eq!(got.len(), underlying.len());
    for (node, c) in got.iter().zip(underlying.chars()) {
        let want = char_feature_lanes(g, char_name(c));
        let have = phonological_lanes(g, &node.2);
        assert!(
            have.iter().zip(&want).all(|(h, w)| h & w == *w),
            "{underlying}: unapplied node does not admit {c}"
        );
    }
    true
}

#[test]
fn analysis_admits_every_run_length_up_to_eight_for_a_two_token_focus() {
    let g = load_probe_grammar();
    let r = voicing_run_rule(&g, 2);
    for n in 1..=8 {
        let word = "t".repeat(n);
        assert_eq!(
            assert_analysis_admits_synthesis(&g, &r, &word),
            n >= 2,
            "run of {n}"
        );
    }
}

#[test]
fn analysis_admits_runs_at_the_word_edges_and_two_runs_in_one_word() {
    let g = load_probe_grammar();
    let r = voicing_run_rule(&g, 2);
    for word in [
        "ttta",
        "atttt",
        "tttat",
        "ttatttt",
        "tttatttta",
        "tatt",
        "ttat",
        "ataatt",
        "tttattt",
        "ttttatt",
        "tatat",
    ] {
        assert_analysis_admits_synthesis(&g, &r, word);
    }
}

#[test]
fn analysis_admits_every_run_length_for_a_three_token_focus() {
    let g = load_probe_grammar();
    let r = voicing_run_rule(&g, 3);
    for n in 1..=8 {
        let word = "t".repeat(n);
        assert_eq!(
            assert_analysis_admits_synthesis(&g, &r, &word),
            n >= 3,
            "run of {n}"
        );
    }
    for word in ["ttttatttt", "atttta", "tttat"] {
        assert_analysis_admits_synthesis(&g, &r, word);
    }
}

#[test]
fn a_non_overlapping_focus_gives_the_same_round_trip_as_before() {
    // One token never overlaps itself: each site unapplies on its own, runs of any length.
    let g = load_probe_grammar();
    let r = voicing_run_rule(&g, 1);
    for word in ["t", "tt", "ttt", "tat", "atta"] {
        assert_analysis_admits_synthesis(&g, &r, word);
    }
}

// Both directions over every word of the probe alphabet (machine#727): analysis finds each underlying word synthesis maps to a surface form, and its unapplied shape reaches no further than the rule can: a node widens only where the surface has the rule's output.

/// Underlying words over `t`, `d` and `a`, lengths 1 to `max_len`.
fn probe_words(max_len: usize) -> Vec<String> {
    let mut all = Vec::new();
    let mut level = vec![String::new()];
    for _ in 0..max_len {
        level = level
            .iter()
            .flat_map(|w| ['t', 'd', 'a'].map(|c| format!("{w}{c}")))
            .collect();
        all.extend(level.iter().cloned());
    }
    all
}

fn surface_key(g: &Grammar, shape: &Shape) -> Vec<Vec<u64>> {
    interior(shape)
        .iter()
        .map(|n| phonological_lanes(g, &n.2).to_vec())
        .collect()
}

/// Whether the rule could have produced the surface letter at `at`: some window of `width` surface letters around it is all the rule's output `d`, and `site_ok` holds for the letters beside the window (`None` at a word edge).
fn site_covers(
    surface: &[char],
    at: usize,
    width: usize,
    site_ok: &dyn Fn(Option<char>, Option<char>) -> bool,
) -> bool {
    (at.saturating_sub(width - 1)..=at).any(|start| {
        let end = start + width;
        end <= surface.len()
            && surface[start..end].iter().all(|&c| c == 'd')
            && site_ok(
                start.checked_sub(1).map(|i| surface[i]),
                surface.get(end).copied(),
            )
    })
}

/// For every word up to `max_len`: the underlying words synthesis maps onto it (itself included when no site matches) are all admitted by analysis, and a node widens to admit `t` only where a site of the rule could have produced that surface `d` (`site_ok` is the environment on the letters beside the focus). Returns how many words analysis unapplied.
fn assert_analysis_equals_synthesis(
    g: &Grammar,
    r: &RewriteRuleDef,
    max_len: usize,
    site_ok: &dyn Fn(Option<char>, Option<char>) -> bool,
) -> usize {
    let width = r.lhs.nodes.len();
    let words = probe_words(max_len);
    let mut produced: std::collections::BTreeMap<Vec<Vec<u64>>, Vec<&str>> = Default::default();
    for u in &words {
        let surface = pg_rules::rewrite::synthesis::synthesize(g, r, &seg(g, u));
        let key = match surface.first() {
            Some(s) => surface_key(g, s),
            None => surface_key(g, &seg(g, u)),
        };
        produced.entry(key).or_default().push(u);
    }
    let t_lanes = char_feature_lanes(g, "char_t");
    let mut unapplied = 0;
    for s in &words {
        let shape = seg(g, s);
        let analysed = pg_rules::rewrite::analysis::analyze(g, r, &shape, None);
        let admits = |u: &str| match analysed.first() {
            Some(a) => {
                u.len() == s.len()
                    && interior(a).iter().zip(u.chars()).all(|(node, c)| {
                        let want = char_feature_lanes(g, char_name(c));
                        let have = phonological_lanes(g, &node.2);
                        have.iter().zip(&want).all(|(h, w)| h & w == *w)
                    })
            }
            None => u == s,
        };
        unapplied += usize::from(!analysed.is_empty());
        for u in produced.get(&surface_key(g, &shape)).into_iter().flatten() {
            assert!(
                admits(u),
                "{s}: synthesis maps {u} onto it but analysis does not admit it"
            );
        }
        if let Some(a) = analysed.first() {
            let letters: Vec<char> = s.chars().collect();
            for (at, node) in interior(a).iter().enumerate() {
                let have = phonological_lanes(g, &node.2);
                let widened =
                    letters[at] != 't' && have.iter().zip(&t_lanes).all(|(h, w)| h & w == *w);
                assert!(
                    !widened || (letters[at] == 'd' && site_covers(&letters, at, width, site_ok)),
                    "{s}: position {at} admits t but no site of the rule could have produced it"
                );
            }
        }
    }
    unapplied
}

fn env_voicing_rule(
    g: &Grammar,
    left: Option<Pattern>,
    right: Option<Pattern>,
    width: usize,
) -> RewriteRuleDef {
    let mut r = voicing_run_rule(g, width);
    r.subrules[0].left_env = left;
    r.subrules[0].right_env = right;
    r
}

/// A left environment, a right environment, and what the surface letters beside a focus must satisfy.
type EnvCase = (
    Option<Pattern>,
    Option<Pattern>,
    fn(Option<char>, Option<char>) -> bool,
);

fn is_vowel(c: Option<char>) -> bool {
    c == Some('a')
}

fn is_consonant(c: Option<char>) -> bool {
    c.is_some_and(|c| c != 'a')
}

#[test]
fn analysis_equals_synthesis_for_overlapping_foci_without_an_environment() {
    let g = load_probe_grammar();
    for width in [2, 3] {
        let r = voicing_run_rule(&g, width);
        assert!(assert_analysis_equals_synthesis(&g, &r, 6, &|_, _| true) > 0);
    }
}

#[test]
fn analysis_equals_synthesis_for_overlapping_foci_with_a_vowel_environment() {
    let g = load_probe_grammar();
    let vowel = || Some(pat_ctx(nat_class(&g, "nc_vowel")));
    let cases: [EnvCase; 3] = [
        (vowel(), None, |l, _| is_vowel(l)),
        (None, vowel(), |_, r| is_vowel(r)),
        (vowel(), vowel(), |l, r| is_vowel(l) && is_vowel(r)),
    ];
    for (left, right, site_ok) in cases {
        let r = env_voicing_rule(&g, left, right, 2);
        assert!(assert_analysis_equals_synthesis(&g, &r, 6, &site_ok) > 0);
    }
}

#[test]
fn analysis_equals_synthesis_for_overlapping_sites_that_share_a_consonant_environment() {
    // A consonant beside the focus can be a letter of the run itself, so neighbouring sites satisfy each other's environment: `tt -> dd / C _`, `/ _ C` and `/ C _ C`.
    let g = load_probe_grammar();
    let cons = || Some(pat_ctx(nat_class(&g, "nc_cons")));
    let cases: [EnvCase; 3] = [
        (cons(), None, |l, _| is_consonant(l)),
        (None, cons(), |_, r| is_consonant(r)),
        (cons(), cons(), |l, r| is_consonant(l) && is_consonant(r)),
    ];
    for (left, right, site_ok) in cases {
        let r = env_voicing_rule(&g, left, right, 2);
        assert!(assert_analysis_equals_synthesis(&g, &r, 6, &site_ok) > 0);
    }
}

#[test]
fn analysis_equals_synthesis_when_several_subrules_share_an_overlapping_focus() {
    let g = load_probe_grammar();
    let voiced = || PatternNode::Context(ctx(nat_class(&g, "nc_voi")));
    let out = || Pattern {
        nodes: vec![voiced(), voiced()],
    };
    let cons = || Some(pat_ctx(nat_class(&g, "nc_cons")));
    let vowel = || Some(pat_ctx(nat_class(&g, "nc_vowel")));
    let t = || PatternNode::CharDef(char_def(&g, "char_t"));
    let r = rule_multi(
        Pattern {
            nodes: vec![t(), t()],
        },
        vec![subrule(out(), cons(), None), subrule(out(), None, vowel())],
        RewriteMode::Simultaneous,
    );
    assert!(
        assert_analysis_equals_synthesis(&g, &r, 6, &|l, r| is_consonant(l) || is_vowel(r)) > 0
    );
}

#[test]
fn analysis_equals_synthesis_with_an_optional_node_in_the_environment() {
    let g = load_probe_grammar();
    let optional_vowel = Some(Pattern {
        nodes: vec![PatternNode::Quantifier {
            min: 0,
            max: Some(1),
            children: vec![PatternNode::Context(ctx(nat_class(&g, "nc_vowel")))],
        }],
    });
    let r = env_voicing_rule(&g, None, optional_vowel, 2);
    assert_analysis_equals_synthesis(&g, &r, 5, &|_, _| true);
}

// Termination: a site that shares an unapplied node is re-taken only when it adds a bit, so a shared alpha variable on both sides ends (review of #1549).

/// `[C avoi][C avoi] -> [C avoi][C avoi]` over the voice feature, Simultaneous.
fn shared_variable_rule(g: &Grammar, self_opaquing: bool) -> RewriteRuleDef {
    let voi = feat(g, "feat_voi");
    let node = || PatternNode::Context(ctx_var(nat_class(g, "nc_cons"), voi, 0, true));
    let mut r = rule_multi(
        Pattern {
            nodes: vec![node(), node()],
        },
        vec![subrule(
            Pattern {
                nodes: vec![node(), node()],
            },
            None,
            None,
        )],
        RewriteMode::Simultaneous,
    );
    r.subrules[0].self_opaquing = self_opaquing;
    r
}

/// Analyze `word` under a small work cap and say whether the cap was hit (a regression ends capped instead of hanging).
fn analyze_capped(g: &Grammar, r: &RewriteRuleDef, word: &str) -> (usize, bool) {
    let budget = pg_fst::work::WorkBudget::new(20_000);
    let _scope = budget.enter();
    let out = pg_rules::rewrite::analysis::analyze(g, r, &seg(g, word), None);
    (out.len(), budget.capped())
}

#[test]
fn a_shared_alpha_variable_on_both_sides_ends_analysis() {
    let g = load_probe_grammar();
    for self_opaquing in [false, true] {
        let r = shared_variable_rule(&g, self_opaquing);
        for word in ["tt", "dd", "ttt", "ttttt"] {
            let (n, capped) = analyze_capped(&g, &r, word);
            assert!(
                !capped,
                "{word} (self_opaquing {self_opaquing}) hit the work cap"
            );
            assert_eq!(n, 1, "{word}: one unapplied shape, as on main");
        }
    }
}

#[test]
fn an_assimilation_that_keeps_the_shared_variable_ends_analysis_and_unapplies_odd_runs() {
    // [C acons][C acons] -> [Voiced acons][Voiced acons]: the rule changes voicing and keeps the variable on `cons`.
    let g = load_probe_grammar();
    let cons = feat(&g, "feat_cons");
    let input = || PatternNode::Context(ctx_var(nat_class(&g, "nc_cons"), cons, 0, true));
    let output = || PatternNode::Context(ctx_var(nat_class(&g, "nc_voi"), cons, 0, true));
    for self_opaquing in [false, true] {
        let mut r = rule_multi(
            Pattern {
                nodes: vec![input(), input()],
            },
            vec![subrule(
                Pattern {
                    nodes: vec![output(), output()],
                },
                None,
                None,
            )],
            RewriteMode::Simultaneous,
        );
        r.subrules[0].self_opaquing = self_opaquing;
        for run in ["dd", "ddd", "dddd", "ddddd"] {
            let (n, capped) = analyze_capped(&g, &r, run);
            assert!(
                !capped,
                "{run} (self_opaquing {self_opaquing}) hit the work cap"
            );
            assert_eq!(n, 1);
            let got = unapplied_phonology(&g, &r, run).expect("unapplies");
            assert!(
                got.iter().all(|node| *node == got[0]),
                "{run}: every node of the run is unapplied alike"
            );
        }
    }
}
