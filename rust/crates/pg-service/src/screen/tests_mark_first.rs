//! A `--query` run tries the marks before the plain screen, unless four or more queries make the plain screen go first: `affected` and `uses` are those of the plain-screen-first order, and nothing unproven is `no`.

use std::sync::Arc;

use pg_cascade::screen::ScreenCaps;
use pg_cascade::{Interrupt, QueryCaps};
use pg_foma::cascade_intersect::query::{resolve, QueryObject, QuerySpec};

use super::query_run::{run_queries, Reasons, MAX_CELL_BYTES};
use super::run::{row_of, ScreenRow};
use super::supplied::SuppliedOverlay;
use super::{ScreenSession, Verdict, Word};

const STAGE_GRAMMAR: &str = include_str!("../../tests/data/screen-template-stage-grammar.xml");

/// One root `ka` and one obligatory rule writing `b` for `a`, so its surface is `kb`.
const OBLIGATORY_GRAMMAR: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<!DOCTYPE HermitCrabInput SYSTEM "HermitCrabInput.dtd">
<HermitCrabInput>
  <Language>
    <Name>Obligatory</Name>
    <PartsOfSpeech><PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech></PartsOfSpeech>
    <CharacterDefinitionTable id="tbl"><Name>Main</Name><SegmentDefinitions>
      <SegmentDefinition id="sa"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
      <SegmentDefinition id="sb"><Representations><Representation>b</Representation></Representations></SegmentDefinition>
      <SegmentDefinition id="sk"><Representations><Representation>k</Representation></Representations></SegmentDefinition>
    </SegmentDefinitions></CharacterDefinitionTable>
    <NaturalClasses><FeatureNaturalClass id="ncAny"><Name>Any</Name></FeatureNaturalClass></NaturalClasses>
    <PhonologicalRuleDefinitions>
      <PhonologicalRule id="prOblig"><Name>aToB</Name>
        <PhoneticInput><PhoneticSequence><Segment segment="sa" /></PhoneticSequence></PhoneticInput>
        <PhonologicalSubrules><PhonologicalSubrule><PhoneticOutput><PhoneticSequence><Segment segment="sb" /></PhoneticSequence></PhoneticOutput></PhonologicalSubrule></PhonologicalSubrules>
      </PhonologicalRule>
    </PhonologicalRuleDefinitions>
    <Strata>
      <Stratum characterDefinitionTable="tbl" phonologicalRules="prOblig" morphologicalRuleOrder="unordered" morphologicalRules="" isActive="yes">
        <Name>Main</Name>
        <LexicalEntries>
          <LexicalEntry id="leKa" partOfSpeech="posN">
            <Allomorphs><Allomorph id="aKa"><PhoneticShape>ka</PhoneticShape></Allomorph></Allomorphs>
            <MorphemeId>KA</MorphemeId><Gloss>ka</Gloss>
          </LexicalEntry>
        </LexicalEntries>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>"#;

fn session_with(xml: &str, plain: ScreenCaps, queries: QueryCaps) -> ScreenSession {
    let grammar = pg_grammar::load(xml).expect("the fixture grammar loads");
    let session = ScreenSession::build_capped(Arc::new(grammar), plain, queries);
    assert!(session.refusal().is_none(), "{:?}", session.refusal());
    session
}

fn session(xml: &str) -> ScreenSession {
    session_with(xml, ScreenCaps::default(), QueryCaps::default())
}

fn spec(name: &str, kind: &str, id: &str) -> QuerySpec {
    QuerySpec {
        name: name.to_string(),
        objects: vec![QueryObject {
            kind: kind.to_string(),
            id: Some(id.to_string()),
            may_be_absent: false,
        }],
    }
}

/// Every string of one to `longest` letters of `alphabet`.
fn all_words(alphabet: &str, longest: usize) -> Vec<Word> {
    let mut forms = vec![String::new()];
    let mut from = 0;
    for _ in 0..longest {
        let to = forms.len();
        for at in from..to {
            for letter in alphabet.chars() {
                let longer = format!("{}{letter}", forms[at]);
                forms.push(longer);
            }
        }
        from = to;
    }
    forms
        .into_iter()
        .skip(1)
        .enumerate()
        .map(|(index, wordform)| Word {
            index,
            wordform,
            count: 1,
        })
        .collect()
}

