//! `ParseRun::stats` invariants: stats-off parity, determinism.

#[path = "csharp_port_common/mod.rs"]
mod csharp_port_common;

use pg_conformance_fixtures::require_fixture;
use pg_grammar_model::model::PhonRuleDef;
use pg_parse::Morpher;
use pg_parse::ParseOptions;
use pg_rules::stats::{Direction, ObjectKind, OverlayPhase, ParserWork, StatsCollector, StatsRow};
use pg_rules::trace::{TraceHandle, TreeTraceSink};

#[test]
fn alpha_environment_work_is_attributed_to_its_lexical_entry() {
    use pg_grammar_model::model::EnvironmentDef;
    let mut g = pg_grammar::load(include_str!("data/alpha-optional-environment.xml")).unwrap();
    let PhonRuleDef::Rewrite(rule) = &g.prules[0] else {
        panic!("expected the alpha rewrite rule");
    };
    let pattern = rule.subrules[0].right_env.clone().unwrap();
    g.entries[0].allomorphs[0]
        .environments
        .push(EnvironmentDef::new(false, None, Some(pattern)));
    let g = std::sync::Arc::new(g);
    let morpher = Morpher::new(g.clone(), usize::MAX);
    let (outcome, rows) = {
        let stats = morpher.stats_collector();
        let out = morpher
            .parse_word_run(
                "bg",
                &ParseOptions::default(),
                &pg_parse::ParseRun::default().stats(&stats),
            )
            .0;
        (out, stats.rows())
    };
    assert!(!outcome.analyses.is_empty());
    assert!(
        rows.iter().any(|row| {
            row.kind == ObjectKind::LexEntry
                && row.object_index == 0
                && row.allomorph == 1
                && row.direction == Direction::Synthesis
                && row.counters.work_steps > 1
        }),
        "the alpha environment's work must belong to its lexical entry"
    );
    let attributed: u64 = rows.iter().map(|row| row.counters.work_steps).sum();
    assert!(attributed <= outcome.work_steps as u64);
}

#[test]
fn parser_work_categories_cover_real_reservations_without_changing_totals() {
    let mut seen = [false; 3];
    for (g, cases) in fixture_cases() {
        let morpher = Morpher::new(g.clone(), usize::MAX);
        for case in cases {
            let opts = ParseOptions::default();
            let off = morpher.parse_word_opts(case.word, &opts);
            let (on, rows) = {
                let stats = morpher.stats_collector();
                let out = morpher
                    .parse_word_run(
                        case.word,
                        &opts,
                        &pg_parse::ParseRun::default().stats(&stats),
                    )
                    .0;
                (out, stats.rows())
            };
            assert_eq!(off.work_steps, on.work_steps, "{}", case.label);
            assert_eq!(off.analyses, on.analyses, "{}", case.label);
            assert!(
                rows.iter().map(|r| r.counters.work_steps).sum::<u64>() <= on.work_steps as u64
            );
            for row in rows
                .iter()
                .filter(|r| r.kind == ObjectKind::Parser && r.counters.work_steps > 0)
            {
                seen[row.object_index as usize] = true;
            }
        }
    }
    for category in ParserWork::ALL {
        assert!(seen[category.index() as usize], "missing {:?}", category);
    }
}

#[test]
fn cascade_reservations_follow_the_rule_and_only_successful_work_is_counted() {
    let (g, _) = fixture_cases()
        .into_iter()
        .find(|(g, _)| g.mrules.len() >= 2)
        .unwrap();
    let stats = StatsCollector::new(&g);
    let budget = pg_fst::work::WorkBudget::new(1);
    let _budget = budget.enter();
    let rules = [
        pg_grammar_model::model::MRuleId(1),
        pg_grammar_model::model::MRuleId(0),
    ];
    let cascade = pg_rules::cascade::Cascade::new(false, usize::MAX).with_rule_work_owner(
        Some(&stats),
        pg_grammar_model::model::StratumId(0),
        &rules,
        Direction::Analysis,
    );
    let result = cascade.permutation(2, 0, &|_, _: &i32| Vec::new(), &|n: &i32| *n);
    assert!(result.capped);
    let rows = stats.rows();
    assert_eq!(budget.used(), 1);
    assert_eq!(
        rows.iter()
            .filter(|row| row.kind == ObjectKind::MorphRule && row.object_index == 1)
            .map(|row| row.counters.work_steps)
            .sum::<u64>(),
        1
    );
    assert!(rows.iter().all(|row| row.kind != ObjectKind::MorphRule
        || row.object_index != 0
        || row.counters.work_steps == 0));
}

/// One fixture-provided word to replay, paired with the grammar it belongs to.
struct Case {
    label: &'static str,
    word: &'static str,
}

