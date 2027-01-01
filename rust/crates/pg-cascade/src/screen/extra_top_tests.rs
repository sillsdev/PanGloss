//! Unit, differential, and planted-fault tests for [`ExtraTop`] and [`TopMode`].

use std::collections::BTreeSet;
use std::sync::Arc;

use super::ball_run::BallOutcome;
use super::coreach::CoReach;
use super::tests::{built_stack, nfa, random_word};
use super::{ball_tests, ExtraTop, Mutation, Screen, ScreenCaps, ScreenReason, Screened};
use crate::layer::{Input, Layer, NfaBuilder, NfaLayer, Output, ReduceCaps, ScreenLayers};
use crate::tests::Rng;
use crate::BuildMeter;

/// A simple trie layer writing each token sequence in `words` over `0..universe`.
fn trie_layer(universe: u32, words: &[Vec<u32>]) -> NfaLayer {
    let mut meter = BuildMeter::default_limits();
    let mut b = NfaBuilder::new("extra", universe, &mut meter);
    let start = b.add_state(false).unwrap();
    b.set_start(start);
    let end = b.add_state(true).unwrap();
    for w in words {
        let mut at = start;
        for &tok in w {
            let next = b.add_state(false).unwrap();
            b.add_arc(at, Input::Eps, Output::Tok(tok), next, &[], 0, 0)
                .unwrap();
            at = next;
        }
        b.add_arc(at, Input::Eps, Output::Eps, end, &[], 0, 0)
            .unwrap();
    }
    b.finish()
}

/// Union of two eager `NfaLayer`s via epsilon branches from a fresh start state.
fn union_layer(universe: u32, a: &NfaLayer, b_layer: &NfaLayer) -> NfaLayer {
    let mut meter = BuildMeter::default_limits();
    let mut builder = NfaBuilder::new("union", universe, &mut meter);
    let start = builder.add_state(false).unwrap();
    builder.set_start(start);
    for src in [a, b_layer] {
        let base = builder
            .add_state(src.states[src.start as usize].is_final)
            .unwrap();
        let mut ids = vec![base];
        for i in 1..src.states.len() {
            let s = builder.add_state(src.states[i].is_final).unwrap();
            ids.push(s);
        }
        // Map src.start to base (already index 0 if start == 0; remap cleanly below).
        let start_id = ids[src.start as usize];
        builder
            .add_arc(start, Input::Eps, Output::Eps, start_id, &[], 0, 0)
            .unwrap();
        for (i, st) in src.states.iter().enumerate() {
            let from = ids[i];
            for &ai in st
                .eps
                .iter()
                .chain(st.toks.iter().map(|(_, ai)| ai))
                .chain(st.classes.iter())
            {
                let arc = &src.arcs[ai as usize];
                let to = ids[arc.to as usize];
                let inp = match arc.input {
                    Input::Eps => Input::Eps,
                    Input::Tok(t) => Input::Tok(t),
                    Input::Class(_) => panic!("union_layer helper expects no class arcs"),
                };
                builder
                    .add_arc(from, inp, arc.output, to, &arc.tags, arc.weight, arc.edits)
                    .unwrap();
            }
        }
    }
    builder.finish()
}

fn for_all_words(uni: u32, max_len: usize, mut f: impl FnMut(&[u32])) {
    for len in 0..=max_len {
        let mut word = vec![0u32; len];
        loop {
            f(&word);
            let mut pos = len;
            while pos > 0 {
                pos -= 1;
                word[pos] += 1;
                if word[pos] < uni {
                    break;
                }
                word[pos] = 0;
                if pos == 0 {
                    pos = usize::MAX;
                    break;
                }
            }
            if len == 0 || pos == usize::MAX {
                break;
            }
        }
    }
}

