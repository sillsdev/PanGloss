//! Spelling certificates through admission, actual emission, and confirmed identities.

use pg_conformance_fixtures::{discover, CaseRef, SuiteCell};
use pg_foma::emit::{emit_tuned_surface, FomaTier};

const PREFIX: &str = "edge-cases/spelling-coverage-copy-slots";

const COMPOUND: &str = "edge-cases/spelling-coverage-compound";

/// A proved compound fixture and the token inventory its exhaustive neighbors are drawn from.
struct Proved {
    suffix: &'static str,
    tokens: &'static [&'static str],
    max_len: usize,
}

const PROVED: &[Proved] = &[
    Proved {
        suffix: "-repeated-root",
        tokens: &["a", "\u{e1}", "xy", "e", "p"],
        max_len: 3,
    },
    Proved {
        suffix: "-allomorphs",
        tokens: &["a", "\u{e1}", "xy", "p", "e"],
        max_len: 3,
    },
    Proved {
        suffix: "-orders",
        tokens: &["a", "p", "s", "xy", "\u{e1}"],
        max_len: 3,
    },
    Proved {
        suffix: "-orders-pos",
        tokens: &["a", "p", "s", "xy", "\u{e1}"],
        max_len: 3,
    },
    Proved {
        suffix: "-affixes",
        tokens: &["a", "xy", "s", "i", "\u{e1}"],
        max_len: 3,
    },
    Proved {
        suffix: "-reversed-table",
        tokens: &["a", "\u{e1}", "xy", "p"],
        max_len: 4,
    },
    Proved {
        suffix: "-alias-deleted",
        tokens: &["a", "\u{e1}", "xy", "p", "e"],
        max_len: 3,
    },
    Proved {
        suffix: "-completed",
        tokens: &["a", "\u{e1}", "xy", "i", "p"],
        max_len: 3,
    },
    Proved {
        suffix: "-boundary",
        tokens: &["a", "xy", "\u{e1}", "^0", "-"],
        max_len: 4,
    },
    Proved {
        suffix: "-template",
        tokens: &["a", "xy", "s", "i"],
        max_len: 4,
    },
    Proved {
        suffix: "-suffix-feeds",
        tokens: &["a", "p", "i", "xy"],
        max_len: 4,
    },
    Proved {
        suffix: "-prefix-feeds",
        tokens: &["a", "p", "s", "xy"],
        max_len: 4,
    },
    Proved {
        suffix: "-affix-feeds",
        tokens: &["a", "p", "s", "i"],
        max_len: 4,
    },
    Proved {
        suffix: "-template-feeds",
        tokens: &["a", "p", "s", "i"],
        max_len: 4,
    },
    Proved {
        suffix: "-template-free-feeds",
        tokens: &["a", "p", "s", "e"],
        max_len: 4,
    },
    Proved {
        suffix: "-multirule",
        tokens: &["a", "xy", "p", "^0"],
        max_len: 4,
    },
    Proved {
        suffix: "-multirule-affixes",
        tokens: &["a", "p", "s", "i"],
        max_len: 4,
    },
];

