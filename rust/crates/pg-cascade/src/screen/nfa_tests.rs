//! Tests of the token NFA: the reduction keeps the language, and set-labelled arcs equal their expansion (#1025).

use super::set_arc_tests::shape_layer;
use super::*;
use crate::layer::SetOut;
use crate::tests::Rng;

// ---------------------------------------------------------------- the token NFA reduction

use crate::layer::{LabelTable, ReduceScratch, ReduceStop, TokenNfa};
use std::collections::BTreeSet;

/// A token NFA with epsilon arcs as owned rows: the input of a reduction test.
struct RawNfa {
    finals: Vec<bool>,
    eps: Vec<Vec<u32>>,
    arcs: Vec<Vec<(u32, u32)>>,
}

impl RawNfa {
    fn reduced(
        &self,
        scratch: &mut ReduceScratch,
        labels: &mut LabelTable,
        work: &mut u64,
        caps: (u64, u64),
        mutation: Option<ReduceMutation>,
    ) -> Result<TokenNfa, ReduceStop> {
        labels.begin_word(3, mutation);
        scratch.load(&self.finals, &self.eps, &self.arcs, labels);
        scratch.reduce(work, caps, mutation, labels)
    }

    /// The rows of an epsilon-free automaton, every set arc expanded to one arc per member.
    fn of(m: &TokenNfa, labels: &LabelTable) -> RawNfa {
        RawNfa {
            finals: m.finals.clone(),
            eps: vec![Vec::new(); m.states()],
            arcs: (0..m.states() as u32)
                .map(|s| {
                    m.row(s)
                        .iter()
                        .flat_map(|&(l, t)| labels.members(l).map(move |x| (x, t)))
                        .collect()
                })
                .collect(),
        }
    }
}

fn random_token_nfa(rng: &mut Rng) -> RawNfa {
    let n = 1 + rng.below(6) as usize;
    let mut m = RawNfa {
        finals: (0..n).map(|_| rng.chance(35)).collect(),
        eps: vec![Vec::new(); n],
        arcs: vec![Vec::new(); n],
    };
    for k in 0..n {
        for _ in 0..rng.below(3) {
            m.eps[k].push(rng.below(n as u64) as u32);
        }
        for _ in 0..rng.below(4) {
            m.arcs[k].push((rng.below(3) as u32, rng.below(n as u64) as u32));
        }
    }
    m
}

/// Every string of at most `max` tokens the NFA accepts.
fn token_language(m: &RawNfa, max: usize) -> BTreeSet<Vec<u32>> {
    let close = |set: &mut BTreeSet<u32>| {
        let mut stack: Vec<u32> = set.iter().copied().collect();
        while let Some(k) = stack.pop() {
            for &e in &m.eps[k as usize] {
                if set.insert(e) {
                    stack.push(e);
                }
            }
        }
    };
    let mut out = BTreeSet::new();
    if m.finals.is_empty() {
        return out;
    }
    let by_token: Vec<std::collections::HashMap<u32, Vec<u32>>> = m
        .arcs
        .iter()
        .map(|row| {
            let mut by: std::collections::HashMap<u32, Vec<u32>> = Default::default();
            for &(x, to) in row {
                by.entry(x).or_default().push(to);
            }
            by
        })
        .collect();
    let alphabet: BTreeSet<u32> = m.arcs.iter().flatten().map(|a| a.0).collect();
    let mut frontier: Vec<(Vec<u32>, BTreeSet<u32>)> = vec![(Vec::new(), BTreeSet::from([0]))];
    for _ in 0..=max {
        let mut next = Vec::new();
        for (w, mut set) in frontier {
            close(&mut set);
            if set.iter().any(|&k| m.finals[k as usize]) {
                out.insert(w.clone());
            }
            for &t in &alphabet {
                let to: BTreeSet<u32> = set
                    .iter()
                    .flat_map(|&k| by_token[k as usize].get(&t).into_iter().flatten().copied())
                    .collect();
                if !to.is_empty() {
                    let mut w2 = w.clone();
                    w2.push(t);
                    next.push((w2, to));
                }
            }
        }
        frontier = next;
    }
    out
}

