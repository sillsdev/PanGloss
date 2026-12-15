//! Phonetic confusion pairs derived from a compiled grammar (#1186).

use pg_rules::phonetic_pairs::{
    derive_phonetic_pairs, PairSource, PhoneticPairs, SkipReason, SkippedRule,
};

/// A grammar with the given segments (id, representations), singleton segment classes `nc<id>`, and rules.
pub(crate) fn grammar_xml(
    segments: &[(&str, &[&str])],
    classes: &str,
    rules: &str,
    rule_ids: &str,
) -> String {
    let defs: String = segments
        .iter()
        .map(|(id, reps)| {
            let reps: String = reps
                .iter()
                .map(|r| format!("<Representation>{r}</Representation>"))
                .collect();
            format!(
                "<SegmentDefinition id=\"{id}\"><Representations>{reps}</Representations></SegmentDefinition>"
            )
        })
        .collect();
    let singles: String = segments
        .iter()
        .map(|(id, _)| {
            format!("<SegmentNaturalClass id=\"nc{id}\"><Name>{id}</Name><Segment segment=\"{id}\" /></SegmentNaturalClass>")
        })
        .collect();
    format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<!DOCTYPE HermitCrabInput SYSTEM "HermitCrabInput.dtd">
<HermitCrabInput><Language><Name>T</Name>
<PartsOfSpeech><PartOfSpeech id="posN"><Name>n</Name></PartOfSpeech></PartsOfSpeech>
<CharacterDefinitionTable id="t1"><Name>Main</Name>
<SegmentDefinitions>{defs}</SegmentDefinitions>
<BoundaryDefinitions><BoundaryDefinition id="bPlus"><Representations><Representation>+</Representation></Representations></BoundaryDefinition></BoundaryDefinitions>
</CharacterDefinitionTable>
<NaturalClasses>{singles}{classes}</NaturalClasses>
<PhonologicalRuleDefinitions>{rules}</PhonologicalRuleDefinitions>
<Strata><Stratum characterDefinitionTable="t1" phonologicalRules="{rule_ids}"><Name>Main</Name></Stratum></Strata>
</Language></HermitCrabInput>"#
    )
}

pub(crate) fn seg(id: &str) -> String {
    format!("<Segment segment=\"{id}\" />")
}

pub(crate) fn ctx(class: &str) -> String {
    format!("<SimpleContext naturalClass=\"{class}\" />")
}

/// One rule with one subrule: `input` and `output` sequence bodies, optional left and right environment bodies.
pub(crate) fn rule(
    id: &str,
    input: &str,
    output: &str,
    left: Option<&str>,
    right: Option<&str>,
) -> String {
    let env = |tag: &str, body: Option<&str>| {
        body.map(|b| {
            format!("<{tag}><PhoneticTemplate><PhoneticSequence>{b}</PhoneticSequence></PhoneticTemplate></{tag}>")
        })
        .unwrap_or_default()
    };
    let environment = match (left, right) {
        (None, None) => String::new(),
        _ => format!(
            "<Environment>{}{}</Environment>",
            env("LeftEnvironment", left),
            env("RightEnvironment", right)
        ),
    };
    format!(
        "<PhonologicalRule id=\"{id}\"><Name>{id}</Name><PhoneticInput><PhoneticSequence>{input}</PhoneticSequence></PhoneticInput><PhonologicalSubrules><PhonologicalSubrule><PhoneticOutput><PhoneticSequence>{output}</PhoneticSequence></PhoneticOutput>{environment}</PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>"
    )
}

fn derive(xml: &str) -> PhoneticPairs {
    let grammar = pg_grammar::load(xml).expect("fixture grammar loads");
    derive_phonetic_pairs(&grammar)
}

fn pairs_of(p: &PhoneticPairs, source: PairSource) -> Vec<(String, String, bool)> {
    p.pairs
        .iter()
        .filter(|x| x.source == source)
        .map(|x| (x.from.clone(), x.to.clone(), x.bidirectional))
        .collect()
}

fn skipped<'a>(p: &'a PhoneticPairs, rule: &str) -> &'a SkippedRule {
    p.skipped
        .iter()
        .find(|s| s.rule == rule)
        .unwrap_or_else(|| panic!("{rule} not skipped: {:?}", p.skipped))
}

