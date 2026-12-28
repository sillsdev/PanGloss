//! Tests call only the public `analyze_text` entry point.

use pg_analyzer::{
    analyze_text, AnalyzeOptions, CasePolicy, CheckStatus, Joining, LanguagePack, LimitReason,
    OccurrenceOutcome, ProfileInput, ReadingKind, ResourceKind, TextAnalysis, TextInput,
    TextRequest, WordCheck, WordChecker,
};
#[path = "support/direct.rs"]
mod direct;
use direct::Direct;

const GRAMMAR: &str = include_str!("../../pg-parse/tests/data/trace-family.xml");
const LDML: &str =
    "<ldml><characters><exemplarCharacters>[a-z]</exemplarCharacters></characters></ldml>";

fn run(packs: &[(&str, &Direct)], texts: &[(&str, &str)], options: AnalyzeOptions) -> TextAnalysis {
    let packs: Vec<LanguagePack<'_>> = packs
        .iter()
        .map(|(language, morpher)| LanguagePack {
            language: (*language).into(),
            source_id: format!("{language}.xml"),
            source_sha256: "ab".repeat(32),
            checker: *morpher,
        })
        .collect();
    let texts: Vec<TextInput<'_>> = texts
        .iter()
        .map(|(id, text)| TextInput {
            id: (*id).into(),
            text,
            styles: &[],
        })
        .collect();
    analyze_text(&TextRequest {
        profile: ProfileInput::Ldml {
            identity: "qaa.ldml",
            xml: LDML,
        },
        packs: &packs,
        dictionaries: &[],
        texts: &texts,
        options,
    })
    .unwrap()
}

#[test]
fn occurrences_carry_wordform_span_evidence_and_resource_identities() {
    let grammar = std::sync::Arc::new(pg_grammar::load(GRAMMAR).unwrap());
    let morpher = Direct::new(grammar.clone(), 5_000_000);
    let result = run(
        &[("xx", &morpher)],
        &[("t1", "kibes, qqqq 16th")],
        AnalyzeOptions::default(),
    );
    let occurrences = &result.texts[0].occurrences;
    let words: Vec<_> = occurrences.iter().map(|o| o.wordform.as_str()).collect();
    assert_eq!(words, ["kibes", "qqqq", "16th"].map(str::to_owned).to_vec());
    assert_eq!(occurrences[0].span.utf8, [0, 5]);
    assert_eq!(occurrences[1].span.code_points, [7, 11]);
    assert_eq!(occurrences[0].outcome, OccurrenceOutcome::Valid);
    assert_eq!(occurrences[0].valid_languages, ["xx"]);
    assert!(occurrences[0].checks[0].analyses >= 1);
    assert_eq!(occurrences[1].outcome, OccurrenceOutcome::Incomplete);
    assert_eq!(occurrences[1].checks[0].status, CheckStatus::Incomplete);
    assert_eq!(occurrences[1].checks[0].limits, [LimitReason::InvalidShape]);
    assert_eq!(result.resources[0].kind, ResourceKind::SegmentationProfile);
    assert_eq!(result.resources[0].source_id, "qaa.ldml");
    assert_eq!(result.resources[1].language.as_deref(), Some("xx"));
    assert_eq!(occurrences[0].checks[0].resource, 1);
}

#[test]
fn a_finished_miss_is_no_analysis_but_an_interrupted_search_is_incomplete() {
    let grammar = std::sync::Arc::new(pg_grammar::load(GRAMMAR).unwrap());
    let roomy = Direct::new(grammar.clone(), 5_000_000);
    let starved = Direct::new(grammar.clone(), 1);
    let miss = run(
        &[("xx", &roomy)],
        &[("t", "zozozo")],
        AnalyzeOptions::default(),
    );
    assert_eq!(
        miss.texts[0].occurrences[0].outcome,
        OccurrenceOutcome::NoAnalysis
    );
    let capped = run(
        &[("xx", &starved)],
        &[("t", "kibes")],
        AnalyzeOptions::default(),
    );
    let occurrence = &capped.texts[0].occurrences[0];
    assert_eq!(occurrence.outcome, OccurrenceOutcome::Incomplete);
    assert!(occurrence.checks[0].limits.contains(&LimitReason::Capped));
    assert_eq!(capped.corpus.no_analysis.occurrences, 0);
    assert_eq!(capped.corpus.incomplete.occurrences, 1);
}

