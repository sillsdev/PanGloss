use std::sync::Arc;

use pg_lexicon::{EntryAuthority, EntryId, LexicalDate, SuppliedEntry, ValidationState};
use pg_parse::EngineConfig;
use serde_json::{json, Value};

use super::*;
use crate::{CallCtx, CancelToken, GrammarSource, LoadReport, Request, Session};

const GRAMMAR: &str = include_str!("../../../pg-parse/tests/data/trace-family.xml");

fn stamp() -> WordStateProvenanceStamp {
    WordStateProvenanceStamp {
        pangloss_version: "0.59.0".to_string(),
        grammar_digest: "gram-abc".to_string(),
        stems_digest: "stems-xyz".to_string(),
    }
}

fn plain_row(word: &str, supplied: Option<&str>) -> WordStateParseRow {
    let morphs = match supplied {
        Some(id) => vec![WordStateMorph {
            supplied_entry: Some(id.to_string()),
            guessed_string: None,
        }],
        None => Vec::new(),
    };
    WordStateParseRow {
        word: word.to_string(),
        analyses: vec![WordStateReading { morphs }],
        ..Default::default()
    }
}

fn open_session() -> Session {
    let grammar = Arc::new(pg_grammar::load(GRAMMAR).expect("fixture grammar loads"));
    Session::open(
        grammar,
        GrammarSource {
            semantic_hash: "ab".repeat(32),
            writing_system_digest: None,
        },
        EngineConfig::cli().with_work_cap(5_000_000),
        LoadReport::default(),
    )
}

fn ask(session: &Session, payload: Value) -> Value {
    let response = match Request::from_value(payload) {
        Ok(req) => crate::handle(
            session,
            req,
            &CallCtx {
                cancel: &CancelToken::new(),
                marks: None,
            },
        ),
        Err(refused) => *refused,
    };
    serde_json::to_value(response).expect("response serializes")
}

#[test]
fn golden_worked_example_matches_expected_counts() {
    let fixture: Value =
        serde_json::from_str(include_str!("../../tests/data/word-states-golden.json"))
            .expect("golden fixture parses");
    let input = &fixture["input"];
    let words: Vec<WordCountInput> = serde_json::from_value(input["words"].clone()).unwrap();
    let judgements: WordStateJudgements =
        serde_json::from_value(input["judgements"].clone()).unwrap();
    let rows: Vec<WordStateParseRow> = serde_json::from_value(input["rows"].clone()).unwrap();
    let rows_prov: WordStateProvenanceStamp =
        serde_json::from_value(input["rowsProvenance"].clone()).unwrap();
    let expected_prov: WordStateProvenanceStamp =
        serde_json::from_value(input["expectedProvenance"].clone()).unwrap();

    let answer = classify_word_states(&WordStatesInput {
        words: &words,
        judgements: &judgements,
        rows: &rows,
        rows_provenance: &rows_prov,
        expected_provenance: &expected_prov,
    })
    .expect("golden classification succeeds");

    let expected = &fixture["expected"];
    let actual = serde_json::to_value(&answer).unwrap();
    assert_eq!(actual["schema"], expected["schema"]);
    assert_eq!(actual["schemaVersion"], expected["schemaVersion"]);
    assert_eq!(actual["states"], expected["states"]);
    assert_eq!(actual["validWords"], expected["validWords"]);
    assert_eq!(actual["allWords"], expected["allWords"]);
    assert_eq!(actual["coverage"], expected["coverage"]);
    assert_eq!(actual["setAsideByReason"], expected["setAsideByReason"]);
    assert_eq!(actual["setAsideThatParse"], expected["setAsideThatParse"]);
    assert_eq!(actual["staleJudgements"], expected["staleJudgements"]);
    assert_eq!(actual["corrections"], expected["corrections"]);
    assert_eq!(
        actual["unconfirmedDiacritics"],
        expected["unconfirmedDiacritics"]
    );
    assert_eq!(
        answer.provenance.pangloss_version,
        expected_prov.pangloss_version
    );
    assert_eq!(
        answer.provenance.grammar_digest,
        expected_prov.grammar_digest
    );
    assert_eq!(answer.provenance.stems_digest, expected_prov.stems_digest);
    assert_eq!(answer.provenance.inputs.words_sha256.len(), 64);
    assert_eq!(answer.provenance.inputs.stems_sha256.len(), 64);
    assert_eq!(answer.provenance.inputs.judgements_sha256.len(), 64);
}

