use super::*;
use pg_shape::CdBits;

// Hand-built node constructors: `match_nodes_with_pattern` is a pure function over `&[GuessNode]`.

/// A concrete segment node (a real char-def, e.g. table id 1 = "a").
fn seg(cd: u32) -> GuessNode {
    GuessNode {
        kind: NodeKind::Segment,
        char_def: cd,
        lanes: vec![],
        cd_set: CdSet::Unrestricted,
        optional: false,
        iterative: false,
        deleted: false,
    }
}

/// A mandatory `[Any]` class-reference node: abstract, matches every segment.
fn any_class(optional: bool, iterative: bool) -> GuessNode {
    GuessNode {
        kind: NodeKind::Segment,
        char_def: NO_CHAR_DEF,
        lanes: vec![],
        cd_set: CdSet::Unrestricted,
        optional,
        iterative,
        deleted: false,
    }
}

/// A boundary node ("+"), optional (as every boundary is after segmentation).
fn boundary(cd: u32) -> GuessNode {
    GuessNode {
        kind: NodeKind::Boundary,
        char_def: cd,
        lanes: vec![],
        cd_set: CdSet::Unrestricted,
        optional: true,
        iterative: false,
        deleted: false,
    }
}

const A: u32 = 1; // the "a" char-def id used throughout these hand-built fixtures.
const I: u32 = 2; // a different literal char-def ("i").
const PLUS: u32 = 9; // the boundary char-def id ("+").

fn nodes(n: usize) -> Vec<GuessNode> {
    (0..n).map(|_| seg(A)).collect()
}

// Ported from `MorpherTests.TestMatchNodesWithPattern` (MorpherTests.cs:349-449).

/// C#'s "test feature matching" block: unifying two nodes that each constrain a different lane must produce a node carrying both constraints.
#[test]
fn unify_merges_disjoint_lane_constraints_from_both_sides() {
    let a_is_valuea = 0b01u64;
    let b_is_valueb = 0b01u64;
    let input = GuessNode {
        lanes: vec![a_is_valuea, u64::MAX],
        ..seg(A)
    };
    let pattern = GuessNode {
        lanes: vec![u64::MAX, b_is_valueb],
        ..seg(A)
    };
    let unified =
        unify_shape_nodes(&input, &pattern).expect("compatible: same char_def, unifiable lanes");
    assert_eq!(
        unified.lanes,
        vec![a_is_valuea, b_is_valueb],
        "both constraints must survive the unify"
    );
}

/// "Test sequences": different concrete char-defs never unify.
#[test]
fn one_node_against_a_different_literal_fails() {
    let got = match_nodes_with_pattern(&nodes(1), &[seg(I)]);
    assert!(got.is_empty());
}

#[test]
fn one_node_against_itself_matches_exactly_once() {
    let got = match_nodes_with_pattern(&nodes(1), &nodes(1));
    assert_eq!(got.len(), 1);
    assert_eq!(got[0], nodes(1));
}

#[test]
fn two_and_three_nodes_against_themselves_match_exactly_once() {
    for n in [2usize, 3] {
        let got = match_nodes_with_pattern(&nodes(n), &nodes(n));
        assert_eq!(got.len(), 1, "n={n}");
        assert_eq!(got[0], nodes(n), "n={n}");
    }
}

/// "Test optionality": `([Any])` -- zero or one real node.
#[test]
fn optional_class_matches_zero_or_one_node_but_not_two() {
    let pattern = vec![any_class(true, false)];
    assert_eq!(
        match_nodes_with_pattern(&nodes(0), &pattern).len(),
        1,
        "zero nodes: skip"
    );
    let one = match_nodes_with_pattern(&nodes(1), &pattern);
    assert_eq!(one.len(), 1, "one node: consume");
    assert_eq!(one[0], nodes(1));
    assert!(
        match_nodes_with_pattern(&nodes(2), &pattern).is_empty(),
        "two nodes: no path consumes both"
    );
}