pub(crate) const LETTERS: &[(&str, &[&str])] = &[
    ("cN", &["n"]),
    ("cM", &["m"]),
    ("cW", &["w"]),
    ("cB", &["b"]),
    ("cH", &["h"]),
    ("cK", &["k"]),
    ("cP", &["p"]),
    ("cE", &["e", "E"]),
    ("cI", &["i", "I"]),
];

#[test]
fn a_one_to_one_rule_gives_a_pair_in_both_directions_once() {
    let rules = [
        rule("n-to-m", &seg("cN"), &seg("cM"), None, None),
        rule(
            "n-to-m-again",
            &seg("cN"),
            &seg("cM"),
            None,
            Some(&seg("cK")),
        ),
        rule("w-to-b", &seg("cW"), &seg("cB"), None, None),
    ]
    .concat();
    let p = derive(&grammar_xml(
        LETTERS,
        "",
        &rules,
        "n-to-m n-to-m-again w-to-b",
    ));
    assert_eq!(
        pairs_of(&p, PairSource::Rule),
        vec![
            ("n".into(), "m".into(), true),
            ("w".into(), "b".into(), true)
        ],
        "skipped {:?}",
        p.skipped
    );
    assert_eq!(p.pairs[0].rule.as_deref(), Some("n-to-m"));
    assert!(p.skipped.is_empty(), "{:?}", p.skipped);
}

#[test]
fn case_variants_of_a_phoneme_are_one_letter_and_join_no_pair() {
    let rules = rule("e-to-i", &seg("cE"), &seg("cI"), None, None);
    let p = derive(&grammar_xml(LETTERS, "", &rules, "e-to-i"));
    assert_eq!(
        pairs_of(&p, PairSource::Rule),
        vec![("e".into(), "i".into(), true)]
    );
}

#[test]
fn a_deleted_letter_is_a_deletion_only_pair() {
    let rules = rule("h-loss", &seg("cH"), "", None, None);
    let p = derive(&grammar_xml(LETTERS, "", &rules, "h-loss"));
    assert_eq!(
        pairs_of(&p, PairSource::RuleDeletion),
        vec![("h".into(), "".into(), false)]
    );
}

#[test]
fn a_letter_dropped_after_itself_and_a_letter_doubled_are_geminate_pairs() {
    let rules = [
        rule("k-drops", &seg("cK"), "", Some(&seg("cK")), None),
        rule(
            "p-doubles",
            &seg("cP"),
            &format!("{}{}", seg("cP"), seg("cP")),
            None,
            None,
        ),
        rule(
            "n-collapses",
            &format!("{}{}", seg("cN"), seg("cN")),
            &seg("cN"),
            None,
            None,
        ),
    ]
    .concat();
    let p = derive(&grammar_xml(
        LETTERS,
        "",
        &rules,
        "k-drops p-doubles n-collapses",
    ));
    assert_eq!(
        pairs_of(&p, PairSource::Geminate),
        vec![
            ("kk".into(), "k".into(), true),
            ("pp".into(), "p".into(), true),
            ("nn".into(), "n".into(), true)
        ]
    );
    assert!(pairs_of(&p, PairSource::RuleDeletion).is_empty());
}

#[test]
fn a_multigraph_pairs_with_its_prefix_and_suffix_codes_of_other_phonemes_only() {
    let segs: &[(&str, &[&str])] = &[
        ("cS", &["s"]),
        ("cH", &["h"]),
        ("cSh", &["sh", "Sh"]),
        ("cT", &["t"]),
        ("cTh", &["th"]),
    ];
    let p = derive(&grammar_xml(segs, "", "", ""));
    let mut got = pairs_of(&p, PairSource::Multigraph);
    got.sort();
    assert_eq!(
        got,
        vec![
            ("sh".into(), "h".into(), true),
            ("sh".into(), "s".into(), true),
            ("th".into(), "h".into(), true),
            ("th".into(), "t".into(), true),
        ]
    );
    assert!(p.pairs.iter().all(|x| x.rule.is_none()));
}