#[test]
fn set_aside_that_parse_keeps_judgement_and_is_not_stale() {
    let words = vec![
        WordCountInput {
            word: "abc".into(),
            count: 3,
        },
        WordCountInput {
            word: "def".into(),
            count: 2,
        },
    ];
    let judgements = WordStateJudgements {
        set_aside: vec![
            SetAsideEntry {
                word: "abc".into(),
                reason: Some("abbreviation".into()),
            },
            SetAsideEntry {
                word: "def".into(),
                reason: None,
            },
        ],
        grammar_gaps: vec!["abc".into()],
        confirmed_diacritics: Vec::new(),
    };
    let rows = vec![plain_row("abc", None), plain_row("def", Some("pgl_def"))];
    let s = stamp();
    let ans = classify_word_states(&WordStatesInput {
        words: &words,
        judgements: &judgements,
        rows: &rows,
        rows_provenance: &s,
        expected_provenance: &s,
    })
    .unwrap();

    assert_eq!(
        ans.states.set_aside,
        StateCount {
            types: 2,
            tokens: 5
        }
    );
    assert_eq!(
        ans.valid_words,
        StateCount {
            types: 0,
            tokens: 0
        }
    );
    assert_eq!(ans.stale_judgements.total, 0);
    assert_eq!(
        ans.set_aside_by_reason["abbreviation"],
        StateCount {
            types: 1,
            tokens: 3
        }
    );
    assert_eq!(
        ans.set_aside_by_reason["unspecified"],
        StateCount {
            types: 1,
            tokens: 2
        }
    );
    assert_eq!(ans.set_aside_that_parse.len(), 2);
    assert_eq!(ans.set_aside_that_parse[0].kind, WordState::Parses);
    assert_eq!(ans.set_aside_that_parse[1].kind, WordState::NeedsStem);
}

#[test]
fn unfinished_stays_in_valid_total_as_failure_and_never_gap() {
    let words = vec![
        WordCountInput {
            word: "cap".into(),
            count: 2,
        },
        WordCountInput {
            word: "miss".into(),
            count: 3,
        },
        WordCountInput {
            word: "gap".into(),
            count: 1,
        },
    ];
    let judgements = WordStateJudgements {
        grammar_gaps: vec!["cap".into(), "miss".into(), "gap".into()],
        ..Default::default()
    };
    let rows = vec![
        WordStateParseRow {
            word: "cap".into(),
            capped: true,
            ..Default::default()
        },
        WordStateParseRow {
            word: "gap".into(),
            ..Default::default()
        },
    ];
    let s = stamp();
    let ans = classify_word_states(&WordStatesInput {
        words: &words,
        judgements: &judgements,
        rows: &rows,
        rows_provenance: &s,
        expected_provenance: &s,
    })
    .unwrap();

    assert_eq!(
        ans.states.unfinished,
        StateCount {
            types: 2,
            tokens: 5
        }
    );
    assert_eq!(
        ans.states.grammar_gap,
        StateCount {
            types: 1,
            tokens: 1
        }
    );
    assert_eq!(
        ans.valid_words,
        StateCount {
            types: 3,
            tokens: 6
        }
    );
    assert_eq!(ans.coverage.without_added_stems.types.covered, 0);
    assert_eq!(ans.coverage.without_added_stems.types.total, 3);
    assert_eq!(ans.stale_judgements.total, 0);
    let cap_entry = ans.words.iter().find(|w| w.word == "cap").unwrap();
    assert_eq!(cap_entry.unfinished_reason, Some(UnfinishedReason::Capped));
    let miss_entry = ans.words.iter().find(|w| w.word == "miss").unwrap();
    assert_eq!(
        miss_entry.unfinished_reason,
        Some(UnfinishedReason::NotParsed)
    );
}

