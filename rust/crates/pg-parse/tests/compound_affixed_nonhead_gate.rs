//! A compound rule that sets `inflectBeforeCompounding` or `deriveBeforeCompounding` lets its non-head carry affixes (PanGloss #905, docs/divergences/143); a rule that sets neither is untouched. Forms are invented.

use std::sync::Arc;

use pg_grammar::load;
use pg_grammar::model::{MRuleId, MorphRuleDef};
use pg_parse::{Morpher, ParseOptions, ParseRun};
use pg_rules::extras::FiredRule;
use pg_rules::morph::affixed_non_head;
use pg_rules::stratum::RuleRef;
use pg_rules::trace::{TraceHandle, TraceNode, TraceSource, TraceType, TreeTraceSink};

const DATA: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/data/compound-affixed-nonhead"
);

/// The grammar with `attrs` set on its compound rule.
fn grammar_xml(file: &str, attrs: &str) -> String {
    let xml = std::fs::read_to_string(format!("{DATA}/{file}")).expect("grammar");
    xml.replace(
        r#"<CompoundingRule id="cr1""#,
        &format!(r#"<CompoundingRule id="cr1" {attrs}"#),
    )
}

fn morpher(g: pg_grammar::model::Grammar) -> Morpher {
    Morpher::new(Arc::new(g), usize::MAX)
}

const INFLECT: &str = r#"inflectBeforeCompounding="true""#;
const DERIVE: &str = r#"deriveBeforeCompounding="true""#;

fn parse(morpher: &Morpher, word: &str) -> String {
    let out = morpher.parse_word_opts(word, &ParseOptions::default());
    if out.analyses.is_empty() {
        return "-".to_string();
    }
    out.analyses
        .iter()
        .map(|a| format!("{}|{}", a.0, a.1))
        .collect::<Vec<_>>()
        .join(";")
}

/// The six compounds whose non-head carries a class prefix, and one with both members prefixed.
const SIX: [&str; 6] = [
    "mkal-mtum",
    "mtum-mkal",
    "mtum-mtum",
    "mtum-nsop",
    "nsop-mtum",
    "nsop-nsop",
];

#[test]
fn the_repro_parses_six_of_six_with_the_option_on_and_none_with_it_off() {
    let off = load(&grammar_xml("grammar.xml", "")).expect("load");
    let on = load(&grammar_xml("grammar.xml", INFLECT)).expect("load");
    let off = morpher(off);
    let on = morpher(on);
    // The bare members and the head-only affixed compound parse either way.
    for word in ["mtum", "nsop", "mkal-tum", "nsop-tum"] {
        assert_eq!(parse(&off, word), parse(&on, word), "{word}");
        assert_ne!(parse(&off, word), "-", "{word}");
    }
    // Forward synthesis confirmed each reading, so each one's surface is the word itself.
    for word in SIX {
        let out = on.parse_word_opts(word, &ParseOptions::default());
        assert!(out.analyses.iter().all(|a| a.1 == word), "{word}");
    }
    let mut on_hits = 0;
    let mut off_hits = 0;
    for word in SIX {
        off_hits += usize::from(parse(&off, word) != "-");
        on_hits += usize::from(parse(&on, word) != "-");
    }
    assert_eq!((off_hits, on_hits), (0, 6), "off/on over {SIX:?}");
}

#[test]
fn the_readings_name_the_non_head_affix() {
    let on = load(&grammar_xml("grammar.xml", INFLECT)).expect("load");
    let on = morpher(on);
    assert_eq!(parse(&on, "mkal-mtum"), "NCA+KAL+CMPA+TUM|mkal-mtum");
    assert_eq!(parse(&on, "nsop-nsop"), "NCB+SOP+CMPB|nsop-nsop");
}

#[test]
fn wrong_pairings_final_templates_nesting_and_depth_stay_refused() {
    let on = load(&grammar_xml("grammar.xml", INFLECT)).expect("load");
    let on = morpher(on);
    // A prefix whose rule needs the other class: tum is class A, sop is class B.
    for word in ["mkal-ntum", "mkal-msop", "msop-mtum"] {
        assert_eq!(parse(&on, word), "-", "{word}");
    }
    // No separator: not a compound.
    assert_eq!(parse(&on, "mkalntum"), "-");
    // Only the head may be a compound, so a third member has one reading.
    assert_eq!(parse(&on, "mkal-mtum-mtum").matches(';').count(), 0);
}

#[test]
fn a_final_template_alone_does_not_admit_an_affixed_non_head() {
    // The same grammar with the compound template final: its rules are those of a final template, which no option allows.
    let xml = grammar_xml("grammar.xml", INFLECT).replace(r#" final="false""#, "");
    let g = load(&xml).expect("load");
    let m = morpher(g);
    for word in SIX {
        assert_eq!(parse(&m, word), "-", "{word}");
    }
}

#[test]
fn a_template_whose_required_part_of_speech_the_non_head_lacks_does_not_apply() {
    // The non-final template now requires a part of speech no root has: as on a word, the template does not apply, so no affixed non-head is confirmed. The head's own template is untouched.
    let xml = grammar_xml("grammar.xml", INFLECT)
        .replace(
            r#"<PartsOfSpeech><PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech></PartsOfSpeech>"#,
            r#"<PartsOfSpeech><PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech><PartOfSpeech id="posV"><Name>V</Name></PartOfSpeech></PartsOfSpeech>"#,
        )
        .replace(
            r#"<AffixTemplate requiredPartsOfSpeech="posN" final="false">"#,
            r#"<AffixTemplate requiredPartsOfSpeech="posV" final="false">"#,
        );
    let g = load(&xml).expect("load");
    let m = morpher(g);
    for word in SIX {
        assert_eq!(parse(&m, word), "-", "{word}");
    }
    for word in ["mtum", "nsop", "mkal-tum", "nsop-tum"] {
        assert_ne!(parse(&m, word), "-", "{word}");
    }
}

#[test]
fn the_rules_non_head_productivity_restriction_applies_to_an_affixed_non_head_too() {
    // Only a non-head with mB may follow: bare `tum` (classA) is refused, so an affixed `tum` is as well; `sop` (classB) passes either way.
    let xml = grammar_xml(
        "grammar.xml",
        &format!(r#"{INFLECT} nonHeadProdRestrictionsMprFeatures="mB""#),
    );
    let g = load(&xml).expect("load");
    let m = morpher(g);
    assert_eq!(parse(&m, "mkal-tum"), "-");
    assert_eq!(
        parse(&m, "mkal-mtum"),
        "-",
        "an affix must not launder a refused root"
    );
    assert_ne!(parse(&m, "mkal-sop"), "-");
    assert_ne!(parse(&m, "mkal-nsop"), "-");
}

#[test]
fn one_template_must_satisfy_both_the_slots_and_the_part_of_speech() {
    // CmpN (posN) needs slot rq filled; CmpX (posX) has no such slot but needs a posX word. No single template takes `mtum` (posN, rq unfilled), so the candidate is refused although each template passes one of the two tests.
    let both = load(&grammar_xml("grammar-template-tie.xml", INFLECT)).expect("load");
    let both = morpher(both);
    assert_eq!(parse(&both, "mkal-mtum"), "-");
    // With CmpX gone the answer is the same, so CmpX changed nothing.
    let xml = grammar_xml("grammar-template-tie.xml", INFLECT);
    let start = xml
        .find("<AffixTemplate requiredPartsOfSpeech=\"posX\"")
        .unwrap();
    let end = start + xml[start..].find("</AffixTemplate>").unwrap() + "</AffixTemplate>".len();
    let only_n = load(&format!("{}{}", &xml[..start], &xml[end..])).expect("load");
    let only_n = morpher(only_n);
    assert_eq!(parse(&only_n, "mkal-mtum"), "-");
    // Filling the required slot satisfies CmpN, so the same grammar does parse a non-head that does.
    assert_ne!(parse(&both, "mkal-smtum"), "-");
}

#[test]
fn a_null_affix_does_not_make_a_fully_parsed_word_report_capped() {
    let g = load(&grammar_xml("grammar-null-affix.xml", INFLECT)).expect("load");
    let m = morpher(g);
    let out = m.parse_word_opts("mkal-mtum", &ParseOptions::default());
    assert!(!out.analyses.is_empty());
    assert!(
        !out.capped,
        "two optional null slots reach the same root, which is no loss"
    );
}

#[test]
fn a_bare_root_of_the_same_shape_does_not_hide_the_affixed_reading() {
    // Homophone fixture: `mtum` is both a posV root and an affixed posN root; both readings must be reported.
    let g = load(&grammar_xml("grammar-homophone.xml", INFLECT)).expect("load");
    let m = morpher(g);
    assert_ne!(parse(&m, "mkal-mtum"), "-");
}

#[test]
fn an_option_gates_only_its_own_kind_of_affix() {
    let infl_only = load(&grammar_xml("grammar-derive.xml", INFLECT)).expect("load");
    let derive_only = load(&grammar_xml("grammar-derive.xml", DERIVE)).expect("load");
    let both = load(&grammar_xml(
        "grammar-derive.xml",
        &format!("{INFLECT} {DERIVE}"),
    ))
    .expect("load");
    let (infl_only, derive_only, both) = (morpher(infl_only), morpher(derive_only), morpher(both));
    // A template member needs inflect; a derived member needs derive.
    assert_ne!(parse(&infl_only, "mkal-mtum"), "-");
    assert_eq!(parse(&derive_only, "mkal-mtum"), "-");
    assert_ne!(parse(&derive_only, "mkal-ptum"), "-");
    assert_eq!(parse(&infl_only, "mkal-ptum"), "-");
    assert_ne!(parse(&both, "mkal-mtum"), "-");
    assert_ne!(parse(&both, "mkal-ptum"), "-");
}

#[test]
fn a_third_application_is_not_tried_and_the_word_reports_it_capped() {
    let g = load(&grammar_xml("grammar-derive.xml", DERIVE)).expect("load");
    let m = morpher(g);
    let capped = |word: &str| {
        let out = m.parse_word_opts(word, &ParseOptions::default());
        (!out.analyses.is_empty(), out.capped, out.depth_capped)
    };
    // One and two derivational prefixes on the non-head.
    assert_eq!(capped("mkal-ptum"), (true, false, false));
    assert_eq!(capped("mkal-optum"), (true, false, false));
    // Three would reach the root, but the pass stops at two and says so.
    assert_eq!(capped("mkal-soptum"), (false, true, true));
}

#[test]
fn an_option_off_never_enters_the_pass_and_leaves_every_answer_alone() {
    let plain = load(&grammar_xml("grammar-derive.xml", "")).expect("load");
    let explicit = load(&grammar_xml(
        "grammar-derive.xml",
        r#"inflectBeforeCompounding="false" deriveBeforeCompounding="false""#,
    ))
    .expect("load");
    let (plain, explicit) = (morpher(plain), morpher(explicit));
    let words = std::fs::read_to_string(format!("{DATA}/words.txt")).expect("words");
    // What the off path answers is pinned here, so a fault that changes "absent" and "false" alike still shows.
    let pinned: Vec<String> = words
        .lines()
        .chain(["mkal-tum"])
        .map(|word| format!("{word}={}", parse(&plain, word)))
        .filter(|row| !row.ends_with("=-"))
        .collect();
    assert_eq!(
        pinned,
        [
            "mtum=NCA+TUM|mtum",
            "nsop=NCB+SOP|nsop",
            "mkal-tum=NCA+KAL+TUM|mkal-tum"
        ]
    );
    let before = affixed_non_head::entries();
    for word in words.lines() {
        let a = plain.parse_word_opts(word, &ParseOptions::default());
        let b = explicit.parse_word_opts(word, &ParseOptions::default());
        assert_eq!(a.analyses, b.analyses, "{word}");
        assert_eq!(a.work_steps, b.work_steps, "{word}: same work");
        assert_eq!(a.capped, b.capped, "{word}");
    }
    assert_eq!(
        affixed_non_head::entries(),
        before,
        "the bounded pass ran with both options off"
    );
    // And it does run when an option is on, so the counter can tell.
    let on = load(&grammar_xml("grammar-derive.xml", INFLECT)).expect("load");
    let on = morpher(on);
    parse(&on, "mkal-mtum");
    assert!(affixed_non_head::entries() > before);
}

fn rules_named(sink: &TreeTraceSink, g: &pg_grammar_model::model::Grammar) -> Vec<String> {
    fn walk(sink: &TreeTraceSink, h: TraceHandle, out: &mut Vec<TraceNode>) {
        let node = sink.node(h);
        let children = node.children.clone();
        out.push(node);
        for c in children {
            walk(sink, c, out);
        }
    }
    let mut nodes = Vec::new();
    walk(
        sink,
        sink.root().expect("a traced parse has a root"),
        &mut nodes,
    );
    nodes
        .iter()
        .filter(|n| n.type_ == TraceType::MorphologicalRuleSynthesis && n.output.is_some())
        .filter_map(|n| match n.source {
            TraceSource::MorphRule(id) => match &g.mrules[id.0 as usize] {
                pg_grammar_model::model::MorphRuleDef::AffixProcess(def) => def.name.clone(),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

#[test]
fn a_traced_run_names_the_non_head_affix() {
    let g = load(&grammar_xml("grammar.xml", INFLECT)).expect("load");
    let m = morpher(g);
    let g = load(&grammar_xml("grammar.xml", INFLECT)).expect("load");
    let sink = TreeTraceSink::new();
    let out = m
        .parse_word_run(
            "mkal-mtum",
            &ParseOptions::default(),
            &ParseRun::default().trace(&sink),
        )
        .0;
    assert_eq!(out.analyses.len(), 1);
    let applied = rules_named(&sink, &g);
    assert!(applied.contains(&"rcA".to_string()), "{applied:?}");
    assert!(applied.contains(&"rA".to_string()), "{applied:?}");
}

#[test]
fn a_derivation_that_adds_the_required_part_of_speech_is_accepted_and_one_that_leaves_a_forbidden_one_is_refused(
) {
    let g = load(&grammar_xml("grammar-derive-pos.xml", DERIVE)).expect("load");
    let m = morpher(g);
    // A verb nominalised by a prefix is a noun by the time the noun-noun rule sees it.
    assert_ne!(parse(&m, "mkal-ptos"), "-");
    assert_ne!(parse(&m, "mptos"), "-");
    // A noun derived into a verb is not.
    assert_eq!(parse(&m, "mkal-qtum"), "-");
    // A bare verb root still cannot be a non-head.
    assert_eq!(parse(&m, "mkal-tos"), "-");
}

#[test]
fn a_derivation_is_judged_on_its_output_productivity_restriction_not_the_roots() {
    let g = load(&grammar_xml("grammar-derive-mpr.xml", DERIVE)).expect("load");
    let m = morpher(g);
    // The rule needs `mB` on its non-head: `tum` has only `mA`, and the derivation adds `mB`.
    assert_ne!(parse(&m, "mkal-ptum"), "-");
    // A derivation that adds no `mB` leaves it refused.
    assert_eq!(parse(&m, "mkal-otum"), "-");
    assert_eq!(parse(&m, "mkal-tum"), "-");
}

/// The analyses of `word` as sorted morpheme strings, one per reading.
fn morphemes(m: &Morpher, word: &str) -> Vec<String> {
    let out = m.parse_word_opts(word, &ParseOptions::default());
    let mut found: Vec<String> = out.analyses.iter().map(|a| a.0.to_string()).collect();
    found.sort();
    found
}

/// A right-headed compound whose first member takes one genitive ending chosen by its inflection class, beside the bare first member.
#[test]
fn a_genitive_first_member_parses_by_its_class_beside_the_bare_one() {
    let on = morpher(load(&grammar_xml("grammar-genitive.xml", INFLECT)).expect("load"));
    let off = morpher(load(&grammar_xml("grammar-genitive.xml", "")).expect("load"));
    // (word, readings with the option off, readings with it on)
    let cells: [(&str, &[&str], &[&str]); 12] = [
        ("baltok", &["BAL+TOK"], &["BAL+TOK"]),
        ("balstok", &[], &["BAL+GEN+TOK"]),
        ("dumtok", &["DUM+TOK"], &["DUM+TOK"]),
        ("dumartok", &[], &["DUM+GEN+TOK"]),
        // The other class's ending is refused, as is a second ending.
        ("balartok", &[], &[]),
        ("dumstok", &[], &[]),
        ("balsartok", &[], &[]),
        // A genitive spelled like the stem gives both readings, once each.
        ("saltok", &["SAL+TOK"], &["SAL+GEN+TOK", "SAL+TOK"]),
        // The head keeps its own ending.
        ("balstoki", &[], &["BAL+GEN+TOK+DAT"]),
        // The member's stem name answers to the member's own features: its genitive requires the genitive stem.
        ("vornartok", &[], &["VARD+GEN+TOK"]),
        ("vardartok", &[], &[]),
        ("vardtok", &["VARD+TOK"], &["VARD+TOK"]),
    ];
    for (word, without, with) in cells {
        assert_eq!(morphemes(&off, word), without, "off: {word}");
        assert_eq!(morphemes(&on, word), with, "on: {word}");
    }
}

/// `grammar-derive.xml` with a fourth derivational prefix "so", as long as the second and third together.
fn grammar_with_a_long_prefix() -> String {
    let xml = grammar_xml("grammar-derive.xml", DERIVE);
    let start = xml.find(r#"<MorphologicalRule id="d3""#).expect("d3");
    let end = start + xml[start..].find("</MorphologicalRule>").expect("end") + 20;
    let d4 = xml[start..end]
        .replace("d3", "d4")
        .replace("DER3", "DER4")
        .replace(
            "<PhoneticShape>s</PhoneticShape>",
            "<PhoneticShape>so</PhoneticShape>",
        );
    format!("{}{d4}{}", &xml[..end], &xml[end..]).replace("cr1 d1 d2 d3", "cr1 d1 d2 d3 d4")
}

#[test]
fn a_three_affix_reading_is_reported_capped_though_two_affixes_reach_the_same_root() {
    let m = morpher(load(&grammar_with_a_long_prefix()).expect("load"));
    let out = m.parse_word_opts("mkal-soptum", &ParseOptions::default());
    assert!(!out.analyses.is_empty(), "the two-prefix reading parses");
    assert!(out.capped, "the three-prefix reading is not tried");
    assert!(
        out.depth_capped,
        "the bound names the affixed non-head depth cap"
    );
}

#[test]
fn rules_fired_names_the_affix_rules_of_the_non_head() {
    let g = load(&grammar_xml("grammar.xml", INFLECT)).expect("load");
    let m = morpher(g);
    let opts = ParseOptions {
        rules_fired: true,
        ..ParseOptions::default()
    };
    let (_, reports) = m.parse_word_run("mkal-mtum", &opts, &ParseRun::default());
    let g = m.grammar();
    let slot_rules: Vec<(String, bool)> = reports.rules_fired[0]
        .iter()
        .filter_map(|f| match f {
            FiredRule::Morphological { rule, slot } => match &g.mrules[rule.0 as usize] {
                MorphRuleDef::AffixProcess(def) => {
                    Some((def.name.clone().unwrap_or_default(), slot.is_some()))
                }
                _ => None,
            },
            FiredRule::Phonological { .. } => None,
        })
        .collect();
    for name in ["rcA", "rA"] {
        assert!(
            slot_rules.contains(&(name.to_string(), true)),
            "{name} with its slot: {slot_rules:?}"
        );
    }
}

#[test]
fn a_banned_affix_does_not_parse_inside_the_non_head() {
    let m = morpher(load(&grammar_xml("grammar.xml", INFLECT)).expect("load"));
    let banned = (0..m.grammar().mrules.len())
        .map(|i| MRuleId(i as u32))
        .find(|id| {
            matches!(&m.grammar().mrules[id.0 as usize], MorphRuleDef::AffixProcess(def) if def.name.as_deref() == Some("rcA"))
        })
        .expect("rcA");
    let admit = move |r: RuleRef| r != RuleRef::MRule(banned);
    let parse = |run: &ParseRun<'_>| {
        m.parse_word_run("mkal-mtum", &ParseOptions::default(), run)
            .0
            .analyses
            .len()
    };
    assert!(parse(&ParseRun::default()) > 0);
    assert_eq!(parse(&ParseRun::default().select(None, Some(&admit))), 0);
}

/// A right environment of one segment, or the word's end.
fn before(segment: Option<&str>) -> String {
    let template = match segment {
        Some(id) => format!(
            r#"<PhoneticTemplate><PhoneticSequence><Segment segment="{id}" /></PhoneticSequence></PhoneticTemplate>"#
        ),
        None => r#"<PhoneticTemplate finalBoundaryCondition="true" />"#.to_string(),
    };
    format!(r#"<Environment><RightEnvironment>{template}</RightEnvironment></Environment>"#)
}

/// A rule deleting `segment` in each of `environments`.
fn deletion(id: &str, segment: &str, environments: &[Option<&str>]) -> String {
    let subrules: String = environments
        .iter()
        .map(|&e| {
            format!(
                "<PhonologicalSubrule><PhoneticOutput />{}</PhonologicalSubrule>",
                before(e)
            )
        })
        .collect();
    format!(
        r#"<PhonologicalRule id="{id}" multipleApplicationOrder="rightToLeftIterative"><Name>{id}</Name><PhoneticInput><PhoneticSequence><Segment segment="{segment}" /></PhoneticSequence></PhoneticInput><PhonologicalSubrules>{subrules}</PhonologicalSubrules></PhonologicalRule>"#
    )
}

/// `grammar.xml` with `t` deleted word-finally, before the members' separator and before `s`; roots `lat` (class A) and a bare `mla` spelled like the affixed `lat`; and two compound-only suffixes, `-t` and `-so`. `two_targets` also deletes `k` word-finally, so a word holds restored segments of two kinds. `non_head_first` swaps the members.
fn deleting(option: &str, two_targets: bool, non_head_first: bool) -> Morpher {
    let mut rules = vec![deletion("delT", "c6", &[None, Some("c0"), Some("c8")])];
    if two_targets {
        rules.push(deletion("delK", "c3", &[None]));
    }
    let ids = if two_targets { "delT delK" } else { "delT" };
    let suffix = |id: &str, text: &str, gloss: &str| {
        format!(
            r#"<MorphologicalRule id="{id}" requiredPartsOfSpeech="posN"><Name>{id}</Name><MorphologicalSubrules><MorphologicalSubrule id="s_{id}"><MorphologicalInput><PhoneticSequence id="st_{id}"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput><MorphologicalOutput><CopyFromInput index="st_{id}" /><InsertSegments><PhoneticShape>{text}</PhoneticShape></InsertSegments></MorphologicalOutput></MorphologicalSubrule></MorphologicalSubrules><MorphemeId>{gloss}</MorphemeId></MorphologicalRule>"#
        )
    };
    let root = |id: &str, text: &str, gloss: &str| {
        format!(
            r#"<LexicalEntry id="e{id}" partOfSpeech="posN" ruleFeatures="mA"><Allomorphs><Allomorph id="a{id}"><PhoneticShape>{text}</PhoneticShape></Allomorph></Allomorphs><MorphemeId>{gloss}</MorphemeId></LexicalEntry>"#
        )
    };
    let mut xml = grammar_xml("grammar.xml", option)
        .replace(
            "</NaturalClasses>",
            &format!(
                "</NaturalClasses><PhonologicalRuleDefinitions>{}</PhonologicalRuleDefinitions>",
                rules.concat()
            ),
        )
        .replace(
            r#"morphologicalRules="cr1">"#,
            &format!(r#"morphologicalRules="cr1" phonologicalRules="{ids}">"#),
        )
        .replace(
            "</MorphologicalRuleDefinitions>",
            &format!(
                "{}{}</MorphologicalRuleDefinitions>",
                suffix("rcT", "t", "CMPT"),
                suffix("rcS", "so", "CMPS")
            ),
        )
        .replace(r#""rcA rcB""#, r#""rcA rcB rcT rcS""#)
        .replace(
            "</LexicalEntries>",
            &format!(
                "{}{}</LexicalEntries>",
                root("lat", "lat", "LAT"),
                root("mla", "mla", "MLA")
            ),
        );
    if non_head_first {
        let head_first = r#"<CopyFromInput index="h0" /><InsertSegments><PhoneticShape>-</PhoneticShape></InsertSegments><CopyFromInput index="n0" />"#;
        assert!(xml.contains(head_first));
        xml = xml.replace(
            head_first,
            r#"<CopyFromInput index="n0" /><InsertSegments><PhoneticShape>-</PhoneticShape></InsertSegments><CopyFromInput index="h0" />"#,
        );
    }
    morpher(load(&xml).expect("load"))
}

/// The morpheme ids of the analyses of `word`, sorted, without repeats.
fn readings(m: &Morpher, word: &str) -> Vec<String> {
    let out = m.parse_word_opts(word, &ParseOptions::default());
    assert!(!out.capped, "{word}");
    let mut ids: Vec<String> = out.analyses.into_iter().map(|a| a.0).collect();
    ids.sort();
    ids.dedup();
    ids
}

#[test]
fn an_affixed_member_is_read_through_a_deleted_segment() {
    for two_targets in [false, true] {
        let m = deleting(INFLECT, two_targets, false);
        let read = |word| readings(&m, word);
        // `lat` loses its `t` word-finally under its prefix; the root `mla` is spelled like the two together.
        assert_eq!(
            read("mkal-mla"),
            [
                "NCA+KAL+CMPA+LAT",
                "NCA+KAL+CMPT+CMPA+LAT",
                "NCA+KAL+CMPT+MLA",
                "NCA+KAL+MLA",
                "NCA+KAL+MLA+CMPT"
            ],
            "{two_targets}"
        );
        // At the join, before the affixed member.
        assert_eq!(
            read("mla-mtum"),
            ["NCA+LAT+CMPA+TUM", "NCA+LAT+CMPT+CMPA+TUM"],
            "{two_targets}"
        );
        // Between the member's root and its suffix.
        assert_eq!(
            read("mkal-laso"),
            ["NCA+KAL+CMPT+LAT+CMPS", "NCA+KAL+LAT+CMPS"],
            "{two_targets}"
        );
        // The deletion is obligatory, so forward synthesis refuses the spelled-out forms.
        for word in ["mkal-mlat", "mlat-mtum", "mkal-latso", "mkal-tumt"] {
            assert!(read(word).is_empty(), "{two_targets} {word}");
        }
    }
    // With the option off only the bare member is left.
    let off = deleting("", false, false);
    assert!(readings(&off, "mkal-laso").is_empty());
    assert!(!readings(&off, "mkal-mla").contains(&"NCA+KAL+CMPA+LAT".to_string()));
}

#[test]
fn an_affixed_first_member_is_read_through_a_deleted_segment() {
    for two_targets in [false, true] {
        let m = deleting(INFLECT, two_targets, true);
        let read = |word| readings(&m, word);
        assert_eq!(
            read("mmla-tum"),
            [
                "NCA+CMPA+LAT+TUM",
                "NCA+CMPA+LAT+TUM+CMPT",
                "NCA+MLA+CMPT+TUM",
                "NCA+MLA+TUM",
                "NCA+MLA+TUM+CMPT"
            ],
            "{two_targets}"
        );
        // A deleted final segment of the head, after an affixed first member.
        assert_eq!(
            read("mmtum-la"),
            ["NCA+CMPA+TUM+LAT", "NCA+CMPA+TUM+LAT+CMPT"],
            "{two_targets}"
        );
        for word in ["mlat-tum", "mmlatso-tum", "mtumt-kal"] {
            assert!(read(word).is_empty(), "{two_targets} {word}");
        }
    }
}

/// Grammar for #1675 with true zero-width affixes (no `^0`), substituting `DSUB` (`a` -> `x`), and optional `snGen` stem-name gating on `a`.
#[allow(clippy::too_many_arguments)]
fn non_head_null_affix_xml(
    cr_attrs: &str,
    head_first: bool,
    extra_rules: &str,
    derive_rules: &str,
    template_slots: &str,
    stem_name_on_a: bool,
    aff0_case: Option<&str>,
    dsub_case: Option<&str>,
    head_case: Option<&str>,
) -> String {
    let output_order = if head_first {
        r#"<CopyFromInput index="h0" /><InsertSegments><PhoneticShape>-</PhoneticShape></InsertSegments><CopyFromInput index="n0" />"#
    } else {
        r#"<CopyFromInput index="n0" /><InsertSegments><PhoneticShape>-</PhoneticShape></InsertSegments><CopyFromInput index="h0" />"#
    };
    let head_feat_decl = r#"<HeadFeatures><SymbolicFeature id="featCase"><Name>case</Name><Symbols><Symbol id="symNom">nom</Symbol><Symbol id="symGen">gen</Symbol></Symbols></SymbolicFeature></HeadFeatures>"#;
    let stem_names = if stem_name_on_a {
        r#"<StemNames><StemName id="snGen" partsOfSpeech="posN"><Name>gen</Name><Regions><Region><AssignedHeadFeatures><FeatureValue feature="featCase" symbolValues="symGen" /></AssignedHeadFeatures></Region></Regions></StemName></StemNames>"#
    } else {
        ""
    };
    let out_case = |c: Option<&str>| match c {
        Some(sym) => format!(
            r#"<OutputHeadFeatures><FeatureValue feature="featCase" symbolValues="{sym}" /></OutputHeadFeatures>"#
        ),
        None => String::new(),
    };
    let entry_case = |c: Option<&str>| match c {
        Some(sym) => format!(
            r#"<AssignedHeadFeatures><FeatureValue feature="featCase" symbolValues="{sym}" /></AssignedHeadFeatures>"#
        ),
        None => String::new(),
    };
    let allo_sn = if stem_name_on_a {
        r#" stemName="snGen""#
    } else {
        ""
    };
    format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<!DOCTYPE HermitCrabInput SYSTEM "HermitCrabInput.dtd">
<HermitCrabInput>
  <Language>
    <Name>NonHeadNullAffix1675</Name>
    <PartsOfSpeech><PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech></PartsOfSpeech>
    {head_feat_decl}
    {stem_names}
    <CharacterDefinitionTable id="table1">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="csep"><Representations><Representation>-</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="ca"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cb"><Representations><Representation>b</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="ct"><Representations><Representation>t</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cp"><Representations><Representation>p</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cx"><Representations><Representation>x</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cq"><Representations><Representation>q</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
    </CharacterDefinitionTable>
    <NaturalClasses><FeatureNaturalClass id="ncAny"><Name>Any</Name></FeatureNaturalClass></NaturalClasses>
    <Strata>
      <Stratum characterDefinitionTable="table1" morphologicalRuleOrder="unordered" morphologicalRules="{derive_rules}cr1">
        <Name>Main</Name>
        <MorphologicalRuleDefinitions>
          <CompoundingRule id="cr1" {cr_attrs} headPartsOfSpeech="posN" nonHeadPartsOfSpeech="posN" outputPartOfSpeech="posN">
            <Name>NN</Name>
            <CompoundingSubrules>
              <CompoundingSubrule>
                <HeadMorphologicalInput><PhoneticSequence id="h0"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></HeadMorphologicalInput>
                <NonHeadMorphologicalInput><PhoneticSequence id="n0"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></NonHeadMorphologicalInput>
                <MorphologicalOutput>{output_order}</MorphologicalOutput>
              </CompoundingSubrule>
            </CompoundingSubrules>
          </CompoundingRule>
          <MorphologicalRule id="rAff0" requiredPartsOfSpeech="posN" outputPartOfSpeech="posN">
            <Name>rAff0</Name>
            {aff0_out}
            <MorphologicalSubrules>
              <MorphologicalSubrule id="s_aff0">
                <MorphologicalInput><PhoneticSequence id="st_aff0"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
                <MorphologicalOutput><CopyFromInput index="st_aff0" /></MorphologicalOutput>
              </MorphologicalSubrule>
            </MorphologicalSubrules>
            <MorphemeId>AFF0</MorphemeId>
          </MorphologicalRule>
          <MorphologicalRule id="rDaff0" requiredPartsOfSpeech="posN" outputPartOfSpeech="posN">
            <Name>rDaff0</Name>
            <MorphologicalSubrules>
              <MorphologicalSubrule id="s_daff0">
                <MorphologicalInput><PhoneticSequence id="st_daff0"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
                <MorphologicalOutput><CopyFromInput index="st_daff0" /></MorphologicalOutput>
              </MorphologicalSubrule>
            </MorphologicalSubrules>
            <MorphemeId>DAFF0</MorphemeId>
          </MorphologicalRule>
          <MorphologicalRule id="rDsub" requiredPartsOfSpeech="posN" outputPartOfSpeech="posN">
            <Name>rDsub</Name>
            {dsub_out}
            <MorphologicalSubrules>
              <MorphologicalSubrule id="s_dsub">
                <MorphologicalInput><PhoneticSequence id="st_dsub"><Segment segment="ca" /></PhoneticSequence></MorphologicalInput>
                <MorphologicalOutput><InsertSegments><PhoneticShape>x</PhoneticShape></InsertSegments></MorphologicalOutput>
              </MorphologicalSubrule>
            </MorphologicalSubrules>
            <MorphemeId>DSUB</MorphemeId>
          </MorphologicalRule>
          <MorphologicalRule id="rDummy" requiredPartsOfSpeech="posN" outputPartOfSpeech="posN">
            <Name>rDummy</Name>
            <MorphologicalSubrules>
              <MorphologicalSubrule id="s_dummy">
                <MorphologicalInput><PhoneticSequence id="st_dummy"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
                <MorphologicalOutput><CopyFromInput index="st_dummy" /><InsertSegments><PhoneticShape>q</PhoneticShape></InsertSegments></MorphologicalOutput>
              </MorphologicalSubrule>
            </MorphologicalSubrules>
            <MorphemeId>DUM</MorphemeId>
          </MorphologicalRule>
          {extra_rules}
        </MorphologicalRuleDefinitions>
        <AffixTemplates>
          {final_template}
          {template_slots}
        </AffixTemplates>
        <LexicalEntries>
          <LexicalEntry id="ea" partOfSpeech="posN">
            {a_feat}
            <Allomorphs><Allomorph id="aa"{allo_sn}><PhoneticShape>a</PhoneticShape></Allomorph></Allomorphs>
            <MorphemeId>A</MorphemeId>
          </LexicalEntry>
          <LexicalEntry id="eab" partOfSpeech="posN">
            <Allomorphs><Allomorph id="aab"><PhoneticShape>ab</PhoneticShape></Allomorph></Allomorphs>
            <MorphemeId>AB</MorphemeId>
          </LexicalEntry>
          <LexicalEntry id="etap" partOfSpeech="posN">
            {tap_feat}
            <Allomorphs><Allomorph id="atap"><PhoneticShape>tap</PhoneticShape></Allomorph></Allomorphs>
            <MorphemeId>TAP</MorphemeId>
          </LexicalEntry>
        </LexicalEntries>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>"#,
        aff0_out = out_case(aff0_case),
        dsub_out = out_case(dsub_case),
        a_feat = if stem_name_on_a {
            entry_case(Some("symNom"))
        } else {
            String::new()
        },
        tap_feat = entry_case(head_case),
        final_template = if template_slots.is_empty() {
            ""
        } else {
            r#"<AffixTemplate requiredPartsOfSpeech="posN"><Name>Main</Name><Slot morphologicalRules="rDummy" optional="true"><Name>Opt</Name></Slot></AffixTemplate>"#
        },
    )
}

#[test]
fn a_one_segment_non_head_with_a_true_zero_width_affix_keeps_its_root() {
    let tmpl = r#"<AffixTemplate requiredPartsOfSpeech="posN" final="false"><Name>Cmp</Name><Slot morphologicalRules="rAff0" optional="true"><Name>Z</Name></Slot></AffixTemplate>"#;
    // inflectBeforeCompounding, non-head first.
    let g = load(&non_head_null_affix_xml(
        INFLECT, false, "", "", tmpl, false, None, None, None,
    ))
    .expect("load");
    let m = morpher(g);
    let out = m.parse_word_opts("a-tap", &ParseOptions::default());
    let ids: Vec<String> = out.analyses.iter().map(|a| a.0.clone()).collect();
    assert!(
        ids.contains(&"A+AFF0+TAP".to_string()),
        "got {ids:?} (invalid_shape={}, capped={})",
        out.invalid_shape,
        out.capped
    );
    assert!(
        !ids.iter().any(|id| id == "AFF0+TAP"),
        "non-head root A must not be dropped: {ids:?}"
    );

    // deriveBeforeCompounding, non-head first.
    let g = load(&non_head_null_affix_xml(
        DERIVE, false, "", "rDaff0 ", "", false, None, None, None,
    ))
    .expect("load");
    let ids = readings(&morpher(g), "a-tap");
    assert!(ids.contains(&"A+DAFF0+TAP".to_string()), "got {ids:?}");
    assert!(
        !ids.iter().any(|id| id == "DAFF0+TAP"),
        "non-head root A must not be dropped: {ids:?}"
    );

    // Head-first order places non-head root and its null affix after the head.
    let g = load(&non_head_null_affix_xml(
        INFLECT, true, "", "", tmpl, false, None, None, None,
    ))
    .expect("load");
    let ids = readings(&morpher(g), "tap-a");
    assert!(ids.contains(&"TAP+A+AFF0".to_string()), "got {ids:?}");
    assert!(
        !ids.iter().any(|id| id == "TAP+AFF0"),
        "non-head root A must not be dropped: {ids:?}"
    );
}

#[test]
fn a_non_head_with_two_zero_width_affixes_keeps_its_root_and_both_affixes() {
    let tmpl = r#"<AffixTemplate requiredPartsOfSpeech="posN" final="false"><Name>Cmp</Name><Slot morphologicalRules="rAff0" optional="true"><Name>Z1</Name></Slot></AffixTemplate>"#;
    let g = load(&non_head_null_affix_xml(
        &format!("{INFLECT} {DERIVE}"),
        false,
        "",
        "rDaff0 ",
        tmpl,
        false,
        None,
        None,
        None,
    ))
    .expect("load");
    let m = morpher(g);

    let ab_ids = readings(&m, "ab-tap");
    assert!(
        ab_ids.contains(&"AB+AFF0+DAFF0+TAP".to_string())
            || ab_ids.contains(&"AB+DAFF0+AFF0+TAP".to_string()),
        "2-seg non-head with two null affixes dropped one: {ab_ids:?}"
    );

    // 1-seg non-head with two stacked zero-width affixes keeps root and both affixes.
    let a_ids = readings(&m, "a-tap");
    assert!(
        !a_ids.iter().any(|id| !id.split('+').any(|p| p == "A")),
        "a-tap dropped root A: {a_ids:?}"
    );
    assert!(
        a_ids.contains(&"A+AFF0+DAFF0+TAP".to_string())
            || a_ids.contains(&"A+DAFF0+AFF0+TAP".to_string()),
        "1-seg non-head with two null affixes dropped one: {a_ids:?}"
    );
}

#[test]
fn a_non_head_root_under_a_substituting_affix_keeps_its_root() {
    let g = load(&non_head_null_affix_xml(
        DERIVE, false, "", "rDsub ", "", false, None, None, None,
    ))
    .expect("load");
    let ids = readings(&morpher(g), "x-tap");
    assert!(ids.contains(&"A+DSUB+TAP".to_string()), "got {ids:?}");
    assert!(
        !ids.iter().any(|id| id == "DSUB+TAP"),
        "subsumed non-head root A must not be dropped: {ids:?}"
    );

    // Head-first order keeps A+DSUB after TAP.
    let g = load(&non_head_null_affix_xml(
        DERIVE, true, "", "rDsub ", "", false, None, None, None,
    ))
    .expect("load");
    let ids = readings(&morpher(g), "tap-x");
    assert!(ids.contains(&"TAP+A+DSUB".to_string()), "got {ids:?}");

    // Substituting affix followed by a true zero-width affix keeps root A, DSUB, and AFF0.
    let tmpl = r#"<AffixTemplate requiredPartsOfSpeech="posN" final="false"><Name>Cmp</Name><Slot morphologicalRules="rAff0" optional="true"><Name>Z</Name></Slot></AffixTemplate>"#;
    let g = load(&non_head_null_affix_xml(
        &format!("{INFLECT} {DERIVE}"),
        false,
        "",
        "rDsub ",
        tmpl,
        false,
        None,
        None,
        None,
    ))
    .expect("load");
    let ids = readings(&morpher(g), "x-tap");
    assert!(
        ids.contains(&"A+DSUB+AFF0+TAP".to_string()),
        "DSUB + zero-width affix on non-head must keep A, DSUB, and AFF0: {ids:?}"
    );
}

#[test]
fn a_non_head_root_with_a_null_or_substituting_affix_still_answers_to_its_stem_name() {
    let tmpl = r#"<AffixTemplate requiredPartsOfSpeech="posN" final="false"><Name>Cmp</Name><Slot morphologicalRules="rAff0"><Name>Z</Name></Slot></AffixTemplate>"#;
    // Non-head root `a` requires symGen, head `tap` has symGen, AFF0 keeps symNom -> must be rejected.
    let bad = load(&non_head_null_affix_xml(
        INFLECT,
        false,
        "",
        "",
        tmpl,
        true,
        Some("symNom"),
        None,
        Some("symGen"),
    ))
    .expect("load");
    let bad_ids = readings(&morpher(bad), "a-tap");
    assert!(
        !bad_ids.iter().any(|id| id.contains("AFF0")),
        "invalid non-head root with null affix bypassed stem-name check: {bad_ids:?}"
    );

    // Same grammar, but AFF0 supplies symGen while head `tap` stays symNom -> must be accepted.
    let good = load(&non_head_null_affix_xml(
        INFLECT,
        false,
        "",
        "",
        tmpl,
        true,
        Some("symGen"),
        None,
        Some("symNom"),
    ))
    .expect("load");
    let good_ids = readings(&morpher(good), "a-tap");
    assert!(
        good_ids.contains(&"A+AFF0+TAP".to_string()),
        "valid non-head root with null affix should pass stem-name check: {good_ids:?}"
    );

    // Subsumed non-head root `a` under DSUB must read its member's features (application_offset), not the head's.
    let bad_sub = load(&non_head_null_affix_xml(
        DERIVE,
        false,
        "",
        "rDsub ",
        "",
        true,
        None,
        Some("symNom"),
        Some("symGen"),
    ))
    .expect("load");
    let bad_sub_ids = readings(&morpher(bad_sub), "x-tap");
    assert!(
        !bad_sub_ids.iter().any(|id| id.contains("DSUB")),
        "invalid subsumed non-head root bypassed stem-name check: {bad_sub_ids:?}"
    );

    let good_sub = load(&non_head_null_affix_xml(
        DERIVE,
        false,
        "",
        "rDsub ",
        "",
        true,
        None,
        Some("symGen"),
        Some("symNom"),
    ))
    .expect("load");
    let good_sub_ids = readings(&morpher(good_sub), "x-tap");
    assert!(
        good_sub_ids.contains(&"A+DSUB+TAP".to_string()),
        "valid subsumed non-head root should pass stem-name check: {good_sub_ids:?}"
    );
}

fn assert_round_trips(m: &Morpher, word: &str, expect_plan: bool) {
    let outcome = m.parse_word_opts(word, &ParseOptions::default());
    assert!(!outcome.structured.is_empty(), "{word} did not parse");
    for (idx, wa) in outcome.structured.iter().enumerate() {
        assert_eq!(
            wa.compound_plan.is_some(),
            expect_plan,
            "{word}[{idx}] compound_plan presence mismatch: {:?}",
            wa.compound_plan
        );
        let generated = m.generate_words_from_analysis(wa);
        assert_eq!(
            generated,
            vec![word.to_string()],
            "untraced round-trip for {word}[{idx}] ({:?})",
            outcome.analyses[idx]
        );
        let sink = TreeTraceSink::new();
        let traced = m
            .generate_words_from_analysis_traced(wa, &sink)
            .unwrap_or_else(|err| panic!("traced round-trip failed for {word}[{idx}]: {err}"));
        assert_eq!(
            traced.incomplete_reason, None,
            "traced round-trip incomplete for {word}[{idx}]"
        );
        assert_eq!(
            traced.surfaces,
            vec![word.to_string()],
            "traced round-trip for {word}[{idx}] ({:?})",
            outcome.analyses[idx]
        );
    }
}

#[test]
fn all_six_inflect_before_compounds_round_trip_untraced_and_traced() {
    let on = morpher(load(&grammar_xml("grammar.xml", INFLECT)).expect("load"));
    for word in SIX {
        assert_round_trips(&on, word, true);
    }
    // Bare non-head compounds still omit `compound_plan` and round-trip identically.
    for word in ["mkal-tum", "nsop-tum"] {
        assert_round_trips(&on, word, false);
    }
}

#[test]
fn multi_affix_derived_non_head_round_trips() {
    let on = morpher(load(&grammar_xml("grammar-derive.xml", DERIVE)).expect("load"));
    assert_round_trips(&on, "mkal-optum", true);
}

#[test]
fn genitive_first_member_compounds_round_trip_with_stem_name_allomorph() {
    let on = morpher(load(&grammar_xml("grammar-genitive.xml", INFLECT)).expect("load"));
    for word in ["balstok", "balstoki", "vornartok"] {
        assert_round_trips(&on, word, true);
    }
}

#[test]
fn nested_mixed_and_both_affixed_compounds_round_trip() {
    let mut g = load(&grammar_xml("grammar.xml", INFLECT)).expect("load");
    g.max_stem_count = 3;
    for rule in &mut g.mrules {
        if let MorphRuleDef::Compounding(def) = rule {
            def.max_apps = 2;
        }
    }
    let on = morpher(g);
    // Mixed: inner non-head `tum` is bare, outer non-head `mtum` is affixed.
    assert_round_trips(&on, "mkal-tum-mtum", true);
    // Mixed reversed: inner non-head `mtum` is affixed, outer non-head `tum` is bare.
    assert_round_trips(&on, "mkal-mtum-tum", true);
    // Both non-heads affixed.
    assert_round_trips(&on, "mkal-mtum-mtum", true);
    assert_round_trips(&on, "mkal-mtum-nsop", true);
}

#[test]
fn shared_affix_rule_on_head_and_non_head_round_trips() {
    // Put `rcA` on both head and non-head so `morpheme_ids` deduplicates `CMPA`.
    let xml = grammar_xml("grammar.xml", INFLECT).replace(
        r#"<Slot morphologicalRules="rA rB"><Name>NC</Name></Slot>"#,
        r#"<Slot morphologicalRules="rA rB rcA"><Name>NC</Name></Slot>"#,
    );
    let on = morpher(load(&xml).expect("load"));
    let word = "mkal-mtum";
    let outcome = on.parse_word_opts(word, &ParseOptions::default());
    assert!(
        outcome.structured.len() >= 2,
        "expected both rA and rcA readings on head, got {:?}",
        outcome.analyses
    );
    let shared_idx = outcome
        .analyses
        .iter()
        .position(|(m, _)| m.starts_with("CMPA+"))
        .unwrap_or_else(|| {
            panic!(
                "no shared CMPA head+non-head reading in {:?}",
                outcome.analyses
            )
        });
    let wa = &outcome.structured[shared_idx];
    assert!(wa.compound_plan.is_some());
    assert_eq!(on.generate_words_from_analysis(wa), vec![word.to_string()]);
    let sink = TreeTraceSink::new();
    let traced = on
        .generate_words_from_analysis_traced(wa, &sink)
        .expect("traced shared affix");
    assert_eq!(traced.surfaces, vec![word.to_string()]);
}

#[test]
fn compound_plan_serde_is_backwards_compatible() {
    let on = morpher(load(&grammar_xml("grammar.xml", INFLECT)).expect("load"));

    let bare = &on
        .parse_word_opts("mkal-tum", &ParseOptions::default())
        .structured[0];
    assert!(bare.compound_plan.is_none());
    let bare_json = serde_json::to_value(bare).expect("serialize bare");
    assert!(bare_json.get("compoundPlan").is_none());
    let bare_back: pg_parse::WordAnalysis =
        serde_json::from_value(bare_json).expect("deserialize legacy without compoundPlan");
    assert!(bare_back.compound_plan.is_none());

    let affixed = &on
        .parse_word_opts("mkal-mtum", &ParseOptions::default())
        .structured[0];
    assert!(affixed.compound_plan.is_some());
    let affixed_json = serde_json::to_value(affixed).expect("serialize affixed");
    assert!(affixed_json.get("compoundPlan").is_some());
    let affixed_back: pg_parse::WordAnalysis =
        serde_json::from_value(affixed_json).expect("deserialize with compoundPlan");
    assert_eq!(affixed_back.compound_plan, affixed.compound_plan);
    assert_eq!(
        on.generate_words_from_analysis(&affixed_back),
        vec!["mkal-mtum".to_string()]
    );
}

#[test]
fn malformed_compound_plan_fails_safely_without_panicking() {
    let g = load(&grammar_xml("grammar.xml", INFLECT)).expect("load");
    let affix_allo = g
        .allomorph_owners
        .iter()
        .position(|o| matches!(o, pg_grammar::model::AllomorphOwner::Affix(_, _)))
        .expect("affix allomorph") as u32;
    let compound_rule = g
        .mrules
        .iter()
        .position(|r| matches!(r, MorphRuleDef::Compounding(_)))
        .expect("compound rule") as u32;
    let other_affix_allo = g
        .allomorph_owners
        .iter()
        .enumerate()
        .find_map(|(i, o)| match o {
            pg_grammar::model::AllomorphOwner::Affix(id, _)
                if matches!(g.mrules[id.0 as usize], MorphRuleDef::AffixProcess(_)) =>
            {
                Some((i as u32, id.0))
            }
            _ => None,
        })
        .expect("affix allomorph pair");

    let on = morpher(g);
    let base = on
        .parse_word_opts("mkal-mtum", &ParseOptions::default())
        .structured[0]
        .clone();
    let valid_plan = base.compound_plan.clone().expect("valid compound plan");

    let mut bad_plans = Vec::new();
    // 1. Empty non_heads
    let mut p = valid_plan.clone();
    p.non_heads.clear();
    bad_plans.push(p);
    // 2. Out-of-range non-head root_allomorph_id
    let mut p = valid_plan.clone();
    p.non_heads[0].root_allomorph_id = 999_999;
    bad_plans.push(p);
    // 3. Non-root owner for root_allomorph_id
    let mut p = valid_plan.clone();
    p.non_heads[0].root_allomorph_id = affix_allo;
    bad_plans.push(p);
    // 4. Out-of-range non-head rule_id
    let mut p = valid_plan.clone();
    p.non_heads[0].rules[0].rule_id = 999_999;
    bad_plans.push(p);
    // 5. Non-affix rule_id on non-head
    let mut p = valid_plan.clone();
    p.non_heads[0].rules[0].rule_id = compound_rule;
    bad_plans.push(p);
    // 6. Wrong owner for non-head rule allomorph_id
    let mut p = valid_plan.clone();
    p.non_heads[0].rules[0].rule_id = other_affix_allo.1;
    p.non_heads[0].rules[0].allomorph_id = Some(other_affix_allo.0.wrapping_add(1));
    bad_plans.push(p);
    // 7. Out-of-range head rule
    let mut p = valid_plan.clone();
    p.head_rules.push(Some(999_999));
    bad_plans.push(p);
    // 8. Mismatched compounding-slot count
    let mut p = valid_plan;
    p.head_rules.push(None);
    bad_plans.push(p);

    for (idx, bad) in bad_plans.into_iter().enumerate() {
        let mut wa = base.clone();
        wa.compound_plan = Some(bad);
        assert!(
            on.generate_words_from_analysis(&wa).is_empty(),
            "bad plan #{idx} should yield empty words"
        );
        let sink = TreeTraceSink::new();
        assert!(
            on.generate_words_from_analysis_traced(&wa, &sink).is_err(),
            "bad plan #{idx} should return Err from traced generation"
        );
    }
}

#[test]
fn a_depth_three_candidate_that_cannot_finish_does_not_report_capped() {
    // d1 requires mB while tum has mA, so backward analysis accepts tum and member_can_finish rejects it.
    let xml = grammar_with_a_long_prefix()
        .replace(
            r#"<MorphologicalInput><PhoneticSequence id="st_d1">"#,
            r#"<MorphologicalInput requiredMPRFeatures="mB"><PhoneticSequence id="st_d1">"#,
        )
        .replace(
            "</LexicalEntries>",
            concat!(
                r#"<LexicalEntry id="eptum" partOfSpeech="posN" ruleFeatures="mA">"#,
                r#"<Allomorphs><Allomorph id="aptum"><PhoneticShape>ptum</PhoneticShape></Allomorph></Allomorphs>"#,
                r#"<MorphemeId>PTUM</MorphemeId></LexicalEntry>"#,
                "</LexicalEntries>",
            ),
        );
    let g = Arc::new(load(&xml).expect("load"));
    for filter in [true, false] {
        let m = pg_parse::engine_config::EngineConfig::cli()
            .with_work_cap(usize::MAX)
            .with_switches(pg_parse::engine_config::EngineSwitches {
                cache: pg_parse::engine_config::CacheSwitches {
                    affixed_non_head_filter: filter,
                    ..pg_parse::engine_config::CacheSwitches::default()
                },
                ..Default::default()
            })
            .build(Arc::clone(&g));
        let out = m.parse_word_opts("mkal-soptum", &ParseOptions::default());
        assert!(
            !out.analyses.is_empty(),
            "filter={filter}: the finishable d4(ptum) reading parses"
        );
        assert!(
            !out.capped,
            "filter={filter}: unfinishable d3(d2(d1(tum))) must not mark the word capped"
        );
        assert!(
            !out.depth_capped,
            "filter={filter}: unfinishable d3(d2(d1(tum))) must not set depth_capped"
        );
    }
}

#[test]
fn require_affixed_non_head_rejects_bare_and_overlay_roots_but_keeps_affixed_and_null_affix() {
    let both = r#"inflectBeforeCompounding="true" deriveBeforeCompounding="true""#;
    let both_req = r#"inflectBeforeCompounding="true" deriveBeforeCompounding="true" requireAffixedNonHead="true""#;

    // Inflected non-head parses; bare non-head (mkal-tum) is rejected when required.
    let g_opt = Arc::new(load(&grammar_xml("grammar.xml", INFLECT)).expect("load"));
    let g_req = Arc::new(
        load(&grammar_xml(
            "grammar.xml",
            r#"inflectBeforeCompounding="true" requireAffixedNonHead="true""#,
        ))
        .expect("load"),
    );
    let m_opt = Morpher::new(Arc::clone(&g_opt), usize::MAX);
    let m_req = Morpher::new(Arc::clone(&g_req), usize::MAX);
    assert_ne!(parse(&m_opt, "mkal-tum"), "-");
    assert_eq!(parse(&m_req, "mkal-tum"), "-");
    assert_eq!(parse(&m_req, "mkal-mtum"), "NCA+KAL+CMPA+TUM|mkal-mtum");

    // Derived non-head parses while bare stem is rejected.
    let d_req = load(&grammar_xml(
        "grammar-derive.xml",
        r#"deriveBeforeCompounding="true" requireAffixedNonHead="true""#,
    ))
    .expect("load");
    let md_req = morpher(d_req);
    assert_eq!(parse(&md_req, "mkal-tum"), "-");
    assert_ne!(parse(&md_req, "mkal-ptum"), "-");

    // Null-affix non-head (trail length 1) still parses while bare stem is rejected.
    let tmpl = r#"<AffixTemplate requiredPartsOfSpeech="posN" final="false"><Name>Cmp</Name><Slot morphologicalRules="rAff0" optional="true"><Name>Z</Name></Slot></AffixTemplate>"#;
    let null_opt_xml =
        non_head_null_affix_xml(both, true, "", "rDaff0 ", tmpl, false, None, None, None);
    let null_req_xml =
        non_head_null_affix_xml(both_req, true, "", "rDaff0 ", tmpl, false, None, None, None);
    let mn_opt = morpher(load(&null_opt_xml).expect("load"));
    let mn_req = morpher(load(&null_req_xml).expect("load"));
    let opt_res = parse(&mn_opt, "tap-a");
    let req_res = parse(&mn_req, "tap-a");
    assert!(opt_res.contains("TAP+A|"), "{opt_res}");
    assert!(
        !req_res.contains("TAP+A|"),
        "bare TAP+A must be rejected: {req_res}"
    );
    assert!(
        req_res.contains("AFF0") || req_res.contains("DAFF0"),
        "null-affix non-head must still parse: {req_res}"
    );

    // An overlay supplied root must NOT be admitted bare when requireAffixedNonHead="true".
    let like = &g_req.entries[2];
    let make_root = || pg_parse::SuppliedRoot {
        entry_id: "ov_sop".into(),
        realization_id: "ov_sop_r".into(),
        lexical_spelling: "sop".into(),
        gloss: "OVSOP".into(),
        syn_fs: g_req.fs_interner.get(like.syn_fs).clone(),
        mpr: like.mpr.clone(),
        stratum: pg_grammar::model::StratumId(0),
        authority: pg_parse::RootAuthority::Supplied,
    };
    let overlay_opt =
        Arc::new(pg_parse::SuppliedRootOverlay::build(&g_opt, vec![make_root()]).unwrap());
    let overlay_req =
        Arc::new(pg_parse::SuppliedRootOverlay::build(&g_req, vec![make_root()]).unwrap());
    let m_ov_opt = Morpher::new_with_overlay(Arc::clone(&g_opt), usize::MAX, overlay_opt);
    let m_ov_req = Morpher::new_with_overlay(Arc::clone(&g_req), usize::MAX, overlay_req);
    let ov_opt = parse(&m_ov_opt, "mkal-sop");
    let ov_req = parse(&m_ov_req, "mkal-sop");
    assert!(ov_opt.contains("NCA+KAL+sop|"), "{ov_opt}");
    assert_eq!(ov_req, "-", "{ov_req}");
}
