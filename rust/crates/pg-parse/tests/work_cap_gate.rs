//! Synthetic search-work containment: one work cap bounds a word, and ordinary words never see it.

#[path = "csharp_port_common/mod.rs"]
mod csharp_port_common;

use pg_parse::{Morpher, ParseOptions};
use pg_rules::stats::{Direction, ObjectKind};

fn suffix_grammar() -> pg_grammar_model::model::Grammar {
    let rule = r#"<MorphologicalRule id="suffix"><Name>Suffix</Name><MorphemeId>SUFFIX</MorphemeId>
      <MorphologicalSubrules><MorphologicalSubrule id="suffixAllo">
        <MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
        <MorphologicalOutput><CopyFromInput index="1" /><InsertSegments><PhoneticShape>+n</PhoneticShape></InsertSegments></MorphologicalOutput>
      </MorphologicalSubrule></MorphologicalSubrules>
    </MorphologicalRule>"#;
    let lexicon = r#"<LexicalEntry id="root" partOfSpeech="posV"><MorphemeId>ROOT</MorphemeId>
      <Allomorphs><Allomorph id="rootAllo"><PhoneticShape>sag</PhoneticShape></Allomorph></Allomorphs>
    </LexicalEntry>"#;
    csharp_port_common::build_grammar_custom_lexicon(rule, "suffix", lexicon)
}

#[test]
fn a_word_capped_on_work_alone_reports_cap_and_keeps_rule_attempt_stats() {
    let grammar = std::sync::Arc::new(suffix_grammar());
    let morpher = Morpher::new(grammar.clone(), 8);
    let (outcome, rows) = {
        let stats = morpher.stats_collector();
        let out = morpher
            .parse_word_run(
                "sagn",
                &ParseOptions::default(),
                &pg_parse::ParseRun::default().stats(&stats),
            )
            .0;
        (out, stats.rows())
    };
    assert!(outcome.capped);
    assert!(!outcome.timed_out);
    assert_eq!(outcome.work_steps, 8);
    let attempts: u64 = rows
        .iter()
        .filter(|row| row.kind == ObjectKind::MorphRule && row.direction == Direction::Analysis)
        .map(|row| row.counters.attempts)
        .sum();
    assert!(attempts > 0, "the stats rows still record rule attempts");
    assert!(attempts < outcome.work_steps as u64);
}

#[test]
fn ordinary_words_keep_their_analyses_and_work_when_the_bound_does_not_fire() {
    let grammar = std::sync::Arc::new(suffix_grammar());
    let bounded = Morpher::new(grammar.clone(), 10_000_000);
    let unbounded = Morpher::new(grammar.clone(), usize::MAX);
    for word in ["sag", "sagn"] {
        let full = unbounded.parse_word(word);
        let actual = bounded.parse_word(word);
        assert!(!full.capped && !actual.capped);
        assert!(
            !full.analyses.is_empty(),
            "control must reach confirmation for {word}"
        );
        let mut expected_analyses = full.analyses;
        let mut actual_analyses = actual.analyses;
        expected_analyses.sort();
        actual_analyses.sort();
        assert_eq!(actual_analyses, expected_analyses);
        assert_eq!(actual.work_steps, full.work_steps);
    }
    let another = bounded.parse_word("sag");
    assert!(
        !another.capped,
        "the previous word cannot consume this word's allowance"
    );
}

#[test]
fn word_memory_cap_stops_one_word_and_does_not_affect_the_next() {
    let grammar = std::sync::Arc::new(suffix_grammar());
    let tiny = pg_parse::EngineConfig::cli()
        .with_work_cap(10_000_000)
        .with_word_mem_cap(Some(1))
        .build(grammar.clone());
    let stopped = tiny.parse_word("sagn");
    assert!(stopped.capped && stopped.word_mem_capped);
    assert!(!stopped.capture_capped && !stopped.timed_out);
    let next = tiny.parse_word("!");
    assert!(next.invalid_shape && !next.capped);

    let ordinary = Morpher::new(grammar.clone(), 10_000_000);
    let first = ordinary.parse_word("sag");
    let second = ordinary.parse_word("sag");
    assert!(!first.capped && !second.capped);
    assert_eq!(first.signature(), second.signature());
    assert_eq!(first.work_steps, second.work_steps);
}