/// A compound case in the single-purpose grammar the sweeps were written against: the suite folded several of them into one document, so most are one cell of a merged case.
fn fixture_named(label: &str) -> CaseRef {
    let name = label
        .strip_prefix("edge-cases/spelling-coverage-compound-")
        .expect("a compound case");
    let cell = match name {
        "repeated-root" => Some(SuiteCell {
            case: "spelling-coverage-compound-affix-feeds",
            suffix: "repeated-root_al",
            letters: &[
                ("a", "ζ"),
                ("á", "ξ"),
                ("xy", "μν"),
                ("e", "θ"),
                ("i", "ι"),
                ("p", "κ"),
                ("s", "λ"),
            ],
        }),
        "allomorphs" => Some(SuiteCell {
            case: "spelling-coverage-compound-affix-feeds",
            suffix: "allomorphs_al",
            letters: &[
                ("a", "ñ"),
                ("á", "η"),
                ("xy", "γδ"),
                ("e", "ô"),
                ("i", "ù"),
                ("p", "ÿ"),
                ("s", "u"),
            ],
        }),
        "orders" => Some(SuiteCell {
            case: "spelling-coverage-compound-affix-feeds",
            suffix: "orders_op",
            letters: &[
                ("a", "а"),
                ("á", "й"),
                ("xy", "зи"),
                ("e", "б"),
                ("i", "г"),
                ("p", "д"),
                ("s", "е"),
            ],
        }),
        "orders-pos" => Some(SuiteCell {
            case: "spelling-coverage-compound-affix-feeds",
            suffix: "pos_op",
            letters: &[
                ("a", "ω"),
                ("á", "ц"),
                ("xy", "уф"),
                ("e", "в"),
                ("i", "ж"),
                ("p", "н"),
                ("s", "р"),
            ],
        }),
        "affixes" => Some(SuiteCell {
            case: "spelling-coverage-compound-affix-feeds",
            suffix: "affixes",
            letters: &[
                ("a", "b"),
                ("á", "l"),
                ("xy", "jk"),
                ("e", "d"),
                ("i", "f"),
                ("p", "g"),
                ("s", "h"),
            ],
        }),
        "reversed-table" => Some(SuiteCell {
            case: "spelling-coverage-compound-affix-feeds",
            suffix: "reversed-table_al",
            letters: &[
                ("a", "ο"),
                ("á", "χ"),
                ("xy", "υφ"),
                ("e", "π"),
                ("i", "ρ"),
                ("p", "σ"),
                ("s", "τ"),
            ],
        }),
        "alias-deleted" => Some(SuiteCell {
            case: "spelling-coverage-compound-affix-feeds",
            suffix: "alias-deleted_al",
            letters: &[
                ("a", "ò"),
                ("á", "ψ"),
                ("xy", "úû"),
                ("e", "ó"),
                ("i", "õ"),
                ("p", "ö"),
                ("s", "ø"),
            ],
        }),
        "completed" => Some(SuiteCell {
            case: "spelling-coverage-compound-affix-feeds",
            suffix: "completed_al",
            letters: &[
                ("a", "ü"),
                ("á", "ε"),
                ("xy", "αβ"),
                ("e", "ý"),
                ("i", "þ"),
                ("p", "c"),
                ("s", "t"),
            ],
        }),
        "boundary" => Some(SuiteCell {
            case: "spelling-coverage-compound-singleton-boundary",
            suffix: "boundary",
            letters: &[
                ("a", "r"),
                ("á", "ä"),
                ("xy", "âã"),
                ("e", "v"),
                ("i", "w"),
                ("p", "z"),
                ("s", "à"),
                ("+", "&"),
            ],
        }),
        "template" => Some(SuiteCell {
            case: "spelling-coverage-compound-affix-feeds",
            suffix: "template_tf",
            letters: &[
                ("a", "ĝ"),
                ("á", "į"),
                ("xy", "īĭ"),
                ("e", "ğ"),
                ("i", "ģ"),
                ("p", "ĥ"),
                ("s", "ħ"),
            ],
        }),
        "suffix-feeds" => Some(SuiteCell {
            case: "spelling-coverage-compound-affix-feeds",
            suffix: "suffix-feeds",
            letters: &[
                ("a", "à"),
                ("á", "è"),
                ("xy", "æç"),
                ("e", "â"),
                ("i", "ã"),
                ("p", "ä"),
                ("s", "å"),
            ],
        }),
        "prefix-feeds" => Some(SuiteCell {
            case: "spelling-coverage-compound-affix-feeds",
            suffix: "prefix-feeds",
            letters: &[
                ("a", "m"),
                ("á", "z"),
                ("xy", "vw"),
                ("e", "n"),
                ("i", "o"),
                ("p", "q"),
                ("s", "r"),
            ],
        }),
        "affix-feeds" => Some(SuiteCell {
            case: "spelling-coverage-compound-affix-feeds",
            suffix: "affix-feeds",
            letters: &[],
        }),
        "template-feeds" => Some(SuiteCell {
            case: "spelling-coverage-compound-affix-feeds",
            suffix: "feeds_tf",
            letters: &[
                ("a", "ĳ"),
                ("á", "ŋ"),
                ("xy", "łń"),
                ("e", "ĵ"),
                ("i", "ķ"),
                ("p", "ļ"),
                ("s", "ľ"),
            ],
        }),
        "template-free-feeds" => Some(SuiteCell {
            case: "spelling-coverage-compound-affix-feeds",
            suffix: "free-feeds_tf",
            letters: &[
                ("a", "ě"),
                ("á", "ō"),
                ("xy", "ņň"),
                ("e", "ġ"),
                ("i", "ĩ"),
                ("p", "ĺ"),
                ("s", "ŀ"),
            ],
        }),
        "multirule" => Some(SuiteCell {
            case: "spelling-coverage-compound-affix-feeds",
            suffix: "multirule_mr",
            letters: &[
                ("a", "ш"),
                ("á", "ď"),
                ("xy", "ċč"),
                ("e", "щ"),
                ("i", "ă"),
                ("p", "ą"),
                ("s", "ć"),
                ("+", "~"),
            ],
        }),
        "multirule-affixes" => Some(SuiteCell {
            case: "spelling-coverage-compound-affix-feeds",
            suffix: "affixes_mr",
            letters: &[
                ("a", "ч"),
                ("á", "ę"),
                ("xy", "ĕė"),
                ("e", "ā"),
                ("i", "ĉ"),
                ("p", "đ"),
                ("s", "ē"),
            ],
        }),
        "orders-asymmetric" => Some(SuiteCell {
            case: "spelling-coverage-compound-affix-feeds",
            suffix: "asymmetric_op",
            letters: &[
                ("a", "к"),
                ("á", "х"),
                ("xy", "ст"),
                ("e", "л"),
                ("i", "м"),
                ("p", "о"),
                ("s", "п"),
            ],
        }),
        _ => None,
    };
    match cell {
        Some(cell) => CaseRef::Cell(cell),
        None => CaseRef::Whole(pg_conformance_fixtures::require_fixture(
            "edge-cases",
            label.strip_prefix("edge-cases/").unwrap(),
        )),
    }
}

