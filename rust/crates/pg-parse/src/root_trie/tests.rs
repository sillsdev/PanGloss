use super::*;

/// Test helper: a concrete-node path; `cd_set` is never consulted for a concrete edge.
fn concrete(segs: &[(u32, Vec<u64>)]) -> Vec<(u32, Vec<u64>, CdSet)> {
    segs.iter()
        .map(|(cd, l)| (*cd, l.clone(), CdSet::Unrestricted))
        .collect()
}

// A tiny hand-built trie: cd 10="p"[0b01], cd 11="a"[0b10], cd 12="b"[0b01]; roots A=/pa/, B=/pab/, C=/a/.
fn tiny_trie() -> RootAllomorphTrie {
    let mut t = RootAllomorphTrie {
        nodes: vec![TrieNode::default()],
        table: TableId(0),
        feat_width: 1,
        featureless: false,
        featureless_cds: CdBits::empty(),
        provisional_cds: CdBits::empty(),
        defined_cds: CdBits::empty(),
        allomorph_count: 0,
    };
    t.add_path(
        &concrete(&[(10, vec![0b01]), (11, vec![0b10])]),
        AllomorphId(100),
        LexEntryId(0),
    );
    t.add_path(
        &concrete(&[(10, vec![0b01]), (11, vec![0b10]), (12, vec![0b01])]),
        AllomorphId(101),
        LexEntryId(1),
    );
    t.add_path(
        &concrete(&[(11, vec![0b10])]),
        AllomorphId(102),
        LexEntryId(2),
    );
    t
}

#[test]
fn built_trie_keeps_original_lanes_and_compacts_its_nodes() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../conformance-staging/edge-cases/adjacent-nullable-copies/grammar.xml");
    let grammar = pg_grammar::load(&std::fs::read_to_string(path).unwrap()).unwrap();
    assert!(!grammar.phon_features.is_empty());
    let mut checked = 0;
    for (index, stratum) in grammar.strata.iter().enumerate() {
        let table = &grammar.char_tables[stratum.table.0 as usize];
        let width = grammar.phon_features.len();
        let lanes = construction_lanes(table, width, LANE_CACHE_BUDGET);
        let cached = lanes.as_ref().unwrap();
        let bytes = cached.len() * std::mem::size_of::<Box<[u64]>>()
            + cached
                .iter()
                .map(|row| std::mem::size_of_val(row.as_ref()))
                .sum::<usize>();
        assert!(bytes <= LANE_CACHE_BUDGET);
        let trie = RootAllomorphTrie::build(&grammar, StratumId(index as u8));
        assert_eq!(trie.nodes.capacity(), trie.nodes.len());
        for node in &trie.nodes {
            assert_eq!(node.edges.capacity(), node.edges.len());
            assert_eq!(node.accepts.capacity(), node.accepts.len());
        }
        for entry in &stratum.entries {
            for allo in &grammar.entries[entry.0 as usize].allomorphs {
                if allo.is_pattern {
                    continue;
                }
                let segments = shape_segments(&allo.shape.shape, table, lanes.as_deref(), width);
                for (cd, actual, _) in segments {
                    assert_eq!(actual.as_ref(), char_def_lanes(table, cd, width));
                    checked += 1;
                }
                assert!(trie
                    .search(&grammar, &allo.shape.shape)
                    .contains(&(allo.id, *entry)));
            }
        }
    }
    assert!(checked > 0);
}