#[test]
fn union_and_replace_match_rebuilt_stacks_with_coreach_on_base() {
    let mut rng = Rng(0x1582_5e1f);
    for trial in 0..16 {
        let depth = 2 + (trial % 3);
        let (uni, base_layers) = built_stack(&mut rng, depth);
        let lex = trie_layer(uni, &[vec![0], vec![1 % uni]]);
        // Make S strictly larger in state count than Lex so stale CoReach indexing would differ/panic.
        let mut extra_words = Vec::new();
        for _ in 0..6 {
            extra_words.push(random_word(&mut rng, uni));
        }
        let s_raw = trie_layer(uni, &extra_words);
        let s_red = s_raw.reduced(ReduceCaps::default());
        let extra = ExtraTop::read(&s_red, super::SUPPLIED_TOP_MAX_BYTES).unwrap();

        let mut stack_base = vec![lex.clone()];
        stack_base.extend(base_layers.iter().skip(1).cloned());
        let mut stack_union = vec![union_layer(uni, &lex, &s_raw)];
        stack_union.extend(base_layers.iter().skip(1).cloned());
        let mut stack_replace = vec![s_raw.clone()];
        stack_replace.extend(base_layers.iter().skip(1).cloned());

        let base_sl = ScreenLayers::build(&stack_base, ReduceCaps::default());
        let union_sl = ScreenLayers::build(&stack_union, ReduceCaps::default());
        let replace_sl = ScreenLayers::build(&stack_replace, ReduceCaps::default());

        let mut base = Screen::new(&base_sl.refs(), ScreenCaps::default());
        base.add_coreach(&mut BuildMeter::default_limits()).unwrap();
        let mut union_ov = base.with_extra_top(extra.clone());
        let mut replace_ov = base.with_replaced_top(extra.clone());
        let mut union_ref = Screen::new(&union_sl.refs(), ScreenCaps::default());
        let mut replace_ref = Screen::new(&replace_sl.refs(), ScreenCaps::default());

        let mut in_place = base.fork();
        for_all_words(uni, 3, |word| {
            let u_got = union_ov.screen(word);
            let u_exp = union_ref.screen(word);
            assert_eq!(u_got, u_exp, "trial {trial} union mismatch on {word:?}");

            in_place.set_union_top(extra.clone()).unwrap();
            assert_eq!(
                in_place.screen(word),
                u_exp,
                "trial {trial} in-place union mismatch on {word:?}"
            );
            in_place.reset_top();
            assert_eq!(
                in_place.screen(word),
                base.screen(word),
                "trial {trial} reset_top mismatch on {word:?}"
            );

            let r_got = replace_ov.screen(word);
            let r_exp = replace_ref.screen(word);
            assert_eq!(r_got, r_exp, "trial {trial} replace mismatch on {word:?}");
        });
    }
}

#[test]
fn single_layer_stack_supports_union_and_replace_and_catches_skip_fault() {
    let lex = nfa(3, &[false, true], &[(0, None, Some(0), 1)]);
    let extra_raw = nfa(
        3,
        &[false, false, true],
        &[(0, None, Some(1), 1), (1, None, Some(2), 2)],
    );
    let extra = ExtraTop::read(&extra_raw, super::SUPPLIED_TOP_MAX_BYTES).unwrap();
    let base = Screen::new(&[&lex], ScreenCaps::default());
    let mut u = base.with_extra_top(extra.clone());
    let mut r = base.with_replaced_top(extra.clone());

    assert_eq!(u.screen(&[0]), Screened::Yes);
    assert_eq!(u.screen(&[1, 2]), Screened::Yes);
    assert_eq!(u.screen(&[2]), Screened::No);

    assert_eq!(r.screen(&[0]), Screened::No);
    assert_eq!(r.screen(&[1, 2]), Screened::Yes);

    let mut faulty = u.fork().with_mutation(Mutation::SkipExtraTop);
    assert_eq!(
        faulty.screen(&[1, 2]),
        Screened::No,
        "planted SkipExtraTop fault must turn the unfused union comparison red"
    );
}