fn reduction_mismatches(mutation: Option<ReduceMutation>) -> (u64, u64) {
    let mut rng = Rng(0x0949_7e57_0001);
    let (mut bad, mut smaller) = (0, 0);
    // one scratch for every automaton: nothing of an earlier reduction may reach the next
    let mut scratch = ReduceScratch::default();
    let mut labels = LabelTable::default();
    for _ in 0..400 {
        let m = random_token_nfa(&mut rng);
        let r = m
            .reduced(
                &mut scratch,
                &mut labels,
                &mut 0,
                (u64::MAX, u64::MAX),
                mutation,
            )
            .unwrap();
        let mut fresh_labels = LabelTable::default();
        let fresh = m
            .reduced(
                &mut ReduceScratch::default(),
                &mut fresh_labels,
                &mut 0,
                (u64::MAX, u64::MAX),
                mutation,
            )
            .unwrap();
        assert!(r == fresh, "a reused scratch changed the result");
        bad += u64::from(token_language(&m, 5) != token_language(&RawNfa::of(&r, &labels), 5));
        smaller += u64::from(r.states() < m.finals.len());
    }
    (bad, smaller)
}

#[test]
fn the_token_nfa_reduction_keeps_the_language() {
    let (bad, smaller) = reduction_mismatches(None);
    assert_eq!(bad, 0);
    assert!(
        smaller > 50,
        "the reduction never shrank an automaton: {smaller}"
    );
}

#[test]
fn mutation_epsilon_removal_losing_a_final_changes_the_language() {
    assert!(reduction_mismatches(Some(ReduceMutation::NfaEpsRemovalLosesFinal)).0 > 0);
}

#[test]
fn mutation_a_union_dropping_a_token_changes_the_language() {
    assert!(reduction_mismatches(Some(ReduceMutation::SetUnionDropsToken)).0 > 0);
}

#[test]
fn mutation_two_sets_interning_to_one_id_changes_the_language() {
    assert!(reduction_mismatches(Some(ReduceMutation::SetInternCollision)).0 > 0);
}

#[test]
fn mutation_a_merge_ignoring_the_target_changes_the_language() {
    assert!(reduction_mismatches(Some(ReduceMutation::SetMergeIgnoresTarget)).0 > 0);
}

#[test]
fn mutation_a_quotient_ignoring_finals_changes_the_language() {
    assert!(reduction_mismatches(Some(ReduceMutation::NfaQuotientIgnoresFinals)).0 > 0);
}

#[test]
fn reduced_automata_that_accept_alike_are_numbered_alike() {
    let swapped = RawNfa {
        finals: vec![false, true, true],
        eps: vec![Vec::new(); 3],
        arcs: vec![vec![(1, 2), (0, 1)], Vec::new(), Vec::new()],
    };
    let plain = RawNfa {
        finals: vec![false, true],
        eps: vec![Vec::new(); 2],
        arcs: vec![vec![(0, 1), (1, 1)], Vec::new()],
    };
    let whole = (u64::MAX, u64::MAX);
    let mut scratch = ReduceScratch::default();
    let mut labels = LabelTable::default();
    let a = swapped.reduced(&mut scratch, &mut labels, &mut 0, whole, None);
    assert!(a == plain.reduced(&mut scratch, &mut labels, &mut 0, whole, None));
}

#[test]
fn a_tiny_cap_stops_inside_epsilon_removal() {
    let n = 40usize;
    let chain = RawNfa {
        finals: vec![true; n],
        eps: (0..n)
            .map(|k| {
                if k + 1 < n {
                    vec![k as u32 + 1]
                } else {
                    Vec::new()
                }
            })
            .collect(),
        arcs: (0..n).map(|k| vec![(0, k as u32)]).collect(),
    };
    let whole = (u64::MAX, u64::MAX);
    let mut scratch = ReduceScratch::default();
    let mut labels = LabelTable::default();
    assert!(chain
        .reduced(&mut scratch, &mut labels, &mut 0, whole, None)
        .is_ok());
    let mut work = 0;
    assert_eq!(
        chain
            .reduced(&mut scratch, &mut labels, &mut work, (10, u64::MAX), None)
            .err(),
        Some(ReduceStop::Steps)
    );
    assert!(work < 100, "ran on past the cap: {work}");
    assert_eq!(
        chain
            .reduced(&mut scratch, &mut labels, &mut 0, (u64::MAX, 100), None)
            .err(),
        Some(ReduceStop::Bytes)
    );
    // a cap that stopped a reduction leaves nothing that spoils the next one
    assert!(chain
        .reduced(&mut scratch, &mut labels, &mut 0, whole, None)
        .is_ok());
}

// ---------------------------------------------------------------- set arcs equal their expansion

use super::tests::{all_words, big_layer, Detects};