#[test]
fn occurrences_and_wordforms_are_counted_apart_per_text_and_per_corpus() {
    let grammar = std::sync::Arc::new(pg_grammar::load(GRAMMAR).unwrap());
    let morpher = Direct::new(grammar.clone(), 5_000_000);
    let result = run(
        &[("xx", &morpher)],
        &[("a", "kibes kibes vem zozozo"), ("b", "kibes zozozo kib")],
        AnalyzeOptions::default(),
    );
    let a = &result.texts[0].statistics;
    assert_eq!((a.total.occurrences, a.total.wordforms), (4, 3));
    assert_eq!((a.valid.occurrences, a.valid.wordforms), (3, 2));
    assert_eq!((a.no_analysis.occurrences, a.no_analysis.wordforms), (1, 1));
    let corpus = &result.corpus;
    assert_eq!((corpus.total.occurrences, corpus.total.wordforms), (7, 4));
    assert_eq!(
        (corpus.valid.occurrences, corpus.valid.wordforms),
        (5, 3),
        "kibes, vem and kib"
    );
    let xx = &corpus.languages["xx"].valid;
    assert_eq!((xx.occurrences, xx.wordforms), (5, 3));
}

#[test]
fn a_form_valid_in_two_packs_is_ambiguous_and_counted_once_per_language() {
    let grammar = std::sync::Arc::new(pg_grammar::load(GRAMMAR).unwrap());
    let morpher = Direct::new(grammar.clone(), 5_000_000);
    let result = run(
        &[("xx", &morpher), ("yy", &morpher)],
        &[("t", "kibes")],
        AnalyzeOptions::default(),
    );
    let occurrence = &result.texts[0].occurrences[0];
    assert_eq!(occurrence.valid_languages, ["xx", "yy"]);
    let stats = &result.corpus;
    assert_eq!(
        (stats.valid.occurrences, stats.ambiguous.occurrences),
        (1, 1)
    );
    assert_eq!(stats.languages["xx"].valid.occurrences, 1);
    assert_eq!(stats.languages["yy"].valid.occurrences, 1);
}

#[test]
fn no_packs_and_request_limits_are_unattempted_not_failed() {
    let none = run(&[], &[("t", "kibes vem")], AnalyzeOptions::default());
    assert!(none.texts[0]
        .occurrences
        .iter()
        .all(|o| o.outcome == OccurrenceOutcome::Unattempted && o.checks.is_empty()));
    assert_eq!(none.corpus.unattempted.occurrences, 2);
    assert_eq!(none.corpus.no_analysis.occurrences, 0);

    let grammar = std::sync::Arc::new(pg_grammar::load(GRAMMAR).unwrap());
    let morpher = Direct::new(grammar.clone(), 5_000_000);
    let limited = run(
        &[("xx", &morpher)],
        &[("t", "kibes vem kib")],
        AnalyzeOptions {
            max_checked_occurrences: Some(1),
            ..AnalyzeOptions::default()
        },
    );
    let outcomes: Vec<_> = limited.texts[0]
        .occurrences
        .iter()
        .map(|o| o.outcome)
        .collect();
    assert_eq!(
        outcomes,
        [
            OccurrenceOutcome::Valid,
            OccurrenceOutcome::Unattempted,
            OccurrenceOutcome::Unattempted
        ]
    );
    let skipped = &limited.texts[0].occurrences[1].checks[0];
    assert_eq!(skipped.status, CheckStatus::Unattempted);
    assert_eq!(
        skipped.unattempted_reason.as_deref(),
        Some("occurrence_limit")
    );
    assert_eq!(limited.corpus.total.occurrences, 3);
}