/// The two fixtures this gate replays, each with its own word list.
fn fixture_cases() -> Vec<(std::sync::Arc<pg_grammar_model::model::Grammar>, Vec<Case>)> {
    let austronesian = require_fixture("languages", "metathesis-phase-isolation");
    let truncate = require_fixture("edge-cases", "truncate-morphotactic-copy-u");

    vec![
        (
            std::sync::Arc::new(pg_grammar::load(&austronesian.load_grammar_xml()).unwrap()),
            vec![
                Case {
                    label: "sumulat",
                    word: "sumulat",
                },
                Case {
                    label: "keadilan",
                    word: "keadilan",
                },
                Case {
                    label: "katibɯd",
                    word: "katibɯd",
                },
                Case {
                    label: "katibɯt",
                    word: "katibɯt",
                },
                Case {
                    label: "pur",
                    word: "pur",
                },
            ],
        ),
        (
            std::sync::Arc::new(pg_grammar::load(&truncate.load_grammar_xml()).unwrap()),
            vec![Case {
                label: "om",
                word: "om",
            }],
        ),
    ]
}

/// The confirm pass must leave nonzero synthesis-direction rows across words that parse; checked in aggregate, not per-word, since a bare-root word legitimately involves no rule at all.
#[test]
fn synthesis_direction_rows_are_nonzero_for_words_that_parse() {
    let mut parsed = 0usize;
    let mut total_synth_attempts: u64 = 0;
    let mut total_synth_ns: u64 = 0;
    let mut total_synth_allomorph_work: u64 = 0;
    let mut total_synth_allomorph_ns: u64 = 0;
    for (g, cases) in fixture_cases() {
        let morpher = Morpher::new(g.clone(), usize::MAX);
        for case in &cases {
            let (outcome, rows) = {
                let stats = morpher.stats_collector();
                let out = morpher
                    .parse_word_run(
                        case.word,
                        &ParseOptions::default(),
                        &pg_parse::ParseRun::default().stats(&stats),
                    )
                    .0;
                (out, stats.rows())
            };
            if outcome.analyses.is_empty() {
                continue;
            }
            parsed += 1;
            total_synth_attempts += rows
                .iter()
                .filter(|r| r.kind == ObjectKind::MorphRule && r.direction == Direction::Synthesis)
                .map(|r| r.counters.attempts)
                .sum::<u64>();
            total_synth_ns += rows
                .iter()
                .filter(|r| r.kind == ObjectKind::MorphRule && r.direction == Direction::Synthesis)
                .map(|r| r.counters.self_time_ns)
                .sum::<u64>();
            total_synth_allomorph_work += rows
                .iter()
                .filter(|r| {
                    r.kind == ObjectKind::MorphRule
                        && r.direction == Direction::Synthesis
                        && r.allomorph > 0
                })
                .map(|r| r.counters.work)
                .sum::<u64>();
            total_synth_allomorph_ns += rows
                .iter()
                .filter(|r| {
                    r.kind == ObjectKind::MorphRule
                        && r.direction == Direction::Synthesis
                        && r.allomorph > 0
                })
                .map(|r| r.counters.self_time_ns)
                .sum::<u64>();
        }
    }
    assert!(parsed >= 1, "must have replayed at least one parsing word");
    assert!(
        total_synth_attempts >= 1,
        "at least one parsed word's confirm pass must leave a nonzero synthesis-direction \
         attempts row -- this is the gap that made the old, direction-less invariant unable to \
         detect the synthesis side going uninstrumented"
    );
    assert!(
        total_synth_ns > 0,
        "counted morphological synthesis must be timed"
    );
    assert!(
        total_synth_allomorph_work > 0,
        "fixture must exercise synthesis allomorphs"
    );
    assert!(
        total_synth_allomorph_ns > 0,
        "counted synthesis allomorphs must be timed"
    );
}

