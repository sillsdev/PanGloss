//! Cascade fuzz gate: replay by seed is `CASCADE_FUZZ_REPLAY=<seed>`, a range `CASCADE_FUZZ_START`/`CASCADE_FUZZ_SEEDS`.

mod cascade_fuzz;

use cascade_fuzz::features::{CharKind, Feature, Refusal};
use cascade_fuzz::gate::{
    check_minimums, run, Admission, Candidate, GateConfig, PlainHc, Report, MIN_SEEDS_FOR_COVERAGE,
};
use cascade_fuzz::gen::{generate, AlphabetKind, Plan};
use cascade_fuzz::hc;
use cascade_fuzz::hc::{Outcome, ReadoutMode, Status};
use std::collections::BTreeSet;

#[test]
fn plain_hc_against_plain_hc_is_green() {
    let cfg = GateConfig::from_env();
    let report = run(&cfg, PlainHc::build);
    println!("{}", report.summary());
    assert!(
        report.failures.is_empty(),
        "{} failures, first 40:\n{}",
        report.failures.len(),
        report
            .failures
            .iter()
            .take(40)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}

#[test]
fn every_seed_renders_the_same_grammar_twice() {
    for seed in 0..60 {
        let plan = Plan::for_seed(seed);
        assert_eq!(generate(&plan).xml, generate(&plan).xml, "seed {seed}");
    }
}

#[test]
fn the_generator_can_draw_every_character_kind_and_the_grammar_loads() {
    let plan = Plan {
        seed: 1,
        features: [Feature::Suffix, Feature::Prefix].into_iter().collect(),
        refusal: None,
        alphabet: AlphabetKind::SpellerKinds,
        wide: false,
    };
    let generated = generate(&plan);
    assert_eq!(generated.kinds.len(), CharKind::ALL.len());
    let grammar = std::sync::Arc::new(
        hc::load(&generated).unwrap_or_else(|e| panic!("{e}\n{}", generated.xml)),
    );
    let morpher = hc::morpher(&grammar, &generated.morpher);
    let words = hc::generated_words(&morpher, &grammar, &generated, 400);
    assert!(words.len() > 20, "only {} words", words.len());
}

#[test]
fn every_refused_construct_is_generated_and_loads_in_plain_hc() {
    for (i, refusal) in Refusal::ALL.into_iter().enumerate() {
        let plan = Plan::for_seed(4 + 5 * i as u64);
        assert_eq!(plan.refusal, Some(refusal));
        let generated = generate(&plan);
        hc::load(&generated).unwrap_or_else(|e| panic!("{refusal:?}: {e}\n{}", generated.xml));
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Defect {
    None,
    DropAnalysis,
    InBoundIncomplete,
    Incomplete(&'static str),
    RestrictedDropsAnalysis,
    RestrictedInventsAnalysis,
}

/// Plain HC with a defect injected, to prove the gate can fail.
struct Defective {
    inner: PlainHc,
    defect: Defect,
    refusal_text: Option<String>,
}

impl Candidate for Defective {
    fn admission(&self) -> Admission {
        match &self.refusal_text {
            Some(t) => Admission::Refused(t.clone()),
            None => Admission::NotApplicable,
        }
    }
    fn modes(&self) -> &[ReadoutMode] {
        self.inner.modes()
    }
    fn analyze(&self, word: &str, mode: ReadoutMode) -> Outcome {
        let mut out = self.inner.analyze(word, mode);
        match self.defect {
            Defect::DropAnalysis => {
                out.multiset.pop();
            }
            Defect::InBoundIncomplete => out.status = Status::Incomplete("injected".into()),
            Defect::Incomplete(why) => out.status = Status::Incomplete(why.into()),
            _ => {}
        }
        out
    }
    fn restricted(
        &self,
        word: &str,
        roots: &BTreeSet<u32>,
        rules: &BTreeSet<u32>,
    ) -> Option<Outcome> {
        let mut out = self.inner.restricted(word, roots, rules)?;
        match self.defect {
            Defect::RestrictedDropsAnalysis => out.multiset.clear(),
            Defect::RestrictedInventsAnalysis => {
                if let Some(first) = out.multiset.first().cloned() {
                    let mut invented = first;
                    invented.identity.morphemes.push(Some("invented".into()));
                    out.multiset.push(invented);
                }
            }
            _ => {}
        }
        Some(out)
    }
}

fn small_config() -> GateConfig {
    GateConfig {
        start: 0,
        seeds: 12,
        ..GateConfig::from_env()
    }
}

fn defective(defect: Defect) -> Vec<String> {
    run(&small_config(), |g| {
        Ok(Defective {
            inner: PlainHc::build(g)?,
            defect,
            refusal_text: None,
        })
    })
    .failures
}

#[test]
fn a_candidate_that_loses_an_analysis_fails_the_gate() {
    let failures = defective(Defect::DropAnalysis);
    assert!(
        failures
            .iter()
            .any(|f| f.contains("replay: CASCADE_FUZZ_REPLAY=") && f.contains("analyses")),
        "{failures:?}"
    );
}

#[test]
fn an_incomplete_in_bound_analysed_word_fails_the_gate() {
    let failures = defective(Defect::InBoundIncomplete);
    assert!(
        failures
            .iter()
            .any(|f| f.contains("in-bound word incomplete")),
        "{failures:?}"
    );
}

#[test]
fn a_restricted_parse_that_loses_an_analysis_trips_l1() {
    let failures = defective(Defect::RestrictedDropsAnalysis);
    assert!(failures.iter().any(|f| f.contains("(L1)")), "{failures:?}");
}

#[test]
fn a_restricted_parse_that_invents_an_analysis_trips_l2() {
    let failures = defective(Defect::RestrictedInventsAnalysis);
    assert!(failures.iter().any(|f| f.contains("(L2)")), "{failures:?}");
}

#[test]
fn the_gate_without_a_defect_has_no_failures() {
    assert_eq!(defective(Defect::None), Vec::<String>::new());
}

#[test]
fn the_coverage_minimums_fail_when_a_switch_is_under_covered() {
    let cfg = GateConfig {
        seeds: MIN_SEEDS_FOR_COVERAGE,
        ..GateConfig::from_env()
    };
    let mut report = Report::default();
    check_minimums(&cfg, &mut report);
    assert!(
        report
            .failures
            .iter()
            .any(|f| f.contains("RealizationalRule") && f.contains("applied")),
        "no exemption may remain: {:?}",
        report.failures.len()
    );
    assert!(report
        .failures
        .iter()
        .any(|f| f.contains("in-bound grammars")));
    assert!(report
        .failures
        .iter()
        .any(|f| f.contains("character kinds")));
    let short = GateConfig { seeds: 12, ..cfg };
    let mut report = Report::default();
    check_minimums(&short, &mut report);
    assert!(report.failures.is_empty(), "short runs skip the minimums");
}

#[test]
fn a_refusal_must_name_the_construct() {
    let cfg = GateConfig {
        start: 4,
        seeds: 1,
        ..small_config()
    };
    let unnamed = run(&cfg, |g| {
        Ok(Defective {
            inner: PlainHc::build(g)?,
            defect: Defect::None,
            refusal_text: Some("unsupported".into()),
        })
    });
    assert_eq!(unnamed.failures.len(), 1, "{:?}", unnamed.failures);
    let named = run(&cfg, |g| {
        let text = g
            .refusal
            .expect("seed 4 is a refused construct")
            .named_construct()
            .to_string();
        Ok(Defective {
            inner: PlainHc::build(g)?,
            defect: Defect::None,
            refusal_text: Some(text),
        })
    });
    assert!(named.failures.is_empty(), "{:?}", named.failures);
}

#[test]
#[ignore = "waits for confirm_pin_groups (not yet in pg-foma-runtime); runner: cargo test -p pg-cascade-gates --test cascade -- --ignored t2_restricted_parse_through_the_cascade_confirm once it lands (fst-2 lead)"]
fn t2_restricted_parse_through_the_cascade_confirm() {
    unimplemented!("wire the cascade candidate's `restricted` to confirm_pin_groups, then run `gate::run` with it");
}

#[test]
fn the_fuzz_scale_windows_partition_the_full_seed_range() {
    use cascade_fuzz::{FuzzScale, SeedWindow};
    assert_eq!(FuzzScale::parse(Some("full")), FuzzScale::Full);
    assert_eq!(FuzzScale::parse(None), FuzzScale::Small { window: 0 });
    assert_eq!(
        FuzzScale::parse(Some("small@0000000f1234")),
        FuzzScale::Small { window: 7 }
    );
    assert_eq!(
        FuzzScale::Full.seed_window(250),
        SeedWindow {
            start: 0,
            len: 250,
            stride: 1
        }
    );
    let mut covered = BTreeSet::new();
    for window in 0..8 {
        let w = FuzzScale::Small { window }.seed_window(250);
        assert!((31..=32).contains(&w.len), "{w:?}");
        let seeds: BTreeSet<u64> = (0..w.len).map(|i| w.start + i * w.stride).collect();
        assert!(seeds.iter().all(|s| *s < 250), "{w:?}");
        assert!(covered.is_disjoint(&seeds), "windows overlap: {w:?}");
        covered.extend(seeds);
    }
    assert_eq!(covered, (0..250).collect::<BTreeSet<u64>>());
    let mut ran = vec![0u32; 16];
    for window in 0..8 {
        for shard in (0..16).filter(|&i| FuzzScale::Small { window }.runs_item(i / 2)) {
            ran[shard] += 1;
        }
    }
    assert_eq!(
        ran,
        vec![1; 16],
        "the eight windows run every whole-rule shard exactly once"
    );
    assert!((0..16).all(|i| FuzzScale::Full.runs_item(i / 2)));
}

/// The split fuzz sweeps (`..._seeds_000_066` and the rest) run exactly the seeds the one test over the whole window ran: at the full 250, at each one-eighth sample, and at explicit windows (the nightly 3000 from an arbitrary start, a replay, an empty window).
#[test]
fn the_fuzz_parts_run_every_seed_of_a_window_exactly_once() {
    use cascade_fuzz::parts::{
        index_range, part_config, seeds_of, CONFORMANCE_REST_PARTS, FUZZ_PARTS,
    };
    use cascade_fuzz::FuzzScale;
    // The parts tile the nominal range.
    for parts in [&FUZZ_PARTS[..], &CONFORMANCE_REST_PARTS[..]] {
        let mut next = 0;
        for &(lo, hi) in parts {
            assert_eq!(lo, next, "{parts:?} leaves a gap or overlaps");
            assert!(hi > lo);
            next = hi;
        }
        assert_eq!(next, 250);
        // A list of any length (the conformance fixtures) is cut into consecutive ranges that cover each item once.
        for n in [0u64, 1, 7, 250, 258, 1000] {
            let mut at = 0;
            for &(lo, hi) in parts {
                let r = index_range(n, lo, hi);
                assert!(r.start == at || r.is_empty(), "n={n} {parts:?}");
                if !r.is_empty() {
                    at = r.end;
                }
            }
            assert_eq!(at as u64, n, "n={n} {parts:?}");
        }
    }
    let mut windows: Vec<GateConfig> = Vec::new();
    for scale in
        std::iter::once(FuzzScale::Full).chain((0..8).map(|window| FuzzScale::Small { window }))
    {
        let w = scale.seed_window(250);
        windows.push(GateConfig {
            start: w.start,
            seeds: w.len,
            stride: w.stride,
            ..GateConfig::from_env()
        });
    }
    for (start, seeds) in [
        (0, 3000),
        (123_457, 3000),
        (999_000, 1000),
        (7, 1),
        (0, 0),
        (5, 249),
    ] {
        windows.push(GateConfig {
            start,
            seeds,
            stride: 1,
            ..GateConfig::from_env()
        });
    }
    for whole in windows {
        let mut ran: Vec<u64> = Vec::new();
        for (lo, hi) in FUZZ_PARTS {
            let part = part_config(&whole, lo, hi);
            assert_eq!(part.stride, whole.stride);
            ran.extend(seeds_of(&part));
        }
        // Parts are consecutive, so concatenated they are the window in order.
        assert_eq!(ran, seeds_of(&whole), "window {whole:?}");
    }
    // The full scale's parts are the nominal seed ranges themselves.
    let full = GateConfig {
        start: 0,
        seeds: 250,
        stride: 1,
        ..GateConfig::from_env()
    };
    for (lo, hi) in FUZZ_PARTS {
        assert_eq!(
            seeds_of(&part_config(&full, lo, hi)),
            (lo..hi).collect::<Vec<_>>()
        );
    }
}

/// Seed 394931 has the covered shape; `words` are asked of it with `defect` injected.
fn on_the_covered_shape(defect: Defect, words: &[&str]) -> Report {
    let cfg = GateConfig {
        start: 394_931,
        seeds: 1,
        only_words: Some(words.iter().map(|w| w.to_string()).collect()),
        ..GateConfig::from_env()
    };
    run(&cfg, |g| {
        Ok(Defective {
            inner: PlainHc::build(g)?,
            defect,
            refusal_text: None,
        })
    })
}

#[test]
fn a_budget_stop_on_the_covered_shape_is_counted_per_issue_not_failed() {
    let steps = on_the_covered_shape(Defect::Incomplete("ProductSteps"), &["aa", "sa"]);
    assert_eq!(steps.failures, Vec::<String>::new());
    assert!(steps.allowed.iter().all(|a| a.issue == "#685") && steps.allowed.len() == 2);
    let bytes = on_the_covered_shape(Defect::Incomplete("ProductBytes"), &["aa"]);
    assert_eq!(bytes.failures, Vec::<String>::new());
    assert!(bytes.allowed.iter().all(|a| a.issue == "#1171/#1173") && bytes.allowed.len() == 1);
}

#[test]
fn another_reason_or_a_lost_analysis_on_the_covered_shape_still_fails() {
    let other = on_the_covered_shape(Defect::Incomplete("ProductDeadline"), &["aa"]);
    assert!(
        other.allowed.is_empty() && !other.failures.is_empty(),
        "{:?}",
        other.failures
    );
    let lost = on_the_covered_shape(Defect::DropAnalysis, &["aa", "sa"]);
    assert!(
        lost.allowed.is_empty() && !lost.failures.is_empty(),
        "{:?}",
        lost.failures
    );
}

#[test]
fn a_budget_stop_off_the_covered_shape_still_fails() {
    let report = run(&small_config(), |g| {
        Ok(Defective {
            inner: PlainHc::build(g)?,
            defect: Defect::Incomplete("ProductSteps"),
            refusal_text: None,
        })
    });
    assert!(report.allowed.is_empty() && !report.failures.is_empty());
}

#[test]
fn more_budget_stops_than_the_ceiling_fail_the_gate() {
    let words = ["aa"; 25];
    let report = on_the_covered_shape(Defect::Incomplete("ProductSteps"), &words);
    assert_eq!(report.allowed.len(), 25);
    assert!(
        report
            .failures
            .iter()
            .any(|f| f.contains("exceed the ceiling 20")),
        "{:?}",
        report.failures
    );
}

#[test]
fn a_rootless_analysis_is_counted_and_shown_in_the_summary_not_failed() {
    let cfg = GateConfig {
        start: 403_090,
        seeds: 1,
        only_words: Some(vec!["aspa".to_owned()]),
        ..GateConfig::from_env()
    };
    let report = run(&cfg, PlainHc::build);
    assert!(
        report
            .failures
            .iter()
            .all(|f| !f.contains("lost an analysis")),
        "{:?}",
        report.failures
    );
    assert!(report.rootless_seen.contains(&(403_090, "aspa".to_owned())));
    assert!(
        !report.rootless_repicked.is_empty() || !report.rootless_skipped.is_empty(),
        "the root-less pick was neither re-picked nor skipped"
    );
    assert!(report.summary().contains("#1242 root-less analysis"));
}
