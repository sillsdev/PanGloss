//! Acceptance gate for the compounding-analysis non-head root filter (C# `AnalysisCompoundingRule.Apply`): a candidate split whose non-head is not a lexicon root is dropped, never a valid analysis.

#[path = "common/mod.rs"]
mod common;
#[path = "common/stratum_helpers.rs"]
mod stratum_helpers;

use common::load_alpha_grammar;
use pg_featstruct::{FeatId, FeatureStructBuilder, FeatureValue, FsId, SymbolBits};
use pg_grammar_model::chardef::CharDefId;
use pg_grammar_model::model::{
    AllomorphId, CompoundingRuleDef, CompoundingSubruleDef, Grammar, LexEntryDef, LexEntryId,
    MRuleId, MorphRuleDef, MorphRuleOrder, MorphemeId, MorphemeInfo, MprId, MprSet, OutputAction,
    PartRef, Pattern, PatternNode, RootAllomorphDef, SegmentedText, SimpleContext, StratumDef,
    StratumId, TableId, VarTable,
};
use pg_rules::stratum::{AnalyzerConfig, NonHeadRootFilter, WordBudget};
use pg_rules::Word;
use pg_shape::{NodeKind, Shape, ShapeBuilder};
use stratum_helpers::{analysis_of, analysis_with, AnalysisOpts};

// ---- shape / grammar plumbing (mirrors morph_gate.rs / stratum_gate.rs) -------------------------

fn shape_with_lanes(g: &Grammar, text: &str) -> Shape {
    shape_with_optional_first(g, text, false)
}

fn shape_with_optional_first(g: &Grammar, text: &str, first_optional: bool) -> Shape {
    let t = &g.char_tables[0];
    let seg = pg_grammar_model::segment::segment(t, text).expect("segments");
    let w = g.phon_features.len() as u32;
    let mut b = ShapeBuilder::with_features_capacity(w, seg.len());
    for (_, kind, cd, _) in seg.interior() {
        let mut lanes = vec![u64::MAX; w as usize];
        for (i, &l) in t.get(CharDefId(cd)).feature_lanes().iter().enumerate() {
            lanes[i] = l;
        }
        match kind {
            NodeKind::Segment => {
                b.push_segment_with_lanes(cd, &lanes);
                if first_optional && b.len() == 1 {
                    b.set_last_flags(pg_shape::NodeFlags::OPTIONAL);
                }
            }
            NodeKind::Boundary => b.push_boundary_with_lanes(cd, &lanes),
            _ => {}
        }
    }
    b.finish()
}

fn char_defs(shape: &Shape) -> Vec<u32> {
    shape.interior().map(|(_, _, cd, _)| cd).collect()
}

fn word(g: &Grammar, text: &str, stratum: StratumId) -> Word {
    Word::new(shape_with_lanes(g, text), stratum)
}

fn ctx(nc: &str, g: &Grammar) -> SimpleContext {
    common::ctx(common::nat_class(g, nc))
}

/// `X+` (one-or-more) over a natural class.
fn one_or_more(nc: &str, g: &Grammar) -> Pattern {
    Pattern {
        nodes: vec![PatternNode::Quantifier {
            min: 1,
            max: None,
            children: vec![PatternNode::Context(ctx(nc, g))],
        }],
    }
}

fn push_mrule(g: &mut Grammar, rule: MorphRuleDef) -> MRuleId {
    let id = MRuleId(g.mrules.len() as u32);
    g.mrules.push(rule);
    id
}

fn push_stratum(g: &mut Grammar, mrules: Vec<MRuleId>) -> StratumId {
    let id = StratumId(g.strata.len() as u8);
    g.strata.push(StratumDef {
        name: None,
        table: TableId(0),
        mrule_order: MorphRuleOrder::Linear,
        prules: vec![],
        mrules,
        templates: vec![],
        entries: vec![],
    });
    id
}

