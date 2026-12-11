//! The phonetic candidate generator over grapheme codes (#1187).

use std::cell::RefCell;
use std::collections::HashSet;

use pg_rules::phonetic_candidates::{mixed, PhoneticGenerator, ONE_CHANGE_CAP, TWO_CHANGE_CAP};
use pg_rules::phonetic_pairs::{derive_phonetic_pairs, PairSource};

use crate::phonetic_pairs::{grammar_xml, rule, seg, LETTERS};

fn generator(
    segments: &[(&str, &[&str])],
    rules: &str,
    rule_ids: &str,
) -> PhoneticGenerator<'static> {
    let grammar = pg_grammar::load(&grammar_xml(segments, "", rules, rule_ids)).expect("loads");
    let grammar: &'static pg_grammar_model::model::Grammar = Box::leak(Box::new(grammar));
    PhoneticGenerator::new(grammar, &derive_phonetic_pairs(grammar))
}

fn words(c: &[pg_rules::phonetic_candidates::PhoneticCandidate]) -> Vec<&str> {
    c.iter().map(|c| c.word.as_str()).collect()
}

const MULTI: &[(&str, &[&str])] = &[
    ("cC", &["c"]),
    ("cH", &["h"]),
    ("cCh", &["ch", "Ch"]),
    ("cA", &["a"]),
    ("cK", &["k"]),
    ("cT", &["t"]),
    ("cN", &["n"]),
    ("cM", &["m"]),
];

#[test]
fn a_multigraph_change_is_one_step() {
    let g = generator(MULTI, "", "");
    let one = g.one_change("chat");
    assert!(words(&one.candidates).contains(&"cat"), "{one:?}");
    assert!(words(&one.candidates).contains(&"hat"), "{one:?}");
    assert!(g
        .one_change("cat")
        .candidates
        .iter()
        .any(|c| c.word == "chat"));
    // `ch` is one unit, so its `c` is not changed on its own.
    assert_eq!(one.candidates.len(), 2, "{one:?}");
}

#[test]
fn a_rule_deleted_letter_is_deleted_never_inserted() {
    let rules = rule("h-loss", &seg("cH"), "", None, None);
    let g = generator(LETTERS, &rules, "h-loss");
    assert_eq!(words(&g.one_change("ehi").candidates), ["ei"]);
    assert!(g.one_change("ki").candidates.is_empty());
    assert!(g.two_changes("ki").candidates.is_empty());
}

#[test]
fn order_is_source_rank_then_non_initial_before_initial_then_word() {
    let rules = [
        rule("n-to-m", &seg("cN"), &seg("cM"), None, None),
        rule("h-loss", &seg("cH"), "", None, None),
    ]
    .concat();
    let g = generator(LETTERS, &rules, "n-to-m h-loss");
    let one = g.one_change("nhnn");
    let got: Vec<(&str, PairSource, u8)> = one
        .candidates
        .iter()
        .map(|c| (c.word.as_str(), c.source, c.at_start))
        .collect();
    assert_eq!(
        got,
        vec![
            ("nhmn", PairSource::Rule, 0),
            ("nhnm", PairSource::Rule, 0),
            ("mhnn", PairSource::Rule, 1),
            ("nnn", PairSource::RuleDeletion, 0),
        ]
    );
}

#[test]
fn a_word_appears_once_and_the_input_never() {
    let rules = rule(
        "k-doubles",
        &seg("cK"),
        &format!("{}{}", seg("cK"), seg("cK")),
        None,
        None,
    );
    let g = generator(LETTERS, &rules, "k-doubles");
    let one = g.one_change("kkk");
    let w = words(&one.candidates);
    let distinct: HashSet<_> = w.iter().collect();
    assert_eq!(w.len(), distinct.len(), "{w:?}");
    assert!(!w.contains(&"kkk"));
    assert_eq!(w, ["kk", "kkkk"]);
}

#[test]
fn output_is_the_same_on_every_call() {
    let rules = rule("n-to-m", &seg("cN"), &seg("cM"), None, None);
    let g = generator(LETTERS, &rules, "n-to-m");
    assert_eq!(g.one_change("nanana"), g.one_change("nanana"));
    assert_eq!(g.two_changes("nanana"), g.two_changes("nanana"));
}