/// The declared words plus every token string up to `max_len`, so each declared word's neighbors are measured too.
fn neighbor_words(
    declared: impl IntoIterator<Item = String>,
    tokens: &[&str],
    max_len: usize,
) -> Vec<String> {
    let mut words: Vec<String> = declared.into_iter().collect();
    let mut frontier = vec![String::new()];
    for _ in 0..max_len {
        let mut next = Vec::new();
        for base in &frontier {
            for token in tokens {
                next.push(format!("{base}{token}"));
            }
        }
        words.extend(next.iter().cloned());
        frontier = next;
    }
    words.sort_unstable();
    words.dedup();
    words
}

fn assert_refused_everywhere(g: &pg_grammar::model::Grammar, what: &str) {
    let emitted = emit_tuned_surface(g);
    assert!(
        emitted.lexc_source.is_empty(),
        "{what}: emitted despite the refusal: {:?}",
        emitted.report
    );
    let Err(pg_foma::analyzer::FomaError::CapabilityRefused(refusals)) =
        pg_foma::analyzer::compile_proposer(g)
    else {
        panic!("{what}: must be refused at normal compilation")
    };
    assert!(
        refusals.iter().any(|d| d.refusal
            == pg_health::capability::CapabilityRefusal::ProposalRecall(
                pg_health::capability::ProposalRecallGap::AmbiguousSegmentSpelling
            )),
        "{what}: {refusals:?}"
    );
}

/// Each case changes the proved compound in exactly one way the proof must not cover; the mutated grammar must load and still be refused by both the capability envelope and direct emission.
#[test]
fn compound_shapes_outside_the_proof_keep_the_typed_spelling_refusal() {
    let base = fixture_named(&format!("{COMPOUND}-repeated-root"));
    let xml = base.load_grammar_xml();
    let (head, non_head) = (base.id("h0"), base.id("n0"));
    let copy_pair = format!(
        "<CopyFromInput index=\"{head}\"/>\n                  <CopyFromInput index=\"{non_head}\"/>"
    );
    let copy_pair = copy_pair.as_str();
    assert!(xml.contains(copy_pair));
    let cases: &[(&str, String)] = &[
        (
            "a literal segment between the stems",
            xml.replace(
                copy_pair,
                &format!("<CopyFromInput index=\"{head}\"/><InsertSegments><PhoneticShape>{}</PhoneticShape></InsertSegments><CopyFromInput index=\"{non_head}\"/>", base.word("p")),
            ),
        ),
        (
            "the head copied twice",
            xml.replace(
                copy_pair,
                &format!("<CopyFromInput index=\"{head}\"/><CopyFromInput index=\"{head}\"/><CopyFromInput index=\"{non_head}\"/>"),
            ),
        ),
        (
            "the non-head stem dropped",
            xml.replace(copy_pair, &format!("<CopyFromInput index=\"{head}\"/>")),
        ),
    ];
    for (what, mutated) in cases {
        let g = pg_grammar::load(mutated).unwrap_or_else(|e| panic!("{what}: {e:?}"));
        assert_refused_everywhere(&g, what);
    }
    let orders = fixture_named(&format!("{COMPOUND}-orders"));
    let restricted = orders.load_grammar_xml();
    let adds_mpr = format!("<MorphologicalRule id=\"ADD\" requiredPartsOfSpeech=\"{}\"><Name>ADD</Name><MorphologicalSubrules><MorphologicalSubrule id=\"ADD0\"><MorphologicalInput><PhoneticSequence id=\"ADDS\"><OptionalSegmentSequence min=\"1\" max=\"-1\"><SimpleContext naturalClass=\"{}\" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput><MorphologicalOutput MPRFeatures=\"{}\"><CopyFromInput index=\"ADDS\"/><InsertSegments><PhoneticShape>{}</PhoneticShape></InsertSegments></MorphologicalOutput></MorphologicalSubrule></MorphologicalSubrules><MorphemeId>ADD</MorphemeId></MorphologicalRule>", orders.id("v"), orders.id("any"), orders.id("m2"), orders.word("i"));
    let g = pg_grammar::load(
        &restricted
            .replace(
                "</MorphologicalRuleDefinitions>",
                &format!("{adds_mpr}</MorphologicalRuleDefinitions>"),
            )
            .replace(
                &format!(
                    "morphologicalRules=\"{} {}\"",
                    orders.id("cr1"),
                    orders.id("cr2")
                ),
                &format!(
                    "morphologicalRules=\"{} {} ADD\"",
                    orders.id("cr1"),
                    orders.id("cr2")
                ),
            ),
    )
    .expect("the restricted compound with an MPR-adding rule loads");
    assert_refused_everywhere(
        &g,
        "an MPR-restricted compound whose stems can gain MPR features before it applies",
    );
    let asymmetric = fixture_named(&format!("{COMPOUND}-orders-asymmetric")).load_grammar();
    assert_refused_everywhere(
        &asymmetric,
        "a non-head-first output whose stems are not licensed as the opposite slot",
    );
    for (shape, what) in [
        ("lead", "a boundary written before the head stem"),
        ("trail", "a boundary written after the non-head stem"),
        ("double", "two boundaries written between the stems"),
    ] {
        let g = fixture_named(&format!("{COMPOUND}-boundary-{shape}")).load_grammar();
        assert_refused_everywhere(&g, what);
    }
}