/// The `head="apa"(1+) + non-head="ka"(1+)` compounding rule, with the non-head syntactic-FS requirement and MPR restriction left open so each test can vary the gate independently.
fn compound_rule_with(
    g: &Grammar,
    non_head_required_syn_fs: FsId,
    non_head_prod_restrictions_mpr: &MprSet,
) -> MorphRuleDef {
    MorphRuleDef::Compounding(CompoundingRuleDef {
        xml_id: "c".into(),
        source_guid: None,
        name: None,
        blockable: false,
        max_apps: 1,
        inflect_before_compounding: false,
        derive_before_compounding: false,
        require_affixed_non_head: false,
        head_required_syn_fs: FsId(0), // EMPTY (interned first by the loader)
        non_head_required_syn_fs,
        out_syn_fs: FsId(0),
        head_prod_restrictions_mpr: MprSet::EMPTY,
        non_head_prod_restrictions_mpr: non_head_prod_restrictions_mpr.clone(),
        output_prod_restrictions_mpr: MprSet::EMPTY,
        obligatory_features: vec![],
        subrules: vec![CompoundingSubruleDef {
            vars: VarTable::default(),
            required_mpr: MprSet::EMPTY,
            excluded_mpr: MprSet::EMPTY,
            out_mpr: MprSet::EMPTY,
            head_lhs: vec![one_or_more("nc_any", g)],
            non_head_lhs: vec![one_or_more("nc_any", g)],
            rhs: vec![
                OutputAction::Copy(PartRef::Head(0)),
                OutputAction::Copy(PartRef::NonHead(0)),
            ],
        }],
    })
}

/// Pushes a lexicon entry, also registering a real `MorphemeInfo` at `StratumId(0)`: non-head resolution reads `entry.morpheme` back through `g.morphemes[..].stratum`, so an unregistered id would panic.
fn push_entry(g: &mut Grammar, syn_fs: FsId, mpr: &MprSet) -> LexEntryId {
    let morpheme = MorphemeId(g.morphemes.len() as u32);
    g.morphemes.push(MorphemeInfo {
        xml_key: format!("m{}", morpheme.0),
        source_msa_guid: None,
        source_msa_class: None,
        source_infl_type_guid: None,
        owner: None,
        morph_id: None,
        gloss: None,
        stratum: StratumId(0),
        properties: vec![],
        co_occurrence: vec![],
    });
    let id = LexEntryId(g.entries.len() as u32);
    g.entries.push(LexEntryDef {
        authored_id: format!("test-entry-{}", id.0),
        source_guid: None,
        morpheme,
        syn_fs,
        mpr: mpr.clone(),
        partial_reason: None,
        allomorphs: vec![],
        family: None,
        lexeme_morph_type: None,
    });
    id
}

/// Attaches a single root allomorph (id `AllomorphId(300)`, the sentinel every filter closure here returns) to the most recently pushed entry, giving `resolve_non_head_roots` a real def to find.
fn push_allomorph(g: &mut Grammar, entry: LexEntryId, text: &str) {
    let shape = shape_with_lanes(g, text);
    g.entries[entry.0 as usize]
        .allomorphs
        .push(RootAllomorphDef {
            xml_key: String::new(),
            id: AllomorphId(300),
            shape: SegmentedText {
                text: text.to_string(),
                shape,
            },
            is_bound: false,
            environments: vec![],
            co_occurrence: vec![],
            properties: vec![],
            stem_name: None,
            is_pattern: false,
        });
}

/// Whether the candidate set contains the head="apa" / non-head="ka" split.
fn has_apa_ka_split(g: &Grammar, out: &[Word]) -> bool {
    let want_head = char_defs(&shape_with_lanes(g, "apa"));
    let want_nh = char_defs(&shape_with_lanes(g, "ka"));
    out.iter().any(|w| {
        char_defs(&w.shape) == want_head
            && w.current_non_head().map(|nh| char_defs(&nh.shape)) == Some(want_nh.clone())
    })
}

/// A disjoint pair of single-feature syntactic FS values, enough to drive a real `is_unifiable` failure without needing a full feature system.
fn syn_fs(bit: u32) -> pg_featstruct::FeatureStruct {
    let mut b = FeatureStructBuilder::new();
    b.add(FeatId(0), FeatureValue::Symbolic(SymbolBits::single(bit)));
    b.build()
}

// A candidate split whose non-head is a lexicon root survives.

