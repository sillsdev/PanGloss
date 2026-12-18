//! Differential tests for [`PinScreen`] / [`pin_readout`] against [`Product`] + [`read_out`].

use pg_grammar::model::{LexEntryId, MRuleId};

use super::pin_readout::{pin_readout, PinReadout, PinScreen};
use super::tests::random_word;
use super::{ScreenCaps, ScreenReason};
use crate::layer::{
    Arc, BadTag, Input, Layer, LayerScratch, NfaBuilder, NfaLayer, Output, Tag, Token, TokenSet,
};
use crate::product::{Outcome, PrepassPlan, Product, ProductScratch, Request};
use crate::readout::{read_out, PinGroup, Readout, ReadoutBudget, ReadoutMode};
use crate::tests::{gen_instance, Lazy, Rng};
use crate::BuildMeter;

fn try_product_readout(refs: &[&dyn Layer], word: &[Token]) -> Option<Option<PinGroup>> {
    let product = Product::new(refs).unwrap();
    let mut scratch = ProductScratch::new(refs.len());
    let mut req = Request::new(word, 0);
    req.prepass = PrepassPlan::ladder(refs.len());
    let Outcome::Complete { graph, .. } = product.run(&mut scratch, &req) else {
        return None;
    };
    match read_out(&graph, ReadoutBudget::UNLIMITED, ReadoutMode::Single) {
        Readout::Complete { mut groups, .. } => Some(groups.pop()),
        other => panic!("unexpected readout: {other:?}"),
    }
}

fn product_readout(refs: &[&dyn Layer], word: &[Token]) -> Option<PinGroup> {
    try_product_readout(refs, word).expect("product incomplete")
}

fn tagged_layer(rng: &mut Rng, uni: u32, tag_base: u32) -> NfaLayer {
    let mut meter = BuildMeter::default_limits();
    let mut b = NfaBuilder::new("t", uni, &mut meter);
    let n = 2 + rng.below(3) as usize;
    for s in 0..n {
        b.add_state(s + 1 == n || rng.chance(30)).unwrap();
    }
    let all = b.add_set(TokenSet::full(uni)).unwrap();
    // Optional identity loop on state 0 so layers compose deeply.
    if rng.chance(50) {
        b.add_arc(0, Input::Class(all), Output::Same, 0, &[], 0, 0)
            .unwrap();
    }
    let arcs = 4 + rng.below(6);
    for k in 0..arcs {
        let from = rng.below(n as u64) as u32;
        let to = rng.below(n as u64) as u32;
        let input = match rng.below(4) {
            0 => Input::Eps,
            1 => Input::Class(all),
            _ => Input::Tok(rng.below(uni as u64) as u32),
        };
        let output = match (input, rng.below(4)) {
            (Input::Eps, 0) => Output::Eps,
            (Input::Eps, _) => Output::Tok(rng.below(uni as u64) as u32),
            (Input::Class(_), 0) => Output::Same,
            (Input::Class(_), 1) => {
                let img: Vec<u32> = (0..uni).map(|t| (t + 1) % uni).collect();
                let id = b.add_image(img).unwrap();
                Output::Image(id)
            }
            (_, 0) => Output::Eps,
            _ => Output::Tok(rng.below(uni as u64) as u32),
        };
        let tag = match rng.below(4) {
            0 => vec![Tag::root(tag_base + k as u32)],
            1 => vec![Tag::rule(tag_base + k as u32)],
            2 => vec![Tag::nonhead(tag_base + k as u32)],
            _ => Vec::new(),
        };
        b.add_arc(from, input, output, to, &tag, 0, 0).unwrap();
    }
    b.finish()
}

