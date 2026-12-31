//! Final-template analysis pruning on small grammars: it fires by default where the guard allows it, saves work, and changes no parse.

use pg_conformance_fixtures::require_fixture;
use pg_grammar::model::{Grammar, MorphRuleDef, PartialMorphemeReason, StratumId};
use pg_parse::{Morpher, ParseOptions};

const WORDS: [&str; 5] = ["m", "mt", "mo", "mto", "mot"];

fn rule(id: &str, tag: &str) -> String {
    format!(
        r#"<MorphologicalRule id="{id}" requiredPartsOfSpeech="p" outputPartOfSpeech="p"><Name>{id}</Name>
        <MorphologicalSubrules><MorphologicalSubrule><MorphologicalInput><PhoneticSequence id="stem"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="nc" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput><MorphologicalOutput><CopyFromInput index="stem" /><InsertSegments><PhoneticShape>{tag}</PhoneticShape></InsertSegments></MorphologicalOutput></MorphologicalSubrule></MorphologicalSubrules>
      </MorphologicalRule>"#
    )
}

/// One stratum: a final template over `mrT` (suffix t) and the ordinary rule `mrO` (suffix o); `overlap` also lists `mrT` on the stratum, so it plays both roles.
fn grammar(overlap: bool) -> Grammar {
    let listed = if overlap { "mrO mrT" } else { "mrO" };
    let xml = format!(
        r#"<HermitCrabInput><Language><Name>FinalTemplatePruning</Name>
      <PartsOfSpeech><PartOfSpeech id="p"><Name>n</Name></PartOfSpeech></PartsOfSpeech>
      <CharacterDefinitionTable id="t"><Name>T</Name><SegmentDefinitions>
        <SegmentDefinition id="cm"><Representations><Representation>m</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="ct"><Representations><Representation>t</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="co"><Representations><Representation>o</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions></CharacterDefinitionTable>
      <NaturalClasses><SegmentNaturalClass id="nc"><Name>Any</Name><Segment segment="cm" /><Segment segment="ct" /><Segment segment="co" /></SegmentNaturalClass></NaturalClasses>
      <Strata><Stratum characterDefinitionTable="t" morphologicalRuleOrder="unordered" morphologicalRules="{listed}">
        <Name>S</Name><MorphologicalRuleDefinitions>{}{}</MorphologicalRuleDefinitions>
        <AffixTemplates><AffixTemplate id="tpl" final="true"><Name>Tpl</Name><Slot morphologicalRules="mrT" /></AffixTemplate></AffixTemplates>
        <LexicalEntries><LexicalEntry id="e" partOfSpeech="p"><MorphemeId>E</MorphemeId><Allomorphs><Allomorph id="a"><PhoneticShape>m</PhoneticShape></Allomorph></Allomorphs></LexicalEntry></LexicalEntries>
      </Stratum></Strata></Language></HermitCrabInput>"#,
        rule("mrT", "t"),
        rule("mrO", "o"),
    );
    pg_grammar::load(&xml).expect("pruning grammar loads")
}

struct Run {
    analyses: Vec<Vec<(String, String)>>,
    work: usize,
    skipped: u64,
    skipped_in: [u64; 2],
}

fn run(morpher: &Morpher) -> Run {
    run_words(morpher, &WORDS)
}

fn run_words(morpher: &Morpher, words: &[&str]) -> Run {
    let mut run = Run {
        analyses: Vec::new(),
        work: 0,
        skipped: 0,
        skipped_in: [0; 2],
    };
    for &word in words {
        let (outcome, _, prunes) = {
            let stats = morpher.stats_collector();
            let out = morpher
                .parse_word_run(
                    word,
                    &ParseOptions::default(),
                    &pg_parse::ParseRun::default().stats(&stats),
                )
                .0;
            (out, stats.rows(), stats.prune_rows())
        };
        let mut analyses = outcome.analyses.clone();
        analyses.sort();
        run.analyses.push(analyses);
        run.work += outcome.work_steps;
        for row in &prunes {
            let n = row.counters.final_templates_skipped + row.counters.template_batteries_skipped;
            run.skipped += n;
            run.skipped_in[row.stratum.0 as usize] += n;
        }
    }
    run
}

#[test]
fn a_final_template_after_an_ordinary_rule_is_pruned_by_default_and_no_parse_changes() {
    let g = std::sync::Arc::new(grammar(false));
    let on = run(&Morpher::new(g.clone(), usize::MAX));
    let off = run(&pg_parse::EngineConfig::cli()
        .with_work_cap(usize::MAX)
        .with_switches(pg_parse::engine_config::EngineSwitches {
            search: pg_parse::engine_config::SearchSwitches {
                final_template_pruning: false,
                ..pg_parse::engine_config::SearchSwitches::default()
            },
            ..Default::default()
        })
        .build(g.clone()));
    assert!(on.skipped > 0, "the default prunes the template after `o`");
    assert_eq!(off.skipped, 0);
    assert_eq!(on.analyses, off.analyses);
    assert!(
        !on.analyses[1].is_empty() && !on.analyses[4].is_empty(),
        "the template alone and the template after the ordinary rule still parse: {:?}",
        on.analyses
    );
    assert!(
        on.analyses[3].is_empty(),
        "mto has the template before the ordinary rule"
    );
    assert!(
        on.work < off.work,
        "pruning saves steps: on {}, off {}",
        on.work,
        off.work
    );
}

#[test]
fn a_partial_lexical_entry_alone_keeps_pruning_on() {
    let mut g = grammar(false);
    g.entries[0].partial_reason = Some(PartialMorphemeReason::StemWithoutCategory);
    let g = std::sync::Arc::new(g);
    let on = run(&Morpher::new(g.clone(), usize::MAX));
    let off = run(&pg_parse::EngineConfig::cli()
        .with_work_cap(usize::MAX)
        .with_switches(pg_parse::engine_config::EngineSwitches {
            search: pg_parse::engine_config::SearchSwitches {
                final_template_pruning: false,
                ..pg_parse::engine_config::SearchSwitches::default()
            },
            ..Default::default()
        })
        .build(g.clone()));
    assert!(
        on.skipped > 0,
        "only the entry is partial, so no rescue rule exists"
    );
    assert_eq!(on.analyses, off.analyses);
}

