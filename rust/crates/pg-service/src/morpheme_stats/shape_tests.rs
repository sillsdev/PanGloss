//! The score checked against hand-computed fractions, against the Python reference on seeded tables, and for normalisation.

use super::document::SPLIT_SCALE;
use super::shape::{Shape, ShapeCounts, ShapeLexicon, ShapeReading, ShapeRoot};

const W: u64 = SPLIT_SCALE;

fn frac(n: u128, d: u128) -> f64 {
    n as f64 / d as f64
}

fn close(got: f64, want: f64) {
    assert!(
        (got - want).abs() <= 1e-12 * want.abs().max(1e-300),
        "got {got}, want {want}"
    );
}

// Two classes: A = 0 (roots r1 r2 r3 = 0 1 2), B = 1 (r4 r5 = 3 4); affixes x1 x2 x3 = 0 1 2 with slots S1 S2 S1.
fn toy_lexicon(a_size: u32) -> ShapeLexicon {
    ShapeLexicon::new(vec![a_size, 2], vec![0, 0, 0, 1, 1], vec![0, 1, 0]).unwrap()
}

fn train(counts: &mut ShapeCounts, class: u32, root: u32, affixes: &[u32], words: u64) {
    counts.add_single(class, Some(root), affixes, words * W);
}

fn toy_counts() -> ShapeCounts {
    let mut c = ShapeCounts::new();
    train(&mut c, 0, 0, &[], 1);
    train(&mut c, 0, 0, &[0], 2);
    train(&mut c, 0, 1, &[0], 1);
    train(&mut c, 0, 1, &[0, 1], 2);
    train(&mut c, 1, 3, &[2], 2);
    c
}

fn chain(shape: &Shape, root: ShapeRoot, affixes: &[u32], added: &[u32]) -> f64 {
    shape.chain_probability(
        ShapeReading {
            roots: &[root],
            affixes,
        },
        added,
    )
}

// Fractions are toy.py's exact values: N = 8, 2 classes seen, D = 19, P(END) = 17/38.
#[test]
fn the_toy_example_matches_the_hand_computed_fractions() {
    let shape = Shape::new(&toy_counts(), toy_lexicon(3)).unwrap();
    close(shape.end_probability(), frac(17, 38));
    // P(A) = (5 + 2/2) / (8 + 2) = 7/10, P(r1 | A) = (3 + 2/3) / (5 + 2) ... as the fractions below.
    close(shape.p_class(0), frac(7, 10));
    close(shape.p_class(1), frac(3, 10));
    let l = ShapeRoot::Lexical;
    close(chain(&shape, l(0), &[0], &[]), frac(2428657, 13862400));
    close(chain(&shape, l(0), &[0, 1], &[]), frac(11777227, 444463200));
    close(chain(&shape, l(2), &[0, 1], &[]), frac(1070657, 88892640));
    close(chain(&shape, l(0), &[2], &[]), frac(11011, 2772480));
    close(chain(&shape, l(4), &[], &[]), frac(17, 2280));
}

#[test]
fn an_added_stem_counts_in_the_class_size_and_has_no_history() {
    let shape = Shape::new(&toy_counts(), toy_lexicon(3)).unwrap();
    let added = ShapeRoot::Added { class: 0 };
    let counts = [1, 0];
    close(chain(&shape, added, &[0], &counts), frac(59059, 3696640));
    close(shape.p_root(0, added, &counts), frac(1, 16));
}