#[test]
fn oversized_lane_table_falls_back_without_changing_root_lookup() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../conformance-staging/edge-cases/adjacent-nullable-copies/grammar.xml");
    let xml = std::fs::read_to_string(path).unwrap();
    let features: String = (0..512).map(|i| format!("<SymbolicFeature id=\"extra{i}\"><Name>extra{i}</Name><Symbols><Symbol id=\"v{i}\">v</Symbol></Symbols></SymbolicFeature>")).collect();
    let boundaries: String = (0..512).map(|i| format!("<BoundaryDefinition id=\"boundary{i}\"><Representations><Representation>boundary{i}</Representation></Representations></BoundaryDefinition>")).collect();
    let xml = xml.replace("</PhonologicalFeatureSystem>", &format!("{features}</PhonologicalFeatureSystem>"))
        .replace("</CharacterDefinitionTable>", &format!("<BoundaryDefinitions>{boundaries}</BoundaryDefinitions></CharacterDefinitionTable>"));
    let grammar = pg_grammar::load(&xml).unwrap();
    let stratum = &grammar.strata[0];
    let table = &grammar.char_tables[stratum.table.0 as usize];
    let width = grammar.phon_features.len();
    let needed: usize = table
        .iter()
        .map(|(_, cd)| {
            std::mem::size_of::<Box<[u64]>>()
                + (cd.feature_lanes().len() + 1) * std::mem::size_of::<u64>()
        })
        .sum();
    assert!(needed > LANE_CACHE_BUDGET);
    let bounded = construction_lanes(table, width, LANE_CACHE_BUDGET);
    assert!(bounded.is_none());
    let bounded_bytes = bounded.as_ref().map_or(0, |rows| {
        rows.len() * std::mem::size_of::<Box<[u64]>>()
            + rows
                .iter()
                .map(|row| std::mem::size_of_val(row.as_ref()))
                .sum::<usize>()
    });
    assert!(bounded_bytes <= LANE_CACHE_BUDGET);
    let cached = construction_lanes(table, width, needed).unwrap();
    let actual_bytes = cached.len() * std::mem::size_of::<Box<[u64]>>()
        + cached
            .iter()
            .map(|row| row.len() * std::mem::size_of::<u64>())
            .sum::<usize>();
    assert_eq!(actual_bytes, needed);
    for (id, _) in table.iter() {
        assert_eq!(
            cached[id.0 as usize].as_ref(),
            char_def_lanes(table, id.0, width)
        );
    }
    let fallback = RootAllomorphTrie::build(&grammar, StratumId(0));
    let reference = RootAllomorphTrie::build_with_lane_budget(&grammar, StratumId(0), needed);
    let mut checked = 0;
    for entry in &stratum.entries {
        for allo in &grammar.entries[entry.0 as usize].allomorphs {
            if allo.is_pattern {
                continue;
            }
            let segments = shape_segments(&allo.shape.shape, table, None, width);
            assert!(segments
                .iter()
                .all(|(_, lanes, _)| matches!(lanes, Cow::Owned(_))));
            for (cd, lanes, _) in segments {
                assert_eq!(lanes.as_ref(), char_def_lanes(table, cd, width));
                checked += 1;
            }
            let got = fallback.search(&grammar, &allo.shape.shape);
            assert_eq!(got, reference.search(&grammar, &allo.shape.shape));
            assert!(got.contains(&(allo.id, *entry)));
        }
    }
    assert!(checked > 0);
}

#[test]
fn exact_match_returns_the_root() {
    let t = tiny_trie();
    // Search /p a/ (exact same char_defs + lanes as root A) ⇒ {allo 100}.
    let got = t.search_segs(&[(10, vec![0b01]), (11, vec![0b10])]);
    assert_eq!(got, vec![(AllomorphId(100), LexEntryId(0))]);
}

#[test]
fn prefix_of_a_longer_root_does_not_accept() {
    let t = tiny_trie();
    // /p a b/ is root B, not A: end-anchored, so /p a/ must NOT return B, and /p a b/ returns B only.
    let got = t.search_segs(&[(10, vec![0b01]), (11, vec![0b10]), (12, vec![0b01])]);
    assert_eq!(got, vec![(AllomorphId(101), LexEntryId(1))]);
}

#[test]
fn feature_unification_matches_underspecified_input() {
    let t = tiny_trie();
    // Superset lane [0b11] unifies with stored [0b01] (AND != 0); this is unification, not identity.
    let got = t.search_segs(&[(10, vec![0b11]), (11, vec![0b10])]);
    assert_eq!(got, vec![(AllomorphId(100), LexEntryId(0))]);
}

#[test]
fn feature_conflict_rejects_despite_char_def_match() {
    let t = tiny_trie();
    // Same char_def, but lanes [0b10] conflict with stored [0b01] (AND = 0): features clash despite char_def match.
    let got = t.search_segs(&[(10, vec![0b10]), (11, vec![0b10])]);
    assert!(got.is_empty(), "feature conflict must reject, got {got:?}");
}

#[test]
fn char_def_mismatch_rejects() {
    let t = tiny_trie();
    // char_def 99 has no edge at the root node, so no match even though lanes could unify.
    let got = t.search_segs(&[(99, vec![0b01]), (11, vec![0b10])]);
    assert!(got.is_empty(), "char_def mismatch must reject, got {got:?}");
}

// The build-time unifiability closure (Design A) as an equality-miss fallback in `edge_matches`.

#[test]
fn closure_cross_matches_a_distinct_unifiable_char_def_only_when_provided() {
    let t = tiny_trie();
    // Declares cd 10 and cd 99 (a distinct char_def) as closure siblings.
    let mut closure = vec![CdBits::empty(); 100];
    closure[10].insert(10);
    closure[10].insert(99);
    closure[99].insert(99);
    closure[99].insert(10);

    // With Some(closure) and lane-compatible input, the equality-miss fallback lets root A's edge match.
    let got = t.search_segs_with_closure(&[(99, vec![0b01]), (11, vec![0b10])], Some(&closure));
    assert_eq!(
        got,
        vec![(AllomorphId(100), LexEntryId(0))],
        "closure hit must cross-match"
    );

    // The same query with closure = None must not match: closure absent means bit-for-bit prior behavior.
    let got_none = t.search_segs_with_closure(&[(99, vec![0b01]), (11, vec![0b10])], None);
    assert!(
        got_none.is_empty(),
        "closure disabled must still reject a distinct char_def"
    );
}