#[test]
fn rules_that_give_no_pair_are_listed_with_a_reason() {
    let class = "<SegmentNaturalClass id=\"ncPK\"><Name>pk</Name><Segment segment=\"cP\" /><Segment segment=\"cK\" /></SegmentNaturalClass>";
    let rules = [
        rule("class-input", &ctx("ncPK"), &seg("cB"), None, None),
        rule("insert-no-double", "", &seg("cH"), None, None),
        rule("boundary-input", &seg("bPlus"), &seg("cB"), None, None),
    ]
    .concat();
    let p = derive(&grammar_xml(
        LETTERS,
        class,
        &rules,
        "class-input insert-no-double boundary-input",
    ));
    assert!(p.is_empty(), "{:?}", p.pairs);
    assert_eq!(
        skipped(&p, "class-input").reason,
        SkipReason::ClassOfMany {
            side: "input",
            members: 2
        }
    );
    assert_eq!(
        skipped(&p, "insert-no-double").reason,
        SkipReason::UnsupportedShape {
            input: 0,
            output: 1
        }
    );
    assert_eq!(skipped(&p, "boundary-input").reason, SkipReason::Boundary);
}

#[test]
fn a_trigger_code_gives_no_pair() {
    let segs: &[(&str, &[&str])] = &[("cA", &["a"]), ("cX", &["\u{2e3}"]), ("cD", &["7"])];
    let rules = [
        rule("trigger-loss", &seg("cX"), "", None, None),
        rule("digit-loss", &seg("cD"), "", None, None),
    ]
    .concat();
    let p = derive(&grammar_xml(segs, "", &rules, "trigger-loss digit-loss"));
    assert!(p.is_empty());
    assert_eq!(
        skipped(&p, "trigger-loss").reason,
        SkipReason::ModifierLetterOnly
    );
    assert_eq!(skipped(&p, "digit-loss").reason, SkipReason::NoLetterCode);
}

/// One rule, input `n`, with two subrules: output `m`, then output a two-member class.
fn two_subrule_rule(id: &str) -> String {
    let sub = |out: &str| {
        format!("<PhonologicalSubrule><PhoneticOutput><PhoneticSequence>{out}</PhoneticSequence></PhoneticOutput></PhonologicalSubrule>")
    };
    format!(
        "<PhonologicalRule id=\"{id}\"><Name>{id}</Name><PhoneticInput><PhoneticSequence>{}</PhoneticSequence></PhoneticInput><PhonologicalSubrules>{}{}</PhonologicalSubrules></PhonologicalRule>",
        seg("cN"),
        sub(&seg("cM")),
        sub(&ctx("ncPK")),
    )
}

#[test]
fn a_skipped_subrule_is_listed_even_when_a_sibling_subrule_gives_a_pair() {
    let class = "<SegmentNaturalClass id=\"ncPK\"><Name>pk</Name><Segment segment=\"cP\" /><Segment segment=\"cK\" /></SegmentNaturalClass>";
    let rules = two_subrule_rule("two");
    let p = derive(&grammar_xml(LETTERS, class, &rules, "two"));
    assert_eq!(
        pairs_of(&p, PairSource::Rule),
        vec![("n".into(), "m".into(), true)]
    );
    assert_eq!(p.skipped.len(), 1, "{:?}", p.skipped);
    assert_eq!(p.skipped[0].subrule, Some(1));
    assert_eq!(
        p.skipped[0].reason,
        SkipReason::ClassOfMany {
            side: "output",
            members: 2
        }
    );
}

#[test]
fn codes_are_nfd_whatever_form_the_grammar_was_authored_in() {
    let segs: &[(&str, &[&str])] = &[("cE", &["\u{e9}", "\u{c9}"]), ("cI", &["i"])];
    let rules = rule("e-to-i", &seg("cE"), &seg("cI"), None, None);
    let p = derive(&grammar_xml(segs, "", &rules, "e-to-i"));
    assert_eq!(
        pairs_of(&p, PairSource::Rule),
        vec![("e\u{301}".into(), "i".into(), true)]
    );
}

