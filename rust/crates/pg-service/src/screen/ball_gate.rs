//! The ball seam on a real grammar, ignored: `BALL_GATE_GRAMMAR`, `_WORDS`, `_K`, `_N` and `_FULL` come from the environment; only counts print.

#![allow(clippy::print_stdout)]

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use pg_grammar::compile::test_support::compile_grammar;

use super::ball::Survivors;
use super::{Verdict, Word};
use crate::bounds::{Bounds, CancelToken};
use crate::candidates::{edit1, lower_nfd, units};
use crate::ops::suggest::alphabet_of;
use crate::{GrammarSource, LoadReport, Session};

fn env(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("{name} is not set"))
}

/// The candidates of `list` the screen does not answer `no` for, and how long it took.
fn not_no(session: &Session, list: &[String]) -> (BTreeSet<String>, Duration) {
    let words: Vec<Word> = list
        .iter()
        .enumerate()
        .map(|(index, w)| Word {
            index,
            wordform: w.clone(),
            count: 1,
        })
        .collect();
    let mut kept = BTreeSet::new();
    let started = Instant::now();
    session
        .screen(&pg_cascade::Interrupt::never())
        .unwrap()
        .run(
            &words,
            &[],
            1,
            None,
            |_| false,
            |row| {
                if row.outcome != Verdict::No {
                    kept.insert(list[row.index].clone());
                }
                Ok(())
            },
        )
        .unwrap();
    (kept, started.elapsed())
}

#[test]
#[ignore = "runner: cargo nextest run -p pg-service --features screen --run-ignored only -E 'test(ball_gate)' with the BALL_GATE_ variables set"]
fn ball_survivors_equal_candidate_at_a_time_on_a_real_grammar() {
    let (snapshot, _) =
        pg_fwdata::import_file(std::path::Path::new(&env("BALL_GATE_GRAMMAR"))).unwrap();
    let (grammar, _) = compile_grammar(&snapshot).unwrap();
    let session = Session::open(
        Arc::new(grammar),
        GrammarSource {
            semantic_hash: "ab".repeat(32),
            writing_system_digest: None,
        },
        pg_parse::EngineConfig::cli().with_guess(Some(false)),
        LoadReport::default(),
    );
    let k: u8 = env("BALL_GATE_K").parse().unwrap();
    let (n, full): (usize, usize) = (
        env("BALL_GATE_N").parse().unwrap(),
        env("BALL_GATE_FULL").parse().unwrap(),
    );
    let screen = session.screen(&pg_cascade::Interrupt::never()).unwrap();
    assert!(screen.refusal().is_none(), "the screen is refused");
    let seeds: Vec<String> = std::fs::read_to_string(env("BALL_GATE_WORDS"))
        .unwrap()
        .lines()
        .filter_map(|l| l.split('\t').next())
        .filter(|w| (5..=10).contains(&w.chars().count()))
        .take(3000)
        .map(str::to_string)
        .collect();
    let (accepted, _) = not_no(&session, &seeds);
    let accepted: Vec<&String> = seeds.iter().filter(|w| accepted.contains(*w)).collect();
    let alphabet = alphabet_of(&session);
    let ids = &screen.analyzer.as_ref().unwrap().char_ids;
    let cancel = CancelToken::new();
    let bounds = Bounds::unbounded(&cancel);
    let mut rng: u64 = 12345;
    let mut next = || {
        rng = rng
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (rng >> 33) as usize
    };
    let stride = (accepted.len() / (n * 3)).max(1);
    let (mut done, mut identical, mut undecided, mut ball_ms, mut checked) = (0, 0, 0, 0u128, 0);
    for (i, w) in accepted.iter().enumerate() {
        if i % stride != 0 || done >= n {
            continue;
        }
        let chars: Vec<char> = w.chars().collect();
        let mut m = chars.clone();
        let pos = next() % m.len();
        match next() % 4 {
            0 => {
                m.remove(pos);
            }
            1 => m[pos] = chars[next() % chars.len()],
            2 => m.insert(pos, chars[next() % chars.len()]),
            _ => {
                let p = pos.min(m.len() - 2);
                m.swap(p, p + 1);
            }
        }
        let miss: String = m.into_iter().collect();
        if miss == **w
            || not_no(&session, std::slice::from_ref(&miss))
                .0
                .contains(&miss)
        {
            continue;
        }
        done += 1;
        let started = Instant::now();
        let found = screen.survivors(&miss, k, &alphabet, &bounds, Duration::from_secs(600));
        let took = started.elapsed();
        ball_ms += took.as_millis();
        let Survivors::Words(found) = found else {
            undecided += 1;
            println!(
                "word {done}: undecided {found:?} after {} ms",
                took.as_millis()
            );
            continue;
        };
        let got: BTreeSet<String> = found.words.iter().cloned().collect();
        let mut all: BTreeSet<String> = BTreeSet::from([lower_nfd(&miss)]);
        for _ in 0..k {
            let more: Vec<String> = all
                .iter()
                .flat_map(|c| edit1(&units(c), &alphabet))
                .collect();
            all.extend(more);
        }
        let cands: Vec<String> = all
            .into_iter()
            .filter(|c| !c.is_empty() && c.chars().all(|ch| ids.contains_key(&ch)))
            .collect();
        if done <= full {
            let (want, slow) = not_no(&session, &cands);
            let same = want == got;
            identical += usize::from(same);
            checked += 1;
            println!("word {done}: k={k} ball_ms={} one_at_a_time_ms={} candidates={} survivors={} identical={same}", took.as_millis(), slow.as_millis(), cands.len(), got.len());
            assert!(same, "survivor sets differ");
        } else {
            let own: Vec<String> = got.iter().cloned().collect();
            let (still, _) = not_no(&session, &own);
            let rest: Vec<String> = cands
                .iter()
                .filter(|c| !got.contains(*c))
                .step_by((cands.len() / 4000).max(1))
                .cloned()
                .collect();
            let (leaked, sample_time) = not_no(&session, &rest);
            let est = sample_time.as_secs_f64() * cands.len() as f64 / rest.len().max(1) as f64;
            println!("word {done}: k={k} ball_ms={} est_one_at_a_time_s={est:.1} candidates={} survivors={} survivors_rejected={} leaked_of_sampled={}/{}", took.as_millis(), cands.len(), got.len(), own.len() - still.len(), leaked.len(), rest.len());
            assert_eq!(
                still.len(),
                own.len(),
                "a survivor is rejected one at a time"
            );
            assert!(
                leaked.is_empty(),
                "a non-survivor is accepted one at a time"
            );
            identical += 1;
        }
    }
    println!("done={done} consistent={identical} undecided={undecided} full_compared={checked} mean_ball_ms={}", ball_ms / done.max(1) as u128);
    assert!(done > 0 && identical + undecided == done);
}
