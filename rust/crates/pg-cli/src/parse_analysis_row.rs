//! `pangloss.parse-analysis` v1 sidecar row projection and serialization for `batch --analyses`.

use std::io::Write;

use pg_grammar::model::Grammar;
use pg_parse::{
    project_parse_analysis, project_parse_analysis_occurrences, UnsegmentableAt,
    PARSE_ANALYSIS_PROFILE, PARSE_ANALYSIS_SCHEMA_VERSION,
};

use crate::rank_readings::Ranker;
use crate::{batch_facts, batch_query, batch_rules, engine};

#[derive(serde::Serialize)]
struct ParseAnalysisBatchRow {
    schema: &'static str,
    #[serde(rename = "schemaVersion")]
    schema_version: u32,
    index: usize,
    word: String,
    #[serde(rename = "elapsedMs")]
    elapsed_ms: u128,
    capped: bool,
    #[serde(rename = "depthCapped", skip_serializing_if = "std::ops::Not::not")]
    depth_capped: bool,
    #[serde(rename = "timedOut")]
    timed_out: bool,
    #[serde(rename = "invalidShape")]
    invalid_shape: bool,
    #[serde(rename = "unsegmentableAt", skip_serializing_if = "Option::is_none")]
    unsegmentable_at: Option<UnsegmentableAt>,
    analyses: Vec<ReadingOut>,
    unavailable: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    completion: Option<engine::Completion>,
    #[serde(flatten, skip_serializing_if = "Option::is_none")]
    query: Option<batch_query::RowFields>,
    /// True on a word `batch --screen-first skip` did not parse; absent from every other row.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    screened: bool,
    /// True on a word past the `batch --max-words` limit; absent from every other row.
    #[serde(rename = "notParsed", skip_serializing_if = "std::ops::Not::not")]
    not_parsed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    translation: Option<pg_service::translation::TranslationAnswer>,
    #[serde(
        rename = "refusedListedStemGuesses",
        default,
        skip_serializing_if = "Vec::is_empty"
    )]
    refused_listed_stem_guesses: Vec<pg_service::ops::parse::RefusedListedStemGuessWire>,
}

/// Per-batch translation settings handed to the row writer when `--translate` is enabled.
#[derive(Clone, Copy)]
pub(crate) struct RowTranslation<'a> {
    pub(crate) translator: &'a pg_service::translation::BatchTranslator,
    pub(crate) gloss_language: Option<&'a str>,
    pub(crate) mode: pg_service::translation::TranslationMode,
    pub(crate) name: bool,
    pub(crate) include_wfi_glosses: bool,
}

/// A reading as written: its body, then `shapeScore` when `--rank-readings` scored it.
#[derive(serde::Serialize)]
pub(crate) struct ReadingOut {
    #[serde(flatten)]
    body: ReadingBody,
    #[serde(rename = "shapeScore", skip_serializing_if = "Option::is_none")]
    shape_score: Option<f64>,
}

/// A reading's members: the plain v1 shape, or the `--query-fields` shape with entry and signature members.
#[derive(serde::Serialize)]
#[serde(untagged)]
enum ReadingBody {
    Plain(pg_service::readings::ReadingRow),
    Query(batch_query::QueryReading),
    /// The plain shape, then `facts`, as `--analysis-facts` asks.
    PlainFacts(Box<WithFacts<pg_service::readings::ReadingRow>>),
    /// The `--query-fields` shape, then `facts`.
    QueryFacts(Box<WithFacts<batch_query::QueryReading>>),
}

/// A reading's own members in their own order, then `facts`.
#[derive(serde::Serialize)]
pub(crate) struct WithFacts<R> {
    #[serde(flatten)]
    reading: R,
    facts: batch_facts::Facts,
}

