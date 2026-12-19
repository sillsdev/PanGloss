use super::options::ParseRun;
use super::*;
use std::sync::atomic::{AtomicBool, Ordering};

fn morpher() -> Morpher {
    let grammar = Arc::new(pg_grammar::load(include_str!("root_cache_test_grammar.xml")).unwrap());
    Morpher::new(grammar, usize::MAX)
}

#[test]
fn a_run_with_no_hooks_is_parse_word_opts() {
    let m = morpher();
    let plain = m.parse_word_opts("zudzit", &ParseOptions::default());
    let (run, _) = m.parse_word_run("zudzit", &ParseOptions::default(), &ParseRun::default());
    assert!(!plain.analyses.is_empty());
    assert_eq!(plain.analyses, run.analyses);
    assert_eq!(plain.work_steps, run.work_steps);
}

#[test]
fn a_run_budget_is_shared_and_its_work_is_cumulative() {
    let m = morpher();
    let budget = m.word_budget();
    let run = ParseRun::default().budget(&budget);
    let (first, _) = m.parse_word_run("zudzit", &ParseOptions::default(), &run);
    let (second, _) = m.parse_word_run("zudzit", &ParseOptions::default(), &run);
    assert!(first.work_steps > 0 && second.work_steps > first.work_steps);
    assert_eq!(budget.work_steps(), second.work_steps);
}

#[test]
fn a_stats_collector_in_the_run_records_rows_without_changing_the_parse() {
    let m = morpher();
    let stats = m.stats_collector();
    let plain = m.parse_word_opts("zudzit", &ParseOptions::default());
    let (counted, _) = m.parse_word_run(
        "zudzit",
        &ParseOptions::default(),
        &ParseRun::default().stats(&stats),
    );
    assert_eq!(plain.analyses, counted.analyses);
    assert_eq!(plain.work_steps, counted.work_steps);
    assert!(!stats.rows().is_empty());
}

#[test]
fn a_raised_cancel_flag_stops_the_word_and_the_budget_says_so() {
    let m = morpher();
    let flag = Arc::new(AtomicBool::new(true));
    let budget = m.word_budget().with_cancel(Some(flag));
    let (outcome, _) = m.parse_word_run(
        "zudzit",
        &ParseOptions::default(),
        &ParseRun::default().budget(&budget),
    );
    assert!(budget.cancelled());
    // A cancel latches `capped`, not `timed_out`, so every cap-ending caller ends on it.
    assert!(outcome.capped && !outcome.timed_out);
    assert!(outcome.analyses.is_empty());
}

#[test]
fn a_cancel_flag_that_is_never_raised_changes_nothing() {
    let m = morpher();
    let flag = Arc::new(AtomicBool::new(false));
    let budget = m.word_budget().with_cancel(Some(flag.clone()));
    let plain = m.parse_word_opts("zudzit", &ParseOptions::default());
    let (watched, _) = m.parse_word_run(
        "zudzit",
        &ParseOptions::default(),
        &ParseRun::default().budget(&budget),
    );
    assert!(!budget.cancelled() && !flag.load(Ordering::Relaxed));
    assert_eq!(plain.analyses, watched.analyses);
    assert_eq!(plain.work_steps, watched.work_steps);
}

#[test]
fn invalid_shape_position_tracks_offending_char_for_ascii_and_nfc() {
    let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>Synth</Name>
    <PartsOfSpeech><PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech></PartsOfSpeech>
    <PhonologicalFeatureSystem/>
    <CharacterDefinitionTable id="t1">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="s1"><Representations><Representation>k</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="s2"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="s3"><Representations><Representation>e&#x0301;</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="s4"><Representations><Representation>&#x0958;</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
    </CharacterDefinitionTable>
    <Strata>
      <Stratum characterDefinitionTable="t1">
        <Name>S</Name>
        <LexicalEntries>
          <LexicalEntry id="le1" partOfSpeech="posN"><Allomorphs><Allomorph id="a1"><PhoneticShape>ka</PhoneticShape></Allomorph></Allomorphs></LexicalEntry>
        </LexicalEntries>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>"#;
    let m = Morpher::new(Arc::new(pg_grammar::load(xml).unwrap()), usize::MAX);
    let ok = m.parse_word("ka");
    assert!(!ok.invalid_shape);
    assert_eq!(ok.invalid_shape_position, None);

    for (word, nfd_pos, char_index, offset) in [
        ("xka", 0, 0, 0),
        ("kax", 2, 2, 2),
        ("éx", 2, 1, 2),
        ("e\u{0301}éx", 4, 3, 5),
        ("\u{0958}x", 2, 1, 3),
    ] {
        let out = m.parse_word(word);
        assert!(out.invalid_shape, "{word}");
        assert_eq!(out.invalid_shape_position, Some(nfd_pos), "{word}");
        assert_eq!(
            out.invalid_shape_position
                .and_then(|p| crate::UnsegmentableAt::from_sent_and_nfd_char_index(word, p)),
            Some(crate::UnsegmentableAt { char_index, offset }),
            "{word}"
        );
    }
}