#[test]
fn planted_faults_catch_skipped_extra_top_and_reused_coreach() {
    // Lex accepts [0], S accepts [1]; layer 1 is identity on {0, 1}.
    let lex = nfa(2, &[false, true], &[(0, None, Some(0), 1)]);
    let s = nfa(2, &[false, true], &[(0, None, Some(1), 1)]);
    let id = nfa(
        2,
        &[true],
        &[(0, Some(0), Some(0), 0), (0, Some(1), Some(1), 0)],
    );
    let extra = ExtraTop::read(&s, super::SUPPLIED_TOP_MAX_BYTES).unwrap();
    let mut base = Screen::new(&[&lex, &id], ScreenCaps::default());
    base.add_coreach(&mut BuildMeter::default_limits()).unwrap();

    // Sound union accepts [1].
    let mut sound = base.with_extra_top(extra.clone());
    assert_eq!(sound.screen(&[1]), Screened::Yes);

    // Planted fault 1: skip S in fused_last.
    let mut skip = base
        .with_extra_top(extra.clone())
        .with_mutation(Mutation::SkipExtraTop);
    assert_eq!(skip.screen(&[1]), Screened::No);

    // Planted fault 2: reuse Lex's CoReach (forced all-dead) on S.
    let mut poisoned = base.fork();
    let n0 = poisoned.tables[poisoned.ids[0]].finals.len();
    let n1 = poisoned.tables[poisoned.plan.last().unwrap().unit.last().copied().unwrap()]
        .finals
        .len();
    poisoned.coreach = Arc::new(Some(CoReach::all_dead(n0, n1)));
    let mut bad_coreach = poisoned
        .with_extra_top(extra.clone())
        .with_mutation(Mutation::ExtraTopUsesCoreach);
    assert_eq!(bad_coreach.screen(&[1]), Screened::No);

    // Without the fault, even if coreach falsely kills Lex's pairs, S still runs unpruned and returns Yes.
    let mut clean_s = poisoned.with_extra_top(extra);
    assert_eq!(clean_s.screen(&[1]), Screened::Yes);
}

#[test]
fn extra_top_enforces_caps_guards_codec_and_ball_and_checks_alphabet() {
    let lex = nfa(2, &[false, true], &[(0, None, Some(0), 1)]);
    let id = nfa(
        2,
        &[true],
        &[(0, Some(0), Some(0), 0), (0, Some(1), Some(1), 0)],
    );
    let s = nfa(2, &[false, true], &[(0, None, Some(1), 1)]);

    assert_eq!(ExtraTop::read(&s, 1).err(), Some(ScreenReason::ByteCap));
    let extra = ExtraTop::read(&s, super::SUPPLIED_TOP_MAX_BYTES).unwrap();

    let mut base = Screen::new(&[&lex, &id], ScreenCaps::default());
    assert!(base.encode_tables().is_some());

    let mut union_s = base.with_extra_top(extra.clone());
    assert!(union_s.encode_tables().is_none());
    let b = ball_tests::ball(&[0], 2, 1);
    // `[0]` is Lex's word and `[1]` is S's: the union ball keeps both, the replaced one only S's.
    assert_ball_matches_candidates(&mut union_s, &b);
    let mut replace_s = base.with_replaced_top(extra.clone());
    assert!(replace_s.encode_tables().is_none());
    assert_ball_matches_candidates(&mut replace_s, &b);

    let tr = base.trace(&[0], 0);
    assert_eq!(
        union_s.query(&[0], &tr),
        Screened::Undecided(ScreenReason::SuppliedRoots)
    );
    assert_eq!(
        replace_s.query(&[0], &tr),
        Screened::Undecided(ScreenReason::SuppliedRoots)
    );

    // Alphabet mismatch is caught by both immutable and in-place APIs.
    let other = nfa(3, &[false, true], &[(0, None, Some(2), 1)]);
    let other_extra = ExtraTop::read(&other, super::SUPPLIED_TOP_MAX_BYTES).unwrap();
    assert_eq!(
        base.with_extra_top(other_extra.clone()).refusal(),
        Some(ScreenReason::AlphabetMismatch)
    );
    assert_eq!(
        base.with_replaced_top(other_extra.clone()).refusal(),
        Some(ScreenReason::AlphabetMismatch)
    );
    assert_eq!(
        base.set_union_top(other_extra.clone()).err(),
        Some(ScreenReason::AlphabetMismatch)
    );
    assert_eq!(
        base.set_replaced_top(other_extra).err(),
        Some(ScreenReason::AlphabetMismatch)
    );

    // Byte cap counts extra.bytes() in held_bytes().
    let tiny = ScreenCaps {
        max_bytes: extra.bytes().saturating_sub(1),
        ..ScreenCaps::default()
    };
    let tight_base = Screen::new(&[&lex, &id], ScreenCaps::default());
    let mut tight_union = tight_base.with_extra_top(extra);
    tight_union.begin_run(Some(tiny.max_bytes));
    assert_eq!(
        tight_union.screen(&[1]),
        Screened::Undecided(ScreenReason::ByteCap)
    );

    // Resetting restores encode_tables() and normal base behavior.
    assert!(base.encode_tables().is_some());
    assert_eq!(base.screen(&[0]), Screened::Yes);
    assert_eq!(base.screen(&[1]), Screened::No);
}

