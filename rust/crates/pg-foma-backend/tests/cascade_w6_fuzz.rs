//! The cascade with phonology layers against plain HC over generated grammars, plus named rule cases.

mod cascade_fuzz;

use std::collections::BTreeSet;

use cascade_fuzz::features::Feature;
use cascade_fuzz::gate::{run, Admission, Candidate, GateConfig, Report};
use cascade_fuzz::gen::Generated;
use cascade_fuzz::hc::{self, Outcome, ReadoutMode, Status};
use pg_foma::cascade_intersect::{
    build_cascade, build_cascade_within, check_all, Accounting, BuildError,
};
use pg_foma::differential::multiset;
use pg_foma_runtime::cascade::analyzer::{CascadeAnalyzer, CascadeStatus};
use pg_foma_runtime::cascade::BuildMeter;
use pg_foma_runtime::confirm::{confirm_pin_groups, PinGroup};
use pg_grammar::model::{Grammar, LexEntryId, MRuleId, PhonRuleDef};
use pg_parse::Morpher;

struct CascadeCandidate {
    grammar: &'static Grammar,
    morpher: Morpher<'static>,
    admission: Admission,
    analyzer: Option<CascadeAnalyzer>,
    accounting: Option<Accounting>,
}

impl CascadeCandidate {
    fn build(generated: &Generated) -> Result<Self, String> {
        let grammar: &'static Grammar = Box::leak(Box::new(hc::load(generated)?));
        let morpher = hc::morpher(grammar, &generated.morpher);
        let refusals = check_all(grammar, generated.supplied_roots);
        let (admission, analyzer, accounting) = if refusals.is_empty() {
            let mut meter = BuildMeter::default_limits();
            match build_cascade(grammar, generated.supplied_roots, &mut meter) {
                Ok((layers, accounting)) => (
                    Admission::Admitted,
                    Some(CascadeAnalyzer::new(layers)),
                    Some(accounting),
                ),
                Err(e) => return Err(e.text()),
            }
        } else {
            let text = refusals
                .iter()
                .map(|r| r.text())
                .collect::<Vec<_>>()
                .join(" | ");
            if generated.refusal.is_some() {
                (Admission::Refused(text), None, None)
            } else {
                let shape = text.contains("phonology rule shape");
                if !shape && generated.features.iter().all(|f| W6_FEATURES.contains(f)) {
                    return Err(format!(
                        "not modelled ({text}) but every feature is in the W6 set: {:?}",
                        generated.features
                    ));
                }
                (Admission::NotModelled(text), None, None)
            }
        };
        Ok(CascadeCandidate {
            grammar,
            morpher,
            admission,
            analyzer,
            accounting,
        })
    }
}

fn outcome_of(grammar: &Grammar, status: Status, analyses: &[pg_parse::WordAnalysis]) -> Outcome {
    Outcome {
        status,
        multiset: multiset(analyses, grammar).unwrap_or_default(),
    }
}

impl Candidate for CascadeCandidate {
    fn admission(&self) -> Admission {
        self.admission.clone()
    }

    fn modes(&self) -> &[ReadoutMode] {
        &[ReadoutMode::Single]
    }

    fn analyze(&self, word: &str, _mode: ReadoutMode) -> Outcome {
        let analyzer = self.analyzer.as_ref().expect("admitted grammars analyse");
        let result = analyzer.analyze(self.grammar, &self.morpher, word);
        let status = match result.status {
            CascadeStatus::Complete => Status::Complete,
            CascadeStatus::InvalidShape => Status::InvalidShape,
            CascadeStatus::Incomplete(why) | CascadeStatus::Refused(why) => Status::Incomplete(why),
        };
        let analyses: Vec<_> = result.analyses.into_iter().map(|(a, _, _)| a).collect();
        outcome_of(self.grammar, status, &analyses)
    }

    fn restricted(
        &self,
        word: &str,
        roots: &BTreeSet<u32>,
        rules: &BTreeSet<u32>,
    ) -> Option<Outcome> {
        let group = PinGroup {
            roots: roots.iter().map(|&r| LexEntryId(r)).collect(),
            rules: rules.iter().map(|&r| MRuleId(r)).collect(),
        };
        let budget = self.morpher.word_budget();
        let confirmed = confirm_pin_groups(self.grammar, &self.morpher, word, &[group], &budget);
        let status = if confirmed.incomplete() {
            Status::Incomplete("confirmation".into())
        } else {
            Status::Complete
        };
        let analyses: Vec<_> = confirmed.analyses.into_iter().map(|(a, _, _)| a).collect();
        Some(outcome_of(self.grammar, status, &analyses))
    }
}