#[test]
fn result_round_trips_through_json_and_rejects_bad_requests() {
    let grammar = std::sync::Arc::new(pg_grammar::load(GRAMMAR).unwrap());
    let morpher = Direct::new(grammar.clone(), 5_000_000);
    let result = run(
        &[("xx", &morpher)],
        &[("t", "kibes zozozo")],
        AnalyzeOptions::default(),
    );
    assert_eq!(result.schema, "pangloss.text-analysis");
    assert_eq!(result.schema_version, 3);
    let json = serde_json::to_string(&result).unwrap();
    assert_eq!(serde_json::from_str::<TextAnalysis>(&json).unwrap(), result);

    let pack = |language: &str| LanguagePack {
        language: language.into(),
        source_id: "g.xml".into(),
        source_sha256: "ab".repeat(32),
        checker: &morpher,
    };
    let packs = [pack("xx"), pack("xx")];
    let error = analyze_text(&TextRequest {
        profile: ProfileInput::Ldml {
            identity: "qaa.ldml",
            xml: LDML,
        },
        packs: &packs,
        dictionaries: &[],
        texts: &[],
        options: AnalyzeOptions::default(),
    })
    .unwrap_err();
    assert!(error.contains("more than one Language Pack"), "{error}");
}

const LDML_JOINING: &str = "<ldml><characters><exemplarCharacters>[a-z \\u0027 \\-]</exemplarCharacters></characters></ldml>";

fn run_joining(texts: &[(&str, &str)], options: AnalyzeOptions) -> TextAnalysis {
    let grammar = std::sync::Arc::new(pg_grammar::load(GRAMMAR).unwrap());
    let morpher = Direct::new(grammar.clone(), 5_000_000);
    let packs = [LanguagePack {
        language: "xx".into(),
        source_id: "xx.xml".into(),
        source_sha256: "ab".repeat(32),
        checker: &morpher,
    }];
    let texts: Vec<TextInput<'_>> = texts
        .iter()
        .map(|(id, text)| TextInput {
            id: (*id).into(),
            text,
            styles: &[],
        })
        .collect();
    analyze_text(&TextRequest {
        profile: ProfileInput::Ldml {
            identity: "qaa.ldml",
            xml: LDML_JOINING,
        },
        packs: &packs,
        dictionaries: &[],
        texts: &texts,
        options,
    })
    .unwrap()
}

fn parts(reading: &pg_analyzer::Reading) -> Vec<&str> {
    reading.parts.iter().map(|p| p.wordform.as_str()).collect()
}

#[test]
fn any_analysed_alternative_makes_the_occurrence_valid_in_the_order_the_issue_gives() {
    let result = run_joining(&[("t", "kib-vem")], AnalyzeOptions::default());
    let occurrence = &result.texts[0].occurrences[0];
    assert_eq!(occurrence.wordform, "kib-vem");
    assert_eq!(occurrence.checks[0].status, CheckStatus::Incomplete);
    assert_eq!(occurrence.outcome, OccurrenceOutcome::Valid);
    assert_eq!(occurrence.valid_languages, ["xx"]);
    let readings = &occurrence.readings;
    assert_eq!(readings[0].kind, ReadingKind::Primary);
    assert_eq!(parts(&readings[0]), ["kib-vem"]);
    assert!(!readings[0].analysed);
    assert_eq!(
        parts(&readings[1]),
        ["kib", "vem"],
        "all parts analysed next"
    );
    assert!(readings[1].analysed);
    assert_eq!(readings[1].kind, ReadingKind::Alternative);
    assert_eq!(parts(&readings[2]), ["kib-", "vem"], "the rest last");
    assert!(!readings[2].analysed);
    let spans: Vec<_> = readings[1]
        .parts
        .iter()
        .map(|p| p.span.code_points)
        .collect();
    assert_eq!(spans, [[0, 3], [4, 7]]);
    assert_eq!(readings[1].parts[1].span.utf8, [4, 7]);
    assert_eq!(readings[1].parts[0].valid_languages, ["xx"]);
}