#[test]
fn closure_membership_does_not_bypass_the_lane_conjunct() {
    let t = tiny_trie();
    // cd 10 and cd 99 are still declared closure siblings...
    let mut closure = vec![CdBits::empty(); 100];
    closure[10].insert(99);
    closure[99].insert(10);
    // ...but this query's lanes for cd 99 are [0b10], conflicting with the stored edge's [0b01]: the closure hit is refined by the existing `flat_unifiable` conjunct, never a substitute for it.
    let got = t.search_segs_with_closure(&[(99, vec![0b10]), (11, vec![0b10])], Some(&closure));
    assert!(
        got.is_empty(),
        "closure membership must not bypass the phonological-lane conjunct"
    );
}

#[test]
fn closure_present_but_unrelated_char_defs_still_reject() {
    let t = tiny_trie();
    // A closure exists but declares no relation for cd 99 (an all-empty row), so it must behave exactly like the no-closure case.
    let closure = vec![CdBits::empty(); 100];
    let got = t.search_segs_with_closure(&[(99, vec![0b01]), (11, vec![0b10])], Some(&closure));
    assert!(
        got.is_empty(),
        "an empty closure row must not manufacture a match"
    );
}

#[test]
fn single_segment_root_matches_and_is_distinct_from_prefixes() {
    let t = tiny_trie();
    // /a/ is root C. It must NOT collide with the /p .../ paths.
    let got = t.search_segs(&[(11, vec![0b10])]);
    assert_eq!(got, vec![(AllomorphId(102), LexEntryId(2))]);
}

#[test]
fn homographs_accumulate_at_one_accepting_node() {
    // Two entries sharing the identical surface /p a/ both accept at the same node.
    let mut t = tiny_trie();
    t.add_path(
        &concrete(&[(10, vec![0b01]), (11, vec![0b10])]),
        AllomorphId(200),
        LexEntryId(7),
    );
    let got = t.search_segs(&[(10, vec![0b01]), (11, vec![0b10])]);
    assert_eq!(
        got,
        vec![
            (AllomorphId(100), LexEntryId(0)),
            (AllomorphId(200), LexEntryId(7))
        ],
    );
}

#[test]
fn empty_and_too_long_inputs_do_not_match() {
    let t = tiny_trie();
    // Empty input: root node has no accepts ⇒ nothing.
    assert!(t.search_segs(&[]).is_empty());
    // /p a b b/: after /p a b/ there is no further edge ⇒ end-anchored fail.
    let got = t.search_segs(&[
        (10, vec![0b01]),
        (11, vec![0b10]),
        (12, vec![0b01]),
        (12, vec![0b01]),
    ]);
    assert!(got.is_empty());
}

#[test]
fn zero_phon_feature_discrimination_is_by_char_def() {
    // A synthetic feat_width-0 stratum (all lanes empty): no real grammar builds one any more (phon_features always has the synthetic Type feature), so this is a decoupled exercise of the width-0 codepath.
    let mut t = RootAllomorphTrie {
        nodes: vec![TrieNode::default()],
        table: TableId(0),
        feat_width: 0,
        featureless: false,
        featureless_cds: CdBits::empty(),
        provisional_cds: CdBits::empty(),
        defined_cds: CdBits::empty(),
        allomorph_count: 0,
    };
    t.add_path(
        &concrete(&[(1, vec![]), (2, vec![])]),
        AllomorphId(1),
        LexEntryId(0),
    ); // /b a/
    t.add_path(
        &concrete(&[(3, vec![]), (4, vec![])]),
        AllomorphId(2),
        LexEntryId(1),
    ); // /m u/
    assert_eq!(
        t.search_segs(&[(1, vec![]), (2, vec![])]),
        vec![(AllomorphId(1), LexEntryId(0))]
    );
    assert_eq!(
        t.search_segs(&[(3, vec![]), (4, vec![])]),
        vec![(AllomorphId(2), LexEntryId(1))]
    );
    // A different length or a swapped char_def must not match either root.
    assert!(t.search_segs(&[(1, vec![]), (4, vec![])]).is_empty());
    assert_eq!(t.allomorph_count(), 2);
}

// Pattern-derived (NO_CHAR_DEF + CdSet) edges, loader N3 end-to-end.

/// A root "b[Vowel]t" (cd 20="b", cd 22="t"; Vowel = {21, 23}) — the loader-N3 fixture shape.
fn pattern_trie() -> RootAllomorphTrie {
    let mut t = RootAllomorphTrie {
        nodes: vec![TrieNode::default()],
        table: TableId(0),
        feat_width: 0,
        featureless: false,
        featureless_cds: CdBits::empty(),
        provisional_cds: CdBits::empty(),
        defined_cds: CdBits::empty(),
        allomorph_count: 0,
    };
    t.add_path(
        &[
            (20, vec![], CdSet::Unrestricted),
            (
                NO_CHAR_DEF,
                vec![],
                CdSet::Members(CdBits::from_ids([21, 23])),
            ),
            (22, vec![], CdSet::Unrestricted),
        ],
        AllomorphId(300),
        LexEntryId(9),
    );
    t
}

