//! Witnesses for #711 x #703: a query stack must be built from the source layers, because
//! `ScreenLayers::build` composes untagged runs and the reduced stack is shorter than the source.
use super::super::{
    BuildMeter, Input, NfaBuilder, NfaLayer, Output, QueryAnswer, QueryCaps, ReduceCaps,
    ScreenLayers, Tag, TokenSet,
};
use super::{with_query_screen, MarkSpec};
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
    let plain = ScreenLayers::build(&ls, ReduceCaps::default());
    eprintln!(
        "source layers {} reduced layers {}",
        ls.len(),
        plain.refs().len()
    );
    let spec = MarkSpec {
        changed_layers: vec![2],
        ..MarkSpec::default()
    };
    let got = with_query_screen(&ls, &plain, &spec, QueryCaps::default(), |q| q.answer(&[1]));
    assert_eq!(
        got,
        QueryAnswer::Maybe,
        "P2 changed a to b in the only derivation of `b`"
    );
}

#[test]
fn rule_query_on_the_last_layer_is_maybe() {
    let ls = layers();
    let plain = ScreenLayers::build(&ls, ReduceCaps::default());
    let mut spec = MarkSpec::default();
    spec.tags.insert(Tag::rule(0));
    let got = with_query_screen(&ls, &plain, &spec, QueryCaps::default(), |q| q.answer(&[1]));
    assert_eq!(got, QueryAnswer::Maybe);
}
