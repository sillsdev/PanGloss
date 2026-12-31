//! The screen Table keeps classes as set arcs and answers like the pairs `arcs_from` lists, and tables compare by the content of their sets.

use super::set_arc_tests::shape_layer;
use super::table::{Table, EPS};
use super::tests::built_stack;
use crate::layer::{
    per_token_set_arcs, Arc, Input, LabelTable, Layer, LayerScratch, NfaBuilder, NfaLayer, Output,
    ReduceCaps, ReducedLayer, SetArc,
};
use crate::tests::Rng;
use crate::TokenSet;
use rustc_hash::FxHashMap;
use std::collections::BTreeSet;

type Moves = BTreeSet<(u32, u32, u32)>;

/// The table's state numbers for the layer's states: first met through `set_arcs`, as `Table::read` numbers them.
fn numbering(l: &dyn Layer) -> FxHashMap<u32, u32> {
    let mut sc = LayerScratch::default();
    let mut ids: FxHashMap<u32, u32> = FxHashMap::default();
    let mut order = vec![l.start(&mut sc)];
    ids.insert(order[0], 0);
    let mut labels = LabelTable::default();
    labels.begin_word(l.universe(), None);
    let mut i = 0;
    while i < order.len() {
        let mut v: Vec<SetArc> = Vec::new();
        l.set_arcs(&mut sc, order[i], &mut labels, &mut v);
        i += 1;
        for a in v {
            let n = ids.len() as u32;
            ids.entry(a.to).or_insert_with(|| {
                order.push(a.to);
                n
            });
        }
    }
    ids
}

/// `(input or EPS, output or EPS, to)` of every no-edit move of state `s`, with `to` renumbered.
fn want(l: &dyn Layer, s: u32, ids: &FxHashMap<u32, u32>) -> Moves {
    let mut sc = LayerScratch::default();
    let mut out = Moves::new();
    let mut note = |inp: u32, a: Arc<'_>| {
        if a.edits == 0 && a.output.is_none_or(|o| o < l.universe()) {
            out.insert((inp, a.output.unwrap_or(EPS), ids[&a.to]));
        }
    };
    l.arcs_from(&mut sc, s, None, &mut |a| note(EPS, a));
    for t in 0..l.universe() {
        l.arcs_from(&mut sc, s, Some(t), &mut |a| note(t, a));
    }
    out
}

fn got(t: &Table, q: u32, uni: u32) -> Moves {
    let mut out = Moves::new();
    t.each_quiet(q, |inp, to| {
        out.insert((inp, EPS, to));
    });
    for o in 0..uni {
        t.each_writing(q, o, |inp, to| {
            out.insert((inp, o, to));
        });
    }
    out
}

fn compare(l: &dyn Layer) -> bool {
    let t = Table::read(l, u64::MAX).unwrap();
    let ids = numbering(l);
    ids.iter()
        .all(|(&s, &q)| want(l, s, &ids) == got(&t, q, l.universe()))
}

#[test]
fn a_table_answers_like_the_pairs_of_its_layer() {
    let mut rng = Rng(0x7ab1_0025);
    let mut checked = 0;
    for inst in 0..400u32 {
        let l = shape_layer(&mut rng, 2 + inst % 5, inst % 3 == 0);
        assert!(compare(&l), "layer {inst}");
        checked += 1;
    }
    assert_eq!(checked, 400);
}

#[test]
fn a_table_over_several_bitset_words_answers_like_the_pairs_of_its_layer() {
    let mut rng = Rng(0x7ab3_0025);
    for inst in 0..40u32 {
        let l = shape_layer(&mut rng, 65 + inst % 66, inst % 3 == 0);
        assert!(compare(&l), "layer {inst}");
    }
}

/// The states `each_target` reaches from `q` for word label `label`, against the union of `each_writing` over its members.
fn targets_agree(t: &Table, word: &LabelTable, q: u32, label: u32) -> bool {
    let mut got = BTreeSet::new();
    t.each_target(q, word, label, |to| {
        got.insert(to);
    });
    let mut want = BTreeSet::new();
    for o in word.members(label) {
        t.each_writing(q, o, |_, to| {
            want.insert(to);
        });
    }
    got == want
}