#[test]
fn retained_trace_cannot_steal_a_later_words_memory_budget() {
    use pg_rules::trace::TreeTraceSink;
    let grammar = std::sync::Arc::new(suffix_grammar());
    let sink = TreeTraceSink::new();
    let first = pg_parse::EngineConfig::cli()
        .with_work_cap(10_000_000)
        .with_word_mem_cap(None)
        .build(grammar.clone());
    let outcome = first
        .parse_word_run(
            "sagn",
            &ParseOptions::default(),
            &pg_parse::ParseRun::default().trace(&sink),
        )
        .0;
    assert!(!outcome.capped);
    assert!(!outcome.analyses.is_empty());
    let bounded = pg_parse::EngineConfig::cli()
        .with_work_cap(10_000_000)
        .with_word_mem_cap(Some(1024 * 1024))
        .build(grammar.clone());
    let second = bounded.parse_word("sagn");
    assert!(
        second.word_mem_capped,
        "retained trace must not hide the slab charge"
    );
    drop(sink);
    let fresh = bounded.parse_word("sagn");
    assert!(fresh.word_mem_capped);
    assert_eq!(second.work_steps, fresh.work_steps);
    assert_eq!(second.signature(), fresh.signature());
}

#[test]
fn default_word_memory_budget_preserves_complete_conformance_words() {
    let mut checked = 0;
    for fixture in pg_conformance_fixtures::discover() {
        let Ok(grammar) = pg_grammar::load(&fixture.load_grammar_xml()) else {
            continue;
        };
        let grammar = std::sync::Arc::new(grammar);
        let bounded = Morpher::new(grammar.clone(), 20_000_000);
        let unlimited = pg_parse::EngineConfig::cli()
            .with_work_cap(20_000_000)
            .with_word_mem_cap(None)
            .build(grammar.clone());
        for entry in fixture.load_words_yaml().words {
            if !entry.adapter_visible() {
                continue;
            }
            let actual = bounded.parse_word(&entry.word);
            let expected = unlimited.parse_word(&entry.word);
            assert!(!actual.word_mem_capped, "{}: memory cap", fixture.label());
            assert_eq!(actual.capped, expected.capped, "{}", fixture.label());
            assert_eq!(
                actual.invalid_shape,
                expected.invalid_shape,
                "{}",
                fixture.label()
            );
            assert_eq!(
                actual.structured,
                expected.structured,
                "{}",
                fixture.label()
            );
            assert_eq!(
                actual.work_steps,
                expected.work_steps,
                "{}",
                fixture.label()
            );
            checked += 1;
        }
    }
    assert!(
        checked > 100,
        "only {checked} conformance words were checked"
    );
}

/// `k` homophonous one-shot suffix rules, so the unwind is combinatorial and analysis is nearly all of the work.
fn homophonous_grammar(k: usize) -> pg_grammar_model::model::Grammar {
    let mut rules = String::new();
    let mut ids = Vec::new();
    for i in 0..k {
        rules.push_str(&format!(
            r#"<MorphologicalRule id="mrN{i}"><Name>n_suffix_{i}</Name><MorphemeId>N{i}</MorphemeId>
              <MorphologicalSubrules><MorphologicalSubrule id="subN{i}">
                <MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
                <MorphologicalOutput><CopyFromInput index="1" /><InsertSegments><PhoneticShape>+n</PhoneticShape></InsertSegments></MorphologicalOutput>
              </MorphologicalSubrule></MorphologicalSubrules>
            </MorphologicalRule>"#
        ));
        ids.push(format!("mrN{i}"));
    }
    let lexicon = r#"<LexicalEntry id="root" partOfSpeech="posV"><MorphemeId>ROOT</MorphemeId>
      <Allomorphs><Allomorph id="rootAllo"><PhoneticShape>sag</PhoneticShape></Allomorph></Allomorphs>
    </LexicalEntry>"#;
    csharp_port_common::build_grammar_custom_lexicon(&rules, &ids.join(" "), lexicon)
}

/// Analysis uses the whole cap and the reserve sits on top of it: a candidate found before analysis hit the cap is confirmed only because the reserve exists, so the word is `CAP`, keeps that analysis, and spends more than the cap but never more than `cap + cap / 16`.
#[test]
fn a_candidate_found_before_the_cap_is_confirmed_in_the_reserve() {
    let grammar = std::sync::Arc::new(homophonous_grammar(4));
    let mut confirmed_in_reserve = 0;
    for cap in (0..60).map(|step| 200 + step * 100) {
        let outcome = Morpher::new(grammar.clone(), cap).parse_word("sagnnnn");
        assert!(
            outcome.work_steps <= cap + cap / 16,
            "cap {cap}: {} work steps exceed the bound",
            outcome.work_steps
        );
        if outcome.capped && !outcome.analyses.is_empty() && outcome.work_steps > cap {
            confirmed_in_reserve += 1;
        }
    }
    assert!(
        confirmed_in_reserve > 0,
        "no cap left analysis stopped and a root confirmed beyond the cap"
    );
}

