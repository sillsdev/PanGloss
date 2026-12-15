//! The template stage loses no HermitCrab reading on small template grammars (ADR 0017), with and without required slots.

mod cascade_fuzz;

use cascade_fuzz::hc;
use pg_cascade::screen::{Screen, ScreenCaps, Screened};
use pg_cascade::{BuildMeter, ReduceCaps};
use pg_foma::cascade_intersect::{
    build_cascade, build_cascade_staged, template_stage_need, OpCaps, StageNeed, TemplateStage,
    FOMA_BUILD_UNITS,
};
use pg_grammar::model::Grammar;

use super::cascade_w11_templates::{list_rule, slot, slot_rule, stratum, xml, Stratum, Template};

fn screen_of(layers: &pg_cascade::CascadeLayers) -> Screen {
    let reduced = layers.screen_layers(ReduceCaps::default());
    Screen::new(&reduced.refs(), ScreenCaps::default())
}

/// Words `pre` + root + up to `len` of `k s m a`, as the W11 gate enumerates them.
fn words(roots: &[&str], len: usize) -> Vec<String> {
    let mut tails = vec![String::new()];
    let mut frontier = vec![String::new()];
    for _ in 0..len {
        frontier = frontier
            .iter()
            .flat_map(|w| ["a", "k", "s", "m"].map(|c| format!("{w}{c}")))
            .collect();
        tails.extend(frontier.iter().cloned());
    }
    let mut out = Vec::new();
    for root in roots {
        for pre in ["", "m", "k", "mk"] {
            for t in &tails {
                out.push(format!("{pre}{root}{t}"));
            }
        }
    }
    out
}

/// `(hc analysed, plain yes, staged yes)` counts over the words.
fn check(strata: &[Stratum], required: bool, roots: &[&str], len: usize) -> (usize, usize, usize) {
    check_xml(xml(strata), required, roots, len)
}

/// `xml` with rule `mr{k}` requiring `req` and outputting `out` as parts of speech.
fn typed(x: &str, k: usize, req: &str, out: &str) -> String {
    let from = format!("<MorphologicalRule id=\"mr{k}\" requiredPartsOfSpeech=\"posV\" outputPartOfSpeech=\"posV\"");
    let to = format!("<MorphologicalRule id=\"mr{k}\" requiredPartsOfSpeech=\"{req}\" outputPartOfSpeech=\"{out}\"");
    assert!(x.contains(&from));
    x.replacen(&from, &to, 1)
}

fn check_xml(x: String, required: bool, roots: &[&str], len: usize) -> (usize, usize, usize) {
    let grammar: &'static std::sync::Arc<Grammar> = Box::leak(Box::new(std::sync::Arc::new(
        pg_grammar::load(&x).unwrap_or_else(|e| panic!("{e}\n{x}")),
    )));
    let morpher = pg_parse::EngineConfig::cli()
        .with_work_cap(2_000_000)
        .build(grammar.clone());
    let mut meter = BuildMeter::default_limits();
    let (plain_layers, _) = build_cascade(grammar, false, &mut meter).expect("plain builds");
    let (stage_layers, _) = build_cascade_staged(
        grammar,
        false,
        &mut meter,
        FOMA_BUILD_UNITS,
        OpCaps::SCREEN,
        Some(TemplateStage {
            required_slots: required,
        }),
    )
    .expect("staged builds");
    let mut plain = screen_of(&plain_layers);
    let mut staged = screen_of(&stage_layers);
    let ids = plain_layers.char_ids.clone();
    let (mut analysed, mut plain_yes, mut staged_yes) = (0, 0, 0);
    for w in words(roots, len) {
        let tokens: Option<Vec<u32>> = w.chars().map(|c| ids.get(&c).copied()).collect();
        let Some(tokens) = tokens else { continue };
        let hc_yes = hc::parse(&morpher, grammar, &w).analysis_count() > 0;
        let p = plain.screen(&tokens);
        let s = staged.screen(&tokens);
        if hc_yes {
            analysed += 1;
            assert_eq!(p, Screened::Yes, "the plain screen lost {w:?}");
            assert_eq!(
                s,
                Screened::Yes,
                "the stage lost HermitCrab's reading of {w:?} (required {required})"
            );
        }
        plain_yes += usize::from(p == Screened::Yes);
        staged_yes += usize::from(s == Screened::Yes);
        assert!(
            s != Screened::Yes || p == Screened::Yes,
            "the stage added a yes to {w:?}"
        );
    }
    (analysed, plain_yes, staged_yes)
}

fn t(is_final: bool, slots: Vec<(bool, Vec<usize>)>) -> Template {
    Template {
        is_final,
        slots: slots.into_iter().map(|(o, r)| slot(o, &r)).collect(),
    }
}