#[test]
fn a_combining_mark_or_virama_code_is_a_letter() {
    let segs: &[(&str, &[&str])] = &[
        ("cU", &["\u{bc1}"]),
        ("cV", &["\u{bcd}"]),
        ("cA", &["a"]),
        ("cX", &["x"]),
    ];
    let rules = [
        rule("u-to-virama", &seg("cU"), &seg("cV"), None, None),
        rule("a-to-x", &seg("cA"), &seg("cX"), None, None),
    ]
    .concat();
    let p = derive(&grammar_xml(segs, "", &rules, "u-to-virama a-to-x"));
    assert_eq!(
        pairs_of(&p, PairSource::Rule),
        vec![
            ("\u{bc1}".into(), "\u{bcd}".into(), true),
            ("a".into(), "x".into(), true)
        ]
    );
}

#[test]
fn a_three_cluster_multigraph_pairs_with_each_shorter_prefix_and_suffix() {
    let segs: &[(&str, &[&str])] = &[
        ("cD", &["d"]),
        ("cDz", &["dz"]),
        ("cDzh", &["dzh"]),
        ("cZh", &["zh"]),
        ("cH", &["h"]),
    ];
    let p = derive(&grammar_xml(segs, "", "", ""));
    let mut got: Vec<(String, String)> = pairs_of(&p, PairSource::Multigraph)
        .into_iter()
        .map(|(a, b, _)| (a, b))
        .collect();
    got.sort();
    let want: Vec<(String, String)> = [
        ("dz", "d"),
        ("dzh", "d"),
        ("dzh", "dz"),
        ("dzh", "h"),
        ("dzh", "zh"),
        ("zh", "h"),
    ]
    .iter()
    .map(|(a, b)| (a.to_string(), b.to_string()))
    .collect();
    assert_eq!(got, want);
}

#[test]
fn separate_upper_and_lower_case_phonemes_give_no_pair() {
    let segs: &[(&str, &[&str])] = &[("cL", &["i"]), ("cU", &["I"])];
    let rules = rule("case-only", &seg("cU"), &seg("cL"), None, None);
    let p = derive(&grammar_xml(segs, "", &rules, "case-only"));
    assert!(p.is_empty());
    assert_eq!(skipped(&p, "case-only").reason, SkipReason::CaseOnly);
}

#[test]
fn a_rule_on_no_stratum_is_skipped() {
    let rules = rule("orphan", &seg("cN"), &seg("cM"), None, None);
    let p = derive(&grammar_xml(LETTERS, "", &rules, ""));
    assert!(p.is_empty());
    assert_eq!(skipped(&p, "orphan").reason, SkipReason::NoStratum);
}

#[test]
fn an_optional_segment_in_the_input_is_an_unlistable_node() {
    let optional = format!(
        "<OptionalSegmentSequence min=\"0\" max=\"1\">{}</OptionalSegmentSequence>",
        seg("cN")
    );
    let rules = rule("optional-input", &optional, &seg("cM"), None, None);
    let p = derive(&grammar_xml(LETTERS, "", &rules, "optional-input"));
    assert_eq!(
        skipped(&p, "optional-input").reason,
        SkipReason::UnlistableNode { side: "input" }
    );
}

#[test]
fn a_metathesis_rule_is_skipped() {
    let classes = "<SegmentNaturalClass id=\"ncPK\"><Name>pk</Name><Segment segment=\"cP\" /><Segment segment=\"cK\" /></SegmentNaturalClass><SegmentNaturalClass id=\"ncNM\"><Name>nm</Name><Segment segment=\"cN\" /><Segment segment=\"cM\" /></SegmentNaturalClass>";
    let rules = "<MetathesisRule id=\"swap\" leftSwitch=\"s2\" rightSwitch=\"s1\"><Name>swap</Name><StructuralDescription><PhoneticTemplate><PhoneticSequence><SimpleContext id=\"s1\" naturalClass=\"ncPK\" /><SimpleContext id=\"s2\" naturalClass=\"ncNM\" /></PhoneticSequence></PhoneticTemplate></StructuralDescription></MetathesisRule>";
    let p = derive(&grammar_xml(LETTERS, classes, rules, "swap"));
    assert_eq!(skipped(&p, "swap").reason, SkipReason::Metathesis);
}

