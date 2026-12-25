//! The template stage on small grammars: its language is exactly the HermitCrab shape, and each planted fault breaks it.

use pg_cascade::layer::ReduceCaps;
use pg_cascade::screen::{Screen, ScreenCaps, Screened};
use pg_cascade::BuildMeter;
use pg_grammar::model::Grammar;
use std::collections::BTreeSet;

use super::build::{
    build_cascade, build_cascade_pair, build_cascade_staged, template_stage_applies,
    template_stage_need, StageNeed, TemplateStage,
};
use super::phon::OpCaps;
use super::zone::{PassFault, PASS_FAULT};

/// A rule writing `pre` before and `suf` after the stem; `listed` puts it in the stratum's own rule list.
struct Rule {
    pre: &'static str,
    suf: &'static str,
    listed: bool,
    req: &'static str,
    out: &'static str,
    infix: &'static str,
    twice: bool,
}

fn slot_rule(suf: &'static str) -> Rule {
    Rule {
        pre: "",
        suf,
        listed: false,
        req: "posV",
        out: "posV",
        infix: "",
        twice: false,
    }
}

fn pool_rule(pre: &'static str, suf: &'static str) -> Rule {
    Rule {
        pre,
        suf,
        listed: true,
        req: "posV",
        out: "posV",
        infix: "",
        twice: false,
    }
}

fn typed(mut r: Rule, req: &'static str, out: &'static str) -> Rule {
    r.req = req;
    r.out = out;
    r
}

fn infix_rule(infix: &'static str) -> Rule {
    Rule {
        infix,
        ..pool_rule("", "")
    }
}

/// Slots by optionality and the rules (indexes) each holds.
type Template = Vec<(bool, Vec<usize>)>;

fn xml(order: &str, rules: &[Rule], templates: &[Template]) -> String {
    let segments = ["a", "t", "k", "s", "m"];
    let mut x = String::from(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?><HermitCrabInput><Language><Name>n</Name>\
<PartsOfSpeech><PartOfSpeech id=\"posV\"><Name>v</Name></PartOfSpeech><PartOfSpeech id=\"posN\"><Name>n</Name></PartOfSpeech></PartsOfSpeech><PhonologicalFeatureSystem>",
    );
    for j in 0..segments.len() {
        x += &format!(
            "<SymbolicFeature id=\"f{j}\"><Name>f{j}</Name><Symbols><Symbol id=\"f{j}P\">+</Symbol>\
<Symbol id=\"f{j}M\">-</Symbol></Symbols></SymbolicFeature>"
        );
    }
    x += "</PhonologicalFeatureSystem><CharacterDefinitionTable id=\"t1\"><Name>t1</Name><SegmentDefinitions>";
    for (i, rep) in segments.iter().enumerate() {
        let values: String = (0..segments.len())
            .map(|j| {
                let v = if i == j { "P" } else { "M" };
                format!("<FeatureValue feature=\"f{j}\" symbolValues=\"f{j}{v}\" />")
            })
            .collect();
        x += &format!(
            "<SegmentDefinition id=\"c{i}\"><Representations><Representation>{rep}</Representation></Representations>{values}</SegmentDefinition>"
        );
    }
    let listed: Vec<String> = rules
        .iter()
        .enumerate()
        .filter(|(_, r)| r.listed)
        .map(|(k, _)| format!("mr{k}"))
        .collect();
    x += &format!(
        "</SegmentDefinitions></CharacterDefinitionTable><NaturalClasses><FeatureNaturalClass id=\"ncAny\"><Name>Any</Name>\
</FeatureNaturalClass></NaturalClasses><PhonologicalRuleDefinitions></PhonologicalRuleDefinitions><Strata>\
<Stratum characterDefinitionTable=\"t1\" morphologicalRuleOrder=\"{order}\" morphologicalRules=\"{}\"><Name>S</Name><MorphologicalRuleDefinitions>",
        listed.join(" ")
    );
    for (k, r) in rules.iter().enumerate() {
        let id = format!("mr{k}");
        let ins = |t: &str| {
            if t.is_empty() {
                String::new()
            } else {
                format!("<InsertSegments><PhoneticShape>{t}</PhoneticShape></InsertSegments>")
            }
        };
        let body = if r.twice {
            format!(
                "<PhoneticSequence id=\"{id}in0\"><OptionalSegmentSequence min=\"1\" max=\"-1\"><SimpleContext naturalClass=\"ncAny\" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput><MorphologicalOutput><CopyFromInput index=\"{id}in0\" /><CopyFromInput index=\"{id}in0\" /></MorphologicalOutput>"
            )
        } else if r.infix.is_empty() {
            format!(
                "<PhoneticSequence id=\"{id}in0\"><OptionalSegmentSequence min=\"1\" max=\"-1\"><SimpleContext naturalClass=\"ncAny\" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput><MorphologicalOutput>{}<CopyFromInput index=\"{id}in0\" />{}</MorphologicalOutput>",
                ins(r.pre),
                ins(r.suf)
            )
        } else {
            format!(
                "<PhoneticSequence id=\"{id}in0\"><OptionalSegmentSequence min=\"1\" max=\"-1\"><SimpleContext naturalClass=\"ncAny\" /></OptionalSegmentSequence></PhoneticSequence>\
<PhoneticSequence id=\"{id}in1\"><OptionalSegmentSequence min=\"1\" max=\"-1\"><SimpleContext naturalClass=\"ncAny\" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput><MorphologicalOutput><CopyFromInput index=\"{id}in0\" />{}<CopyFromInput index=\"{id}in1\" /></MorphologicalOutput>",
                ins(r.infix)
            )
        };
        x += &format!(
            "<MorphologicalRule id=\"{id}\" requiredPartsOfSpeech=\"{}\" outputPartOfSpeech=\"{}\" multipleApplication=\"1\"><Name>{id}</Name><MorphologicalSubrules>\
<MorphologicalSubrule id=\"{id}s0\"><MorphologicalInput>{body}</MorphologicalSubrule>\
</MorphologicalSubrules><MorphemeId>M{id}</MorphemeId></MorphologicalRule>",
            r.req, r.out
        );
    }
    x += "</MorphologicalRuleDefinitions>";
    if !templates.is_empty() {
        x += "<AffixTemplates>";
        for (n, t) in templates.iter().enumerate() {
            x += &format!("<AffixTemplate final=\"true\"><Name>t{n}</Name>");
            for (m, (optional, ids)) in t.iter().enumerate() {
                let ids: Vec<String> = ids.iter().map(|k| format!("mr{k}")).collect();
                x += &format!(
                    "<Slot optional=\"{optional}\" morphologicalRules=\"{}\"><Name>s{m}</Name></Slot>",
                    ids.join(" ")
                );
            }
            x += "</AffixTemplate>";
        }
        x += "</AffixTemplates>";
    }
    x += "<LexicalEntries><LexicalEntry id=\"e0\" partOfSpeech=\"posV\"><Allomorphs><Allomorph id=\"e0a0\"><PhoneticShape>ta</PhoneticShape></Allomorph></Allomorphs>\
<MorphemeId>Re0</MorphemeId></LexicalEntry></LexicalEntries></Stratum></Strata></Language></HermitCrabInput>";
    x
}