/// `{ x : (x, y) in t, y in a }` with one explicit arc per token and no reduction: the reference for a set-labelled pre-image.
fn explicit_preimage(t: &Table, a: &RawNfa) -> RawNfa {
    let mut ids = std::collections::HashMap::new();
    let mut order = vec![(t.start, 0u32)];
    ids.insert((t.start, 0u32), 0u32);
    let mut out = RawNfa {
        finals: Vec::new(),
        eps: Vec::new(),
        arcs: Vec::new(),
    };
    if a.finals.is_empty() {
        return out;
    }
    let mut i = 0;
    while i < order.len() {
        let (q, s) = order[i];
        i += 1;
        let mut targets = Vec::new();
        t.each_quiet(q, |inp, to| targets.push((inp, (to, s))));
        for &(o, s2) in &a.arcs[s as usize] {
            t.each_writing(q, o, |inp, to| targets.push((inp, (to, s2))));
        }
        let (mut eps, mut arcs) = (Vec::new(), Vec::new());
        for (inp, nn) in targets {
            let n = order.len() as u32;
            let id = *ids.entry(nn).or_insert_with(|| {
                order.push(nn);
                n
            });
            if inp == EPS {
                eps.push(id);
            } else {
                arcs.push((inp, id));
            }
        }
        out.finals
            .push(t.finals[q as usize] && a.finals[s as usize]);
        out.eps.push(eps);
        out.arcs.push(arcs);
    }
    out
}

/// What [`preimage_run`] saw: pre-images that differ from the explicit one, set arcs in them, and the layer arcs that take the set-meet paths.
#[derive(Default, Debug)]
struct PreimageTally {
    bad: u64,
    sets: u64,
    /// wide arcs that write a set of tokens (`SetOut::Any` of a set), met by `meets`
    writes_set: u64,
    /// wide arcs that read a set and write what they read (`SetOut::Same`), met by `meet`
    same_set: u64,
}

impl Detects for PreimageTally {
    fn detected(&self) -> bool {
        self.bad > 0
    }
}

/// Two-layer stacks over `uni` tokens on which the set-labelled pre-image, expanded, differs from the explicit one, and the set arcs seen (130 tokens span three bitset words).
fn preimage_mismatches_over(uni: u32, mutation: Option<ReduceMutation>) -> (u64, u64) {
    let t = preimage_run(uni, mutation, false);
    (t.bad, t.sets)
}

/// [`preimage_mismatches_over`] with the layers drawn by `shape_layer` (images, unmapped images and empty classes) when `shaped`, else by `big_layer`.
fn preimage_run(uni: u32, mutation: Option<ReduceMutation>, shaped: bool) -> PreimageTally {
    let wide = uni > 64;
    let (instances, lang_len) = match (wide, shaped) {
        (true, true) => (40, 2),
        (true, false) => (12, 2),
        _ => (250, 4),
    };
    let mut rng = Rng(0x1025_5e7a_0001 + u64::from(uni));
    let mut tally = PreimageTally::default();
    let mut scratch = Scratch::default();
    for inst in 0..instances {
        if mutation.is_some() && tally.detected() {
            break;
        }
        let tables: Vec<Table> = (0..2)
            .map(|_| {
                let n = 3 + rng.below(5) as u32;
                let l = if shaped {
                    shape_layer(&mut rng, uni, inst % 3 == 0)
                } else {
                    big_layer(&mut rng, uni, n)
                };
                Table::read(&l, u64::MAX).unwrap()
            })
            .collect();
        for t in &tables {
            for w in t.wide.iter().flatten() {
                match w.out {
                    SetOut::Any(l) if t.labels.is_set(l) => tally.writes_set += 1,
                    SetOut::Same if t.labels.is_set(w.input) => tally.same_set += 1,
                    _ => {}
                }
            }
        }
        let words: Vec<Vec<u32>> = if wide {
            // tokens the first layer writes, so the pre-images are not empty
            let outs: Vec<u32> = (0..uni)
                .filter(|&o| {
                    (0..tables[0].finals.len() as u32).any(|q| {
                        let mut any = false;
                        tables[0].each_writing(q, o, |_, _| any = true);
                        any
                    })
                })
                .collect();
            (0..8)
                .filter(|_| !outs.is_empty())
                .map(|_| {
                    (0..rng.below(3))
                        .map(|_| outs[rng.below(outs.len() as u64) as usize])
                        .collect()
                })
                .collect()
        } else {
            all_words(3, 3)
        };
        for w in words {
            scratch.labels.begin_word(uni, mutation);
            let mut steps = 0;
            let mut a = TokenNfa::word(&w);
            for t in &tables {
                let before = RawNfa::of(&a, &scratch.labels);
                let Ok(next) = preimage(
                    t,
                    &a,
                    ScreenCaps::default(),
                    0,
                    &mut steps,
                    mutation,
                    &mut scratch,
                ) else {
                    break;
                };
                let want = token_language(&explicit_preimage(t, &before), lang_len);
                let got = token_language(&RawNfa::of(&next, &scratch.labels), lang_len);
                tally.bad += u64::from(want != got);
                tally.sets += next
                    .arcs
                    .iter()
                    .filter(|&&(l, _)| scratch.labels.is_set(l))
                    .count() as u64;
                a = next;
            }
        }
    }
    tally
}