#[test]
fn a_rule_in_both_roles_turns_default_pruning_off_and_forcing_it_on_changes_no_parse() {
    let g = std::sync::Arc::new(grammar(true));
    let default = run(&Morpher::new(g.clone(), usize::MAX));
    let forced = run(&pg_parse::EngineConfig::cli()
        .with_work_cap(usize::MAX)
        .with_always_enforce_final_templates(Some(true))
        .build(g.clone()));
    assert_eq!(
        default.skipped, 0,
        "a template rule that is also an ordinary rule is not pruned by default"
    );
    assert!(forced.skipped > 0);
    assert_eq!(default.analyses, forced.analyses);
}

#[test]
fn a_partial_affix_rule_turns_default_pruning_off_because_pruning_would_lose_a_parse() {
    let mut g = grammar(false);
    let MorphRuleDef::AffixProcess(def) = &mut g.mrules[1] else {
        panic!("mrO is an affix process rule");
    };
    def.partial_reason = Some(PartialMorphemeReason::InflectionalAffixWithoutTemplateSlot);
    let g = std::sync::Arc::new(g);
    let default = run(&Morpher::new(g.clone(), usize::MAX));
    let forced = run(&pg_parse::EngineConfig::cli()
        .with_work_cap(usize::MAX)
        .with_always_enforce_final_templates(Some(true))
        .build(g.clone()));
    assert_eq!(
        default.skipped, 0,
        "a partial rule may rescue what pruning would drop"
    );
    assert!(forced.skipped > 0);
    assert!(
        !default.analyses[3].is_empty(),
        "the partial rule rescues mto"
    );
    assert!(
        forced.analyses[3].is_empty(),
        "forcing pruning on loses it: the guard is load-bearing"
    );
}

/// The template state from `Clitics` crosses into `Main` (entry 102); pruning there removes no parse.
#[test]
fn a_lower_stratum_state_prunes_the_upper_strata_template_and_no_parse_changes() {
    let fixture = require_fixture("edge-cases", "clitic-rule-designation-iscliticrule");
    let g =
        std::sync::Arc::new(pg_grammar::load(&fixture.load_grammar_xml()).expect("fixture loads"));
    let (mut on, mut off) = (0, 0);
    for word in ["sagdt", "sagds"] {
        let default = Morpher::new(g.clone(), usize::MAX);
        let unpruned = pg_parse::EngineConfig::cli()
            .with_work_cap(usize::MAX)
            .with_switches(pg_parse::engine_config::EngineSwitches {
                search: pg_parse::engine_config::SearchSwitches {
                    final_template_pruning: false,
                    ..pg_parse::engine_config::SearchSwitches::default()
                },
                ..Default::default()
            })
            .build(g.clone());
        let (a, _, prunes) = {
            let stats = default.stats_collector();
            let out = default
                .parse_word_run(
                    word,
                    &ParseOptions::default(),
                    &pg_parse::ParseRun::default().stats(&stats),
                )
                .0;
            (out, stats.rows(), stats.prune_rows())
        };
        let (b, _, _) = {
            let stats = unpruned.stats_collector();
            let out = unpruned
                .parse_word_run(
                    word,
                    &ParseOptions::default(),
                    &pg_parse::ParseRun::default().stats(&stats),
                )
                .0;
            (out, stats.rows(), stats.prune_rows())
        };
        assert_eq!(a.analyses, b.analyses, "{word}");
        on += a.work_steps;
        off += b.work_steps;
        assert!(
            word != "sagdt"
                || prunes
                    .iter()
                    .any(|row| row.counters.final_templates_skipped > 0)
        );
    }
    assert!(on < off, "pruning saves steps: on {on}, off {off}");
}