/// What a row writer needs of the per-reading reports a batch run asked for: which of them to write, and the rule identities `--rules-fired` names rules by.
#[derive(Clone, Copy)]
pub(crate) struct RowReports<'a> {
    pub(crate) reports: &'a pg_parse::morpher::options::ReadingReports,
    pub(crate) morph_spans: bool,
    pub(crate) rules: Option<&'a batch_rules::RuleReport<'a>>,
}

#[allow(clippy::too_many_arguments)]
fn projected_analyses(
    word: &str,
    outcome: &pg_parse::ParseOutcome,
    grammar: &Grammar,
    reports: Option<&RowReports<'_>>,
    query: bool,
    facts: Option<&batch_facts::AnalysisFacts<'_>>,
    morph_occurrences: bool,
    check_occurrences: bool,
    ranker: Option<&Ranker>,
) -> (Vec<ReadingOut>, Vec<String>) {
    if outcome.invalid_shape {
        return (Vec::new(), Vec::new());
    }
    let mut analyses = Vec::with_capacity(outcome.structured.len());
    let mut unavailable = Vec::new();
    let mut splits = pg_parse::listed_entry_splits(&outcome.structured, grammar);
    let ranked = ranker.map(|ranker| ranker.rank(&outcome.structured));
    let order: Vec<usize> = ranked.as_ref().map_or_else(
        || (0..outcome.structured.len()).collect(),
        |r| r.order.clone(),
    );
    let mut project = |index: usize| -> Result<ReadingBody, String> {
        let analysis = &outcome.structured[index];
        let spans = reports.filter(|r| r.morph_spans).map(|r| {
            pg_service::readings::render_morph_spans(
                word,
                r.reports.spans.get(index).and_then(Option::as_ref),
            )
        });
        let rules = reports.and_then(|r| {
            r.rules.map(|rules| {
                rules.render(
                    r.reports
                        .rules_fired
                        .get(index)
                        .map_or(&[][..], Vec::as_slice),
                )
            })
        });
        let occurrences = if morph_occurrences || check_occurrences {
            let occurrences = project_parse_analysis_occurrences(analysis, grammar)
                .map_err(|error| error.to_string())?;
            morph_occurrences.then_some(occurrences)
        } else {
            None
        };
        let split = splits[index].take();
        if let Some(facts) = facts {
            let projected =
                pg_parse::parse_morph::project_parse_analysis_with_morphemes(analysis, grammar)
                    .map_err(|error| error.to_string())?;
            let facts = facts.render(analysis, &projected);
            return Ok(if query {
                let mut reading =
                    batch_query::reading(analysis, projected, grammar, spans, rules, occurrences);
                reading.split_of_listed_entry = split;
                ReadingBody::QueryFacts(Box::new(WithFacts { reading, facts }))
            } else {
                let mut reading = pg_service::readings::reading_with_occurrences(
                    projected.analysis,
                    spans,
                    rules,
                    occurrences,
                );
                reading.split_of_listed_entry = split;
                ReadingBody::PlainFacts(Box::new(WithFacts { reading, facts }))
            });
        }
        if query {
            let projected =
                pg_parse::parse_morph::project_parse_analysis_with_morphemes(analysis, grammar)
                    .map_err(|error| error.to_string())?;
            let mut reading =
                batch_query::reading(analysis, projected, grammar, spans, rules, occurrences);
            reading.split_of_listed_entry = split;
            return Ok(ReadingBody::Query(reading));
        }
        let projected =
            project_parse_analysis(analysis, grammar).map_err(|error| error.to_string())?;
        let mut reading =
            pg_service::readings::reading_with_occurrences(projected, spans, rules, occurrences);
        reading.split_of_listed_entry = split;
        Ok(ReadingBody::Plain(reading))
    };
    for index in order {
        match project(index) {
            Ok(body) => analyses.push(ReadingOut {
                body,
                shape_score: ranked.as_ref().and_then(|ranked| ranked.scores[index]),
            }),
            Err(error) => unavailable.push(error),
        }
    }
    (analyses, unavailable)
}