/// "Test ambiguity": two independently optional slots; one node matches via either, two distinct paths.
#[test]
fn two_independent_optionals_are_ambiguous_for_one_node_but_not_zero_or_two() {
    let pattern = vec![any_class(true, false), any_class(true, false)];
    let zero = match_nodes_with_pattern(&nodes(0), &pattern);
    assert_eq!(zero.len(), 1, "zero nodes: skip both, one path");
    assert_eq!(zero[0], nodes(0));

    let one = match_nodes_with_pattern(&nodes(1), &pattern);
    assert_eq!(
        one.len(),
        2,
        "one node: two ways to place it (first slot or second slot)"
    );
    assert!(one.iter().all(|m| *m == nodes(1)));

    let two = match_nodes_with_pattern(&nodes(2), &pattern);
    assert_eq!(
        two.len(),
        1,
        "two nodes: both slots consumed, exactly one path"
    );
    assert_eq!(two[0], nodes(2));

    assert!(
        match_nodes_with_pattern(&nodes(3), &pattern).is_empty(),
        "three nodes: only two slots, no path"
    );
}

/// "Test Kleene star": zero, one, or more real nodes, always exactly one path.
#[test]
fn kleene_star_matches_any_count_with_exactly_one_path() {
    let pattern = vec![any_class(true, true)];
    for n in [0usize, 1, 2] {
        let got = match_nodes_with_pattern(&nodes(n), &pattern);
        assert_eq!(got.len(), 1, "n={n}");
        assert_eq!(got[0], nodes(n), "n={n}");
    }
}

/// "Test Kleene plus look alike": `[Any]+` -- `+` is a boundary marker, not a Kleene-plus operator.
#[test]
fn plus_after_class_is_a_boundary_not_kleene_plus() {
    let pattern = vec![any_class(false, false), boundary(PLUS)];
    assert!(
        match_nodes_with_pattern(&nodes(0), &pattern).is_empty(),
        "mandatory class needs >=1 node"
    );

    let one = match_nodes_with_pattern(&nodes(1), &pattern);
    assert_eq!(one.len(), 1);
    assert_eq!(
        one[0],
        nodes(1),
        "the boundary pattern slot is skipped (no boundary in the input)"
    );

    assert!(
        match_nodes_with_pattern(&nodes(2), &pattern).is_empty(),
        "second real node can't match a boundary"
    );
}

// Additional `unify_shape_nodes` coverage: identity narrowing, not in the C# test.

#[test]
fn kind_mismatch_never_unifies() {
    assert!(match_nodes_with_pattern(&[seg(A)], &[boundary(PLUS)]).is_empty());
}

#[test]
fn concrete_input_against_a_restricted_class_pattern_narrows_to_the_concrete_id() {
    let pattern_in_class = GuessNode {
        cd_set: CdSet::Members(CdBits::from_ids([A, I])),
        ..any_class(false, false)
    };
    let got = match_nodes_with_pattern(&[seg(A)], std::slice::from_ref(&pattern_in_class));
    assert_eq!(got.len(), 1);
    assert_eq!(
        got[0][0].char_def, A,
        "the unified node keeps the concrete identity"
    );

    let pattern_excludes = GuessNode {
        cd_set: CdSet::Members(CdBits::from_ids([I])),
        ..any_class(false, false)
    };
    assert!(
        match_nodes_with_pattern(&[seg(A)], &[pattern_excludes]).is_empty(),
        "A is not a member of the pattern's restricted class"
    );
}