#[test]
fn the_cap_is_64_and_is_reported() {
    let rules = rule("n-to-m", &seg("cN"), &seg("cM"), None, None);
    let g = generator(LETTERS, &rules, "n-to-m");
    let at_cap = g.one_change(&"n".repeat(ONE_CHANGE_CAP));
    assert_eq!(at_cap.candidates.len(), ONE_CHANGE_CAP);
    assert!(!at_cap.capped());
    let over = g.one_change(&"n".repeat(ONE_CHANGE_CAP + 6));
    assert_eq!(over.candidates.len(), ONE_CHANGE_CAP);
    assert_eq!(over.found, ONE_CHANGE_CAP + 6);
    assert!(over.capped());
}

#[test]
fn two_changes_are_two_pairs_at_two_places_and_exclude_one_change_words() {
    let rules = rule("n-to-m", &seg("cN"), &seg("cM"), None, None);
    let g = generator(LETTERS, &rules, "n-to-m");
    let two = g.two_changes("nan").candidates;
    assert_eq!(words(&two), ["mam"]);
    assert_eq!(two[0].changes, 2);
    assert_eq!(two[0].at_start, 1);
    assert!(g.two_changes("na").candidates.is_empty());
}

#[test]
fn overlapping_changes_are_not_combined() {
    let g = generator(MULTI, "", "");
    // Two pairs on the one unit `ch` are not two changes.
    assert!(g.two_changes("chat").candidates.is_empty());
    let two = g.two_changes("chach").candidates;
    assert_eq!(words(&two), ["cac", "cah", "hac", "hah"]);
}

#[test]
fn a_grammar_with_no_pairs_gives_nothing() {
    let g = generator(LETTERS, "", "");
    assert!(g.is_empty());
    assert!(g.one_change("kik").candidates.is_empty());
    assert!(g.two_changes("kik").candidates.is_empty());
}

#[test]
fn case_and_marks_are_folded_and_the_output_is_nfd() {
    let rules = rule("n-to-m", &seg("cN"), &seg("cM"), None, None);
    let g = generator(LETTERS, &rules, "n-to-m");
    assert_eq!(
        words(&g.one_change("KaN\u{e9}").candidates),
        ["kam\u{65}\u{301}"]
    );
}

#[test]
fn mixed_expands_each_parent_lazily_shares_the_seen_set_and_carries_costs() {
    let parents = vec!["ab".to_string(), "cd".to_string()];
    let calls = std::cell::Cell::new(0);
    let seen: RefCell<HashSet<String>> = RefCell::new(["abx".to_string()].into());
    let mut it = mixed(
        &parents,
        |p| {
            calls.set(calls.get() + 1);
            vec![
                (format!("{p}x"), 1),
                (format!("{p}y"), 2),
                (format!("{p}y"), 3),
            ]
        },
        &seen,
    );
    assert_eq!(it.next(), Some(("aby".to_string(), 2)));
    assert_eq!(calls.get(), 1, "the second parent is not expanded yet");
    assert!(
        seen.borrow().contains("aby"),
        "a yielded word joins the set"
    );
    seen.borrow_mut().insert("cdx".to_string());
    assert_eq!(it.collect::<Vec<_>>(), [("cdy".to_string(), 2)]);
}

#[test]
fn a_deletion_never_gives_the_empty_word() {
    let rules = rule("h-loss", &seg("cH"), "", None, None);
    let g = generator(LETTERS, &rules, "h-loss");
    assert!(g.one_change("h").candidates.is_empty());
    assert!(g
        .two_changes("hh")
        .candidates
        .iter()
        .all(|c| !c.word.is_empty()));
    assert!(g.two_changes("hh").candidates.is_empty());
}

#[test]
fn two_changes_are_capped_and_the_cap_is_reported() {
    let rules = rule("n-to-m", &seg("cN"), &seg("cM"), None, None);
    let g = generator(LETTERS, &rules, "n-to-m");
    // A 64-unit word of one pair-bearing letter: C(64,2) = 2016 words.
    let worst = g.two_changes(&"n".repeat(64));
    assert_eq!(worst.found, 2016);
    assert_eq!(worst.candidates.len(), TWO_CHANGE_CAP);
    assert!(worst.capped());
    // The best are kept: changes away from the start come first.
    assert!(worst.candidates.iter().all(|c| c.at_start == 0));
    assert!(!g.two_changes("nnn").capped());
}

#[test]
fn the_cap_keeps_the_best_64() {
    let rules = rule("n-to-m", &seg("cN"), &seg("cM"), None, None);
    let g = generator(LETTERS, &rules, "n-to-m");
    let over = g.one_change(&"n".repeat(70));
    // Only the first-unit change is at the start, so it is the worst and is the one cut.
    assert!(over.capped());
    assert!(over.candidates.iter().all(|c| c.at_start == 0));
    let mut sorted: Vec<&str> = words(&over.candidates);
    let order = sorted.clone();
    sorted.sort();
    assert_eq!(order, sorted, "ties on rank and position break by word");
}