#[test]
fn query_base_with_extra_matches_lex_union_s_across_all_four_terms_and_magg() {
    use crate::layer::{Input, NfaBuilder, Output, ReduceCaps, Tag};
    use crate::query::{MarkSpec, QueryAnswer, QueryBase, QueryCaps};
    use crate::query_engine::{BitSet, QueryEngine, QueryEngineConfig, QueryPass, QueryTask};
    use crate::BuildMeter;

    // Alphabet: 0='a', 1='b', 2='c', 3='d', 4='e'
    let uni = 5u32;
    let tag_lex = Tag::root(0);
    let tag_s1 = Tag::root(1);
    let tag_s2 = Tag::root(2);
    let tag_r1 = Tag::rule(1);
    let tag_r2 = Tag::rule(2);

    let build_top = |entries: &[(&[u32], Tag)]| {
        let mut meter = BuildMeter::default_limits();
        let mut b = NfaBuilder::new("top", uni, &mut meter);
        let start = b.add_state(false).unwrap();
        b.set_start(start);
        let end = b.add_state(true).unwrap();
        for &(toks, tag) in entries {
            let mut at = start;
            for &t in toks {
                let next = b.add_state(false).unwrap();
                b.add_arc(at, Input::Eps, Output::Tok(t), next, &[], 0, 0)
                    .unwrap();
                at = next;
            }
            b.add_arc(at, Input::Eps, Output::Eps, end, &[tag], 0, 0)
                .unwrap();
        }
        b.finish()
    };
    let build_suffix = |suf: u32, rule_tag: Tag| {
        let mut meter = BuildMeter::default_limits();
        let mut b = NfaBuilder::new("suf", uni, &mut meter);
        let s0 = b.add_state(true).unwrap();
        let s1 = b.add_state(true).unwrap();
        b.set_start(s0);
        for t in 0..uni {
            b.add_arc(s0, Input::Tok(t), Output::Same, s0, &[], 0, 0)
                .unwrap();
        }
        b.add_arc(s0, Input::Eps, Output::Tok(suf), s1, &[rule_tag], 0, 0)
            .unwrap();
        b.finish()
    };

    // Lex has 1 short stem; S has 2 longer stems (more states than Lex!).
    let lex = build_top(&[(&[0], tag_lex)]);
    let s = build_top(&[(&[1, 2, 3], tag_s1), (&[2, 3, 4], tag_s2)]);
    let lex_union_s = build_top(&[(&[0], tag_lex), (&[1, 2, 3], tag_s1), (&[2, 3, 4], tag_s2)]);
    let z1 = build_suffix(3, tag_r1); // layer 1
    let z2 = build_suffix(4, tag_r2); // layer 2

    let layers_base = vec![lex.clone(), z1.clone(), z2.clone()];
    let layers_full = vec![lex_union_s, z1, z2];

    let words_owned: Vec<Vec<u32>> = vec![
        vec![0],
        vec![0, 3],
        vec![0, 4],
        vec![0, 3, 4],
        vec![1, 2, 3],
        vec![1, 2, 3, 3],
        vec![1, 2, 3, 4],
        vec![1, 2, 3, 3, 4],
        vec![2, 3, 4],
        vec![2, 3, 4, 3],
        vec![2, 3, 4, 4],
        vec![2, 3, 4, 3, 4],
        vec![4, 4],
    ];
    let word_refs: Vec<Option<&[u32]>> = words_owned.iter().map(|w| Some(w.as_slice())).collect();

    // Plain (Lex ∪ S) ∘ Z verdicts for plain_no pruning.
    let sl_full = crate::ScreenLayers::build_per_layer(&layers_full, ReduceCaps::default());
    let mut plain_screen = Screen::new(&sl_full.refs(), ScreenCaps::default());
    let plain_no: Vec<bool> = words_owned
        .iter()
        .map(|w| plain_screen.screen(w) == Screened::No)
        .collect();

    let spec = |tags: &[Tag]| {
        let mut m = MarkSpec::default();
        m.tags.extend(tags.iter().copied());
        m
    };
    let tasks: Vec<QueryTask> = vec![
        spec(&[tag_r1]),                  // layer 1 rule (unfused path)
        spec(&[tag_r2]),                  // layer 2 rule (fused_marked_last path!)
        spec(&[tag_lex]),                 // M(Lex) ∘ Z
        spec(&[tag_s1]),                  // M(S) ∘ Z only (`marked.is_empty()`!)
        spec(&[tag_s2, tag_r2]),          // mixed M(S) + S/Lex ∘ M(Z)
        spec(&[tag_lex, tag_s1, tag_r1]), // all four terms
    ]
    .into_iter()
    .map(|mark| QueryTask {
        passes: vec![QueryPass {
            mark,
            needs: BitSet::filled(words_owned.len(), true),
        }],
    })
    .collect();

    let caps = QueryCaps::default();
    let cfg = QueryEngineConfig::default().with_caps(caps).with_threads(1);
    let expected = QueryEngine::run(
        &layers_full,
        &word_refs,
        &tasks,
        &plain_no,
        cfg,
        &crate::Interrupt::never(),
    );
    assert!(expected.stopped.is_none());

    // Run with `extra_top = Some(&s)` both WITH and WITHOUT `M_agg` (`>= 4` queries).
    for skip_magg in [false, true] {
        let mut states: Vec<_> = tasks
            .iter()
            .map(|t| crate::QueryState::new(words_owned.len(), t.passes.len()))
            .collect();
        let jobs: Vec<_> = tasks
            .iter()
            .enumerate()
            .map(|(qi, t)| crate::FullPassJob {
                query_index: qi,
                pass_index: 0,
                mark: &t.passes[0].mark,
                needs: &t.passes[0].needs,
            })
            .collect();
        let cfg_extra = cfg.with_skip_magg(skip_magg);
        QueryEngine::run_full_passes_with_extra(
            &layers_base,
            Some(&s),
            &jobs,
            &mut states,
            &word_refs,
            &plain_no,
            cfg_extra,
            &crate::Interrupt::never(),
        )
        .unwrap();
        for (qi, (got, exp)) in states.iter().zip(&expected.queries).enumerate() {
            assert_eq!(
                got.answers, exp.answers,
                "query {qi} (skip_magg={skip_magg}) diverged"
            );
        }
    }

    // Sanity check positive hits for `S`-only and `r2` on `S`.
    assert_eq!(expected.queries[1].answers[6], Some(QueryAnswer::Maybe)); // [1,2,3,4] uses r2
    assert_eq!(expected.queries[3].answers[4], Some(QueryAnswer::Maybe)); // [1,2,3] uses s1
    assert_eq!(expected.queries[3].answers[8], Some(QueryAnswer::No)); // [2,3,4] is s2, not s1
    assert_eq!(expected.queries[3].answers[0], Some(QueryAnswer::No)); // [0] is lex

    // Planted fault 1: SkipExtraTopMarked must miss S ∘ M(Z) (both fused r2 and unfused r1!).
    let base = QueryBase::new_with_extra(&layers_base, Some(&s), caps, &crate::Interrupt::never())
        .unwrap();
    for (mark, word) in [
        (spec(&[tag_r2]), &[1, 2, 3, 4][..]),
        (spec(&[tag_r1]), &[1, 2, 3, 3][..]),
    ] {
        let q = base.build_query(&mark, &crate::Interrupt::never()).unwrap();
        let mut set = base.build_set(vec![q]);
        assert_eq!(set.answer(word, |_| true)[0], Some(QueryAnswer::Maybe));
        // Mutate directly via `Screen::mutation` on a fresh built query screen.
        let sl = crate::ScreenLayers::build_per_layer(&layers_base, ReduceCaps::default());
        let mut plain_s = Screen::new(&sl.refs(), ScreenCaps::default());
        let tr = plain_s.trace(word, 0);
        let r_tag = *mark.tags.iter().next().unwrap();
        let m_layer = layers_base[1]
            .marked(
                &crate::layer::LayerMark {
                    tag: &|t| t == r_tag,
                    changes: false,
                },
                &mut BuildMeter::default_limits(),
            )
            .unwrap();
        let m_layer2 = layers_base[2]
            .marked(
                &crate::layer::LayerMark {
                    tag: &|t| t == r_tag,
                    changes: false,
                },
                &mut BuildMeter::default_limits(),
            )
            .unwrap();
        let (carrier_idx, m_raw) = if let Some(m) = m_layer {
            (1, m)
        } else {
            (2, m_layer2.unwrap())
        };
        let m_red = m_raw.reduced(ReduceCaps::default());
        let s_red = s.reduced(ReduceCaps::default());
        let cache = super::shared::TableCache::new(caps.screen.max_bytes);
        let s_ct = super::shared::CachedTable::read(&s_red, caps.screen.max_bytes).unwrap();
        let mut qs = Screen::from_cached_with_extra(
            &[0, 1, 2],
            &sl.refs(),
            &[super::chain::CarrierLayers {
                layer: carrier_idx,
                marked: &m_red,
                sites: None,
            }],
            &[],
            Some(Ok(&s_ct)),
            None,
            vec![0, 1, 2],
            &cache,
            caps.screen,
        );
        assert_eq!(qs.query(word, &tr), Screened::Yes);
        qs.mutation = Some(Mutation::SkipExtraTopMarked);
        assert_eq!(
            qs.query(word, &tr),
            Screened::No,
            "SkipExtraTopMarked must turn S o M(Z) hit red"
        );
    }

    // Planted fault 2: SkipExtraMark must miss M(S) ∘ Z.
    let sl = crate::ScreenLayers::build_per_layer(&layers_base, ReduceCaps::default());
    let mut plain_s = Screen::new(&sl.refs(), ScreenCaps::default());
    let tr = plain_s.trace(&[1, 2, 3], 0);
    let em = s
        .marked(
            &crate::layer::LayerMark {
                tag: &|t| t == tag_s1,
                changes: false,
            },
            &mut BuildMeter::default_limits(),
        )
        .unwrap()
        .unwrap();
    let em_red = em.reduced(ReduceCaps::default());
    let cache = super::shared::TableCache::new(caps.screen.max_bytes);
    let mut qs = Screen::from_cached_with_extra(
        &[0, 1, 2],
        &sl.refs(),
        &[],
        &[],
        None,
        Some(&em_red),
        vec![0, 1, 2],
        &cache,
        caps.screen,
    );
    assert_eq!(qs.query(&[1, 2, 3], &tr), Screened::Yes);
    qs.mutation = Some(Mutation::SkipExtraMark);
    assert_eq!(
        qs.query(&[1, 2, 3], &tr),
        Screened::No,
        "SkipExtraMark must turn M(S) o Z hit red"
    );
}