fn rows_of(
    session: &ScreenSession,
    list: &[Word],
    specs: &[QuerySpec],
    threads: usize,
) -> Vec<ScreenRow> {
    let mut rows = Vec::new();
    session
        .run(
            list,
            specs,
            threads,
            None,
            |_| false,
            |row| {
                rows.push(row);
                Ok(())
            },
        )
        .expect("the run completes");
    rows
}

/// The rows of the other order: every word's plain answer first, then the queries narrowed by its `no`.
fn plain_first(session: &ScreenSession, list: &[Word], specs: &[QuerySpec]) -> Vec<ScreenRow> {
    let plain = rows_of(session, list, &[], 1);
    let plain_no: Vec<bool> = plain.iter().map(|r| r.outcome == Verdict::No).collect();
    let phonology = session
        .analyzer
        .get()
        .map_or(&[][..], |a| a.phonology.as_slice());
    let mut reasons = Reasons::default();
    let (runs, _) = run_queries(
        session,
        specs,
        |spec| resolve(&session.grammar, phonology, spec),
        list,
        &plain_no,
        &mut reasons,
        MAX_CELL_BYTES,
        1,
        &Interrupt::never(),
    );
    plain
        .into_iter()
        .enumerate()
        .map(|(at, row)| {
            row_of(
                &list[at],
                row.outcome,
                row.reason,
                row.unsegmentable_at,
                &runs,
                &reasons,
                at,
                false,
            )
        })
        .collect()
}

fn assert_same_as_plain_first(
    session: &ScreenSession,
    list: &[Word],
    specs: &[QuerySpec],
) -> Vec<ScreenRow> {
    let expected = plain_first(session, list, specs);
    for threads in [1, 4] {
        let rows = rows_of(session, list, specs, threads);
        assert_eq!(rows.len(), expected.len());
        for (row, other) in rows.iter().zip(&expected) {
            let word = &row.wordform;
            assert_eq!(row.affected, other.affected, "{word} on {threads}");
            assert_eq!(row.uses, other.uses, "{word} on {threads}");
            if row.reason.as_deref() == Some("screen.not-asked") {
                assert_eq!(row.outcome, Verdict::Undecided, "{word}");
                assert_eq!(row.affected, Some("no"), "{word}");
            } else {
                assert_eq!(row.outcome, other.outcome, "{word} on {threads}");
                assert_eq!(row.reason, other.reason, "{word} on {threads}");
            }
        }
    }
    expected
}

#[test]
fn affected_and_uses_are_those_of_the_plain_screen_first_order() {
    let stage = session(STAGE_GRAMMAR);
    let specs = [
        spec("root", "root", "le1"),
        spec("first", "affix", "mr0"),
        spec("second", "affix", "mr1"),
        spec("absent", "root", "missing"),
    ];
    let list = all_words("atksm", 4);
    let rows = assert_same_as_plain_first(&stage, &list, &specs[..3]);
    assert!(rows.iter().any(|r| r.affected == Some("maybe")));
    assert!(rows.iter().any(|r| r.outcome == Verdict::No));
    assert_same_as_plain_first(&stage, &list, &specs);

    let phon = session(OBLIGATORY_GRAMMAR);
    let list = all_words("kab", 3);
    let specs = [
        spec("root", "root", "leKa"),
        spec("rule", "phon-rule", "prOblig"),
    ];
    assert_same_as_plain_first(&phon, &list, &specs);
    assert_same_as_plain_first(&phon, &list, &specs[1..]);
}

fn row_for<'a>(rows: &'a [ScreenRow], wordform: &str) -> &'a ScreenRow {
    rows.iter()
        .find(|r| r.wordform == wordform)
        .expect("the word is in the list")
}

#[test]
fn a_word_the_marks_reject_is_not_asked_and_an_unsegmentable_one_keeps_its_no() {
    let stage = session(STAGE_GRAMMAR);
    let mut list = all_words("atksm", 2);
    list[0].wordform = "q".to_string();
    let rows = rows_of(&stage, &list, &[spec("root", "root", "le1")], 1);
    assert_eq!(rows[0].outcome, Verdict::No);
    assert_eq!(rows[0].reason.as_deref(), Some("shape.invalid"));
    let skipped = rows
        .iter()
        .filter(|r| r.reason.as_deref() == Some("screen.not-asked"))
        .count();
    assert!(skipped > 0, "the premise needs a word the mark rejects");
}