#[test]
fn a_combining_mark_after_a_base_letter_pair_is_kept() {
    let rules = rule("n-to-m", &seg("cN"), &seg("cM"), None, None);
    let g = generator(LETTERS, &rules, "n-to-m");
    let got = g.one_change("kan\u{301}");
    assert_eq!(words(&got.candidates), ["kam\u{301}"]);
}

#[test]
fn candidates_from_every_table_are_merged() {
    let xml = String::from(
        r#"<?xml version="1.0" encoding="utf-8"?>
<!DOCTYPE HermitCrabInput SYSTEM "HermitCrabInput.dtd">
<HermitCrabInput><Language><Name>T</Name>
<PartsOfSpeech><PartOfSpeech id="posN"><Name>n</Name></PartOfSpeech></PartsOfSpeech>
<CharacterDefinitionTable id="t1"><Name>One</Name><SegmentDefinitions>
<SegmentDefinition id="a1"><Representations><Representation>n</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="a2"><Representations><Representation>m</Representation></Representations></SegmentDefinition>
</SegmentDefinitions><BoundaryDefinitions><BoundaryDefinition id="b1"><Representations><Representation>+</Representation></Representations></BoundaryDefinition></BoundaryDefinitions></CharacterDefinitionTable>
<CharacterDefinitionTable id="t2"><Name>Two</Name><SegmentDefinitions>
<SegmentDefinition id="c1"><Representations><Representation>k</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="c2"><Representations><Representation>g</Representation></Representations></SegmentDefinition>
</SegmentDefinitions><BoundaryDefinitions><BoundaryDefinition id="b2"><Representations><Representation>+</Representation></Representations></BoundaryDefinition></BoundaryDefinitions></CharacterDefinitionTable>
<NaturalClasses>
<SegmentNaturalClass id="ncA1"><Name>A1</Name><Segment segment="a1" /></SegmentNaturalClass>
<SegmentNaturalClass id="ncA2"><Name>A2</Name><Segment segment="a2" /></SegmentNaturalClass>
<SegmentNaturalClass id="ncC1"><Name>C1</Name><Segment segment="c1" /></SegmentNaturalClass>
<SegmentNaturalClass id="ncC2"><Name>C2</Name><Segment segment="c2" /></SegmentNaturalClass>
</NaturalClasses>
<PhonologicalRuleDefinitions>
<PhonologicalRule id="r1"><Name>r1</Name><PhoneticInput><PhoneticSequence><Segment segment="a1" /></PhoneticSequence></PhoneticInput><PhonologicalSubrules><PhonologicalSubrule><PhoneticOutput><PhoneticSequence><Segment segment="a2" /></PhoneticSequence></PhoneticOutput></PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>
<PhonologicalRule id="r2"><Name>r2</Name><PhoneticInput><PhoneticSequence><Segment segment="c1" /></PhoneticSequence></PhoneticInput><PhonologicalSubrules><PhonologicalSubrule><PhoneticOutput><PhoneticSequence><Segment segment="c2" /></PhoneticSequence></PhoneticOutput></PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>
</PhonologicalRuleDefinitions>
<Strata><Stratum characterDefinitionTable="t1" phonologicalRules="r1"><Name>S1</Name></Stratum><Stratum characterDefinitionTable="t2" phonologicalRules="r2"><Name>S2</Name></Stratum></Strata>
</Language></HermitCrabInput>"#,
    );
    let grammar = pg_grammar::load(&xml).expect("two-table grammar loads");
    let pairs = derive_phonetic_pairs(&grammar);
    let g = PhoneticGenerator::new(&grammar, &pairs);
    let got = g.one_change("nk");
    assert_eq!(words(&got.candidates), ["ng", "mk"]);
}

#[test]
fn the_engines_case_sensitive_reading_decides_the_units() {
    let segs: &[(&str, &[&str])] = &[
        ("cNg", &["ng"]),
        ("cN", &["N"]),
        ("cG", &["G"]),
        ("cn", &["n"]),
        ("cg", &["g"]),
    ];
    let g = generator(segs, "", "");
    // The parser reads `NG` as `N`,`G`: letters grow to `ng`, `ng` never shrinks.
    assert_eq!(words(&g.one_change("NG").candidates), ["nng", "ngg"]);
    assert_eq!(words(&g.one_change("ng").candidates), ["g", "n"]);
}