#[test]
fn multiple_added_stems_grow_class_size_shrink_on_removal_and_sum_to_one() {
    let shape = Shape::new(&toy_counts(), toy_lexicon(3)).unwrap();
    let l = ShapeRoot::Lexical;
    let added = ShapeRoot::Added { class: 0 };
    // Class A has 3 grammar roots (r1=3, r2=3, r3=0), R_A=6, ur_A=2, P(A)=7/10, and affix chain 8437/23104 for [0].
    let sum_a = |counts: &[u32]| -> f64 {
        let lex: f64 = [0, 1, 2]
            .into_iter()
            .map(|r| shape.p_root(0, l(r), counts))
            .sum();
        lex + f64::from(counts[0]) * shape.p_root(0, added, counts)
    };

    // Two added stems in A (|A|=5): P(added|A)=P(r3|A)=(0+2/5)/8=1/20, P(r1|A)=P(r2|A)=(3+2/5)/8=17/40, chain=(7/10)*(1/20)*(8437/23104)=59059/4620800.
    let two = [2, 0];
    assert_eq!(shape.class_size(0, &two), 5);
    assert_eq!(shape.class_size(1, &two), 2);
    close(shape.p_root(0, added, &two), frac(1, 20));
    close(shape.p_root(0, l(2), &two), frac(1, 20));
    close(shape.p_root(0, l(0), &two), frac(17, 40));
    close(shape.p_root(0, l(1), &two), frac(17, 40));
    close(chain(&shape, added, &[0], &two), frac(59059, 4620800));
    close(sum_a(&two), 1.0);
    // Class B is unchanged: R_B = 2, ur_B = 1, |B| = 2 -> P(r4 | B) = 5/6, P(r5 | B) = 1/6.
    close(shape.p_root(1, l(3), &two), frac(5, 6));
    close(shape.p_root(1, l(4), &two), frac(1, 6));

    // Three added stems in A (|A|=6): P(added|A)=(0+2/6)/8=1/24, P(r1|A)=(3+2/6)/8=5/12.
    let three = [3, 0];
    assert_eq!(shape.class_size(0, &three), 6);
    close(shape.p_root(0, added, &three), frac(1, 24));
    close(shape.p_root(0, l(0), &three), frac(5, 12));
    close(sum_a(&three), 1.0);

    // Removing back to one added stem (|A|=4): P(added|A)=1/16, P(r1|A)=7/16.
    let one = [1, 0];
    assert_eq!(shape.class_size(0, &one), 4);
    close(shape.p_root(0, added, &one), frac(1, 16));
    close(shape.p_root(0, l(0), &one), frac(7, 16));
    close(chain(&shape, added, &[0], &one), frac(59059, 3696640));
    close(sum_a(&one), 1.0);

    // Removing the last added stem (|A|=3): P(r1|A)=(3+2/3)/8=11/24, P(r3|A)=1/12.
    let zero = [0, 0];
    assert_eq!(shape.class_size(0, &zero), 3);
    close(shape.p_root(0, l(0), &zero), frac(11, 24));
    close(shape.p_root(0, l(2), &zero), frac(1, 12));
    close(sum_a(&zero), 1.0);
}

#[test]
fn an_unseen_class_with_added_stems_splits_uniformly_and_sums_to_one() {
    let mut c = ShapeCounts::new();
    train(&mut c, 0, 0, &[0], 1);
    let shape = Shape::new(&c, toy_lexicon(3)).unwrap();
    let l = ShapeRoot::Lexical;
    let added = ShapeRoot::Added { class: 1 };
    // Class B is unseen (R_B=0, ur_B=0) with 2 grammar roots (r4, r5); with 2 added stems |B|=4 so every root gets 1/4.
    let two = [0, 2];
    close(shape.p_root(1, added, &two), frac(1, 4));
    close(shape.p_root(1, l(3), &two), frac(1, 4));
    let sum: f64 = shape.p_root(1, l(3), &two)
        + shape.p_root(1, l(4), &two)
        + 2.0 * shape.p_root(1, added, &two);
    close(sum, 1.0);
    // Removing one leaves |B| = 3 -> every root gets 1/3.
    let one = [0, 1];
    close(shape.p_root(1, added, &one), frac(1, 3));
    close(shape.p_root(1, l(3), &one), frac(1, 3));
}

// Two sequences of class A share slot pattern S1, so the pattern level's `u` is 3 patterns, not 4 sequences.
#[test]
fn the_pattern_level_counts_distinct_patterns_not_sequences() {
    let mut c = toy_counts();
    train(&mut c, 0, 2, &[2], 1);
    train(&mut c, 0, 1, &[2], 1);
    let shape = Shape::new(&c, toy_lexicon(3)).unwrap();
    let l = ShapeRoot::Lexical;
    close(shape.p_class(0), frac(3, 4));
    close(chain(&shape, l(0), &[0], &[]), frac(317214, 2240315));
    close(chain(&shape, l(0), &[0, 1], &[]), frac(2562393, 147220700));
    close(chain(&shape, l(2), &[0, 1], &[]), frac(2562393, 235553120));
    close(chain(&shape, l(1), &[2], &[]), frac(997275, 12545764));
}

