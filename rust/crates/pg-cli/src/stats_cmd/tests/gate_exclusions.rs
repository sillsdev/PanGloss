//! The gate rows a batch stats run records for excluded MPR features, with the lookup replay on and off.

use super::*;

#[test]
fn gate_stats_observe_real_exclusions_and_preserve_parse_results() {
    use pg_parse::engine_config::{EngineSwitches, SearchSwitches};
    let declarations = r#"<MorphologicalPhonologicalRuleFeatures><MorphologicalPhonologicalRuleFeature id="exception-tag">Exception</MorphologicalPhonologicalRuleFeature></MorphologicalPhonologicalRuleFeatures>"#;
    for tagged in [false, true] {
        let mut xml = PRUNE_FIRING_GRAMMAR
            .replace("<PartsOfSpeech>", &format!("{declarations}<PartsOfSpeech>"))
            .replace(
                "<MorphologicalInput>",
                "<MorphologicalInput excludedMPRFeatures=\"exception-tag\">",
            );
        let template_start = xml.find("<AffixTemplates>").unwrap();
        let template_end = xml.find("</AffixTemplates>").unwrap() + "</AffixTemplates>".len();
        xml.replace_range(template_start..template_end, "");
        if tagged {
            xml = xml.replace(
                "id=\"e1\" partOfSpeech",
                "id=\"e1\" ruleFeatures=\"exception-tag\" partOfSpeech",
            );
        }
        let g = std::sync::Arc::new(pg_grammar::load(&xml).unwrap());
        for replay in [false, true] {
            let morpher = pg_parse::EngineConfig::cli()
                .with_work_cap(usize::MAX)
                .with_switches(EngineSwitches {
                    search: SearchSwitches {
                        lookup_replay: replay,
                        ..SearchSwitches::default()
                    },
                    ..Default::default()
                })
                .build(g.clone());
            let baseline = morpher.parse_word("as");
            let stats = morpher.stats_collector();
            let run = pg_parse::ParseRun::default().stats(&stats);
            let outcome = morpher.parse_word_run("as", &Default::default(), &run).0;
            let gates = stats.gate_rows();
            assert_eq!(outcome.work_steps, baseline.work_steps);
            assert_eq!(outcome.analyses, baseline.analyses);
            assert_eq!(baseline.analyses.is_empty(), tagged);
            let exclusions: Vec<_> = gates
                .iter()
                .filter(|r| matches!(r.feature, pg_rules::stats::GateFeature::Mpr(0, true)))
                .collect();
            assert!(!exclusions.is_empty());
            let blocked: u64 = exclusions.iter().map(|r| r.blocked).sum();
            let passed: u64 = exclusions.iter().map(|r| r.passed).sum();
            if tagged {
                assert!(blocked > 0);
            } else {
                assert_eq!(blocked, 0);
                assert!(passed > 0);
            }
        }
        let dir = scratch_dir("gate-layout");
        for compact in [false, true] {
            let cache_path = dir.join(if compact {
                "compact.sqlite"
            } else {
                "full.sqlite"
            });
            let cache_str = cache_path.to_str().unwrap();
            let extra = if compact {
                vec![
                    "--stats",
                    "--stats-compact",
                    "--cache-pack",
                    "--cache",
                    cache_str,
                ]
            } else {
                vec!["--stats", "--cache-pack", "--cache", cache_str]
            };
            let (args, _) = run_batch_args(&dir, &xml, "as\n", &extra);
            crate::run_batch(&args).unwrap();
            let cache_pos = args.iter().position(|a| a == "--cache").unwrap();
            let cache = pg_stats::pack::open_read(Path::new(&args[cache_pos + 1])).unwrap();
            let replay = render_gate(&cache, &Filters::default(), OutputFormat::Jsonl).unwrap();
            let json: Vec<Value> = replay
                .lines()
                .map(|line| serde_json::from_str(line).unwrap())
                .collect();
            assert_eq!(json[0]["measured_words"], 1);
            assert_eq!(json[0]["unmeasured_words"], 0);
            assert!(json
                .iter()
                .any(|row| row["feature_key"] == "exception-tag" && row["mode"] == "excluded"));
            let blocked: u64 = json
                .iter()
                .filter(|row| row["mode"] == "excluded")
                .map(|row| row["blocked"].as_u64().unwrap())
                .sum();
            assert_eq!(blocked > 0, tagged);
        }
        let _ = fs::remove_dir_all(dir);
    }
}