/// The survivors of `screen_ball` are exactly the ball's strings `screen` answers `yes` for, one at a time.
fn assert_ball_matches_candidates(screen: &mut Screen, ball: &super::ball::Ball) -> usize {
    let expect: BTreeSet<Vec<u32>> = ball_tests::strings_of(ball)
        .into_iter()
        .filter(|w| screen.screen(w) == Screened::Yes)
        .collect();
    let BallOutcome::Survivors(got) = screen.screen_ball(ball, &mut |_| false) else {
        panic!("a small ball is decided");
    };
    assert_eq!(ball_tests::strings_of(&got), expect);
    expect.len()
}

#[test]
fn ball_under_union_and_replaced_tops_matches_candidate_screening_on_random_stacks() {
    let mut rng = Rng(0x1849_ba11);
    let (mut survived, mut only_extra, mut faulted) = (0, 0, 0);
    for trial in 0..24 {
        let (uni, layers) = built_stack(&mut rng, trial);
        let extra_words: Vec<Vec<u32>> = (0..3).map(|_| random_word(&mut rng, uni)).collect();
        let s_red = trie_layer(uni, &extra_words);
        let extra = ExtraTop::read(&s_red, super::SUPPLIED_TOP_MAX_BYTES).unwrap();
        let refs: Vec<&dyn Layer> = layers.iter().map(|l| l as &dyn Layer).collect();
        let base = Screen::new(&refs, ScreenCaps::default());
        let mut union_s = base.with_extra_top(extra.clone());
        let mut replace_s = base.with_replaced_top(extra);
        let mut plain = base.fork();
        let mut skipped = union_s.fork().with_mutation(Mutation::SkipExtraTop);
        for _ in 0..4 {
            let b = ball_tests::ball(&random_word(&mut rng, uni), uni, 2);
            let union_n = assert_ball_matches_candidates(&mut union_s, &b);
            survived += union_n + assert_ball_matches_candidates(&mut replace_s, &b);
            only_extra += union_n - assert_ball_matches_candidates(&mut plain, &b).min(union_n);
            if let BallOutcome::Survivors(got) = skipped.screen_ball(&b, &mut |_| false) {
                faulted += usize::from(ball_tests::strings_of(&got).len() < union_n);
            }
        }
    }
    assert!(survived > 100 && only_extra > 0, "{survived} {only_extra}");
    assert!(faulted > 0, "skipping S in the ball never lost a word");
}