fn tagged_from_gen(rng: &mut Rng, uni: u32, tag_base: u32) -> Vec<NfaLayer> {
    let mut raw = gen_instance(rng, uni);
    for l in &mut raw {
        for a in &mut l.arcs {
            a.e = 0;
        }
    }
    let mut out = Vec::with_capacity(raw.len());
    for (li, rl) in raw.into_iter().enumerate() {
        let base = rl.build(uni);
        // Mix generated layers with tagged layers so tags appear at arbitrary depths.
        if li == 0 || rng.chance(60) {
            out.push(tagged_layer(rng, uni, tag_base + (li as u32) * 16));
        } else {
            out.push(base);
        }
    }
    out
}

fn tagged_relabel_layer(rng: &mut Rng, uni: u32, tag_base: u32) -> NfaLayer {
    let mut map: Vec<u32> = (0..uni).collect();
    if rng.chance(75) {
        for i in (1..uni as usize).rev() {
            map.swap(i, rng.below(i as u64 + 1) as usize);
        }
    } else {
        for m in &mut map {
            *m = rng.below(uni as u64) as u32;
        }
    }
    let mut meter = BuildMeter::default_limits();
    let mut b = NfaBuilder::new("relab", uni, &mut meter);
    b.add_state(true).unwrap();
    for (i, &o) in map.iter().enumerate() {
        let tag = match rng.below(3) {
            0 => vec![Tag::rule(tag_base + i as u32)],
            1 => vec![Tag::nonhead(tag_base + i as u32)],
            _ => Vec::new(),
        };
        b.add_arc(0, Input::Tok(i as u32), Output::Tok(o), 0, &tag, 0, 0)
            .unwrap();
    }
    b.finish()
}

#[test]
fn pin_readout_matches_product_on_random_tagged_stacks_with_repeats() {
    let mut rng = Rng(0x1171_1173_5eed);
    let (mut empty_count, mut accepted_count, mut skip_total, mut prod_incomplete) =
        (0u64, 0u64, 0u64, 0u64);
    for inst in 0..120 {
        let uni = 2 + rng.below(3) as u32;
        let mut layers = tagged_from_gen(&mut rng, uni, inst * 100);
        if inst % 2 == 0 {
            let unit_len = 1 + rng.below(2) as usize;
            let unit: Vec<NfaLayer> = (0..unit_len)
                .map(|j| tagged_relabel_layer(&mut rng, uni, 50_000 + inst * 20 + j as u32 * 8))
                .collect();
            let copies = 3 + rng.below(5) as usize;
            let pos = 1.min(layers.len());
            for _ in 0..copies {
                for (j, u) in unit.iter().enumerate() {
                    layers.insert(pos + j, u.clone());
                }
            }
        }
        // Append an untagged trailing suffix on a third of the instances to exercise `last_tagged`.
        if inst % 3 == 0 {
            let mut meter = BuildMeter::default_limits();
            let mut b = NfaBuilder::new("id", uni, &mut meter);
            b.add_state(true).unwrap();
            let all = b.add_set(TokenSet::full(uni)).unwrap();
            b.add_arc(0, Input::Class(all), Output::Same, 0, &[], 0, 0)
                .unwrap();
            layers.push(b.finish());
        }
        let refs: Vec<&dyn Layer> = layers.iter().map(|l| l as &dyn Layer).collect();
        let mut ps = PinScreen::new(&refs, ScreenCaps::default());
        for _ in 0..8 {
            let w = random_word(&mut rng, uni);
            let got = ps.read_out(&refs, &w);
            if matches!(got, PinReadout::Incomplete(_)) {
                continue;
            }
            let Some(want) = try_product_readout(&refs, &w) else {
                prod_incomplete += 1;
                continue;
            };
            match (want, got) {
                (None, PinReadout::Empty) => empty_count += 1,
                (Some(w_pg), PinReadout::Complete(g_pg)) => {
                    accepted_count += 1;
                    assert!(
                        g_pg.roots.is_superset(&w_pg.roots) && g_pg.rules.is_superset(&w_pg.rules),
                        "inst {inst} word {w:?}: pin_readout dropped tags! want={w_pg:?} got={g_pg:?}"
                    );
                    assert_eq!(g_pg, w_pg, "inst {inst} word {w:?}: expected exact match");
                }
                (w_res, g_res) => panic!("inst {inst} word {w:?}: want={w_res:?} got={g_res:?}"),
            }
        }
        skip_total += ps.stats().cycle_skips;
    }
    assert!(
        empty_count > 50 && accepted_count > 100,
        "{empty_count} {accepted_count} (prod_incomplete={prod_incomplete})"
    );
    assert!(skip_total > 50, "expected cycle skips, got {skip_total}");
}