/// Two tables, one stratum each; a rule on the second stratum names an id the second table does not have.
#[test]
fn an_id_outside_the_stratums_table_is_skipped_and_each_table_keeps_its_own_pairs() {
    let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<!DOCTYPE HermitCrabInput SYSTEM "HermitCrabInput.dtd">
<HermitCrabInput><Language><Name>T</Name>
<PartsOfSpeech><PartOfSpeech id="posN"><Name>n</Name></PartOfSpeech></PartsOfSpeech>
<CharacterDefinitionTable id="t1"><Name>One</Name><SegmentDefinitions>
<SegmentDefinition id="a1"><Representations><Representation>n</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="a2"><Representations><Representation>m</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="a3"><Representations><Representation>sh</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="a4"><Representations><Representation>s</Representation></Representations></SegmentDefinition>
</SegmentDefinitions></CharacterDefinitionTable>
<CharacterDefinitionTable id="t2"><Name>Two</Name><SegmentDefinitions>
<SegmentDefinition id="b1"><Representations><Representation>x</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="b2"><Representations><Representation>y</Representation></Representations></SegmentDefinition>
</SegmentDefinitions></CharacterDefinitionTable>
<PhonologicalRuleDefinitions>
<PhonologicalRule id="one"><Name>one</Name><PhoneticInput><PhoneticSequence><Segment segment="a1" /></PhoneticSequence></PhoneticInput><PhonologicalSubrules><PhonologicalSubrule><PhoneticOutput><PhoneticSequence><Segment segment="a2" /></PhoneticSequence></PhoneticOutput></PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>
<PhonologicalRule id="two"><Name>two</Name><PhoneticInput><PhoneticSequence><Segment segment="b1" /></PhoneticSequence></PhoneticInput><PhonologicalSubrules><PhonologicalSubrule><PhoneticOutput><PhoneticSequence><Segment segment="b2" /></PhoneticSequence></PhoneticOutput></PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>
<PhonologicalRule id="shared"><Name>shared</Name><PhoneticInput><PhoneticSequence><Segment segment="a3" /></PhoneticSequence></PhoneticInput><PhonologicalSubrules><PhonologicalSubrule><PhoneticOutput><PhoneticSequence><Segment segment="a4" /></PhoneticSequence></PhoneticOutput></PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>
</PhonologicalRuleDefinitions>
<Strata>
<Stratum characterDefinitionTable="t1" phonologicalRules="one shared"><Name>S1</Name></Stratum>
<Stratum characterDefinitionTable="t2" phonologicalRules="two shared"><Name>S2</Name></Stratum>
</Strata>
</Language></HermitCrabInput>"#;
    let p = derive(xml);
    let rules: Vec<(usize, String, String)> = p
        .pairs
        .iter()
        .filter(|x| x.source == PairSource::Rule)
        .map(|x| (x.table, x.from.clone(), x.to.clone()))
        .collect();
    assert!(rules.contains(&(0, "n".into(), "m".into())), "{rules:?}");
    assert!(rules.contains(&(1, "x".into(), "y".into())), "{rules:?}");
    assert!(rules.contains(&(0, "sh".into(), "s".into())), "{rules:?}");
    let shared = skipped(&p, "shared");
    assert_eq!(shared.reason, SkipReason::IdOutsideTable);
    assert_eq!(p.skipped.iter().filter(|s| s.rule == "shared").count(), 1);
}

#[test]
fn a_grammar_with_no_pairs_loads_and_reports_zero() {
    let p = derive(&grammar_xml(LETTERS, "", "", ""));
    assert!(p.is_empty());
    assert!(p.skipped.is_empty());
    for source in PairSource::ALL {
        assert_eq!(p.count(source), 0);
    }
}

#[test]
fn two_loads_of_one_grammar_give_the_same_list() {
    let rules = [
        rule("n-to-m", &seg("cN"), &seg("cM"), None, None),
        rule("h-loss", &seg("cH"), "", None, None),
        rule("k-drops", &seg("cK"), "", Some(&seg("cK")), None),
    ]
    .concat();
    let xml = grammar_xml(LETTERS, "", &rules, "n-to-m h-loss k-drops");
    assert_eq!(derive(&xml), derive(&xml));
}

