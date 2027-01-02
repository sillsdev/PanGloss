use std::sync::atomic::AtomicBool;

use super::ball_build;
use super::best_first::{BestFirstLimits, BestFirstStopReason, FlatEditCost, WeightedEditCost};
use super::surface_acceptor::SurfaceNfa;
use crate::layer::Token;

struct AsymmetricCost;

impl WeightedEditCost for AsymmetricCost {
    fn substitute(&self, from: Token, to: Token) -> Option<u64> {
        if from == to {
            return Some(0);
        }
        match (from, to) {
            (0, 1) => Some(25),
            (1, 0) => Some(75),
            _ => Some(100),
        }
    }

    fn insert(&self, tok: Token) -> Option<u64> {
        match tok {
            2 => None,
            _ => Some(110),
        }
    }

    fn delete(&self, tok: Token) -> Option<u64> {
        match tok {
            3 => None,
            _ => Some(90),
        }
    }

    fn transpose(&self, first: Token, second: Token) -> Option<u64> {
        if first == 0 && second == 1 {
            Some(40)
        } else {
            Some(80)
        }
    }
}

fn ball_reference<C: WeightedEditCost>(
    nfa: &SurfaceNfa,
    query: &[Token],
    alpha: &[Token],
    cost: &C,
    k: u8,
    max_cost: u64,
) -> Vec<(Vec<Token>, u64)> {
    let q_units: Vec<Vec<Token>> = query.iter().map(|&t| vec![t]).collect();
    let a_units: Vec<Vec<Token>> = alpha.iter().map(|&t| vec![t]).collect();
    let ball = ball_build::edit_ball(&q_units, &a_units, k, 1 << 22, &|u| (u[0], true))
        .expect("edit ball builds");
    let mut sc = crate::screen::surface_acceptor::NfaScratch::new(nfa.states());
    let (res, _) = nfa.survivors_stoppable_with_phase(
        &ball,
        50_000,
        64,
        5_000_000,
        64 * 1024 * 1024,
        &mut sc,
        &mut || false,
    );
    let strings = res.expect("survivors enumerate");
    let mut out = Vec::new();
    for s in strings {
        if let Some(c) = osa_cost(query, &s, cost, k) {
            if c <= max_cost {
                out.push((s, c));
            }
        }
    }
    out.sort_by(|a, b| (a.1, &a.0).cmp(&(b.1, &b.0)));
    out.dedup_by(|a, b| a.0 == b.0);
    // Double-check each emitted string is actually accepted by the NFA.
    for (s, _) in &out {
        assert!(
            nfa.accepts_bounded(s, &mut sc, 10_000, None)
                .ok()
                .expect("accepted check")
                .0
        );
    }
    out
}

fn osa_cost<C: WeightedEditCost>(q: &[Token], s: &[Token], cost: &C, max_edits: u8) -> Option<u64> {
    let (m, n) = (q.len(), s.len());
    let k = max_edits as usize;
    let inf = u64::MAX / 4;
    let mut dp = vec![vec![vec![inf; k + 1]; n + 1]; m + 1];
    dp[0][0][0] = 0;
    for i in 0..=m {
        for j in 0..=n {
            for e in 0..=k {
                let cur = dp[i][j][e];
                if cur == inf {
                    continue;
                }
                if i < m && e < k {
                    if let Some(c) = cost.delete(q[i]) {
                        dp[i + 1][j][e + 1] = dp[i + 1][j][e + 1].min(cur + c);
                    }
                }
                if j < n && e < k {
                    if let Some(c) = cost.insert(s[j]) {
                        dp[i][j + 1][e + 1] = dp[i][j + 1][e + 1].min(cur + c);
                    }
                }
                if i < m && j < n {
                    let ne = if q[i] == s[j] { e } else { e + 1 };
                    if ne <= k {
                        let op_cost = if q[i] == s[j] {
                            Some(0)
                        } else {
                            cost.substitute(q[i], s[j])
                        };
                        if let Some(c) = op_cost {
                            dp[i + 1][j + 1][ne] = dp[i + 1][j + 1][ne].min(cur + c);
                        }
                    }
                }
                if i + 1 < m
                    && j + 1 < n
                    && e < k
                    && q[i] != q[i + 1]
                    && q[i] == s[j + 1]
                    && q[i + 1] == s[j]
                {
                    if let Some(c) = cost.transpose(q[i], q[i + 1]) {
                        dp[i + 2][j + 2][e + 1] = dp[i + 2][j + 2][e + 1].min(cur + c);
                    }
                }
            }
        }
    }
    let best = *dp[m][n].iter().min().unwrap();
    (best < inf).then_some(best)
}