#[test]
fn identical_tables_with_different_tags_are_never_merged_into_a_cycle_skip() {
    let make_tagged_id = |rule_id: u32| {
        let mut meter = BuildMeter::default_limits();
        let mut b = NfaBuilder::new("id", 2, &mut meter);
        b.add_state(true).unwrap();
        let all = b.add_set(TokenSet::full(2)).unwrap();
        b.add_arc(
            0,
            Input::Class(all),
            Output::Same,
            0,
            &[Tag::rule(rule_id)],
            0,
            0,
        )
        .unwrap();
        b.finish()
    };
    let mut meter = BuildMeter::default_limits();
    let mut top = NfaBuilder::new("top", 2, &mut meter);
    top.add_state(false).unwrap();
    top.add_state(true).unwrap();
    top.add_arc(0, Input::Eps, Output::Tok(0), 1, &[Tag::root(5)], 0, 0)
        .unwrap();
    let layers = [
        top.finish(),
        make_tagged_id(1),
        make_tagged_id(2),
        make_tagged_id(3),
        make_tagged_id(4),
    ];
    let refs: Vec<&dyn Layer> = layers.iter().map(|l| l as &dyn Layer).collect();
    let want = product_readout(&refs, &[0]).unwrap();
    let got = match pin_readout(&refs, &[0], ScreenCaps::default()) {
        PinReadout::Complete(g) => g,
        other => panic!("unexpected: {other:?}"),
    };
    assert_eq!(got, want);
    assert!(got.roots.contains(&LexEntryId(5)));
    for r in 1..=4 {
        assert!(got.rules.contains(&MRuleId(r)), "missing rule {r}");
    }
}

#[test]
fn accepted_without_tags_or_nonhead_only_is_complete_empty_group_not_empty() {
    let mut meter = BuildMeter::default_limits();
    let mut b = NfaBuilder::new("top", 2, &mut meter);
    b.add_state(false).unwrap();
    b.add_state(true).unwrap();
    b.add_arc(0, Input::Eps, Output::Tok(0), 1, &[Tag::nonhead(9)], 0, 0)
        .unwrap();
    let l0 = b.finish();
    let mut b1 = NfaBuilder::new("id", 2, &mut meter);
    b1.add_state(true).unwrap();
    let all = b1.add_set(TokenSet::full(2)).unwrap();
    b1.add_arc(0, Input::Class(all), Output::Same, 0, &[], 0, 0)
        .unwrap();
    let l1 = b1.finish();
    let refs: Vec<&dyn Layer> = vec![&l0, &l1];
    assert_eq!(
        pin_readout(&refs, &[0], ScreenCaps::default()),
        PinReadout::Complete(PinGroup::default())
    );
    assert_eq!(
        pin_readout(&refs, &[1], ScreenCaps::default()),
        PinReadout::Empty
    );
}

