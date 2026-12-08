//! Iterative metathesis matches where C# HermitCrab (Machine 1ddef2bd) matches: each search resumes past the previous match, and at one start the furthest match wins. Expected analyses are C# replays of each grammar, except the skipped-optional cases and `asps`, which are forward generation (hc.dll `GenerateWords`, docs/divergences/evidence/132): the matcher of hc.dll keeps one pairing of a skipped node, whichever the direction, and PanGloss keeps every pairing that synthesises (divergence 132).

use pg_parse::Morpher;
use std::collections::BTreeSet;

fn analyses(xml: &str, word: &str) -> BTreeSet<String> {
    let g = std::sync::Arc::new(pg_grammar::load(xml).expect("the grammar loads"));
    Morpher::new(g.clone(), usize::MAX)
        .parse_word(word)
        .analyses
        .iter()
        .map(|(morphs, _)| morphs.clone())
        .collect()
}

fn set(items: &[&str]) -> BTreeSet<String> {
    items.iter().map(|s| s.to_string()).collect()
}

/// `IterativePhonologicalPatternRule.Apply` resumes the search past the node that ended the last match, so analysis never unions a switch the previous match covered (#389).
#[test]
fn metathesis_resumes_past_the_previous_match() {
    for (xml, word, expected) in [
        (
            include_str!("data/metathesis-match-order/resume-v12-157.xml"),
            "sasasa",
            &[][..],
        ),
        (
            include_str!("data/metathesis-match-order/resume-v12-157.xml"),
            "saaa",
            &["PR0+R0"][..],
        ),
        (
            include_str!("data/metathesis-match-order/resume-u11-021.xml"),
            "tsta+tatap",
            &[][..],
        ),
        (
            include_str!("data/metathesis-match-order/resume-u11-021.xml"),
            "stpt",
            &["PR1+R1"][..],
        ),
        (
            include_str!("data/metathesis-match-order/resume-v12-090.xml"),
            "paa+aaas",
            &[][..],
        ),
        (
            include_str!("data/metathesis-match-order/resume-v12-090.xml"),
            "pa+aaaas",
            &["CI0+R2"][..],
        ),
    ] {
        assert_eq!(analyses(xml, word), set(expected), "{word}");
    }
}

/// Divergence 132: the clean pairing is kept next to hc.dll's, so each word C# generates from `PRE+R*` parses back to it; C# (machine 1ddef2bd) pairs the skipped optional node with a switch and finds no parse for `ats`, `at+s` (q3f, q3g) or `pts` (d3).
#[test]
fn the_clean_pairing_is_kept_when_a_skipped_node_is_paired() {
    for (xml, word, expected) in [
        (
            include_str!("data/metathesis-match-order/skipped-optional-q3f.xml"),
            "ats",
            &["PRE+R0"][..],
        ),
        (
            include_str!("data/metathesis-match-order/skipped-optional-q3f.xml"),
            "at+s",
            &["PRE+R0"][..],
        ),
        (
            include_str!("data/metathesis-match-order/skipped-optional-q3f.xml"),
            "ast",
            &["PRE+R1"][..],
        ),
        (
            include_str!("data/metathesis-match-order/skipped-optional-q3f-rtl.xml"),
            "ats",
            &["PRE+R0"][..],
        ),
        (
            include_str!("data/metathesis-match-order/skipped-optional-q3f-rtl.xml"),
            "atsa",
            &["PRE+R2"][..],
        ),
        (
            include_str!("data/metathesis-match-order/skipped-optional-q3g.xml"),
            "ats",
            &["PRE+R0"][..],
        ),
        (
            include_str!("data/metathesis-match-order/skipped-optional-d3.xml"),
            "pts",
            &["PRE+R0", "PRE+R1"][..],
        ),
    ] {
        assert_eq!(analyses(xml, word), set(expected), "{word}");
    }
}