#[test]
fn missed_alternatives_are_not_counted_and_counts_do_not_grow_with_alternatives() {
    let result = run_joining(
        &[("t", "kib-vem kib-vem kib-zozozo zozozo")],
        AnalyzeOptions::default(),
    );
    let stats = &result.texts[0].statistics;
    assert_eq!((stats.total.occurrences, stats.total.wordforms), (4, 3));
    assert_eq!((stats.valid.occurrences, stats.valid.wordforms), (2, 1));
    assert_eq!(
        (stats.no_analysis.occurrences, stats.no_analysis.wordforms),
        (1, 1)
    );
    assert_eq!(
        (stats.incomplete.occurrences, stats.incomplete.wordforms),
        (1, 1),
        "the joined form has a shape the grammar rejects"
    );
    assert_eq!(stats.languages["xx"].valid.occurrences, 2);
    let miss = &result.texts[0].occurrences[2];
    assert_eq!(miss.outcome, OccurrenceOutcome::Incomplete);
    assert!(miss.readings.len() > 1);
}

#[test]
fn an_occurrence_without_dual_role_characters_has_only_its_primary_reading() {
    let result = run_joining(&[("t", "kibes")], AnalyzeOptions::default());
    let occurrence = &result.texts[0].occurrences[0];
    assert_eq!(occurrence.readings.len(), 1);
    assert_eq!(occurrence.readings[0].kind, ReadingKind::Primary);
    assert!(occurrence.readings[0].analysed);
    assert!(occurrence.limits.is_empty());
}

#[test]
fn a_capped_occurrence_is_incomplete_not_dropped() {
    let options = AnalyzeOptions {
        max_alternatives: Some(1),
        ..AnalyzeOptions::default()
    };
    let result = run_joining(&[("t", "kib-vem-kib")], options);
    let occurrence = &result.texts[0].occurrences[0];
    assert_eq!(occurrence.readings.len(), 2, "primary and one alternative");
    assert_eq!(occurrence.limits, [LimitReason::AlternativesCapped]);
    assert_eq!(occurrence.outcome, OccurrenceOutcome::Incomplete);
    let stats = &result.corpus;
    assert_eq!(
        (stats.total.occurrences, stats.incomplete.occurrences),
        (1, 1)
    );
    assert_eq!(stats.no_analysis.occurrences, 0);

    let roomy = run_joining(&[("t", "kib-vem-kib")], AnalyzeOptions::default());
    let found = &roomy.texts[0].occurrences[0];
    assert_eq!(found.outcome, OccurrenceOutcome::Valid);
    assert!(found.limits.is_empty());
}

#[test]
fn a_valid_occurrence_keeps_the_cap_limit_it_hit() {
    let options = AnalyzeOptions {
        max_alternatives: Some(2),
        ..AnalyzeOptions::default()
    };
    let result = run_joining(&[("t", "kib-vem-kib-vem-kib-vem")], options);
    let occurrence = &result.texts[0].occurrences[0];
    assert_eq!(occurrence.limits, [LimitReason::AlternativesCapped]);
    assert!(occurrence.readings.len() <= 3);
    assert_eq!(result.corpus.total.occurrences, 1);
}

#[test]
fn unattempted_occurrences_generate_no_alternatives() {
    let options = AnalyzeOptions {
        max_checked_occurrences: Some(0),
        ..AnalyzeOptions::default()
    };
    let result = run_joining(&[("t", "kib-vem")], options);
    let occurrence = &result.texts[0].occurrences[0];
    assert_eq!(occurrence.outcome, OccurrenceOutcome::Unattempted);
    assert_eq!(occurrence.readings.len(), 1);
}

#[test]
fn an_edge_hyphen_gives_a_reading_without_it() {
    let result = run_joining(&[("t", "-kib")], AnalyzeOptions::default());
    let occurrence = &result.texts[0].occurrences[0];
    assert_eq!(occurrence.wordform, "-kib");
    let words: Vec<_> = occurrence.readings.iter().map(parts).collect();
    assert!(words.contains(&vec!["kib"]), "{words:?}");
    assert_eq!(occurrence.outcome, OccurrenceOutcome::Valid);
}

