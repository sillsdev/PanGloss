//! Witnesses: a query stack built from source layers survives composition of untagged runs.
use super::super::{
    BuildMeter, Input, NfaBuilder, NfaLayer, Output, QueryAnswer, QueryCaps, Tag, TokenSet,
};
use super::{with_query_screen, with_query_screen_fault, MarkFault, MarkSpec};
fn layers() -> Vec<NfaLayer> {
    let mut m = BuildMeter::default_limits();
    // L0 lexicon: emits `a` tagged root 0.
    let mut b = NfaBuilder::new("lex", 2, &mut m);
    let s0 = b.add_state(false).unwrap();
    let s1 = b.add_state(true).unwrap();
    b.set_start(s0);
    b.add_arc(s0, Input::Eps, Output::Tok(0), s1, &[Tag::root(0)], 0, 0)
        .unwrap();
    let l0 = b.finish();
    let mut m = BuildMeter::default_limits();
    // P1 identity, untagged.
    let mut b = NfaBuilder::new("p1", 2, &mut m);
    let s = b.add_state(true).unwrap();
    b.set_start(s);
    let all = b.add_set(TokenSet::full(2)).unwrap();
    b.add_arc(s, Input::Class(all), Output::Same, s, &[], 0, 0)
        .unwrap();
    let p1 = b.finish();
    let mut m = BuildMeter::default_limits();
    // P2 a -> b, untagged.
    let mut b = NfaBuilder::new("p2", 2, &mut m);
    let s = b.add_state(true).unwrap();
    b.set_start(s);
    b.add_arc(s, Input::Tok(0), Output::Tok(1), s, &[], 0, 0)
        .unwrap();
    b.add_arc(s, Input::Tok(1), Output::Tok(1), s, &[], 0, 0)
        .unwrap();
    let p2 = b.finish();
    let mut m = BuildMeter::default_limits();
    // L3 identity, tagged with rule 0 on `b`.
    let mut b = NfaBuilder::new("l3", 2, &mut m);
    let s = b.add_state(true).unwrap();
    b.set_start(s);
    b.add_arc(s, Input::Tok(0), Output::Tok(0), s, &[], 0, 0)
        .unwrap();
    b.add_arc(s, Input::Tok(1), Output::Tok(1), s, &[Tag::rule(0)], 0, 0)
        .unwrap();
    let l3 = b.finish();
    vec![l0, p1, p2, l3]
}

#[test]
fn phonological_query_on_the_changing_layer_is_maybe() {
    let ls = layers();
    let spec = MarkSpec {
        changed_layers: vec![2],
        ..MarkSpec::default()
    };
    let got = with_query_screen(&ls, &spec, QueryCaps::default(), |q| q.answer(&[1]));
    assert_eq!(
        got,
        QueryAnswer::Maybe,
        "P2 changed a to b in the only derivation of `b`"
    );
}

/// P2 turns every `a` into `b`; delete P2 and `a` is a word, so the query is `maybe` for `a` (#728).
#[test]
fn a_phonological_query_marks_the_word_the_rule_could_have_fired_on() {
    let ls = layers();
    let spec = MarkSpec {
        changed_layers: vec![2],
        ..MarkSpec::default()
    };
    let got = with_query_screen(&ls, &spec, QueryCaps::default(), |q| q.answer(&[0]));
    assert_eq!(got, QueryAnswer::Maybe);
}

#[test]
fn a_phonological_query_without_its_skip_track_misses_the_word_the_rule_could_have_fired_on() {
    let ls = layers();
    let spec = MarkSpec {
        changed_layers: vec![2],
        ..MarkSpec::default()
    };
    let got = with_query_screen_fault(
        &ls,
        &spec,
        QueryCaps::default(),
        MarkFault::NoSkipTrack,
        |q| q.answer(&[0]),
    );
    assert_eq!(got, QueryAnswer::No, "the planted defect is the old answer");
}

#[test]
fn rule_query_on_the_last_layer_is_maybe() {
    let ls = layers();
    let mut spec = MarkSpec::default();
    spec.tags.insert(Tag::rule(0));
    let got = with_query_screen(&ls, &spec, QueryCaps::default(), |q| q.answer(&[1]));
    assert_eq!(got, QueryAnswer::Maybe);
}

#[test]
fn a_query_over_its_table_budget_is_undecided_never_no() {
    let ls = layers();
    let spec = MarkSpec {
        changed_layers: vec![2],
        ..MarkSpec::default()
    };
    let caps = QueryCaps {
        total_table_bytes: 1,
        ..QueryCaps::default()
    };
    let got = with_query_screen(&ls, &spec, caps, |q| q.answer(&[1]));
    assert!(matches!(got, QueryAnswer::Undecided(_)), "{got:?}");
}

#[test]
fn two_part_answers_combine_maybe_over_undecided_over_no() {
    use super::QueryReason;
    let u = || QueryAnswer::Undecided(QueryReason::Build);
    assert_eq!(QueryAnswer::No.or(QueryAnswer::No), QueryAnswer::No);
    assert_eq!(QueryAnswer::No.or(QueryAnswer::Maybe), QueryAnswer::Maybe);
    assert_eq!(u().or(QueryAnswer::Maybe), QueryAnswer::Maybe);
    assert_eq!(QueryAnswer::Maybe.or(u()), QueryAnswer::Maybe);
    assert_eq!(QueryAnswer::No.or(u()), u());
    assert_eq!(u().or(QueryAnswer::No), u());
}

#[test]
fn carriers_over_equal_layers_answer_as_each_would_alone() {
    let mut ls = layers();
    let l3 = ls[3].clone();
    ls.extend([l3.clone(), l3]);
    let mut spec = MarkSpec::default();
    spec.tags.insert(Tag::rule(0));
    let (one, three) = (
        with_query_screen(&layers(), &spec, QueryCaps::default(), |q| {
            (q.answer(&[1]), q.answer(&[0]), q.stats().table_bytes)
        }),
        with_query_screen(&ls, &spec, QueryCaps::default(), |q| {
            assert_eq!(q.carriers(), 3);
            (q.answer(&[1]), q.answer(&[0]), q.stats().table_bytes / 3)
        }),
    );
    assert_eq!(one.0, QueryAnswer::Maybe);
    assert_eq!((one.0, one.1), (three.0, three.1));
    assert!(three.2 > 0);
}