#[test]
fn bad_tag_on_live_arc_returns_bad_tag_and_dead_arc_does_not() {
    let bad = Tag(3 << Tag::ID_BITS);
    let mut meter = BuildMeter::default_limits();
    let mut b = NfaBuilder::new("bad", 2, &mut meter);
    b.add_state(false).unwrap();
    b.add_state(true).unwrap();
    b.add_state(false).unwrap(); // dead non-final branch
    b.add_arc(0, Input::Eps, Output::Tok(0), 1, &[Tag::root(1)], 0, 0)
        .unwrap();
    b.add_arc(0, Input::Eps, Output::Tok(0), 2, &[bad], 0, 0)
        .unwrap();
    let clean_live = b.finish();
    let refs: Vec<&dyn Layer> = vec![&clean_live];
    assert_eq!(
        pin_readout(&refs, &[0], ScreenCaps::default()),
        PinReadout::Complete(PinGroup {
            roots: [LexEntryId(1)].into_iter().collect(),
            rules: Default::default(),
        })
    );

    let mut b2 = NfaBuilder::new("bad2", 2, &mut meter);
    b2.add_state(false).unwrap();
    b2.add_state(true).unwrap();
    b2.add_arc(0, Input::Eps, Output::Tok(0), 1, &[bad], 0, 0)
        .unwrap();
    let bad_live = b2.finish();
    let refs2: Vec<&dyn Layer> = vec![&bad_live];
    assert_eq!(
        pin_readout(&refs2, &[0], ScreenCaps::default()),
        PinReadout::BadTag(BadTag(bad))
    );
}

#[test]
fn caps_and_refusals_return_incomplete_never_empty() {
    let mut rng = Rng(0xca95);
    let l0 = tagged_layer(&mut rng, 3, 1);
    let l1 = tagged_layer(&mut rng, 3, 50);
    let l2 = tagged_layer(&mut rng, 3, 100);
    let refs: Vec<&dyn Layer> = vec![&l0, &l1, &l2];

    assert_eq!(
        pin_readout(&[], &[0], ScreenCaps::default()),
        PinReadout::Incomplete(ScreenReason::NoLayers)
    );
    assert_eq!(
        pin_readout(&refs, &[99], ScreenCaps::default()),
        PinReadout::Incomplete(ScreenReason::TokenOutsideAlphabet)
    );
    let lazy = Lazy(&l1);
    let lazy_refs: Vec<&dyn Layer> = vec![&l0, &lazy];
    assert_eq!(
        pin_readout(&lazy_refs, &[0], ScreenCaps::default()),
        PinReadout::Incomplete(ScreenReason::LazyLayer)
    );

    let mut meter = BuildMeter::default_limits();
    let mut eb = NfaBuilder::new("ed", 3, &mut meter);
    eb.add_state(true).unwrap();
    eb.add_arc(0, Input::Tok(0), Output::Tok(0), 0, &[], 0, 1)
        .unwrap();
    let ed = eb.finish();
    assert_eq!(
        pin_readout(&[&l0, &ed], &[0], ScreenCaps::default()),
        PinReadout::Incomplete(ScreenReason::EditLayer)
    );

    let mut mb = NfaBuilder::new("mis", 4, &mut meter);
    mb.add_state(true).unwrap();
    let mis = mb.finish();
    assert_eq!(
        pin_readout(&[&l0, &mis], &[0], ScreenCaps::default()),
        PinReadout::Incomplete(ScreenReason::AlphabetMismatch)
    );

    // Budget caps
    assert_eq!(
        pin_readout(
            &refs,
            &[0, 1],
            ScreenCaps {
                max_states: 1,
                ..ScreenCaps::default()
            }
        ),
        PinReadout::Incomplete(ScreenReason::StateCap)
    );
    assert_eq!(
        pin_readout(
            &refs,
            &[0, 1],
            ScreenCaps {
                max_bytes: 1,
                ..ScreenCaps::default()
            }
        ),
        PinReadout::Incomplete(ScreenReason::ByteCap)
    );
    assert_eq!(
        pin_readout(
            &refs,
            &[0, 1],
            ScreenCaps {
                max_steps: 1,
                ..ScreenCaps::default()
            }
        ),
        PinReadout::Incomplete(ScreenReason::StepCap)
    );
}

/// Custom `Layer` using the default `each_tagged_set_arc` (`per_token_each_tagged_set_arc`).
struct CustomLayer<'a>(&'a NfaLayer);