fn run_grammars(
    grammars: &[(&str, String)],
    ldml: &str,
    text: &str,
    options: AnalyzeOptions,
) -> TextAnalysis {
    let loaded: Vec<_> = grammars
        .iter()
        .map(|(_, xml)| std::sync::Arc::new(pg_grammar::load(xml).unwrap()))
        .collect();
    let morphers: Vec<_> = loaded
        .iter()
        .map(|g| Direct::new(std::sync::Arc::clone(g), 5_000_000))
        .collect();
    let packs: Vec<LanguagePack<'_>> = grammars
        .iter()
        .zip(&morphers)
        .map(|((language, _), morpher)| LanguagePack {
            language: (*language).into(),
            source_id: format!("{language}.xml"),
            source_sha256: "ab".repeat(32),
            checker: morpher,
        })
        .collect();
    let texts = [TextInput {
        id: "t".into(),
        text,
        styles: &[],
    }];
    analyze_text(&TextRequest {
        profile: ProfileInput::Ldml {
            identity: "qaa.ldml",
            xml: ldml,
        },
        packs: &packs,
        dictionaries: &[],
        texts: &texts,
        options,
    })
    .unwrap()
}

#[test]
fn per_language_counts_come_from_valid_languages_when_only_an_alternative_is_valid() {
    let result = run_joining(&[("t", "kib-vem")], AnalyzeOptions::default());
    let stats = &result.corpus;
    assert_eq!(stats.languages["xx"].valid.occurrences, 1);
    assert_eq!(stats.languages["xx"].valid.wordforms, 1);
    assert_eq!(
        (stats.valid.occurrences, stats.no_analysis.occurrences),
        (1, 0)
    );
    assert_eq!(stats.incomplete.occurrences, 0);
}

#[test]
fn a_mixed_language_alternative_is_analysed_but_never_ambiguous() {
    let xx = GRAMMAR.replace(
        "<PhoneticShape>vem</PhoneticShape>",
        "<PhoneticShape>vez</PhoneticShape>",
    );
    let yy = GRAMMAR.replace(
        "<PhoneticShape>kib</PhoneticShape>",
        "<PhoneticShape>kiz</PhoneticShape>",
    );
    let result = run_grammars(
        &[("xx", xx), ("yy", yy)],
        LDML_JOINING,
        "kib-vem",
        AnalyzeOptions::default(),
    );
    let occurrence = &result.texts[0].occurrences[0];
    assert_eq!(occurrence.outcome, OccurrenceOutcome::Valid);
    assert_eq!(occurrence.valid_languages, ["xx", "yy"]);
    let mixed = &occurrence.readings[1];
    assert_eq!(parts(mixed), ["kib", "vem"]);
    assert_eq!(mixed.parts[0].valid_languages, ["xx"]);
    assert_eq!(mixed.parts[1].valid_languages, ["yy"]);
    let stats = &result.corpus;
    assert_eq!(stats.ambiguous.occurrences, 0);
    assert_eq!(stats.languages["xx"].valid.occurrences, 1);
    assert_eq!(stats.languages["yy"].valid.occurrences, 1);
}

#[test]
fn two_languages_that_each_analyse_a_reading_alone_are_ambiguous() {
    let result = run_grammars(
        &[("xx", GRAMMAR.to_owned()), ("yy", GRAMMAR.to_owned())],
        LDML_JOINING,
        "kib-vem",
        AnalyzeOptions::default(),
    );
    assert_eq!(result.corpus.ambiguous.occurrences, 1);
}

fn hyphenated_grammar() -> String {
    GRAMMAR
        .replace(
            "<SegmentDefinitions>",
            "<SegmentDefinitions><SegmentDefinition id=\"chy\"><Representations><Representation>-</Representation></Representations></SegmentDefinition>",
        )
        .replace("<PhoneticShape>vem</PhoneticShape>", "<PhoneticShape>ve-m</PhoneticShape>")
}

#[test]
fn alternatives_are_skipped_for_an_analysed_primary_unless_all_readings_is_set() {
    let run_with = |all_readings| {
        run_grammars(
            &[("xx", hyphenated_grammar())],
            LDML_JOINING,
            "ve-m",
            AnalyzeOptions {
                all_readings,
                ..AnalyzeOptions::default()
            },
        )
    };
    let skipped = run_with(false);
    let occurrence = &skipped.texts[0].occurrences[0];
    assert_eq!(occurrence.outcome, OccurrenceOutcome::Valid);
    assert_eq!(occurrence.readings.len(), 1);
    let all = run_with(true);
    let full = &all.texts[0].occurrences[0];
    assert_eq!(full.outcome, OccurrenceOutcome::Valid);
    assert!(full.readings.len() > 1);
    assert_eq!(all.corpus, skipped.corpus);
}