/// `each_target` against `each_writing` on `insts` random layers over `uni(inst)` tokens; the number of comparisons.
fn each_target_compared(seed: u64, insts: u32, uni: impl Fn(u32) -> u32) -> u64 {
    let mut rng = Rng(seed);
    let mut compared = 0;
    for inst in 0..insts {
        let uni = uni(inst);
        let l = shape_layer(&mut rng, uni, inst % 3 == 0);
        let t = Table::read(&l, u64::MAX).unwrap();
        let mut word = LabelTable::default();
        word.begin_word(uni, None);
        let mut labels: Vec<u32> = (0..uni.min(8)).collect();
        for _ in 0..6 {
            word.acc_clear();
            for o in 0..uni {
                if rng.chance(50) {
                    word.acc_add(o);
                }
            }
            labels.push(word.acc_finish());
        }
        for q in 0..t.finals.len() as u32 {
            for &label in &labels {
                assert!(targets_agree(&t, &word, q, label), "layer {inst} state {q}");
                compared += 1;
            }
        }
    }
    compared
}

#[test]
fn each_target_reaches_what_each_writing_reaches_for_tokens_and_sets() {
    assert!(each_target_compared(0x7a26_1025, 400, |i| 2 + i % 5) > 5000);
}

#[test]
fn each_target_agrees_over_several_bitset_words() {
    assert!(each_target_compared(0x7a27_1025, 40, |i| 65 + i % 66) > 500);
}

/// A layer that only has `arcs_from`, so `set_arcs` is the default read of every token.
struct PerToken<'a>(&'a NfaLayer);

impl Layer for PerToken<'_> {
    fn universe(&self) -> u32 {
        self.0.universe()
    }
    fn start(&self, s: &mut LayerScratch) -> u32 {
        self.0.start(s)
    }
    fn is_final(&self, sc: &LayerScratch, s: u32) -> bool {
        self.0.is_final(sc, s)
    }
    fn arcs_from<'a>(
        &'a self,
        sc: &mut LayerScratch,
        s: u32,
        input: Option<u32>,
        f: &mut dyn FnMut(Arc<'a>),
    ) -> u64 {
        self.0.arcs_from(sc, s, input, f)
    }
    fn arcs_free<'a>(&'a self, sc: &mut LayerScratch, s: u32, f: &mut dyn FnMut(Arc<'a>)) -> u64 {
        self.0.arcs_free(sc, s, f)
    }
}

#[test]
fn the_default_set_arcs_answer_like_the_pairs_of_their_layer() {
    let mut rng = Rng(0x7ab2_0025);
    for inst in 0..400u32 {
        let l = shape_layer(&mut rng, 2 + inst % 5, inst % 3 == 0);
        assert!(compare(&PerToken(&l)), "layer {inst}");
    }
}

fn class_layer(members: &[u32]) -> NfaLayer {
    let mut meter = crate::BuildMeter::default_limits();
    let mut b = NfaBuilder::new("c", 8, &mut meter);
    let s0 = b.add_state(false).unwrap();
    let s1 = b.add_state(true).unwrap();
    let c = b.add_set(TokenSet::from_tokens(8, members)).unwrap();
    b.add_arc(s0, Input::Class(c), Output::Same, s1, &[], 0, 0)
        .unwrap();
    b.finish()
}

#[test]
fn tables_with_different_set_contents_are_different_tables() {
    let (a, b, c) = (
        class_layer(&[0, 1]),
        class_layer(&[0, 2]),
        class_layer(&[0, 1]),
    );
    let (ta, tb, tc) = (
        Table::read(&a, u64::MAX).unwrap(),
        Table::read(&b, u64::MAX).unwrap(),
        Table::read(&c, u64::MAX).unwrap(),
    );
    assert!(ta == tc && ta != tb);
    let hash = |t: &Table| {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        t.hash(&mut h);
        h.finish()
    };
    assert_eq!(hash(&ta), hash(&tc));
    assert_ne!(hash(&ta), hash(&tb));
}

#[test]
fn a_class_is_one_arc_not_one_per_member() {
    let members: Vec<u32> = (0..8).collect();
    let t = Table::read(&class_layer(&members), u64::MAX).unwrap();
    assert_eq!(t.narrow[0].len() + t.wide[0].len(), 1);
}

