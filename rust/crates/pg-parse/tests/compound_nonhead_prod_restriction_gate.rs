//! A compound's first member that lacks the rule's non-head exception feature is dropped before the head is walked: same analyses, less work.

use pg_grammar::load;
use pg_parse::{Morpher, ParseOptions};
use pg_rules::trace::{FailureReason, TraceHandle, TraceNode, TreeTraceSink};

const DATA: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/data/compound-nonhead-prod-restriction"
);

fn parse(morpher: &Morpher, word: &str) -> (String, usize) {
    let out = morpher.parse_word_opts(word, &ParseOptions::default());
    let got: Vec<String> = out
        .analyses
        .iter()
        .map(|a| format!("{}|{}", a.0, a.1))
        .collect();
    let got = if got.is_empty() {
        "-".to_string()
    } else {
        got.join(";")
    };
    (got, out.work_steps)
}

#[test]
fn restricted_first_members_cost_less_and_answers_stay() {
    let xml = std::fs::read_to_string(format!("{DATA}/grammar.xml")).expect("grammar");
    let grammar = std::sync::Arc::new(load(&xml).expect("load"));
    let morpher = Morpher::new(grammar.clone(), usize::MAX);
    let expected = std::fs::read_to_string(format!("{DATA}/expected.tsv")).expect("expected");
    let mut checked = 0;
    for line in expected.lines() {
        let (word, want) = line.split_once('\t').expect("word<TAB>analyses");
        assert_eq!(parse(&morpher, word).0, want, "{word}");
        checked += 1;
    }
    assert_eq!(checked, 27);
    // KOT carries no exception feature, so it cannot be a first member. Before the walk read the restriction these spent 1001 and 726 steps (625 and 468 now); mukaz spent 220 (157 now).
    let (_, stacked) = parse(&morpher, "kotsumtanelo");
    assert!(stacked <= 700, "kotsumtanelo spent {stacked} steps");
    let (_, short) = parse(&morpher, "kotsumtane");
    assert!(short <= 520, "kotsumtane spent {short} steps");
    // crMA is head-last with two exception features: MEL (mprC only), MOD (mprD only) and MBO (both) pass, so the rule's set is an overlap test, not all-of. MUK has neither and is dropped early.
    let (_, muk) = parse(&morpher, "mukaz");
    assert!(muk <= 180, "mukaz spent {muk} steps");
}

/// The refused first member is still reported: a traced run replays the unrestricted walk, so each root the rule refuses gets its own rejection node. The head-first rule crAM never takes the early walk and reports the same way.
#[test]
fn traced_run_still_names_each_refused_root() {
    let xml = std::fs::read_to_string(format!("{DATA}/grammar.xml")).expect("grammar");
    let grammar = std::sync::Arc::new(load(&xml).expect("load"));
    let morpher = Morpher::new(grammar.clone(), usize::MAX);
    let refused = |word: &str| {
        let sink = TreeTraceSink::new();
        let outcome = morpher
            .parse_word_run(
                word,
                &ParseOptions::default(),
                &pg_parse::ParseRun::default().trace(&sink),
            )
            .0;
        let hits = all_nodes(&sink)
            .into_iter()
            .filter(|n| n.failure_reason == Some(FailureReason::NonHeadProdRestrictMprFeatures))
            .count();
        (outcome.analyses.len(), hits)
    };
    // (analyses, refused roots): one KOT or MUK refusal per word, none where every first member passes.
    assert_eq!(refused("kotsum"), (0, 1));
    assert_eq!(refused("mukaz"), (0, 1));
    assert_eq!(refused("azmuk"), (0, 1));
    assert_eq!(refused("modaz"), (1, 0));
    assert_eq!(refused("belsum"), (1, 0));
}

fn all_nodes(sink: &TreeTraceSink) -> Vec<TraceNode> {
    fn walk(sink: &TreeTraceSink, h: TraceHandle, out: &mut Vec<TraceNode>) {
        let node = sink.node(h);
        let children = node.children.clone();
        out.push(node);
        for c in children {
            walk(sink, c, out);
        }
    }
    let mut out = Vec::new();
    walk(
        sink,
        sink.root().expect("a traced parse has a root"),
        &mut out,
    );
    out
}