#[test]
fn readings_are_distinct_and_never_repeat_the_primary_split() {
    let result = run_joining(&[("t", "kib--vem")], AnalyzeOptions::default());
    let words: Vec<Vec<&str>> = result.texts[0].occurrences[0]
        .readings
        .iter()
        .map(parts)
        .collect();
    let mut unique = words.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(unique.len(), words.len(), "{words:?}");
    assert_eq!(words.iter().filter(|w| **w == ["kib--vem"]).count(), 1);
}

#[test]
fn a_curly_quote_the_profile_makes_word_forming_gives_split_readings() {
    let ldml = "<ldml><characters><exemplarCharacters>[a-z \\u2019]</exemplarCharacters></characters></ldml>";
    let result = run_grammars(
        &[("xx", GRAMMAR.to_owned())],
        ldml,
        "kib\u{2019}vem",
        AnalyzeOptions::default(),
    );
    let occurrence = &result.texts[0].occurrences[0];
    assert_eq!(occurrence.wordform, "kib\u{2019}vem");
    assert_eq!(occurrence.outcome, OccurrenceOutcome::Valid);
    let words: Vec<_> = occurrence.readings.iter().map(parts).collect();
    assert!(words.contains(&vec!["kib\u{2019}", "vem"]), "{words:?}");
    assert!(words.contains(&vec!["kib", "vem"]), "{words:?}");
}

#[test]
fn zero_alternatives_reports_every_dual_role_occurrence_capped_not_dropped() {
    let options = AnalyzeOptions {
        max_alternatives: Some(0),
        ..AnalyzeOptions::default()
    };
    let result = run_joining(&[("t", "kib-vem")], options);
    let occurrence = &result.texts[0].occurrences[0];
    assert_eq!(occurrence.readings.len(), 1);
    assert_eq!(occurrence.limits, [LimitReason::AlternativesCapped]);
    assert_eq!(occurrence.outcome, OccurrenceOutcome::Incomplete);
}

#[test]
fn part_spans_are_exact_in_every_unit_for_multibyte_text() {
    let result = run_joining(&[("t", "kib 𐐀é-é")], AnalyzeOptions::default());
    let occurrence = &result.texts[0].occurrences[1];
    assert_eq!(occurrence.wordform, "𐐀é-é");
    let split = occurrence
        .readings
        .iter()
        .find(|r| parts(r) == ["𐐀é", "é"])
        .expect("split reading");
    assert_eq!(split.parts[0].span.code_points, [4, 6]);
    assert_eq!(split.parts[0].span.utf8, [4, 10]);
    assert_eq!(split.parts[0].span.utf16, [4, 7]);
    assert_eq!(split.parts[1].span.code_points, [7, 8]);
    assert_eq!(split.parts[1].span.utf8, [11, 13]);
    assert_eq!(split.parts[1].span.utf16, [8, 9]);
}