/// The rich collector must time the phon-rule and root-index work it counts; real fixtures prove both loops fire.
#[test]
fn traced_stats_time_phon_rules_in_both_directions_and_root_lookups() {
    let mut phon_analysis_ns = 0u64;
    let mut phon_synthesis_ns = 0u64;
    let mut root_index_ns = 0u64;
    let mut phon_work = 0u64;
    let mut phon_synthesis_work = 0u64;
    let mut root_work = 0u64;
    let mut morph_allomorph_work = 0u64;
    let mut morph_allomorph_ns = 0u64;

    for _ in 0..8 {
        for (g, cases) in fixture_cases() {
            let morpher = Morpher::new(g.clone(), usize::MAX);
            for case in &cases {
                let trace = TreeTraceSink::new();
                let started = std::time::Instant::now();
                let (_outcome, rows) = {
                    let stats = morpher.stats_collector();
                    let out = morpher
                        .parse_word_run(
                            case.word,
                            &ParseOptions::default(),
                            &pg_parse::ParseRun::default().trace(&trace).stats(&stats),
                        )
                        .0;
                    (out, stats.rows())
                };
                let elapsed_ns = started.elapsed().as_nanos();
                let timed_ns: u128 = rows
                    .iter()
                    .map(|row| u128::from(row.counters.self_time_ns))
                    .sum();
                assert!(
                    timed_ns <= elapsed_ns,
                    "{}: disjoint object time must fit inside parse elapsed ({} > {})",
                    case.label,
                    timed_ns,
                    elapsed_ns
                );
                for row in rows {
                    if row.kind == ObjectKind::PhonRule {
                        assert!(
                            row.counters.attempts > 0,
                            "{}: phon rule {} ({:?}) was timed but never counted",
                            case.label,
                            row.object_index,
                            row.direction
                        );
                    }
                    match (row.kind, row.direction) {
                        (ObjectKind::PhonRule, Direction::Analysis) => {
                            phon_analysis_ns += row.counters.self_time_ns;
                            phon_work += row.counters.work;
                        }
                        (ObjectKind::PhonRule, Direction::Synthesis) => {
                            phon_synthesis_ns += row.counters.self_time_ns;
                            phon_synthesis_work += row.counters.work;
                        }
                        (ObjectKind::RootIndex, Direction::Analysis) => {
                            root_index_ns += row.counters.self_time_ns;
                            root_work += row.counters.work;
                        }
                        (ObjectKind::MorphRule, Direction::Analysis) if row.allomorph > 0 => {
                            morph_allomorph_work += row.counters.work;
                            morph_allomorph_ns += row.counters.self_time_ns;
                        }
                        _ => {}
                    }
                }
            }
        }
    }

    assert!(
        phon_work > 0,
        "fixture must exercise recorded phonological work"
    );
    assert!(
        root_work > 0,
        "fixture must exercise recorded root-index work"
    );
    assert!(
        phon_analysis_ns > 0,
        "phonological analysis work must be timed"
    );
    assert!(
        phon_synthesis_ns > 0,
        "phonological synthesis work must be timed"
    );
    assert!(
        phon_synthesis_work > 0,
        "phonological synthesis work must be counted"
    );
    assert!(root_index_ns > 0, "root-index lookup work must be timed");
    assert!(
        morph_allomorph_work > 0,
        "fixture must exercise morphological allomorphs"
    );
    assert!(
        morph_allomorph_ns > 0,
        "traced morphological allomorph work must be timed"
    );
}

/// Stats-off and stats-on parses must produce byte-identical outcomes, never merely similar ones.
#[test]
fn stats_collection_does_not_change_the_parse_outcome() {
    for (g, cases) in fixture_cases() {
        let morpher = Morpher::new(g.clone(), usize::MAX);
        for case in &cases {
            let opts = ParseOptions::default();
            let off = morpher.parse_word_opts(case.word, &opts);
            let (on, _rows) = {
                let stats = morpher.stats_collector();
                let out = morpher
                    .parse_word_run(
                        case.word,
                        &opts,
                        &pg_parse::ParseRun::default().stats(&stats),
                    )
                    .0;
                (out, stats.rows())
            };

            assert_eq!(
                off.analyses, on.analyses,
                "{}: analyses must match",
                case.label
            );
            assert_eq!(
                off.structured, on.structured,
                "{}: structured analyses must match",
                case.label
            );
            assert_eq!(off.capped, on.capped, "{}: capped must match", case.label);
            assert_eq!(
                off.invalid_shape, on.invalid_shape,
                "{}: invalid_shape must match",
                case.label
            );
            assert_eq!(
                off.work_steps, on.work_steps,
                "{}: work_steps must match",
                case.label
            );
            assert_eq!(
                off.timed_out, on.timed_out,
                "{}: timed_out must match",
                case.label
            );
            assert_eq!(
                off.guessed, on.guessed,
                "{}: guessed must match",
                case.label
            );
            assert_eq!(
                off.candidates_generated, on.candidates_generated,
                "{}: candidates_generated must match",
                case.label
            );
        }
    }
}

/// The same word parsed twice with stats on must produce byte-identical counter rows.
#[test]
fn repeated_runs_produce_identical_rows() {
    for (g, cases) in fixture_cases() {
        let morpher = Morpher::new(g.clone(), usize::MAX);
        for case in &cases {
            let opts = ParseOptions::default();
            let (_o1, rows1) = {
                let stats = morpher.stats_collector();
                let out = morpher
                    .parse_word_run(
                        case.word,
                        &opts,
                        &pg_parse::ParseRun::default().stats(&stats),
                    )
                    .0;
                (out, stats.rows())
            };
            let (_o2, rows2) = {
                let stats = morpher.stats_collector();
                let out = morpher
                    .parse_word_run(
                        case.word,
                        &opts,
                        &pg_parse::ParseRun::default().stats(&stats),
                    )
                    .0;
                (out, stats.rows())
            };
            // Self time is wall-clock; only the counter projection is reproducible.
            let rows1: Vec<_> = rows1.iter().map(StatsRow::without_timing).collect();
            let rows2: Vec<_> = rows2.iter().map(StatsRow::without_timing).collect();
            assert_eq!(
                rows1, rows2,
                "{}: repeated parses must yield identical stats rows",
                case.label
            );
        }
    }
}