#[test]
fn a_word_that_parses_on_only_one_side_is_maybe_on_that_side() {
    let unruled =
        OBLIGATORY_GRAMMAR.replace("phonologicalRules=\"prOblig\"", "phonologicalRules=\"\"");
    let before = session(&unruled);
    let after = session(&unruled.replace("<PhoneticShape>ka<", "<PhoneticShape>kb<"));
    let list = all_words("kab", 2);
    let specs = [spec("root", "root", "leKa")];
    let old = rows_of(&before, &list, &specs, 1);
    let new = rows_of(&after, &list, &specs, 1);
    assert_eq!(row_for(&old, "ka").affected, Some("maybe"));
    assert_eq!(row_for(&new, "ka").affected, Some("no"));
    assert_eq!(row_for(&old, "kb").affected, Some("no"));
    assert_eq!(row_for(&new, "kb").affected, Some("maybe"));
}

#[test]
fn a_plain_no_word_uses_no_phonological_mark_and_a_refused_query_stays_undecided() {
    let phon = session(OBLIGATORY_GRAMMAR);
    let list = all_words("kab", 2);
    // The refused query leaves every word unsettled, so every word is asked of the plain screen.
    let specs = [
        spec("rule", "phon-rule", "prOblig"),
        spec("unknown", "root", "missing"),
    ];
    let mut rows = Vec::new();
    let run = phon
        .run(
            &list,
            &specs,
            1,
            None,
            |_| false,
            |row| {
                rows.push(row);
                Ok(())
            },
        )
        .expect("the run completes");
    assert_eq!(row_for(&rows, "ka").uses, vec!["rule"]);
    assert_eq!(row_for(&rows, "kb").uses, vec!["rule"]);
    assert_eq!(row_for(&rows, "k").outcome, Verdict::No);
    for row in rows.iter().filter(|r| r.outcome == Verdict::No) {
        assert!(row.uses.is_empty(), "{row:?}");
        assert_eq!(row.affected, Some("no"), "{row:?}");
    }
    let unknown = &run.queries.expect("the run has queries")["unknown"];
    assert_eq!(unknown["counts"]["no"], 0);
    assert_eq!(unknown["counts"]["undecided"], list.len());
}

#[test]
fn a_no_that_added_stems_leave_unproven_is_never_not_asked() {
    let stage = session(STAGE_GRAMMAR);
    let list = all_words("atksm", 2);
    let specs = [spec("root", "root", "le1")];
    assert!(
        rows_of(&stage, &list, &specs, 1)
            .iter()
            .any(|r| r.reason.as_deref() == Some("screen.not-asked")),
        "the premise needs a word the mark rejects"
    );
    let mut rows = Vec::new();
    stage
        .run_over(
            &list,
            &specs,
            false,
            &SuppliedOverlay::Fallback,
            &[],
            1,
            None,
            &Interrupt::never(),
            |_| false,
            |row| {
                rows.push(row);
                Ok(())
            },
        )
        .expect("the run completes");
    assert_eq!(rows.len(), list.len());
    for row in &rows {
        assert_ne!(row.reason.as_deref(), Some("screen.not-asked"), "{row:?}");
        assert_ne!(row.outcome, Verdict::No, "{row:?}");
        assert_ne!(row.affected, Some("no"), "{row:?}");
    }
    assert!(rows
        .iter()
        .any(|r| r.reason.as_deref() == Some("lexicon.supplied-roots")));
}