/// Counts per source on the lane grammars, read in place. `PANGLOSS_PHONETIC_GRAMMARS=name=path,...` with names tam, swh, sme, ejg.
#[test]
#[ignore = "reads local grammars; runner: PANGLOSS_PHONETIC_GRAMMARS=tam=<fwdata>,swh=<fwdata>,sme=<fwdata> rust/tools/pg.ps1 -Mode test -Package pg-rules -TestTarget rules -Filter lane_grammars --run-ignored all"]
fn lane_grammars_give_the_researched_counts() {
    // rule, geminate, ruleDeletion, multigraph
    let expected = |name: &str| -> [usize; 4] {
        match name {
            "tam" => [10, 0, 3, 0],
            "swh" => [5, 0, 1, 15],
            "sme" => [7, 19, 4, 0],
            "ejg" => [0, 0, 0, 10],
            other => panic!("no expected counts for {other}"),
        }
    };
    let spec = std::env::var("PANGLOSS_PHONETIC_GRAMMARS").expect("PANGLOSS_PHONETIC_GRAMMARS");
    for item in spec.split(',') {
        let (name, path) = item.split_once('=').expect("name=path");
        let (snapshot, _) = pg_fwdata::import_file(std::path::Path::new(path)).expect("import");
        let (grammar, _) =
            pg_grammar::compile::test_support::compile_grammar(&snapshot).expect("compile");
        let first = derive_phonetic_pairs(&grammar);
        assert_eq!(first, derive_phonetic_pairs(&grammar), "{name} is stable");
        let got = PairSource::ALL.map(|s| first.count(s));
        let mut reasons: std::collections::BTreeMap<&str, usize> = Default::default();
        for s in &first.skipped {
            *reasons.entry(s.reason.code()).or_default() += 1;
        }
        let nested = first
            .pairs
            .iter()
            .filter(|p| p.source == PairSource::Multigraph && p.to.chars().count() > 1)
            .count();
        // Counts only, never forms: the grammars may be private.
        let multi: Vec<_> = first
            .pairs
            .iter()
            .filter(|p| p.source == PairSource::Multigraph)
            .collect();
        let mut per_code: std::collections::BTreeMap<&str, usize> = Default::default();
        for p in &multi {
            *per_code.entry(p.from.as_str()).or_default() += 1;
        }
        let prefix_only = multi
            .iter()
            .filter(|p| p.from.starts_with(&p.to) && !p.from.ends_with(&p.to))
            .count();
        let suffix_only = multi
            .iter()
            .filter(|p| p.from.ends_with(&p.to) && !p.from.starts_with(&p.to))
            .count();
        let both = multi
            .iter()
            .filter(|p| p.from.ends_with(&p.to) && p.from.starts_with(&p.to))
            .count();
        let codes_with = |n: usize| per_code.values().filter(|c| **c == n).count();
        let used: std::collections::BTreeSet<usize> =
            grammar.strata.iter().map(|s| s.table.0 as usize).collect();
        let provisional: usize = grammar
            .char_tables
            .iter()
            .map(|t| t.iter().filter(|(_, d)| d.is_provisional()).count())
            .sum();
        eprintln!(
            "{name}: tables {} used by strata {} provisional phonemes {provisional}; pairs {got:?} skipped {reasons:?} multigraph-to-multigraph {nested}; multigraph codes {} with 1 pair {} with 2 pairs {} with more {}; prefix-only {prefix_only} suffix-only {suffix_only} both {both}",
            grammar.char_tables.len(),
            used.len(),
            per_code.len(),
            codes_with(1),
            codes_with(2),
            per_code.values().filter(|c| **c > 2).count()
        );
        assert_eq!(
            got,
            expected(name),
            "{name}: rule, geminate, ruleDeletion, multigraph"
        );
    }
}

/// One binary feature; `n` and `m` carry it, `x` carries no feature values.
fn featured_xml(rules: &str, rule_ids: &str) -> String {
    let seg = |id: &str, rep: &str, v: &str| {
        let values = if v.is_empty() {
            String::new()
        } else {
            format!("<FeatureValue feature=\"f0\" symbolValues=\"f0{v}\" />")
        };
        format!("<SegmentDefinition id=\"{id}\"><Representations><Representation>{rep}</Representation></Representations>{values}</SegmentDefinition>")
    };
    format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?><HermitCrabInput><Language><Name>f</Name><PartsOfSpeech><PartOfSpeech id=\"posV\"><Name>v</Name></PartOfSpeech></PartsOfSpeech><PhonologicalFeatureSystem><SymbolicFeature id=\"f0\"><Name>f0</Name><Symbols><Symbol id=\"f0P\">+</Symbol><Symbol id=\"f0M\">-</Symbol></Symbols></SymbolicFeature></PhonologicalFeatureSystem><CharacterDefinitionTable id=\"t1\"><Name>t1</Name><SegmentDefinitions>{}{}{}</SegmentDefinitions></CharacterDefinitionTable><PhonologicalRuleDefinitions>{rules}</PhonologicalRuleDefinitions><Strata><Stratum id=\"s1\" characterDefinitionTable=\"t1\" phonologicalRules=\"{rule_ids}\"><Name>S</Name></Stratum></Strata></Language></HermitCrabInput>",
        seg("cN", "n", "P"),
        seg("cM", "m", "M"),
        seg("cX", "x", ""),
    )
}