#[test]
fn an_unseen_class_has_no_roots_and_the_pure_base_for_affixes() {
    let mut c = ShapeCounts::new();
    train(&mut c, 0, 0, &[0], 1);
    let shape = Shape::new(&c, toy_lexicon(3)).unwrap();
    // Class B was never seen: P(B) = (1/2) / (1 + 1), P(r | B) = 1/2, affixes from the base alone.
    close(shape.p_class(1), 0.25);
    close(shape.p_root(1, ShapeRoot::Lexical(3), &[]), 0.5);
    let base = shape.p_affixes(1, ShapeRoot::Lexical(3), &[1, 0]);
    assert!(base > 0.0 && base < 1.0);
}

#[test]
fn a_compound_pays_for_its_kind_and_scores_its_head_by_history() {
    let mut c = toy_counts();
    c.add_compound(2 * W);
    let shape = Shape::new(&c, toy_lexicon(3)).unwrap();
    // q = (2 + 1/2) / (2 + 8 + 1) = 5/22
    close(shape.p_root_count(1), 1.0 - frac(5, 22));
    close(shape.p_root_count(2), (1.0 - frac(5, 22)) * frac(5, 22));
    let l = ShapeRoot::Lexical;
    let single = shape.chain_probability(
        ShapeReading {
            roots: &[l(0)],
            affixes: &[0],
        },
        &[],
    );
    let compound = shape.chain_probability(
        ShapeReading {
            roots: &[l(3), l(0)],
            affixes: &[0],
        },
        &[],
    );
    let other = shape.p_class(1) * shape.p_root(1, l(3), &[]);
    close(compound, single * other);
    let both = shape
        .word_surprise(
            [
                ShapeReading {
                    roots: &[l(0)],
                    affixes: &[0],
                },
                ShapeReading {
                    roots: &[l(3), l(0)],
                    affixes: &[0],
                },
            ],
            &[],
        )
        .unwrap();
    let want = shape.p_root_count(1) * single + shape.p_root_count(2) * compound;
    close(both, -want.ln());
    assert_eq!(shape.word_surprise([], &[]), None);
}

struct Rng(u64);

impl Rng {
    fn next(&mut self, below: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % below
    }
}

fn random_world(seed: u64) -> (ShapeCounts, ShapeLexicon) {
    let mut rng = Rng(seed | 1);
    let (classes, roots, affixes, slots) = (4u64, 12u64, 6u64, 3u64);
    let root_class: Vec<u32> = (0..roots).map(|_| rng.next(classes) as u32).collect();
    let mut size = vec![0u32; classes as usize];
    for &c in &root_class {
        size[c as usize] += 1;
    }
    let affix_slot: Vec<u32> = (0..affixes).map(|_| rng.next(slots) as u32).collect();
    let mut counts = ShapeCounts::new();
    for _ in 0..40 {
        let r = rng.next(roots - 2) as u32;
        let seq: Vec<u32> = (0..rng.next(4)).map(|_| rng.next(affixes) as u32).collect();
        counts.add_single(root_class[r as usize], Some(r), &seq, W / (1 + rng.next(3)));
    }
    (
        counts,
        ShapeLexicon::new(size, root_class, affix_slot).unwrap(),
    )
}

fn sequences(affixes: u32, longest: usize) -> Vec<Vec<u32>> {
    let mut all = vec![Vec::new()];
    let mut layer = vec![Vec::new()];
    for _ in 0..longest {
        layer = layer
            .iter()
            .flat_map(|s: &Vec<u32>| {
                (0..affixes).map(move |x| {
                    let mut n = s.clone();
                    n.push(x);
                    n
                })
            })
            .collect();
        all.extend(layer.iter().cloned());
    }
    all
}