#[test]
fn a_word_at_the_work_cap_is_never_no() {
    let capped = ScreenCaps {
        max_steps: 1,
        ..ScreenCaps::default()
    };
    let queries = QueryCaps {
        screen: capped,
        ..QueryCaps::default()
    };
    let list = all_words("atksm", 4);
    let specs = [spec("root", "root", "le1")];
    let used: Vec<String> = rows_of(&session(STAGE_GRAMMAR), &list, &specs, 1)
        .into_iter()
        .filter(|r| r.affected == Some("maybe"))
        .map(|r| r.wordform)
        .collect();
    assert!(!used.is_empty());
    for plain in [ScreenCaps::default(), capped] {
        let session = session_with(STAGE_GRAMMAR, plain, queries);
        let rows = rows_of(&session, &list, &specs, 1);
        for word in &used {
            let row = row_for(&rows, word);
            assert_ne!(row.affected, Some("no"), "{word}: {row:?}");
            assert_ne!(row.reason.as_deref(), Some("screen.not-asked"), "{word}");
        }
        let at_cap: Vec<&ScreenRow> = used
            .iter()
            .map(|word| row_for(&rows, word))
            .filter(|row| row.affected == Some("undecided"))
            .collect();
        assert!(
            !at_cap.is_empty(),
            "the premise needs a used word that ran into the cap"
        );
        assert!(at_cap.iter().all(|row| row.query_reasons.is_some()));
    }
}

fn counts_of(run: &super::run::ScreenRun, name: &str) -> (serde_json::Value, serde_json::Value) {
    let query = &run.queries.as_ref().expect("the run has queries")[name];
    (query["counts"].clone(), query["tokenCounts"].clone())
}

fn run_of(session: &ScreenSession, list: &[Word], specs: &[QuerySpec]) -> super::run::ScreenRun {
    session
        .run(list, specs, 1, None, |_| false, |_| Ok(()))
        .expect("the run completes")
}

#[test]
fn a_query_has_the_same_counts_when_the_plain_screen_goes_first() {
    let stage = session(STAGE_GRAMMAR);
    let list = all_words("atksm", 4);
    let specs = [
        spec("root", "root", "le1"),
        spec("first", "affix", "mr0"),
        spec("second", "affix", "mr1"),
        spec("absent", "root", "missing"),
    ];
    let together = run_of(&stage, &list, &specs);
    for one in &specs {
        let alone = run_of(&stage, &list, std::slice::from_ref(one));
        assert_eq!(
            counts_of(&together, &one.name),
            counts_of(&alone, &one.name),
            "{}",
            one.name
        );
    }
}

#[test]
fn a_phonological_query_leaves_a_plain_no_word_no_and_keeps_its_answers() {
    let phon = session(OBLIGATORY_GRAMMAR);
    let list = all_words("kab", 3);
    let specs = [
        spec("rule", "phon-rule", "prOblig"),
        spec("root", "root", "leKa"),
        spec("absent1", "root", "missing1"),
        spec("absent2", "root", "missing2"),
    ];
    let plain = rows_of(&phon, &list, &[], 1);
    let rows = rows_of(&phon, &list, &specs, 1);
    let mut settled = 0;
    for (row, plain) in rows.iter().zip(&plain) {
        if plain.outcome == Verdict::No {
            settled += 1;
            assert_eq!(row.outcome, Verdict::No, "{row:?}");
            assert_eq!(row.affected, Some("no"), "{row:?}");
        }
    }
    assert!(
        settled > 0,
        "the premise needs a word the plain screen rejects"
    );
    let run = run_of(&phon, &list, &specs);
    let alone = run_of(&phon, &list, &specs[..1]);
    assert_eq!(counts_of(&run, "rule"), counts_of(&alone, "rule"));
}