/// At one start the C# matcher prefers the match that reaches furthest (`Fst.ResultCompare`), and deletion analysis re-inserts a deleted segment just before the next segment, past a boundary, so the optional node joins the capture C# gives it.
#[test]
fn the_furthest_match_wins_and_a_restored_segment_follows_the_boundary() {
    for (xml, word, expected) in [
        (
            include_str!("data/metathesis-match-order/reach-a51-155.xml"),
            "asps",
            &["R1", "R1+NU0"][..],
        ),
        (
            include_str!("data/metathesis-match-order/reach-v12-312.xml"),
            "ataa",
            // hc.dll lists `PR1+R1+SU0`: its right-to-left swap carries the boundary between the switches ahead of the swapped segment. PanGloss keeps the boundary between them (divergence 137), so the swapped segment sits in the root and the morphs list `R1+PR1+SU0`.
            &["R1+PR1+SU0"][..],
        ),
        (
            include_str!("data/metathesis-match-order/reach-v12-312.xml"),
            // hc.dll accepts `+ataa` (boundary ahead of the swapped segment); a fixed Machine does not.
            "+ataa",
            &[][..],
        ),
        (
            include_str!("data/metathesis-match-order/boundary-v12-072.xml"),
            "pa+p",
            &["PR0+R2"][..],
        ),
        (
            include_str!("data/metathesis-match-order/boundary-v12-568.xml"),
            "s+ps",
            &["PR0+R1", "PR0+SU1+R2"][..],
        ),
    ] {
        assert_eq!(analyses(xml, word), set(expected), "{word}");
    }
}

/// Divergence 132 / #392: a skipped `p` is the node `PRE` needs (`PRE+R0`) and the clean pairing finds the noun `R1`; the word needs both pairings.
#[test]
fn a_skipped_optional_node_gives_both_pairings() {
    let xml = pg_conformance_fixtures::require_fixture(
        "edge-cases",
        "metathesis-skipped-optional-both-pairings",
    )
    .load_grammar_xml();
    for (word, expected) in [
        ("asa", &["R0", "PRE+R0", "R1"][..]),
        ("astt", &["R2", "PRE+R2", "R3"][..]),
        ("+asa", &["PRE+R0"][..]),
        ("as+a", &[][..]),
    ] {
        assert_eq!(analyses(&xml, word), set(expected), "{word}");
    }
}

/// Two skipped optional nodes (k = 2) give three splits; each analysis below is a derivation hc.dll `GenerateWords` performs (`generate-two-skipped.tsv`).
#[test]
fn two_skipped_optional_nodes_give_every_split() {
    let xml = include_str!("data/metathesis-match-order/skipped-two-optional.xml");
    for (word, expected) in [
        ("aas", &["R0", "PRE+R0"][..]),
        ("asa", &["R1", "R2", "R3", "PRE+R1", "PRE+R2"][..]),
        ("+aas", &["PRE+R0"][..]),
        ("+asa", &["PRE+R1", "PRE+R2"][..]),
    ] {
        assert_eq!(analyses(xml, word), set(expected), "{word}");
    }
}

/// The same with no phonological features: the widened spellings of the two pairings merge (`generate-two-skipped-featureless.tsv`). Known miss, also on main: `aas` lacks `PRE+R0` and `asa` lacks `PRE+R1`, which hc.dll generates (`aas` gained `R0` and `asa` gained `R1` with the deletion star, divergence 141); the merged spellings of a featureless widened node do not reach them (cause not traced; PanGloss #763 tracks the sibling middle-context miss).
#[test]
fn featureless_skipped_optional_nodes_merge_their_spellings() {
    let xml = include_str!("data/metathesis-match-order/skipped-two-optional-featureless.xml");
    for (word, expected) in [
        ("aas", &["R0"][..]),
        ("asa", &["R1", "R2", "R3", "PRE+R2"][..]),
        ("+asa", &["PRE+R2"][..]),
    ] {
        assert_eq!(analyses(xml, word), set(expected), "{word}");
    }
}

/// A rule with a middle context node gives the clean pairing's analyses and no more (`generate-middle-context.tsv`) `td`'s analysis restores an optional `t` where the middle node sits, so the middle node matches that optional node and the skipped `p` nodes widen the match: `asa` gets `R0` and `PRE+R0`, which hc.dll generates but its parser misses (sillsdev/machine#649; fieldworks-parser-conformance `metathesis-middle-context-restored-optional`, PanGloss #763).
#[test]
fn a_middle_context_node_keeps_the_clean_pairing() {
    let xml = include_str!("data/metathesis-match-order/skipped-middle-context.xml");
    for (word, expected) in [
        ("asa", &["R0", "PRE+R0"][..]),
        ("+asa", &["PRE+R0"][..]),
        ("aa", &["R1"][..]),
        ("sa", &["R2", "R3", "R4", "R5", "PRE+R2"][..]),
        ("+sa", &["PRE+R2"][..]),
    ] {
        assert_eq!(analyses(xml, word), set(expected), "{word}");
    }
}

