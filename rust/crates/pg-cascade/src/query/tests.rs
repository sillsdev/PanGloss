//! Witnesses: a query stack built from source layers survives composition of untagged runs.
use super::super::{
    BuildMeter, Input, NfaBuilder, NfaLayer, Output, QueryAnswer, QueryCaps, Tag, TokenSet,
};
use super::{
    build_marked_query, with_query_screen, with_query_screen_fault, MarkFault, MarkSpec, QuerySet,
};
use crate::budget::Interrupt;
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

/// A table layer over two tokens from `(input, output)` pairs, untagged.
fn mapping(name: &str, pairs: &[(u32, u32)]) -> NfaLayer {
    let mut m = BuildMeter::default_limits();
    let mut b = NfaBuilder::new(name, 2, &mut m);
    let s = b.add_state(true).unwrap();
    b.set_start(s);
    for &(i, o) in pairs {
        b.add_arc(s, Input::Tok(i), Output::Tok(o), s, &[], 0, 0)
            .unwrap();
    }
    b.finish()
}

/// Two composable layers before the carrier and two after it.
fn composable_around_a_carrier() -> Vec<NfaLayer> {
    let lex = layers().remove(0);
    vec![
        lex,
        mapping("id", &[(0, 0), (1, 1)]),
        mapping("keep0", &[(0, 0), (1, 0)]),
        mapping("carrier", &[(0, 1), (1, 1)]),
        mapping("swap", &[(0, 1), (1, 0)]),
        mapping("a_only", &[(0, 1)]),
    ]
}

fn answers(ls: &[NfaLayer], changed: &[usize], caps: QueryCaps, fault: MarkFault) -> Vec<String> {
    let spec = MarkSpec {
        changed_layers: changed.to_vec(),
        ..MarkSpec::default()
    };
    with_query_screen_fault(ls, &spec, caps, fault, |q| {
        [[0].as_slice(), &[1], &[0, 0], &[1, 0]]
            .iter()
            .map(|w| format!("{:?}", q.answer(w)))
            .collect()
    })
}

fn uncomposed() -> QueryCaps {
    let mut caps = QueryCaps::default();
    caps.reduce.max_compose_states = 0;
    caps
}

/// The carrier sits between two composed runs, so its index in the built stack is not its source index.
#[test]
fn a_carrier_between_composed_runs_is_read_at_its_built_position() {
    use crate::layer::ScreenLayers;
    let ls = composable_around_a_carrier();
    let mut pinned = vec![false; ls.len()];
    pinned[3] = true;
    let built = ScreenLayers::build_pinned(&ls, QueryCaps::default().reduce, &pinned);
    assert_eq!(built.composed_runs(), &[(1, 2), (4, 5)]);
    assert_eq!(built.position(3), 2, "one layer folded before the carrier");
    assert!(built
        .composed_runs()
        .iter()
        .all(|&(first, last)| !(first..=last).contains(&3)));
    for changed in [&[3][..], &[2, 3], &[3, 4]] {
        let want = answers(&ls, changed, uncomposed(), MarkFault::None);
        let got = answers(&ls, changed, QueryCaps::default(), MarkFault::None);
        assert_eq!(got, want, "changed layers {changed:?}");
    }
}

#[test]
fn a_carrier_handed_over_at_its_source_index_is_caught() {
    let ls = composable_around_a_carrier();
    let want = answers(&ls, &[3], uncomposed(), MarkFault::None);
    let planted = std::panic::catch_unwind(|| {
        answers(
            &ls,
            &[3],
            QueryCaps::default(),
            MarkFault::SourceCarrierIndex,
        )
    });
    assert!(
        planted.map_or(true, |got| got != want),
        "the planted remap was not caught"
    );
}

#[test]
fn a_carrier_left_inside_a_composed_run_is_caught() {
    let ls = composable_around_a_carrier();
    let want = answers(&ls, &[3], uncomposed(), MarkFault::None);
    let planted = std::panic::catch_unwind(|| {
        answers(&ls, &[3], QueryCaps::default(), MarkFault::UnpinnedCarriers)
    });
    assert!(
        planted.map_or(true, |got| got != want),
        "the unpinned carrier was not caught"
    );
}

/// Queries of one set share one composed plain chain, and each reads it at its own carrier.
#[test]
fn queries_sharing_a_composed_chain_answer_as_each_would_alone() {
    let ls = composable_around_a_carrier();
    let words: [&[u32]; 4] = [&[0], &[1], &[0, 0], &[1, 0]];
    let specs: Vec<MarkSpec> = [&[3usize][..], &[2], &[4], &[1, 4]]
        .iter()
        .map(|c| MarkSpec {
            changed_layers: c.to_vec(),
            ..MarkSpec::default()
        })
        .collect();
    for caps in [uncomposed(), QueryCaps::default()] {
        let members = specs
            .iter()
            .map(|s| build_marked_query(&ls, s, caps, &Interrupt::never()).unwrap())
            .collect();
        let mut set = QuerySet::new(&ls, caps, members);
        for w in words {
            let together = set.answer(w, |_| true);
            for (i, spec) in specs.iter().enumerate() {
                let alone = with_query_screen(&ls, spec, uncomposed(), |q| q.answer(w));
                assert_eq!(together[i], Some(alone), "query {i}, word {w:?}");
            }
        }
    }
}