#[test]
fn witnessed_spelling_paths_are_created_consumed_and_recover_every_identity() {
    let fixtures: Vec<_> = discover()
        .into_iter()
        .filter(|f| {
            f.label()
                .split_once(':')
                .is_some_and(|(_, path)| path.starts_with(PREFIX))
        })
        .collect();
    assert_eq!(fixtures.len(), 2);
    for fixture in fixtures {
        let g = std::sync::Arc::new(fixture.load_grammar());
        let emitted = emit_tuned_surface(&g);
        assert!(
            matches!(emitted.report.tier, FomaTier::Full),
            "{}: {:?}",
            fixture.label(),
            emitted.report
        );
        assert!(!emitted.lexc_source.is_empty());
        assert!(emitted.report.counts.spelling_certificate_paths > 0);
        assert!(emitted.report.counts.spelling_certificate_uses > 0);
        assert!(emitted.report.counts.composite_structural_entries > 0);
        let yaml = fixture.load_words_yaml();
        let mut words: Vec<_> = yaml.words.into_iter().map(|w| w.word).collect();
        for a in ["a", "e", "i", "p", "s", "á", "xy"] {
            for b in ["a", "e", "i", "p", "s", "á", "xy"] {
                words.push(format!("{a}{b}"));
                for c in ["a", "e", "i", "p", "s", "á", "xy"] {
                    words.push(format!("{a}{b}{c}"));
                }
            }
        }
        words.sort_unstable();
        words.dedup();
        let morpher = pg_parse::Morpher::new(g.clone(), usize::MAX);
        let mut analyzer = pg_foma::composite::compile_analyzer(&g).unwrap();
        let mut compared = 0;
        for (index, word) in words.iter().enumerate() {
            let row = pg_foma::proposer_differential::measure_word(
                &g,
                &morpher,
                Some(&mut analyzer),
                index,
                word,
                &pg_foma::compose_budget::ApplyBudget::unbounded(),
                None,
            )
            .unwrap();
            if row.hc_status == "invalid_shape" {
                assert!(row.incomplete);
                assert!(row.confirmed.is_empty());
                continue;
            }
            assert!(!row.incomplete, "{}: {word}: {row:?}", fixture.label());
            assert_eq!(
                row.confirmed_multiset_equal,
                Some(true),
                "{}: {word}: {row:?}",
                fixture.label()
            );
            compared += 1;
        }
        assert!(compared > 100);
    }
}

#[test]
fn proved_compound_routes_are_created_consumed_and_recover_every_identity() {
    for proved in PROVED {
        let label = format!("{COMPOUND}{}", proved.suffix);
        let fixture = fixture_named(&label);
        let g = std::sync::Arc::new(fixture.load_grammar());
        let subrules: usize = g
            .mrules
            .iter()
            .map(|r| match r {
                pg_grammar::model::MorphRuleDef::Compounding(c) => c.subrules.len(),
                _ => 0,
            })
            .sum();
        let emitted = emit_tuned_surface(&g);
        assert!(
            matches!(emitted.report.tier, FomaTier::Full),
            "{label}: {:?}",
            emitted.report
        );
        assert!(!emitted.lexc_source.is_empty(), "{label}");
        let counts = &emitted.report.counts;
        assert!(counts.spelling_certificate_paths > 0, "{label}");
        assert_eq!(counts.compound_certificate_subrules, subrules, "{label}");
        assert!(
            counts.compound_certificate_uses >= 1,
            "{label}: the proof was created but no compound chain consumed it"
        );
        let yaml = fixture.load_words_yaml();
        let declared: Vec<_> = yaml.words.iter().collect();
        let tokens: Vec<String> = proved.tokens.iter().map(|t| fixture.word(t)).collect();
        let tokens: Vec<&str> = tokens.iter().map(String::as_str).collect();
        let words = neighbor_words(
            declared.iter().map(|w| w.word.clone()),
            &tokens,
            proved.max_len,
        );
        let morpher = pg_parse::Morpher::new(g.clone(), usize::MAX);
        let mut analyzer = pg_foma::composite::compile_analyzer(&g).unwrap();
        let (mut compared, mut compound_words) = (0, 0);
        for (index, word) in words.iter().enumerate() {
            let row = pg_foma::proposer_differential::measure_word(
                &g,
                &morpher,
                Some(&mut analyzer),
                index,
                word,
                &pg_foma::compose_budget::ApplyBudget::unbounded(),
                None,
            )
            .unwrap();
            if row.hc_status == "invalid_shape" {
                assert!(row.incomplete, "{label}: {word}");
                assert!(row.confirmed.is_empty(), "{label}: {word}");
                continue;
            }
            assert_eq!(row.hc_status, "complete", "{label}: {word}");
            assert_eq!(row.fst_status, "complete", "{label}: {word}");
            assert!(!row.incomplete, "{label}: {word}: {row:?}");
            assert_eq!(
                row.proposal_misses.as_deref(),
                Some(&[][..]),
                "{label}: {word}: a missing pre-confirmation identity"
            );
            assert_eq!(
                row.spurious_confirmed.as_deref(),
                Some(&[][..]),
                "{label}: {word}: a surviving extra"
            );
            assert_eq!(
                row.confirmed_multiset_equal,
                Some(true),
                "{label}: {word}: {row:?}"
            );
            if let Some(entry) = declared.iter().find(|w| w.word == *word) {
                let hc: usize = row.oracle.iter().map(|m| m.count).sum();
                assert_eq!(
                    hc,
                    entry.parses.len(),
                    "{label}: {word}: HC occurrence count differs from the C# signature count"
                );
                compound_words += entry
                    .parses
                    .iter()
                    .filter(|p| p.rules.iter().any(|r| r.starts_with("cr")))
                    .count();
            }
            compared += 1;
        }
        assert!(compared >= 60, "{label}: only {compared} words compared");
        assert!(
            compound_words >= 2,
            "{label}: only {compound_words} declared compound parses were exercised"
        );
    }
}