#[test]
fn split_survives_when_non_head_is_a_lexicon_root() {
    let mut g = load_alpha_grammar();
    let entry = push_entry(&mut g, FsId(0), &MprSet::EMPTY);
    push_allomorph(&mut g, entry, "ka");
    let rule = compound_rule_with(&g, FsId(0), &MprSet::EMPTY);
    let r = push_mrule(&mut g, rule);
    let s = push_stratum(&mut g, vec![r]);

    let filter_lookup = pg_rules::stratum::lookup_fn(|_st, _shape, _stats| {
        vec![pg_rules::word::ResolvedRoot::Grammar(
            pg_grammar_model::model::AllomorphId(300),
            entry,
        )]
    });
    let filter: NonHeadRootFilter = &filter_lookup;

    let cache = pg_rules::cache::RuleCache::build(&g);
    let out = analysis_with(
        &g,
        s,
        word(&g, "apaka", s),
        &AnalyzerConfig::default(),
        &WordBudget::new(usize::MAX),
        AnalysisOpts {
            non_head_root_filter: Some(filter),
            cache: Some(&cache),
            ..Default::default()
        },
    );
    assert!(!out.capped);
    assert!(
        has_apa_ka_split(&g, &out.words),
        "root found, both sub-checks trivial: split must survive"
    );
}

// A candidate split whose non-head is not a root (empty lexicon search) is dropped.

#[test]
fn split_dropped_when_non_head_is_not_a_root() {
    let mut g = load_alpha_grammar();
    let rule = compound_rule_with(&g, FsId(0), &MprSet::EMPTY);
    let r = push_mrule(&mut g, rule);
    let s = push_stratum(&mut g, vec![r]);

    let filter_lookup = pg_rules::stratum::lookup_fn(|_st, _shape, _stats| Vec::new());
    let filter: NonHeadRootFilter = &filter_lookup;

    let cache = pg_rules::cache::RuleCache::build(&g);
    let out = analysis_with(
        &g,
        s,
        word(&g, "apaka", s),
        &AnalyzerConfig::default(),
        &WordBudget::new(usize::MAX),
        AnalysisOpts {
            non_head_root_filter: Some(filter),
            cache: Some(&cache),
            ..Default::default()
        },
    );
    assert!(!out.capped);
    assert!(
        !has_apa_ka_split(&g, &out.words),
        "no matching root in the lexicon: the split must be thrown away, got {:?}",
        out.words
            .iter()
            .map(|w| char_defs(&w.shape))
            .collect::<Vec<_>>()
    );
}

// A root is found, but its MPR features fail `NonHeadProdRestrictionsMprFeatures`: dropped.

#[test]
fn split_dropped_when_root_found_but_mpr_restriction_unsatisfied() {
    let mut g = load_alpha_grammar();
    // The entry carries no MPR features at all.
    let entry = push_entry(&mut g, FsId(0), &MprSet::EMPTY);
    // The rule requires one — `CompoundMprFeaturesMatch` needs a nonempty intersection.
    let mut restriction = MprSet::EMPTY;
    restriction.insert(MprId(0));
    let rule = compound_rule_with(&g, FsId(0), &restriction);
    let r = push_mrule(&mut g, rule);
    let s = push_stratum(&mut g, vec![r]);

    let filter_lookup = pg_rules::stratum::lookup_fn(|_st, _shape, _stats| {
        vec![pg_rules::word::ResolvedRoot::Grammar(
            pg_grammar_model::model::AllomorphId(300),
            entry,
        )]
    });
    let filter: NonHeadRootFilter = &filter_lookup;

    let cache = pg_rules::cache::RuleCache::build(&g);
    let out = analysis_with(
        &g,
        s,
        word(&g, "apaka", s),
        &AnalyzerConfig::default(),
        &WordBudget::new(usize::MAX),
        AnalysisOpts {
            non_head_root_filter: Some(filter),
            cache: Some(&cache),
            ..Default::default()
        },
    );
    assert!(
        !has_apa_ka_split(&g, &out.words),
        "root exists but fails the MPR productivity-restriction match: split must be dropped"
    );
}

// A root is found, but its syntactic FS does not unify with `NonHeadRequiredSyntacticFeatureStruct`: dropped.