fn base_limits(max_cost: u64, max_results: usize) -> BestFirstLimits<'static> {
    BestFirstLimits {
        max_cost,
        max_results,
        max_pops: 200_000,
        interrupt: None,
        composed_damerau2: false,
    }
}

#[test]
fn matches_ball_reference_on_acyclic_diamond_and_asymmetric_costs() {
    // Diamond NFA accepting [0,1,2] via two paths (0->1->3->5 and 0->2->4->5).
    let nfa = SurfaceNfa::from_raw_for_test(
        4,
        0,
        vec![false, false, false, false, false, true, true],
        &[
            (0, 0, 1),
            (0, 0, 2),
            (0, 1, 1),
            (0, 2, 6),
            (1, 1, 3),
            (1, 0, 3),
            (2, 1, 4),
            (3, 2, 5),
            (4, 2, 5),
            (5, 3, 6),
            (6, 2, 6),
        ],
    );
    let alpha = [0u32, 1, 2, 3];
    let flat = FlatEditCost {
        insert: 100,
        delete: 100,
        substitute: 100,
        transpose: 80,
    };
    let asym = AsymmetricCost;
    for query in [&[0, 1, 2][..], &[0, 1, 2, 3][..], &[1, 0][..]] {
        for k in [0u8, 1, 2] {
            for max_cost in [0u64, 50, 100, 200, 250] {
                let want_flat = ball_reference(&nfa, query, &alpha, &flat, k, max_cost);
                let got_flat =
                    nfa.best_first_edit_strings(query, &flat, Some(k), base_limits(max_cost, 100));
                assert_eq!(got_flat.stop, BestFirstStopReason::Complete);
                assert_eq!(
                    got_flat.results, want_flat,
                    "flat q={query:?} k={k} mc={max_cost}"
                );

                let want_asym = ball_reference(&nfa, query, &alpha, &asym, k, max_cost);
                let got_asym =
                    nfa.best_first_edit_strings(query, &asym, Some(k), base_limits(max_cost, 100));
                assert_eq!(got_asym.stop, BestFirstStopReason::Complete);
                assert_eq!(
                    got_asym.results, want_asym,
                    "asym q={query:?} k={k} mc={max_cost}"
                );
            }
        }
    }
}

#[test]
fn matches_ball_reference_on_cyclic_nfa_and_guards_zero_cost_cycle() {
    // Accepts (0|1)* 2 with productive cycle on state 0.
    let nfa =
        SurfaceNfa::from_raw_for_test(3, 0, vec![false, true], &[(0, 0, 0), (0, 1, 0), (0, 2, 1)]);
    let alpha = [0u32, 1, 2];
    let flat = FlatEditCost {
        insert: 100,
        delete: 100,
        substitute: 100,
        transpose: 80,
    };
    let query = [0u32, 1, 2];
    for k in [0u8, 1, 2] {
        let want = ball_reference(&nfa, &query, &alpha, &flat, k, 200);
        let got = nfa.best_first_edit_strings(&query, &flat, Some(k), base_limits(200, 500));
        assert_eq!(got.stop, BestFirstStopReason::Complete);
        assert_eq!(got.results, want, "cyclic k={k}");
    }

    // Unbounded max_edits with zero-cost insert self-loop fails closed cleanly.
    struct ZeroInsert;
    impl WeightedEditCost for ZeroInsert {
        fn substitute(&self, f: Token, t: Token) -> Option<u64> {
            Some(if f == t { 0 } else { 10 })
        }
        fn insert(&self, _tok: Token) -> Option<u64> {
            Some(0)
        }
        fn delete(&self, _tok: Token) -> Option<u64> {
            Some(10)
        }
        fn transpose(&self, _f: Token, _s: Token) -> Option<u64> {
            Some(10)
        }
    }
    let z = nfa.best_first_edit_strings(&query, &ZeroInsert, None, base_limits(10, 10));
    assert_eq!(z.stop, BestFirstStopReason::ZeroCostCycle);

    // With bounded max_edits, even zero-cost inserts terminate cleanly.
    let zb = nfa.best_first_edit_strings(&query, &ZeroInsert, Some(1), base_limits(10, 50));
    assert_eq!(zb.stop, BestFirstStopReason::Complete);
    assert!(zb.results.iter().any(|(s, c)| s == &[0, 1, 2] && *c == 0));
}