#[test]
fn two_abstract_classes_unify_to_their_intersection() {
    let left = GuessNode {
        cd_set: CdSet::Members(CdBits::from_ids([1, 2, 3])),
        ..any_class(false, false)
    };
    let right = GuessNode {
        cd_set: CdSet::Members(CdBits::from_ids([2, 3, 4])),
        ..any_class(false, false)
    };
    let unified = unify_shape_nodes(&left, &right).expect("2,3 are shared");
    match unified.cd_set {
        CdSet::Members(b) => {
            assert_eq!(b.count(), 2);
            assert!(b.contains(2) && b.contains(3));
            assert!(!b.contains(1) && !b.contains(4));
        }
        CdSet::Unrestricted => panic!("expected a narrowed Members set"),
    }

    let disjoint_right = GuessNode {
        cd_set: CdSet::Members(CdBits::from_ids([9])),
        ..any_class(false, false)
    };
    assert!(
        unify_shape_nodes(&left, &disjoint_right).is_none(),
        "disjoint classes cannot unify"
    );
}

// `render_match`: the rendering half, against a tiny real table.

/// Grammar-load-based table probe, mirroring this crate's established test convention.
fn render_grammar() -> pg_grammar_model::model::Grammar {
    const XML: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>RenderMatchProbe</Name>
    <PartsOfSpeech><PartOfSpeech id="n"><Name>N</Name></PartOfSpeech></PartsOfSpeech>
    <CharacterDefinitionTable id="t1">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="cA"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cI"><Representations><Representation>i</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
      <BoundaryDefinitions>
        <BoundaryDefinition id="cPlus"><Representations><Representation>+</Representation></Representations></BoundaryDefinition>
      </BoundaryDefinitions>
    </CharacterDefinitionTable>
  </Language>
</HermitCrabInput>
"#;
    pg_grammar::load(XML).expect("render_match probe grammar loads")
}

#[test]
fn render_match_skips_boundaries_and_renders_concrete_and_class_nodes() {
    let g = render_grammar();
    let table = &g.char_tables[0];
    let a = table.lookup_nfd("a").unwrap().0;
    let i = table.lookup_nfd("i").unwrap().0;
    let plus = table.lookup_nfd("+").unwrap().0;
    let matched = vec![seg(a), boundary(plus), seg(i)];
    assert_eq!(
        render_match(table, &matched, GuessSpelling::FIRST_REPRESENTATION),
        "ai",
        "the boundary node must be skipped"
    );
}

#[test]
fn render_match_renders_the_first_matching_table_rep_for_an_abstract_node() {
    let g = render_grammar();
    let table = &g.char_tables[0];
    let a = table.lookup_nfd("a").unwrap().0;
    // An abstract node restricted to {"a"} renders "a" (table document order, first rep).
    let restricted = GuessNode {
        cd_set: CdSet::Members(CdBits::from_ids([a])),
        ..any_class(false, false)
    };
    assert_eq!(
        render_match(table, &[restricted], GuessSpelling::FIRST_REPRESENTATION),
        "a"
    );
}

#[test]
fn render_match_of_an_empty_match_is_the_empty_string() {
    let g = render_grammar();
    assert_eq!(
        render_match(&g.char_tables[0], &[], GuessSpelling::FIRST_REPRESENTATION),
        ""
    );
}

/// One character definition with two spellings (an independent vowel and its dependent sign), a base letter with an accented spelling, and a digraph pair that the greedy segmenter cannot read back from the text `abc`.
fn spelling_grammar() -> pg_grammar_model::model::Grammar {
    const XML: &str = r#"<HermitCrabInput><Language><Name>Spelling</Name>
    <PartsOfSpeech><PartOfSpeech id="n"><Name>N</Name></PartOfSpeech></PartsOfSpeech>
    <CharacterDefinitionTable id="t1"><Name>Main</Name><SegmentDefinitions>
      <SegmentDefinition id="cAi"><Representations><Representation>ஐ</Representation><Representation>ை</Representation></Representations></SegmentDefinition>
      <SegmentDefinition id="cA"><Representations><Representation>a</Representation><Representation>á</Representation></Representations></SegmentDefinition>
      <SegmentDefinition id="cB"><Representations><Representation>b</Representation></Representations></SegmentDefinition>
      <SegmentDefinition id="cAB"><Representations><Representation>ab</Representation></Representations></SegmentDefinition>
      <SegmentDefinition id="cBC"><Representations><Representation>bc</Representation></Representations></SegmentDefinition>
    </SegmentDefinitions></CharacterDefinitionTable>
    <Strata><Stratum characterDefinitionTable="t1"><Name>S</Name></Stratum></Strata>
  </Language></HermitCrabInput>"#;
    pg_grammar::load(XML).expect("spelling grammar loads")
}