#[test]
fn single_template_with_and_without_pool_rules_loses_nothing_and_narrows() {
    for required in [false, true] {
        let s = stratum(
            "unordered",
            vec![slot_rule("", "k"), slot_rule("", "s"), slot_rule("", "m")],
            vec![t(
                true,
                vec![(true, vec![0]), (false, vec![1]), (true, vec![2])],
            )],
        );
        let (analysed, plain, staged) = check(&[s], required, &["ta"], 3);
        assert!(
            analysed >= 4 && staged < plain,
            "{analysed} {plain} {staged}"
        );
        let s = stratum(
            "unordered",
            vec![
                slot_rule("", "k"),
                slot_rule("", "s"),
                list_rule("", "m"),
                list_rule("m", ""),
            ],
            vec![t(true, vec![(true, vec![0]), (required, vec![1])])],
        );
        let (analysed, plain, staged) = check(&[s], required, &["ta"], 3);
        assert!(
            analysed >= 4 && staged <= plain,
            "{analysed} {plain} {staged}"
        );
    }
}

#[test]
fn two_templates_two_rules_in_a_slot_and_a_rule_in_both_places_lose_nothing() {
    for required in [false, true] {
        let s = stratum(
            "unordered",
            vec![
                slot_rule("", "k"),
                slot_rule("", "s"),
                slot_rule("", "m"),
                list_rule("", "s"),
            ],
            vec![
                t(true, vec![(true, vec![0, 1]), (true, vec![2])]),
                t(true, vec![(false, vec![2, 3])]),
            ],
        );
        let (analysed, _, _) = check(&[s], required, &["ta"], 3);
        assert!(analysed >= 6, "{analysed}");
    }
}

#[test]
fn a_second_stratum_and_non_final_templates_lose_nothing() {
    for template_final in [true, false] {
        for required in [false, true] {
            let s0 = stratum("unordered", vec![list_rule("", "m")], vec![]);
            let mut s1 = stratum(
                "unordered",
                vec![slot_rule("", "k"), slot_rule("", "s"), list_rule("m", "")],
                vec![t(template_final, vec![(true, vec![0]), (false, vec![1])])],
            );
            s1.entries = vec!["ka"];
            let (analysed, _, _) = check(&[s0, s1], required, &["ta", "ka"], 3);
            assert_eq!(analysed > 0, template_final, "final {template_final}");
        }
    }
}

#[test]
fn feature_gated_templates_lose_no_hermitcrab_reading() {
    for required in [false, true] {
        let s = stratum(
            "unordered",
            vec![
                slot_rule("", "k"),
                slot_rule("", "s"),
                list_rule("", "m"),
                list_rule("", "a"),
            ],
            vec![
                t(true, vec![(true, vec![0])]),
                t(true, vec![(true, vec![1])]),
            ],
        );
        let x = xml(&[s]).replacen(
            "<PartOfSpeech id=\"posV\"><Name>v</Name></PartOfSpeech>",
            "<PartOfSpeech id=\"posV\"><Name>v</Name></PartOfSpeech><PartOfSpeech id=\"posN\"><Name>n</Name></PartOfSpeech>",
            1,
        );
        let x = x.replacen(
            "<AffixTemplate final=\"true\"><Name>t1</Name>",
            "<AffixTemplate final=\"true\" requiredPartsOfSpeech=\"posN\"><Name>t1</Name>",
            1,
        );
        let x = typed(&x, 0, "posV", "posN");
        let x = typed(&x, 1, "posN", "posN");
        let x = typed(&x, 2, "posN", "posN");
        let (analysed, plain, staged) = check_xml(x, required, &["ta"], 4);
        assert!(
            analysed >= 3 && staged < plain,
            "{analysed} {plain} {staged}"
        );
    }
}

/// The stage builds a pass zone for `x` (so the fixture exercises it, not the plain pool).
fn binds(x: &str) -> bool {
    let grammar = pg_grammar::load(x).unwrap_or_else(|e| panic!("{e}\n{x}"));
    template_stage_need(&grammar) == StageNeed::Binds
}

fn three_slots() -> Vec<Template> {
    vec![t(
        true,
        vec![(true, vec![0]), (false, vec![1]), (true, vec![2])],
    )]
}

#[test]
fn a_null_allomorph_pool_rule_as_the_only_separator_loses_nothing() {
    for required in [false, true] {
        let s = stratum(
            "unordered",
            vec![
                slot_rule("", "k"),
                slot_rule("", "s"),
                slot_rule("", "m"),
                list_rule("", ""),
            ],
            three_slots(),
        );
        let x = xml(&[s]);
        assert!(binds(&x));
        let (analysed, _, _) = check_xml(x, required, &["ta"], 3);
        assert!(analysed >= 4, "{analysed}");
    }
}