#[test]
fn split_dropped_when_root_found_but_syntactic_fs_conflicts() {
    let mut g = load_alpha_grammar();
    let entry_syn_fs = g.fs_interner.intern(syn_fs(1)); // e.g. "Verb"
    let entry = push_entry(&mut g, entry_syn_fs, &MprSet::EMPTY);
    let required_syn_fs = g.fs_interner.intern(syn_fs(0)); // e.g. "Noun" — disjoint bit
    let rule = compound_rule_with(&g, required_syn_fs, &MprSet::EMPTY);
    let r = push_mrule(&mut g, rule);
    let s = push_stratum(&mut g, vec![r]);

    let filter_lookup = pg_rules::stratum::lookup_fn(|_st, _shape, _stats| {
        vec![pg_rules::word::ResolvedRoot::Grammar(
            pg_grammar_model::model::AllomorphId(300),
            entry,
        )]
    });
    let filter: NonHeadRootFilter = &filter_lookup;

    let cache = pg_rules::cache::RuleCache::build(&g);
    let out = analysis_with(
        &g,
        s,
        word(&g, "apaka", s),
        &AnalyzerConfig::default(),
        &WordBudget::new(usize::MAX),
        AnalysisOpts {
            non_head_root_filter: Some(filter),
            cache: Some(&cache),
            ..Default::default()
        },
    );
    assert!(
        !has_apa_ka_split(&g, &out.words),
        "root exists but its syntactic FS conflicts with NonHeadRequiredSyntacticFeatureStruct: \
         split must be dropped"
    );
}

// With no filter configured, the split survives regardless of the rule's restrictions: backward compatibility with every pre-existing lexicon-free test.

#[test]
fn unfiltered_backward_compat_ignores_the_gate_entirely() {
    let mut g = load_alpha_grammar();
    // Same restriction as the MPR-mismatch test above, but with no filter wired in this time.
    let mut restriction = MprSet::EMPTY;
    restriction.insert(MprId(0));
    let rule = compound_rule_with(&g, FsId(0), &restriction);
    let r = push_mrule(&mut g, rule);
    let s = push_stratum(&mut g, vec![r]);

    let out = analysis_of(
        &g,
        s,
        word(&g, "apaka", s),
        &AnalyzerConfig::default(),
        &WordBudget::new(usize::MAX),
    );
    assert!(!out.capped);
    assert!(
        has_apa_ka_split(&g, &out.words),
        "no filter configured: the split must survive"
    );
}

// ---- prefix-answer skip (non-head copied first): skipped and unskipped agree -----------------------

/// The `non-head="ka"(1+) + head="apa"(1+)` rule: the non-head is a verbatim left-edge copy, so a prefix answer may skip splits.
fn non_head_first_rule(g: &Grammar) -> MorphRuleDef {
    let MorphRuleDef::Compounding(mut rule) = compound_rule_with(g, FsId(0), &MprSet::EMPTY) else {
        unreachable!()
    };
    rule.subrules[0].rhs = vec![
        OutputAction::Copy(PartRef::NonHead(0)),
        OutputAction::Copy(PartRef::Head(0)),
    ];
    MorphRuleDef::Compounding(rule)
}

/// A lexicon holding one root, "ka", that counts its searches and gives the prefix answer it was told to.
struct CountingLookup {
    ka: Vec<u32>,
    entry: LexEntryId,
    prefix: Option<Vec<bool>>,
    searches: std::sync::atomic::AtomicUsize,
}

impl pg_rules::stratum::RootOracle for CountingLookup {
    fn search(
        &self,
        _stratum: StratumId,
        shape: &Shape,
        _stats: Option<&pg_rules::stats::StatsCollector>,
    ) -> Vec<pg_rules::word::ResolvedRoot> {
        self.searches
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if char_defs(shape) == self.ka {
            vec![pg_rules::word::ResolvedRoot::Grammar(
                AllomorphId(300),
                self.entry,
            )]
        } else {
            Vec::new()
        }
    }
}

impl pg_rules::stratum::NonHeadLookup for CountingLookup {
    fn eligible_prefix_ends(
        &self,
        _stratum: StratumId,
        _non_head_required: FsId,
        _non_head_prod: &MprSet,
        _shape: &Shape,
    ) -> Option<Vec<bool>> {
        self.prefix.clone()
    }
}

/// Runs the rule over `text` with the given prefix answer; returns the analyses' shapes and how many root searches ran.
fn run_with_prefix(text: &str, prefix: Option<Vec<bool>>) -> (Vec<Vec<u32>>, usize) {
    run_with_prefix_shape(text, false, prefix)
}