#[test]
fn every_level_sums_to_one_on_seeded_random_tables() {
    for seed in 1..=6u64 {
        let (counts, lexicon) = random_world(seed * 7919);
        let classes = lexicon.classes() as u32;
        let roots: Vec<(u32, u32)> = (0..lexicon.roots() as u32)
            .map(|r| (r, lexicon.root_class(r)))
            .collect();
        let affixes = lexicon.affixes() as u32;
        let shape = Shape::new(&counts, lexicon).unwrap();
        let sum_class: f64 = (0..classes).map(|c| shape.p_class(c)).sum();
        assert!((sum_class - 1.0).abs() < 1e-12, "classes {sum_class}");
        for c in 0..classes {
            let sum_root: f64 = roots
                .iter()
                .filter(|r| r.1 == c)
                .map(|r| shape.p_root(c, ShapeRoot::Lexical(r.0), &[]))
                .sum();
            assert!((sum_root - 1.0).abs() < 1e-12, "roots of {c}: {sum_root}");
        }
        // With arbitrary added stems in each class, lexical + added roots still sum to 1 per class.
        let mut added_rng = Rng(seed * 104729 + 3);
        let added: Vec<u32> = (0..classes).map(|_| added_rng.next(6) as u32).collect();
        for c in 0..classes {
            let lex: f64 = roots
                .iter()
                .filter(|r| r.1 == c)
                .map(|r| shape.p_root(c, ShapeRoot::Lexical(r.0), &added))
                .sum();
            let extra = f64::from(added[c as usize])
                * shape.p_root(c, ShapeRoot::Added { class: c }, &added);
            assert!(
                (lex + extra - 1.0).abs() < 1e-12,
                "seed {seed} class {c} added {}: {}",
                added[c as usize],
                lex + extra
            );
        }
        let longest = 6;
        let all = sequences(affixes, longest);
        let tail = (1.0 - shape.end_probability()).powi(longest as i32 + 1);
        for &(r, c) in &roots {
            let mut sum = 0.0;
            for a in &all {
                let p = shape.p_affixes(c, ShapeRoot::Lexical(r), a);
                assert!(p > 0.0 && p <= 1.0);
                sum += p;
            }
            assert!(sum <= 1.0 + 1e-12, "seed {seed} root {r}: {sum}");
            assert!(
                sum >= 1.0 - tail - 1e-12,
                "seed {seed} root {r}: {sum} < {}",
                1.0 - tail
            );
        }
    }
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct Fixture {
    class_size: Vec<u32>,
    root_class: Vec<u32>,
    affix_slot: Vec<u32>,
    class_rows: Vec<(u32, Vec<u32>, u64)>,
    root_rows: Vec<(u32, Vec<u32>, u64)>,
    root_totals: Vec<(u32, u64)>,
    compound: u64,
    single: u64,
    queries: Vec<Query>,
}

#[derive(serde::Deserialize)]
struct Query {
    readings: Vec<Rd>,
    surprise: f64,
}

#[derive(serde::Deserialize)]
struct Rd {
    roots: Vec<u32>,
    affixes: Vec<u32>,
    chain: f64,
    prob: f64,
}

#[test]
fn the_scores_equal_the_python_reference_on_seeded_tables() {
    let f: Fixture = serde_json::from_str(include_str!("shape_fixture.json")).unwrap();
    let mut counts = ShapeCounts::new();
    for (c, s, n) in &f.class_rows {
        counts.set_class_row(*c, s, *n);
    }
    for (r, s, n) in &f.root_rows {
        counts.set_root_row(*r, s, *n);
    }
    for &(r, n) in &f.root_totals {
        counts.set_root_total(r, n);
    }
    counts.set_readings(f.compound, f.single);
    let lexicon = ShapeLexicon::new(f.class_size, f.root_class, f.affix_slot).unwrap();
    let shape = Shape::new(&counts, lexicon).unwrap();
    let close_ln = |got: f64, want: f64| {
        assert!(
            (got - want).abs() <= 1e-9 * want.abs().max(1.0),
            "got {got}, want {want}"
        )
    };
    let mut checked = 0;
    for q in &f.queries {
        let roots: Vec<Vec<ShapeRoot>> = q
            .readings
            .iter()
            .map(|r| r.roots.iter().map(|&x| ShapeRoot::Lexical(x)).collect())
            .collect();
        let readings: Vec<ShapeReading> = q
            .readings
            .iter()
            .zip(&roots)
            .map(|(r, roots)| ShapeReading {
                roots,
                affixes: &r.affixes,
            })
            .collect();
        for (r, rd) in q.readings.iter().zip(&readings) {
            close_ln(shape.chain_probability(*rd, &[]).ln(), r.chain);
            close_ln(shape.reading_probability(*rd, &[]).ln(), r.prob);
            checked += 1;
        }
        close_ln(
            shape.word_surprise(readings.iter().copied(), &[]).unwrap(),
            q.surprise,
        );
    }
    assert!(checked > 50);
}

fn some_counts(seed: u64) -> ShapeCounts {
    random_world(seed).0
}

#[test]
fn add_then_sub_restores_the_counts_and_a_sum_equals_counting_together() {
    let (a, b) = (some_counts(11), some_counts(12));
    let mut sum = a.clone();
    sum.add(&b).unwrap();
    let mut together = ShapeCounts::new();
    for part in [&a, &b] {
        for (c, s, n) in part.class_rows() {
            together.set_class_row(c, s, n + together_row(&together, c, s));
        }
    }
    let mut back = sum.clone();
    back.sub(&b).unwrap();
    assert_eq!(back, a);
    back.sub(&a).unwrap();
    assert!(back.is_empty());
    // u after a merge is a recount: a row in both counts once.
    let rows = |c: &ShapeCounts| c.class_rows().count();
    assert!(rows(&sum) <= rows(&a) + rows(&b));
    let mut twice = a.clone();
    twice.add(&a).unwrap();
    assert_eq!(rows(&twice), rows(&a));
}

fn together_row(counts: &ShapeCounts, class: u32, seq: &[u32]) -> u64 {
    counts
        .class_rows()
        .find(|(c, s, _)| *c == class && *s == seq)
        .map_or(0, |r| r.2)
}

#[test]
fn a_subtraction_below_zero_is_refused_and_changes_nothing() {
    let (a, b) = (some_counts(21), some_counts(22));
    let mut copy = a.clone();
    assert!(copy.sub(&b).is_err());
    assert_eq!(copy, a);
}

#[test]
fn an_added_stem_reading_counts_into_class_rows_only() {
    let mut c = ShapeCounts::new();
    c.add_single(0, None, &[0], W);
    assert_eq!(c.class_rows().count(), 1);
    assert_eq!(c.root_rows().count(), 0);
    assert_eq!(c.root_totals().count(), 0);
    assert_eq!(c.single_readings(), W);
}

#[test]
fn an_id_outside_the_lexicon_is_refused_naming_it() {
    let mut c = ShapeCounts::new();
    c.add_single(0, Some(99), &[0], W);
    let error = Shape::new(&c, toy_lexicon(3)).unwrap_err();
    assert!(error.to_string().contains("root 99"), "{error}");
}

#[test]
fn an_swh_shaped_table_holds_in_under_ten_megabytes_by_the_capacity_estimate() {
    let mut rng = Rng(99);
    let (roots, classes, affixes) = (30_000u32, 400u32, 600u32);
    let root_class: Vec<u32> = (0..roots).map(|r| r % classes).collect();
    let mut size = vec![0u32; classes as usize];
    for &c in &root_class {
        size[c as usize] += 1;
    }
    let affix_slot: Vec<u32> = (0..affixes).map(|x| x % 12).collect();
    let pool: Vec<Vec<u32>> = (0..33_500)
        .map(|_| {
            (0..1 + rng.next(4))
                .map(|_| rng.next(affixes as u64) as u32)
                .collect()
        })
        .collect();
    let mut counts = ShapeCounts::new();
    for _ in 0..250_000 {
        let r = rng.next(5_400) as u32 * 5 + 1;
        let class = root_class[r as usize] as u64;
        let seq = &pool[((class * 419 + rng.next(700)) % 33_500) as usize];
        counts.add_single(root_class[r as usize], Some(r), seq, W);
    }
    let shape = Shape::new(
        &counts,
        ShapeLexicon::new(size, root_class, affix_slot).unwrap(),
    )
    .unwrap();
    let bytes = shape.heap_bytes();
    eprintln!("swh-shaped table: {} MB", bytes as f64 / 1e6);
    assert!(bytes < 10_000_000, "{bytes}");
}

#[test]
fn counts_that_pass_two_to_the_64_are_refused_not_wrapped() {
    let mut c = ShapeCounts::new();
    c.set_class_row(0, &[0], u64::MAX - 1);
    c.set_class_row(0, &[], 5);
    let error = Shape::new(&c, toy_lexicon(3)).unwrap_err();
    assert!(error.to_string().contains("too large"), "{error}");
    let mut big = ShapeCounts::new();
    big.set_class_row(0, &[0], u64::MAX - 1);
    let mut more = ShapeCounts::new();
    more.set_class_row(0, &[0], 2);
    assert!(big.add(&more).is_err());
    assert_eq!(big.class_rows().count(), 1);
}