/// The plain screen and the staged one over the same grammar.
struct Screens {
    plain: Screen,
    staged: Screen,
    ids: std::collections::BTreeMap<char, u32>,
}

fn screen_of(layers: &pg_cascade::CascadeLayers) -> Screen {
    let reduced = layers.screen_layers(ReduceCaps::default());
    Screen::new(&reduced.refs(), ScreenCaps::default())
}

fn screens(grammar: &Grammar, required: bool) -> Screens {
    let mut meter = BuildMeter::default_limits();
    let (plain_layers, _) = build_cascade(grammar, false, &mut meter).expect("plain builds");
    let (staged_layers, acct) = build_cascade_staged(
        grammar,
        false,
        &mut meter,
        super::build::FOMA_BUILD_UNITS,
        OpCaps::SCREEN,
        Some(TemplateStage {
            required_slots: required,
        }),
    )
    .expect("staged builds");
    assert!(acct.pass_zones > 0, "a pass zone was built");
    let staged = screen_of(&staged_layers);
    Screens {
        plain: screen_of(&plain_layers),
        staged,
        ids: plain_layers.char_ids.clone(),
    }
}

impl Screens {
    fn tokens(&self, word: &str) -> Vec<u32> {
        word.chars().map(|c| self.ids[&c]).collect()
    }

    fn plain(&mut self, word: &str) -> bool {
        let t = self.tokens(word);
        self.plain.screen(&t) == Screened::Yes
    }

    fn staged(&mut self, word: &str) -> bool {
        let t = self.tokens(word);
        self.staged.screen(&t) == Screened::Yes
    }
}

fn load(x: &str) -> Grammar {
    pg_grammar::load(x).unwrap_or_else(|e| panic!("{e}\n{x}"))
}

/// Every string over `k`, `s`, `m` of at most `len` characters.
fn suffixes(len: usize) -> Vec<String> {
    let mut all = vec![String::new()];
    let mut frontier = vec![String::new()];
    for _ in 0..len {
        frontier = frontier
            .iter()
            .flat_map(|w| ["k", "s", "m"].map(|c| format!("{w}{c}")))
            .collect();
        all.extend(frontier.iter().cloned());
    }
    all
}

fn staged_language(grammar: &Grammar, required: bool, len: usize) -> BTreeSet<String> {
    let mut s = screens(grammar, required);
    suffixes(len)
        .into_iter()
        .filter(|suf| s.staged(&format!("ta{suf}")))
        .collect()
}

fn set(words: &[&str]) -> BTreeSet<String> {
    words.iter().map(|w| (*w).to_string()).collect()
}

fn with_fault<T>(fault: PassFault, f: impl FnOnce() -> T) -> T {
    PASS_FAULT.with(|c| c.set(Some(fault)));
    let out = f();
    PASS_FAULT.with(|c| c.set(None));
    out
}

/// One template `k s m`, all optional, no other rule: one pass, ascending, each slot once.
fn ordered_template() -> Grammar {
    load(&xml(
        "unordered",
        &[slot_rule("k"), slot_rule("s"), slot_rule("m")],
        &[vec![(true, vec![0]), (true, vec![1]), (true, vec![2])]],
    ))
}