fn run_with_prefix_shape(
    text: &str,
    first_optional: bool,
    prefix: Option<Vec<bool>>,
) -> (Vec<Vec<u32>>, usize) {
    let mut g = load_alpha_grammar();
    let entry = push_entry(&mut g, FsId(0), &MprSet::EMPTY);
    push_allomorph(&mut g, entry, "ka");
    let rule = non_head_first_rule(&g);
    let r = push_mrule(&mut g, rule);
    let s = push_stratum(&mut g, vec![r]);
    let lookup = CountingLookup {
        ka: char_defs(&shape_with_lanes(&g, "ka")),
        entry,
        prefix,
        searches: std::sync::atomic::AtomicUsize::new(0),
    };
    let filter: NonHeadRootFilter = &lookup;
    let cache = pg_rules::cache::RuleCache::build(&g);
    let out = analysis_with(
        &g,
        s,
        Word::new(shape_with_optional_first(&g, text, first_optional), s),
        &AnalyzerConfig::default(),
        &WordBudget::new(usize::MAX),
        AnalysisOpts {
            non_head_root_filter: Some(filter),
            cache: Some(&cache),
            ..Default::default()
        },
    );
    assert!(!out.capped);
    let mut shapes: Vec<Vec<u32>> = out.words.iter().map(|w| char_defs(&w.shape)).collect();
    shapes.sort();
    (
        shapes,
        lookup.searches.load(std::sync::atomic::Ordering::Relaxed),
    )
}

#[test]
fn prefix_skip_yields_the_same_analyses_as_searching_every_split() {
    // "aapa": no prefix is "ka"; the lexicon holds nothing else.
    let (unskipped, searched) = run_with_prefix("aapa", None);
    let (skipped, skipped_searches) = run_with_prefix("aapa", Some(vec![false; 5]));
    assert_eq!(skipped, unskipped);
    assert!(searched > 0, "without an answer every split is searched");
    assert_eq!(
        skipped_searches, 0,
        "an all-false answer skips the rule before any root search"
    );
}

#[test]
fn prefix_answer_with_an_eligible_end_still_searches() {
    // "kaapa": "ka" is a prefix, so an honest answer has a true at length 2 and the splits are searched as before.
    let (unskipped, _) = run_with_prefix("kaapa", None);
    let (answered, searches) =
        run_with_prefix("kaapa", Some(vec![false, false, true, false, false, false]));
    assert_eq!(answered, unskipped);
    assert!(!unskipped.is_empty(), "the 'ka' split must survive");
    assert!(searches > 0);
}

#[test]
fn prefix_answer_skips_each_split_that_ends_outside_it() {
    // "kaapa": only the length-2 prefix "ka" can be a root, so only the split with a 2-segment first member is searched.
    let (unskipped, every_split) = run_with_prefix("kaapa", None);
    let (answered, searches) =
        run_with_prefix("kaapa", Some(vec![false, false, true, false, false, false]));
    assert_eq!(answered, unskipped);
    assert!(!unskipped.is_empty(), "the 'ka' split must survive");
    assert!(every_split > 1, "the word has several splits");
    assert_eq!(
        searches, 1,
        "only the split ending at the eligible length is searched"
    );
}

#[test]
fn all_true_prefix_answer_searches_every_split() {
    let (unskipped, every_split) = run_with_prefix("kaapa", None);
    let (answered, searches) = run_with_prefix("kaapa", Some(vec![true; 6]));
    assert_eq!(answered, unskipped);
    assert_eq!(searches, every_split);
}

#[test]
fn prefix_answer_covers_a_first_member_that_starts_after_an_optional_segment() {
    // "pkaapa" with the leading "p" optional: "ka" is segments 1..3, so the answer at length 3 decides the split.
    let (unskipped, every_split) = run_with_prefix_shape("pkaapa", true, None);
    let mut honest = vec![false; 7];
    honest[3] = true;
    let (answered, searches) = run_with_prefix_shape("pkaapa", true, Some(honest));
    assert_eq!(answered, unskipped);
    assert!(!unskipped.is_empty(), "the 'ka' split must survive");
    assert!(every_split > searches);
    assert_eq!(searches, 1, "only the split ending at length 3 is searched");
}