#[test]
fn a_guess_top_survives_resets_and_refuses_supplied_and_replaced_tops() {
    let lex = nfa(2, &[false, true], &[(0, None, Some(0), 1)]);
    let id = nfa(
        2,
        &[true],
        &[(0, Some(0), Some(0), 0), (0, Some(1), Some(1), 0)],
    );
    let s = nfa(2, &[false, true], &[(0, None, Some(1), 1)]);
    let extra = ExtraTop::read(&s, super::SUPPLIED_TOP_MAX_BYTES).unwrap();

    let mut plain = Screen::new(&[&lex, &id], ScreenCaps::default());
    assert_eq!(plain.screen(&[1]), Screened::No);

    let mut guessed = plain.fork();
    guessed.set_guess_top(extra.clone()).unwrap();
    assert_ne!(guessed.screen(&[1]), Screened::No);
    guessed.reset_top();
    assert_ne!(guessed.screen(&[1]), Screened::No);
    assert_ne!(guessed.fork().screen(&[1]), Screened::No);
    assert_eq!(
        guessed.set_union_top(extra.clone()).err(),
        Some(ScreenReason::SuppliedRoots)
    );
    assert_eq!(
        guessed.set_replaced_top(extra.clone()).err(),
        Some(ScreenReason::SuppliedRoots)
    );
    let mut unguessed = guessed.fork_without_guess_top();
    assert_eq!(unguessed.screen(&[1]), Screened::No);
    assert_ne!(unguessed.screen(&[0]), Screened::No);
    unguessed.set_union_top(extra.clone()).unwrap();
    assert_ne!(unguessed.screen(&[1]), Screened::No);
    unguessed.reset_top();
    assert_eq!(unguessed.screen(&[1]), Screened::No);
    assert_eq!(
        guessed.with_extra_top(extra).refusal(),
        Some(ScreenReason::SuppliedRoots)
    );
    assert!(guessed.encode_tables().is_none());
    assert_eq!(plain.screen(&[1]), Screened::No);
}

#[test]
fn union_ball_respects_byte_cap_accounting_for_extra_bytes() {
    let lex = nfa(2, &[false, true], &[(0, None, Some(0), 1)]);
    let id = nfa(
        2,
        &[true],
        &[(0, Some(0), Some(0), 0), (0, Some(1), Some(1), 0)],
    );
    let s = nfa(2, &[false, true], &[(0, None, Some(1), 1)]);
    let extra = ExtraTop::read(&s, super::SUPPLIED_TOP_MAX_BYTES).unwrap();
    let b = ball_tests::ball(&[0], 2, 1);

    let base = Screen::new(&[&lex, &id], ScreenCaps::default());
    let mut union_s = base.with_extra_top(extra.clone());
    // Uncapped union ball keeps both `[0]` (Lex) and `[1]` (S).
    assert_ball_matches_candidates(&mut union_s, &b);

    // A byte cap smaller than `extra.bytes()` forces `Undecided(ByteCap)` on the union ball.
    union_s.begin_run(Some(extra.bytes().saturating_sub(1)));
    assert!(matches!(
        union_s.screen_ball(&b, &mut |_| false),
        BallOutcome::Undecided(ScreenReason::ByteCap)
    ));
}