#[test]
fn render_match_spells_as_typed_only_when_asked() {
    let g = spelling_grammar();
    let table = &g.char_tables[0];
    let ai = table.lookup_nfd("\u{0B90}").unwrap().0;
    let a = table.lookup_nfd("a").unwrap().0;
    let b = table.lookup_nfd("b").unwrap().0;
    let sign = [seg(ai), seg(a), seg(ai)];
    assert_eq!(
        render_match(table, &sign, GuessSpelling::FIRST_REPRESENTATION),
        "\u{0B90}a\u{0B90}",
        "an ordinary parse keeps the first spelling"
    );
    assert_eq!(
        render_match(table, &sign, GuessSpelling::as_typed("\u{0BC8}a\u{0BC8}")),
        "\u{0BC8}a\u{0BC8}"
    );
    // Read left to right: a plain and an accented spelling of one definition each keep their place, and the base letter never shadows the accented one.
    assert_eq!(
        render_match(
            table,
            &[seg(b), seg(a), seg(a)],
            GuessSpelling::as_typed("baa\u{0301}")
        ),
        "baa\u{0301}"
    );
    assert_eq!(
        render_match(
            table,
            &[seg(b), seg(a)],
            GuessSpelling::as_typed("ba\u{0301}")
        ),
        "ba\u{0301}"
    );
    // A spelling the typed word does not show falls back to the first.
    assert_eq!(
        render_match(table, &[seg(ai)], GuessSpelling::as_typed("zz")),
        "\u{0B90}"
    );
}

fn stratum_word(cds: &[u32]) -> Word {
    let mut b = pg_shape::ShapeBuilder::new();
    for &cd in cds {
        b.push_segment(cd);
    }
    Word::new(b.finish(), pg_grammar_model::model::StratumId(0))
}

fn class_root(class: &str) -> SuppliedRootData {
    SuppliedRootData {
        entry_id: "pgl_wild".into(),
        realization_id: format!("pgl_wild:{class}"),
        authority: pg_rules::word::SuppliedAuthorityData::Supplied,
        lexical_spelling: String::new(),
        gloss: String::new(),
        syn_fs: pg_featstruct::FeatureStruct::EMPTY,
        mpr: pg_grammar_model::model::MprSet::EMPTY,
        stratum: pg_grammar_model::model::StratumId(0),
    }
}

/// A rendered stem the stratum's table cannot read back is not tried, and every class it would have gone to is counted.
#[test]
fn a_wildcard_stem_the_table_cannot_read_back_is_counted_unwritable() {
    let g = spelling_grammar();
    let table = &g.char_tables[0];
    let a = table.lookup_nfd("a").unwrap().0;
    let bc = table.lookup_nfd("bc").unwrap().0;
    let roots = [class_root("sig0"), class_root("sig1")];
    // "a" + "bc" renders "abc", which greedy segmentation reads as "ab" and then a "c" no definition spells.
    let aw = stratum_word(&[a, bc]);
    let guess = WildcardGuess::new(
        &g,
        &roots,
        &aw,
        "abc",
        None,
        &pg_rules::trace::NoopSink,
        TraceHandle::DUMMY,
    );
    assert_eq!(guess.unwritable, 2);
    assert_eq!(guess.lanes(), 0);
    // A stem it can read back is tried in every class.
    let ab = stratum_word(&[a]);
    let guess = WildcardGuess::new(
        &g,
        &roots,
        &ab,
        "a",
        None,
        &pg_rules::trace::NoopSink,
        TraceHandle::DUMMY,
    );
    assert_eq!(guess.unwritable, 0);
    assert_eq!(guess.lanes(), 1);
    assert_eq!(guess.lane_remaining(0), 2);
}

