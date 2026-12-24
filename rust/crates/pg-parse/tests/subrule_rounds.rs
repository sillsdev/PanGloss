//! The subrules of one rewrite rule are un-applied in rounds until a round adds nothing, so a subrule that needed a later one undone first is not skipped. Expected roots are forward generation (hc.dll); hc.dll's own analysis misses them (sillsdev/machine#701).

use pg_grammar_model::model::{PRuleId, PhonRuleDef};
use pg_parse::{Morpher, ParseOptions, ParseOutcome, ParseRun};
use pg_rules::cache::RuleCache;
use pg_rules::rewrite::analysis::{analyze_cached_traced, analyze_traced, analyze_with};
use pg_rules::shape_feat::segment_with_features;
use pg_rules::trace::{TraceSink, TreeTraceSink};
use std::collections::BTreeSet;
use std::sync::Arc;

const DELETION_THEN_CHANGE: &str = include_str!("data/subrule-rounds/deletion-then-change.xml");
const CHANGE_THEN_CHANGE: &str = include_str!("data/subrule-rounds/change-then-change.xml");
const DELETION_RUNS_ONCE: &str = include_str!("data/subrule-rounds/deletion-runs-once.xml");

const SELF_FEEDING: &str = include_str!("data/subrule-rounds/self-feeding.xml");

fn morpher(xml: &str) -> Morpher {
    let g = Arc::new(pg_grammar::load(xml).expect("the grammar loads"));
    Morpher::new(g, usize::MAX)
}

fn readings(outcome: &ParseOutcome) -> BTreeSet<String> {
    outcome.analyses.iter().map(|(m, _)| m.clone()).collect()
}

fn traced(m: &Morpher, word: &str) -> (ParseOutcome, TreeTraceSink) {
    let sink = TreeTraceSink::new();
    let run = ParseRun::default().trace(&sink);
    let outcome = m.parse_word_run(word, &ParseOptions::default(), &run).0;
    (outcome, sink)
}

#[test]
fn a_deletion_is_found_after_a_later_subrule_is_undone() {
    let outcome = morpher(DELETION_THEN_CHANGE).parse_word("bbb");
    assert_eq!(readings(&outcome), BTreeSet::from(["r.aaba".to_string()]));
}

#[test]
fn a_change_is_found_after_a_later_subrule_is_undone() {
    let outcome = morpher(CHANGE_THEN_CHANGE).parse_word("зи");
    assert_eq!(readings(&outcome), BTreeSet::from(["r.aa".to_string()]));
}

#[test]
fn an_observed_parse_reads_and_spends_the_same_as_a_plain_one() {
    for (xml, word) in [
        (DELETION_THEN_CHANGE, "bbb"),
        (CHANGE_THEN_CHANGE, "зи"),
        (DELETION_RUNS_ONCE, "bb"),
        (SELF_FEEDING, "ab"),
    ] {
        let m = morpher(xml);
        let plain = m.parse_word_opts(word, &ParseOptions::default());
        let (observed, _) = traced(&m, word);
        assert_eq!(plain.analyses, observed.analyses, "{word}");
        assert_eq!(plain.work_steps, observed.work_steps, "{word}: same work");
    }
}

/// With the pruning off a deletion adds a copy each time it runs, so a second run would show.
#[test]
fn a_deletion_that_changed_the_shape_does_not_run_in_a_later_round() {
    let g = pg_grammar::load(DELETION_RUNS_ONCE).expect("the grammar loads");
    let PhonRuleDef::Rewrite(rule) = &g.prules[0] else {
        panic!("a rewrite rule")
    };
    let shape = segment_with_features(&g, &g.char_tables[0], "bb").expect("segments");
    let sink = TreeTraceSink::new();
    let root = sink.generate_words();
    let out = analyze_traced(&g, PRuleId(0), rule, &shape, None, &sink, root, false);
    let events: Vec<i32> = sink
        .node(root)
        .children
        .iter()
        .map(|&c| sink.node(c))
        .filter(|n| n.failure_reason.is_none())
        .filter_map(|n| n.subrule_index)
        .collect();
    assert_eq!(events.iter().filter(|&&i| i == 0).count(), 1, "{events:?}");
    // The two segments and one restored `a` after each.
    assert_eq!(out[0].len(), shape.len() + 2);
}

#[test]
fn a_traced_unapplication_gives_the_untraced_shape_on_every_path() {
    for (xml, word) in [
        (SELF_FEEDING, "ab"),
        (DELETION_THEN_CHANGE, "bbb"),
        (CHANGE_THEN_CHANGE, "зи"),
    ] {
        let g = pg_grammar::load(xml).expect("the grammar loads");
        let PhonRuleDef::Rewrite(rule) = &g.prules[0] else {
            panic!("a rewrite rule")
        };
        let cache = RuleCache::build(&g);
        let shape = segment_with_features(&g, &g.char_tables[0], word).expect("segments");
        let (per_call, cached) = (TreeTraceSink::new(), TreeTraceSink::new());
        let (a, b) = (per_call.generate_words(), cached.generate_words());
        let plain = analyze_with(&g, rule, &shape, None, true);
        let traced = analyze_traced(&g, PRuleId(0), rule, &shape, None, &per_call, a, true);
        let id = PRuleId(0);
        let from_cache =
            analyze_cached_traced(&g, id, rule, &shape, &cache, None, &cached, b, true);
        assert!(!plain.is_empty(), "{word}: the rule un-applies");
        assert_eq!(plain, traced, "{word}");
        assert_eq!(plain, from_cache, "{word}");
        let events = |sink: &TreeTraceSink, root| -> Vec<_> {
            let children = sink.node(root).children;
            let nodes = children.iter().map(|&c| sink.node(c));
            nodes
                .map(|n| (n.subrule_index, n.failure_reason, n.output.map(|w| w.shape)))
                .collect()
        };
        assert_eq!(events(&per_call, a), events(&cached, b), "{word}");
    }
}