#[cfg(test)]
pub(crate) fn write_parse_analysis_row<W: Write>(
    w: &mut W,
    index: usize,
    word: &str,
    elapsed_ms: u128,
    outcome: &pg_parse::ParseOutcome,
    grammar: &Grammar,
    engine: Option<engine::Engine>,
) -> std::io::Result<()> {
    write_parse_analysis_row_spans(
        w, index, word, elapsed_ms, outcome, grammar, engine, None, None, None, false, false, None,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn write_parse_analysis_row_spans<W: Write>(
    w: &mut W,
    index: usize,
    word: &str,
    elapsed_ms: u128,
    outcome: &pg_parse::ParseOutcome,
    grammar: &Grammar,
    engine: Option<engine::Engine>,
    reports: Option<&RowReports<'_>>,
    query: Option<batch_query::QueryFields>,
    facts: Option<&batch_facts::AnalysisFacts<'_>>,
    screened: bool,
    morph_occurrences: bool,
    translation: Option<RowTranslation<'_>>,
    ranker: Option<&Ranker>,
) -> std::io::Result<()> {
    let (analyses, unavailable) = projected_analyses(
        word,
        outcome,
        grammar,
        reports,
        query.is_some(),
        facts,
        morph_occurrences,
        translation.is_some(),
        ranker,
    );
    let query =
        query.map(|fields| batch_query::row_fields(fields, outcome, &analyses, &unavailable));
    let translation = translation.filter(|_| !screened).map(|t| {
        t.translator.translate(
            grammar,
            word,
            outcome,
            pg_service::translation::BatchTranslateOptions {
                gloss_language: t.gloss_language,
                mode: t.mode,
                name: t.name,
                include_wfi_glosses: t.include_wfi_glosses,
            },
        )
    });
    let row = ParseAnalysisBatchRow {
        schema: PARSE_ANALYSIS_PROFILE,
        schema_version: PARSE_ANALYSIS_SCHEMA_VERSION,
        index,
        word: word.to_string(),
        elapsed_ms,
        capped: outcome.capped,
        depth_capped: outcome.depth_capped,
        timed_out: outcome.timed_out,
        invalid_shape: outcome.invalid_shape,
        unsegmentable_at: outcome
            .invalid_shape_position
            .and_then(|pos| UnsegmentableAt::from_sent_and_nfd_char_index(word, pos)),
        analyses,
        unavailable,
        completion: engine.map(|engine| engine::Completion::new(engine, outcome)),
        query,
        screened,
        not_parsed: false,
        translation,
        refused_listed_stem_guesses: pg_service::ops::parse::project_refused_listed_stem_guesses(
            &outcome.refused_listed_stem_guesses,
            grammar,
        ),
    };
    write_row(w, &row)
}

/// The row of a word past the `--max-words` limit: no readings, and no `--query-fields` members, which would call it a failure.
pub(crate) fn write_not_parsed_row<W: Write>(
    w: &mut W,
    index: usize,
    word: &str,
    engine: Option<engine::Engine>,
) -> std::io::Result<()> {
    let row = ParseAnalysisBatchRow {
        schema: PARSE_ANALYSIS_PROFILE,
        schema_version: PARSE_ANALYSIS_SCHEMA_VERSION,
        index,
        word: word.to_string(),
        elapsed_ms: 0,
        capped: false,
        depth_capped: false,
        timed_out: false,
        invalid_shape: false,
        unsegmentable_at: None,
        analyses: Vec::new(),
        unavailable: Vec::new(),
        completion: engine
            .map(|engine| engine::Completion::new(engine, &pg_parse::ParseOutcome::not_searched())),
        query: None,
        screened: false,
        not_parsed: true,
        translation: None,
        refused_listed_stem_guesses: Vec::new(),
    };
    write_row(w, &row)
}

fn write_row<W: Write>(w: &mut W, row: &ParseAnalysisBatchRow) -> std::io::Result<()> {
    serde_json::to_writer(&mut *w, row)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
    w.write_all(b"\n")
}