#[test]
fn a_pass_takes_its_slots_in_order_each_once() {
    let g = ordered_template();
    assert!(template_stage_applies(&g));
    let want = set(&["", "k", "s", "m", "ks", "km", "sm", "ksm"]);
    assert_eq!(staged_language(&g, false, 4), want);
}

#[test]
fn the_plain_screen_accepts_the_pool_the_stage_narrows() {
    let g = ordered_template();
    let mut s = screens(&g, false);
    for word in ["takk", "tasks", "tamk", "taskm"] {
        assert!(s.plain(word), "plain {word}");
        assert!(!s.staged(word), "staged {word}");
    }
}

#[test]
fn dropping_once_per_slot_turns_the_language_test_red() {
    let g = ordered_template();
    let want = set(&["", "k", "s", "m", "ks", "km", "sm", "ksm"]);
    let got = with_fault(PassFault::RepeatSlot, || staged_language(&g, false, 4));
    assert_ne!(got, want);
    assert!(got.contains("kk"));
}

#[test]
fn dropping_slot_order_turns_the_language_test_red() {
    let g = ordered_template();
    let got = with_fault(PassFault::AnySlotOrder, || staged_language(&g, false, 4));
    assert!(got.contains("sk"), "{got:?}");
}

/// Template `k s` and a pool rule writing `m` after the stem: passes need a pool token between them.
fn separated_passes() -> Grammar {
    load(&xml(
        "unordered",
        &[slot_rule("k"), slot_rule("s"), pool_rule("", "m")],
        &[vec![(true, vec![0]), (true, vec![1])]],
    ))
}

#[test]
fn two_passes_need_an_ordinary_rule_between_them() {
    let g = separated_passes();
    let mut s = screens(&g, false);
    for word in ["takmks", "takmk", "tamks", "taksmk", "taksmks"] {
        assert!(s.staged(word), "{word}");
    }
    for word in ["takk", "taksk", "takks", "taksks"] {
        assert!(!s.staged(word), "{word}");
        assert!(s.plain(word), "plain {word}");
    }
}

#[test]
fn dropping_the_separator_turns_the_test_red() {
    let g = separated_passes();
    let accepted = with_fault(PassFault::NoSeparator, || {
        let mut s = screens(&g, false);
        s.staged("takk")
    });
    assert!(accepted);
}

/// The same, with an ordinary prefix rule: a prefix may separate the passes without a suffix token.
fn prefixed_pool() -> Grammar {
    load(&xml(
        "unordered",
        &[slot_rule("k"), pool_rule("m", "")],
        &[vec![(true, vec![0])]],
    ))
}

#[test]
fn a_pool_prefix_leaves_the_passes_unseparated_on_the_suffix_side() {
    let g = prefixed_pool();
    let mut s = screens(&g, false);
    for word in ["mtakk", "mtak", "tak", "ta"] {
        assert!(s.staged(word), "{word}");
    }
}

#[test]
fn keeping_passes_after_a_prefix_turns_the_test_red() {
    let g = prefixed_pool();
    let refused = with_fault(PassFault::KeepPassesAfterPrefix, || {
        let mut meter = BuildMeter::default_limits();
        build_cascade_staged(
            &g,
            false,
            &mut meter,
            super::build::FOMA_BUILD_UNITS,
            OpCaps::SCREEN,
            Some(TemplateStage::default()),
        )
        .is_err()
    });
    assert!(
        refused,
        "the prefix arcs vanish and the accounting refuses the build"
    );
}

/// Template `k` (optional) then `s` (required).
fn required_slot() -> Grammar {
    load(&xml(
        "unordered",
        &[slot_rule("k"), slot_rule("s")],
        &[vec![(true, vec![0]), (false, vec![1])]],
    ))
}

#[test]
fn required_slots_are_off_by_default_and_enforced_when_asked() {
    let g = required_slot();
    assert_eq!(staged_language(&g, false, 3), set(&["", "k", "s", "ks"]));
    assert_eq!(staged_language(&g, true, 3), set(&["", "s", "ks"]));
}

#[test]
fn skipping_a_required_slot_turns_the_required_test_red() {
    let g = required_slot();
    let got = with_fault(PassFault::SkipRequired, || staged_language(&g, true, 3));
    assert!(got.contains("k"));
}

#[test]
fn a_linear_stratum_and_a_prefixed_template_keep_the_pool() {
    let linear = load(&xml("linear", &[slot_rule("k")], &[vec![(true, vec![0])]]));
    assert!(!template_stage_applies(&linear));
    let prefixed = load(&xml(
        "unordered",
        &[Rule {
            pre: "m",
            ..slot_rule("")
        }],
        &[vec![(true, vec![0])]],
    ));
    assert!(!template_stage_applies(&prefixed));
}

