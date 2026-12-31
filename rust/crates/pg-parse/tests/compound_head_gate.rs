//! A compounding split is dropped when no head root can start the head it leaves, and only where that loses no reading. Each grammar below has one reading that a wider gate would lose.

#[allow(dead_code)]
#[path = "cascade_hc_characterisation/fixture.rs"]
mod fixture;

use std::sync::Arc;

use fixture::*;
use pg_grammar_model::model::{Grammar, MprSet, StratumId};
use pg_parse::engine_config::{CacheSwitches, EngineConfig, EngineSwitches, SearchSwitches};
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
        r#"<MorphologicalPhonologicalRuleFeatures><MorphologicalPhonologicalRuleFeature id="mH">H</MorphologicalPhonologicalRuleFeature><MorphologicalPhonologicalRuleFeature id="mL">L</MorphologicalPhonologicalRuleFeature></MorphologicalPhonologicalRuleFeatures><CharacterDefinitionTable"#,
    );
    let xml = xml.replace(
        "<Name>N</Name></PartOfSpeech>",
        r#"<Name>N</Name></PartOfSpeech><PartOfSpeech id="posQ"><Name>Q</Name></PartOfSpeech>"#,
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
        search: SearchSwitches {
            compound_head_gate: gate,
            ..SearchSwitches::default()
        },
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

/// Rules delete `x`, `y` and `z` everywhere; roots hold the first two and only suffixes hold `z`, so the deletion filter acts and one star per gap holds all three.
fn deleting(features: bool) -> Arc<Grammar> {
    let chars = "abdikmopstuxyz";
    let rules = suffix("S", "zs") + &suffix("T", "zt") + &head_last("C", "");
    let mut lang = lang(
        chars,
        vec![Stratum::new("S")
            .order("unordered")
            .prules("pG pX pY pZ")
            .rules("mS mT mC", &rules)
            .entries(
                &(entry("BA", "ba")
                    + &entry("KI", "ki")
                    + &head("NONE", "du")
                    + &head("FIRST", "yma")
                    + &head("MIXED", "xyti")
                    + &head("TWICE", "xxpu")
                    + &head("INSIDE", "dyxyo")),
            )],
    );
    let deletes = |id: &str, c: &str| rewrite(id, &lit(c), "", "", "");
    lang.prules = rewrite("pG", &lit("a"), &lit("i"), "", &lit("z"))
        + &deletes("pX", "x")
        + &deletes("pY", "y")
        + &deletes("pZ", "z");
    if features {
        let symbols: String = chars
            .chars()
            .map(|c| format!(r#"<Symbol id="v{c}">{c}</Symbol>"#))
            .collect();
        lang.phon_features = format!(
            r#"<SymbolicFeature id="name"><Name>name</Name><Symbols>{symbols}</Symbols></SymbolicFeature>"#
        );
        lang.segments = chars
            .chars()
            .map(|c| seg(&c.to_string(), &[], &[("name", format!("v{c}").as_str())]))
            .collect();
    }
    Arc::new(load(&lang))
}

/// The gate reads the star at a head's left edge, or inside its root, no times, once, twice, and as different members in turn.
#[test]
fn a_star_that_holds_several_deleted_segments_can_start_the_head() {
    for features in [true, false] {
        let g = deleting(features);
        let config = |gate, deletion_tails| {
            EngineConfig::cli()
                .with_work_cap(usize::MAX)
                .with_switches(EngineSwitches {
                    search: SearchSwitches {
                        compound_head_gate: gate,
                        deletion_tails,
                        ..SearchSwitches::default()
                    },
                    ..Default::default()
                })
        };
        let build = |gate, tails| config(gate, tails).build(g.clone());
        let (on, off, unlimited) = (build(true, true), build(false, true), build(true, false));
        let report = on.deletion_tail_report();
        assert_eq!(report.acts(), !features, "features {features}: {report:?}");
        for (word, root) in [
            ("badu", "NONE"),
            ("bama", "FIRST"),
            ("bati", "MIXED"),
            ("bapu", "TWICE"),
            ("bado", "INSIDE"),
            ("bamis", "FIRST"),
        ] {
            let name = format!("{word}, features {features}");
            let want = off.parse_word(word);
            let reads = |(ids, _): &(String, String)| ids.contains("BA") && ids.contains(root);
            assert!(
                want.analyses.iter().any(reads),
                "{name}: {:?}",
                want.analyses
            );
            let got = on.parse_word(word);
            assert_eq!(readings(&got), readings(&want), "{name}");
            for reading in &unlimited.parse_word(word).analyses {
                assert!(got.analyses.contains(reading), "{name}: lost {reading:?}");
            }
        }
        for word in ["baki", "kiba", "bakis"] {
            assert_eq!(
                readings(&on.parse_word(word)),
                readings(&off.parse_word(word))
            );
            // With features the filter and star sets are off (three separate stars per gap); bare words have only one split, so check savings on suffixed `bakis`.
            if !features && word == "bakis" {
                let (on, off) = (steps(&on, word), steps(&off, word));
                assert!(on < off, "{word}, features {features}: {on} on, {off} off");
            }
        }
        // An added root reads the star by the added stems' own walk.
        let overlay = SuppliedRootOverlay::build(&g, vec![added(&g, "xymo", true)]);
        let overlay = Arc::new(overlay.expect("overlay"));
        let [on, off] = [true, false]
            .map(|gate| config(gate, true).build_with_overlay(g.clone(), overlay.clone()));
        let want = readings(&off.parse_word("bamo"));
        assert!(!want.is_empty(), "features {features}");
        assert_eq!(
            readings(&on.parse_word("bamo")),
            want,
            "features {features}"
        );
    }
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

/// An added stem spelled `spelling`, with the head feature when `head` says so.
fn added(g: &Grammar, spelling: &str, head: bool) -> SuppliedRoot {
    let like = g
        .entries
        .iter()
        .find(|e| !e.mpr.is_empty())
        .expect("a head");
    SuppliedRoot {
        entry_id: format!("added-{spelling}"),
        realization_id: format!("added-{spelling}:0"),
        lexical_spelling: spelling.into(),
        gloss: String::new(),
        syn_fs: g.fs_interner.get(like.syn_fs).clone(),
        mpr: if head {
            like.mpr.clone()
        } else {
            MprSet::EMPTY
        },
        stratum: StratumId(0),
        authority: RootAuthority::Supplied,
    }
}

/// `plain(true)`: the rules `s`, `t` and a head-last compound over `ba`, `ki`, `k` and the head `du`.
fn session() -> Morpher {
    config(true).build(Arc::new(load(&plain(true))))
}

fn with_stems(base: &Morpher, gate: bool, stems: &[(&str, bool)]) -> Morpher {
    let g = base.grammar();
    let roots = stems.iter().map(|&(s, head)| added(g, s, head)).collect();
    let overlay = Arc::new(SuppliedRootOverlay::build(g, roots).expect("overlay"));
    config(gate).build_with_overlay_sharing(base, overlay)
}

#[test]
fn added_stems_keep_every_reading_with_the_gate_on() {
    let base = session();
    let stems = [("zu", true), ("mo", false)];
    let (on, off) = (
        with_stems(&base, true, &stems),
        with_stems(&base, false, &stems),
    );
    let words = [
        ("bazu", true),
        ("zu", true),
        ("zus", true),
        ("bazus", true),
        ("zudu", true),
        ("modu", true),
        ("momo", false),
        ("bamo", false),
        ("bamos", false),
        ("zumo", false),
    ];
    for (word, read) in words {
        let want = readings(&off.parse_word(word));
        assert_eq!(!want.is_empty(), read, "{word}");
        assert_eq!(readings(&on.parse_word(word)), want, "{word}");
    }
}

#[test]
fn the_gate_stays_on_with_added_stems() {
    let base = session();
    let (on, off) = (
        with_stems(&base, true, &[("zu", true)]),
        with_stems(&base, false, &[("zu", true)]),
    );
    let partial = ParseOptions {
        partials: 3,
        ..ParseOptions::default()
    };
    let turned_down = on.parse_word_opts("baki", &partial).partials;
    assert!(turned_down
        .iter()
        .any(|p| p.failure_kind == "compound-head"));
    // A parser with added stems does without some other shortcuts, so compare what the stem adds with the gate on and off.
    let plain_off = config(false).build(Arc::new(load(&plain(true))));
    for word in ["bakist", "bakibakist", "kikikis"] {
        let (none, one) = (steps(&base, word), steps(&on, word));
        let gate_off = (steps(&plain_off, word), steps(&off, word));
        assert!(one < gate_off.1, "{word}: {one}");
        assert!(
            one - none <= gate_off.1 - gate_off.0,
            "{word}: {one} {none} {gate_off:?}"
        );
    }
}

/// `n` distinct stems of two to four letters, none holding `u`, so none of them is a head of the fixture.
fn many(n: usize) -> Vec<String> {
    let letters: Vec<char> = "abdhikmnopstz".chars().collect();
    let spell = |mut i: usize, len: usize| {
        let mut s = String::new();
        for _ in 0..len {
            s.push(letters[i % letters.len()]);
            i /= letters.len();
        }
        s
    };
    let short = (2..=4).flat_map(|len| (0..letters.len().pow(len as u32)).map(move |i| (i, len)));
    short.map(|(i, len)| spell(i, len)).take(n).collect()
}

#[test]
fn a_long_list_of_added_stems_costs_each_split_no_more_than_a_short_one() {
    let base = session();
    for head in [false, true] {
        let long = many(3000);
        let stems: Vec<(&str, bool)> = long.iter().map(|s| (s.as_str(), head)).collect();
        let (on, off) = (
            with_stems(&base, true, &stems),
            with_stems(&base, false, &stems),
        );
        // Both lists hold every stem that can start these words; the longer one only adds others.
        let short = with_stems(&base, true, &stems[..400]);
        for word in ["bazu", "bakist", "kikikis"] {
            assert_eq!(
                readings(&on.parse_word(word)),
                readings(&off.parse_word(word)),
                "{word} head={head}"
            );
            let (some, all) = (steps(&short, word), steps(&on, word));
            assert!(all < some * 2, "{word} head={head}: {all} against {some}");
        }
    }
}

#[test]
fn a_session_that_adds_changes_and_removes_a_stem_is_answered_each_time() {
    let base = session();
    let sessions: [(&[(&str, bool)], bool); 4] = [
        (&[], false),
        (&[("zu", true)], true),
        (&[("zu", false)], false),
        (&[("mo", true)], false),
    ];
    for (stems, read) in sessions {
        let [on, off] = [true, false].map(|gate| with_stems(&base, gate, stems));
        let want = readings(&off.parse_word("bazus"));
        assert_eq!(!want.is_empty(), read, "{stems:?}");
        assert_eq!(readings(&on.parse_word("bazus")), want, "{stems:?}");
    }
}

/// Asks the left member of a rule for the feature `mL`.
const LEFT_L: &str = r#"nonHeadProdRestrictionsMprFeatures="mL""#;

/// An entry that may be the left member of a rule asking for `mL`.
fn left(id: &str, shape: &str) -> String {
    entry_with(id, shape, r#"ruleFeatures="mL""#)
}

/// `rules` in one unordered stratum over `ba`, the head `du` and `entries`.
fn of_rules(ids: &str, rules: &str, entries: &str) -> Grammar {
    load(&lang(
        CHARS,
        vec![Stratum::new("S")
            .order("unordered")
            .rules(ids, rules)
            .entries(&(entry("BA", "ba") + &head("DU", "du") + entries))],
    ))
}

/// The head of the outer compound starts with the inner one's left member, which has no head feature.
#[test]
fn a_left_member_of_an_inner_head_last_rule_can_start_the_head() {
    let rules = head_last("C", "") + &head_last("D", LEFT_L);
    keeps(of_rules("mD mC", &rules, &left("MO", "mo")), &["bamodu"]);
    let rules = head_last("C", "") + &head_last("D", r#"nonHeadPartsOfSpeech="posQ""#);
    let of_q = entry("MO", "mo").replace(r#"partOfSpeech="posN""#, r#"partOfSpeech="posQ""#);
    keeps(of_rules("mD mC", &rules, &of_q), &["bamodu"]);
}

#[test]
fn the_gated_rule_applied_twice_can_start_its_head_with_its_own_left_member() {
    let rule = head_last("C", &format!(r#"multipleApplication="2" {LEFT_L}"#));
    keeps(of_rules("mC", &rule, &left("MO", "mo")), &["momodu"]);
}

/// Every rule writes its head last and restricts its left member, and the gate still turns splits down.
#[test]
fn head_last_rules_that_restrict_the_left_member_leave_the_gate_on() {
    let rules = head_last("C", LEFT_L) + &head_last("D", LEFT_L);
    let g = Arc::new(of_rules(
        "mD mC",
        &rules,
        &(left("MO", "mo") + &entry("KI", "ki")),
    ));
    let (on, off) = (
        config(true).build(g.clone()),
        config(false).build(g.clone()),
    );
    let (on, off) = (steps(&on, "mokiki"), steps(&off, "mokiki"));
    assert!(on < off, "{on} on, {off} off");
    keeps(
        of_rules("mD mC", &rules, &left("MO", "mo")),
        &["modu", "momodu"],
    );
}

/// A rule `D` that asks `mL` of its left member and writes `output`.
fn left_rule(parts: &[&str], output: &str) -> String {
    let rule = head_last("D", LEFT_L);
    let from = rule.find("<NonHeadMorphologicalInput>").expect("input");
    let to = rule.find("</MorphologicalOutput>").expect("output");
    let inputs: String = parts
        .iter()
        .enumerate()
        .map(|(i, p)| format!(r#"<PhoneticSequence id="n{i}D">{p}</PhoneticSequence>"#))
        .collect();
    format!(
        "{}<NonHeadMorphologicalInput>{inputs}</NonHeadMorphologicalInput><MorphologicalOutput>{output}{}",
        &rule[..from],
        &rule[to..]
    )
}

#[test]
fn material_put_before_the_left_member_keeps_the_split() {
    let output = insert("n") + r#"<CopyFromInput index="n0D" /><CopyFromInput index="hD" />"#;
    let rules = head_last("C", "") + &left_rule(&[ANY], &output);
    keeps(of_rules("mD mC", &rules, &left("MO", "mo")), &["banmodu"]);
}

#[test]
fn a_truncated_left_member_keeps_the_split() {
    let output = r#"<CopyFromInput index="n0D" /><CopyFromInput index="hD" />"#;
    let rules = head_last("C", "") + &left_rule(&[ANY, &lit("p")], output);
    keeps(of_rules("mD mC", &rules, &left("MOP", "mop")), &["bamodu"]);
}

#[test]
fn a_left_member_with_its_parts_swapped_keeps_the_split() {
    let output =
        r#"<CopyFromInput index="n1D" /><CopyFromInput index="n0D" /><CopyFromInput index="hD" />"#;
    let rules = head_last("C", "") + &left_rule(&[ONE, ANY], output);
    keeps(of_rules("mD mC", &rules, &left("MO", "mo")), &["baomdu"]);
}

#[test]
fn material_put_inside_the_left_member_keeps_the_split() {
    let output = r#"<CopyFromInput index="n0D" />"#.to_string()
        + &insert("in")
        + r#"<CopyFromInput index="n1D" /><CopyFromInput index="hD" />"#;
    let rules = head_last("C", "") + &left_rule(&[ONE, ANY], &output);
    keeps(of_rules("mD mC", &rules, &left("MO", "mo")), &["baminodu"]);
}

/// The left member gets `mL` from a suffix, so its root does not say what may stand there.
#[test]
fn an_affixed_left_member_keeps_the_split() {
    let gives_l = suffix("S", "s").replace(
        "<MorphologicalOutput>",
        r#"<MorphologicalOutput MPRFeatures="mL">"#,
    );
    let flags = format!(r#"deriveBeforeCompounding="true" {LEFT_L}"#);
    let rules = gives_l + &head_last("C", "") + &head_last("D", &flags);
    keeps(
        of_rules("mS mD mC", &rules, &entry("MO", "mo")),
        &["bamosdu"],
    );
}

/// The left member is an entry of an earlier stratum, and so is the rule that puts it there.
#[test]
fn a_left_member_from_an_earlier_stratum_can_start_the_head() {
    let g = lang(
        CHARS,
        vec![
            Stratum::new("Early")
                .rules("mD", &head_last("D", LEFT_L))
                .entries(&(left("MO", "mo") + &head("DU", "du"))),
            Stratum::new("Late")
                .rules("mC", &head_last("C", ""))
                .entries(&entry("BA", "ba")),
        ],
    );
    keeps(load(&g), &["bamodu"]);
}

#[test]
fn a_supplied_root_can_be_the_left_member_that_starts_the_head() {
    let rules = head_last("C", "") + &head_last("D", LEFT_L);
    let g = Arc::new(of_rules("mD mC", &rules, &left("MO", "mo")));
    let root = SuppliedRoot {
        mpr: g.entries[2].mpr.clone(),
        ..added(&g, "zu", false)
    };
    let overlay = Arc::new(SuppliedRootOverlay::build(&g, vec![root]).expect("overlay"));
    let [on, off] =
        [true, false].map(|gate| config(gate).build_with_overlay(g.clone(), overlay.clone()));
    let want = readings(&off.parse_word("bazudu"));
    assert!(!want.is_empty());
    assert_eq!(readings(&on.parse_word("bazudu")), want);
}

/// A rule `D` with one subrule that writes its head first and one that writes it last.
#[test]
fn a_rule_with_a_head_first_and_a_head_last_subrule_asks_for_its_left_member() {
    let first = compound(
        "D",
        "",
        &format!(r#"headProdRestrictionsMprFeatures="mH" {LEFT_L}"#),
    );
    let last = head_last("D", LEFT_L);
    let from = last.find("<CompoundingSubrule>").expect("a subrule");
    let to = last.find("</CompoundingSubrules>").expect("its end");
    let both = first.replace(
        "</CompoundingSubrules>",
        &format!("{}</CompoundingSubrules>", &last[from..to]),
    );
    // The head-first subrule takes only `ki` as its non-head, so it leaves `mo` to the other.
    let both = both.replacen(
        &format!(r#"<PhoneticSequence id="nD">{ANY}</PhoneticSequence>"#),
        &format!(
            r#"<PhoneticSequence id="nD">{}{}</PhoneticSequence>"#,
            lit("k"),
            lit("i")
        ),
        1,
    );
    let rules = head_last("C", "") + &both;
    let entries = left("MO", "mo") + &left("KI", "ki");
    keeps(of_rules("mD mC", &rules, &entries), &["bamodu", "baduki"]);
}

#[test]
fn a_supplied_root_admitted_only_by_its_part_of_speech_can_be_the_left_member() {
    let rules = head_last("C", "") + &head_last("D", r#"nonHeadPartsOfSpeech="posQ""#);
    let of_q = entry("MO", "mo").replace(r#"partOfSpeech="posN""#, r#"partOfSpeech="posQ""#);
    let g = Arc::new(of_rules("mD mC", &rules, &of_q));
    let root = SuppliedRoot {
        syn_fs: g.fs_interner.get(g.entries[2].syn_fs).clone(),
        ..added(&g, "zu", false)
    };
    let overlay = Arc::new(SuppliedRootOverlay::build(&g, vec![root]).expect("overlay"));
    let [on, off] =
        [true, false].map(|gate| config(gate).build_with_overlay(g.clone(), overlay.clone()));
    let want = readings(&off.parse_word("bazudu"));
    assert!(!want.is_empty());
    assert_eq!(readings(&on.parse_word("bazudu")), want);
}

#[test]
fn head_gate_refusals_report_why_the_gate_stays_off() {
    use pg_rules::morph::compound_head_gate::HeadGateRefusal;
    let refusals_of = |g: Grammar| {
        let m = config(true).build(Arc::new(g));
        m.head_gate_refusals().to_vec()
    };
    assert!(refusals_of(gated_grammar()).is_empty());

    let prefix_rules = affix("P", "a", "", "") + &head_last("C", "");
    let prefix_g = load(&lang(
        CHARS,
        vec![Stratum::new("S")
            .rules("mP mC", &prefix_rules)
            .entries(&(entry("BA", "ba") + &head("DU", "du")))],
    ));
    assert!(matches!(
        refusals_of(prefix_g).as_slice(),
        &[(StratumId(0), _, HeadGateRefusal::AffixPrependsToHead(_))]
    ));

    let feat_rules = outputs_h(suffix("S", "s")) + &head_last("C", "");
    let feat_g = load(&lang(
        CHARS,
        vec![Stratum::new("S")
            .rules("mS mC", &feat_rules)
            .entries(&(entry("BA", "ba") + &head("DU", "du")))],
    ));
    assert!(matches!(
        refusals_of(feat_g).as_slice(),
        &[(StratumId(0), _, HeadGateRefusal::RuleGivesHeadFeature(_))]
    ));

    let trunc = format!(
        r#"<CompoundingRule id="mI"><Name>I</Name><CompoundingSubrules><CompoundingSubrule><HeadMorphologicalInput><PhoneticSequence id="h0">{ANY}</PhoneticSequence><PhoneticSequence id="h1">{}</PhoneticSequence></HeadMorphologicalInput><NonHeadMorphologicalInput><PhoneticSequence id="n0">{ANY}</PhoneticSequence></NonHeadMorphologicalInput><MorphologicalOutput><CopyFromInput index="h0" /><CopyFromInput index="n0" /></MorphologicalOutput></CompoundingSubrule></CompoundingSubrules></CompoundingRule>"#,
        lit("p")
    );
    let trunc_g = load(&lang(
        CHARS,
        vec![Stratum::new("S")
            .rules("mI mC", &(trunc + &head_last("C", "")))
            .entries(&(entry("BA", "ba") + &head("DUP", "dup")))],
    ));
    assert!(matches!(
        refusals_of(trunc_g).as_slice(),
        &[(StratumId(0), _, HeadGateRefusal::CompoundChangesHead(_))]
    ));

    let unrestricted_g = load(&lang(
        CHARS,
        vec![Stratum::new("S")
            .order("unordered")
            .rules("mD mC", &(head_last("C", "") + &head_last("D", "")))
            .entries(&(entry("BA", "ba") + &head("DU", "du")))],
    ));
    let unrestricted_refusals = refusals_of(unrestricted_g);
    assert_eq!(unrestricted_refusals.len(), 2);
    assert!(unrestricted_refusals.iter().all(|r| matches!(
        r,
        (
            StratumId(0),
            _,
            HeadGateRefusal::HeadLastUnrestrictedNonHead(_)
        )
    )));

    let mut phon_lang = lang(
        CHARS,
        vec![
            Stratum::new("Early")
                .prules("pH")
                .entries(&(entry("BA", "ba") + &head("DUHA", "duha"))),
            Stratum::new("Late").rules("mC", &head_last("C", "")),
        ],
    );
    phon_lang.prules = delete_h();
    assert!(matches!(
        refusals_of(load(&phon_lang)).as_slice(),
        &[(StratumId(1), _, HeadGateRefusal::NonPlainStratumBelow)]
    ));
}

#[derive(Default)]
struct CompoundStopRecorder {
    prod_decisions: std::sync::Mutex<usize>,
    not_root_decisions: std::sync::Mutex<usize>,
}

impl Recorder for CompoundStopRecorder {
    fn wants_compound_stops(&self) -> bool {
        true
    }

    fn record(&self, decision: Decision<'_>) {
        match decision {
            Decision::CompoundNonHeadProductivity { .. } => {
                *self.prod_decisions.lock().expect("lock") += 1;
            }
            Decision::CompoundNonHeadNotRoot { .. } => {
                *self.not_root_decisions.lock().expect("lock") += 1;
            }
            _ => {}
        }
    }
}

fn multi_rule_compound_grammar(max_stem_count: u32) -> Grammar {
    let bare_right = |id: &str, nh_attrs: &str| {
        compound(id, "", nh_attrs).replace(
            &format!(r#"<CopyFromInput index="h{id}" /><CopyFromInput index="n{id}" />"#),
            &format!(r#"<CopyFromInput index="n{id}" /><CopyFromInput index="h{id}" />"#),
        )
    };
    let bare_left = |id: &str, nh_attrs: &str| compound(id, "", nh_attrs);
    let affixed_right = |id: &str, nh_attrs: &str, flags: &str| {
        compound(id, "", &format!("{nh_attrs} {flags}")).replace(
            &format!(r#"<CopyFromInput index="h{id}" /><CopyFromInput index="n{id}" />"#),
            &format!(r#"<CopyFromInput index="n{id}" /><CopyFromInput index="h{id}" />"#),
        )
    };
    let rules = suffix("D", "s")
        + &bare_right("C1", r#"nonHeadProdRestrictionsMprFeatures="mH""#)
        + &bare_right("C2", r#"nonHeadProdRestrictionsMprFeatures="mL""#)
        + &bare_right("C3", r#"nonHeadPartsOfSpeech="posQ""#)
        + &bare_right("C4", "")
        + &bare_left("C5", r#"nonHeadProdRestrictionsMprFeatures="mH""#)
        + &affixed_right(
            "A1",
            r#"nonHeadProdRestrictionsMprFeatures="mH""#,
            r#"deriveBeforeCompounding="true""#,
        )
        + &affixed_right(
            "A2",
            r#"nonHeadProdRestrictionsMprFeatures="mH""#,
            r#"deriveBeforeCompounding="true""#,
        );
    let entries = entry_with("BA", "ba", r#"ruleFeatures="mH""#)
        + &entry_with("KI", "ki", r#"ruleFeatures="mL""#)
        + &entry_with("DU", "du", r#"ruleFeatures="mH""#)
        + &entry("ZO", "zo").replace(r#"partOfSpeech="posN""#, r#"partOfSpeech="posQ""#)
        + &entry("TA", "ta");
    let mut g = load(&lang(
        CHARS,
        vec![Stratum::new("S")
            .order("unordered")
            .rules("mD mC1 mC2 mC3 mC4 mC5 mA1 mA2", &rules)
            .entries(&entries)],
    ));
    g.max_stem_count = max_stem_count;
    g
}

#[test]
fn multi_rule_bare_and_affixed_compounds_keep_parity_and_reduce_work() {
    let words = [
        "zzzz", "zuzuzu", "baki", "kiba", "badu", "zodu", "bata", "bakidu", "baskidu", "baskiz",
        "duzob",
    ];
    for max_roots in [2, 3] {
        let g = Arc::new(multi_rule_compound_grammar(max_roots));
        let fast = EngineConfig::cli().build(Arc::clone(&g));
        // Disabling `compound_rows` isolates the prefix walk comparison while keeping `affixed_memo` active.
        let fast_no_rows = EngineConfig::cli()
            .with_switches(EngineSwitches {
                search: SearchSwitches {
                    compound_rows: false,
                    ..SearchSwitches::default()
                },
                ..Default::default()
            })
            .build(Arc::clone(&g));
        let no_affix_filter = EngineConfig::cli()
            .with_switches(EngineSwitches {
                cache: CacheSwitches {
                    affixed_non_head_filter: false,
                    ..CacheSwitches::default()
                },
                search: SearchSwitches {
                    compound_rows: false,
                    ..SearchSwitches::default()
                },
            })
            .build(Arc::clone(&g));
        for word in words {
            let _on = pg_rules::branch_census::scoped(true);
            pg_rules::branch_census::reset();
            let got = fast.parse_word(word);
            let snap = pg_rules::branch_census::snapshot();
            pg_rules::branch_census::reset();
            let _off = pg_rules::branch_census::scoped(false);
            let want = no_affix_filter.parse_word(word);
            let got_no_rows = fast_no_rows.parse_word(word);
            assert_eq!(
                readings(&got),
                readings(&want),
                "max_roots={max_roots} word={word}"
            );
            assert_eq!(
                readings(&got_no_rows),
                readings(&want),
                "max_roots={max_roots} no_rows word={word}"
            );
            assert_eq!(
                snap.unassigned_work,
                0,
                "max_roots={max_roots} word={word}: {}",
                snap.to_tsv()
            );
        }
        // Unmatched word skips all four bare rules via one shared prefix walk.
        let miss = fast_no_rows.parse_word("zzzzzz");
        assert!(miss.analyses.is_empty());
        assert!(
            miss.work_steps < no_affix_filter.parse_word("zzzzzz").work_steps,
            "max_roots={max_roots}: expected fewer work steps on shared bare prefix walk"
        );
    }
}

#[test]
fn multi_rule_compounds_stay_sound_with_overlays_and_recorded_traces() {
    for max_roots in [2, 3] {
        let g = Arc::new(multi_rule_compound_grammar(max_roots));
        let base = EngineConfig::cli().build(Arc::clone(&g));
        let pos_n = g.entries[0].syn_fs;
        let mpr_h = g.entries[0].mpr.clone();
        let added = SuppliedRoot {
            entry_id: "added-mi".into(),
            realization_id: "added-mi:0".into(),
            lexical_spelling: "mi".to_string(),
            gloss: "added".to_string(),
            syn_fs: g.fs_interner.get(pos_n).clone(),
            mpr: mpr_h,
            stratum: StratumId(0),
            authority: RootAuthority::Supplied,
        };
        let overlay = Arc::new(SuppliedRootOverlay::build(&g, vec![added]).expect("overlay"));
        let with_overlay = Morpher::new_with_overlay_sharing(&base, usize::MAX, overlay);
        let parsed = with_overlay.parse_word("midu");
        assert!(
            !parsed.analyses.is_empty(),
            "max_roots={max_roots}: added overlay root must not be masked by prefix walk"
        );

        let recorder = CompoundStopRecorder::default();
        let unrec = base.parse_word("taba");
        let rec = base
            .parse_word_run(
                "taba",
                &ParseOptions::default(),
                &ParseRun::default().observer(&recorder),
            )
            .0;
        assert_eq!(readings(&rec), readings(&unrec), "max_roots={max_roots}");
        assert!(
            *recorder.not_root_decisions.lock().expect("lock") > 0
                || *recorder.prod_decisions.lock().expect("lock") > 0,
            "max_roots={max_roots}: recorder must still observe dropped splits"
        );

        let trace_sink = TreeTraceSink::new();
        let traced = base
            .parse_word_run(
                "taba",
                &ParseOptions::default(),
                &ParseRun::default().trace(&trace_sink),
            )
            .0;
        assert_eq!(readings(&traced), readings(&unrec), "max_roots={max_roots}");
    }
}