#[test]
fn pattern_edge_matches_each_class_member() {
    let t = pattern_trie();
    // Both "bat" (21) and "bet" (23) reach the accept through the class edge.
    assert_eq!(
        t.search_segs(&[(20, vec![]), (21, vec![]), (22, vec![])]),
        vec![(AllomorphId(300), LexEntryId(9))],
    );
    assert_eq!(
        t.search_segs(&[(20, vec![]), (23, vec![]), (22, vec![])]),
        vec![(AllomorphId(300), LexEntryId(9))],
    );
}

#[test]
fn pattern_edge_rejects_a_non_member() {
    let t = pattern_trie();
    // "bit" (24 not in {21, 23}): the membership gate must reject even though a NO_CHAR_DEF edge exists there and the empty lanes trivially unify.
    assert!(t
        .search_segs(&[(20, vec![]), (24, vec![]), (22, vec![])])
        .is_empty());
}

#[test]
fn no_char_def_query_still_passes_a_pattern_edge() {
    let t = pattern_trie();
    // A reinserted/unidentified query segment (NO_CHAR_DEF) keeps its wildcard behavior against pattern edges too.
    assert_eq!(
        t.search_segs(&[(20, vec![]), (NO_CHAR_DEF, vec![]), (22, vec![])]),
        vec![(AllomorphId(300), LexEntryId(9))],
    );
}

#[test]
fn distinct_class_edges_do_not_merge() {
    // Two pattern roots whose classes differ must get separate edges: "x[A]" with A={1} and "x[B]" with B={2}.
    let mut t = RootAllomorphTrie {
        nodes: vec![TrieNode::default()],
        table: TableId(0),
        feat_width: 0,
        featureless: false,
        featureless_cds: CdBits::empty(),
        provisional_cds: CdBits::empty(),
        defined_cds: CdBits::empty(),
        allomorph_count: 0,
    };
    t.add_path(
        &[
            (5, vec![], CdSet::Unrestricted),
            (NO_CHAR_DEF, vec![], CdSet::Members(CdBits::from_ids([1]))),
        ],
        AllomorphId(1),
        LexEntryId(0),
    );
    t.add_path(
        &[
            (5, vec![], CdSet::Unrestricted),
            (NO_CHAR_DEF, vec![], CdSet::Members(CdBits::from_ids([2]))),
        ],
        AllomorphId(2),
        LexEntryId(1),
    );
    assert_eq!(
        t.search_segs(&[(5, vec![]), (1, vec![])]),
        vec![(AllomorphId(1), LexEntryId(0))]
    );
    assert_eq!(
        t.search_segs(&[(5, vec![]), (2, vec![])]),
        vec![(AllomorphId(2), LexEntryId(1))]
    );
    // Identical classes DO share an edge (prefix sharing still works for patterns).
    t.add_path(
        &[
            (5, vec![], CdSet::Unrestricted),
            (NO_CHAR_DEF, vec![], CdSet::Members(CdBits::from_ids([1]))),
        ],
        AllomorphId(3),
        LexEntryId(2),
    );
    assert_eq!(
        t.search_segs(&[(5, vec![]), (1, vec![])]),
        vec![
            (AllomorphId(1), LexEntryId(0)),
            (AllomorphId(3), LexEntryId(2))
        ],
    );
}

#[test]
fn optional_root_lookup_cannot_scan_past_the_shared_search_cap() {
    let trie = tiny_trie();
    let query = vec![(NO_CHAR_DEF, vec![0b11], true); 12];
    assert!(!trie.search_segs_opt(&query, None).is_empty());
    let budget = pg_fst::work::WorkBudget::new(16);
    let _scope = budget.enter();
    assert!(trie.search_segs_opt(&query, None).is_empty());
    assert!(budget.capped());
    assert_eq!(budget.used(), 16);
}

#[test]
fn a_char_def_less_query_node_with_an_identity_takes_only_member_edges() {
    let mut t = RootAllomorphTrie {
        nodes: vec![TrieNode::default()],
        table: TableId(0),
        feat_width: 1,
        featureless: true,
        featureless_cds: CdBits::empty(),
        provisional_cds: CdBits::empty(),
        defined_cds: CdBits::empty(),
        allomorph_count: 0,
    };
    t.add_path(&concrete(&[(1, vec![])]), AllomorphId(1), LexEntryId(0));
    t.add_path(&concrete(&[(2, vec![])]), AllomorphId(2), LexEntryId(1));
    let query = [(NO_CHAR_DEF, vec![], false)];
    take_identity_refusals();
    assert_eq!(
        t.search_segs_ident(&query, None, Some(&[Some(CdBits::from_ids([1]))]), None),
        vec![(AllomorphId(1), LexEntryId(0))]
    );
    assert_eq!(take_identity_refusals(), 1);
    assert_eq!(
        t.search_segs_ident(&query, None, Some(&[None]), None).len(),
        2,
        "without an identity the node is a wildcard"
    );
}