impl Layer for CustomLayer<'_> {
    fn universe(&self) -> u32 {
        self.0.universe()
    }
    fn is_eager(&self) -> bool {
        true
    }
    fn start(&self, s: &mut LayerScratch) -> u32 {
        self.0.start(s)
    }
    fn is_final(&self, s: &LayerScratch, st: u32) -> bool {
        self.0.is_final(s, st)
    }
    fn arcs_from<'a>(
        &'a self,
        s: &mut LayerScratch,
        st: u32,
        input: Option<Token>,
        f: &mut dyn FnMut(Arc<'a>),
    ) -> u64 {
        self.0.arcs_from(s, st, input, f)
    }
    fn arcs_free<'a>(&'a self, s: &mut LayerScratch, st: u32, f: &mut dyn FnMut(Arc<'a>)) -> u64 {
        self.0.arcs_free(s, st, f)
    }
}

#[test]
fn custom_layer_without_set_arcs_override_matches_product() {
    let mut rng = Rng(0xc057_031a);
    let l0 = tagged_layer(&mut rng, 3, 10);
    let l1 = tagged_layer(&mut rng, 3, 50);
    let c0 = CustomLayer(&l0);
    let c1 = CustomLayer(&l1);
    let refs: Vec<&dyn Layer> = vec![&c0, &c1];
    let mut ps = PinScreen::new(&refs, ScreenCaps::default());
    for _ in 0..20 {
        let w = random_word(&mut rng, 3);
        let want = product_readout(&refs, &w);
        match (want, ps.read_out(&refs, &w)) {
            (None, PinReadout::Empty) => {}
            (Some(w_pg), PinReadout::Complete(g_pg)) => assert_eq!(g_pg, w_pg),
            (w_res, g_res) => panic!("word {w:?}: want={w_res:?} got={g_res:?}"),
        }
    }
}

#[test]
fn periodic_block_collects_tags_across_phases_and_respects_nonperiodic_u() {
    let mut meter = BuildMeter::default_limits();
    // Layer 0: writes 0 or 1 freely (only 0 tagged root(1), 1 tagged root(2)).
    let mut top = NfaBuilder::new("top", 2, &mut meter);
    top.add_state(false).unwrap();
    top.add_state(true).unwrap();
    top.add_arc(0, Input::Eps, Output::Tok(0), 1, &[Tag::root(1)], 0, 0)
        .unwrap();
    top.add_arc(0, Input::Eps, Output::Tok(1), 1, &[Tag::root(2)], 0, 0)
        .unwrap();
    let l0 = top.finish();

    // Swap layer: 0->1 tagged rule(10), 1->0 tagged rule(20).
    let mut sw = NfaBuilder::new("swap", 2, &mut meter);
    sw.add_state(true).unwrap();
    sw.add_arc(0, Input::Tok(0), Output::Tok(1), 0, &[Tag::rule(10)], 0, 0)
        .unwrap();
    sw.add_arc(0, Input::Tok(1), Output::Tok(0), 0, &[Tag::rule(20)], 0, 0)
        .unwrap();
    let l_swap = sw.finish();

    // Bottom filter: only accepts 0 (so only one root survives, and both rules survive for >= 2 copies).
    let mut bot = NfaBuilder::new("bot", 2, &mut meter);
    bot.add_state(false).unwrap();
    bot.add_state(true).unwrap();
    bot.add_arc(0, Input::Tok(0), Output::Tok(0), 1, &[Tag::rule(30)], 0, 0)
        .unwrap();
    let l_bot = bot.finish();

    for copies in 1..=6 {
        let mut layers = vec![l0.clone()];
        layers.extend((0..copies).map(|_| l_swap.clone()));
        layers.push(l_bot.clone());
        let refs: Vec<&dyn Layer> = layers.iter().map(|l| l as &dyn Layer).collect();
        let want = product_readout(&refs, &[0]).unwrap();
        let got = match pin_readout(&refs, &[0], ScreenCaps::default()) {
            PinReadout::Complete(g) => g,
            other => panic!("copies={copies}: {other:?}"),
        };
        assert_eq!(got, want, "copies={copies}");
    }
}