#[test]
fn an_unknown_character_is_an_inert_unit() {
    let rules = rule("n-to-m", &seg("cN"), &seg("cM"), None, None);
    let g = generator(LETTERS, &rules, "n-to-m");
    // `z` is in no table; the word is still read, around it.
    assert_eq!(words(&g.one_change("nzn").candidates), ["nzm", "mzn"]);
}

/// Counts only, never forms; `PANGLOSS_PHONETIC_GRAMMARS=name=path,...` and `PANGLOSS_PHONETIC_WORDS=name=list,...`.
#[test]
#[ignore = "reads local grammars; runner: PANGLOSS_PHONETIC_GRAMMARS=tam=<fwdata> PANGLOSS_PHONETIC_WORDS=tam=<words> rust/tools/pg.ps1 -Mode test -Package pg-rules -TestTarget rules -Filter lane_candidate_counts --run-ignored all"]
fn lane_candidate_counts() {
    let spec = std::env::var("PANGLOSS_PHONETIC_GRAMMARS").expect("PANGLOSS_PHONETIC_GRAMMARS");
    let lists = std::env::var("PANGLOSS_PHONETIC_WORDS").expect("PANGLOSS_PHONETIC_WORDS");
    let only_segmentable = std::env::var("PANGLOSS_PHONETIC_SEGMENTABLE").is_ok();
    for item in spec.split(',') {
        let (name, path) = item.split_once('=').expect("name=path");
        let list = lists
            .split(',')
            .find_map(|l| l.strip_prefix(&format!("{name}=")))
            .expect("a word list per grammar");
        let (snapshot, _) = pg_fwdata::import_file(std::path::Path::new(path)).expect("import");
        let (grammar, _) =
            pg_grammar::compile::test_support::compile_grammar(&snapshot).expect("compile");
        let generator = PhoneticGenerator::new(&grammar, &derive_phonetic_pairs(&grammar));
        let text = std::fs::read_to_string(list).expect("word list");
        let mut one: Vec<usize> = Vec::new();
        let mut two: Vec<usize> = Vec::new();
        let mut capped = 0;
        let table = &grammar.char_tables[grammar.strata[0].table.0 as usize];
        let mut outside = 0;
        for w in text.lines().map(str::trim).filter(|w| !w.is_empty()) {
            let whole = pg_grammar_model::segment::segment_units(table, w)
                .iter()
                .all(|u| u.id.is_some());
            if only_segmentable && !whole {
                outside += 1;
                continue;
            }
            let r = generator.one_change(w);
            capped += usize::from(r.capped());
            one.push(r.found);
            two.push(generator.two_changes(w).found);
        }
        let stats = |v: &mut Vec<usize>| {
            v.sort_unstable();
            let n = v.len().max(1);
            let mean = v.iter().sum::<usize>() as f64 / n as f64;
            let at = |p: f64| {
                v.get(((n as f64 * p) as usize).min(n - 1))
                    .copied()
                    .unwrap_or(0)
            };
            format!(
                "mean {mean:.1} p50 {} p99 {} max {}",
                at(0.5),
                at(0.99),
                v.last().copied().unwrap_or(0)
            )
        };
        eprintln!(
            "{name}: words {} (outside the codes, skipped: {outside}) one-change {} capped {capped}; two-change {}",
            one.len(),
            stats(&mut one),
            stats(&mut two)
        );
    }
}

#[test]
fn a_multigraph_pair_side_is_one_unit_to_the_generator() {
    let marks: &[(&str, &[&str])] = &[
        ("cN", &["n"]),
        ("cE", &["e"]),
        ("cNe", &["ne\u{301}"]),
        ("cEa", &["e\u{301}"]),
        ("cCh", &["ch"]),
        ("cC", &["c"]),
        ("cH", &["h"]),
    ];
    for segments in [MULTI, marks] {
        let grammar = pg_grammar::load(&grammar_xml(segments, "", "", "")).expect("loads");
        let pairs = derive_phonetic_pairs(&grammar);
        let g = PhoneticGenerator::new(&grammar, &pairs);
        let multi: Vec<_> = pairs
            .pairs
            .iter()
            .filter(|p| p.source == PairSource::Multigraph)
            .collect();
        assert!(!multi.is_empty());
        for p in multi {
            let from = p.from.clone();
            let got = g.one_change(&from);
            assert!(
                got.candidates.iter().any(|c| c.word == p.to),
                "{from:?} -> {:?} is not one step: {got:?}",
                p.to
            );
        }
    }
}