/// Stats rows must be thread-count invariant: a concurrent parse must match a single-threaded baseline.
#[test]
fn rows_are_identical_across_concurrent_threads() {
    for (g, cases) in fixture_cases() {
        let morpher = Morpher::new(g.clone(), usize::MAX);
        for case in &cases {
            let opts = ParseOptions::default();
            let (_baseline_outcome, baseline_raw) = {
                let stats = morpher.stats_collector();
                let out = morpher
                    .parse_word_run(
                        case.word,
                        &opts,
                        &pg_parse::ParseRun::default().stats(&stats),
                    )
                    .0;
                (out, stats.rows())
            };
            let baseline_rows: Vec<_> = baseline_raw.iter().map(StatsRow::without_timing).collect();

            std::thread::scope(|scope| {
                let handles: Vec<_> = (0..4)
                    .map(|_| scope.spawn(|| { let stats = morpher.stats_collector(); let out = morpher.parse_word_run(case.word, &opts, &pg_parse::ParseRun::default().stats(&stats)).0; (out, stats.rows()) }.1))
                    .collect();
                for h in handles {
                    let rows = h.join().expect("worker thread must not panic");
                    let rows: Vec<_> = rows.iter().map(StatsRow::without_timing).collect();
                    assert_eq!(
                        rows, baseline_rows,
                        "{}: a concurrent parse must yield the same stats rows as the single-threaded baseline",
                        case.label
                    );
                }
            });
        }
    }
}

fn assert_same_trace(
    left: &TreeTraceSink,
    left_handle: TraceHandle,
    right: &TreeTraceSink,
    right_handle: TraceHandle,
) {
    let left_node = left.node(left_handle);
    let right_node = right.node(right_handle);
    assert_eq!(left_node.type_, right_node.type_);
    assert_eq!(left_node.source, right_node.source);
    assert_eq!(left_node.subrule_index, right_node.subrule_index);
    assert_eq!(left_node.failure_reason, right_node.failure_reason);
    assert_eq!(
        format!("{:?}", left_node.input),
        format!("{:?}", right_node.input)
    );
    assert_eq!(
        format!("{:?}", left_node.output),
        format!("{:?}", right_node.output)
    );
    assert_eq!(left_node.children.len(), right_node.children.len());
    for (left_child, right_child) in left_node.children.into_iter().zip(right_node.children) {
        assert_same_trace(left, left_child, right, right_child);
    }
}

/// A traced stats run must match the ordinary traced parse and remain deterministic.
#[test]
fn traced_stats_run_matches_separate_trace_and_stats_runs() {
    let (g, cases) = fixture_cases().into_iter().next().expect("fixture cases");
    let morpher = Morpher::new(g.clone(), usize::MAX);
    let case = cases.first().expect("at least one fixture case");
    let opts = ParseOptions::default();

    let ordinary_trace = TreeTraceSink::new();
    let traced = morpher
        .parse_word_run(
            case.word,
            &opts,
            &pg_parse::ParseRun::default().trace(&ordinary_trace),
        )
        .0;

    let detailed_trace = TreeTraceSink::new();
    let (combined, combined_rows) = {
        let stats = morpher.stats_collector();
        let out = morpher
            .parse_word_run(
                case.word,
                &opts,
                &pg_parse::ParseRun::default()
                    .trace(&detailed_trace)
                    .stats(&stats),
            )
            .0;
        (out, stats.rows())
    };
    let repeated_trace = TreeTraceSink::new();
    let (_repeated, repeated_rows) = {
        let stats = morpher.stats_collector();
        let out = morpher
            .parse_word_run(
                case.word,
                &opts,
                &pg_parse::ParseRun::default()
                    .trace(&repeated_trace)
                    .stats(&stats),
            )
            .0;
        (out, stats.rows())
    };

    assert_eq!(combined.analyses, traced.analyses);
    assert_eq!(combined.structured, traced.structured);
    assert_eq!(combined.capped, traced.capped);
    assert_eq!(combined.invalid_shape, traced.invalid_shape);
    assert_eq!(combined.work_steps, traced.work_steps);
    assert_eq!(combined.timed_out, traced.timed_out);
    assert_eq!(combined.guessed, traced.guessed);
    assert_eq!(combined.candidates_generated, traced.candidates_generated);

    let repeated_rows: Vec<_> = repeated_rows.iter().map(StatsRow::without_timing).collect();
    let combined_rows: Vec<_> = combined_rows.iter().map(StatsRow::without_timing).collect();
    assert_eq!(combined_rows, repeated_rows);
    assert_same_trace(
        &ordinary_trace,
        ordinary_trace.root().expect("ordinary trace root"),
        &detailed_trace,
        detailed_trace.root().expect("detailed trace root"),
    );
    assert_same_trace(
        &detailed_trace,
        detailed_trace.root().expect("detailed trace root"),
        &repeated_trace,
        repeated_trace.root().expect("repeated trace root"),
    );
}
/// A suffix rule appending "z" to any posV root, used to peel a candidate root back off for the `no_root` gate.
const Z_SUFFIX_MRULE: &str = r#"
  <MorphologicalRule id="mrZ" requiredPartsOfSpeech="posV"><Name>z_suffix</Name><MorphemeId>Z</MorphemeId>
    <MorphologicalSubrules>
      <MorphologicalSubrule id="subZ">
        <MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
        <MorphologicalOutput><CopyFromInput index="1" /><InsertSegments><PhoneticShape>z</PhoneticShape></InsertSegments></MorphologicalOutput>
      </MorphologicalSubrule>
    </MorphologicalSubrules>
  </MorphologicalRule>