#[test]
fn analyze_text_joining_modes_keep_default_wordmaker_and_enable_joiners_and_hyphens() {
    let grammar = std::sync::Arc::new(pg_grammar::load(GRAMMAR).unwrap());
    let morpher = Direct::new(grammar, 5_000_000);
    let text = "kib'vem kib-vem kibes";
    let default_res = run(
        &[("xx", &morpher)],
        &[("t", text)],
        AnalyzeOptions::default(),
    );
    let default_words: Vec<_> = default_res.texts[0]
        .occurrences
        .iter()
        .map(|o| o.wordform.as_str())
        .collect();
    assert_eq!(default_words, ["kib", "vem", "kib", "vem", "kibes"]);

    let joiners_res = run(
        &[("xx", &morpher)],
        &[("t", text)],
        AnalyzeOptions {
            joining: Joining::Joiners,
            ..AnalyzeOptions::default()
        },
    );
    let joiners_occ = &joiners_res.texts[0].occurrences;
    let joiners_words: Vec<_> = joiners_occ.iter().map(|o| o.wordform.as_str()).collect();
    assert_eq!(joiners_words, ["kib'vem", "kib", "vem", "kibes"]);
    assert_eq!(joiners_occ[0].outcome, OccurrenceOutcome::Valid);
    assert_eq!(parts(&joiners_occ[0].readings[1]), ["kib", "vem"]);

    let both_res = run(
        &[("xx", &morpher)],
        &[("t", text)],
        AnalyzeOptions {
            joining: Joining::JoinersAndHyphens,
            ..AnalyzeOptions::default()
        },
    );
    let both_occ = &both_res.texts[0].occurrences;
    let both_words: Vec<_> = both_occ.iter().map(|o| o.wordform.as_str()).collect();
    assert_eq!(both_words, ["kib'vem", "kib-vem", "kibes"]);
    assert_eq!(both_occ[0].outcome, OccurrenceOutcome::Valid);
    assert_eq!(both_occ[1].outcome, OccurrenceOutcome::Valid);
    assert_eq!(parts(&both_occ[1].readings[1]), ["kib", "vem"]);
}

#[test]
fn case_policy_written_then_lower_vs_exact_for_grammar_checker() {
    let grammar = std::sync::Arc::new(pg_grammar::load(GRAMMAR).unwrap());
    let morpher = Direct::new(grammar, 5_000_000);
    let text = "Kibes VEM Zzzz";

    let exact = run(
        &[("xx", &morpher)],
        &[("t", text)],
        AnalyzeOptions::default(),
    );
    let exact_occ = &exact.texts[0].occurrences;
    assert_eq!(exact_occ[0].outcome, OccurrenceOutcome::Incomplete);
    assert_eq!(exact_occ[0].checks[0].limits, [LimitReason::InvalidShape]);
    assert_eq!(exact_occ[1].outcome, OccurrenceOutcome::Incomplete);
    assert_eq!(exact_occ[2].outcome, OccurrenceOutcome::Incomplete);

    let folded = run(
        &[("xx", &morpher)],
        &[("t", text)],
        AnalyzeOptions {
            case_policy: CasePolicy::WrittenThenLower,
            ..AnalyzeOptions::default()
        },
    );
    let folded_occ = &folded.texts[0].occurrences;
    assert_eq!(folded_occ[0].wordform, "Kibes");
    assert_eq!(folded_occ[0].span.code_points, [0, 5]);
    assert_eq!(folded_occ[0].outcome, OccurrenceOutcome::Valid);
    assert_eq!(folded_occ[1].wordform, "VEM");
    assert_eq!(folded_occ[1].outcome, OccurrenceOutcome::Valid);
    assert_eq!(folded_occ[2].wordform, "Zzzz");
    // Written uppercase is InvalidShape, lowercase "zzzz" is NoAnalysis -> defers to NoAnalysis.
    assert_eq!(folded_occ[2].outcome, OccurrenceOutcome::NoAnalysis);
    assert!(folded_occ[2].checks[0].limits.is_empty());
}