/// `t s t a -> t a t s`, root `tstapa` (PanGloss #786): the context `t` and the middle `t` both match restored optional nodes. hc.dll d492d100 generates `asa` from `R0` and `R0+PRE` but its parser finds nothing (sillsdev/machine#649); PanGloss gives `R0` only. `PRE+R0` would need the prefix and the root to share one deletion star, which a morphological rule no longer allows (sillsdev/machine#670, divergence 141), so `asa` and `+asa` lose that wrong reading in both engines. This is the PanGloss counterpart of C# `DeletionStar_RootAndAffixDoNotShareStar`: it goes red (`PRE+R0` returns) when `segs_of` lets morphological rules repeat a star. `sa` also reads `R4` (`stta`, whose two `t` the rule deletes together).
#[test]
fn a_context_node_and_a_middle_node_may_both_match_restored_optional_nodes() {
    let xml = include_str!("data/metathesis-match-order/skipped-context-and-middle.xml");
    for (word, expected) in [
        ("asa", &["R0"][..]),
        ("+asa", &[][..]),
        ("aa", &["R1"][..]),
        ("sa", &["R2", "R3", "R4", "R5", "PRE+R2"][..]),
    ] {
        assert_eq!(analyses(xml, word), set(expected), "{word}");
    }
}

/// The same with `rightToLeftIterative`: hc.dll's parser finds `R0` and `PRE+R0` there (two parses of `asa`, one of `+asa`, `hc.dll` d492d100), and PanGloss gives the same.
#[test]
fn a_right_to_left_middle_context_node_matches_a_restored_optional_node() {
    let xml = include_str!("data/metathesis-match-order/skipped-middle-context-rtl.xml");
    for (word, expected) in [
        ("asa", &["R0", "PRE+R0"][..]),
        ("+asa", &["PRE+R0"][..]),
        ("aa", &["R1"][..]),
        ("sa", &["R2", "R3", "R4", "R5", "PRE+R2"][..]),
    ] {
        assert_eq!(analyses(xml, word), set(expected), "{word}");
    }
}

/// With `rightToLeftIterative` hc.dll's matcher keeps the clean pairing and generates the skipped-node one too (`generate-probe-rtl.tsv`); PanGloss gives both.
#[test]
fn a_right_to_left_rule_gives_both_pairings_too() {
    let xml = include_str!("data/metathesis-match-order/skipped-optional-both-pairings-rtl.xml");
    for (word, expected) in [
        ("asa", &["R0", "PRE+R0", "R1"][..]),
        ("astt", &["R2", "PRE+R2", "R3"][..]),
        ("+asa", &["PRE+R0"][..]),
        ("as+a", &[][..]),
    ] {
        assert_eq!(analyses(xml, word), set(expected), "{word}");
    }
}

/// Right to left, a boundary between the two switches stays between them: `aps+t` swaps to `apt+s` and `pd` gives `at+s`. hc.dll hands the boundary to `t`'s group and moves it ahead of `t` (`ap+ts`, so `a+ts`); PanGloss gives the answer a fixed Machine gives (divergence 137, sillsdev/machine#649, #725).
#[test]
fn a_right_to_left_swap_keeps_a_boundary_between_the_switches() {
    let xml = include_str!("data/metathesis-match-order/rtl-boundary-between-switches.xml");
    for (word, expected) in [
        ("ats", &["PRE+R0"][..]),
        ("at+s", &["PRE+R0"][..]),
        ("atsa", &["PRE+R2"][..]),
        ("at+sa", &["PRE+R2"][..]),
        ("a+ts", &[][..]),
        ("a+tsa", &[][..]),
        ("ast", &["PRE+R1"][..]),
    ] {
        assert_eq!(analyses(xml, word), set(expected), "{word}");
    }
}