/// On a featured grammar a pinned deletion copy takes only roots spelled as one of its pinned spellings, though the features of every root unify with its own; an edge outside the pin is not charged.
#[test]
fn a_pinned_copy_on_a_featured_trie_takes_only_pinned_edges_and_charges_no_other() {
    let mut t = RootAllomorphTrie {
        nodes: vec![TrieNode::default()],
        table: TableId(0),
        feat_width: 1,
        featureless: false,
        featureless_cds: CdBits::empty(),
        provisional_cds: CdBits::empty(),
        defined_cds: CdBits::empty(),
        allomorph_count: 0,
    };
    t.add_path(&concrete(&[(1, vec![1])]), AllomorphId(1), LexEntryId(0));
    t.add_path(&concrete(&[(2, vec![1])]), AllomorphId(2), LexEntryId(1));
    let query = [(NO_CHAR_DEF, vec![1u64], false)];
    let pin = [Some(CdBits::from_ids([1]))];
    let found = t.search_segs_ident(&query, None, Some(&pin), None);
    assert_eq!(found, vec![(AllomorphId(1), LexEntryId(0))]);
    assert_eq!(
        t.search_segs_ident(&query, None, None, None).len(),
        2,
        "without a pin the features alone take both roots"
    );
    let work = |t: &RootAllomorphTrie, idents: Option<&[Option<CdBits>]>| {
        let budget = pg_fst::work::WorkBudget::new(1_000);
        let _scope = budget.enter();
        t.search_segs_ident(&query, None, idents, None);
        budget.used()
    };
    // The refused edge costs nothing: the search charges exactly what a trie without that edge charges.
    let mut only_pinned = RootAllomorphTrie {
        nodes: vec![TrieNode::default()],
        table: TableId(0),
        feat_width: 1,
        featureless: false,
        featureless_cds: CdBits::empty(),
        provisional_cds: CdBits::empty(),
        defined_cds: CdBits::empty(),
        allomorph_count: 0,
    };
    only_pinned.add_path(&concrete(&[(1, vec![1])]), AllomorphId(1), LexEntryId(0));
    assert_eq!(work(&t, Some(&pin)), work(&only_pinned, None));
    assert!(work(&t, Some(&pin)) < work(&t, None));
}

/// A pattern (natural-class) root edge is never refused by a pin on a featured grammar: its class can unify with the copy by features although no table spelling lies in both the class and the pin (review of #1274, P3-1: class {2}, pin {1}).
#[test]
fn a_pinned_copy_on_a_featured_trie_still_takes_a_natural_class_edge() {
    let mut t = RootAllomorphTrie {
        nodes: vec![TrieNode::default()],
        table: TableId(0),
        feat_width: 1,
        featureless: false,
        featureless_cds: CdBits::empty(),
        provisional_cds: CdBits::empty(),
        defined_cds: CdBits::empty(),
        allomorph_count: 0,
    };
    t.add_path(
        &[(NO_CHAR_DEF, vec![1], CdSet::Members(CdBits::from_ids([2])))],
        AllomorphId(1),
        LexEntryId(0),
    );
    let query = [(NO_CHAR_DEF, vec![1u64], false)];
    let pin = [Some(CdBits::from_ids([1]))];
    assert_eq!(
        t.search_segs_ident(&query, None, Some(&pin), None),
        vec![(AllomorphId(1), LexEntryId(0))]
    );
}

/// Every prefix answer equals "searching that prefix returns an eligible entry", for several eligibility sets and queries with optional segments.
#[test]
fn prefix_ends_agree_with_searching_each_prefix() {
    let trie = tiny_trie();
    let p = (10u32, vec![0b01u64], false);
    let a = (11u32, vec![0b10u64], false);
    let b = (12u32, vec![0b01u64], false);
    let opt = |q: &(u32, Vec<u64>, bool)| (q.0, q.1.clone(), true);
    let queries: Vec<Vec<(u32, Vec<u64>, bool)>> = vec![
        vec![p.clone(), a.clone(), b.clone()],
        vec![opt(&b), p.clone(), a.clone(), b.clone()],
        vec![p.clone(), opt(&b), a.clone(), opt(&p), b.clone()],
        vec![a.clone(), b.clone()],
        vec![b.clone(), a.clone()],
        Vec::new(),
    ];
    let sets: [&[u32]; 5] = [&[0], &[1], &[2], &[0, 2], &[]];
    for set in sets {
        let eligible = trie.eligible_nodes(&mut |le| set.contains(&le.0));
        assert_eq!(eligible.any(), !set.is_empty());
        for q in &queries {
            let ends = trie
                .eligible_prefix_ends_segs(q, None, None, None, &eligible)
                .expect("no work cap in a unit test");
            let got = trie
                .has_eligible_prefix_segs(q, None, None, None, &eligible)
                .expect("no work cap in a unit test");
            assert_eq!(got, ends.contains(&true), "set {set:?} query {q:?}");
            assert_eq!(ends.len(), q.len() + 1);
            for k in 0..=q.len() {
                let hits = trie.search_segs_opt(&q[..k], None);
                let expected = hits.iter().any(|(_, le)| set.contains(&le.0));
                assert_eq!(ends[k], expected, "set {set:?} query {q:?} prefix {k}");
            }
        }
    }
}