#[test]
fn stale_gap_and_correction_rules_work_end_to_end() {
    let words = vec![
        WordCountInput {
            word: "Evler".into(),
            count: 4,
        },
        WordCountInput {
            word: "fоrm".into(),
            count: 2,
        },
        WordCountInput {
            word: "cafe".into(),
            count: 3,
        },
        WordCountInput {
            word: "sirk".into(),
            count: 1,
        },
        WordCountInput {
            word: "ok".into(),
            count: 5,
        },
    ];
    let judgements = WordStateJudgements {
        grammar_gaps: vec!["ok".into(), "Evler".into()],
        confirmed_diacritics: vec![
            ConfirmedDiacritic {
                word: "cafe".into(),
                target: "café".into(),
            },
            ConfirmedDiacritic {
                word: "ok".into(),
                target: "ók".into(),
            },
        ],
        ..Default::default()
    };
    let rows = vec![
        WordStateParseRow {
            word: "Evler".into(),
            correction: Some(WordStateCorrection {
                kind: WordStateCorrectionKind::Case,
                target: "evler".into(),
                uses_supplied_entry: false,
            }),
            ..Default::default()
        },
        WordStateParseRow {
            word: "fоrm".into(),
            correction: Some(WordStateCorrection {
                kind: WordStateCorrectionKind::Script,
                target: "form".into(),
                uses_supplied_entry: true,
            }),
            ..Default::default()
        },
        WordStateParseRow {
            word: "cafe".into(),
            correction: Some(WordStateCorrection {
                kind: WordStateCorrectionKind::Diacritic,
                target: "café".into(),
                uses_supplied_entry: true,
            }),
            ..Default::default()
        },
        WordStateParseRow {
            word: "sirk".into(),
            correction: Some(WordStateCorrection {
                kind: WordStateCorrectionKind::Diacritic,
                target: "sırk".into(),
                uses_supplied_entry: false,
            }),
            ..Default::default()
        },
        plain_row("ok", None),
    ];
    let s = stamp();
    let ans = classify_word_states(&WordStatesInput {
        words: &words,
        judgements: &judgements,
        rows: &rows,
        rows_provenance: &s,
        expected_provenance: &s,
    })
    .unwrap();

    assert_eq!(
        ans.states.parses,
        StateCount {
            types: 2,
            tokens: 9
        }
    );
    assert_eq!(
        ans.states.needs_stem,
        StateCount {
            types: 2,
            tokens: 5
        }
    );
    assert_eq!(
        ans.states.not_judged,
        StateCount {
            types: 1,
            tokens: 1
        }
    );
    assert_eq!(
        ans.corrections.case,
        StateCount {
            types: 1,
            tokens: 4
        }
    );
    assert_eq!(
        ans.corrections.script,
        StateCount {
            types: 1,
            tokens: 2
        }
    );
    assert_eq!(
        ans.corrections.diacritic,
        StateCount {
            types: 1,
            tokens: 3
        }
    );
    assert_eq!(ans.unconfirmed_diacritics.len(), 1);
    assert_eq!(ans.unconfirmed_diacritics[0].word, "sirk");
    assert_eq!(ans.stale_judgements.grammar_gaps, vec!["Evler", "ok"]);
    assert_eq!(ans.stale_judgements.diacritic_fixes.len(), 1);
    assert_eq!(ans.stale_judgements.diacritic_fixes[0].word, "ok");
    assert_eq!(ans.stale_judgements.total, 3);
}

#[test]
fn guessed_readings_never_count_as_parsed() {
    let words = vec![WordCountInput {
        word: "guessme".into(),
        count: 2,
    }];
    let rows = vec![WordStateParseRow {
        word: "guessme".into(),
        analyses: vec![WordStateReading {
            morphs: vec![WordStateMorph {
                supplied_entry: None,
                guessed_string: Some("guessme".into()),
            }],
        }],
        ..Default::default()
    }];
    let s = stamp();
    let ans = classify_word_states(&WordStatesInput {
        words: &words,
        judgements: &WordStateJudgements::default(),
        rows: &rows,
        rows_provenance: &s,
        expected_provenance: &s,
    })
    .unwrap();
    assert_eq!(ans.states.parses.types, 0);
    assert_eq!(
        ans.states.not_judged,
        StateCount {
            types: 1,
            tokens: 2
        }
    );
}