fn assert_green(report: &Report) {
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

/// Rewrite rules some stratum lists, counted once each.
fn rewrite_count(g: &Grammar) -> usize {
    let ids: BTreeSet<u32> = g
        .strata
        .iter()
        .flat_map(|s| s.prules.iter().map(|p| p.0))
        .filter(|&i| matches!(g.prules[i as usize], PhonRuleDef::Rewrite(_)))
        .collect();
    ids.len()
}

/// The switches W5 and W6 build; each must be exercised by grammars and by words HC applied it on.
const W6_FEATURES: [Feature; 28] = [
    Feature::Prefix,
    Feature::Suffix,
    Feature::Circumfix,
    Feature::NullAffix,
    Feature::TemplateOptionalSlot,
    Feature::TemplateRequiredSlot,
    Feature::RealizationalRule,
    Feature::RealizationalInRuleList,
    Feature::LinearStratum,
    Feature::UnorderedStratum,
    Feature::MultipleStrata,
    Feature::MaxAppsTwo,
    Feature::TwoNullAffixesOneZone,
    Feature::RewriteSubstitute,
    Feature::RewriteDelete,
    Feature::RewriteInsert,
    Feature::ModeSimultaneous,
    Feature::ModeIterative,
    Feature::DirLeftToRight,
    Feature::DirRightToLeft,
    Feature::FocusAnchored,
    Feature::AlphaVariable,
    Feature::AlphaAcrossGap,
    Feature::ClassByFeature,
    Feature::ClassBySegments,
    Feature::BoundaryInRuleContext,
    Feature::PhonologyInSeveralStrata,
    Feature::DropEnvironments,
];

/// Features of the rewrite rules W6 builds; each needs grammars and applied words.
const PHON_FEATURES: [Feature; 13] = [
    Feature::RewriteSubstitute,
    Feature::RewriteDelete,
    Feature::ModeSimultaneous,
    Feature::ModeIterative,
    Feature::DirLeftToRight,
    Feature::DirRightToLeft,
    Feature::FocusAnchored,
    Feature::AlphaVariable,
    Feature::AlphaAcrossGap,
    Feature::ClassByFeature,
    Feature::ClassBySegments,
    Feature::BoundaryInRuleContext,
    Feature::PhonologyInSeveralStrata,
];

#[test]
fn the_cascade_agrees_with_plain_hc_on_the_w6_feature_set() {
    let mut cfg = GateConfig::from_env();
    let full = cfg.seeds >= 250;
    cfg.min_inbound_grammars_per_feature = 0;
    cfg.min_applied_words_per_feature = 0;
    let (min_inbound, min_applied) = (2, 3);
    let report = run(&cfg, CascadeCandidate::build);
    assert_green(&report);
    assert!(report.t2_checked > 0 || cfg.seeds < 20, "no T2 word ran");
    if full {
        for f in PHON_FEATURES {
            let c = report.per_feature.get(&f).cloned().unwrap_or_default();
            let applied = if f == Feature::PhonologyInSeveralStrata {
                0
            } else {
                min_applied
            };
            assert!(
                c.inbound_grammars >= min_inbound && c.applied_words >= applied,
                "{f:?}: {c:?}"
            );
        }
        assert!(report.inbound > 0 && report.words_with_analysis > 0);
    }
}

#[test]
fn every_admitted_grammar_places_every_rewrite_rule_with_a_layer() {
    let cfg = GateConfig {
        seeds: 120,
        ..GateConfig::from_env()
    };
    let (mut admitted, mut with_rules) = (0, 0);
    for seed in cfg.start..cfg.start + cfg.seeds {
        let generated = cascade_fuzz::gen::generate(&cascade_fuzz::gen::Plan::for_seed(seed));
        let c = CascadeCandidate::build(&generated).unwrap_or_else(|e| panic!("seed {seed}: {e}"));
        if let Some(a) = &c.accounting {
            admitted += 1;
            let want: usize = rewrite_count(c.grammar);
            assert_eq!(a.placed_prules.len(), want, "seed {seed}");
            if want > 0 {
                with_rules += 1;
            }
        }
    }
    assert!(admitted > 0 && with_rules > 0, "{admitted} {with_rules}");
}

#[test]
fn a_tight_foma_budget_refuses_the_build_by_naming_the_rule_and_never_returns_fewer_layers() {
    let (mut refused, mut built) = (0, 0);
    for seed in 0..120u64 {
        let generated = cascade_fuzz::gen::generate(&cascade_fuzz::gen::Plan::for_seed(seed));
        let grammar: &'static Grammar = Box::leak(Box::new(hc::load(&generated).unwrap()));
        if !check_all(grammar, generated.supplied_roots).is_empty() || rewrite_count(grammar) == 0 {
            continue;
        }
        for units in [0u64, 1, 50, 5_000, u64::MAX] {
            let mut meter = BuildMeter::default_limits();
            match build_cascade_within(grammar, generated.supplied_roots, &mut meter, units) {
                Ok((_, a)) => {
                    built += 1;
                    assert_eq!(
                        a.placed_prules.len(),
                        rewrite_count(grammar),
                        "seed {seed} units {units}: fewer layers than rules"
                    );
                }
                Err(BuildError::Budget(b)) => {
                    refused += 1;
                    assert!(!b.what.is_empty(), "seed {seed}: {b:?}");
                }
                Err(other) => panic!("seed {seed} units {units}: {}", other.text()),
            }
        }
    }
    assert!(refused > 0, "no tight budget ever refused");
    assert!(built > 0, "no grammar built");
}

#[test]
fn a_simultaneous_two_token_focus_the_generator_keeps_apart_is_still_refused_by_name() {
    // Seed 2167: the sites cannot overlap, yet no simultaneous multi-token construction exists.
    let generated = cascade_fuzz::gen::generate(&cascade_fuzz::gen::Plan::for_seed(2167));
    assert!(generated.refusal.is_none());
    assert!(generated.features.contains(&Feature::FocusMultiToken));
    let c = CascadeCandidate::build(&generated).unwrap();
    match c.admission() {
        Admission::NotModelled(t) => assert!(
            t.contains("overlapping simultaneous multi-token focus"),
            "{t}"
        ),
        other => panic!("{other:?}"),
    }
}
