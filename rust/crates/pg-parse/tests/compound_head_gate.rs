//! A compounding split is dropped when no head root can start the head it leaves, and only where that loses no reading. Each grammar below has one reading that a wider gate would lose.

#[allow(dead_code)]
#[path = "cascade_hc_characterisation/fixture.rs"]
mod fixture;

use std::sync::Arc;

use fixture::*;
use pg_grammar_model::model::{Grammar, MprSet, StratumId};
use pg_parse::engine_config::{EngineConfig, EngineSwitches};
use pg_parse::{
    Morpher, ParseOptions, ParseOutcome, ParseRun, RootAuthority, SuppliedRoot, SuppliedRootOverlay,
};
use pg_rules::observations::{Decision, Recorder};
use pg_rules::trace::{TraceHandle, TreeTraceSink};

/// An entry that has the head feature.
fn head(id: &str, shape: &str) -> String {
    entry_with(id, shape, r#"ruleFeatures="mH""#)
}

/// A compounding rule that restricts its head to `mH` and writes the head last.
fn head_last(id: &str, attrs: &str) -> String {
    compound(
        id,
        "",
        &format!(r#"headProdRestrictionsMprFeatures="mH" {attrs}"#),
    )
    .replace(
        &format!(r#"<CopyFromInput index="h{id}" /><CopyFromInput index="n{id}" />"#),
        &format!(r#"<CopyFromInput index="n{id}" /><CopyFromInput index="h{id}" />"#),
    )
}

/// One character table, linear unless said otherwise: a linear stratum undoes its rules last first, so a rule listed before the compound can come off only after the split.
fn lang(chars: &str, strata: Vec<Stratum>) -> Lang {
    let mut lang = Lang::new(chars);
    lang.classes += &sclass("ncV", &["a", "i", "o", "u"]);
    lang.strata = strata;
    lang
}

fn load(lang: &Lang) -> Grammar {
    let xml = lang.xml().replace(
        "<CharacterDefinitionTable",
        r#"<MorphologicalPhonologicalRuleFeatures><MorphologicalPhonologicalRuleFeature id="mH">H</MorphologicalPhonologicalRuleFeature></MorphologicalPhonologicalRuleFeatures><CharacterDefinitionTable"#,
    );
    let mut g = pg_grammar::load(&xml).unwrap_or_else(|e| panic!("fixture: {e}\n{xml}"));
    g.max_stem_count = 3;
    g
}

/// A grammar the gate applies to, for the table's own test.
pub(crate) fn gated_grammar() -> Grammar {
    load(&plain(true))
}

const CHARS: &str = "abdhikmnopstuz";

fn config(gate: bool) -> EngineConfig {
    EngineConfig::cli().with_switches(EngineSwitches {
        compound_head_gate: gate,
        ..Default::default()
    })
}

fn readings(out: &ParseOutcome) -> Vec<String> {
    assert!(
        !out.capped && !out.invalid_shape,
        "the parse did not finish"
    );
    let mut all: Vec<String> = out
        .analyses
        .iter()
        .map(|a| format!("{a:?}"))
        .chain(out.structured.iter().map(|a| format!("{a:?}")))
        .collect();
    all.sort();
    all
}

/// The same readings with the gate on and off, at least one of them.
fn keeps(g: Grammar, words: &[&str]) {
    let g = Arc::new(g);
    let (on, off) = (config(true).build(g.clone()), config(false).build(g));
    for word in words {
        let want = readings(&off.parse_word(word));
        assert!(!want.is_empty(), "{word}: the fixture reads it");
        assert_eq!(readings(&on.parse_word(word)), want, "{word}");
    }
}

fn steps(m: &Morpher, word: &str) -> usize {
    m.parse_word(word).work_steps
}

fn plain(compounding: bool) -> Lang {
    let ids = if compounding { "mS mT mC" } else { "mS mT" };
    let mut rules = suffix("S", "s") + &suffix("T", "t");
    if compounding {
        rules += &head_last("C", "");
    }
    lang(
        CHARS,
        vec![Stratum::new("S").rules(ids, &rules).entries(
            &(entry("BA", "ba") + &entry("KI", "ki") + &entry("K", "k") + &head("DU", "du")),
        )],
    )
}

#[test]
fn a_word_with_no_possible_head_costs_about_what_it_does_without_the_rule() {
    let g = Arc::new(load(&plain(true)));
    let without = config(true).build(Arc::new(load(&plain(false))));
    let (on, off) = (config(true).build(g.clone()), config(false).build(g));
    for word in ["bakist", "bakists", "kibast"] {
        assert!(readings(&on.parse_word(word)).is_empty(), "{word}");
        assert!(readings(&off.parse_word(word)).is_empty(), "{word}");
        let (on, off, without) = (steps(&on, word), steps(&off, word), steps(&without, word));
        assert!(on < off, "{word}: {on} on, {off} off");
        // The split's match and the walk that refuses it are still paid; nothing after them is.
        assert!(
            on < without * 2 && off > without * 2,
            "{word}: {on} on, {off} off, {without} without the rule"
        );
    }
    keeps(load(&plain(true)), &["badu", "badust", "kidus"]);
}

/// Each suffix taken off after a split gives another word to split again; with no possible head, none of them is kept.
#[test]
fn a_word_capped_without_the_gate_completes_with_it() {
    let mut rules = head_last("C", "");
    let mut ids = vec!["mC".to_string()];
    for c in ["s", "t", "p", "m", "n"] {
        rules += &suffix(&c.to_uppercase(), c);
        ids.push(format!("m{}", c.to_uppercase()));
    }
    let g = lang(
        CHARS,
        vec![Stratum::new("S")
            .order("unordered")
            .rules(&ids.join(" "), &rules)
            .entries(&(entry("BA", "ba") + &entry("K", "k") + &head("DU", "du")))],
    );
    let g = Arc::new(load(&g));
    let (on, off) = (
        config(true).build(g.clone()),
        config(false).build(g.clone()),
    );
    let (on, off) = (steps(&on, "bakistpmnst"), steps(&off, "bakistpmnst"));
    assert!(on < off, "{on} on, {off} off");
    let cap = (on + off) / 2;
    let capped = |gate| {
        let parser = config(gate).with_work_cap(cap).build(g.clone());
        parser.parse_word("bakistpmnst").capped
    };
    assert!(capped(false), "the word needs the gate at {cap} steps");
    assert!(!capped(true));
}

/// The head feature on the output of an affix's one subrule.
fn outputs_h(rule: String) -> String {
    rule.replace(
        "<MorphologicalOutput>",
        r#"<MorphologicalOutput MPRFeatures="mH">"#,
    )
}

#[test]
fn an_affix_can_give_the_head_its_feature() {
    let rules = outputs_h(suffix("S", "s")) + &head_last("C", "");
    let g = lang(
        CHARS,
        vec![Stratum::new("S")
            .rules("mS mC", &rules)
            .entries(&(entry("BA", "ba") + &entry("KI", "ki") + &head("DU", "du")))],
    );
    keeps(load(&g), &["bakis"]);
}

/// The affix is in a template of an earlier stratum, whose slot rules no stratum's rule list names.
#[test]
fn a_template_affix_of_an_earlier_stratum_can_give_the_head_its_feature() {
    let g = lang(
        CHARS,
        vec![
            Stratum::new("Early")
                .defs(&outputs_h(suffix("S", "s")))
                .templates(&template_final(&["mS"], false))
                .entries(&(entry("BA", "ba") + &entry("KI", "ki") + &head("DU", "du"))),
            Stratum::new("Late").rules("mC", &head_last("C", "")),
        ],
    );
    keeps(load(&g), &["bakis"]);
}

/// The inner compound drops the end of its head, so the root no longer starts what the outer split leaves.
#[test]
fn a_head_truncated_by_an_earlier_compound_keeps_the_split() {
    let inner = format!(
        r#"<CompoundingRule id="mI"><Name>I</Name><CompoundingSubrules><CompoundingSubrule><HeadMorphologicalInput><PhoneticSequence id="h0">{ANY}</PhoneticSequence><PhoneticSequence id="h1">{}</PhoneticSequence></HeadMorphologicalInput><NonHeadMorphologicalInput><PhoneticSequence id="n0">{ANY}</PhoneticSequence></NonHeadMorphologicalInput><MorphologicalOutput><CopyFromInput index="h0" /><CopyFromInput index="n0" /></MorphologicalOutput></CompoundingSubrule></CompoundingSubrules></CompoundingRule>"#,
        lit("p")
    );
    let rules = inner + &head_last("C", "");
    let g = lang(
        CHARS,
        vec![Stratum::new("S")
            .rules("mI mC", &rules)
            .entries(&(entry("BA", "ba") + &entry("MO", "mo") + &head("DUP", "dup")))],
    );
    keeps(load(&g), &["badumo"]);
}

/// The inner compound writes its head first and states `mH` for what it makes, on the rule or on its subrule.
#[test]
fn an_earlier_compound_can_give_the_head_its_feature() {
    let inner = [
        compound("I", "", r#"outputProdRestrictionsMprFeatures="mH""#),
        compound("I", "", "").replace(
            "<MorphologicalOutput>",
            r#"<MorphologicalOutput MPRFeatures="mH">"#,
        ),
    ];
    for inner in inner {
        let rules = inner + &head_last("C", "");
        let g = lang(
            CHARS,
            vec![Stratum::new("S").rules("mI mC", &rules).entries(
                &(entry("BA", "ba") + &entry("KI", "ki") + &entry("MO", "mo") + &head("DU", "du")),
            )],
        );
        keeps(load(&g), &["bakimo"]);
    }
}

#[test]
fn a_prefix_on_the_head_keeps_the_split() {
    let rules = affix("P", "a", "", "") + &head_last("C", "");
    let g = lang(
        CHARS,
        vec![Stratum::new("S")
            .rules("mP mC", &rules)
            .entries(&(entry("BA", "ba") + &head("DU", "du")))],
    );
    keeps(load(&g), &["baadu"]);
}

/// The head is itself a head-last compound, by the same rule again or by another, so its root is not at its left edge.
#[test]
fn a_head_that_is_a_compound_keeps_the_split() {
    let second = head_last("D", "");
    for (ids, rules) in [
        ("mC", head_last("C", r#"multipleApplication="2""#)),
        ("mD mC", head_last("C", "") + &second),
    ] {
        let g = lang(
            CHARS,
            vec![Stratum::new("S")
                .order("unordered")
                .rules(ids, &rules)
                .entries(&(entry("BA", "ba") + &entry("MO", "mo") + &head("DU", "du")))],
        );
        keeps(load(&g), &["bamodu"]);
    }
}

const ONE: &str = r#"<SimpleContext naturalClass="ncAny" />"#;

fn head_change(entries: &str, parts: &[&str], output: &str, word: &str) {
    let rules = affix_rule("R", "", &[("R1", parts, output)]) + &head_last("C", "");
    let g = lang(
        CHARS,
        vec![Stratum::new("S")
            .rules("mR mC", &rules)
            .entries(&(entry("BA", "ba") + entries))],
    );
    keeps(load(&g), &[word]);
}

#[test]
fn an_infix_in_the_head_keeps_the_split() {
    let output = copy("R1", 0) + &insert("in") + &copy("R1", 1);
    head_change(&head("DU", "du"), &[ONE, ANY], &output, "badinu");
}

#[test]
fn a_truncated_head_keeps_the_split() {
    head_change(
        &head("DUP", "dup"),
        &[ANY, &lit("p")],
        &copy("R1", 0),
        "badu",
    );
}

#[test]
fn a_reduplicated_head_keeps_the_split() {
    let output = copy("R1", 0) + &copy("R1", 0) + &copy("R1", 1);
    head_change(&head("DUKI", "duki"), &[ONE, ANY], &output, "badduki");
}

fn delete_h() -> String {
    rewrite("pH", &lit("h"), "", &ctx("ncV"), &ctx("ncV"))
}

#[test]
fn deletion_in_the_rule_stratum_is_matched_by_the_root_walk() {
    let mut g = lang(
        CHARS,
        vec![Stratum::new("S")
            .prules("pH")
            .rules("mC", &head_last("C", ""))
            .entries(&(entry("BA", "ba") + &head("DUHA", "duha") + &head("HU", "hu")))],
    );
    g.prules = delete_h();
    // Inside the head root, and where the two members meet.
    keeps(load(&g), &["badua", "bau"]);
}

#[test]
fn deletion_in_an_earlier_stratum_keeps_the_split() {
    let mut g = lang(
        CHARS,
        vec![
            Stratum::new("Early")
                .prules("pH")
                .entries(&(entry("BA", "ba") + &head("DUHA", "duha"))),
            Stratum::new("Late").rules("mC", &head_last("C", "")),
        ],
    );
    g.prules = delete_h();
    keeps(load(&g), &["badua"]);
}

#[test]
fn a_supplied_root_can_be_the_head() {
    let g = lang(
        CHARS,
        vec![Stratum::new("S")
            .rules("mC", &head_last("C", ""))
            .entries(&(entry("BA", "ba") + &head("DU", "du")))],
    );
    let g = Arc::new(load(&g));
    let mpr: MprSet = g.entries[1].mpr.clone();
    let root = SuppliedRoot {
        entry_id: "supplied".into(),
        realization_id: "supplied:0".into(),
        lexical_spelling: "zu".into(),
        gloss: String::new(),
        syn_fs: g.fs_interner.get(g.entries[1].syn_fs).clone(),
        mpr,
        stratum: StratumId(0),
        authority: RootAuthority::Supplied,
    };
    let overlay = Arc::new(SuppliedRootOverlay::build(&g, vec![root]).expect("overlay"));
    let [on, off] =
        [true, false].map(|gate| config(gate).build_with_overlay(g.clone(), overlay.clone()));
    let want = readings(&off.parse_word("bazu"));
    assert!(!want.is_empty());
    assert_eq!(readings(&on.parse_word("bazu")), want);
}

#[test]
fn a_guessed_root_can_be_the_head() {
    let g = lang(
        CHARS,
        vec![Stratum::new("S")
            .rules("mC", &head_last("C", ""))
            .entries(&(entry("BA", "ba") + &head("DU", "du") + &head("Z", "z[Any]*")))],
    );
    let g = Arc::new(load(&g));
    let options = ParseOptions::default().with_guess_root(true);
    let (on, off) = (config(true).build(g.clone()), config(false).build(g));
    let want = off.parse_word_opts("bazo", &options);
    assert!(want.guessed, "the head is guessed");
    let got = on.parse_word_opts("bazo", &options);
    assert_eq!(readings(&got), readings(&want));
}

#[test]
fn a_family_member_that_blocks_an_affix_can_be_the_head() {
    let mut g = lang(
        CHARS,
        vec![Stratum::new("S")
            .rules(
                "mS mC",
                &(suffix("S", "s") + &head_last("C", r#"blockable="false""#)),
            )
            .entries(
                &(entry("BA", "ba")
                    + &entry_with("KI", "ki", r#"family="f""#)
                    + &entry_with("KIS", "kis", r#"family="f" ruleFeatures="mH""#)),
            )],
    );
    g.families = r#"<Family id="f"><Name>f</Name></Family>"#.to_string();
    keeps(load(&g), &["bakis"]);
}

fn trace_nodes(sink: &TreeTraceSink) -> usize {
    fn walk(sink: &TreeTraceSink, h: TraceHandle) -> usize {
        1 + sink
            .node(h)
            .children
            .iter()
            .map(|&c| walk(sink, c))
            .sum::<usize>()
    }
    walk(sink, sink.root().expect("a traced parse has a root"))
}

struct Explains(bool);

impl Recorder for Explains {
    fn record(&self, _decision: Decision<'_>) {}

    fn wants_every_split(&self) -> bool {
        self.0
    }
}

/// A trace and a recorder that explains failures see every split; any other recorder and a partial parse cost what an ordinary one does.
#[test]
fn only_a_trace_or_an_explaining_recorder_turns_the_gate_off() {
    let g = Arc::new(load(&plain(true)));
    let (on, off) = (config(true).build(g.clone()), config(false).build(g));
    let traced = |m: &Morpher| {
        let sink = TreeTraceSink::new();
        let out = m
            .parse_word_run(
                "bakist",
                &ParseOptions::default(),
                &ParseRun::default().trace(&sink),
            )
            .0;
        (out.work_steps, trace_nodes(&sink))
    };
    assert_eq!(traced(&on), traced(&off));
    let recorded = |m: &Morpher, explains| {
        let recorder = Explains(explains);
        let run = ParseRun::default().observer(&recorder);
        m.parse_word_run("bakist", &ParseOptions::default(), &run)
            .0
            .work_steps
    };
    assert_eq!(recorded(&on, true), recorded(&off, true));
    assert_eq!(recorded(&on, false), steps(&on, "bakist"));
    let partial = ParseOptions {
        partials: 3,
        ..ParseOptions::default()
    };
    assert_eq!(
        on.parse_word_opts("bakist", &partial).work_steps,
        steps(&on, "bakist")
    );
}

/// `ba`, `ki` and the head `du` under one compounding rule and the suffix `s`.
fn summarised(order: &'static str, ids: &str, rule: String) -> Arc<Grammar> {
    let rules = rule + &suffix("S", "s");
    let entries = entry("BA", "ba") + &entry("KI", "ki") + &head("DU", "du");
    Arc::new(load(&lang(
        CHARS,
        vec![Stratum::new("S")
            .order(order)
            .rules(ids, &rules)
            .entries(&entries)],
    )))
}

fn head_first() -> String {
    compound("C", "", r#"headProdRestrictionsMprFeatures="mH""#)
}

/// (kind, rejecting object, residue, morphemes) of each summary.
fn summaries_of(rule: String, word: &str) -> Vec<(&'static str, String, String, usize)> {
    summaries_in(summarised("unordered", "mC mS", rule), word)
}

fn summaries_in(g: Arc<Grammar>, word: &str) -> Vec<(&'static str, String, String, usize)> {
    let options = ParseOptions {
        partials: 3,
        ..ParseOptions::default()
    };
    let out = config(true).build(g).parse_word_opts(word, &options);
    out.partials
        .into_iter()
        .map(|p| {
            (
                p.failure_kind,
                p.rejecting_object_id,
                p.residue,
                p.morpheme_ids.len(),
            )
        })
        .collect()
}

fn summaries(word: &str) -> Vec<(&'static str, String, String, usize)> {
    summaries_of(head_last("C", ""), word)
}

fn summary(
    kind: &'static str,
    object: &str,
    residue: &str,
    morphemes: usize,
) -> (&'static str, String, String, usize) {
    (kind, object.into(), residue.into(), morphemes)
}

#[test]
fn a_split_turned_down_for_its_head_is_summarised() {
    let got = summaries("baki");
    assert_eq!(
        got,
        [
            summary("no-root", "stratum:0", "baki", 0),
            summary("compound-head", "rule:0", "ki", 0),
        ]
    );
}

#[test]
fn the_summary_of_a_turned_down_split_keeps_the_affixes_still_on_the_head() {
    // A linear stratum listing the suffix first can take it off only after the split.
    let g = summarised("linear", "mS mC", head_last("C", ""));
    assert_eq!(
        summaries_in(g, "bakis"),
        [
            summary("no-root", "stratum:0", "baki", 1),
            summary("no-root", "stratum:0", "bakis", 0),
            summary("compound-head", "rule:0", "kis", 0),
        ]
    );
}

#[test]
fn a_word_with_a_reading_has_no_summaries() {
    assert_eq!(summaries("badu"), []);
}

#[test]
fn turned_down_splits_take_only_the_slots_other_summaries_leave() {
    assert_eq!(
        summaries_of(head_first(), "kimopstuna"),
        [
            summary("no-root", "stratum:0", "kimopstuna", 0),
            summary("compound-head", "rule:0", "k", 0),
            summary("compound-head", "rule:0", "ki", 0),
        ]
    );
    assert_eq!(
        summaries_of(head_first(), "baki"),
        [
            summary("no-root", "stratum:0", "baki", 0),
            summary("compound-head", "rule:0", "b", 0),
            summary("compound-head", "rule:0", "ba", 0),
        ]
    );
}

#[test]
fn collecting_summaries_of_turned_down_splits_changes_nothing_else() {
    let m = config(true).build(summarised("unordered", "mC mS", head_last("C", "")));
    let partial = ParseOptions {
        partials: 3,
        ..ParseOptions::default()
    };
    let turned_down = m.parse_word_opts("baki", &partial).partials;
    assert!(turned_down
        .iter()
        .any(|p| p.failure_kind == "compound-head"));
    for word in ["baki", "bakis", "badu"] {
        let (off, on) = (m.parse_word(word), m.parse_word_opts(word, &partial));
        assert_eq!(readings(&on), readings(&off), "{word}");
        assert_eq!(
            (on.capped, on.timed_out, on.invalid_shape, on.work_steps),
            (off.capped, off.timed_out, off.invalid_shape, off.work_steps),
            "{word}"
        );
    }
}