/// An analysis word of `b` and `optional` reinsertable `a`s, as a deletion rule's unapplication leaves it: `lead` plain segments, then the optional ones.
fn word_with_optional(g: &pg_grammar_model::model::Grammar, lead: usize, optional: usize) -> Word {
    let table = &g.char_tables[0];
    let a = table.lookup_nfd("a").unwrap().0;
    let b = table.lookup_nfd("b").unwrap().0;
    let mut builder = pg_shape::ShapeBuilder::new();
    for _ in 0..lead {
        builder.push_segment(b);
    }
    for _ in 0..optional {
        builder.push_segment(a);
        builder.set_last_flags(pg_shape::NodeFlags::OPTIONAL);
    }
    Word::new(builder.finish(), pg_grammar_model::model::StratumId(0))
}

/// Every synthesis of every lane, the first lane (the visible stem) to the last.
fn in_lane_order(guess: &mut WildcardGuess<'_>) -> Vec<(String, bool)> {
    let mut out = Vec::new();
    for lane in 0..guess.lanes() {
        while guess.lane_next(lane).is_some() {
            out.push((guess.last.clone().unwrap().0, guess.last_hidden));
        }
    }
    out
}

fn guess_over<'a>(
    g: &pg_grammar_model::model::Grammar,
    roots: &'a [SuppliedRootData],
    aw: &'a Word,
) -> WildcardGuess<'a> {
    let keep = crate::overlay::StemFilter::new(|_| true);
    WildcardGuess::new(
        g,
        roots,
        aw,
        "ba",
        Some(&keep),
        &pg_rules::trace::NoopSink,
        TraceHandle::DUMMY,
    )
}

/// The segments a stem keeps are counted from the end of the reinsertable ones, one to three of them, never more than the word has.
#[test]
fn the_kept_segment_counts_are_the_last_one_to_three() {
    assert_eq!(kept_counts(0, true), vec![0]);
    assert_eq!(kept_counts(1, true), vec![0, 1]);
    assert_eq!(kept_counts(2, true), vec![0, 1, 2]);
    assert_eq!(kept_counts(3, true), vec![0, 1, 2, 3]);
    assert_eq!(kept_counts(40, true), vec![0, 1, 2, 3]);
    assert_eq!(kept_counts(5, false), vec![0]);
}

/// A word with many reinsertable segments (more than a machine word holds) still gives its visible stem and three hidden ones.
#[test]
fn forty_reinsertable_segments_give_four_stems_and_no_panic() {
    let g = spelling_grammar();
    let roots = [class_root("sig0")];
    let aw = word_with_optional(&g, 1, 40);
    let mut guess = guess_over(&g, &roots, &aw);
    let texts = in_lane_order(&mut guess);
    let texts: Vec<(&str, bool)> = texts.iter().map(|(t, h)| (t.as_str(), *h)).collect();
    assert_eq!(
        texts,
        vec![("b", false), ("ba", true), ("baa", true), ("baaa", true)]
    );
}

/// When every segment is reinsertable the visible stem is empty and not tried: the stems that remain are hidden, and say so.
#[test]
fn a_word_of_only_reinsertable_segments_has_only_hidden_stems() {
    let g = spelling_grammar();
    let roots = [class_root("sig0"), class_root("sig1")];
    let aw = word_with_optional(&g, 0, 2);
    let mut guess = guess_over(&g, &roots, &aw);
    assert!(guess.lane_hidden(0));
    let seen = in_lane_order(&mut guess);
    assert_eq!(
        seen,
        vec![
            ("a".to_string(), true),
            ("a".to_string(), true),
            ("aa".to_string(), true),
            ("aa".to_string(), true)
        ]
    );
}

