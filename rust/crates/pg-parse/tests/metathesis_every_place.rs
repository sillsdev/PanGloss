//! Undoing a swap takes every place it could have applied: an earlier rule's unapplication leaves several matching windows, and which one synthesis swapped is not knowable from the shape. Expected analyses are forward generation by hc.dll, whose own parser misses the detectors (sillsdev/machine#649, #740; divergence 146).

use pg_parse::{Morpher, ParseOptions, ParseRun};
use pg_rules::observations::{Decision, Recorder};
use pg_rules::trace::TreeTraceSink;
use pg_rules::word::Word;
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

/// `a b -> b a`, then `a -> d`: root `aba` surfaces as `bdd`.
#[test]
fn a_swap_followed_by_a_change_is_undone() {
    let xml = include_str!("data/metathesis-every-place/swap-then-change.xml");
    assert_eq!(analyses(xml, "bd"), set(&["r.ab"]));
    assert_eq!(analyses(xml, "bdd"), set(&["r.aba"]));
    assert_eq!(analyses(xml, "abd"), set(&[]));
}

/// `a b -> b a`, then `b` deletes before `a`: root `bab` surfaces as `ba`, and the window to undo starts at the restored `b`.
#[test]
fn a_swap_followed_by_a_deletion_is_undone() {
    let xml = include_str!("data/metathesis-every-place/swap-then-deletion.xml");
    assert_eq!(analyses(xml, "ba"), set(&["r.bab"]));
    assert_eq!(analyses(xml, "ab"), set(&[]));
}

/// Three windows overlap in the shape of `dbdd` and only the middle one was swapped.
#[test]
fn the_middle_of_three_overlapping_places_is_undone() {
    let xml = include_str!("data/metathesis-every-place/three-overlapping-places.xml");
    assert_eq!(analyses(xml, "dbdd"), set(&["r.aaba"]));
    assert_eq!(analyses(xml, "ddbd"), set(&[]));
}

struct Listener;

impl Recorder for Listener {
    fn record(&self, _decision: Decision<'_>) {}

    fn record_at(&self, _word: &Word, _decision: Decision<'_>) {}
}

/// An observed, counted or traced parse spends the same work steps as an ordinary one.
#[test]
fn watching_a_parse_spends_no_extra_work() {
    let xml = include_str!("data/metathesis-every-place/three-overlapping-places.xml");
    let g = std::sync::Arc::new(pg_grammar::load(xml).expect("the grammar loads"));
    let morpher = Morpher::new(g, usize::MAX);
    let options = ParseOptions::default();
    let steps = |run: &ParseRun<'_>| {
        let outcome = morpher.parse_word_run("dbdd", &options, run).0;
        assert!(!outcome.capped && !outcome.analyses.is_empty());
        outcome.work_steps
    };
    let ordinary = steps(&ParseRun::default());
    assert_eq!(steps(&ParseRun::default().observer(&Listener)), ordinary);
    let stats = morpher.stats_collector();
    assert_eq!(steps(&ParseRun::default().stats(&stats)), ordinary);
    let sink = TreeTraceSink::new();
    assert_eq!(steps(&ParseRun::default().trace(&sink)), ordinary);
}