/// The nine transcribed C# rows of the alias self-compound: four accepted occurrences (the bare control and three self-compounds, one identity each) and five negatives, all complete with equal multiplicities.
#[test]
fn the_nine_row_alias_self_compound_replays_with_exact_multiplicities() {
    let fixture = fixture_named(&format!("{COMPOUND}-repeated-root"));
    let g = std::sync::Arc::new(fixture.load_grammar());
    let yaml = fixture.load_words_yaml();
    assert_eq!(yaml.words.len(), 9);
    let morpher = pg_parse::Morpher::new(g.clone(), usize::MAX);
    let mut analyzer = pg_foma::composite::compile_analyzer(&g).unwrap();
    let mut accepted = 0;
    for (index, entry) in yaml.words.iter().enumerate() {
        let row = pg_foma::proposer_differential::measure_word(
            &g,
            &morpher,
            Some(&mut analyzer),
            index,
            &entry.word,
            &pg_foma::compose_budget::ApplyBudget::unbounded(),
            None,
        )
        .unwrap();
        assert!(!row.incomplete, "{}: {row:?}", entry.word);
        assert_eq!(row.confirmed_multiset_equal, Some(true), "{}", entry.word);
        assert_eq!(
            row.proposal_misses.as_deref(),
            Some(&[][..]),
            "{}",
            entry.word
        );
        assert_eq!(
            row.spurious_confirmed.as_deref(),
            Some(&[][..]),
            "{}",
            entry.word
        );
        let hc: usize = row.oracle.iter().map(|m| m.count).sum();
        let fst: usize = row.confirmed.iter().map(|m| m.count).sum();
        assert_eq!(hc, entry.parses.len(), "{}", entry.word);
        assert_eq!(fst, hc, "{}", entry.word);
        accepted += hc;
    }
    assert_eq!(accepted, 4);
}

/// At a zero compound depth bound the grammar yields no proposer and the refusal names the bound.
#[test]
fn compound_construction_refuses_without_an_artifact_at_the_compound_depth_bound() {
    use pg_foma::construction::{FstCompileConfig, StrategyRefusal};
    let g = fixture_named(&format!("{COMPOUND}-affixes")).load_grammar();
    let mut config = FstCompileConfig::default();
    assert!(pg_foma::analyzer::compile_proposer_with_config(&g, &config)
        .0
        .is_ok());
    config.bounds.compound_depth = Some(0);
    let (result, profile) = pg_foma::analyzer::compile_proposer_with_config(&g, &config);
    assert!(
        result.is_err(),
        "a stopped construction produced an artifact"
    );
    let attempt = &profile.construction.attempts[0];
    assert_eq!(attempt.refusal, Some(StrategyRefusal::LimitExceeded));
    let bound = attempt
        .bound_refusal
        .as_ref()
        .expect("the emitter names the bound");
    assert_eq!(bound.limit, 0);
    assert!(bound.value > bound.limit);
}

#[test]
fn copied_spelling_construction_refuses_without_an_artifact_at_a_work_boundary() {
    let fixture = discover()
        .into_iter()
        .find(|f| f.label() == format!("machine:{PREFIX}"))
        .unwrap();
    let g = fixture.load_grammar();
    let emitted = pg_foma::emit::emit_with_structural_limits(
        &g,
        pg_foma::emit::StructuralClosureLimits {
            work_limit: 0,
            ..Default::default()
        },
    );
    assert!(emitted.lexc_source.is_empty());
    assert!(!matches!(emitted.report.tier, FomaTier::Full));
    assert!(emitted.report.enum_budget_exceeded.is_some());
    assert_eq!(emitted.report.counts.composite_structural_entries, 0);
}