/// The visible stem comes first and is not hidden; the hidden stem follows once every class has been tried on the visible one.
#[test]
fn the_visible_stem_is_tried_in_every_class_before_the_hidden_one() {
    let g = spelling_grammar();
    let roots = [class_root("sig0"), class_root("sig1")];
    let aw = word_with_optional(&g, 1, 1);
    let mut guess = guess_over(&g, &roots, &aw);
    let order: Vec<bool> = in_lane_order(&mut guess)
        .into_iter()
        .map(|(_, hidden)| hidden)
        .collect();
    assert_eq!(order, vec![false, false, true, true]);
}

/// Feature-bearing table with `a` before `e` (both two-rep) and single-`CharDef` multi-rep `o`/`ó`.
fn harmony_recovery_grammar() -> pg_grammar_model::model::Grammar {
    const XML: &str = r#"<HermitCrabInput><Language><Name>HarmonyRecovery</Name>
    <PartsOfSpeech><PartOfSpeech id="n"><Name>N</Name></PartOfSpeech></PartsOfSpeech>
    <PhonologicalFeatureSystem>
      <SymbolicFeature id="featVoc"><Name>voc</Name>
        <Symbols><Symbol id="vp">+</Symbol><Symbol id="vm">-</Symbol></Symbols>
      </SymbolicFeature>
      <SymbolicFeature id="featHigh"><Name>high</Name>
        <Symbols><Symbol id="hp">+</Symbol><Symbol id="hm">-</Symbol></Symbols>
      </SymbolicFeature>
      <SymbolicFeature id="featBack"><Name>back</Name>
        <Symbols><Symbol id="bp">+</Symbol><Symbol id="bm">-</Symbol></Symbols>
      </SymbolicFeature>
    </PhonologicalFeatureSystem>
    <CharacterDefinitionTable id="t1"><Name>Main</Name><SegmentDefinitions>
      <SegmentDefinition id="cA">
        <Representations><Representation>a</Representation><Representation>a&#x0301;</Representation></Representations>
        <FeatureValue feature="featVoc" symbolValues="vp" />
        <FeatureValue feature="featHigh" symbolValues="hm" />
        <FeatureValue feature="featBack" symbolValues="bp" />
      </SegmentDefinition>
      <SegmentDefinition id="cE">
        <Representations><Representation>e</Representation><Representation>e&#x0301;</Representation></Representations>
        <FeatureValue feature="featVoc" symbolValues="vp" />
        <FeatureValue feature="featHigh" symbolValues="hm" />
        <FeatureValue feature="featBack" symbolValues="bm" />
      </SegmentDefinition>
      <SegmentDefinition id="cO">
        <Representations><Representation>o</Representation><Representation>o&#x0301;</Representation></Representations>
        <FeatureValue feature="featVoc" symbolValues="vp" />
        <FeatureValue feature="featHigh" symbolValues="hp" />
        <FeatureValue feature="featBack" symbolValues="bp" />
      </SegmentDefinition>
      <SegmentDefinition id="cB">
        <Representations><Representation>b</Representation></Representations>
        <FeatureValue feature="featVoc" symbolValues="vm" />
        <FeatureValue feature="featHigh" symbolValues="hm" />
        <FeatureValue feature="featBack" symbolValues="bm" />
      </SegmentDefinition>
      <SegmentDefinition id="cN">
        <Representations><Representation>n</Representation></Representations>
        <FeatureValue feature="featVoc" symbolValues="vm" />
        <FeatureValue feature="featHigh" symbolValues="hm" />
        <FeatureValue feature="featBack" symbolValues="bp" />
      </SegmentDefinition>
      <SegmentDefinition id="cH">
        <Representations><Representation>h</Representation></Representations>
        <FeatureValue feature="featVoc" symbolValues="vm" />
        <FeatureValue feature="featHigh" symbolValues="hp" />
        <FeatureValue feature="featBack" symbolValues="bm" />
      </SegmentDefinition>
    </SegmentDefinitions></CharacterDefinitionTable>
    <Strata><Stratum characterDefinitionTable="t1"><Name>S</Name></Stratum></Strata>
  </Language></HermitCrabInput>"#;
    pg_grammar::load(XML).expect("harmony recovery grammar loads")
}