#[test]
fn a_part_of_speech_no_template_accepts_loses_nothing_beside_pool_suffixes() {
    for required in [false, true] {
        let s = stratum(
            "unordered",
            vec![
                slot_rule("", "k"),
                slot_rule("", "s"),
                slot_rule("", "m"),
                list_rule("", "a"),
                list_rule("", "m"),
            ],
            three_slots(),
        );
        let x = xml(&[s]).replacen(
            "<PartOfSpeech id=\"posV\"><Name>v</Name></PartOfSpeech>",
            "<PartOfSpeech id=\"posV\"><Name>v</Name></PartOfSpeech><PartOfSpeech id=\"posN\"><Name>n</Name></PartOfSpeech>",
            1,
        );
        let x = x.replacen(
            "<AffixTemplate final=\"true\"><Name>t0</Name>",
            "<AffixTemplate final=\"true\" requiredPartsOfSpeech=\"posN\"><Name>t0</Name>",
            1,
        );
        assert!(binds(&x));
        let (analysed, _, _) = check_xml(x, required, &["ta"], 3);
        assert!(analysed >= 3, "{analysed}");
    }
}

#[test]
fn a_template_requirement_only_an_earlier_stratum_output_satisfies_loses_nothing() {
    for required in [false, true] {
        let s0 = stratum("unordered", vec![list_rule("", "m")], vec![]);
        let mut s1 = stratum(
            "unordered",
            vec![slot_rule("", "k"), slot_rule("", "s"), slot_rule("", "m")],
            vec![t(
                true,
                vec![(true, vec![0]), (false, vec![1]), (true, vec![2])],
            )],
        );
        s1.entries = vec!["ka"];
        let x = xml(&[s0, s1]).replacen(
            "<PartOfSpeech id=\"posV\"><Name>v</Name></PartOfSpeech>",
            "<PartOfSpeech id=\"posV\"><Name>v</Name></PartOfSpeech><PartOfSpeech id=\"posN\"><Name>n</Name></PartOfSpeech>",
            1,
        );
        let x = x.replacen(
            "<AffixTemplate final=\"true\"><Name>t0</Name>",
            "<AffixTemplate final=\"true\" requiredPartsOfSpeech=\"posN\"><Name>t0</Name>",
            1,
        );
        let x = typed(&x, 0, "posV", "posN");
        let x = typed(&x, 1, "posN", "posN");
        let x = typed(&x, 2, "posN", "posN");
        let x = typed(&x, 3, "posN", "posN");
        assert!(binds(&x));
        let (analysed, _, _) = check_xml(x, required, &["ta", "ka"], 3);
        assert!(analysed >= 1, "{analysed}");
    }
}

#[test]
fn a_linear_first_stratum_feeding_a_templated_unordered_one_loses_nothing() {
    for required in [false, true] {
        let s0 = stratum(
            "linear",
            vec![list_rule("", "m"), list_rule("k", "")],
            vec![],
        );
        let mut s1 = stratum(
            "unordered",
            vec![
                slot_rule("", "k"),
                slot_rule("", "s"),
                slot_rule("", "a"),
                list_rule("", "m"),
            ],
            vec![t(
                true,
                vec![(true, vec![0]), (false, vec![1]), (true, vec![2])],
            )],
        );
        s1.entries = vec!["ka"];
        let x = xml(&[s0, s1]);
        assert!(binds(&x));
        let (analysed, _, _) = check_xml(x, required, &["ta", "ka"], 3);
        assert!(analysed >= 1, "{analysed}");
    }
}

#[test]
fn a_partial_root_and_a_partial_rule_beside_a_three_slot_template_lose_nothing() {
    for required in [false, true] {
        let mut s = stratum(
            "unordered",
            vec![
                slot_rule("", "k"),
                slot_rule("", "s"),
                slot_rule("", "m"),
                list_rule("", "a"),
            ],
            three_slots(),
        );
        s.entries = vec!["ta", "ka"];
        let x = xml(&[s]);
        let partial_root = x.replacen(
            "<LexicalEntry id=\"e0\" ",
            "<LexicalEntry id=\"e0\" partial=\"true\" ",
            1,
        );
        let partial_rule = x.replacen(
            "<MorphologicalRule id=\"mr1\" ",
            "<MorphologicalRule id=\"mr1\" partial=\"true\" ",
            1,
        );
        let partial_pool_rule = x.replacen(
            "<MorphologicalRule id=\"mr3\" ",
            "<MorphologicalRule id=\"mr3\" partial=\"true\" ",
            1,
        );
        for x in [partial_root, partial_rule, partial_pool_rule] {
            assert!(binds(&x));
            check_xml(x, required, &["ta", "ka"], 3);
        }
    }
}