#[test]
fn aliases_feature_completion_and_duplicate_definition_controls_are_observable() {
    let fixtures = discover();
    let base = fixtures
        .iter()
        .find(|f| f.label() == format!("machine:{PREFIX}"))
        .unwrap();
    let base_words = base.load_words_yaml();
    // Cells `aliasdeleted` and `completed` of the same case, where the base's `á` and `i` are spelled `l` and `o`.
    let alias_deleted = &base_words;
    let completed = &base_words;
    assert!(!base_words
        .words
        .iter()
        .find(|w| w.word == "á")
        .unwrap()
        .parses
        .is_empty());
    assert!(
        alias_deleted
            .words
            .iter()
            .find(|w| w.word == "l")
            .unwrap()
            .expect_skip
    );
    assert!(!base_words
        .words
        .iter()
        .find(|w| w.word == "i")
        .unwrap()
        .parses
        .is_empty());
    assert!(
        completed
            .words
            .iter()
            .find(|w| w.word == "o")
            .unwrap()
            .expect_fail
    );
    assert!(
        base_words
            .words
            .iter()
            .find(|w| w.word == "pas")
            .unwrap()
            .parses
            .len()
            > 1
    );
    let xml = base.load_grammar_xml();
    let duplicate = r#"<SegmentDefinition id="duplicate"><Representations><Representation>e</Representation></Representations><FeatureValue feature="f" symbolValues="fP"/><FeatureValue feature="g" symbolValues="gM"/></SegmentDefinition>"#;
    let grammar = pg_grammar::load(&xml.replace(
        "</SegmentDefinitions>",
        &format!("{duplicate}</SegmentDefinitions>"),
    ))
    .expect("a duplicate definition is skipped with a warning, never a failed load");
    let warnings = pg_grammar::char_def_skip_warnings(&grammar);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert_eq!(warnings[0].code, "grammar.phoneme.nfd-collision");
    assert!(warnings[0].message.contains("\"duplicate\""));
    let table = &grammar.char_tables[0];
    let e = table.lookup_nfd("e").expect("e keeps its first definition");
    assert_ne!(table.get(e).xml_id(), "duplicate");
}

/// The multirule fixture widened to `rules` distinct compounding rules in one stratum, so the rule-count ceiling is `rules + 1` while HC still allows two stems.
fn many_rule_xml(rules: usize) -> String {
    let multirule = fixture_named(&format!("{COMPOUND}-multirule"));
    let xml = multirule.load_grammar_xml();
    let start = xml
        .find(&format!("<CompoundingRule id=\"{}\"", multirule.id("cr2")))
        .expect("second rule");
    let end = start + xml[start..].find("</CompoundingRule>").unwrap() + "</CompoundingRule>".len();
    let template = xml[start..end].to_string();
    let mut extra = String::new();
    let mut names = format!("{} {}", multirule.id("cr1"), multirule.id("cr2"));
    for n in 3..=rules {
        extra.push_str(&template.replace(&multirule.id("cr2"), &multirule.id(&format!("cr{n}"))));
        names.push_str(&format!(" {}", multirule.id(&format!("cr{n}"))));
    }
    xml[..end].to_string().replace(
        &format!(
            "morphologicalRules=\"{} {}\"",
            multirule.id("cr1"),
            multirule.id("cr2")
        ),
        &format!("morphologicalRules=\"{names}\""),
    ) + &extra
        + &xml[end..]
}

fn ceiling(g: &pg_grammar::model::Grammar) -> usize {
    pg_foma::capability::characterizer::characterize(g)
        .compounding_details()
        .map(|d| d.max_depth)
        .max()
        .unwrap()
}

#[test]
fn the_operative_stem_bound_is_the_smaller_of_the_ceiling_and_hcs_stem_count() {
    let mut eight = pg_grammar::load(&many_rule_xml(8)).expect("eight rule grammar loads");
    assert_eq!((ceiling(&eight), eight.max_stem_count), (9, 2));
    assert_eq!(pg_foma::emit::effective_compound_stems(&eight), 2);
    eight.max_stem_count = 4;
    assert_eq!(pg_foma::emit::effective_compound_stems(&eight), 4);
    eight.max_stem_count = 0;
    assert_eq!(pg_foma::emit::effective_compound_stems(&eight), 1);
    let mut two = fixture_named(&format!("{COMPOUND}-multirule")).load_grammar();
    assert_eq!(ceiling(&two), 3);
    two.max_stem_count = 5;
    assert_eq!(pg_foma::emit::effective_compound_stems(&two), 3);
}