"#;

/// `no_root` fires on the mrZ rule's own candidate only when its peeled root is missing lexically.
#[test]
fn no_root_fires_only_when_lexical_lookup_finds_nothing() {
    let g = std::sync::Arc::new(csharp_port_common::build_grammar(
        "",
        "",
        Z_SUFFIX_MRULE,
        "mrZ",
        "",
    ));
    let m = Morpher::new(g.clone(), usize::MAX);

    // "dat" (entry 9) + "z" peels back to a real root: the mrZ rule's own candidate must record no no_root.
    let (clean, clean_rows) = {
        let stats = m.stats_collector();
        let out = m
            .parse_word_run(
                "datz",
                &ParseOptions::default(),
                &pg_parse::ParseRun::default().stats(&stats),
            )
            .0;
        (out, stats.rows())
    };
    assert!(
        !clean.analyses.is_empty(),
        "datz must parse cleanly via entry 9 (dat) + the z suffix"
    );
    let clean_mrule_no_root: u64 = clean_rows
        .iter()
        .filter(|r| r.kind == ObjectKind::MorphRule)
        .map(|r| r.counters.no_root)
        .sum();
    assert_eq!(
        clean_mrule_no_root, 0,
        "the z-suffix rule's peeled candidate matched a real root, so it must record no no_root"
    );

    // "vu" is not a lexical entry, so peeling "vuz" back to "vu" is a dead end.
    let (dead, dead_rows) = {
        let stats = m.stats_collector();
        let out = m
            .parse_word_run(
                "vuz",
                &ParseOptions::default(),
                &pg_parse::ParseRun::default().stats(&stats),
            )
            .0;
        (out, stats.rows())
    };
    assert!(
        dead.analyses.is_empty(),
        "vuz's peeled root vu is not in the lexicon, so it must have no analyses"
    );
    let dead_mrule_no_root: u64 = dead_rows
        .iter()
        .filter(|r| r.kind == ObjectKind::MorphRule)
        .map(|r| r.counters.no_root)
        .sum();
    assert!(
        dead_mrule_no_root >= 1,
        "peeling to a root the lexicon does not contain must record no_root on the rule that peeled it"
    );
}

/// Two differently-spelled allomorphs of one root: only the matched one is proposed (machine#627), so the sibling is never rebuilt and `surface_mismatch` stays zero.
#[test]
fn surface_mismatch_stays_zero_for_a_sibling_allomorph_the_search_did_not_match() {
    let extra_lexicon = r#"
      <LexicalEntry id="eSm" partOfSpeech="posV">
        <Allomorphs>
          <Allomorph id="aSm1"><PhoneticShape>bu</PhoneticShape></Allomorph>
          <Allomorph id="aSm2"><PhoneticShape>bo</PhoneticShape></Allomorph>
        </Allomorphs>
        <MorphemeId>SM</MorphemeId>
      </LexicalEntry>
    "#;
    let g = std::sync::Arc::new(csharp_port_common::build_grammar_w5(
        "",
        "",
        "",
        "",
        "",
        extra_lexicon,
    ));
    let m = Morpher::new(g.clone(), usize::MAX);

    let (outcome, rows) = {
        let stats = m.stats_collector();
        let out = m
            .parse_word_run(
                "bu",
                &ParseOptions::default(),
                &pg_parse::ParseRun::default().stats(&stats),
            )
            .0;
        (out, stats.rows())
    };
    assert!(
        !outcome.analyses.is_empty(),
        "bu must parse via allomorph aSm1"
    );
    let mismatch_sum: u64 = rows
        .iter()
        .filter(|r| r.kind == ObjectKind::LexEntry)
        .map(|r| r.counters.surface_mismatch)
        .sum();
    assert_eq!(
        mismatch_sum, 0,
        "allomorph aSm2 (bo) is a sibling of the matched aSm1 and is not proposed for synthesis"
    );
}