#[test]
fn an_edit_layer_gives_no_set_arc_for_an_edit_arc() {
    let mut meter = crate::BuildMeter::default_limits();
    let mut b = NfaBuilder::new("e", 4, &mut meter);
    let s0 = b.add_state(false).unwrap();
    let s1 = b.add_state(true).unwrap();
    let c = b.add_set(TokenSet::from_tokens(4, &[0, 1])).unwrap();
    b.add_arc(s0, Input::Class(c), Output::Same, s1, &[], 0, 1)
        .unwrap();
    b.add_arc(s0, Input::Tok(2), Output::Same, s1, &[], 0, 0)
        .unwrap();
    let l = b.finish();
    assert!(l.has_edits());
    let mut labels = LabelTable::default();
    labels.begin_word(4, None);
    let mut out = Vec::new();
    l.set_arcs(&mut LayerScratch::default(), s0, &mut labels, &mut out);
    let pairs = super::set_arc_tests::expand(&out, &labels);
    assert_eq!(pairs, [(2, 2, s1)].into_iter().collect());
}

#[test]
fn each_target_indexes_small_set_on_wide_narrow_row() {
    let uni = 200u32;
    let mut meter = crate::BuildMeter::default_limits();
    let mut full = NfaBuilder::new("full", uni, &mut meter);
    let s0 = full.add_state(false).unwrap();
    let s1 = full.add_state(true).unwrap();
    for tok in 0..uni {
        full.add_arc(s0, Input::Tok(tok), Output::Tok(tok), s1, &[], 0, 0)
            .unwrap();
    }
    let full_table = Table::read(&full.finish(), u64::MAX).unwrap();

    let mut gaps = NfaBuilder::new("gaps", uni, &mut meter);
    let g0 = gaps.add_state(false).unwrap();
    let g1 = gaps.add_state(true).unwrap();
    for tok in (2..uni - 2).step_by(2) {
        gaps.add_arc(g0, Input::Tok(tok), Output::Tok(tok), g1, &[], 0, 0)
            .unwrap();
    }
    let gaps_table = Table::read(&gaps.finish(), u64::MAX).unwrap();

    let mut empty = NfaBuilder::new("empty", uni, &mut meter);
    empty.add_state(true).unwrap();
    let empty_table = Table::read(&empty.finish(), u64::MAX).unwrap();

    let mut word = LabelTable::default();
    word.begin_word(uni, None);
    let mut make_set = |members: &[u32]| {
        word.acc_clear();
        for &m in members {
            word.acc_add(m);
        }
        word.acc_finish()
    };

    let hit_set = make_set(&[0, uni - 1]);
    let miss_set = make_set(&[3, uni - 3]);
    let out_of_range = make_set(&[0, uni - 1]);
    let empty_set = make_set(&[]);

    assert!(targets_agree(&full_table, &word, 0, hit_set));
    assert!(targets_agree(&gaps_table, &word, 0, miss_set));
    assert!(targets_agree(&gaps_table, &word, 0, out_of_range));
    assert!(targets_agree(&full_table, &word, 0, empty_set));

    let hit_steps = full_table.each_target(0, &word, hit_set, |_| {});
    assert_eq!(hit_steps, 2);
    assert!(hit_steps < full_table.narrow[0].len() as u64);

    let miss_steps = gaps_table.each_target(0, &word, miss_set, |_| {});
    assert_eq!(miss_steps, 2);
    assert!(miss_steps < gaps_table.narrow[0].len() as u64);

    let below_above_steps = gaps_table.each_target(0, &word, out_of_range, |_| {});
    assert_eq!(below_above_steps, 2);

    assert_eq!(empty_table.each_target(0, &word, hit_set, |_| {}), 0);
}

#[test]
fn table_layer_set_arcs_match_the_per_token_read() {
    let mut rng = Rng(0x7ab1_e5e7);
    let (mut tables, mut arcs) = (0, 0);
    for trial in 0..200 {
        let (uni, built) = built_stack(&mut rng, trial);
        for layer in &built {
            let ReducedLayer::Minimal(t) = layer.reduced(ReduceCaps::default()) else {
                continue;
            };
            tables += 1;
            for s in 0..t.state_count() as u32 {
                let (mut a, mut b) = (LabelTable::default(), LabelTable::default());
                a.begin_word(uni, None);
                b.begin_word(uni, None);
                let (mut got, mut want) = (Vec::new(), Vec::new());
                t.set_arcs(&mut LayerScratch::default(), s, &mut a, &mut got);
                per_token_set_arcs(&t, &mut LayerScratch::default(), s, &mut b, &mut want);
                assert_eq!(got, want, "trial {trial} state {s}");
                assert!(a == b, "trial {trial} state {s}: labels differ");
                arcs += got.len();
            }
        }
    }
    assert!(tables > 100 && arcs > 500, "{tables} {arcs}");
}