#[test]
fn provenance_mismatch_is_refused() {
    let session = open_session();
    let resp = ask(
        &session,
        json!({
            "id": "ws-bad",
            "op": "wordStates",
            "words": [{"word": "vem", "count": 1}],
            "rows": [{"word": "vem", "analyses": []}],
            "rowsProvenance": {
                "panglossVersion": "0.0.0",
                "grammarDigest": "wrong",
                "stemsDigest": "wrong"
            }
        }),
    );
    assert_eq!(resp["type"], "error", "{resp}");
    assert_eq!(resp["code"], "bad_request", "{resp}");
    assert_eq!(resp["reason"], "provenance_mismatch", "{resp}");
    let msg = resp["message"].as_str().unwrap();
    assert!(msg.contains("panglossVersion"), "{msg}");
    assert!(msg.contains("grammarDigest"), "{msg}");
    assert!(msg.contains("stemsDigest"), "{msg}");
}

#[test]
fn live_mode_ignores_accepted_and_ignored_word_lists() {
    let session = open_session();
    let doc = "format = \"pangloss-word-lists/v2\"\nlanguage = \"und\"\naccepted = [\"zzzz\"]\nignored = [\"yyyy\"]\n";
    let loaded = ask(
        &session,
        json!({"id": "wl", "op": "wordLists", "document": doc}),
    );
    assert_eq!(loaded["type"], "result", "{loaded}");

    let resp = ask(
        &session,
        json!({
            "id": "ws-live",
            "op": "wordStates",
            "words": [
                {"word": "vem", "count": 4},
                {"word": "zzzz", "count": 2},
                {"word": "yyyy", "count": 1}
            ]
        }),
    );
    assert_eq!(resp["type"], "result", "{resp}");
    let result = &resp;
    assert_eq!(result["states"]["parses"]["types"], 1, "{result}");
    assert_eq!(result["states"]["parses"]["tokens"], 4, "{result}");
    assert_eq!(result["states"]["notJudged"]["types"], 2, "{result}");
    assert_eq!(result["states"]["notJudged"]["tokens"], 3, "{result}");
    assert_eq!(
        result["coverage"]["withoutAddedStems"]["types"]["covered"],
        1
    );
    assert_eq!(result["coverage"]["withoutAddedStems"]["types"]["total"], 3);
}

#[test]
fn live_mode_distinguishes_grammar_and_supplied_stem_parses() {
    let session = open_session();
    let mut doc = session.lexicon().unwrap().export_document();
    doc.entries.clear();
    doc.signatures.clear();
    let sig_info = session
        .lexicon()
        .unwrap()
        .catalog()
        .signatures()
        .first()
        .expect("trace-family has a signature")
        .clone();
    let sig_id = sig_info.id.clone();
    doc.signatures.push(sig_info);
    let d = LexicalDate::parse("2026-01-01 00:00:00.000").unwrap();
    doc.entries.push(SuppliedEntry {
        id: EntryId::from_bytes(1u128.to_be_bytes()),
        stem: "sat".to_string(),
        gloss: String::new(),
        signatures: vec![sig_id],
        date_created: d.clone(),
        date_modified: d,
        authority: EntryAuthority::Supplied,
        state: ValidationState::Active,
    });
    let lex_resp = ask(
        &session,
        json!({"id": "lex", "op": "lexicon", "document": doc}),
    );
    assert_eq!(lex_resp["type"], "result", "{lex_resp}");

    let resp = ask(
        &session,
        json!({
            "id": "ws-supplied",
            "op": "wordStates",
            "words": [
                {"word": "vem", "count": 5},
                {"word": "sat", "count": 3},
                {"word": "zzzz", "count": 1}
            ]
        }),
    );
    assert_eq!(resp["type"], "result", "{resp}");
    let result = &resp;
    assert_eq!(result["states"]["parses"], json!({"types": 1, "tokens": 5}));
    assert_eq!(
        result["states"]["needsStem"],
        json!({"types": 1, "tokens": 3})
    );
    assert_eq!(
        result["states"]["notJudged"],
        json!({"types": 1, "tokens": 1})
    );
    assert_eq!(
        result["coverage"]["withoutAddedStems"],
        json!({"types": {"covered": 1, "total": 3}, "tokens": {"covered": 5, "total": 9}})
    );
    assert_eq!(
        result["coverage"]["withAddedStems"],
        json!({"types": {"covered": 2, "total": 3}, "tokens": {"covered": 8, "total": 9}})
    );
}