#[test]
fn handles_empty_nfa_empty_query_max_results_step_cap_and_interrupt() {
    let flat = FlatEditCost {
        insert: 100,
        delete: 100,
        substitute: 100,
        transpose: 80,
    };
    let empty = SurfaceNfa::from_raw_for_test(2, 0, vec![], &[]);
    let res = empty.best_first_edit_strings(&[0], &flat, Some(2), base_limits(200, 10));
    assert_eq!(res.stop, BestFirstStopReason::Complete);
    assert!(res.results.is_empty());

    let nfa = SurfaceNfa::from_raw_for_test(
        3,
        0,
        vec![true, true, true],
        &[(0, 0, 1), (0, 1, 1), (1, 2, 2), (0, 2, 2)],
    );
    // Empty query returns "", "0", "1", "2" in deterministic (cost, tokens) order.
    let eq = nfa.best_first_edit_strings(&[], &flat, Some(1), base_limits(100, 10));
    assert_eq!(eq.stop, BestFirstStopReason::Complete);
    assert_eq!(
        eq.results,
        vec![(vec![], 0), (vec![0], 100), (vec![1], 100), (vec![2], 100),]
    );

    let zero_cap = nfa.best_first_edit_strings(&[], &flat, Some(1), base_limits(100, 0));
    assert_eq!(zero_cap.stop, BestFirstStopReason::MaxResults);
    assert!(zero_cap.results.is_empty());

    let top2 = nfa.best_first_edit_strings(&[], &flat, Some(1), base_limits(100, 2));
    assert_eq!(top2.stop, BestFirstStopReason::MaxResults);
    assert_eq!(top2.results, vec![(vec![], 0), (vec![0], 100)]);

    let step_cap = nfa.best_first_edit_strings(
        &[],
        &flat,
        Some(2),
        BestFirstLimits {
            max_cost: 200,
            max_results: 10,
            max_pops: 2,
            interrupt: None,
            composed_damerau2: false,
        },
    );
    assert_eq!(step_cap.stop, BestFirstStopReason::StepCap);

    let flag = AtomicBool::new(true);
    let stopped = nfa.best_first_edit_strings(
        &[],
        &flat,
        Some(2),
        BestFirstLimits {
            max_cost: 200,
            max_results: 10,
            max_pops: 100,
            interrupt: Some(&flag),
            composed_damerau2: false,
        },
    );
    assert_eq!(stopped.stop, BestFirstStopReason::Interrupted);

    let mut polls = 0usize;
    let stopped_cb =
        nfa.best_first_edit_strings_with_stop(&[], &flat, Some(2), base_limits(200, 10), || {
            polls += 1;
            polls >= 1
        });
    assert_eq!(stopped_cb.stop, BestFirstStopReason::Interrupted);
}