#[test]
fn on_a_featured_grammar_a_segment_that_spells_more_than_one_letter_is_a_feature_change() {
    let rules = [
        rule("exact", &seg("cN"), &seg("cM"), None, None),
        rule("sparse-input", &seg("cX"), &seg("cM"), None, None),
        rule("sparse-output", &seg("cN"), &seg("cX"), None, None),
    ]
    .concat();
    let p = derive(&featured_xml(&rules, "exact sparse-input sparse-output"));
    // The engine matches a segment on a feature-bearing table by feature unifiability, so no segment names one letter.
    assert!(pairs_of(&p, PairSource::Rule).is_empty());
    assert_eq!(skipped(&p, "exact").reason, SkipReason::FeatureChange);
    assert_eq!(
        skipped(&p, "sparse-input").reason,
        SkipReason::FeatureChange
    );
    assert_eq!(
        skipped(&p, "sparse-output").reason,
        SkipReason::FeatureChange
    );
}

#[test]
fn a_provisional_letter_pairs_with_nothing() {
    let segs: &[(&str, &[&str])] = &[
        ("cS", &["s"]),
        ("cH", &["h"]),
        ("cSh", &["sh"]),
        ("cN", &["n"]),
    ];
    let xml = grammar_xml(segs, "", "", "");
    let plain = derive(&xml);
    assert_eq!(pairs_of(&plain, PairSource::Multigraph).len(), 2);
    for provisional in ["h", "s", "sh"] {
        let mut grammar = pg_grammar::load(&xml).expect("fixture grammar loads");
        let id = grammar.char_tables[0]
            .lookup_nfd(provisional)
            .expect("code");
        grammar.char_tables[0].mark_provisional(id);
        let p = derive_phonetic_pairs(&grammar);
        assert!(
            p.pairs
                .iter()
                .all(|x| x.from != provisional && x.to != provisional),
            "{provisional}: {:?}",
            p.pairs
        );
    }
}

#[test]
fn skip_reason_codes_list_every_variants_code() {
    // The match is exhaustive: a new variant fails to compile here until it is listed in `CODES` too.
    let every = [
        SkipReason::Metathesis,
        SkipReason::NoStratum,
        SkipReason::UnlistableNode { side: "input" },
        SkipReason::ClassOfMany {
            side: "input",
            members: 2,
        },
        SkipReason::UnsupportedShape {
            input: 0,
            output: 0,
        },
        SkipReason::Boundary,
        SkipReason::CaseOnly,
        SkipReason::ModifierLetterOnly,
        SkipReason::NoLetterCode,
        SkipReason::FeatureChange,
        SkipReason::IdOutsideTable,
    ];
    for reason in &every {
        match reason {
            SkipReason::Metathesis
            | SkipReason::NoStratum
            | SkipReason::UnlistableNode { .. }
            | SkipReason::ClassOfMany { .. }
            | SkipReason::UnsupportedShape { .. }
            | SkipReason::Boundary
            | SkipReason::CaseOnly
            | SkipReason::ModifierLetterOnly
            | SkipReason::NoLetterCode
            | SkipReason::FeatureChange
            | SkipReason::IdOutsideTable => {}
        }
        assert!(SkipReason::CODES.contains(&reason.code()), "{reason:?}");
    }
    let codes: std::collections::BTreeSet<_> = every.iter().map(SkipReason::code).collect();
    assert_eq!(
        codes.len(),
        SkipReason::CODES.len(),
        "CODES has an entry no variant returns"
    );
}