#[test]
fn live_mode_counts_case_correction_and_invalid_shape_unfinished() {
    let session = open_session();
    let resp = ask(
        &session,
        json!({
            "id": "ws-case",
            "op": "wordStates",
            "words": [
                {"word": "Vem", "count": 2},
                {"word": "999", "count": 1}
            ],
            "judgements": {
                "grammarGaps": ["999"]
            }
        }),
    );
    assert_eq!(resp["type"], "result", "{resp}");
    let result = &resp;
    assert_eq!(result["states"]["parses"], json!({"types": 1, "tokens": 2}));
    assert_eq!(
        result["corrections"]["case"],
        json!({"types": 1, "tokens": 2})
    );
    assert_eq!(
        result["states"]["unfinished"],
        json!({"types": 1, "tokens": 1})
    );
    assert_eq!(
        result["states"]["grammarGap"],
        json!({"types": 0, "tokens": 0})
    );
    let nine = result["words"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["word"] == "999")
        .unwrap();
    assert_eq!(nine["unfinishedReason"], "invalidShape");
}

#[test]
fn nfc_spellings_merge_while_case_stays_distinct_and_hashes_are_order_independent() {
    let nfd = "e\u{0301}".to_string();
    let nfc = "\u{00e9}".to_string();
    let s = stamp();
    let a = classify_word_states(&WordStatesInput {
        words: &[
            WordCountInput {
                word: nfd.clone(),
                count: 2,
            },
            WordCountInput {
                word: nfc.clone(),
                count: 3,
            },
            WordCountInput {
                word: "Evler".into(),
                count: 1,
            },
            WordCountInput {
                word: "evler".into(),
                count: 4,
            },
        ],
        judgements: &WordStateJudgements::default(),
        rows: &[plain_row(&nfc, None), plain_row("evler", None)],
        rows_provenance: &s,
        expected_provenance: &s,
    })
    .unwrap();
    let b = classify_word_states(&WordStatesInput {
        words: &[
            WordCountInput {
                word: "evler".into(),
                count: 4,
            },
            WordCountInput {
                word: nfc.clone(),
                count: 5,
            },
            WordCountInput {
                word: "Evler".into(),
                count: 1,
            },
        ],
        judgements: &WordStateJudgements::default(),
        rows: &[plain_row("evler", None), plain_row(&nfc, None)],
        rows_provenance: &s,
        expected_provenance: &s,
    })
    .unwrap();

    assert_eq!(
        a.all_words,
        StateCount {
            types: 3,
            tokens: 10
        }
    );
    assert_eq!(a.provenance.inputs, b.provenance.inputs);
}

