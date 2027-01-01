//! Witnesses: a query stack built from source layers survives composition of untagged runs.
use super::super::{
    BuildMeter, Input, NfaBuilder, NfaLayer, Output, QueryAnswer, QueryCaps, Tag, TokenSet,
};
use super::{
    build_marked_query, with_query_screen, with_query_screen_fault, MarkFault, MarkSpec, QueryBase,
    QuerySet,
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

fn changed(layers: &[usize]) -> MarkSpec {
    MarkSpec {
        changed_layers: layers.to_vec(),
        ..MarkSpec::default()
    }
}

fn root_mark() -> MarkSpec {
    let mut spec = MarkSpec::default();
    spec.tags.insert(Tag::root(0));
    spec
}

fn rule_mark() -> MarkSpec {
    let mut spec = MarkSpec::default();
    spec.tags.insert(Tag::rule(0));
    spec
}

/// Each query of `specs` answered inside one set, on composed and uncomposed layers, equals the query alone on uncomposed layers; `wanted` picks the members asked.
fn set_equals_alone(
    ls: &[NfaLayer],
    specs: &[MarkSpec],
    caps: QueryCaps,
    wanted: impl Fn(usize) -> bool,
) -> Vec<Option<QueryAnswer>> {
    let words: [&[u32]; 5] = [&[0], &[1], &[0, 0], &[1, 0], &[1, 1, 0]];
    let mut seen = Vec::new();
    for set_caps in [uncomposed_with(caps), caps] {
        let members = specs
            .iter()
            .map(|s| build_marked_query(ls, s, set_caps, &Interrupt::never()).unwrap())
            .collect();
        let mut set = QuerySet::new(ls, set_caps, members);
        for w in words {
            let together = set.answer(w, &wanted);
            for (i, spec) in specs.iter().enumerate() {
                let alone = wanted(i)
                    .then(|| with_query_screen(ls, spec, uncomposed_with(caps), |q| q.answer(w)));
                assert_eq!(together[i], alone, "query {i}, word {w:?}");
            }
            seen.extend(together);
        }
    }
    seen
}

fn uncomposed_with(mut caps: QueryCaps) -> QueryCaps {
    caps.reduce.max_compose_states = 0;
    caps
}

/// Queries of one set share one composed plain chain, and each reads it at its own carrier.
#[test]
fn queries_sharing_a_composed_chain_answer_as_each_would_alone() {
    let ls = composable_around_a_carrier();
    let specs: Vec<MarkSpec> = [&[3usize][..], &[2], &[4], &[1, 4]]
        .iter()
        .map(|c| changed(c))
        .collect();
    set_equals_alone(&ls, &specs, QueryCaps::default(), |_| true);
}

#[test]
fn a_set_with_a_layer_zero_carrier_and_a_deep_one_reads_each_at_its_own_layer() {
    let ls = composable_around_a_carrier();
    let specs = [root_mark(), changed(&[3])];
    let seen = set_equals_alone(&ls, &specs, QueryCaps::default(), |_| true);
    assert!(seen.contains(&Some(QueryAnswer::Maybe)));
}

#[test]
fn a_set_with_a_last_layer_carrier_and_a_layer_zero_carrier() {
    let ls = composable_around_a_carrier();
    let last = ls.len() - 1;
    set_equals_alone(
        &ls,
        &[changed(&[last]), root_mark()],
        QueryCaps::default(),
        |_| true,
    );
}

#[test]
fn a_set_of_overlapping_adjacent_carriers() {
    let ls = composable_around_a_carrier();
    set_equals_alone(
        &ls,
        &[changed(&[2, 3]), changed(&[3, 4])],
        QueryCaps::default(),
        |_| true,
    );
}

#[test]
fn a_set_answers_only_the_members_asked() {
    let ls = composable_around_a_carrier();
    let specs = [changed(&[1]), changed(&[5])];
    let second = set_equals_alone(&ls, &specs, QueryCaps::default(), |m| m == 1);
    assert!(second.iter().step_by(2).all(Option::is_none));
    let first = set_equals_alone(&ls, &specs, QueryCaps::default(), |m| m == 0);
    assert!(first.iter().skip(1).step_by(2).all(Option::is_none));
    let none = set_equals_alone(&ls, &specs, QueryCaps::default(), |_| false);
    assert!(none.iter().all(Option::is_none));
}

#[test]
fn a_set_over_a_repeated_unit_with_a_carrier_in_it() {
    let mut ls = layers();
    let l3 = ls[3].clone();
    ls.extend(std::iter::repeat_n(l3, 5));
    let specs = [rule_mark(), root_mark(), changed(&[2])];
    set_equals_alone(&ls, &specs, QueryCaps::default(), |_| true);
}

#[test]
fn a_set_with_a_refused_member_answers_the_live_one_as_it_would_alone() {
    let ls = composable_around_a_carrier();
    let live = changed(&[3]);
    let carrierless = changed(&[]);
    let refused_caps = QueryCaps {
        total_table_bytes: 1,
        ..QueryCaps::default()
    };
    let refused = build_marked_query(&ls, &live, refused_caps, &Interrupt::never()).unwrap();
    let members = vec![
        refused,
        build_marked_query(&ls, &live, QueryCaps::default(), &Interrupt::never()).unwrap(),
        build_marked_query(&ls, &carrierless, QueryCaps::default(), &Interrupt::never()).unwrap(),
    ];
    let mut set = QuerySet::new(&ls, QueryCaps::default(), members);
    let alone = with_query_screen(&ls, &live, QueryCaps::default(), |q| q.answer(&[1]));
    let got = set.answer(&[1], |_| true);
    assert!(matches!(got[0], Some(QueryAnswer::Undecided(_))), "{got:?}");
    assert_eq!(got[1], Some(alone));
    assert_eq!(got[2], Some(QueryAnswer::No));
}

#[test]
fn a_cap_hit_in_the_shared_chain_is_undecided_for_every_carrier_below_it() {
    let ls = composable_around_a_carrier();
    let mut caps = QueryCaps::default();
    caps.screen.max_steps = 1;
    let specs = [root_mark(), changed(&[3])];
    let seen = set_equals_alone(&ls, &specs, caps, |_| true);
    assert!(
        seen.iter()
            .flatten()
            .any(|a| matches!(a, QueryAnswer::Undecided(_))),
        "{seen:?}"
    );
    assert!(!seen.contains(&Some(QueryAnswer::No)), "{seen:?}");
}

#[test]
fn query_base_shares_plain_tables_and_matches_single_query_answers() {
    let ls = composable_around_a_carrier();
    let specs = [
        root_mark(),
        rule_mark(),
        changed(&[2]),
        changed(&[3]),
        changed(&[4]),
        changed(&[1, 4]),
        changed(&[]),
    ];
    let base = QueryBase::new(&ls, QueryCaps::default(), &Interrupt::never()).unwrap();
    let members: Vec<_> = specs
        .iter()
        .map(|s| base.build_query(s, &Interrupt::never()).unwrap())
        .collect();
    let alone_built: Vec<_> = specs
        .iter()
        .map(|s| build_marked_query(&ls, s, QueryCaps::default(), &Interrupt::never()).unwrap())
        .collect();
    for (i, (shared, alone)) in members.iter().zip(&alone_built).enumerate() {
        assert_eq!(shared.table_bytes(), alone.table_bytes(), "query {i}");
        assert_eq!(shared.carriers(), alone.carriers(), "query {i}");
        assert_eq!(shared.refusal(), alone.refusal(), "query {i}");
    }
    let mut set = base.build_set(members);
    let cached_after_set = base.cached_table_count();
    assert!(
        cached_after_set <= ls.len() * 2,
        "shared base should reuse plain tables across all queries and QuerySet: {cached_after_set}"
    );
    let words: [&[u32]; 5] = [&[0], &[1], &[0, 0], &[1, 0], &[1, 1, 0]];
    for w in words {
        let got = set.answer(w, |_| true);
        for (i, spec) in specs.iter().enumerate() {
            let alone = with_query_screen(&ls, spec, QueryCaps::default(), |q| q.answer(w));
            assert_eq!(got[i], Some(alone), "query {i}, word {w:?}");
        }
    }
    assert_eq!(
        base.cached_table_count(),
        cached_after_set,
        "answering words builds no new tables"
    );

    let cancel = Interrupt::from_poll(|| Some(super::InterruptReason::Cancelled));
    assert_eq!(
        QueryBase::new(&ls, QueryCaps::default(), &cancel).err(),
        Some(super::InterruptReason::Cancelled)
    );
    assert_eq!(
        base.build_query(&specs[0], &cancel).err(),
        Some(super::InterruptReason::Cancelled)
    );

    let tiny = QueryCaps {
        total_table_bytes: 1,
        ..QueryCaps::default()
    };
    let refused_base = QueryBase::new(&ls, tiny, &Interrupt::never()).unwrap();
    let refused_member = refused_base
        .build_query(&changed(&[3]), &Interrupt::never())
        .unwrap();
    let mut refused_set = refused_base.build_set(vec![refused_member]);
    assert!(matches!(
        refused_set.answer(&[1], |_| true)[0],
        Some(QueryAnswer::Undecided(_))
    ));
}

#[test]
fn answer_masked_skips_non_skip_queries_on_plain_no_and_keeps_skip_and_refused() {
    let ls = layers();
    let caps = QueryCaps::default();
    let base = QueryBase::new(&ls, caps, &Interrupt::never()).unwrap();

    // Word &[0] (`a`) is plain-no because P2 rewrites `a` -> `b`; word &[1] (`b`) is plain-yes.
    let mut non_skip_set = base.build_set(vec![
        base.build_query(&rule_mark(), &Interrupt::never()).unwrap(),
        base.build_query(&root_mark(), &Interrupt::never()).unwrap(),
    ]);
    let skipped = non_skip_set.answer_masked(&[0], |_| true, true);
    assert_eq!(skipped, vec![Some(QueryAnswer::No), Some(QueryAnswer::No)]);
    assert_eq!(
        non_skip_set.plain_stats().preimages,
        0,
        "plain trace is skipped when all wanted queries are non-skip on plain-no"
    );
    assert_eq!(non_skip_set.member(0).stats().preimages, 0);
    assert_eq!(non_skip_set.member(1).stats().preimages, 0);

    let yes_word = non_skip_set.answer_masked(&[1], |_| true, false);
    assert_eq!(
        yes_word,
        vec![Some(QueryAnswer::Maybe), Some(QueryAnswer::Maybe)]
    );
    assert!(non_skip_set.member(0).stats().preimages > 0);

    // A query with `changed_layers` (skip track) and a refused query keep exact behavior on plain-no.
    let refused_caps = QueryCaps {
        total_table_bytes: 1,
        ..caps
    };
    let refused =
        build_marked_query(&ls, &changed(&[2]), refused_caps, &Interrupt::never()).unwrap();
    let mut mixed_set = base.build_set(vec![
        base.build_query(&rule_mark(), &Interrupt::never()).unwrap(),
        base.build_query(&changed(&[2]), &Interrupt::never())
            .unwrap(),
        refused,
    ]);
    let mixed = mixed_set.answer_masked(&[0], |_| true, true);
    assert_eq!(mixed[0], Some(QueryAnswer::No));
    assert_eq!(mixed_set.member(0).stats().preimages, 0);
    assert_eq!(mixed[1], Some(QueryAnswer::Maybe));
    assert!(
        matches!(mixed[2], Some(QueryAnswer::Undecided(_))),
        "{mixed:?}"
    );
}

#[test]
fn shared_scratch_queryset_and_fork_match_standalone_answers() {
    let ls = layers();
    let specs = [
        root_mark(),
        rule_mark(),
        changed(&[2]),
        changed(&[3]),
        MarkSpec::default(),
    ];
    let caps = QueryCaps::default();
    let base = QueryBase::new(&ls, caps, &Interrupt::never()).unwrap();
    let members: Vec<_> = specs
        .iter()
        .map(|s| base.build_query(s, &Interrupt::never()).unwrap())
        .collect();
    let mut set = base.build_set(members);
    let mut fork = set.fork();
    let words: [&[u32]; 7] = [
        &[0],
        &[1],
        &[0, 0],
        &[0, 1],
        &[1, 0],
        &[1, 1, 0],
        &[0, 1, 1],
    ];
    for w in words {
        let got_main = set.answer(w, |_| true);
        let got_fork = fork.answer(w, |_| true);
        assert_eq!(got_main, got_fork, "fork mismatch on word {w:?}");
        for (i, spec) in specs.iter().enumerate() {
            let alone = with_query_screen(&ls, spec, caps, |q| q.answer(w));
            assert_eq!(got_main[i], Some(alone), "query {i}, word {w:?}");
        }
    }
    set.absorb(&fork);
    assert_eq!(
        set.member(0).stats().preimages,
        fork.member(0).stats().preimages * 2
    );
}

#[test]
fn queryset_table_bytes_counts_distinct_arc_tables() {
    let ls = layers();
    let specs = [root_mark(), rule_mark(), changed(&[2])];
    let base = QueryBase::new(&ls, QueryCaps::default(), &Interrupt::never()).unwrap();
    let members: Vec<_> = specs
        .iter()
        .map(|s| base.build_query(s, &Interrupt::never()).unwrap())
        .collect();
    let naive_sum: u64 = members.iter().map(super::MarkedQuery::table_bytes).sum();
    let set = base.build_set(members);
    let distinct = set.table_bytes();
    assert!(
        distinct > 0 && distinct < naive_sum + set.plain_stats().table_bytes,
        "shared plain tables should not be counted once per member: distinct={distinct}, naive={naive_sum}, plain={}",
        set.plain_stats().table_bytes
    );
}

#[test]
fn shared_tables_reuses_session_allocations_and_excludes_them_from_unique_bytes() {
    let ls = layers();
    let caps = QueryCaps::default();
    let reduced = crate::ScreenLayers::build(&ls, caps.reduce);
    let session_screen = crate::screen::Screen::new(&reduced.refs(), caps.screen);
    let shared = std::sync::Arc::new(session_screen.shared_tables());
    assert!(!shared.is_empty());

    let base =
        QueryBase::new_with_shared(&ls, None, Some(shared.clone()), caps, &Interrupt::never())
            .unwrap();
    let specs = [root_mark(), rule_mark(), changed(&[2])];
    let members: Vec<_> = specs
        .iter()
        .map(|s| base.build_query(s, &Interrupt::never()).unwrap())
        .collect();
    let mut set = base.build_set(members);

    let total = set.table_bytes();
    let unique = set.unique_table_bytes(Some(&shared));
    assert!(
        unique < total,
        "shared session tables must be excluded from unique bytes: unique={unique}, total={total}"
    );
    assert_eq!(set.unique_table_bytes(None), total);

    for w in [&[0u32][..], &[1], &[0, 1], &[1, 0]] {
        let got = set.answer(w, |_| true);
        for (i, spec) in specs.iter().enumerate() {
            let alone = with_query_screen(&ls, spec, caps, |q| q.answer(w));
            assert_eq!(got[i], Some(alone), "query {i}, word {w:?}");
        }
    }
}

/// Forces `Quotient` (`max_states = 0, max_work = large`) or `Raw` (`max_states = 0, max_work = 0`).
fn caps_for_reduction(kind: &str) -> QueryCaps {
    let mut caps = QueryCaps::default();
    caps.reduce.max_states = 0;
    caps.reduce.max_compose_states = 0;
    if kind == "raw" {
        caps.reduce.max_work = 0;
    }
    caps
}

/// Bisimilar raw states `s1` (marked) and `s2` (unmarked) merge in `Quotient`; copy 0 stays raw and bridges via `block[to]`.
#[test]
fn split_carrier_on_quotient_and_raw_layers_matches_standalone_including_bisimilar_blocks() {
    use crate::layer::Reduction;

    let mut m = BuildMeter::default_limits();
    let mut b = NfaBuilder::new("bisim_lex", 4, &mut m);
    let s0 = b.add_state(false).unwrap();
    let s1 = b.add_state(false).unwrap();
    let s2 = b.add_state(false).unwrap();
    let fin = b.add_state(true).unwrap();
    let dead = b.add_state(false).unwrap();
    b.set_start(s0);
    let mut cls = TokenSet::new(4);
    cls.insert(0);
    cls.insert(1);
    let cls_id = b.add_set(cls).unwrap();
    let img_id = b.add_image(vec![1, 0, 2, 3]).unwrap();
    // Two paths into bisimilar states `s1` (via token 0) and `s2` (via token 1).
    b.add_arc(s0, Input::Eps, Output::Tok(0), s1, &[], 0, 0)
        .unwrap();
    b.add_arc(s0, Input::Eps, Output::Tok(1), s2, &[], 0, 0)
        .unwrap();
    // `s1` and `s2` share identical pair arcs so Quotient merges them; only `s1` carries `Tag::root(1)`.
    b.add_arc(s1, Input::Eps, Output::Tok(2), fin, &[Tag::root(1)], 0, 0)
        .unwrap();
    b.add_arc(s2, Input::Eps, Output::Tok(2), fin, &[], 0, 0)
        .unwrap();
    // Mirror the `Class+Image` arc on `s2` (untagged) so `s1` and `s2` stay bisimilar for `Quotient`.
    b.add_arc(
        s1,
        Input::Class(cls_id),
        Output::Image(img_id),
        fin,
        &[Tag::nonhead(9)],
        0,
        0,
    )
    .unwrap();
    b.add_arc(
        s2,
        Input::Class(cls_id),
        Output::Image(img_id),
        fin,
        &[],
        0,
        0,
    )
    .unwrap();
    b.add_arc(s0, Input::Eps, Output::Tok(3), dead, &[Tag::root(99)], 0, 0)
        .unwrap();
    let lex_layer = b.finish();

    // Deeper layer with bisimilar states, class/same/image arcs, and a rule tag.
    let mut m = BuildMeter::default_limits();
    let mut b = NfaBuilder::new("bisim_mid", 4, &mut m);
    let a0 = b.add_state(true).unwrap();
    let a1 = b.add_state(true).unwrap();
    let a2 = b.add_state(true).unwrap();
    b.set_start(a0);
    let all = b.add_set(TokenSet::full(4)).unwrap();
    b.add_arc(a0, Input::Tok(0), Output::Tok(0), a1, &[], 0, 0)
        .unwrap();
    b.add_arc(a0, Input::Tok(1), Output::Tok(1), a2, &[], 0, 0)
        .unwrap();
    b.add_arc(a1, Input::Tok(2), Output::Tok(3), a1, &[Tag::rule(5)], 0, 0)
        .unwrap();
    b.add_arc(a2, Input::Tok(2), Output::Tok(3), a2, &[], 0, 0)
        .unwrap();
    b.add_arc(a1, Input::Class(all), Output::Same, a1, &[], 0, 0)
        .unwrap();
    b.add_arc(a2, Input::Class(all), Output::Same, a2, &[], 0, 0)
        .unwrap();
    let mid_layer = b.finish();

    let ls = vec![lex_layer, mid_layer];
    let mut specs = vec![MarkSpec::default()];
    specs[0].tags.insert(Tag::root(1));
    let nh = MarkSpec {
        any_nonhead: true,
        ..MarkSpec::default()
    };
    specs.push(nh);
    let mut dead_mark = MarkSpec::default();
    dead_mark.tags.insert(Tag::root(99));
    specs.push(dead_mark);
    let mut rule5 = MarkSpec::default();
    rule5.tags.insert(Tag::rule(5));
    specs.push(rule5);
    let mut missing = MarkSpec::default();
    missing.tags.insert(Tag::root(777));
    specs.push(missing);

    let words: [&[u32]; 7] = [&[0, 2], &[1, 2], &[0, 3], &[1, 3], &[0, 1], &[0, 0], &[3]];

    for kind in ["quotient", "raw"] {
        let caps = caps_for_reduction(kind);
        let expected_red = if kind == "quotient" {
            Reduction::Quotient
        } else {
            Reduction::Raw
        };
        assert_eq!(ls[0].reduced(caps.reduce).reduction(), expected_red);
        assert_eq!(ls[1].reduced(caps.reduce).reduction(), expected_red);

        let reduced = crate::ScreenLayers::build(&ls, caps.reduce);
        let session_screen = crate::screen::Screen::new(&reduced.refs(), caps.screen);
        let shared = std::sync::Arc::new(session_screen.shared_tables());
        let base =
            QueryBase::new_with_shared(&ls, None, Some(shared.clone()), caps, &Interrupt::never())
                .unwrap();
        let members: Vec<_> = specs
            .iter()
            .map(|s| base.build_query(s, &Interrupt::never()).unwrap())
            .collect();
        // Dead marked arc stays a carrier (answering `No`), missing tag has 0 carriers.
        assert_eq!(members[2].carriers(), 1, "{kind}: dead marked arc");
        assert_eq!(members[4].carriers(), 0, "{kind}: missing tag");

        let mut set = base.build_set(members);
        for w in words {
            let got = set.answer(w, |_| true);
            for (i, spec) in specs.iter().enumerate() {
                let want = with_query_screen(&ls, spec, caps, |q| q.answer(w));
                assert_eq!(got[i], Some(want), "{kind} query {i} word {w:?}");
            }
        }
        // `0,2` crosses marked `s1` -> `Maybe`; `1,2` only crosses unmarked `s2` -> `No`.
        assert_eq!(set.answer(&[0, 2], |i| i == 0)[0], Some(QueryAnswer::Maybe));
        assert_eq!(set.answer(&[1, 2], |i| i == 0)[0], Some(QueryAnswer::No));
        // `0,3` uses `s1` then `rule(5)` -> `Maybe`; `1,3` only uses `s2` -> `No`.
        assert_eq!(set.answer(&[0, 3], |i| i == 3)[3], Some(QueryAnswer::Maybe));
        assert_eq!(set.answer(&[1, 3], |i| i == 3)[3], Some(QueryAnswer::No));
        // Dead marked arc always answers `No`.
        assert_eq!(set.answer(&[3], |i| i == 2)[2], Some(QueryAnswer::No));

        // Copy-1 base tables are shared with `SharedTables` and excluded from unique bytes.
        let total = set.table_bytes();
        let unique = set.unique_table_bytes(Some(&shared));
        assert!(
            unique < total,
            "{kind}: shared copy-1 must be excluded from unique bytes (unique={unique}, total={total})"
        );

        // Tight byte budget must still refuse cleanly (`Undecided`, never `No`).
        let tiny = QueryCaps {
            total_table_bytes: 1,
            ..caps
        };
        let refused_base = QueryBase::new(&ls, tiny, &Interrupt::never()).unwrap();
        let refused_member = refused_base
            .build_query(&specs[0], &Interrupt::never())
            .unwrap();
        let mut refused_set = refused_base.build_set(vec![refused_member]);
        assert!(matches!(
            refused_set.answer(&[0, 2], |_| true)[0],
            Some(QueryAnswer::Undecided(_))
        ));
    }
}

#[test]
fn query_base_with_sites_extra_top_and_repeated_split_blocks_matches_standalone() {
    let mut m = BuildMeter::default_limits();
    let mut b = NfaBuilder::new("sites", 2, &mut m);
    let s = b.add_state(false).unwrap();
    let f = b.add_state(true).unwrap();
    b.set_start(s);
    b.add_arc(s, Input::Tok(0), Output::Same, f, &[], 0, 0)
        .unwrap();
    let sites = b.finish();

    let mut ls = layers();
    ls[2] = ls[2].clone().with_sites(sites);
    let l3_rule = ls[3].clone();
    ls.extend(std::iter::repeat_n(l3_rule, 4));

    let mut m = BuildMeter::default_limits();
    let mut b = NfaBuilder::new("extra_top", 2, &mut m);
    let es0 = b.add_state(false).unwrap();
    let es1 = b.add_state(true).unwrap();
    b.set_start(es0);
    b.add_arc(
        es0,
        Input::Eps,
        Output::Tok(1),
        es1,
        &[Tag::root(42), Tag::nonhead(42)],
        0,
        0,
    )
    .unwrap();
    let extra_top = b.finish();

    let mut supplied = MarkSpec::default();
    supplied.tags.insert(Tag::root(42));
    let nh = MarkSpec {
        any_nonhead: true,
        ..MarkSpec::default()
    };
    let specs = [root_mark(), rule_mark(), changed(&[2]), supplied, nh];
    for caps in [QueryCaps::default(), caps_for_reduction("raw")] {
        let base =
            QueryBase::new_with_extra(&ls, Some(&extra_top), caps, &Interrupt::never()).unwrap();
        let members: Vec<_> = specs
            .iter()
            .map(|s| base.build_query(s, &Interrupt::never()).unwrap())
            .collect();
        let mut set = base.build_set(members);
        assert_eq!(set.answer(&[1], |i| i == 3)[3], Some(QueryAnswer::Maybe));
        assert_eq!(set.answer(&[1], |i| i == 4)[4], Some(QueryAnswer::Maybe));
        assert_eq!(set.answer(&[0], |i| i == 2)[2], Some(QueryAnswer::Maybe));
        // Non-extra queries still match standalone on the base stack.
        for (i, spec) in specs[..3].iter().enumerate() {
            for w in [&[0u32][..], &[1]] {
                let want = with_query_screen(&ls, spec, caps, |q| q.answer(w));
                assert_eq!(set.answer(w, |j| j == i)[i], Some(want));
            }
        }
    }
}

#[test]
fn query_engine_magg_matches_direct_across_quotient_raw_and_skip_queries() {
    use crate::query_engine::{BitSet, QueryEngine, QueryEngineConfig, QueryPass, QueryTask};

    let mut ls = layers();
    let l3 = ls[3].clone();
    ls.push(l3);
    let w0 = [0u32];
    let w1 = [1u32];
    let words = [Some(&w0[..]), Some(&w1[..])];
    let needs = BitSet::filled(words.len(), true);
    let tasks: Vec<QueryTask> = [
        root_mark(),
        rule_mark(),
        changed(&[2]),
        {
            let mut s = MarkSpec::default();
            s.tags.insert(Tag::root(999));
            s
        },
        {
            let mut s = MarkSpec::default();
            s.tags.insert(Tag::rule(0));
            s.tags.insert(Tag::root(0));
            s
        },
    ]
    .into_iter()
    .map(|mark| QueryTask {
        passes: vec![QueryPass {
            mark,
            needs: needs.clone(),
        }],
    })
    .collect();

    for caps in [
        QueryCaps::default(),
        caps_for_reduction("quotient"),
        caps_for_reduction("raw"),
    ] {
        let direct = QueryEngine::run(
            &ls,
            &words,
            &tasks,
            &[false, false],
            QueryEngineConfig::default()
                .with_caps(caps)
                .with_skip_magg(true),
            &Interrupt::never(),
        );
        for threads in [1, 2] {
            let with_magg = QueryEngine::run(
                &ls,
                &words,
                &tasks,
                &[false, false],
                QueryEngineConfig::default()
                    .with_caps(caps)
                    .with_threads(threads),
                &Interrupt::never(),
            );
            assert!(with_magg.stopped.is_none());
            for (got, want) in with_magg.queries.iter().zip(&direct.queries) {
                assert_eq!(got.answers, want.answers, "threads={threads}");
                assert_eq!(got.pass_counts, want.pass_counts, "threads={threads}");
            }
        }
    }
}

#[test]
fn query_base_indexed_build_matches_standalone_on_large_lexicon() {
    let roots: Vec<Vec<u32>> = (0..20_000u32)
        .map(|i| (0..5).map(|d| i / 8u32.pow(d) % 8).collect())
        .collect();
    let mut m = BuildMeter::default_limits();
    let mut b = NfaBuilder::new("Lex20k", 8, &mut m);
    let start = b.add_state(false).unwrap();
    b.set_start(start);
    let end = b.add_state(true).unwrap();
    let mut children = std::collections::HashMap::new();
    for (i, root) in roots.iter().enumerate() {
        let mut at = start;
        for &t in root {
            at = *children.entry((at, t)).or_insert_with(|| {
                let next = b.add_state(false).unwrap();
                b.add_arc(at, Input::Eps, Output::Tok(t), next, &[], 0, 0)
                    .unwrap();
                next
            });
        }
        b.add_arc(
            at,
            Input::Eps,
            Output::Eps,
            end,
            &[Tag::root(i as u32)],
            0,
            0,
        )
        .unwrap();
    }
    let lex = b.finish();
    let mut m = BuildMeter::default_limits();
    let mut b = NfaBuilder::new("id", 8, &mut m);
    let s = b.add_state(true).unwrap();
    b.set_start(s);
    let all = b.add_set(TokenSet::full(8)).unwrap();
    b.add_arc(s, Input::Class(all), Output::Same, s, &[], 0, 0)
        .unwrap();
    let id = b.finish();
    let ls = vec![lex, id];
    let specs: Vec<MarkSpec> = (0..10u32)
        .map(|k| {
            let mut s = MarkSpec::default();
            s.tags.insert(Tag::root(k * 1_999));
            s
        })
        .collect();
    let caps = QueryCaps::default();
    let t_base = std::time::Instant::now();
    let base = QueryBase::new(&ls, caps, &Interrupt::never()).unwrap();
    let t_queries = std::time::Instant::now();
    let members: Vec<_> = specs
        .iter()
        .map(|s| base.build_query(s, &Interrupt::never()).unwrap())
        .collect();
    let indexed_ms = t_queries.elapsed().as_secs_f64() * 1000.0;
    let base_init_ms = (t_queries - t_base).as_secs_f64() * 1000.0;
    let t_alone = std::time::Instant::now();
    let alone_built: Vec<_> = specs
        .iter()
        .map(|s| build_marked_query(&ls, s, caps, &Interrupt::never()).unwrap())
        .collect();
    let alone_ms = t_alone.elapsed().as_secs_f64() * 1000.0;
    eprintln!(
        "20k-root Lex 10 queries: QueryBase init={base_init_ms:.2}ms, indexed build={indexed_ms:.2}ms, standalone build={alone_ms:.2}ms"
    );
    let mut set = base.build_set(members);
    let mut alone_set = QuerySet::new(&ls, caps, alone_built);
    for w in [&roots[0][..], &roots[1_999][..], &roots[17_991][..]] {
        let got = set.answer(w, |_| true);
        let want = alone_set.answer(w, |_| true);
        assert_eq!(got, want, "word {w:?}");
    }
    assert_eq!(
        set.answer(&roots[1_999][..], |_| true)[1],
        Some(QueryAnswer::Maybe)
    );
    assert_eq!(
        set.answer(&roots[1_999][..], |_| true)[0],
        Some(QueryAnswer::No)
    );
}

#[test]
fn table_cache_upgrades_and_reuses_state_map_after_plain_read() {
    let ls = layers();
    let caps = caps_for_reduction("raw");
    let red = ls[0].reduced(caps.reduce);
    let cache = crate::screen::shared::TableCache::new(caps.screen.max_bytes);
    let plain = cache
        .get_base(0, &red, caps.screen.max_bytes, false)
        .unwrap();
    assert!(plain.state_map.is_none());
    let first = cache
        .get_base(0, &red, caps.screen.max_bytes, true)
        .unwrap();
    let second = cache
        .get_base(0, &red, caps.screen.max_bytes, true)
        .unwrap();
    let m1 = first.state_map.as_ref().expect("upgraded state map");
    let m2 = second.state_map.as_ref().expect("cached state map");
    assert!(std::sync::Arc::ptr_eq(m1, m2));
}