/// Eight rules in one stratum (the shape of the real grammar this slice targets) are proved at two stems; the construction is cut to one extra level and no three-stem word is proposed.
#[test]
fn many_distinct_rules_are_proved_at_two_stems_and_the_chain_is_cut_to_one_level() {
    let multirule = fixture_named(&format!("{COMPOUND}-multirule"));
    let g = pg_grammar::load(&many_rule_xml(8)).unwrap();
    let emitted = emit_tuned_surface(&g);
    assert!(
        matches!(emitted.report.tier, FomaTier::Full),
        "{:?}",
        emitted.report
    );
    let counts = &emitted.report.counts;
    assert_eq!(counts.compound_certificate_subrules, 8);
    assert_eq!(
        (counts.compound_stem_bound, counts.compound_depth_ceiling),
        (2, 9)
    );
    assert!(emitted.lexc_source.contains("LEXICON TLCmp"));
    for deeper in ["LEXICON TLCmp2", "LEXICON TLCmp3", "LEXICON TLCmp8"] {
        assert!(!emitted.lexc_source.contains(deeper), "{deeper}");
    }
    let mut proposer = pg_foma::analyzer::compile_proposer(&g).unwrap();
    for two_stems in ["ap", "pa", "aa", "pxy"] {
        let two_stems = multirule.word(two_stems);
        assert!(!proposer.propose(&two_stems).is_empty(), "{two_stems}");
    }
    for three_stems in ["apa", "pap", "aaa", "papa"] {
        let three_stems = multirule.word(three_stems);
        assert!(
            proposer.propose(&three_stems).is_empty(),
            "{three_stems} has more stems than HC accepts"
        );
    }
}

/// The self-feeding rule stays covered at the default cap and can be proved at three stems.
#[test]
fn a_self_feeding_compound_is_proved_at_two_and_three_stems() {
    let repeated = fixture_named(&format!("{COMPOUND}-repeated-root"));
    let rule = repeated.id("cr1");
    let xml = repeated.load_grammar_xml().replace(
        &format!("<CompoundingRule id=\"{rule}\">"),
        &format!("<CompoundingRule id=\"{rule}\" multipleApplication=\"2\">"),
    );
    let mut g = pg_grammar::load(&xml).unwrap();
    assert_eq!(ceiling(&g), 3);
    let emitted = emit_tuned_surface(&g);
    assert!(
        matches!(emitted.report.tier, FomaTier::Full),
        "{:?}",
        emitted.report
    );
    assert_eq!(emitted.report.counts.compound_stem_bound, 2);
    let tokens: Vec<String> = ["a", "\u{e1}", "xy", "e", "p"]
        .iter()
        .map(|t| repeated.word(t))
        .collect();
    let tokens: Vec<&str> = tokens.iter().map(String::as_str).collect();
    let words = neighbor_words(Vec::<String>::new(), &tokens, 4);
    let g = std::sync::Arc::new(g);
    let morpher = pg_parse::Morpher::new(g.clone(), usize::MAX);
    let mut analyzer = pg_foma::composite::compile_analyzer(&g).unwrap();
    let mut compared = 0;
    for (index, word) in words.iter().enumerate() {
        let row = pg_foma::proposer_differential::measure_word(
            &g,
            &morpher,
            Some(&mut analyzer),
            index,
            word,
            &pg_foma::compose_budget::ApplyBudget::unbounded(),
            None,
        )
        .unwrap();
        if row.hc_status == "invalid_shape" {
            continue;
        }
        assert!(!row.incomplete, "{word}: {row:?}");
        assert_eq!(row.proposal_misses.as_deref(), Some(&[][..]), "{word}");
        assert_eq!(row.spurious_confirmed.as_deref(), Some(&[][..]), "{word}");
        assert_eq!(row.confirmed_multiset_equal, Some(true), "{word}");
        compared += 1;
    }
    assert!(compared > 200, "{compared}");
    g.max_stem_count = 3;
    let emitted = emit_tuned_surface(&g);
    assert!(matches!(emitted.report.tier, FomaTier::Full));
    assert_eq!(emitted.report.counts.compound_stem_bound, 3);
    assert_complete_compound_identities(&g, &repeated);
    let mut proposer = pg_foma::analyzer::compile_proposer(&g).unwrap();
    assert!(!proposer.propose(&repeated.word("aaa")).is_empty());
    assert!(proposer.propose(&repeated.word("aaaa")).is_empty());
}

#[test]
fn the_recursive_gate_uses_the_stem_bound_instead_of_the_rule_count() {
    let mut eight = pg_grammar::load(&many_rule_xml(8)).unwrap();
    let multirule = fixture_named(&format!("{COMPOUND}-multirule"));
    eight.max_stem_count = 3;
    let emitted = emit_tuned_surface(&eight);
    assert!(matches!(emitted.report.tier, FomaTier::Full));
    assert_eq!(
        (emitted.report.counts.compound_stem_bound, ceiling(&eight)),
        (3, 9)
    );
    assert_complete_compound_identities(&eight, &multirule);
}