#[test]
fn set_aside_and_unfinished_skip_diacritic_stale_and_unconfirmed() {
    let words = vec![
        WordCountInput {
            word: "aside-unconf".into(),
            count: 2,
        },
        WordCountInput {
            word: "aside-conf".into(),
            count: 3,
        },
        WordCountInput {
            word: "unfin".into(),
            count: 4,
        },
        WordCountInput {
            word: "stale-live".into(),
            count: 1,
        },
    ];
    let judgements = WordStateJudgements {
        set_aside: vec![
            SetAsideEntry {
                word: "aside-unconf".into(),
                reason: Some("foreign".into()),
            },
            SetAsideEntry {
                word: "aside-conf".into(),
                reason: Some("abbr".into()),
            },
        ],
        grammar_gaps: Vec::new(),
        confirmed_diacritics: vec![
            ConfirmedDiacritic {
                word: "aside-conf".into(),
                target: "aside-conf-other".into(),
            },
            ConfirmedDiacritic {
                word: "unfin".into(),
                target: "unfín".into(),
            },
            ConfirmedDiacritic {
                word: "stale-live".into(),
                target: "stalé-live".into(),
            },
        ],
    };
    let rows = vec![
        WordStateParseRow {
            word: "aside-unconf".into(),
            correction: Some(WordStateCorrection {
                kind: WordStateCorrectionKind::Diacritic,
                target: "aside-úncönf".into(),
                uses_supplied_entry: false,
            }),
            ..Default::default()
        },
        WordStateParseRow {
            word: "aside-conf".into(),
            ..Default::default()
        },
        WordStateParseRow {
            word: "unfin".into(),
            capped: true,
            ..Default::default()
        },
        plain_row("stale-live", None),
    ];
    let s = stamp();
    let ans = classify_word_states(&WordStatesInput {
        words: &words,
        judgements: &judgements,
        rows: &rows,
        rows_provenance: &s,
        expected_provenance: &s,
    })
    .unwrap();

    assert!(ans.unconfirmed_diacritics.is_empty());
    assert_eq!(ans.stale_judgements.diacritic_fixes.len(), 1);
    assert_eq!(ans.stale_judgements.diacritic_fixes[0].word, "stale-live");
    assert_eq!(ans.stale_judgements.total, 1);
}