#[test]
fn plain_first_refused_query_expands_answers_for_plain_no_words() {
    use pg_cascade::{QueryAnswer, QueryReason};

    use super::query_run::{Cell, Cells, QueryRun};
    use super::query_summary::summary_json;
    use super::run::expand_settled_answers;

    let grammar = pg_grammar::load(STAGE_GRAMMAR).expect("fixture grammar loads");
    let resolved = resolve(&grammar, &[], &spec("refused", "root", "le1"));
    // Row 0 is settled (plain-No), rows 1..3 are live; `Cells::Answers` has only the 2 live entries before expansion.
    let mut query_runs = vec![QueryRun {
        name: "refused".to_string(),
        resolved,
        refusal: Some(QueryReason::Build.code().to_string()),
        refusal_reason: Some(QueryReason::Build),
        cells: Cells::Answers(vec![
            Some(QueryAnswer::Undecided(QueryReason::Build)),
            Some(QueryAnswer::Undecided(QueryReason::Build)),
        ]),
        build_seconds: 0.0,
        run_seconds: 0.0,
        carriers: 0,
        stats: None,
        env_gate: None,
        head: None,
    }];
    let settled = [true, false, false];
    expand_settled_answers(&mut query_runs, 3, |row| settled[row]);

    let reasons = Reasons::default();
    for (row, &is_settled) in settled.iter().enumerate() {
        assert_eq!(
            query_runs[0].cell_code(row, &reasons, is_settled),
            (Cell::Undecided, Some(QueryReason::Build.code())),
            "row {row}"
        );
    }
    let summary = summary_json(&query_runs, &reasons, &[1, 1, 1], &settled, 0);
    assert_eq!(summary["refused"]["code"], QueryReason::Build.code());
    assert_eq!(summary["refused"]["counts"]["undecided"], 3);
    assert_eq!(summary["refused"]["counts"]["no"], 0);
    let last_word = Word {
        index: 2,
        wordform: "kat".to_string(),
        count: 1,
    };
    let last_row = row_of(
        &last_word,
        Verdict::Yes,
        None,
        None,
        &query_runs,
        &reasons,
        2,
        false,
    );
    assert_eq!(last_row.affected, Some("undecided"));
    assert!(last_row.query_reasons.is_none());
    assert!(last_row.uses.is_empty());
}

#[test]
fn plain_first_interrupt_during_plain_pass_stops_cleanly() {
    let stage = session(STAGE_GRAMMAR);
    let list = all_words("atksm", 4);
    let specs = [
        spec("root", "root", "le1"),
        spec("first", "affix", "mr0"),
        spec("second", "affix", "mr1"),
        spec("absent", "root", "missing"),
    ];
    let asks = std::sync::atomic::AtomicUsize::new(0);
    let interrupt = Interrupt::from_poll(move || {
        (asks.fetch_add(1, std::sync::atomic::Ordering::SeqCst) >= 5)
            .then_some(pg_cascade::InterruptReason::Deadline)
    });
    let mut rows = Vec::new();
    let run = stage
        .run_until(
            &list,
            &specs,
            1,
            None,
            &interrupt,
            |_| false,
            |row| {
                rows.push(row);
                Ok(())
            },
        )
        .expect("interrupted plain-first run returns Ok");
    assert!(run.stopped);
    assert!(
        rows.is_empty(),
        "interrupted queries must not emit partial rows"
    );
    let queries = run.queries.as_ref().expect("summary present");
    for one in &specs {
        assert_eq!(queries[&one.name]["code"], "stopped.deadline");
        assert_eq!(queries[&one.name]["counts"]["maybe"], 0);
        assert_eq!(queries[&one.name]["counts"]["no"], 0);
    }
}

#[test]
fn plain_first_step_stop_keeps_prefix_rows_and_valid_summary() {
    let stage = session(STAGE_GRAMMAR);
    let list = all_words("atksm", 4);
    let specs = [
        spec("root", "root", "le1"),
        spec("first", "affix", "mr0"),
        spec("second", "affix", "mr1"),
        spec("absent", "root", "missing"),
    ];
    let mut full_rows = Vec::new();
    let full = stage
        .run(
            &list,
            &specs,
            1,
            None,
            |_| false,
            |row| {
                full_rows.push(serde_json::to_value(&row).unwrap());
                Ok(())
            },
        )
        .expect("full run completes");
    let mut partial_rows = Vec::new();
    let partial = stage
        .run(
            &list,
            &specs,
            1,
            None,
            |steps| steps > 0,
            |row| {
                partial_rows.push(serde_json::to_value(&row).unwrap());
                Ok(())
            },
        )
        .expect("step-stopped plain-first run completes");
    assert!(partial.stopped);
    assert!(!partial_rows.is_empty());
    assert!(partial_rows.len() < full_rows.len());
    assert_eq!(partial_rows, full_rows[..partial_rows.len()]);
    assert_eq!(partial.queries_refused, full.queries_refused);
    for one in &specs {
        let q = &partial.queries.as_ref().unwrap()[&one.name];
        let total = q["counts"]["maybe"].as_u64().unwrap()
            + q["counts"]["no"].as_u64().unwrap()
            + q["counts"]["undecided"].as_u64().unwrap();
        assert_eq!(total, list.len() as u64, "{}", one.name);
    }
}