#[test]
fn has_eligible_prefix_stops_at_first_matching_root() {
    let mut trie = RootAllomorphTrie {
        nodes: vec![TrieNode::default()],
        table: TableId(0),
        feat_width: 1,
        featureless: false,
        featureless_cds: CdBits::empty(),
        provisional_cds: CdBits::empty(),
        defined_cds: CdBits::empty(),
        allomorph_count: 0,
    };
    let seg = |cd: u32, lane: u64| (cd, vec![lane], false);
    let path = |len: usize| {
        (0..len)
            .map(|i| (10 + i as u32, vec![1u64]))
            .collect::<Vec<_>>()
    };
    trie.add_path(&concrete(&path(1)), AllomorphId(0), LexEntryId(0));
    trie.add_path(&concrete(&path(5)), AllomorphId(1), LexEntryId(1));
    let query: Vec<_> = (0..5).map(|i| seg(10 + i as u32, 1)).collect();
    let eligible = trie.eligible_nodes(&mut |le| le.0 == 0);
    let full_budget = pg_fst::work::WorkBudget::new(1_000);
    let full_used = {
        let _scope = full_budget.enter();
        let ends = trie
            .eligible_prefix_ends_segs(&query, None, None, None, &eligible)
            .expect("full walk completes");
        assert!(ends.contains(&true));
        full_budget.used()
    };
    let early_budget = pg_fst::work::WorkBudget::new(1_000);
    let early_used = {
        let _scope = early_budget.enter();
        assert_eq!(
            trie.has_eligible_prefix_segs(&query, None, None, None, &eligible),
            Some(true)
        );
        early_budget.used()
    };
    assert!(
        early_used < full_used,
        "early stop used {early_used}, full walk used {full_used}"
    );
    // Only the long root is eligible, so neither walk can stop early.
    let eligible_late = trie.eligible_nodes(&mut |le| le.0 == 1);
    let late_budget = pg_fst::work::WorkBudget::new(1_000);
    let late_used = {
        let _scope = late_budget.enter();
        assert_eq!(
            trie.has_eligible_prefix_segs(&query, None, None, None, &eligible_late),
            Some(true)
        );
        late_budget.used()
    };
    assert!(
        early_used < late_used,
        "early {early_used}, late {late_used}"
    );
}

#[test]
fn eligible_below_marks_every_ancestor_of_an_eligible_accept() {
    let trie = tiny_trie();
    let eligible = trie.eligible_nodes(&mut |le| le.0 == 1);
    assert!(eligible.any());
    // Entry 1 is /pab/: root, p, pa and pab are marked below; the /a/ branch from the root is not a node of its own beyond a.
    let marked = eligible
        .bits
        .iter()
        .filter(|b| **b & ELIGIBLE_BELOW != 0)
        .count();
    assert_eq!(marked, 4);
    assert_eq!(
        eligible
            .bits
            .iter()
            .filter(|b| **b & ELIGIBLE_HERE != 0)
            .count(),
        1
    );
}