#[test]
fn live_mode_detects_script_and_diacritic_fixes() {
    let xml = include_str!("../../tests/data/wrong-script.xml");
    let grammar = Arc::new(pg_grammar::load(xml).expect("wrong-script grammar loads"));
    let session = Session::open(
        grammar,
        GrammarSource {
            semantic_hash: "cd".repeat(32),
            writing_system_digest: None,
        },
        EngineConfig::cli().with_work_cap(5_000_000),
        LoadReport::default(),
    );

    let unconfirmed = ask(
        &session,
        json!({
            "id": "ws-fix-1",
            "op": "wordStates",
            "words": [
                {"word": "f\u{043e}m", "count": 2},
                {"word": "kem", "count": 3}
            ]
        }),
    );
    assert_eq!(unconfirmed["type"], "result", "{unconfirmed}");
    assert_eq!(
        unconfirmed["states"]["parses"],
        json!({"types": 1, "tokens": 2})
    );
    assert_eq!(
        unconfirmed["corrections"]["script"],
        json!({"types": 1, "tokens": 2})
    );
    assert_eq!(
        unconfirmed["states"]["notJudged"],
        json!({"types": 1, "tokens": 3})
    );
    assert_eq!(
        unconfirmed["unconfirmedDiacritics"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(unconfirmed["unconfirmedDiacritics"][0]["word"], "kem");
    assert_eq!(
        unconfirmed["unconfirmedDiacritics"][0]["target"],
        "k\u{00e9}m"
    );

    let confirmed = ask(
        &session,
        json!({
            "id": "ws-fix-2",
            "op": "wordStates",
            "words": [
                {"word": "f\u{043e}m", "count": 2},
                {"word": "kem", "count": 3}
            ],
            "judgements": {
                "confirmedDiacritics": [{"word": "kem", "target": "k\u{00e9}m"}]
            }
        }),
    );
    assert_eq!(confirmed["type"], "result", "{confirmed}");
    assert_eq!(
        confirmed["states"]["parses"],
        json!({"types": 2, "tokens": 5})
    );
    assert_eq!(
        confirmed["corrections"]["script"],
        json!({"types": 1, "tokens": 2})
    );
    assert_eq!(
        confirmed["corrections"]["diacritic"],
        json!({"types": 1, "tokens": 3})
    );
    assert_eq!(confirmed["staleJudgements"]["total"], 0);
    assert_eq!(
        confirmed["unconfirmedDiacritics"].as_array().unwrap().len(),
        0
    );
}

#[test]
fn expected_provenance_override_matches_or_refuses() {
    let session = open_session();
    let ok = ask(
        &session,
        json!({
            "id": "ws-exp-ok",
            "op": "wordStates",
            "words": [{"word": "vem", "count": 1}],
            "rows": [{"word": "vem", "analyses": []}],
            "rowsProvenance": {
                "panglossVersion": "0.55.0",
                "grammarDigest": "g1",
                "stemsDigest": "s1"
            },
            "expectedProvenance": {
                "panglossVersion": "0.55.0",
                "grammarDigest": "g1",
                "stemsDigest": "s1"
            }
        }),
    );
    assert_eq!(ok["type"], "result", "{ok}");
    assert_eq!(ok["provenance"]["panglossVersion"], "0.55.0");

    let bad = ask(
        &session,
        json!({
            "id": "ws-exp-bad",
            "op": "wordStates",
            "words": [{"word": "vem", "count": 1}],
            "rows": [{"word": "vem", "analyses": []}],
            "rowsProvenance": {
                "panglossVersion": "0.55.0",
                "grammarDigest": "g1",
                "stemsDigest": "s1"
            },
            "expectedProvenance": {
                "panglossVersion": "0.55.0",
                "grammarDigest": "g2",
                "stemsDigest": "s1"
            }
        }),
    );
    assert_eq!(bad["type"], "error", "{bad}");
    assert_eq!(bad["reason"], "provenance_mismatch", "{bad}");
}

#[test]
fn validate_refuses_invalid_request_combinations() {
    let session = open_session();
    let cases = [
        json!({"id": "v1", "op": "wordStates", "words": [{"word": "", "count": 1}]}),
        json!({"id": "v2", "op": "wordStates", "words": [{"word": "a", "count": 0}]}),
        json!({"id": "v3", "op": "wordStates", "words": [], "rows": []}),
        json!({
            "id": "v4",
            "op": "wordStates",
            "words": [],
            "rowsProvenance": {"panglossVersion": "1", "grammarDigest": "g", "stemsDigest": "s"}
        }),
        json!({
            "id": "v5",
            "op": "wordStates",
            "words": [],
            "expectedProvenance": {"panglossVersion": "1", "grammarDigest": "g", "stemsDigest": "s"}
        }),
        json!({
            "id": "v6",
            "op": "wordStates",
            "words": [],
            "judgements": {
                "setAside": [
                    {"word": "e\u{0301}", "reason": "a"},
                    {"word": "\u{00e9}", "reason": "b"}
                ]
            }
        }),
        json!({
            "id": "v7",
            "op": "wordStates",
            "words": [],
            "judgements": {"grammarGaps": [""]}
        }),
        json!({
            "id": "v8",
            "op": "wordStates",
            "words": [],
            "judgements": {"confirmedDiacritics": [{"word": "a", "target": ""}]}
        }),
        json!({
            "id": "v9",
            "op": "wordStates",
            "words": [],
            "rows": [],
            "rowsProvenance": {"panglossVersion": " ", "grammarDigest": "g", "stemsDigest": "s"}
        }),
    ];
    for case in cases {
        let resp = ask(&session, case.clone());
        assert_eq!(resp["type"], "error", "{case} -> {resp}");
        assert_eq!(resp["code"], "bad_request", "{case} -> {resp}");
    }
}

#[test]
fn saturating_add_handles_u64_max_counts_without_overflow() {
    let s = stamp();
    let ans = classify_word_states(&WordStatesInput {
        words: &[
            WordCountInput {
                word: "e\u{0301}".into(),
                count: u64::MAX,
            },
            WordCountInput {
                word: "\u{00e9}".into(),
                count: 5,
            },
            WordCountInput {
                word: "other".into(),
                count: 10,
            },
        ],
        judgements: &WordStateJudgements::default(),
        rows: &[plain_row("\u{00e9}", None), plain_row("other", None)],
        rows_provenance: &s,
        expected_provenance: &s,
    })
    .unwrap();
    assert_eq!(ans.states.parses.tokens, u64::MAX);
    assert_eq!(ans.valid_words.tokens, u64::MAX);
    assert_eq!(ans.all_words.tokens, u64::MAX);
}