/// Build a widened `{a, e}` node whose stored `char_def` stays concrete `a` (as on a feature-bearing table).
fn widened_low_vowel(table: &CharDefTable) -> GuessNode {
    let a = table.lookup_nfd("a").unwrap().0;
    let e = table.lookup_nfd("e").unwrap().0;
    let mut lanes = table.get(CharDefId(a)).matching_lanes();
    let e_lanes = table.get(CharDefId(e)).matching_lanes();
    for (slot, el) in lanes.iter_mut().zip(&e_lanes) {
        *slot |= *el;
    }
    GuessNode {
        kind: NodeKind::Segment,
        char_def: a,
        lanes,
        cd_set: CdSet::Unrestricted,
        optional: false,
        iterative: false,
        deleted: false,
    }
}

#[test]
fn recover_underspecified_counts_distinct_char_defs_even_when_char_def_is_concrete() {
    let g = harmony_recovery_grammar();
    let table = &g.char_tables[0];
    let o = table.lookup_nfd("o").unwrap().0;
    let b = table.lookup_nfd("b").unwrap().0;
    let n = table.lookup_nfd("n").unwrap().0;
    let low_v = widened_low_vowel(table);
    let o_node = GuessNode {
        lanes: table.get(CharDefId(o)).matching_lanes(),
        ..seg(o)
    };
    let b_node = GuessNode {
        lanes: table.get(CharDefId(b)).matching_lanes(),
        ..seg(b)
    };
    let n_node = GuessNode {
        lanes: table.get(CharDefId(n)).matching_lanes(),
        ..seg(n)
    };

    // Single-CharDef `o`/`ó` renders as `o`; the widened `{a, e}` node recovers `e` from NFC and NFD.
    let matched = [b_node, o_node, n_node, low_v];
    assert_eq!(
        render_match(table, &matched, GuessSpelling::FIRST_REPRESENTATION),
        "bona"
    );
    assert_eq!(
        render_match(
            table,
            &matched,
            GuessSpelling::recover_underspecified("b\u{00F3}ne")
        ),
        "bone"
    );
    assert_eq!(
        render_match(
            table,
            &matched,
            GuessSpelling::recover_underspecified("bo\u{0301}ne")
        ),
        "bone"
    );
}

#[test]
fn recover_underspecified_canonicalizes_multi_rep_winning_char_def_to_its_first_rep() {
    let g = harmony_recovery_grammar();
    let table = &g.char_tables[0];
    let b = table.lookup_nfd("b").unwrap().0;
    let low_v = widened_low_vowel(table);
    let b_node = GuessNode {
        lanes: table.get(CharDefId(b)).matching_lanes(),
        ..seg(b)
    };
    let matched = [b_node, low_v];
    // Input uses accented `é` (NFC or NFD); recovered CharDef is `cE`, emitted as `cE`'s first rep `e`.
    assert_eq!(
        render_match(
            table,
            &matched,
            GuessSpelling::recover_underspecified("b\u{00E9}")
        ),
        "be"
    );
    assert_eq!(
        render_match(
            table,
            &matched,
            GuessSpelling::recover_underspecified("be\u{0301}")
        ),
        "be"
    );
}