fn preimage_mismatches(mutation: Option<ReduceMutation>) -> (u64, u64) {
    preimage_mismatches_over(3, mutation)
}

#[test]
fn mutations_in_the_set_level_product_go_red() {
    for m in [
        ReduceMutation::ProductMeetKeepsWholeSet,
        ReduceMutation::ProductSkipsSetInputArcs,
        ReduceMutation::ProductImportDropsToken,
    ] {
        assert!(preimage_mismatches(Some(m)).0 > 0, "{m:?}");
    }
    assert!(preimage_mismatches_over(130, Some(ReduceMutation::ProductImportDropsToken)).0 > 0);
}

#[test]
fn the_set_level_product_equals_its_expansion_with_images_and_empty_classes() {
    for uni in [3, 5, 70] {
        let t = preimage_run(uni, None, true);
        assert_eq!(t.bad, 0, "uni {uni}: {t:?}");
        assert!(t.writes_set > 20, "meets never ran at uni {uni}: {t:?}");
        assert!(t.same_set > 20, "meet never ran at uni {uni}: {t:?}");
    }
}

#[test]
fn mutations_in_the_set_level_product_go_red_with_images_and_empty_classes() {
    for m in [
        ReduceMutation::ProductMeetKeepsWholeSet,
        ReduceMutation::ProductSkipsSetInputArcs,
        ReduceMutation::ProductImportDropsToken,
    ] {
        assert!(preimage_run(5, Some(m), true).bad > 0, "{m:?}");
    }
}

#[test]
fn a_set_labelled_pre_image_over_three_bitset_words_equals_its_expansion() {
    let (bad, sets) = preimage_mismatches_over(130, None);
    assert_eq!(bad, 0);
    assert!(sets > 20, "too few set arcs were exercised: {sets}");
}

#[test]
fn mutations_in_the_multi_word_bitset_paths_go_red() {
    for m in [
        ReduceMutation::SetUnionDropsToken,
        ReduceMutation::SetMergeIgnoresTarget,
    ] {
        assert!(preimage_mismatches_over(130, Some(m)).0 > 0, "{m:?}");
    }
}

/// Two sets of equal size over different words, as the labels of arcs to two targets.
fn two_equal_sized_sets(mutation: Option<ReduceMutation>) -> (u32, u32) {
    let mut labels = LabelTable::default();
    labels.begin_word(130, mutation);
    let mut v = vec![(0, 1), (70, 1), (1, 2), (129, 2)];
    labels.merge_arcs(&mut v, 0, &mut 0);
    (v[0].0, v[1].0)
}

#[test]
fn equal_sized_sets_over_several_words_keep_distinct_labels() {
    let (x, y) = two_equal_sized_sets(None);
    assert_ne!(x, y);
    let (x, y) = two_equal_sized_sets(Some(ReduceMutation::SetInternCollision));
    assert_eq!(x, y, "the planted collision must merge them");
}

#[test]
fn a_set_labelled_pre_image_equals_its_expansion() {
    let (bad, sets) = preimage_mismatches(None);
    assert_eq!(bad, 0);
    assert!(sets > 100, "too few set arcs were exercised: {sets}");
}

#[test]
fn mutation_a_pre_image_union_dropping_a_token_goes_red() {
    assert!(preimage_mismatches(Some(ReduceMutation::SetUnionDropsToken)).0 > 0);
}

#[test]
fn mutation_a_pre_image_interning_two_sets_as_one_goes_red() {
    assert!(preimage_mismatches(Some(ReduceMutation::SetInternCollision)).0 > 0);
}

#[test]
fn mutation_a_pre_image_merge_ignoring_the_target_goes_red() {
    assert!(preimage_mismatches(Some(ReduceMutation::SetMergeIgnoresTarget)).0 > 0);
}

#[test]
fn a_label_table_past_the_byte_cap_stops_a_reduction_with_bytes() {
    // arcs to one target with different tokens merge into a set label, which the table then holds
    let m = RawNfa {
        finals: vec![false, true],
        eps: vec![Vec::new(); 2],
        arcs: vec![vec![(0, 1), (1, 1), (2, 1)], Vec::new()],
    };
    let mut scratch = ReduceScratch::default();
    let mut labels = LabelTable::default();
    let whole = (u64::MAX, u64::MAX);
    assert!(m
        .reduced(&mut scratch, &mut labels, &mut 0, whole, None)
        .is_ok());
    assert_eq!(
        m.reduced(&mut scratch, &mut labels, &mut 0, (u64::MAX, 8), None)
            .err(),
        Some(ReduceStop::Bytes)
    );
}