/// From every start, each prefix's root list and charged work equal searching that verbatim slice, in the same order; random small tries and queries with optional and wildcard segments.
#[test]
fn prefix_roots_equal_searching_each_slice() {
    let alphabet: [(u32, u64); 3] = [(10, 0b01), (11, 0b10), (12, 0b01)];
    let mut state: u64 = 0x9e37_79b9_7f4a_7c15;
    let mut next = move |m: u64| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state % m
    };
    for round in 0..300 {
        let mut trie = RootAllomorphTrie {
            nodes: vec![TrieNode::default()],
            table: TableId(0),
            feat_width: 1,
            featureless: false,
            featureless_cds: CdBits::empty(),
            provisional_cds: CdBits::empty(),
            defined_cds: CdBits::empty(),
            allomorph_count: 0,
        };
        let entries = 1 + next(10) as u32;
        for le in 0..entries {
            let len = 1 + next(4) as usize;
            let path: Vec<(u32, Vec<u64>)> = (0..len)
                .map(|_| {
                    let (cd, lane) = alphabet[next(3) as usize];
                    (cd, vec![lane])
                })
                .collect();
            trie.add_path(&concrete(&path), AllomorphId(100 + le), LexEntryId(le));
        }
        let query: Vec<(u32, Vec<u64>, bool)> = (0..next(8) as usize)
            .map(|_| {
                let optional = next(2) == 0;
                if next(4) == 0 {
                    (NO_CHAR_DEF, vec![0b11], optional)
                } else {
                    let (cd, lane) = alphabet[next(3) as usize];
                    (cd, vec![lane], optional)
                }
            })
            .collect();
        // A quarter of the optional segments are Kleene stars.
        let iterative: Vec<bool> = query.iter().map(|q| q.2 && next(4) == 0).collect();
        // Half the rounds carry a char-def closure, and half carry per-segment identities as a featureless trie's query does.
        let closure: Option<Vec<CdBits>> = (next(2) == 0).then(|| {
            (0..13)
                .map(|_| CdBits::from_ids((10..13).filter(|_| next(2) == 0)))
                .collect()
        });
        let idents: Option<Vec<Option<CdBits>>> = (next(2) == 0).then(|| {
            query
                .iter()
                .map(|_| {
                    (next(3) != 0).then(|| CdBits::from_ids((10..13).filter(|_| next(2) == 0)))
                })
                .collect()
        });
        for start in 0..=query.len() + 1 {
            let mut walk = trie.prefix_root_walk_segs(
                query.clone().into(),
                closure.as_deref(),
                idents.clone().map(Into::into),
                iterative.clone().into(),
                start,
            );
            // Ask for the ends out of order, each twice, as splits do.
            let mut ends: Vec<usize> = (0..=query.len() + 1).collect();
            ends.sort_by_key(|&k| (k * 7 + round) % (query.len() + 2));
            for &k in ends.iter().chain(ends.iter()) {
                if (start..=query.len()).contains(&k) {
                    let budget = pg_fst::work::WorkBudget::new(usize::MAX);
                    let _scope = budget.enter();
                    let searched = trie.search_segs_ident(
                        &query[start..k],
                        closure.as_deref(),
                        idents.as_ref().map(|ids| &ids[start..k]),
                        Some(&iterative[start..k]),
                    );
                    let searched_work = budget.used();
                    let (roots, work) = walk
                        .roots_and_work_at(k)
                        .expect("no work cap in a unit test");
                    assert_eq!(
                        (roots.to_vec(), work),
                        (searched, searched_work),
                        "round {round} query {query:?} start {start} end {k}"
                    );
                }
            }
        }
    }
}

#[test]
fn fuzzy_prefix_walk_handles_sub_ins_del_trans_and_exact_first() {
    let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>FuzzyTrie</Name>
    <PartsOfSpeech><PartOfSpeech id="posN"><Name>n</Name></PartOfSpeech></PartsOfSpeech>
    <CharacterDefinitionTable id="t1">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="cA"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cB"><Representations><Representation>b</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cI"><Representations><Representation>i</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cK"><Representations><Representation>k</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cL"><Representations><Representation>l</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cO"><Representations><Representation>o</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cP"><Representations><Representation>p</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cT"><Representations><Representation>t</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cX"><Representations><Representation>x</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
    </CharacterDefinitionTable>
    <Strata>
      <Stratum characterDefinitionTable="t1" morphologicalRuleOrder="unordered">
        <Name>S</Name>
        <LexicalEntries>
          <LexicalEntry id="eKitap" partOfSpeech="posN"><Allomorphs><Allomorph id="aKitap"><PhoneticShape>kitap</PhoneticShape></Allomorph></Allomorphs><Gloss>book</Gloss></LexicalEntry>
          <LexicalEntry id="eKitab" partOfSpeech="posN"><Allomorphs><Allomorph id="aKitab"><PhoneticShape>kitab</PhoneticShape></Allomorph></Allomorphs><Gloss>exact</Gloss></LexicalEntry>
          <LexicalEntry id="eKola" partOfSpeech="posN"><Allomorphs><Allomorph id="aKola"><PhoneticShape>kola</PhoneticShape></Allomorph></Allomorphs><Gloss>cola</Gloss></LexicalEntry>
        </LexicalEntries>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>"#;
    let grammar = pg_grammar::load(xml).unwrap();
    let table = &grammar.char_tables[0];
    let trie = RootAllomorphTrie::build(&grammar, StratumId(0));
    let entry_id_of = |entry: LexEntryId| {
        grammar.entries[entry.0 as usize].allomorphs[0]
            .xml_key
            .as_str()
    };
    let run = |q: &str| {
        let shape = pg_rules::shape_feat::segment_with_features(&grammar, table, q).unwrap();
        let (hits, ok) = trie.subtree_at_prefix_fuzzy(&grammar, &shape, |_, _| true, 16);
        assert!(ok);
        hits.into_iter()
            .map(|(_, le, edits, edit)| (entry_id_of(le).to_string(), edits, edit))
            .collect::<Vec<_>>()
    };

    // Exact match comes strictly ahead of edit-1 substitution.
    let sub = run("kitab");
    assert_eq!(sub[0].0, "aKitab");
    assert_eq!(sub[0].1, 0);
    assert!(sub.iter().any(|(id, e, _)| id == "aKitap" && *e == 1));

    // Intermediate shorter root accepts at edit 1 (`kitabi` -> `kitap`).
    let short = run("kitabi");
    assert!(
        short.iter().any(|(id, e, _)| id == "aKitap" && *e == 1),
        "{short:?}"
    );

    // Substitution (`kxla` -> `kola`), deletion (`kxola` -> `kola`), insertion (`kla` -> `kola`), transposition (`kloa` -> `kola`).
    for q in ["kxla", "kxola", "kla", "kloa"] {
        let got = run(q);
        assert!(
            got.iter().any(|(id, e, _)| id == "aKola" && *e == 1),
            "query {q} missed aKola: {got:?}"
        );
    }
}