#[test]
fn detects_multistate_zero_cost_insert_cycle_and_skips_identity_substitute() {
    // Two-state zero-cost insert cycle (0 -> 1 -> 0) reaching final state 2 via token 1.
    let cycle = SurfaceNfa::from_raw_for_test(
        3,
        0,
        vec![false, false, true],
        &[(0, 0, 1), (1, 0, 0), (1, 1, 2)],
    );
    struct ZeroInsertZero;
    impl WeightedEditCost for ZeroInsertZero {
        fn insert(&self, tok: Token) -> Option<u64> {
            Some(if tok == 0 { 0 } else { 10 })
        }
        fn delete(&self, _q: Token) -> Option<u64> {
            Some(10)
        }
        fn substitute(&self, q: Token, tok: Token) -> Option<u64> {
            assert_ne!(q, tok, "exact match must never call substitute(q, q)");
            Some(10)
        }
        fn transpose(&self, _q0: Token, _q1: Token) -> Option<u64> {
            Some(10)
        }
    }
    let z = cycle.best_first_edit_strings(&[1], &ZeroInsertZero, None, base_limits(20, 10));
    assert_eq!(z.stop, BestFirstStopReason::ZeroCostCycle);
    assert!(z.results.is_empty());

    // Identity match with max_edits=0 and max_edits=1 never invokes substitute(q, q).
    let exact =
        SurfaceNfa::from_raw_for_test(3, 0, vec![false, false, true], &[(0, 1, 1), (1, 2, 2)]);
    for k in [Some(0), Some(1), None] {
        let r = exact.best_first_edit_strings(&[1, 2], &ZeroInsertZero, k, base_limits(20, 10));
        assert_eq!(r.stop, BestFirstStopReason::Complete);
        assert_eq!(r.results, vec![(vec![1, 2], 0)]);
    }

    // Dead zero-cost cycle unreachable from any final does not report ZeroCostCycle.
    let dead = SurfaceNfa::from_raw_for_test(
        4,
        0,
        vec![false, true, false, false],
        &[(0, 1, 1), (0, 0, 2), (2, 0, 3), (3, 0, 2)],
    );
    let d = dead.best_first_edit_strings(&[1], &ZeroInsertZero, None, base_limits(20, 10));
    assert_eq!(d.stop, BestFirstStopReason::Complete);
    assert_eq!(d.results, vec![(vec![1], 0)]);
}

#[test]
fn handles_unbounded_positive_cycle_zero_pops_overflow_mid_tier_and_nondomination() {
    // Positive-cost cyclic NFA with max_edits=None terminates cleanly via max_cost.
    let cyclic = SurfaceNfa::from_raw_for_test(2, 0, vec![false, true], &[(0, 0, 0), (0, 1, 1)]);
    let flat = FlatEditCost {
        insert: 100,
        delete: 100,
        substitute: 100,
        transpose: 80,
    };
    let pos = cyclic.best_first_edit_strings(&[1], &flat, None, base_limits(200, 20));
    assert_eq!(pos.stop, BestFirstStopReason::Complete);
    assert_eq!(
        pos.results,
        vec![(vec![1], 0), (vec![0, 1], 100), (vec![0, 0, 1], 200),]
    );

    // max_pops == 0 returns StepCap with empty results.
    let zp = cyclic.best_first_edit_strings(
        &[1],
        &flat,
        Some(1),
        BestFirstLimits {
            max_cost: 200,
            max_results: 10,
            max_pops: 0,
            interrupt: None,
            composed_damerau2: false,
        },
    );
    assert_eq!(zp.stop, BestFirstStopReason::StepCap);
    assert!(zp.results.is_empty());

    // u64::MAX cost overflow does not panic or wrap.
    let huge = FlatEditCost {
        insert: u64::MAX,
        delete: u64::MAX,
        substitute: u64::MAX,
        transpose: u64::MAX,
    };
    let ov = cyclic.best_first_edit_strings(&[0, 1], &huge, Some(2), base_limits(u64::MAX, 10));
    assert_eq!(ov.stop, BestFirstStopReason::Complete);
    assert_eq!(
        ov.results,
        vec![
            (vec![0, 1], 0),
            (vec![0, 0, 1], u64::MAX),
            (vec![1], u64::MAX),
        ]
    );

    // Mid-tier MaxResults selects lexicographically smallest string in the equal-cost tier.
    let tie = SurfaceNfa::from_raw_for_test(3, 0, vec![false, true], &[(0, 2, 1), (0, 0, 1)]);
    let t1 = tie.best_first_edit_strings(&[1], &flat, Some(1), base_limits(100, 1));
    assert_eq!(t1.stop, BestFirstStopReason::MaxResults);
    assert_eq!(t1.results, vec![(vec![0], 100)]);

    // Two paths reach identical (prefix="[2]", state=1, q_pos=1): del(0)+ins(2) (g=20, e=2) vs sub(0->2) (g=30, e=1).
    struct SplitCost;
    impl WeightedEditCost for SplitCost {
        fn insert(&self, _tok: Token) -> Option<u64> {
            Some(10)
        }
        fn delete(&self, _q: Token) -> Option<u64> {
            Some(10)
        }
        fn substitute(&self, q: Token, tok: Token) -> Option<u64> {
            assert_ne!(q, tok);
            Some(if q == 0 && tok == 2 { 30 } else { 10 })
        }
        fn transpose(&self, _q0: Token, _q1: Token) -> Option<u64> {
            None
        }
    }
    // Only the (g=30, e=1) path has edit budget left to turn query[1]=3 into 4 at final state 2.
    let nondom =
        SurfaceNfa::from_raw_for_test(5, 0, vec![false, false, true], &[(0, 2, 1), (1, 4, 2)]);
    let nd = nondom.best_first_edit_strings(&[0, 3], &SplitCost, Some(2), base_limits(100, 10));
    assert_eq!(nd.stop, BestFirstStopReason::Complete);
    assert_eq!(nd.results, vec![(vec![2, 4], 40)]);
}