/// `uses` is non-zero for the root entry behind a surviving analysis, and zero for a word with none.
#[test]
fn uses_is_nonzero_for_a_surviving_analysis_and_zero_for_a_word_with_no_analyses() {
    let g = std::sync::Arc::new(csharp_port_common::build_grammar("", "", "", "", ""));
    let m = Morpher::new(g.clone(), usize::MAX);

    let (clean, clean_rows) = {
        let stats = m.stats_collector();
        let out = m
            .parse_word_run(
                "dat",
                &ParseOptions::default(),
                &pg_parse::ParseRun::default().stats(&stats),
            )
            .0;
        (out, stats.rows())
    };
    assert!(!clean.analyses.is_empty(), "dat must parse via entry 9");
    let uses_sum: u64 = clean_rows
        .iter()
        .filter(|r| r.kind == ObjectKind::LexEntry)
        .map(|r| r.counters.uses)
        .sum();
    assert!(
        uses_sum >= 1,
        "the root lexical entry behind a surviving analysis must show uses >= 1"
    );

    let (dead, dead_rows) = {
        let stats = m.stats_collector();
        let out = m
            .parse_word_run(
                "zzzzz",
                &ParseOptions::default(),
                &pg_parse::ParseRun::default().stats(&stats),
            )
            .0;
        (out, stats.rows())
    };
    assert!(
        dead.analyses.is_empty(),
        "zzzzz must match no lexical entry at all"
    );
    let dead_uses: u64 = dead_rows.iter().map(|r| r.counters.uses).sum();
    assert_eq!(
        dead_uses, 0,
        "a word with no surviving analyses must record uses nowhere"
    );
}

#[test]
fn phonological_rule_uses_commit_only_for_surviving_analyses() {
    let (g, _) = fixture_cases().into_iter().next().unwrap();
    let prule = g
        .prules
        .iter()
        .position(|rule| matches!(rule, PhonRuleDef::Rewrite(rule) if rule.xml_id == "prNonContig"))
        .expect("fixture must define prNonContig") as u32;
    let m = Morpher::new(g.clone(), usize::MAX);

    let (accepted, accepted_rows) = {
        let stats = m.stats_collector();
        let out = m
            .parse_word_run(
                "katibɯd",
                &ParseOptions::default(),
                &pg_parse::ParseRun::default().stats(&stats),
            )
            .0;
        (out, stats.rows())
    };
    assert!(
        !accepted.analyses.is_empty(),
        "katibɯd must survive confirmation"
    );
    let accepted_uses: u64 = accepted_rows
        .iter()
        .filter(|row| {
            row.kind == ObjectKind::PhonRule
                && row.object_index == prule
                && row.direction == Direction::Synthesis
        })
        .map(|row| row.counters.uses)
        .sum();
    assert!(
        accepted_uses > 0,
        "prNonContig must be used by the surviving analysis"
    );

    let (rejected, rejected_rows) = {
        let stats = m.stats_collector();
        let out = m
            .parse_word_run(
                "katibɯt",
                &ParseOptions::default(),
                &pg_parse::ParseRun::default().stats(&stats),
            )
            .0;
        (out, stats.rows())
    };
    assert!(
        rejected.analyses.is_empty(),
        "katibɯt must have no surviving analysis"
    );
    let rule_applied = rejected_rows.iter().any(|row| {
        row.kind == ObjectKind::PhonRule
            && row.object_index == prule
            && row.direction == Direction::Analysis
            && row.counters.outputs > 0
    });
    assert!(
        rule_applied,
        "prNonContig must apply before lexical lookup rejects the candidate"
    );
    let rejected_uses: u64 = rejected_rows
        .iter()
        .filter(|row| row.kind == ObjectKind::PhonRule)
        .map(|row| row.counters.uses)
        .sum();
    assert_eq!(
        rejected_uses, 0,
        "rejected candidates must not commit phonological uses"
    );
}