/// A word whose total work is within the cap never stops: at `cap = work` its status, analyses and work equal the unbounded run. This is the proof the reserve was designed to give, checked on every conformance word that finishes quickly.
#[test]
fn a_word_run_at_a_cap_equal_to_its_work_is_unchanged() {
    use pg_conformance_fixtures::discover;
    let (mut checked, mut at_boundary) = (0usize, 0usize);
    for fixture in discover() {
        let Ok(grammar) = pg_grammar::load(&fixture.load_grammar_xml()) else {
            continue;
        };
        let grammar = std::sync::Arc::new(grammar);
        let unbounded = Morpher::new(grammar.clone(), 20_000_000);
        for entry in fixture.load_words_yaml().words {
            if !entry.adapter_visible() {
                continue;
            }
            let free = unbounded.parse_word(&entry.word);
            if free.capped || free.timed_out || free.invalid_shape {
                continue;
            }
            let bounded = Morpher::new(grammar.clone(), free.work_steps).parse_word(&entry.word);
            let label = format!("{}: {}", fixture.label(), entry.word);
            assert_eq!(bounded.capped, free.capped, "{label}");
            assert_eq!(bounded.signature(), free.signature(), "{label}");
            assert_eq!(bounded.work_steps, free.work_steps, "{label}");
            checked += 1;
            at_boundary += usize::from(free.work_steps >= 16);
        }
    }
    assert!(checked > 100, "only {checked} words were checked");
    assert!(at_boundary > 100, "only {at_boundary} words had a reserve");
}
#[test]
fn an_oversized_surface_stops_before_allocating_a_search_shape() {
    let grammar = std::sync::Arc::new(suffix_grammar());
    let outcome = Morpher::new(grammar.clone(), 32).parse_word(&"s".repeat(4096));
    assert!(outcome.capped);
    assert!(!outcome.invalid_shape);
    assert_eq!(outcome.work_steps, 32);
    assert!(outcome.analyses.is_empty());
}

#[test]
fn invalid_surface_reports_the_work_spent_on_segmentation() {
    let grammar = std::sync::Arc::new(suffix_grammar());
    let outcome = Morpher::new(grammar.clone(), 10_000_000).parse_word("!");
    assert!(outcome.invalid_shape);
    assert!(!outcome.capped && !outcome.timed_out);
    assert_eq!(outcome.work_steps, 1);
}

/// Generation has its own limit: the work cap given to `Morpher::new` is for parsing, and a caller that sets neither pays for neither.
#[test]
fn generation_reads_its_own_cap_not_the_parse_work_cap() {
    use pg_featstruct::FeatureStruct;
    use pg_parse::GenerateWordsStopReason;
    let grammar = std::sync::Arc::new(suffix_grammar());
    let root = csharp_port_common::lex_entry_id(&grammar, "ROOT");

    let tight = pg_parse::EngineConfig::cli()
        .with_work_cap(10_000_000)
        .with_generation_cap(1)
        .build(grammar.clone());
    let outcome = tight.generate_words_bounded(root, &[], FeatureStruct::EMPTY);
    assert_eq!(
        outcome.stop_reason,
        Some(GenerateWordsStopReason::WorkLimitReached { limit: 1 })
    );

    let roomy = pg_parse::EngineConfig::cli()
        .with_work_cap(1)
        .with_generation_cap(10_000_000)
        .build(grammar.clone());
    let outcome = roomy.generate_words_bounded(root, &[], FeatureStruct::EMPTY);
    assert_eq!(outcome.stop_reason, None);
    assert!(!outcome.surfaces.is_empty());
    assert!(
        roomy.parse_word("sag").capped,
        "the parse cap of 1 still binds parsing"
    );

    let default = Morpher::new(grammar.clone(), 1);
    assert_eq!(
        default
            .generate_words_bounded(root, &[], FeatureStruct::EMPTY)
            .stop_reason,
        Some(GenerateWordsStopReason::WorkLimitReached { limit: 1 }),
        "with no explicit generation cap it equals the work cap"
    );
}