#[test]
fn normalize_nfd_and_case_policy_on_grammar_word_checker_preserve_surface_spans() {
    use std::cell::RefCell;

    struct NfdOnlyChecker {
        seen: RefCell<Vec<String>>,
    }

    impl WordChecker for NfdOnlyChecker {
        fn check(&self, word: &str) -> WordCheck {
            self.seen.borrow_mut().push(word.to_owned());
            if word == "te\u{0301}p" {
                WordCheck {
                    status: CheckStatus::Valid,
                    analyses: 1,
                    limits: Vec::new(),
                }
            } else if word == "Capped" {
                WordCheck {
                    status: CheckStatus::Incomplete,
                    analyses: 0,
                    limits: vec![LimitReason::Capped],
                }
            } else if word.chars().any(char::is_uppercase) {
                WordCheck {
                    status: CheckStatus::Incomplete,
                    analyses: 0,
                    limits: vec![LimitReason::InvalidShape],
                }
            } else {
                WordCheck {
                    status: CheckStatus::NoAnalysis,
                    analyses: 0,
                    limits: Vec::new(),
                }
            }
        }
    }

    let check_with = |text: &str, case_policy: CasePolicy, normalize_nfd: bool| {
        let checker = NfdOnlyChecker {
            seen: RefCell::new(Vec::new()),
        };
        let packs = [LanguagePack {
            language: "xx".into(),
            source_id: "mock".into(),
            source_sha256: "ab".repeat(32),
            checker: &checker,
        }];
        let texts = [TextInput {
            id: "t".into(),
            text,
            styles: &[],
        }];
        let analysis = analyze_text(&TextRequest {
            profile: ProfileInput::Ldml {
                identity: "qaa.ldml",
                xml: "<ldml/>",
            },
            packs: &packs,
            dictionaries: &[],
            texts: &texts,
            options: AnalyzeOptions {
                case_policy,
                normalize_nfd,
                ..AnalyzeOptions::default()
            },
        })
        .unwrap();
        (analysis, checker.seen.into_inner())
    };

    // Composed NFC vs decomposed NFD input.
    let text = "t\u{00e9}p T\u{00e9}p te\u{0301}p Capped";
    let (unnorm, seen_unnorm) = check_with(text, CasePolicy::WrittenThenLower, false);
    assert_eq!(
        unnorm.texts[0].occurrences[0].outcome,
        OccurrenceOutcome::NoAnalysis
    );
    assert_eq!(
        unnorm.texts[0].occurrences[2].outcome,
        OccurrenceOutcome::Valid
    );
    assert!(seen_unnorm.contains(&"t\u{00e9}p".to_owned()));

    let (norm, seen_norm) = check_with(text, CasePolicy::WrittenThenLower, true);
    let occ = &norm.texts[0].occurrences;
    assert_eq!(occ[0].wordform, "t\u{00e9}p");
    assert_eq!(occ[0].span.code_points, [0, 3]);
    assert_eq!(occ[0].span.utf8, [0, 4]);
    assert_eq!(occ[0].outcome, OccurrenceOutcome::Valid);
    assert_eq!(occ[1].wordform, "T\u{00e9}p");
    assert_eq!(occ[1].outcome, OccurrenceOutcome::Valid);
    assert_eq!(occ[2].wordform, "te\u{0301}p");
    assert_eq!(occ[2].outcome, OccurrenceOutcome::Valid);
    // Stop on written form keeps Incomplete even when lowercase is NoAnalysis.
    assert_eq!(occ[3].outcome, OccurrenceOutcome::Incomplete);
    assert_eq!(occ[3].checks[0].limits, [LimitReason::Capped]);
    assert!(seen_norm.contains(&"te\u{0301}p".to_owned()));
    assert!(seen_norm.contains(&"Te\u{0301}p".to_owned()));
    assert!(!seen_norm.contains(&"t\u{00e9}p".to_owned()));
}

#[test]
fn a_turkic_pack_lowercases_a_capital_by_its_own_casing() {
    struct Holds;
    impl WordChecker for Holds {
        fn check(&self, word: &str) -> WordCheck {
            let (status, analyses) = if ["imko", "\u{131}rmo"].contains(&word) {
                (CheckStatus::Valid, 1)
            } else {
                (CheckStatus::NoAnalysis, 0)
            };
            WordCheck {
                status,
                analyses,
                limits: Vec::new(),
            }
        }
    }
    let packs = [LanguagePack {
        language: "tr".into(),
        source_id: "mock".into(),
        source_sha256: "ab".repeat(32),
        checker: &Holds,
    }];
    let texts = [TextInput {
        id: "t".into(),
        text: "\u{130}mko Irmo",
        styles: &[],
    }];
    let analysis = analyze_text(&TextRequest {
        profile: ProfileInput::Ldml {
            identity: "tr.ldml",
            xml: "<ldml/>",
        },
        packs: &packs,
        dictionaries: &[],
        texts: &texts,
        options: AnalyzeOptions {
            case_policy: CasePolicy::WrittenThenLower,
            ..AnalyzeOptions::default()
        },
    })
    .unwrap();
    for occurrence in &analysis.texts[0].occurrences {
        assert_eq!(
            occurrence.outcome,
            OccurrenceOutcome::Valid,
            "{occurrence:?}"
        );
    }
}