#[test]
fn screen_surface_best_first_handles_base_union_and_replace_overlays() {
    use super::extra_top::ExtraTop;
    use super::table::EPS;
    use super::{Screen, ScreenCaps, SUPPLIED_TOP_MAX_BYTES};
    use crate::layer::{Input, NfaBuilder, NfaLayer, Output, ReduceCaps, ScreenLayers};
    use crate::{BuildMeter, Interrupt};

    let layer = |finals: &[u32], states: usize, arcs: &[(u32, u32, u32, u32)]| -> NfaLayer {
        let mut meter = BuildMeter::default_limits();
        let mut b = NfaBuilder::new("bf-ov", 4, &mut meter);
        for s in 0..states as u32 {
            b.add_state(finals.contains(&s)).unwrap();
        }
        b.set_start(0);
        for &(from, inp, out, to) in arcs {
            let i = if inp == EPS {
                Input::Eps
            } else {
                Input::Tok(inp)
            };
            let o = if out == EPS {
                Output::Eps
            } else {
                Output::Tok(out)
            };
            b.add_arc(from, i, o, to, &[], 0, 0).unwrap();
        }
        b.finish()
    };

    // Base accepts [0], [2]; extra adds [1]->[3] and overlaps [0] (dedup check).
    let raw = [
        layer(&[1, 2], 3, &[(0, EPS, 0, 1), (0, EPS, 2, 2)]),
        layer(
            &[0],
            1,
            &[(0, 0, 0, 0), (0, 1, 3, 0), (0, 2, 2, 0), (0, 3, 3, 0)],
        ),
    ];
    let reduced = ScreenLayers::build_per_layer(&raw, ReduceCaps::default());
    let extra_raw = [layer(&[1, 2], 3, &[(0, EPS, 1, 1), (0, EPS, 0, 2)])];
    let extra_reduced = ScreenLayers::build_per_layer(&extra_raw, ReduceCaps::default());
    let extra = ExtraTop::read(extra_reduced.refs()[0], SUPPLIED_TOP_MAX_BYTES).unwrap();

    let mut base = Screen::new(&reduced.refs(), ScreenCaps::default());
    assert!(base
        .add_surface_nfa(super::SurfaceBuildCaps::default(), &Interrupt::never())
        .unwrap());
    let es = base
        .build_extra_surface_nfa(
            &extra,
            super::SurfaceBuildCaps::default(),
            &Interrupt::never(),
        )
        .unwrap()
        .expect("extra surface builds");

    let flat = FlatEditCost {
        insert: 100,
        delete: 100,
        substitute: 100,
        transpose: 80,
    };
    let base_out = base
        .surface_best_first_edit_strings_with_stop(
            &[0],
            &flat,
            Some(1),
            base_limits(100, 10),
            || false,
        )
        .expect("base Tier-1 active");
    assert_eq!(base_out.stop, BestFirstStopReason::Complete);
    assert_eq!(base_out.results, vec![(vec![0], 0), (vec![2], 100)]);

    let mut union_s = base.fork();
    union_s
        .set_union_top_with_surface(extra.clone(), es.clone())
        .unwrap();
    let union_out = union_s
        .surface_best_first_edit_strings_with_stop(
            &[0],
            &flat,
            Some(1),
            base_limits(100, 10),
            || false,
        )
        .expect("union Tier-1 active");
    assert_eq!(union_out.stop, BestFirstStopReason::Complete);
    assert_eq!(
        union_out.results,
        vec![(vec![0], 0), (vec![2], 100), (vec![3], 100)]
    );

    let union_top2 = union_s
        .surface_best_first_edit_strings_with_stop(
            &[0],
            &flat,
            Some(1),
            base_limits(100, 2),
            || false,
        )
        .expect("union top2 active");
    assert_eq!(union_top2.stop, BestFirstStopReason::MaxResults);
    assert_eq!(union_top2.results, vec![(vec![0], 0), (vec![2], 100)]);

    let mut repl_s = base.fork();
    repl_s.set_replaced_top_with_surface(extra, es).unwrap();
    let repl_out = repl_s
        .surface_best_first_edit_strings_with_stop(
            &[3],
            &flat,
            Some(1),
            base_limits(100, 10),
            || false,
        )
        .expect("replace Tier-1 active");
    assert_eq!(repl_out.stop, BestFirstStopReason::Complete);
    assert_eq!(repl_out.results, vec![(vec![3], 0), (vec![0], 100)]);
}