/// A bare-root candidate (no rule ever applies) that fails lexical lookup must not drop `no_root`.
#[test]
fn no_root_survives_a_bare_root_candidate_with_no_rule_applied() {
    let g = std::sync::Arc::new(csharp_port_common::build_grammar("", "", "", "", ""));
    let m = Morpher::new(g.clone(), usize::MAX);

    let (dead, rows) = {
        let stats = m.stats_collector();
        let out = m
            .parse_word_run(
                "zzzzz",
                &ParseOptions::default(),
                &pg_parse::ParseRun::default().stats(&stats),
            )
            .0;
        (out, stats.rows())
    };
    assert!(
        dead.analyses.is_empty(),
        "zzzzz must match no rule and no lexical entry"
    );
    let no_root_sum: u64 = rows.iter().map(|r| r.counters.no_root).sum();
    assert!(
        no_root_sum >= 1,
        "a bare-root candidate that fails lexical lookup must record no_root somewhere, not vanish"
    );
    let root_index_no_root: u64 = rows
        .iter()
        .filter(|r| r.kind == ObjectKind::RootIndex)
        .map(|r| r.counters.no_root)
        .sum();
    assert!(
        root_index_no_root >= 1,
        "with no rule on the trail, no_root must be charged to the stratum's root_index row"
    );
}

/// A real root-index lookup records nonzero raw work rather than a confident zero.
#[test]
fn root_index_work_is_nonzero_for_a_real_lookup() {
    let g = std::sync::Arc::new(csharp_port_common::build_grammar("", "", "", "", ""));
    let m = Morpher::new(g.clone(), usize::MAX);
    let (outcome, rows) = {
        let stats = m.stats_collector();
        let out = m
            .parse_word_run(
                "dat",
                &ParseOptions::default(),
                &pg_parse::ParseRun::default().stats(&stats),
            )
            .0;
        (out, stats.rows())
    };
    assert!(!outcome.analyses.is_empty(), "dat must parse via entry 9");
    let root_index_work: u64 = rows
        .iter()
        .filter(|r| r.kind == ObjectKind::RootIndex)
        .map(|r| r.counters.work)
        .sum();
    assert!(
        root_index_work > 0,
        "a real lexical lookup must record nonzero root_index work, not a confident zero"
    );
}

/// A fired guess must leave a nonzero row, so `--kind guesser` reads as measured, not silent.
#[test]
fn guesser_attempts_and_work_are_nonzero_when_the_guess_branch_fires() {
    const XML: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>StatsGuesserFixture</Name>
    <PartsOfSpeech><PartOfSpeech id="posV"><Name>V</Name></PartOfSpeech></PartsOfSpeech>
    <CharacterDefinitionTable id="t1">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="cG"><Representations><Representation>g</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cA"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
    </CharacterDefinitionTable>
    <NaturalClasses><FeatureNaturalClass id="ncAny"><Name>Any</Name></FeatureNaturalClass></NaturalClasses>
    <Strata>
      <Stratum characterDefinitionTable="t1">
        <Name>Main</Name>
        <LexicalEntries>
          <LexicalEntry id="ePattern">
            <Allomorphs><Allomorph id="aPattern"><PhoneticShape>[Any]*</PhoneticShape></Allomorph></Allomorphs>
            <Gloss>pattern</Gloss>
          </LexicalEntry>
        </LexicalEntries>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>
"#;
    let g = std::sync::Arc::new(pg_grammar::load(XML).expect("guesser fixture grammar must load"));
    let m = Morpher::new(g.clone(), usize::MAX);
    let opts = ParseOptions::default().with_guess_root(true);
    let (outcome, rows) = {
        let stats = m.stats_collector();
        let out = m
            .parse_word_run("gag", &opts, &pg_parse::ParseRun::default().stats(&stats))
            .0;
        (out, stats.rows())
    };
    assert!(outcome.guessed, "the guess branch must have fired");

    let guesser_attempts: u64 = rows
        .iter()
        .filter(|r| r.kind == ObjectKind::Guesser)
        .map(|r| r.counters.attempts)
        .sum();
    let guesser_work: u64 = rows
        .iter()
        .filter(|r| r.kind == ObjectKind::Guesser)
        .map(|r| r.counters.work)
        .sum();
    let guesser_ns: u64 = rows
        .iter()
        .filter(|r| r.kind == ObjectKind::Guesser)
        .map(|r| r.counters.self_time_ns)
        .sum();
    assert!(
        guesser_attempts >= 1,
        "a fired guess must record guesser attempts, not stay silently empty"
    );
    assert!(guesser_ns > 0, "a fired guess must have measured self time");
    assert!(guesser_work >= 1, "a fired guess must record guesser work");
}