#[test]
fn a_rule_only_a_never_opening_template_reaches_is_closed_by_the_model() {
    let open = ordered_template();
    let mut meter = BuildMeter::default_limits();
    let build = |g: &Grammar, meter: &mut BuildMeter| {
        build_cascade_staged(
            g,
            false,
            meter,
            super::build::FOMA_BUILD_UNITS,
            OpCaps::SCREEN,
            Some(TemplateStage::default()),
        )
        .expect("builds and passes the accounting check")
        .1
    };
    let acct = build(&open, &mut meter);
    assert!(
        acct.model_closed_rules.is_empty(),
        "{:?}",
        acct.model_closed_rules
    );
    assert_eq!(acct.pass_zones, 1);
    let closed_xml = xml(
        "unordered",
        &[slot_rule("k"), slot_rule("s")],
        &[vec![(true, vec![0]), (true, vec![1])]],
    )
    .replace(
        "<PartOfSpeech id=\"posV\"><Name>v</Name></PartOfSpeech>",
        "<PartOfSpeech id=\"posV\"><Name>v</Name></PartOfSpeech><PartOfSpeech id=\"posN\"><Name>n</Name></PartOfSpeech>",
    )
    .replace(
        "<AffixTemplate final=\"true\">",
        "<AffixTemplate final=\"true\" requiredPartsOfSpeech=\"posN\">",
    );
    let acct = build(&load(&closed_xml), &mut meter);
    let closed: Vec<u32> = acct.model_closed_rules.iter().map(|r| r.0).collect();
    assert_eq!(closed, vec![0, 1]);
    assert!(acct.unreached_rules.is_empty());
}

#[test]
fn a_template_whose_rules_the_pool_also_lists_is_vacuous_and_builds_no_stage() {
    let g = load(&xml(
        "unordered",
        &[pool_rule("", "k"), pool_rule("", "s"), pool_rule("", "m")],
        &[vec![(true, vec![0]), (true, vec![1]), (true, vec![2])]],
    ));
    assert_eq!(template_stage_need(&g), StageNeed::Vacuous);
    assert!(!template_stage_applies(&g));
    assert_eq!(template_stage_need(&ordered_template()), StageNeed::Binds);
    let none = load(&xml("linear", &[slot_rule("k")], &[vec![(true, vec![0])]]));
    assert_eq!(template_stage_need(&none), StageNeed::None);
}

/// T1 turns the stem to N, an infix pool rule separates the passes, T2 needs N: the zone copies the infix forces must not reset the feature state.
fn infix_between_feature_gated_passes() -> Grammar {
    load(&xml(
        "unordered",
        &[
            typed(slot_rule("k"), "posV", "posN"),
            typed(slot_rule("s"), "posN", "posN"),
            infix_rule("m"),
            typed(slot_rule("s"), "posV", "posN"),
            typed(slot_rule("k"), "posV", "posN"),
        ],
        &[
            vec![(true, vec![0]), (true, vec![3]), (true, vec![4])],
            vec![(true, vec![1])],
        ],
    ))
}

#[test]
fn an_interior_pool_rule_keeps_the_pool_zone() {
    let g = infix_between_feature_gated_passes();
    assert_eq!(template_stage_need(&g), StageNeed::None);
    assert!(!template_stage_applies(&g));
}

/// Rule `k` of the grammar's template slot swapped for a compounding rule.
fn with_compound_slot(x: &str) -> String {
    let seq = |id: &str| {
        format!(
            "<PhoneticSequence id=\"{id}\"><OptionalSegmentSequence min=\"1\" max=\"-1\"><SimpleContext naturalClass=\"ncAny\" /></OptionalSegmentSequence></PhoneticSequence>"
        )
    };
    let rule = format!(
        "<CompoundingRule id=\"cr0\" blockable=\"false\" multipleApplication=\"1\" headPartsOfSpeech=\"posV\" nonHeadPartsOfSpeech=\"posV\"><Name>cr0</Name><CompoundingSubrules>\
<CompoundingSubrule><HeadMorphologicalInput>{}</HeadMorphologicalInput><NonHeadMorphologicalInput>{}</NonHeadMorphologicalInput>\
<MorphologicalOutput><CopyFromInput index=\"h0\" /><CopyFromInput index=\"n0\" /></MorphologicalOutput></CompoundingSubrule></CompoundingSubrules></CompoundingRule>",
        seq("h0"),
        seq("n0")
    );
    x.replacen(
        "<MorphologicalRuleDefinitions>",
        &format!("<MorphologicalRuleDefinitions>{rule}"),
        1,
    )
    .replace(
        "morphologicalRules=\"mr0\"><Name>s0",
        "morphologicalRules=\"cr0\"><Name>s0",
    )
}

#[test]
fn interior_reduplicating_and_compounding_slot_rules_keep_the_pool() {
    let long = vec![(true, vec![0]), (true, vec![1]), (true, vec![2])];
    let one = |r: Rule| {
        load(&xml(
            "unordered",
            &[r, slot_rule("s"), slot_rule("m")],
            std::slice::from_ref(&long),
        ))
    };
    let edge = one(slot_rule("k"));
    assert_eq!(template_stage_need(&edge), StageNeed::Binds);
    for (name, g) in [
        ("infix", one(infix_rule("m"))),
        (
            "redup",
            one(Rule {
                twice: true,
                ..slot_rule("")
            }),
        ),
        (
            "compounding",
            load(&with_compound_slot(&xml(
                "unordered",
                &[slot_rule("k"), slot_rule("s"), slot_rule("m")],
                std::slice::from_ref(&long),
            ))),
        ),
    ] {
        assert_eq!(template_stage_need(&g), StageNeed::None, "{name}");
    }
}