#[test]
fn recover_underspecified_handles_deleted_stem_segment_without_desyncing() {
    let g = harmony_recovery_grammar();
    let table = &g.char_tables[0];
    let b = table.lookup_nfd("b").unwrap().0;
    let n = table.lookup_nfd("n").unwrap().0;
    let h = table.lookup_nfd("h").unwrap().0;
    let b_node = GuessNode {
        lanes: table.get(CharDefId(b)).matching_lanes(),
        ..seg(b)
    };
    let n_node = GuessNode {
        lanes: table.get(CharDefId(n)).matching_lanes(),
        ..seg(n)
    };
    let h_node = GuessNode {
        lanes: table.get(CharDefId(h)).matching_lanes(),
        ..seg(h)
    };
    let low_v = widened_low_vowel(table);
    let matched = [b_node, low_v.clone(), n_node, h_node, low_v];
    // Unwritten `h` prevents exact match; the DP skips `h` and still recovers both `e` vowels.
    assert_eq!(
        render_match(
            table,
            &matched,
            GuessSpelling::recover_underspecified("bene")
        ),
        "benhe"
    );
    // With prefix `e` stripped from `eabana`, the DP prefers the contiguous stem `bana` over stealing prefix `e`.
    let matched_pref = [
        widened_low_vowel(table),
        GuessNode {
            lanes: table.get(CharDefId(b)).matching_lanes(),
            ..seg(b)
        },
        GuessNode {
            lanes: table.get(CharDefId(h)).matching_lanes(),
            ..seg(h)
        },
        widened_low_vowel(table),
        GuessNode {
            lanes: table.get(CharDefId(n)).matching_lanes(),
            ..seg(n)
        },
        widened_low_vowel(table),
    ];
    assert_eq!(
        render_match(
            table,
            &matched_pref,
            GuessSpelling::recover_underspecified("eabana")
        ),
        "abhana"
    );
}

#[test]
fn recover_underspecified_falls_back_cleanly_on_mismatch_and_ambiguous_alignment() {
    let g = harmony_recovery_grammar();
    let table = &g.char_tables[0];
    let b = table.lookup_nfd("b").unwrap().0;
    let b_node = GuessNode {
        lanes: table.get(CharDefId(b)).matching_lanes(),
        ..seg(b)
    };
    let low_v = widened_low_vowel(table);

    // No match in input -> falls back to FIRST_REPRESENTATION.
    assert_eq!(
        render_match(
            table,
            &[b_node.clone(), low_v.clone()],
            GuessSpelling::recover_underspecified("zzz")
        ),
        "ba"
    );
    // Ambiguous repeated pattern -> deterministic, bounded, picks earliest exact match.
    assert_eq!(
        render_match(
            table,
            &[low_v.clone(), b_node],
            GuessSpelling::recover_underspecified("ebabe")
        ),
        "eb"
    );
    // Prefers skipping trailing nodes with zero interior char gap over leaping across `b` to grab the second `e`.
    assert_eq!(
        render_match(
            table,
            &[low_v.clone(), low_v.clone(), low_v],
            GuessSpelling::recover_underspecified("ebe")
        ),
        "eaa"
    );
}

#[test]
fn recover_underspecified_falls_back_on_work_cap_and_dp_cell_limit() {
    let g = harmony_recovery_grammar();
    let table = &g.char_tables[0];
    let low_v = widened_low_vowel(table);

    // Exhausted work budget stops exact alignment cleanly and falls back to `a` without running the DP.
    let budget = pg_fst::work::WorkBudget::new(1);
    let _scope = budget.enter();
    assert_eq!(
        render_match(
            table,
            &[low_v.clone(), low_v.clone()],
            GuessSpelling::recover_underspecified("ee")
        ),
        "aa"
    );
    assert!(budget.capped());
    drop(_scope);

    // Inputs whose `nodes.len() * char_count` exceeds `RECOVER_DP_CELL_LIMIT` fall back without allocating the DP table.
    let nodes = vec![low_v; 130];
    let word = "e".repeat(130) + "z";
    assert_eq!(
        render_match(table, &nodes, GuessSpelling::recover_underspecified(&word)),
        "e".repeat(130)
    );
    // Exact match succeeds on the first 130 `e`s; mismatching with `b` forces DP bail-out to `a`.
    let mismatch = "b".repeat(130);
    assert_eq!(
        render_match(
            table,
            &nodes,
            GuessSpelling::recover_underspecified(&mismatch)
        ),
        "a".repeat(130)
    );
}