#[test]
fn distinct_segments_match_by_definition_status() {
    use pg_grammar_model::membership::{ALL, DEFINED, FEATURELESS, PROVISIONAL};
    let kind = |featureless, provisional, defined| SegmentKind {
        featureless,
        provisional,
        defined,
    };
    let defined = (kind(false, false, true), [0b01, DEFINED]);
    let other_defined = (kind(false, false, true), [0b10, DEFINED]);
    let featureless = (kind(true, false, false), [ALL, FEATURELESS]);
    let provisional = (kind(false, true, false), [ALL, PROVISIONAL]);
    for (a, b, want) in [
        (provisional, defined, false),
        (provisional, featureless, false),
        (provisional, provisional, false),
        (featureless, defined, true),
        (featureless, featureless, false),
        (defined, defined, true),
        (defined, other_defined, false),
    ] {
        for ((x, x_lanes), (y, y_lanes)) in [(a, b), (b, a)] {
            assert_eq!(
                distinct_segments_match((x, &x_lanes), (y, &y_lanes), 1),
                want,
                "{x_lanes:?} against {y_lanes:?}"
            );
        }
    }
}

#[test]
fn distinct_provisional_edges_stay_apart_while_same_matches() {
    use pg_grammar_model::membership::{ALL, PROVISIONAL};
    let mut trie = tiny_trie();
    trie.provisional_cds.insert(20);
    trie.provisional_cds.insert(21);
    let edge = TrieEdge {
        char_def: 20,
        lanes: vec![ALL, PROVISIONAL],
        cd_set: CdSet::Unrestricted,
        target: 0,
    };
    // Row 20 admits 21 in the closure so `distinct_segments_match` is what separates them.
    let mut closure = vec![CdBits::empty(); 22];
    closure[20] = CdBits::from_ids([20, 21]);
    closure[21] = CdBits::from_ids([20, 21]);
    assert!(trie.edge_matches(&edge, 20, &[ALL, PROVISIONAL], Some(&closure)));
    assert!(!trie.edge_matches(&edge, 21, &[ALL, PROVISIONAL], Some(&closure)));
}

#[test]
fn a_pinned_provisional_copy_rejects_a_distinct_provisional_or_defined_edge() {
    use pg_grammar_model::membership::{ALL, DEFINED, PROVISIONAL};
    let mut t = RootAllomorphTrie {
        nodes: vec![TrieNode::default()],
        table: TableId(0),
        feat_width: 1,
        featureless: false,
        featureless_cds: CdBits::empty(),
        provisional_cds: CdBits::from_ids([1, 2]),
        defined_cds: CdBits::from_ids([3]),
        allomorph_count: 0,
    };
    t.add_path(
        &concrete(&[(1, vec![ALL, PROVISIONAL])]),
        AllomorphId(1),
        LexEntryId(0),
    );
    t.add_path(
        &concrete(&[(2, vec![ALL, PROVISIONAL])]),
        AllomorphId(2),
        LexEntryId(1),
    );
    t.add_path(
        &concrete(&[(3, vec![1, DEFINED])]),
        AllomorphId(3),
        LexEntryId(2),
    );
    let mut closure = vec![CdBits::empty(); 4];
    for row in closure.iter_mut().skip(1) {
        *row = CdBits::from_ids([1, 2, 3]);
    }
    let query = [(NO_CHAR_DEF, vec![ALL, PROVISIONAL], false)];
    let pin = [Some(CdBits::from_ids([1]))];
    assert_eq!(
        t.search_segs_ident(&query, Some(&closure), Some(&pin), None),
        vec![(AllomorphId(1), LexEntryId(0))]
    );
}

#[test]
fn a_same_or_absent_char_def_compares_every_lane() {
    let mut trie = tiny_trie();
    trie.featureless_cds.insert(10);
    let edge = TrieEdge {
        char_def: 10,
        lanes: vec![0b01, 0b10],
        cd_set: CdSet::Unrestricted,
        target: 0,
    };
    for cd in [10, NO_CHAR_DEF] {
        assert!(trie.edge_matches(&edge, cd, &[0b01, 0b10], None));
        assert!(!trie.edge_matches(&edge, cd, &[0b01, 0b01], None));
    }
}