/// T1 (k) turns the stem to N, `m` is a pool rule on N, T2 (s) needs N.
fn feature_gated_passes() -> Grammar {
    let x = xml(
        "unordered",
        &[
            typed(slot_rule("k"), "posV", "posN"),
            typed(slot_rule("s"), "posN", "posN"),
            typed(pool_rule("", "m"), "posN", "posN"),
        ],
        &[vec![(true, vec![0])], vec![(true, vec![1])]],
    )
    .replacen(
        "<AffixTemplate final=\"true\"><Name>t1</Name>",
        "<AffixTemplate final=\"true\" requiredPartsOfSpeech=\"posN\"><Name>t1</Name>",
        1,
    );
    load(&x)
}

#[test]
fn a_template_opens_only_on_the_feature_state_its_requirement_unifies_with() {
    let g = feature_gated_passes();
    let got = staged_language(&g, false, 3);
    assert!(got.contains("k") && got.contains("km") && got.contains("kms"));
    assert!(!got.contains("s") && !got.contains("ks"), "{got:?}");
}

#[test]
fn opening_every_template_everywhere_turns_the_feature_test_red() {
    let g = feature_gated_passes();
    let got = with_fault(PassFault::ModelOpensEverywhere, || {
        staged_language(&g, false, 3)
    });
    assert!(got.contains("s"));
}

#[test]
fn a_pass_that_never_ends_in_a_state_is_refused_by_the_accounting() {
    let g = feature_gated_passes();
    let built = with_fault(PassFault::ModelNoExit, || {
        build_cascade_staged(
            &g,
            false,
            &mut BuildMeter::default_limits(),
            super::build::FOMA_BUILD_UNITS,
            OpCaps::SCREEN,
            Some(TemplateStage::default()),
        )
    });
    assert!(built.is_err());
}

#[test]
fn a_grammar_whose_templates_have_at_most_two_slots_skips_the_stage_and_three_slots_build_it() {
    let two = required_slot();
    assert_eq!(template_stage_need(&two), StageNeed::Short);
    assert!(!template_stage_applies(&two));
    let three = ordered_template();
    assert_eq!(template_stage_need(&three), StageNeed::Binds);
    assert!(template_stage_applies(&three));
}

#[test]
fn skipping_a_short_template_stage_only_gives_up_no_answers_and_never_changes_one() {
    let two = required_slot();
    let mut s = screens(&two, false);
    let mut gave_up = 0;
    for suf in suffixes(3) {
        let word = format!("ta{suf}");
        if !s.plain(&word) {
            assert!(!s.staged(&word), "a plain no stays no: {word}");
        } else if !s.staged(&word) {
            gave_up += 1;
        }
    }
    assert!(
        gave_up > 0,
        "the stage rejects what the skipped rule would let through"
    );
}

/// The stratum of `x`, with its ids renamed so it can sit beside another stratum of the same shape.
fn renamed_stratum(x: &str) -> String {
    let from = x.find("<Stratum ").expect("a stratum");
    let to = x.find("</Stratum>").expect("a stratum end") + "</Stratum>".len();
    x[from..to]
        .replace("mr", "mq")
        .replace("e0", "e1")
        .replace("<Name>S</Name>", "<Name>T</Name>")
        .replace(
            "<PhoneticShape>ta</PhoneticShape>",
            "<PhoneticShape>at</PhoneticShape>",
        )
}

/// A long-template stratum (k s m) and a short one (k s) in one grammar, in either order.
fn mixed_strata(long_first: bool) -> Grammar {
    let long = xml(
        "unordered",
        &[slot_rule("k"), slot_rule("s"), slot_rule("m")],
        &[vec![(true, vec![0]), (true, vec![1]), (true, vec![2])]],
    );
    let short = xml(
        "unordered",
        &[slot_rule("k"), slot_rule("s")],
        &[vec![(true, vec![0]), (true, vec![1])]],
    );
    let (first, second) = if long_first {
        (long, renamed_stratum(&short))
    } else {
        (short, renamed_stratum(&long))
    };
    load(&first.replacen("</Strata>", &format!("{second}</Strata>"), 1))
}

#[test]
fn a_short_stratum_beside_a_long_one_still_builds_the_stage_and_loses_no_answer() {
    for long_first in [true, false] {
        let g = mixed_strata(long_first);
        assert_eq!(template_stage_need(&g), StageNeed::Binds, "{long_first}");
        let mut s = screens(&g, false);
        let mut rejected = 0;
        for suf in suffixes(3) {
            let word = format!("ta{suf}");
            if !s.plain(&word) {
                assert!(!s.staged(&word), "a plain no stays no: {word}");
            } else if !s.staged(&word) {
                rejected += 1;
            }
        }
        assert!(
            rejected > 0,
            "the long stratum's stage rejects something ({long_first})"
        );
    }
}