fn assert_complete_compound_identities(g: &pg_grammar::model::Grammar, case: &CaseRef) {
    let morpher = pg_parse::Morpher::new(g.clone(), usize::MAX);
    let mut analyzer = pg_foma::composite::compile_analyzer(g).unwrap();
    for (index, (word, accepted)) in [("aa", true), ("aaa", true), ("aaaa", false)]
        .into_iter()
        .enumerate()
    {
        let word = case.word(word);
        let word = word.as_str();
        let row = pg_foma::proposer_differential::measure_word(
            g,
            &morpher,
            Some(&mut analyzer),
            index,
            word,
            &pg_foma::compose_budget::ApplyBudget::unbounded(),
            None,
        )
        .unwrap();
        assert_eq!(
            (&*row.hc_status, &*row.fst_status),
            ("complete", "complete"),
            "{row:?}"
        );
        assert_eq!(!row.oracle.is_empty(), accepted, "{row:?}");
        assert_eq!(row.proposal_misses.as_deref(), Some(&[][..]), "{row:?}");
        assert_eq!(row.confirmed, row.oracle, "{row:?}");
    }
}

/// A confirming parser that accepts more stems than the proposer was built for makes every word incomplete, on every analysis path, instead of returning a complete row that misses identities.
#[test]
fn a_parser_cap_above_the_proposers_stem_bound_is_incomplete_on_every_word() {
    use pg_foma::compose_budget::{ApplyBudget, ApplyDimension};
    use pg_foma::composite::FomaApplyOutcome;
    let multirule = fixture_named(&format!("{COMPOUND}-multirule"));
    let g = std::sync::Arc::new(multirule.load_grammar());
    assert_eq!(ceiling(&g), 3);
    let analyzer = pg_foma::composite::compile_analyzer(&g).unwrap();
    assert_eq!(analyzer.stem_bound_trip(), None);
    let (proposer, peeler, owners, _morpher, filter) = analyzer.into_parts_with_morpher();
    let raised = morpher_with_stem_cap(&multirule, 3);
    let mut raised_analyzer = pg_foma::composite::FomaAnalyzer::from_cached_with_morpher(
        &g, proposer, peeler, owners, raised, filter,
    );
    assert_eq!(raised_analyzer.stem_bound_trip(), Some((3, 2)));
    let tokens: Vec<String> = ["a", "p", "xy"].iter().map(|t| multirule.word(t)).collect();
    let tokens: Vec<&str> = tokens.iter().map(String::as_str).collect();
    let words = neighbor_words(Vec::<String>::new(), &tokens, 3);
    for word in &words {
        match raised_analyzer.analyze_word_budgeted(word, &ApplyBudget::unbounded()) {
            FomaApplyOutcome::Incomplete {
                dimension,
                value,
                limit,
            } => assert_eq!(
                (dimension, value, limit),
                (ApplyDimension::StemBound, 3, 2),
                "{word}"
            ),
            FomaApplyOutcome::Complete(_) => {
                panic!("{word}: a complete row under a raised stem cap")
            }
        }
        assert!(
            matches!(
                raised_analyzer.analyze_word_with_diagnostics_budgeted_with_candidates(
                    word,
                    &ApplyBudget::unbounded()
                ),
                pg_foma::composite::ProfiledFomaApplyOutcomeWithCandidates::Incomplete {
                    dimension: ApplyDimension::StemBound,
                    ..
                }
            ),
            "{word}"
        );
    }
    let (proposer, peeler, owners, _morpher, filter) = raised_analyzer.into_parts_with_morpher();
    let at_cap = pg_foma::composite::FomaAnalyzer::from_cached_with_morpher(
        &g,
        proposer,
        peeler,
        owners,
        morpher_with_stem_cap(&multirule, 2),
        filter,
    );
    assert_eq!(at_cap.stem_bound_trip(), None);
}

#[test]
#[should_panic(expected = "this proposer was built for 2")]
fn the_unbudgeted_analysis_panics_on_a_parser_cap_above_the_proposers_stem_bound() {
    let multirule = fixture_named(&format!("{COMPOUND}-multirule"));
    let g = std::sync::Arc::new(multirule.load_grammar());
    let analyzer = pg_foma::composite::compile_analyzer(&g).unwrap();
    let (proposer, peeler, owners, _morpher, filter) = analyzer.into_parts_with_morpher();
    let raised = morpher_with_stem_cap(&multirule, 3);
    let mut raised_analyzer = pg_foma::composite::FomaAnalyzer::from_cached_with_morpher(
        &g, proposer, peeler, owners, raised, filter,
    );
    let _ = raised_analyzer.analyze_word(&multirule.word("a"));
}

/// A parser over the fixture's grammar with its stem cap set, the cap a grammar carries.
fn morpher_with_stem_cap(fixture: &CaseRef, max_stem_count: u32) -> pg_parse::Morpher {
    let mut grammar = fixture.load_grammar();
    grammar.max_stem_count = max_stem_count;
    pg_parse::Morpher::new(std::sync::Arc::new(grammar), usize::MAX)
}