#[test]
fn surface_nfa_min_len_to_final_prunes_dead_and_reduces_pops() {
    struct NoHintCost(FlatEditCost);
    impl WeightedEditCost for NoHintCost {
        fn insert(&self, tok: Token) -> Option<u64> {
            self.0.insert(tok)
        }
        fn delete(&self, q: Token) -> Option<u64> {
            self.0.delete(q)
        }
        fn substitute(&self, q: Token, tok: Token) -> Option<u64> {
            self.0.substitute(q, tok)
        }
        fn transpose(&self, q0: Token, q1: Token) -> Option<u64> {
            self.0.transpose(q0, q1)
        }
    }

    // State 0 accepts "a" via 0->1 (final), branches to a long chain 0->2->3->4->5->6 (final), and a dead sink 0->7->8.
    let nfa = SurfaceNfa::from_raw_for_test(
        5,
        0,
        vec![false, true, false, false, false, false, true, false, false],
        &[
            (0, 1, 1),
            (0, 2, 2),
            (2, 2, 3),
            (3, 2, 4),
            (4, 2, 5),
            (5, 2, 6),
            (0, 3, 7),
            (7, 3, 8),
        ],
    );
    assert_eq!(nfa.min_len_to_final(1), 0);
    assert_eq!(nfa.min_len_to_final(0), 1);
    assert_eq!(nfa.min_len_to_final(2), 4);
    assert_eq!(nfa.min_len_to_final(7), u32::MAX);
    assert!(!nfa.is_live(7));
    assert!(!nfa.is_live(8));

    let flat = FlatEditCost {
        insert: 100,
        delete: 100,
        substitute: 100,
        transpose: 80,
    };
    let no_hint = NoHintCost(flat);
    let with_hint = nfa.best_first_edit_strings(&[1], &flat, Some(2), base_limits(200, 10));
    let without_hint = nfa.best_first_edit_strings(&[1], &no_hint, Some(2), base_limits(200, 10));
    assert_eq!(with_hint.stop, BestFirstStopReason::Complete);
    assert_eq!(with_hint.results, without_hint.results);
    assert_eq!(with_hint.results, vec![(vec![1], 0)]);
    assert!(
        with_hint.pops <= without_hint.pops,
        "hinted pops {} should be <= unhinted pops {}",
        with_hint.pops,
        without_hint.pops
    );
}
