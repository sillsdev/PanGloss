//! Every parse row of the conformance fixtures comes back through `parse` and `generate`.

use std::collections::BTreeSet;
use std::sync::Arc;

use pg_grammar::model::Grammar;
use pg_parse::surface::is_match;
use pg_parse::EngineConfig;
use pg_rules::shape_feat::segment_with_features;
use pg_service::{CallCtx, CancelToken, GrammarSource, LoadReport, Session};
use serde_json::{json, Value};
use unicode_normalization::UnicodeNormalization;

/// The parse rows that do not come back, as `fixture<TAB>word<TAB>reason` lines under `#` comment lines.
const EXCEPTIONS: &str = "tests/data/analysis-round-trip-exceptions.txt";
const HEADER: &str = "# Affixes go on in reverse order (PanGloss #1692); other rows are another spelling, a repeated morpheme or a smaller cause.\n";

fn send(session: &Session, request: &Value) -> Value {
    let cancel = CancelToken::new();
    let response = pg_service::handle_line(
        session,
        &request.to_string(),
        &CallCtx {
            cancel: &cancel,
            marks: None,
        },
    );
    serde_json::to_value(response).expect("a response serializes")
}

fn nfd(word: &str) -> String {
    word.nfd().collect()
}

/// Whether the parser matches `word` against the shape of the `generated` spelling.
fn spells(grammar: &Grammar, generated: &str, word: &str) -> bool {
    let surface = grammar.strata.last().expect("a grammar has a stratum");
    let table = &grammar.char_tables[surface.table.0 as usize];
    nfd(generated) == nfd(word)
        || segment_with_features(grammar, table, generated)
            .is_ok_and(|shape| is_match(table, &shape, word))
}

/// Why `word` does not come back, or `None` when every analysis of it generates it.
fn lost(session: &Session, grammar: &Grammar, word: &str, analyses: &mut usize) -> Option<String> {
    let parsed = send(
        session,
        &json!({"id":"p","op":"parse","word":word,"verdict":true}),
    );
    let verdict = &parsed["verdict"];
    let structured = verdict["structured"]
        .as_array()
        .unwrap_or_else(|| panic!("{word}: {parsed}"));
    if structured.is_empty() {
        return Some("no-analysis".into());
    }
    let mut reason = None;
    for analysis in structured {
        *analyses += 1;
        let generated = send(
            session,
            &json!({"id":"g","op":"generate",
                "analysis":{"revision":verdict["revision"],"analysis":analysis}}),
        );
        let Some(words) = generated["words"].as_array() else {
            reason = Some(format!("refused-{}", generated["reason"]));
            continue;
        };
        if words
            .iter()
            .any(|w| w.as_str().is_some_and(|w| spells(grammar, w, word)))
        {
            continue;
        }
        reason = Some(if words.is_empty() {
            "generated-nothing".into()
        } else {
            "generated-other".into()
        });
    }
    reason
}

#[test]
fn every_parse_row_comes_back_through_generate() {
    let defects =
        pg_conformance_fixtures::suite_reference_defect_rows().expect("status.yaml reads");
    let known = std::fs::read_to_string(pg_conformance_fixtures::known_divergences_path())
        .expect("the known divergences read");
    let known = pg_conformance_fixtures::parse_pangloss_expectations(&known).expect("they parse");
    let mut rows = 0;
    let mut analyses = 0;
    let mut found = BTreeSet::new();
    for fixture in pg_conformance_fixtures::discover() {
        let yaml = fixture.load_words_yaml();
        if yaml.skip_in_generic_replay().is_some() {
            continue;
        }
        let grammar = Arc::new(fixture.load_grammar());
        let session = Session::open(
            grammar.clone(),
            GrammarSource {
                semantic_hash: "ab".repeat(32),
                writing_system_digest: None,
            },
            EngineConfig::native_abi(),
            LoadReport::default(),
        );
        let case = format!("{}/{}", fixture.category, fixture.name);
        for row in yaml.words.iter().filter(|row| !row.parses.is_empty()) {
            rows += 1;
            let Some(mut reason) = lost(&session, &grammar, &row.word, &mut analyses) else {
                continue;
            };
            if reason == "no-analysis" {
                // The row is the reference's answer; PanGloss does not owe it in these cases.
                if defects.iter().any(|d| d.case == case && d.word == row.word) {
                    reason = "no-analysis-reference-defect".into();
                } else if known.iter().any(|e| {
                    fixture
                        .label()
                        .ends_with(e.fixture.trim_start_matches("staging:"))
                        && e.word == row.word
                }) {
                    reason = "no-analysis-recorded-divergence".into();
                } else if !row.adapter_visible() {
                    reason = "no-analysis-guess-only".into();
                }
            }
            found.insert(format!(
                "{}\t{}\t{reason}",
                fixture.label(),
                row.word.escape_default()
            ));
        }
    }
    println!("rows {rows} analyses {analyses} exceptions {}", found.len());
    assert!(rows > 0);
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(EXCEPTIONS);
    if std::env::var_os("PANGLOSS_WRITE_ROUND_TRIP").is_some() {
        let rows: String = found.iter().map(|line| format!("{line}\n")).collect();
        let text = format!("{HEADER}{rows}");
        std::fs::write(&path, text).expect("the list writes");
    }
    let text = std::fs::read_to_string(&path).expect("the exception list reads");
    let listed: BTreeSet<String> = text
        .lines()
        .filter(|line| !line.starts_with('#'))
        .map(str::to_string)
        .collect();
    let joined: Vec<&String> = found.difference(&listed).collect();
    let left: Vec<&String> = listed.difference(&found).collect();
    assert!(
        joined.is_empty() && left.is_empty(),
        "rows that stopped coming back: {joined:#?}\nrows that now come back: {left:#?}"
    );
}