fn pos_rule(id: &str, tag: &str, req: &str, out: &str) -> String {
    let req = if req.is_empty() {
        String::new()
    } else {
        format!(r#" requiredPartsOfSpeech="{req}""#)
    };
    let out = if out.is_empty() {
        String::new()
    } else {
        format!(r#" outputPartOfSpeech="{out}""#)
    };
    format!(
        r#"<MorphologicalRule id="{id}"{req}{out}><Name>{id}</Name>
        <MorphologicalSubrules><MorphologicalSubrule><MorphologicalInput><PhoneticSequence id="stem"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="nc" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput><MorphologicalOutput><CopyFromInput index="stem" /><InsertSegments><PhoneticShape>{tag}</PhoneticShape></InsertSegments></MorphologicalOutput></MorphologicalSubrule></MorphologicalSubrules>
      </MorphologicalRule>"#
    )
}

/// Parts of speech `a`..`d` (bits 0..3); a final template over the slot rule `mrT` (a to a), the ordinary rule `mrO` (a to a) and `extra` rules `(id, tag, required, output)`; the stem `m` is an `a`. The rules in `partial` are marked partial.
fn pos_grammar(extra: &[(&str, &str, &str, &str)], partial: &[&str]) -> Grammar {
    pos_grammar_with(extra, partial, false)
}

/// A compounding rule `mrK` (head `b`, non-head `a`, result `a`) over a second stem `r`, as the compound-able extra of `pos_grammar`.
const COMPOUND_RULE: &str = r#"<CompoundingRule id="mrK" headPartsOfSpeech="b" nonHeadPartsOfSpeech="a" outputPartOfSpeech="a"><Name>mrK</Name>
        <CompoundingSubrules><CompoundingSubrule>
          <HeadMorphologicalInput><PhoneticSequence id="h0"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="nc" /></OptionalSegmentSequence></PhoneticSequence></HeadMorphologicalInput>
          <NonHeadMorphologicalInput><PhoneticSequence id="n0"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="nc" /></OptionalSegmentSequence></PhoneticSequence></NonHeadMorphologicalInput>
          <MorphologicalOutput><CopyFromInput index="h0" /><CopyFromInput index="n0" /></MorphologicalOutput>
        </CompoundingSubrule></CompoundingSubrules>
      </CompoundingRule>"#;

fn pos_grammar_with(
    extra: &[(&str, &str, &str, &str)],
    partial: &[&str],
    compound: bool,
) -> Grammar {
    let mut defs = pos_rule("mrT", "t", "a", "a") + &pos_rule("mrO", "o", "a", "a");
    let mut listed = String::from("mrO");
    let mut stems = String::new();
    if compound {
        defs += COMPOUND_RULE;
        listed += " mrK";
        stems = r#"<LexicalEntry id="e2" partOfSpeech="a"><MorphemeId>E2</MorphemeId><Allomorphs><Allomorph id="y"><PhoneticShape>r</PhoneticShape></Allomorph></Allomorphs></LexicalEntry>"#.to_string();
    }
    for (id, tag, req, out) in extra {
        defs += &pos_rule(id, tag, req, out);
        listed += &format!(" {id}");
    }
    let xml = format!(
        r#"<HermitCrabInput><Language><Name>PartialReach</Name>
      <PartsOfSpeech><PartOfSpeech id="a"><Name>a</Name></PartOfSpeech><PartOfSpeech id="b"><Name>b</Name></PartOfSpeech><PartOfSpeech id="c"><Name>c</Name></PartOfSpeech><PartOfSpeech id="d"><Name>d</Name></PartOfSpeech></PartsOfSpeech>
      <CharacterDefinitionTable id="t"><Name>T</Name><SegmentDefinitions>
        <SegmentDefinition id="cm"><Representations><Representation>m</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="ct"><Representations><Representation>t</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="co"><Representations><Representation>o</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cp"><Representations><Representation>p</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cq"><Representations><Representation>q</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cr"><Representations><Representation>r</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions></CharacterDefinitionTable>
      <NaturalClasses><SegmentNaturalClass id="nc"><Name>Any</Name><Segment segment="cm" /><Segment segment="ct" /><Segment segment="co" /><Segment segment="cp" /><Segment segment="cq" /><Segment segment="cr" /></SegmentNaturalClass></NaturalClasses>
      <Strata><Stratum characterDefinitionTable="t" morphologicalRuleOrder="unordered" morphologicalRules="{listed}">
        <Name>S</Name><MorphologicalRuleDefinitions>{defs}</MorphologicalRuleDefinitions>
        <AffixTemplates><AffixTemplate id="tpl" final="true"><Name>Tpl</Name><Slot morphologicalRules="mrT" /></AffixTemplate></AffixTemplates>
        <LexicalEntries><LexicalEntry id="e" partOfSpeech="a"><MorphemeId>E</MorphemeId><Allomorphs><Allomorph id="x"><PhoneticShape>m</PhoneticShape></Allomorph></Allomorphs></LexicalEntry>{stems}</LexicalEntries>
      </Stratum></Strata></Language></HermitCrabInput>"#
    );
    let mut g = pg_grammar::load(&xml).expect("partial reach grammar loads");
    for def in g.mrules.iter_mut() {
        if let MorphRuleDef::AffixProcess(def) = def {
            if def.name.as_deref().is_some_and(|n| partial.contains(&n)) {
                def.partial_reason =
                    Some(PartialMorphemeReason::InflectionalAffixWithoutTemplateSlot);
            }
        }
    }
    g
}

fn reach(g: &Grammar) -> u64 {
    pg_rules::stratum::partial_rule_pos_reach(g, StratumId(0))
}

#[test]
fn partial_rule_pos_reach_follows_part_of_speech_moves_back_from_a_partial_rule() {
    // a partial rule on b is reached from b; `c` becomes b by mrC, so c reaches it too; `d` becomes a, which does not.
    let g = pos_grammar(
        &[
            ("mrP", "p", "b", "b"),
            ("mrC", "q", "b", "c"),
            ("mrD", "r", "a", "d"),
        ],
        &["mrP"],
    );
    assert_eq!(reach(&g), 0b0110);
    // a rule that makes `a` out of `c` brings `a`, and then `d`, into the set.
    let g = pos_grammar(
        &[
            ("mrP", "p", "b", "b"),
            ("mrC", "q", "b", "c"),
            ("mrD", "r", "a", "d"),
            ("mrA", "o", "c", "a"),
        ],
        &["mrP"],
    );
    assert_eq!(reach(&g), 0b1111);
    // a partial rule that names no part of speech can be undone from any word.
    let g = pos_grammar(&[("mrP", "p", "", "")], &["mrP"]);
    assert_eq!(reach(&g), u64::MAX);
    // without a partial rule nothing is reachable.
    let g = pos_grammar(&[("mrC", "q", "b", "c")], &[]);
    assert_eq!(reach(&g), 0);
}

fn parse_all(g: &std::sync::Arc<Grammar>, pruning: bool) -> Run {
    parse_words(g, pruning, &WORDS)
}

fn parse_words(g: &std::sync::Arc<Grammar>, pruning: bool, words: &[&str]) -> Run {
    let morpher = pg_parse::EngineConfig::cli()
        .with_work_cap(usize::MAX)
        .with_switches(pg_parse::engine_config::EngineSwitches {
            search: pg_parse::engine_config::SearchSwitches {
                final_template_pruning: pruning,
                ..pg_parse::engine_config::SearchSwitches::default()
            },
            ..Default::default()
        })
        .build(g.clone());
    run_words(&morpher, words)
}

#[test]
fn a_partial_rule_no_word_can_reach_keeps_the_final_template_refusal_and_no_parse_changes() {
    let g = std::sync::Arc::new(pos_grammar(&[("mrP", "p", "b", "b")], &["mrP"]));
    let on = parse_all(&g, true);
    let off = parse_all(&g, false);
    assert!(
        on.skipped > 0,
        "the partial rule on b cannot be undone from an a word"
    );
    assert_eq!(off.skipped, 0);
    assert_eq!(on.analyses, off.analyses);
    assert!(on.work < off.work, "on {}, off {}", on.work, off.work);
}

#[test]
fn a_partial_rule_a_part_of_speech_change_makes_reachable_is_not_refused() {
    let g = std::sync::Arc::new(pos_grammar(
        &[("mrP", "p", "b", "b"), ("mrC", "q", "b", "a")],
        &["mrP"],
    ));
    let on = parse_all(&g, true);
    let off = parse_all(&g, false);
    assert_eq!(on.analyses, off.analyses);
    // With `p` present so shape look-ahead allows it, `mrC` makes `b` reachable and keeps the refusal off.
    let with_p = parse_words(&g, true, &["mqpto"]);
    assert_eq!(
        with_p.skipped, 0,
        "mrC makes a from b, so a partial rule on b is reachable"
    );
}

/// With a partial rule no word can reach, `pos_grammar`'s final template is refused after `mrO`; each test here removes one condition that keeps that refusal from applying.
fn assert_unrefined(g: Grammar, why: &str) {
    let g = std::sync::Arc::new(g);
    let on = parse_all(&g, true);
    let off = parse_all(&g, false);
    assert_eq!(on.skipped, 0, "{why}");
    assert_eq!(on.analyses, off.analyses);
}

/// Verify `refine` stays off when `p` is present in the shape, and full-sweep parses stay unchanged when shape look-ahead prunes words without `p`.
fn assert_unrefined_with_p(g: Grammar, probe: &str, why: &str) {
    let g = std::sync::Arc::new(g);
    let on = parse_all(&g, true);
    let off = parse_all(&g, false);
    assert_eq!(on.analyses, off.analyses);
    let with_p = parse_words(&g, true, &[probe]);
    assert_eq!(with_p.skipped, 0, "{why}");
}

#[test]
/// An ordered stratum refuses nothing: it runs its templates before its mrules, so the unordered-only condition on the reach set cannot be seen from outside, and this test pins the behaviour, not that condition.
fn an_ordered_stratum_is_not_refined() {
    let mut g = pos_grammar(&[("mrP", "p", "b", "b")], &["mrP"]);
    // control: the same grammar, unordered, is refined and refuses the final template.
    let control = std::sync::Arc::new(pos_grammar(&[("mrP", "p", "b", "b")], &["mrP"]));
    assert!(
        parse_all(&control, true).skipped > 0,
        "unordered, the unreachable partial rule makes the refusal apply"
    );
    g.strata[0].mrule_order = pg_grammar::model::MorphRuleOrder::Linear;
    assert_unrefined(g, "an ordered stratum keeps the check off");
}

#[test]
fn a_partial_lexical_entry_is_not_refined() {
    let mut g = pos_grammar(&[("mrP", "p", "b", "b")], &["mrP"]);
    g.entries[0].partial_reason = Some(PartialMorphemeReason::StemWithoutCategory);
    assert_unrefined_with_p(
        g,
        "mpto",
        "a partial entry can start a word at any part of speech",
    );
}

#[test]
fn a_clitic_rule_does_not_arm_the_refusal() {
    // `mrO` as a clitic leaves the template state alone, so nothing is refused after it.
    let mut g = pos_grammar(&[("mrP", "p", "b", "b")], &["mrP"]);
    let clitic = g
        .mrules
        .iter_mut()
        .find_map(|r| match r {
            MorphRuleDef::AffixProcess(d) if d.name.as_deref() == Some("mrO") => Some(d),
            _ => None,
        })
        .expect("mrO exists");
    clitic.is_clitic_rule = Some(true);
    assert_unrefined(g, "a clitic keeps the template state");
}

#[test]
fn a_compounding_rule_that_reaches_a_partial_rule_makes_its_part_of_speech_reachable() {
    // a compound of a `b` head makes an `a` word, and a partial rule works on `b`.
    let g = pos_grammar_with(&[("mrP", "p", "b", "b")], &["mrP"], true);
    assert_eq!(reach(&g), 0b0011);
    assert_unrefined_with_p(
        g,
        "mprto",
        "an `a` word can be a compound of a `b` head, so the partial rule is reachable",
    );
}

const TAGS: [&str; 4] = ["t", "o", "s", "q"];

/// Every word `m` plus up to three of the suffix tags.
fn tag_words() -> Vec<String> {
    let mut words = vec![String::from("m")];
    let mut frontier = words.clone();
    for _ in 0..3 {
        frontier = frontier
            .iter()
            .flat_map(|w| TAGS.iter().map(move |t| format!("{w}{t}")))
            .collect();
        words.extend(frontier.clone());
    }
    words
}

/// Two unordered strata, each with a final template (`t`, `s`), an ordinary rule (`o`, `q`) and a part-of-speech `b` rule (`p`, `r`); the rules named in `partial` are partial.
fn two_strata(partial: &[&str]) -> Grammar {
    let rules = |t: &str, o: &str, p: &str, tt: &str, to: &str, tp: &str| {
        pos_rule(t, tt, "a", "a") + &pos_rule(o, to, "a", "a") + &pos_rule(p, tp, "b", "b")
    };
    let xml = format!(
        r#"<HermitCrabInput><Language><Name>TwoStrata</Name>
      <PartsOfSpeech><PartOfSpeech id="a"><Name>a</Name></PartOfSpeech><PartOfSpeech id="b"><Name>b</Name></PartOfSpeech></PartsOfSpeech>
      <CharacterDefinitionTable id="t"><Name>T</Name><SegmentDefinitions>
        <SegmentDefinition id="cm"><Representations><Representation>m</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="ct"><Representations><Representation>t</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="co"><Representations><Representation>o</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cp"><Representations><Representation>p</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cq"><Representations><Representation>q</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cr"><Representations><Representation>r</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cs"><Representations><Representation>s</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions></CharacterDefinitionTable>
      <NaturalClasses><SegmentNaturalClass id="nc"><Name>Any</Name><Segment segment="cm" /><Segment segment="ct" /><Segment segment="co" /><Segment segment="cp" /><Segment segment="cq" /><Segment segment="cr" /><Segment segment="cs" /></SegmentNaturalClass></NaturalClasses>
      <Strata>
      <Stratum characterDefinitionTable="t" morphologicalRuleOrder="unordered" morphologicalRules="mrO0 mrP0">
        <Name>Low</Name><MorphologicalRuleDefinitions>{low}</MorphologicalRuleDefinitions>
        <AffixTemplates><AffixTemplate id="tpl0" final="true"><Name>Tpl0</Name><Slot morphologicalRules="mrT0" /></AffixTemplate></AffixTemplates>
        <LexicalEntries><LexicalEntry id="e" partOfSpeech="a"><MorphemeId>E</MorphemeId><Allomorphs><Allomorph id="x"><PhoneticShape>m</PhoneticShape></Allomorph></Allomorphs></LexicalEntry></LexicalEntries>
      </Stratum>
      <Stratum characterDefinitionTable="t" morphologicalRuleOrder="unordered" morphologicalRules="mrO1 mrP1">
        <Name>High</Name><MorphologicalRuleDefinitions>{high}</MorphologicalRuleDefinitions>
        <AffixTemplates><AffixTemplate id="tpl1" final="true"><Name>Tpl1</Name><Slot morphologicalRules="mrT1" /></AffixTemplate></AffixTemplates>
      </Stratum></Strata></Language></HermitCrabInput>"#,
        low = rules("mrT0", "mrO0", "mrP0", "t", "o", "p"),
        high = rules("mrT1", "mrO1", "mrP1", "s", "q", "r"),
    );
    let mut g = pg_grammar::load(&xml).expect("two strata grammar loads");
    for def in g.mrules.iter_mut() {
        if let MorphRuleDef::AffixProcess(def) = def {
            if def.name.as_deref().is_some_and(|n| partial.contains(&n)) {
                def.partial_reason =
                    Some(PartialMorphemeReason::InflectionalAffixWithoutTemplateSlot);
            }
        }
    }
    g
}

#[test]
fn a_partial_rule_in_a_lower_stratum_keeps_the_upper_stratum_unrefined() {
    let g = std::sync::Arc::new(two_strata(&["mrP0", "mrP1"]));
    let words = tag_words();
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let on = parse_words(&g, true, &words);
    let off = parse_words(&g, false, &words);
    assert!(on.skipped_in[0] > 0, "the lower stratum is refined");
    assert_eq!(
        on.skipped_in[1], 0,
        "the lower stratum's partial rule may run after the upper stratum's templates"
    );
    assert_eq!(on.analyses, off.analyses);
}

#[test]
fn a_refining_upper_stratum_does_not_arm_the_lower_stratum_on_entry() {
    // `mtq` is `t` of the lower stratum and then `q` of the upper; only the upper stratum is refined.
    let g = std::sync::Arc::new(two_strata(&["mrP1"]));
    let on = parse_words(&g, true, &["mtq"]);
    let off = parse_words(&g, false, &["mtq"]);
    assert_eq!(
        on.skipped_in[0], 0,
        "the upper stratum's state is cleared on entry, as without the refinement"
    );
    assert_eq!(on.analyses, off.analyses);
    let words = tag_words();
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    assert!(parse_words(&g, true, &words).skipped_in[1] > 0);
}

/// One stratum with a partial rule (suffix `pq`), a final template (suffix `t`), and an ordinary rule (suffix `r`), all on the same POS so `partial_pos_reach` alone cannot prune.
fn owed_partial_grammar(extra_rules: &str, extra_listed: &str, partial_names: &[&str]) -> Grammar {
    let xml = format!(
        r#"<HermitCrabInput><Language><Name>OwedPartial</Name>
      <PartsOfSpeech><PartOfSpeech id="p"><Name>p</Name></PartOfSpeech></PartsOfSpeech>
      <CharacterDefinitionTable id="t"><Name>T</Name><SegmentDefinitions>
        <SegmentDefinition id="cm"><Representations><Representation>m</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cp"><Representations><Representation>p</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cq"><Representations><Representation>q</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cr"><Representations><Representation>r</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="ct"><Representations><Representation>t</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cx"><Representations><Representation>x</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions></CharacterDefinitionTable>
      <NaturalClasses><SegmentNaturalClass id="nc"><Name>Any</Name><Segment segment="cm" /><Segment segment="cp" /><Segment segment="cq" /><Segment segment="cr" /><Segment segment="ct" /><Segment segment="cx" /></SegmentNaturalClass></NaturalClasses>
      <Strata><Stratum characterDefinitionTable="t" morphologicalRuleOrder="unordered" morphologicalRules="mrO mrP {extra_listed}">
        <Name>S</Name><MorphologicalRuleDefinitions>
          {t_rule}{o_rule}{p_rule}{extra_rules}
        </MorphologicalRuleDefinitions>
        <AffixTemplates><AffixTemplate id="tpl" final="true"><Name>Tpl</Name><Slot morphologicalRules="mrT" /></AffixTemplate></AffixTemplates>
        <LexicalEntries><LexicalEntry id="e" partOfSpeech="p"><MorphemeId>E</MorphemeId><Allomorphs><Allomorph id="a"><PhoneticShape>m</PhoneticShape></Allomorph></Allomorphs></LexicalEntry></LexicalEntries>
      </Stratum></Strata></Language></HermitCrabInput>"#,
        t_rule = rule("mrT", "t"),
        o_rule = rule("mrO", "r"),
        p_rule = rule("mrP", "pq"),
    );
    let mut g = pg_grammar::load(&xml).expect("owed partial grammar loads");
    for def in &mut g.mrules {
        if let MorphRuleDef::AffixProcess(def) = def {
            if def
                .name
                .as_deref()
                .is_some_and(|n| partial_names.contains(&n))
            {
                def.partial_reason =
                    Some(PartialMorphemeReason::InflectionalAffixWithoutTemplateSlot);
            }
        }
    }
    g
}

fn assert_partials_match(morpher: &Morpher, words: &[&str]) {
    for &word in words {
        let off = morpher.parse_word_opts(word, &ParseOptions::default());
        let on = morpher.parse_word_opts(word, &ParseOptions::default().with_partials(3));
        assert_eq!(off.analyses, on.analyses, "{word}");
        assert_eq!(off.structured, on.structured, "{word}");
        assert_eq!(off.work_steps, on.work_steps, "{word}");
    }
}

#[test]
fn owed_impossible_partial_prunes_dead_branches_and_saves_work() {
    let g = std::sync::Arc::new(owed_partial_grammar("", "", &["mrP"]));
    let on = parse_words(&g, true, &["mtr", "mpqtr"]);
    let off = parse_words(&g, false, &["mtr", "mpqtr"]);
    assert_eq!(on.analyses, off.analyses);
    assert!(on.analyses[0].is_empty(), "mtr lacks partial suffix pq");
    assert!(
        !on.analyses[1].is_empty(),
        "mpqtr satisfies partial suffix pq"
    );
    assert!(
        on.skipped > 0,
        "final template after ordinary rule is refused when pq is absent"
    );
    assert!(
        on.work < off.work,
        "pruning impossible partial saves work: on {}, off {}",
        on.work,
        off.work
    );
    assert_partials_match(&Morpher::new(g, usize::MAX), &["mtr", "mpqtr", "mptr"]);
}

#[test]
fn owed_partial_non_contiguous_infix_keeps_satisfiable_analysis() {
    // An infix inserts `x` between two copied parts, so partial material `pq` can be split as `pxq`.
    let infix = r#"<MorphologicalRule id="mrInfix" requiredPartsOfSpeech="p" outputPartOfSpeech="p"><Name>mrInfix</Name>
        <MorphologicalSubrules><MorphologicalSubrule><MorphologicalInput>
          <PhoneticSequence id="left"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="nc" /></OptionalSegmentSequence></PhoneticSequence>
          <PhoneticSequence id="right"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="nc" /></OptionalSegmentSequence></PhoneticSequence>
        </MorphologicalInput><MorphologicalOutput>
          <CopyFromInput index="left" /><InsertSegments><PhoneticShape>x</PhoneticShape></InsertSegments><CopyFromInput index="right" />
        </MorphologicalOutput></MorphologicalSubrule></MorphologicalSubrules>
      </MorphologicalRule>"#;
    let g = std::sync::Arc::new(owed_partial_grammar(infix, "mrInfix", &["mrP"]));
    let on = parse_words(&g, true, &["mpxqtr", "mtr"]);
    let off = parse_words(&g, false, &["mpxqtr", "mtr"]);
    assert_eq!(on.analyses, off.analyses);
    assert!(
        !on.analyses[0].is_empty(),
        "split partial material must not be falsely pruned"
    );
    assert!(on.analyses[1].is_empty());
    assert!(on.skipped > 0, "mtr still lacks both p and q");
    assert_partials_match(&Morpher::new(g, usize::MAX), &["mpxqtr", "mtr"]);
}

#[test]
fn owed_partial_across_strata_prunes_deep_stratum_when_missing() {
    // Stratum 0 (Deep) owns unrestricted partial `mrP0` (suffix `p`); Stratum 1 (Shallow) owns final template `tpl1` (suffix `s`) and ordinary `mrO1` (suffix `q`).
    let xml = format!(
        r#"<HermitCrabInput><Language><Name>TwoStrataOwed</Name>
      <PartsOfSpeech><PartOfSpeech id="a"><Name>a</Name></PartOfSpeech></PartsOfSpeech>
      <CharacterDefinitionTable id="t"><Name>T</Name><SegmentDefinitions>
        <SegmentDefinition id="cm"><Representations><Representation>m</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cp"><Representations><Representation>p</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cq"><Representations><Representation>q</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cs"><Representations><Representation>s</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions></CharacterDefinitionTable>
      <NaturalClasses><SegmentNaturalClass id="nc"><Name>Any</Name><Segment segment="cm" /><Segment segment="cp" /><Segment segment="cq" /><Segment segment="cs" /></SegmentNaturalClass></NaturalClasses>
      <Strata>
        <Stratum characterDefinitionTable="t" morphologicalRuleOrder="unordered" morphologicalRules="mrP0">
          <Name>Deep</Name><MorphologicalRuleDefinitions>{p0}</MorphologicalRuleDefinitions>
          <AffixTemplates />
          <LexicalEntries><LexicalEntry id="e" partOfSpeech="a"><MorphemeId>E</MorphemeId><Allomorphs><Allomorph id="x"><PhoneticShape>m</PhoneticShape></Allomorph></Allomorphs></LexicalEntry></LexicalEntries>
        </Stratum>
        <Stratum characterDefinitionTable="t" morphologicalRuleOrder="unordered" morphologicalRules="mrO1">
          <Name>Shallow</Name><MorphologicalRuleDefinitions>{t1}{o1}</MorphologicalRuleDefinitions>
          <AffixTemplates><AffixTemplate id="tpl1" final="true"><Name>Tpl1</Name><Slot morphologicalRules="mrT1" /></AffixTemplate></AffixTemplates>
        </Stratum>
      </Strata></Language></HermitCrabInput>"#,
        p0 = pos_rule("mrP0", "p", "", ""),
        t1 = pos_rule("mrT1", "s", "a", "a"),
        o1 = pos_rule("mrO1", "q", "a", "a"),
    );
    let mut g = pg_grammar::load(&xml).expect("two strata owed grammar loads");
    if let MorphRuleDef::AffixProcess(def) = &mut g.mrules[0] {
        def.partial_reason = Some(PartialMorphemeReason::InflectionalAffixWithoutTemplateSlot);
    }
    let g = std::sync::Arc::new(g);
    let words = ["msq", "mpsq"];
    let on = parse_words(&g, true, &words);
    let off = parse_words(&g, false, &words);
    assert_eq!(on.analyses, off.analyses);
    assert!(on.analyses[0].is_empty(), "msq lacks deep partial p");
    assert!(
        !on.analyses[1].is_empty(),
        "mpsq satisfies deep partial p across strata"
    );
    assert!(
        on.work < off.work,
        "deep stratum prunes owed impossible partial: on {}, off {}",
        on.work,
        off.work
    );
    assert_partials_match(&Morpher::new(g, usize::MAX), &words);
}

#[test]
fn owed_partial_shared_slot_preserves_non_final_template_outputs() {
    let xml = format!(
        r#"<HermitCrabInput><Language><Name>SharedSlotOwed</Name>
      <PartsOfSpeech><PartOfSpeech id="p"><Name>p</Name></PartOfSpeech></PartsOfSpeech>
      <CharacterDefinitionTable id="t"><Name>T</Name><SegmentDefinitions>
        <SegmentDefinition id="cm"><Representations><Representation>m</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cp"><Representations><Representation>p</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cr"><Representations><Representation>r</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="ct"><Representations><Representation>t</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions></CharacterDefinitionTable>
      <NaturalClasses><SegmentNaturalClass id="nc"><Name>Any</Name><Segment segment="cm" /><Segment segment="cp" /><Segment segment="cr" /><Segment segment="ct" /></SegmentNaturalClass></NaturalClasses>
      <Strata><Stratum characterDefinitionTable="t" morphologicalRuleOrder="unordered" morphologicalRules="mrO mrP">
        <Name>S</Name><MorphologicalRuleDefinitions>{}{}{}</MorphologicalRuleDefinitions>
        <AffixTemplates>
          <AffixTemplate id="tplF" final="true"><Name>TplF</Name><Slot morphologicalRules="mrT" /></AffixTemplate>
          <AffixTemplate id="tplN" final="false"><Name>TplN</Name><Slot morphologicalRules="mrT" /></AffixTemplate>
        </AffixTemplates>
        <LexicalEntries><LexicalEntry id="e" partOfSpeech="p"><MorphemeId>E</MorphemeId><Allomorphs><Allomorph id="a"><PhoneticShape>m</PhoneticShape></Allomorph></Allomorphs></LexicalEntry></LexicalEntries>
      </Stratum>
      <Stratum characterDefinitionTable="t" morphologicalRuleOrder="unordered" morphologicalRules="">
        <Name>Outer</Name><MorphologicalRuleDefinitions /><AffixTemplates /><LexicalEntries />
      </Stratum></Strata></Language></HermitCrabInput>"#,
        rule("mrT", "t"),
        rule("mrO", "r"),
        rule("mrP", "p"),
    );
    let mut g = pg_grammar::load(&xml).expect("shared slot grammar loads");
    if let MorphRuleDef::AffixProcess(def) = &mut g.mrules[2] {
        def.partial_reason = Some(PartialMorphemeReason::InflectionalAffixWithoutTemplateSlot);
    }
    let cache = pg_rules::cache::RuleCache::build(&g);
    let budget = pg_rules::stratum::WordBudget::new(usize::MAX);
    let values = pg_rules::shared_values::SharedValues::default();
    let policy = pg_rules::stratum::FinalTemplateAnalysisPolicy {
        owe_partial: true,
        ..Default::default()
    };
    let table = g.strata[0].table;
    let shape = pg_grammar_model::segment::segment(&g.char_tables[table.0 as usize], "mppt")
        .expect("segment shape builds");
    let mut input = pg_rules::word::Word::new(shape, StratumId(0));
    input.syn_fs = g.fs_interner.get(g.entries[0].syn_fs).clone();
    input.flags.final_template_state = pg_rules::word::FinalTemplateState::NonTemplate;
    let res = pg_rules::stratum::analyze_last_stratum(
        &g,
        StratumId(0),
        input,
        &pg_rules::stratum::AnalyzerConfig::default(),
        None,
        None,
        Some(&cache),
        &budget,
        &values,
        None,
        policy,
        None,
        &pg_rules::trace::NoopSink,
        pg_rules::trace::TraceHandle::DUMMY,
        None,
    );
    let seed_shape = res.words.word(0).shape.clone();
    let owing = res
        .words
        .words()
        .filter(|w| w.flags.needs_partial())
        .count();
    let non_owing = res
        .words
        .words()
        .filter(|w| !w.flags.needs_partial() && w.shape != seed_shape)
        .count();
    assert!(
        owing > 0,
        "final template sharing the slot marks owing output"
    );
    assert!(
        non_owing > 0,
        "non-final template sharing the slot keeps non-owing output"
    );
}

#[test]
fn owed_partial_clitic_only_still_prunes_final_templates() {
    let mut g = owed_partial_grammar("", "", &["mrP"]);
    if let MorphRuleDef::AffixProcess(def) = &mut g.mrules[2] {
        def.is_clitic_rule = Some(true);
    }
    let g = std::sync::Arc::new(g);
    let on = parse_words(&g, true, &["mtr", "mpqtr"]);
    let off = parse_words(&g, false, &["mtr", "mpqtr"]);
    assert_eq!(on.analyses, off.analyses);
    assert!(
        on.skipped > 0,
        "a clitic-only partial rule never pays final-template debt"
    );
}

#[test]
fn owed_partial_linear_order_prunes_dead_final_templates() {
    // Deep stratum is Linear and owns partial `mrP0` (suffix `p`); Shallow owns final template `tpl1` (`s`) and ordinary `mrO1` (`q`).
    let xml = format!(
        r#"<HermitCrabInput><Language><Name>TwoStrataLinearOwed</Name>
      <PartsOfSpeech><PartOfSpeech id="a"><Name>a</Name></PartOfSpeech></PartsOfSpeech>
      <CharacterDefinitionTable id="t"><Name>T</Name><SegmentDefinitions>
        <SegmentDefinition id="cm"><Representations><Representation>m</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cp"><Representations><Representation>p</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cq"><Representations><Representation>q</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cs"><Representations><Representation>s</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions></CharacterDefinitionTable>
      <NaturalClasses><SegmentNaturalClass id="nc"><Name>Any</Name><Segment segment="cm" /><Segment segment="cp" /><Segment segment="cq" /><Segment segment="cs" /></SegmentNaturalClass></NaturalClasses>
      <Strata>
        <Stratum characterDefinitionTable="t" morphologicalRuleOrder="linear" morphologicalRules="mrP0">
          <Name>Deep</Name><MorphologicalRuleDefinitions>{p0}</MorphologicalRuleDefinitions>
          <AffixTemplates />
          <LexicalEntries><LexicalEntry id="e" partOfSpeech="a"><MorphemeId>E</MorphemeId><Allomorphs><Allomorph id="x"><PhoneticShape>m</PhoneticShape></Allomorph></Allomorphs></LexicalEntry></LexicalEntries>
        </Stratum>
        <Stratum characterDefinitionTable="t" morphologicalRuleOrder="unordered" morphologicalRules="mrO1">
          <Name>Shallow</Name><MorphologicalRuleDefinitions>{t1}{o1}</MorphologicalRuleDefinitions>
          <AffixTemplates><AffixTemplate id="tpl1" final="true"><Name>Tpl1</Name><Slot morphologicalRules="mrT1" /></AffixTemplate></AffixTemplates>
        </Stratum>
      </Strata></Language></HermitCrabInput>"#,
        p0 = pos_rule("mrP0", "p", "", ""),
        t1 = pos_rule("mrT1", "s", "a", "a"),
        o1 = pos_rule("mrO1", "q", "a", "a"),
    );
    let mut g = pg_grammar::load(&xml).expect("linear owed grammar loads");
    if let MorphRuleDef::AffixProcess(def) = &mut g.mrules[0] {
        def.partial_reason = Some(PartialMorphemeReason::InflectionalAffixWithoutTemplateSlot);
    }
    let g = std::sync::Arc::new(g);
    let words = ["msq", "mpsq"];
    let on = parse_words(&g, true, &words);
    let off = parse_words(&g, false, &words);
    assert_eq!(on.analyses, off.analyses);
    assert!(on.analyses[0].is_empty());
    assert!(!on.analyses[1].is_empty());
    assert!(
        on.work < off.work,
        "linear deep stratum prunes owed impossible partial: on {}, off {}",
        on.work,
        off.work
    );
    assert_partials_match(&Morpher::new(g, usize::MAX), &words);
}

#[test]
fn owed_partial_featured_grammar_unifies_by_features_not_identity() {
    // In a featured grammar, `q` shares `p`'s feature bundle (`fLab=+`), so `mqtr` satisfies partial `InsertSegments(p)` while `mxtr` (`fLab=-`) does not.
    let xml = format!(
        r#"<HermitCrabInput><Language><Name>FeaturedOwedPartial</Name>
      <PartsOfSpeech><PartOfSpeech id="pos"><Name>p</Name></PartOfSpeech></PartsOfSpeech>
      <PhonologicalFeatureSystem><SymbolicFeature id="fLab"><Name>lab</Name><Symbols><Symbol id="fLabP">+</Symbol><Symbol id="fLabM">-</Symbol></Symbols></SymbolicFeature></PhonologicalFeatureSystem>
      <CharacterDefinitionTable id="t"><Name>T</Name><SegmentDefinitions>
        <SegmentDefinition id="cm"><Representations><Representation>m</Representation></Representations><FeatureValue feature="fLab" symbolValues="fLabM" /></SegmentDefinition>
        <SegmentDefinition id="cp"><Representations><Representation>p</Representation></Representations><FeatureValue feature="fLab" symbolValues="fLabP" /></SegmentDefinition>
        <SegmentDefinition id="cq"><Representations><Representation>q</Representation></Representations><FeatureValue feature="fLab" symbolValues="fLabP" /></SegmentDefinition>
        <SegmentDefinition id="cr"><Representations><Representation>r</Representation></Representations><FeatureValue feature="fLab" symbolValues="fLabM" /></SegmentDefinition>
        <SegmentDefinition id="ct"><Representations><Representation>t</Representation></Representations><FeatureValue feature="fLab" symbolValues="fLabM" /></SegmentDefinition>
        <SegmentDefinition id="cx"><Representations><Representation>x</Representation></Representations><FeatureValue feature="fLab" symbolValues="fLabM" /></SegmentDefinition>
      </SegmentDefinitions></CharacterDefinitionTable>
      <NaturalClasses><FeatureNaturalClass id="nc"><Name>Any</Name></FeatureNaturalClass></NaturalClasses>
      <Strata><Stratum characterDefinitionTable="t" morphologicalRuleOrder="unordered" morphologicalRules="mrO mrP">
        <Name>S</Name><MorphologicalRuleDefinitions>{t_rule}{o_rule}{p_rule}</MorphologicalRuleDefinitions>
        <AffixTemplates><AffixTemplate id="tpl" final="true"><Name>Tpl</Name><Slot morphologicalRules="mrT" /></AffixTemplate></AffixTemplates>
        <LexicalEntries><LexicalEntry id="e" partOfSpeech="pos"><MorphemeId>E</MorphemeId><Allomorphs><Allomorph id="a"><PhoneticShape>m</PhoneticShape></Allomorph></Allomorphs></LexicalEntry></LexicalEntries>
      </Stratum></Strata></Language></HermitCrabInput>"#,
        t_rule = pos_rule("mrT", "t", "pos", "pos"),
        o_rule = pos_rule("mrO", "r", "pos", "pos"),
        p_rule = pos_rule("mrP", "p", "pos", "pos"),
    );
    let mut g = pg_grammar::load(&xml).expect("featured owed partial grammar loads");
    if let MorphRuleDef::AffixProcess(def) = &mut g.mrules[2] {
        def.partial_reason = Some(PartialMorphemeReason::InflectionalAffixWithoutTemplateSlot);
    }
    let lookahead = pg_rules::partial_lookahead::PartialRuleLookAhead::build(&g);
    assert!(
        !g.phon_features.is_empty(),
        "test grammar must be featured so identity lanes are omitted"
    );
    let table = &g.char_tables[g.strata[0].table.0 as usize];
    let feat_width = pg_grammar_model::membership::width(&g.phon_features) as u32;
    let with_lanes = |word: &str| {
        let bare = pg_grammar_model::segment::segment(table, word).expect("segment");
        let mut sb = pg_shape::ShapeBuilder::with_features(feat_width);
        for (_, kind, cd, _) in bare.interior() {
            assert_eq!(kind, pg_shape::NodeKind::Segment);
            sb.push_segment_with_lanes(
                cd,
                &table
                    .get(pg_grammar_model::chardef::CharDefId(cd))
                    .matching_lanes(),
            );
        }
        sb.finish()
    };
    let mqtr = with_lanes("mqtr");
    let mxtr = with_lanes("mxtr");
    assert!(
        lookahead.may_unapply(&g, StratumId(0), &mqtr),
        "unifying alternate segment q must satisfy featured InsertSegments(p)"
    );
    assert!(
        !lookahead.may_unapply(&g, StratumId(0), &mxtr),
        "disjoint feature segment x must not satisfy InsertSegments(p)"
    );
    let g = std::sync::Arc::new(g);
    let on = parse_words(&g, true, &["mqtr", "mxtr"]);
    let off = parse_words(&g, false, &["mqtr", "mxtr"]);
    assert_eq!(on.analyses, off.analyses);
    assert!(!on.analyses[0].is_empty(), "mqtr must remain parseable");
    assert!(on.analyses[1].is_empty());
    assert!(on.skipped > 0, "mxtr is still pruned");
    assert_partials_match(&Morpher::new(g, usize::MAX), &["mqtr", "mxtr"]);
}