/// The overlay's own counters must likewise be observed nonzero from a real supplied-root match.
#[test]
fn overlay_attempts_and_work_are_nonzero_when_a_supplied_root_matches() {
    let g = std::sync::Arc::new(pg_grammar::load(
        r#"<HermitCrabInput><Language><Name>T</Name><PartsOfSpeech><PartOfSpeech id="n"><Name>n</Name></PartOfSpeech></PartsOfSpeech><CharacterDefinitionTable id="t"><Name>T</Name><SegmentDefinitions><SegmentDefinition id="b"><Representations><Representation>b</Representation></Representations></SegmentDefinition></SegmentDefinitions></CharacterDefinitionTable><Strata><Stratum characterDefinitionTable="t"><Name>S</Name><LexicalEntries /></Stratum></Strata></Language></HermitCrabInput>"#,
    )
    .expect("overlay fixture grammar must load"));
    let root = pg_parse::SuppliedRoot {
        entry_id: "pgl_x".into(),
        realization_id: "pgl_x:sig0".into(),
        lexical_spelling: "b".into(),
        gloss: String::new(),
        syn_fs: pg_featstruct::FeatureStruct::EMPTY,
        mpr: pg_grammar_model::model::MprSet::EMPTY,
        stratum: pg_grammar_model::model::StratumId(0),
        authority: pg_parse::RootAuthority::Supplied,
    };
    let overlay =
        std::sync::Arc::new(pg_parse::SuppliedRootOverlay::build(&g, vec![root]).unwrap());
    let m = Morpher::new_with_overlay(g.clone(), 10_000, overlay.clone());
    let (outcome, rows) = {
        let stats = m.stats_collector();
        let out = m
            .parse_word_run(
                "b",
                &ParseOptions::default(),
                &pg_parse::ParseRun::default().stats(&stats),
            )
            .0;
        (out, stats.rows())
    };
    assert!(
        !outcome.analyses.is_empty(),
        "the supplied root must produce an analysis"
    );

    let overlay_attempts: u64 = rows
        .iter()
        .filter(|r| r.kind == ObjectKind::Overlay)
        .map(|r| r.counters.attempts)
        .sum();
    let overlay_ns: u64 = rows
        .iter()
        .filter(|r| r.kind == ObjectKind::Overlay)
        .map(|r| r.counters.self_time_ns)
        .sum();
    assert!(
        overlay_attempts >= 1,
        "a matched supplied root must record overlay attempts, not stay silently empty"
    );
    assert!(
        overlay_ns > 0,
        "supplied-root lookup and materialization must be timed"
    );
    // A head-position match searches and materializes; only a compound non-head is gated.
    let mut phase_ns = [0u64; 3];
    for _ in 0..32 {
        let (_, rows) = {
            let stats = m.stats_collector();
            let out = m
                .parse_word_run(
                    "b",
                    &ParseOptions::default(),
                    &pg_parse::ParseRun::default().stats(&stats),
                )
                .0;
            (out, stats.rows())
        };
        for r in rows.iter().filter(|r| r.kind == ObjectKind::Overlay) {
            phase_ns[r.object_index as usize] += r.counters.self_time_ns;
        }
    }
    for (phase, expected) in [
        (OverlayPhase::Search, true),
        (OverlayPhase::Gate, false),
        (OverlayPhase::Materialize, true),
    ] {
        let counted = rows.iter().any(|r| {
            r.kind == ObjectKind::Overlay
                && r.object_index == phase.index()
                && r.counters.attempts > 0
        });
        assert_eq!(counted, expected, "overlay {phase:?} counted");
        assert_eq!(
            phase_ns[phase.index() as usize] > 0,
            expected,
            "overlay {phase:?} timed"
        );
    }
}

/// Fact `work` (segments examined) and `work_steps` (budget reservations) differ; see `docs/formats/batch-tsv.md`.
#[test]
fn fact_work_is_segments_examined_not_the_word_work_steps_total() {
    let mut measured = Vec::new();
    for (g, cases) in fixture_cases() {
        let morpher = Morpher::new(g.clone(), usize::MAX);
        for case in &cases {
            let (outcome, rows) = {
                let stats = morpher.stats_collector();
                let out = morpher
                    .parse_word_run(
                        case.word,
                        &ParseOptions::default(),
                        &pg_parse::ParseRun::default().stats(&stats),
                    )
                    .0;
                (out, stats.rows())
            };
            let fact_work: u64 = rows.iter().map(|r| r.counters.work).sum();
            assert_ne!(
                fact_work, outcome.work_steps as u64,
                "{}: fact work and work_steps are different units",
                case.label
            );
            measured.push((case.label, outcome.work_steps, fact_work));
        }
    }
    assert_eq!(
        measured,
        vec![
            ("sumulat", 542, 359),
            ("keadilan", 984, 429),
            ("katibɯd", 701, 336),
            ("katibɯt", 444, 238),
            ("pur", 287, 148),
            // `om` (cell `identity` of truncate-morphotactic-copy-u at fpc c21f442) measured by this test itself: its failure message printed work_steps 1104 and fact work 689.
            ("om", 1104, 689),
        ],
        "(word, work_steps, SUM(fact.work))"
    );
}