#[test]
fn a_long_vacuous_stratum_beside_a_short_one_reports_vacuous_not_short() {
    let long = xml(
        "unordered",
        &[pool_rule("", "k"), pool_rule("", "s"), pool_rule("", "m")],
        &[vec![(true, vec![0]), (true, vec![1]), (true, vec![2])]],
    );
    let short = xml(
        "unordered",
        &[slot_rule("k"), slot_rule("s")],
        &[vec![(true, vec![0]), (true, vec![1])]],
    );
    let g = load(&long.replacen(
        "</Strata>",
        &format!("{}</Strata>", renamed_stratum(&short)),
        1,
    ));
    assert_eq!(template_stage_need(&g), StageNeed::Vacuous);
}

#[test]
fn empty_required_slot_is_skippable_under_required_slots() {
    let base = xml(
        "unordered",
        &[slot_rule("k"), slot_rule("s"), slot_rule("m")],
        &[vec![(true, vec![0]), (false, vec![1]), (true, vec![2])]],
    );
    let with_empty_required = base.replacen(
        "<Slot optional=\"true\" morphologicalRules=\"mr0\"><Name>s0</Name></Slot>",
        "<Slot optional=\"false\" morphologicalRules=\"\"><Name>s_empty</Name></Slot><Slot optional=\"true\" morphologicalRules=\"mr0\"><Name>s0</Name></Slot>",
        1,
    );
    assert_ne!(with_empty_required, base);
    let g = load(&with_empty_required);
    assert_eq!(
        staged_language(&g, true, 3),
        set(&["", "s", "ks", "sm", "ksm"])
    );
}

#[test]
fn closed_pool_rule_passes_accounting() {
    let x = xml(
        "unordered",
        &[
            slot_rule("k"),
            slot_rule("s"),
            slot_rule("m"),
            typed(pool_rule("", "a"), "posN", "posN"),
        ],
        &[vec![(true, vec![0]), (false, vec![1]), (true, vec![2])]],
    );
    let g = load(&x);
    let mut meter = BuildMeter::default_limits();
    let (_, acct) = build_cascade_staged(
        &g,
        false,
        &mut meter,
        super::build::FOMA_BUILD_UNITS,
        OpCaps::SCREEN,
        Some(TemplateStage {
            required_slots: true,
        }),
    )
    .expect("closed pool rule must pass accounting");
    assert!(acct
        .model_closed_rules
        .contains(&pg_grammar::model::MRuleId(3)));
}

#[test]
fn build_cascade_pair_matches_separate_builds_with_phonology() {
    // Rewrite rule k -> m at end of word, beside a 3-slot template with a required slot.
    let mut x = xml(
        "unordered",
        &[slot_rule("k"), slot_rule("s"), slot_rule("m")],
        &[vec![(true, vec![0]), (false, vec![1]), (true, vec![2])]],
    );
    let prule = "<PhonologicalRule id=\"pr0\" multipleApplicationOrder=\"simultaneous\"><Name>pr0</Name>\
<PhoneticInput><PhoneticSequence><SimpleContext naturalClass=\"ncK\" /></PhoneticSequence></PhoneticInput>\
<PhonologicalSubrules><PhonologicalSubrule><PhoneticOutput><PhoneticSequence><SimpleContext naturalClass=\"ncM\" /></PhoneticSequence></PhoneticOutput>\
<Environment><RightEnvironment><PhoneticTemplate><PhoneticSequence><SimpleContext naturalClass=\"ncS\" /></PhoneticSequence></PhoneticTemplate></RightEnvironment></Environment></PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>";
    let classes = "<FeatureNaturalClass id=\"ncAny\"><Name>Any</Name></FeatureNaturalClass>\
<FeatureNaturalClass id=\"ncK\"><Name>K</Name><FeatureValue feature=\"f2\" symbolValues=\"f2P\" /></FeatureNaturalClass>\
<FeatureNaturalClass id=\"ncS\"><Name>S</Name><FeatureValue feature=\"f3\" symbolValues=\"f3P\" /></FeatureNaturalClass>\
<FeatureNaturalClass id=\"ncM\"><Name>M</Name><FeatureValue feature=\"f2\" symbolValues=\"f2M\" /><FeatureValue feature=\"f4\" symbolValues=\"f4P\" /></FeatureNaturalClass>";
    x = x
        .replace(
            "<FeatureNaturalClass id=\"ncAny\"><Name>Any</Name></FeatureNaturalClass>",
            classes,
        )
        .replace(
            "<PhonologicalRuleDefinitions></PhonologicalRuleDefinitions>",
            &format!("<PhonologicalRuleDefinitions>{prule}</PhonologicalRuleDefinitions>"),
        )
        .replace(
            "<Stratum characterDefinitionTable=\"t1\"",
            "<Stratum characterDefinitionTable=\"t1\" phonologicalRules=\"pr0\"",
        );
    let g = load(&x);
    let stage = TemplateStage {
        required_slots: true,
    };

    let mut sep_meter = BuildMeter::default_limits();
    let (sep_plain, _) = build_cascade(&g, false, &mut sep_meter).expect("separate plain builds");
    let (sep_staged, _) = build_cascade_staged(
        &g,
        false,
        &mut sep_meter,
        super::build::FOMA_BUILD_UNITS,
        OpCaps::SCREEN,
        Some(stage),
    )
    .expect("separate staged builds");

    let mut pair_meter = BuildMeter::default_limits();
    let ((pair_plain, _), (pair_staged, pair_acct)) = build_cascade_pair(
        &g,
        false,
        &mut pair_meter,
        super::build::FOMA_BUILD_UNITS,
        OpCaps::SCREEN,
        stage,
    )
    .expect("pair builds");

    assert!(pair_acct.pass_zones > 0);
    assert!(!pair_acct.placed_prules.is_empty());

    assert_eq!(pair_plain.layers, sep_plain.layers);
    assert_eq!(pair_plain.names, sep_plain.names);
    assert_eq!(pair_plain.char_ids, sep_plain.char_ids);
    assert_eq!(pair_plain.phonology.len(), sep_plain.phonology.len());
    for (a, b) in pair_plain.phonology.iter().zip(&sep_plain.phonology) {
        assert_eq!(a.layer, b.layer);
        assert_eq!(a.rule, b.rule);
    }

    assert_eq!(pair_staged.layers, sep_staged.layers);
    assert_eq!(pair_staged.names, sep_staged.names);
    assert_eq!(pair_staged.char_ids, sep_staged.char_ids);
    assert_eq!(pair_staged.phonology.len(), sep_staged.phonology.len());
    for (a, b) in pair_staged.phonology.iter().zip(&sep_staged.phonology) {
        assert_eq!(a.layer, b.layer);
        assert_eq!(a.rule, b.rule);
    }

    let mut s_sep_plain = screen_of(&sep_plain);
    let mut s_pair_plain = screen_of(&pair_plain);
    let mut s_sep_staged = screen_of(&sep_staged);
    let mut s_pair_staged = screen_of(&pair_staged);
    for suf in suffixes(3) {
        let word = format!("ta{suf}");
        let t: Vec<u32> = word.chars().map(|c| pair_plain.char_ids[&c]).collect();
        assert_eq!(s_sep_plain.screen(&t), s_pair_plain.screen(&t), "{word}");
        assert_eq!(s_sep_staged.screen(&t), s_pair_staged.screen(&t), "{word}");
    }
}

