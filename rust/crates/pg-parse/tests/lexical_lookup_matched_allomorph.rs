//! machine#627: lexical lookup proposes only the matched root allomorph, and skips one whose entry's syntactic features do not unify with the input's; the sweep diffs signatures only.
//! Why a named pin: docs/design/fixture-pins.md

use pg_conformance_fixtures::require_fixture;
use pg_parse::{Morpher, ParseOptions};
use pg_rules::stats::{ObjectKind, ALLOMORPH_NONE};
use pg_rules::trace::{FailureReason, TraceHandle, TreeTraceSink};

const FIXTURE: &str = "lexical-lookup-sibling-allomorphs";

fn collect_reasons(sink: &TreeTraceSink, h: TraceHandle, out: &mut Vec<FailureReason>) {
    let n = sink.node(h);
    if let Some(r) = n.failure_reason {
        out.push(r);
    }
    for &c in &n.children {
        collect_reasons(sink, c, out);
    }
}

fn reasons_of(word: &str) -> (Vec<String>, Vec<FailureReason>) {
    let fixture = require_fixture("edge-cases", FIXTURE);
    let grammar = std::sync::Arc::new(
        pg_grammar::load(&fixture.load_grammar_xml())
            .unwrap_or_else(|e| panic!("{}: grammar failed to load: {e}", fixture.label())),
    );
    let morpher = Morpher::new(grammar.clone(), usize::MAX);
    let sink = TreeTraceSink::new();
    let outcome = morpher
        .parse_word_run(
            word,
            &ParseOptions::default(),
            &pg_parse::ParseRun::default().trace(&sink),
        )
        .0;
    let root = sink.root().expect("analyze_word must mint a root");
    let mut reasons = Vec::new();
    collect_reasons(&sink, root, &mut reasons);
    let analyses = outcome.analyses.into_iter().map(|(m, _)| m).collect();
    (analyses, reasons)
}

/// With the deletion star off (hc.dll), analysis matches only `bui`, whose environment fails; the sibling `buii` would synthesize to `bu`, and is not proposed.
#[test]
fn a_sibling_allomorph_the_search_did_not_match_is_not_synthesized() {
    let fixture = require_fixture("edge-cases", FIXTURE);
    let grammar = std::sync::Arc::new(pg_grammar::load(&fixture.load_grammar_xml()).unwrap());
    let morpher = pg_parse::EngineConfig::cli()
        .with_work_cap(usize::MAX)
        .with_redundant_deletions(Some(false))
        .build(grammar.clone());
    let analyses: Vec<_> = morpher
        .parse_word_run(
            "bu",
            &ParseOptions::default(),
            &pg_parse::ParseRun::default().trace(&TreeTraceSink::new()),
        )
        .0
        .analyses
        .into_iter()
        .map(|(m, _)| m)
        .collect();
    assert!(
        analyses.is_empty(),
        "bu parsed as {analyses:?}: a sibling of the matched allomorph was proposed"
    );
}

/// With the default (deletion star, divergence 141) `i -> 0 / u _` is undone as any number of `i` after `u`, so analysis matches `buii` itself and `bu` reads as `BU`, the entry whose allomorph `buii` the grammar generates as `bu`. This is no sibling proposal: the matched allomorph is the one that gives the word.
#[test]
fn the_deletion_star_matches_the_allomorph_that_generates_the_word() {
    let (analyses, _) = reasons_of("bu");
    assert_eq!(analyses, ["BU"]);
}

/// `takt` asks for a noun stem, so the verb homograph `tak` is skipped by its syntactic features before synthesis: lookup proposes one allomorph, not two.
#[test]
fn a_matched_allomorph_with_non_unifying_syntactic_features_is_skipped_by_lookup() {
    let fixture = require_fixture("edge-cases", FIXTURE);
    let grammar = std::sync::Arc::new(
        pg_grammar::load(&fixture.load_grammar_xml())
            .unwrap_or_else(|e| panic!("{}: grammar failed to load: {e}", fixture.label())),
    );
    let morpher = Morpher::new(grammar.clone(), usize::MAX);
    let (outcome, rows) = {
        let stats = morpher.stats_collector();
        let out = morpher
            .parse_word_run(
                "takt",
                &ParseOptions::default(),
                &pg_parse::ParseRun::default().stats(&stats),
            )
            .0;
        (out, stats.rows())
    };
    let analyses: Vec<_> = outcome.analyses.into_iter().map(|(m, _)| m).collect();
    assert_eq!(analyses, ["TAKN+NSUF"]);
    let proposed: u64 = rows
        .iter()
        .filter(|r| r.kind == ObjectKind::LexEntry && r.allomorph != ALLOMORPH_NONE)
        .map(|r| r.counters.attempts)
        .sum();
    assert_eq!(
        proposed, 1,
        "only the noun homograph may be proposed for synthesis; the verb is skipped in lookup"
    );
}

/// The skip is traced with machine#627's own reason (`LexicalLookupFeatures`, commit 64a02500), once, for the verb homograph; an affix rule's `RequiredSyntacticFeatureStruct` elsewhere in the trace is a different gate.
#[test]
fn a_lookup_skip_is_traced_as_lexical_lookup_features() {
    let (analyses, reasons) = reasons_of("takt");
    assert_eq!(analyses, ["TAKN+NSUF"]);
    let skips = reasons
        .iter()
        .filter(|r| **r == FailureReason::LexicalLookupFeatures)
        .count();
    assert_eq!(
        skips, 1,
        "the skipped verb homograph must be traced once, got {reasons:?}"
    );
}

/// The bare word asks for no part of speech, so lookup skips nothing and both homographs parse.
#[test]
fn homographs_both_parse_when_no_part_of_speech_is_asked() {
    let (mut analyses, reasons) = reasons_of("tak");
    analyses.sort();
    assert_eq!(analyses, ["TAKN", "TAKV"]);
    assert!(
        !reasons.contains(&FailureReason::LexicalLookupFeatures),
        "nothing should be skipped for the bare word, got {reasons:?}"
    );
}

#[test]
fn rejection_observer_uses_the_same_lookup_as_the_ordinary_parser() {
    use pg_rules::observations::{Decision, Recorder};

    struct RejectedRoot(std::cell::Cell<usize>);
    impl Recorder for RejectedRoot {
        fn record(&self, decision: Decision<'_>) {
            if matches!(decision, Decision::LookupFeatures { .. }) {
                self.0.set(self.0.get() + 1);
            }
        }
    }

    let grammar = std::sync::Arc::new(
        pg_grammar::load(&require_fixture("edge-cases", FIXTURE).load_grammar_xml()).unwrap(),
    );
    let parser = Morpher::new(grammar.clone(), usize::MAX);
    let options = ParseOptions::default();
    let witness = RejectedRoot(std::cell::Cell::new(0));
    let (observed, stopped) = {
        let budget = parser.word_budget();
        let out = parser
            .parse_word_run(
                "takt",
                &options,
                &pg_parse::ParseRun::default()
                    .observer(&witness)
                    .budget(&budget),
            )
            .0;
        (out, budget.work_limit_reached())
    };
    let ordinary = parser.parse_word_opts("takt", &options);
    assert!(!stopped);
    assert_eq!(witness.0.get(), 1);
    assert_eq!(observed.analyses, ordinary.analyses);
    assert_eq!(observed.structured, ordinary.structured);
    assert_eq!(observed.work_steps, ordinary.work_steps);
}