#[test]
fn bare_prefix_batch_walks_once_across_multiple_bare_rules_and_keeps_parity() {
    struct BatchCountingLookup {
        ka: Vec<u32>,
        entry: LexEntryId,
        batch_calls: std::sync::atomic::AtomicUsize,
        single_calls: std::sync::atomic::AtomicUsize,
        searches: std::sync::atomic::AtomicUsize,
    }
    impl pg_rules::stratum::RootOracle for BatchCountingLookup {
        fn search(
            &self,
            _stratum: StratumId,
            shape: &Shape,
            _stats: Option<&pg_rules::stats::StatsCollector>,
        ) -> Vec<pg_rules::word::ResolvedRoot> {
            self.searches
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            if char_defs(shape) == self.ka {
                vec![pg_rules::word::ResolvedRoot::Grammar(
                    AllomorphId(300),
                    self.entry,
                )]
            } else {
                Vec::new()
            }
        }
    }

    impl pg_rules::stratum::NonHeadLookup for BatchCountingLookup {
        fn eligible_prefix_ends(
            &self,
            _stratum: StratumId,
            _non_head_required: FsId,
            _non_head_prod: &MprSet,
            shape: &Shape,
        ) -> Option<Vec<bool>> {
            self.single_calls
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Some(vec![false; shape.len().saturating_sub(1)])
        }
        fn eligible_prefix_ends_batch(
            &self,
            _stratum: StratumId,
            specs: &[(FsId, &MprSet)],
            shape: &Shape,
        ) -> Option<Vec<u64>> {
            self.batch_calls
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let mut out = vec![0u64; shape.len().saturating_sub(1)];
            let ka_match = char_defs(shape).starts_with(&self.ka);
            if ka_match && self.ka.len() < out.len() {
                for (bit, &(_, prod)) in specs.iter().enumerate() {
                    if prod.is_empty() {
                        out[self.ka.len()] |= 1u64 << bit;
                    }
                }
            }
            Some(out)
        }
    }

    let mut g = load_alpha_grammar();
    let entry = push_entry(&mut g, FsId(0), &MprSet::EMPTY);
    push_allomorph(&mut g, entry, "ka");
    let rule1 = non_head_first_rule(&g);
    let r1 = push_mrule(&mut g, rule1);
    let mut restricted_rule = non_head_first_rule(&g);
    if let MorphRuleDef::Compounding(def) = &mut restricted_rule {
        def.non_head_prod_restrictions_mpr = MprSet::from_bits(1);
    }
    let r2 = push_mrule(&mut g, restricted_rule);
    let s = push_stratum(&mut g, vec![r1, r2]);
    let cache = pg_rules::cache::RuleCache::build(&g);

    for word in ["aapa", "kaapa"] {
        let batched = BatchCountingLookup {
            ka: char_defs(&shape_with_lanes(&g, "ka")),
            entry,
            batch_calls: std::sync::atomic::AtomicUsize::new(0),
            single_calls: std::sync::atomic::AtomicUsize::new(0),
            searches: std::sync::atomic::AtomicUsize::new(0),
        };
        let got = analysis_with(
            &g,
            s,
            Word::new(shape_with_lanes(&g, word), s),
            &AnalyzerConfig::default(),
            &WordBudget::new(usize::MAX),
            AnalysisOpts {
                non_head_root_filter: Some(&batched),
                cache: Some(&cache),
                ..Default::default()
            },
        );
        let unskipped_lookup = CountingLookup {
            ka: char_defs(&shape_with_lanes(&g, "ka")),
            entry,
            prefix: None,
            searches: std::sync::atomic::AtomicUsize::new(0),
        };
        let want = analysis_with(
            &g,
            s,
            Word::new(shape_with_lanes(&g, word), s),
            &AnalyzerConfig::default(),
            &WordBudget::new(usize::MAX),
            AnalysisOpts {
                non_head_root_filter: Some(&unskipped_lookup),
                cache: Some(&cache),
                ..Default::default()
            },
        );
        let mut got_shapes: Vec<Vec<u32>> = got.words.iter().map(|w| char_defs(&w.shape)).collect();
        let mut want_shapes: Vec<Vec<u32>> =
            want.words.iter().map(|w| char_defs(&w.shape)).collect();
        got_shapes.sort();
        want_shapes.sort();
        assert_eq!(got_shapes, want_shapes, "{word}");
        assert_eq!(
            batched
                .batch_calls
                .load(std::sync::atomic::Ordering::Relaxed),
            1,
            "{word}: expected one shared batch walk across both bare rules"
        );
        assert_eq!(
            batched
                .single_calls
                .load(std::sync::atomic::Ordering::Relaxed),
            0,
            "{word}: expected no per-rule fallback walk"
        );
        if word == "aapa" {
            assert_eq!(
                batched.searches.load(std::sync::atomic::Ordering::Relaxed),
                0
            );
        }
    }
}