#[test]
fn lex_entry_infl_type_null_affix_satisfies_required_slot_with_zero_false_nos() {
    use pg_grammar::compile::test_support::compile_grammar;
    use pg_parse::EngineConfig;
    use pg_snapshot::feature::FeatureSystems;
    use pg_snapshot::lexicon::{Allomorph, EntryRef, LexEntry, Lexicon, Msa, RefType, Sense};
    use pg_snapshot::morphology::{
        AffixSlot, AffixTemplate, LexEntryInflType, MorphType, Morphology, PartOfSpeech,
    };
    use pg_snapshot::phonology::{BoundaryMarker, Phoneme, Phonology};
    use pg_snapshot::project::Project;
    use pg_snapshot::{Snapshot, WsForm};
    use std::sync::Arc;

    let ws = |form: &str| WsForm {
        ws: "lan".to_string(),
        form: form.to_string(),
    };
    let allo = |guid: &str, morph_type: MorphType, form: &str| Allomorph {
        guid: guid.to_string(),
        morph_type,
        is_abstract: false,
        forms: vec![ws(form)],
        environments: Vec::new(),
        positions: Vec::new(),
        stem_name: None,
        inflection_classes: Vec::new(),
        ms_env_features: None,
        ms_env_part_of_speech: None,
        process: None,
    };
    let phoneme = |rep: &str| Phoneme {
        guid: format!("ph-{rep}"),
        name: rep.to_string(),
        representations: vec![ws(rep)],
        features: None,
        basic_ipa_symbol: None,
    };

    let slot_0 = "slot-0";
    let slot_1 = "slot-1";
    let slot_2 = "slot-2";
    let infl_type_guid = "infl-irreg";
    let stem_guid = "entry-reg";
    let stem_msa = "msa-reg";

    let noun = PartOfSpeech {
        guid: "pos-noun".to_string(),
        name: "Noun".to_string(),
        abbreviation: "n".to_string(),
        children: Vec::new(),
        inflection_classes: Vec::new(),
        default_inflection_class: None,
        inflectable_features: Vec::new(),
        stem_names: Vec::new(),
        affix_slots: vec![
            AffixSlot {
                guid: slot_0.to_string(),
                name: "S0".to_string(),
                optional: true,
            },
            AffixSlot {
                guid: slot_1.to_string(),
                name: "S1".to_string(),
                optional: false,
            },
            AffixSlot {
                guid: slot_2.to_string(),
                name: "S2".to_string(),
                optional: true,
            },
        ],
        catalog_source_id: None,
        affix_templates: vec![AffixTemplate {
            guid: "tmpl-noun".to_string(),
            name: "T".to_string(),
            disabled: false,
            prefix_slots: Vec::new(),
            suffix_slots: vec![slot_0.to_string(), slot_1.to_string(), slot_2.to_string()],
            is_final: true,
        }],
    };
    let suffix_entry = |guid: &str, msa_guid: &str, slot_guid: &str, form: &str| LexEntry {
        guid: guid.to_string(),
        citation_form: vec![ws(form)],
        lexeme_morph_type: MorphType::Suffix,
        allomorphs: vec![allo(&format!("allo-{guid}"), MorphType::Suffix, form)],
        msas: vec![Msa::Inflectional {
            guid: msa_guid.to_string(),
            part_of_speech: Some("pos-noun".to_string()),
            slots: vec![slot_guid.to_string()],
            features: None,
            exception_features: Vec::new(),
        }],
        senses: vec![Sense {
            guid: format!("sense-{guid}"),
            gloss: vec![WsForm {
                ws: "en".to_string(),
                form: guid.to_string(),
            }],
            definition: Vec::new(),
            msa: Some(msa_guid.to_string()),
        }],
        entry_refs: Vec::new(),
    };
    let stem = LexEntry {
        guid: stem_guid.to_string(),
        citation_form: vec![ws("ta")],
        lexeme_morph_type: MorphType::Stem,
        allomorphs: vec![allo("allo-reg", MorphType::Stem, "ta")],
        msas: vec![Msa::Stem {
            guid: stem_msa.to_string(),
            part_of_speech: Some("pos-noun".to_string()),
            inflection_class: None,
            features: None,
            exception_features: Vec::new(),
            from_parts_of_speech: Vec::new(),
            slots: Vec::new(),
        }],
        senses: vec![Sense {
            guid: "sense-reg".to_string(),
            gloss: vec![WsForm {
                ws: "en".to_string(),
                form: "reg".to_string(),
            }],
            definition: Vec::new(),
            msa: Some(stem_msa.to_string()),
        }],
        entry_refs: Vec::new(),
    };
    let variant = LexEntry {
        guid: "entry-irreg".to_string(),
        citation_form: vec![ws("ka")],
        lexeme_morph_type: MorphType::Stem,
        allomorphs: vec![allo("allo-irreg", MorphType::Stem, "ka")],
        msas: Vec::new(),
        senses: Vec::new(),
        entry_refs: vec![EntryRef::Variant {
            ref_type: RefType::Variant,
            guid: "ref-irreg".to_string(),
            component_lexemes: vec![stem_guid.to_string()],
            variant_entry_types: vec![infl_type_guid.to_string()],
        }],
    };
    let mut morphology = Morphology {
        parts_of_speech: vec![noun],
        lex_entry_infl_types: vec![LexEntryInflType {
            guid: infl_type_guid.to_string(),
            name: "Irregular".to_string(),
            abbreviation: "irr".to_string(),
            gloss_prepend: String::new(),
            gloss_append: ".IRR".to_string(),
            slots: vec![slot_1.to_string()],
            inflection_features: None,
        }],
        ..Morphology::default()
    };
    morphology.parser_parameters.no_default_compounding = true;
    let snapshot = Snapshot::new(
        Project {
            name: "InflTest".to_string(),
            vernacular_writing_systems: vec!["lan".to_string()],
            analysis_writing_systems: vec!["en".to_string()],
            exemplar_characters: Vec::new(),
            writing_systems: Vec::new(),
        },
        FeatureSystems::default(),
        Phonology {
            phonemes: ["t", "a", "k", "s", "m"]
                .iter()
                .map(|p| phoneme(p))
                .collect(),
            boundary_markers: vec![BoundaryMarker {
                guid: "bd-plus".to_string(),
                name: "+".to_string(),
                representations: vec![ws("+")],
            }],
            ..Phonology::default()
        },
        morphology,
        Lexicon {
            msa_equality: None,
            homograph_numbers: Default::default(),
            missing_lexeme_forms: Default::default(),
            entries: vec![
                stem,
                variant,
                suffix_entry("suf-k", "msa-k", slot_0, "k"),
                suffix_entry("suf-s", "msa-s", slot_1, "s"),
                suffix_entry("suf-m", "msa-m", slot_2, "m"),
            ],
        },
    );
    let grammar = Arc::new(compile_grammar(&snapshot).expect("snapshot compiles").0);
    assert_eq!(template_stage_need(&grammar), StageNeed::Binds);
    let morpher = EngineConfig::cli()
        .with_work_cap(2_000_000)
        .build(grammar.clone());
    let mut s = screens(&grammar, true);
    let mut hc_accepted = 0usize;
    for root in ["ta", "ka"] {
        for suf in suffixes(3) {
            let word = format!("{root}{suf}");
            let parsed = morpher.parse_word(&word);
            if !parsed.analyses.is_empty() {
                hc_accepted += 1;
                assert!(s.plain(&word), "plain lost {word}");
                assert!(s.staged(&word), "required_slots lost {word}");
            }
        }
    }
    assert!(hc_accepted >= 6, "{hc_accepted}");
    // Irregular stem `ka` fills required slot `slot-1` via the synthesized null-affix rule:
    assert!(!morpher.parse_word("ka").analyses.is_empty());
    assert!(!morpher.parse_word("kak").analyses.is_empty());
    assert!(s.staged("ka"));
    assert!(s.staged("kak"));
    // Regular `ta` without `s` still passes the screen via the MPR-ignored null affix; wrong order `task` is rejected:
    assert!(morpher.parse_word("tak").analyses.is_empty());
    assert!(s.plain("tak"));
    assert!(s.plain("task"));
    assert!(!s.staged("task"));
}
