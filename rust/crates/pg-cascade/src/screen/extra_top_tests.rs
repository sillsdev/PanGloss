//! Unit, differential, and planted-fault tests for [`ExtraTop`] and [`TopMode`].

use std::sync::Arc;

use super::ball_run::BallOutcome;
use super::coreach::CoReach;
use super::tests::{built_stack, nfa, random_word};
use super::{ball_tests, ExtraTop, Mutation, Screen, ScreenCaps, ScreenReason, Screened};
use crate::layer::{Input, NfaBuilder, NfaLayer, Output, ReduceCaps, ScreenLayers};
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
    assert!(matches!(
        union_s.screen_ball(&b, &mut |_| false),
        BallOutcome::Undecided(ScreenReason::SuppliedRoots)
    ));

    let mut replace_s = base.with_replaced_top(extra.clone());
    assert!(replace_s.encode_tables().is_none());
    assert!(matches!(
        replace_s.screen_ball(&b, &mut |_| false),
        BallOutcome::Undecided(ScreenReason::SuppliedRoots)
    ));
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
