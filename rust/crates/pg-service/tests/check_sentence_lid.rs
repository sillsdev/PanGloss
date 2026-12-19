//! Sentence-level language detection (`#916`), `text`/`spans` UTF-16 mode, optional `CheckRun.language`, and `documentLanguage`.

use std::sync::Arc;

use pg_analyzer::{DictionaryIdentity, DictionaryPack};
use pg_lexicon::{AddRequest, LexiconDocument};
use pg_parse::EngineConfig;
use pg_service::rich_trace::TraceMetadata;
use pg_service::{CallCtx, CancelToken, GrammarInput, GrammarSource, LoadReport, Request, Session};
use serde_json::{json, Value};

const TOY_XML: &str = include_str!("../../../tools/fixtures/supplied-lexicon-host-smoke.xml");
const EMPTY_AFF: &str = "SET UTF-8\n";

fn pack(language: &str, words: &[&str]) -> DictionaryPack {
    let mut dic = format!("{}\n", words.len());
    for w in words {
        dic.push_str(w);
        dic.push('\n');
    }
    DictionaryPack::new(
        DictionaryIdentity {
            language: language.into(),
            source_id: format!("synthetic/{language}"),
            source_sha256: "cd".repeat(32),
            version: "1".into(),
            licence: "CC0-1.0".into(),
        },
        EMPTY_AFF,
        &dic,
    )
    .expect("synthetic dictionary loads")
}

fn toy_session(vernacular: &[&str], dicts: Vec<DictionaryPack>) -> Session {
    let grammar = Arc::new(pg_grammar::load(TOY_XML).expect("toy grammar loads"));
    let session = Session::open(
        grammar,
        GrammarSource {
            semantic_hash: "ab".repeat(32),
            writing_system_digest: (!vernacular.is_empty()).then(|| "ab".repeat(32)),
        },
        EngineConfig::cli().with_work_cap(5_000_000),
        LoadReport {
            metadata: TraceMetadata {
                vernacular_writing_systems: vernacular.iter().map(|s| (*s).to_string()).collect(),
                exemplar_characters: vec![
                    "a".into(),
                    "i".into(),
                    "k".into(),
                    "l".into(),
                    "m".into(),
                    "n".into(),
                    "o".into(),
                    "p".into(),
                    "s".into(),
                    "t".into(),
                    "u".into(),
                ],
                ..TraceMetadata::default()
            },
            ..LoadReport::default()
        },
    );
    if dicts.is_empty() {
        session
    } else {
        session.with_dictionaries(dicts).expect("dicts attach")
    }
}

fn multi_session(dicts: Vec<DictionaryPack>) -> Session {
    let g = |hex: &str, lang: &str| GrammarInput {
        grammar: Arc::new(pg_grammar::load(TOY_XML).expect("toy grammar loads")),
        source: GrammarSource {
            semantic_hash: hex.repeat(32),
            writing_system_digest: Some(hex.repeat(32)),
        },
        config: EngineConfig::cli().with_work_cap(5_000_000),
        report: LoadReport {
            metadata: TraceMetadata {
                vernacular_writing_systems: vec![lang.to_string()],
                ..TraceMetadata::default()
            },
            ..LoadReport::default()
        },
        language_override: None,
    };
    Session::open_multi(vec![g("aa", "ga"), g("bb", "gb")])
        .expect("multi session opens")
        .with_dictionaries(dicts)
        .expect("dicts attach")
}

fn ask(session: &Session, op: &str, fields: Value) -> Value {
    let mut line = fields;
    line["id"] = json!("s916");
    line["op"] = json!(op);
    let response = match Request::from_value(line) {
        Ok(request) => pg_service::handle(
            session,
            request,
            &CallCtx {
                cancel: &CancelToken::new(),
                marks: None,
            },
        ),
        Err(refused) => *refused,
    };
    serde_json::to_value(response).unwrap()
}

fn lexicon_doc_with(stems: &[&str]) -> LexiconDocument {
    let scratch = Session::open_hc_xml(TOY_XML, EngineConfig::cli()).unwrap();
    let lexicon = scratch.lexicon().unwrap();
    let sig = lexicon.catalog().signatures()[0].id.clone();
    for stem in stems {
        lexicon
            .add(AddRequest {
                stem: (*stem).into(),
                gloss: String::new(),
                signatures: vec![sig.clone()],
                expected_revision: None,
            })
            .unwrap();
    }
    lexicon.export_document()
}

#[test]
fn detect_languages_false_is_byte_identical_to_omitted() {
    let session = toy_session(&["qaa"], vec![pack("enx", &["alpha", "beta"])]);
    let omitted = ask(
        &session,
        "check",
        json!({
            "languages": ["qaa", "enx"],
            "checks": [{"word": "milu"}, {"word": "alpha"}]
        }),
    );
    let explicit_false = ask(
        &session,
        "check",
        json!({
            "languages": ["qaa", "enx"],
            "detectLanguages": false,
            "checks": [{"word": "milu"}, {"word": "alpha"}]
        }),
    );
    assert_eq!(
        serde_json::to_string(&omitted).unwrap(),
        serde_json::to_string(&explicit_false).unwrap()
    );
    assert!(omitted.get("sentences").is_none());
    assert!(omitted.get("documentLanguage").is_none());
    for res in omitted["results"].as_array().unwrap() {
        assert!(res.get("start").is_none());
        assert!(res.get("end").is_none());
        assert!(res.get("sentence").is_none());
    }
}

#[test]
fn text_mode_utf16_offsets_spans_explicit_mixed_and_refusals() {
    let session = toy_session(&["qaa"], vec![pack("enx", &["alpha", "beta", "gamma"])]);
    // "😀 milu alpha. ... Beta." -> 😀 is 2 UTF-16 code units; UAX #29 breaks before uppercase Beta.
    let text = "\u{1f600} milu alpha. ... Beta.";
    let milu_start = text.find("milu").unwrap();
    let milu_u16 = text[..milu_start].encode_utf16().count();
    let ans = ask(
        &session,
        "check",
        json!({
            "text": text,
            "languages": ["enx", "qaa"],
            "detectLanguages": true,
            "spans": [
                {"start": 0, "end": milu_u16, "explicit": false},
                {"start": milu_u16, "end": milu_u16 + 4, "languages": ["qaa"], "explicit": true},
                {"start": milu_u16 + 4, "end": text.encode_utf16().count(), "explicit": false}
            ]
        }),
    );
    assert_eq!(ans["type"], "result", "{ans}");
    let results = ans["results"].as_array().unwrap();
    assert_eq!(results.len(), 3, "{ans}");
    for r in results {
        assert!(r.get("text").is_none(), "results[] must omit text: {r}");
    }
    assert_eq!(results[0]["start"], milu_u16);
    assert_eq!(results[0]["end"], milu_u16 + 4);
    assert_eq!(results[0]["language"], "qaa");
    assert_eq!(results[0]["sentence"], 0);
    assert_eq!(results[1]["language"], "enx");
    assert_eq!(results[1]["sentence"], 0);
    // Pure punctuation sentence "..." must be skipped from sentences[].
    let sents = ans["sentences"].as_array().unwrap();
    assert_eq!(sents.len(), 2, "{ans}");
    assert_eq!(results[2]["sentence"], 1);
    assert_eq!(sents[0]["language"], "enx");
    assert_eq!(sents[0]["tieBreaker"], "accepted-words");
    assert_eq!(sents[0]["totalWords"], 1);
    assert_eq!(sents[1]["language"], "enx");
    assert_eq!(sents[1]["tieBreaker"], "accepted-words");

    // Adjacent distinct explicit spans crossing one word -> mixed without parsing.
    let mixed_text = "milu";
    let mixed = ask(
        &session,
        "check",
        json!({
            "text": mixed_text,
            "detectLanguages": true,
            "spans": [
                {"start": 0, "end": 2, "languages": ["qaa"], "explicit": true},
                {"start": 2, "end": 4, "languages": ["enx"], "explicit": true}
            ]
        }),
    );
    assert_eq!(mixed["results"][0]["status"], "mixed", "{mixed}");

    // Span with mixed: true -> mixed without parsing.
    let flagged = ask(
        &session,
        "check",
        json!({
            "text": "milu",
            "spans": [{"start": 0, "end": 4, "mixed": true}]
        }),
    );
    assert_eq!(flagged["results"][0]["status"], "mixed", "{flagged}");

    // Hyphen join vs end.
    let end_mode = ask(&session, "check", json!({"text": "alpha-beta"}));
    assert_eq!(end_mode["results"].as_array().unwrap().len(), 2);
    let join_mode = ask(
        &session,
        "check",
        json!({"text": "alpha-beta", "hyphens": "join"}),
    );
    assert_eq!(join_mode["results"].as_array().unwrap().len(), 1);

    // Refusals: text + non-empty checks, spans/hyphens without text.
    let both = ask(
        &session,
        "check",
        json!({"text": "milu", "checks": [{"word": "milu"}]}),
    );
    assert_eq!(both["type"], "error");
    assert_eq!(both["code"], "bad_request");

    let spans_no_text = ask(
        &session,
        "check",
        json!({"checks": [{"word": "milu"}], "spans": []}),
    );
    assert_eq!(spans_no_text["type"], "error");
    assert_eq!(spans_no_text["code"], "bad_request");

    let hyphens_no_text = ask(
        &session,
        "check",
        json!({"checks": [{"word": "milu"}], "hyphens": "join"}),
    );
    assert_eq!(hyphens_no_text["type"], "error");
    assert_eq!(hyphens_no_text["code"], "bad_request");
}

#[test]
fn check_run_optional_language_all_some_all_none_and_partial_refusal() {
    let session = toy_session(&["qaa"], vec![pack("enx", &["alpha", "beta", "gamma"])]);

    // All-Some single tag beats sentence detection; all-None participates in voting.
    let ans = ask(
        &session,
        "check",
        json!({
            "languages": ["qaa", "enx"],
            "detectLanguages": true,
            "checks": [
                {"runs": [{"text": "mi"}, {"text": "lu"}], "sentence": 0},
                {"word": "alpha", "sentence": 0},
                {"word": "beta", "sentence": 0},
                {"runs": [{"text": "mi", "language": "qaa"}, {"text": "lu", "language": "qaa"}], "sentence": 0},
                {"runs": [{"text": "mi", "language": "qaa"}, {"text": "lu", "language": "enx"}], "sentence": 0}
            ]
        }),
    );
    assert_eq!(ans["type"], "result", "{ans}");
    assert_eq!(ans["sentences"][0]["language"], "enx");
    assert_eq!(ans["sentences"][0]["totalWords"], 3);
    assert_eq!(ans["results"][0]["language"], "qaa");
    assert_eq!(ans["results"][3]["language"], "qaa");
    assert_eq!(ans["results"][4]["status"], "mixed");

    // Partial runs -> bad_request with reason: "partial_run_language".
    let partial = ask(
        &session,
        "check",
        json!({
            "languages": ["qaa", "enx"],
            "checks": [
                {"runs": [{"text": "mi", "language": "qaa"}, {"text": "lu"}]}
            ]
        }),
    );
    assert_eq!(partial["type"], "error", "{partial}");
    assert_eq!(partial["code"], "bad_request", "{partial}");
    assert_eq!(partial["reason"], "partial_run_language", "{partial}");

    // Empty / whitespace run language -> bad_request.
    for bad_lang in ["", "   "] {
        let refused = ask(
            &session,
            "check",
            json!({
                "checks": [{"runs": [{"text": "milu", "language": bad_lang}]}]
            }),
        );
        assert_eq!(refused["type"], "error", "{refused}");
        assert_eq!(refused["code"], "bad_request", "{refused}");
    }
}

#[test]
fn trigram_tie_breaker_and_live_supplied_roots_mutation() {
    // Sentence ties 1-1: `alpha` accepted by `enx`, `milu` accepted by `qaa`.
    let session = toy_session(
        &["qaa"],
        vec![pack("enx", &["alpha", "bravo", "zortx", "zortp"])],
    );
    // First tie: `zortxm` has strong trigrams in `enx` (`zortx`), none in `qaa`.
    let first = ask(
        &session,
        "check",
        json!({
            "languages": ["qaa", "enx"],
            "detectLanguages": true,
            "checks": [
                {"word": "milu", "sentence": 0},
                {"word": "alpha", "sentence": 0},
                {"word": "zortxm", "sentence": 0}
            ]
        }),
    );
    assert_eq!(first["type"], "result", "{first}");
    assert_eq!(first["sentences"][0]["tieBreaker"], "trigram", "{first}");
    assert_eq!(first["sentences"][0]["language"], "enx", "{first}");

    // Add live SuppliedRoots to `qaa` after the first tie ran so OnceLock cannot freeze them.
    let doc = lexicon_doc_with(&["pulumu", "palumu", "polumu"]);
    let loaded = ask(&session, "lexicon", json!({"document": doc}));
    assert_eq!(loaded["type"], "result", "{loaded}");

    let second = ask(
        &session,
        "check",
        json!({
            "languages": ["enx", "qaa"],
            "detectLanguages": true,
            "checks": [
                {"word": "alpha", "sentence": 0},
                {"word": "kolo", "sentence": 0},
                {"word": "pulumuk", "sentence": 0}
            ]
        }),
    );
    assert_eq!(second["type"], "result", "{second}");
    assert_eq!(second["sentences"][0]["tieBreaker"], "trigram", "{second}");
    assert_eq!(second["sentences"][0]["language"], "qaa", "{second}");

    // Short tied sentence (< 4 chars) falls back to declared-order.
    let d1 = pack("dka", &["ab"]);
    let d2 = pack("dkb", &["ab"]);
    let equal_session = toy_session(&["qaa"], vec![d1, d2]);
    let declared = ask(
        &equal_session,
        "check",
        json!({
            "languages": ["dkb", "dka"],
            "detectLanguages": true,
            "checks": [
                {"word": "ab", "sentence": 0}
            ]
        }),
    );
    assert_eq!(declared["type"], "result", "{declared}");
    assert_eq!(
        declared["sentences"][0]["tieBreaker"], "declared-order",
        "{declared}"
    );
    assert_eq!(declared["sentences"][0]["language"], "dkb", "{declared}");
}

#[test]
fn assumed_uses_document_primary_when_90_percent_in_d_else_d0() {
    let session = toy_session(&["qaa"], vec![pack("dka", &["al"]), pack("dkb", &["be"])]);

    // 9 accepted in dkb, 0 in dka -> dkb is >= 90% and in D=["dka","dkb"], so assumed uses dkb (not dka!).
    let mut checks: Vec<Value> = (0..9)
        .map(|_| json!({"word": "be", "sentence": 0}))
        .collect();
    checks.push(json!({"word": "zzzzq", "sentence": 1}));
    let ans = ask(
        &session,
        "check",
        json!({
            "languages": ["dka", "dkb"],
            "detectLanguages": true,
            "checks": checks
        }),
    );
    assert_eq!(ans["type"], "result", "{ans}");
    assert_eq!(ans["sentences"][1]["assumed"], true, "{ans}");
    assert!(ans["sentences"][1].get("tieBreaker").is_none(), "{ans}");
    assert_eq!(ans["sentences"][1]["language"], "dkb", "{ans}");
    assert_eq!(ans["results"][9]["language"], "dkb", "{ans}");

    // 5 dka + 5 dkb -> 50/50 (not >= 90%), so assumed falls back to D[0] = "dka".
    let mut split: Vec<Value> = (0..5)
        .map(|_| json!({"word": "al", "sentence": 0}))
        .collect();
    split.extend((0..5).map(|_| json!({"word": "be", "sentence": 1})));
    split.push(json!({"word": "zzzzq", "sentence": 2}));
    let split_ans = ask(
        &session,
        "check",
        json!({
            "languages": ["dka", "dkb"],
            "detectLanguages": true,
            "checks": split
        }),
    );
    assert_eq!(split_ans["sentences"][2]["assumed"], true);
    assert_eq!(split_ans["sentences"][2]["language"], "dka");
    assert_eq!(split_ans["results"][10]["language"], "dka");

    // Primary >= 90% is `dkb`, NOT in assumed sentence's D=["dka","qaa"] -> falls back to D[0] = "dka".
    let mut outside: Vec<Value> = (0..9)
        .map(|_| json!({"word": "be", "sentence": 0, "languages": ["dkb"]}))
        .collect();
    outside.push(json!({"word": "zzzzq", "sentence": 1, "languages": ["dka", "qaa"]}));
    let out_ans = ask(
        &session,
        "check",
        json!({
            "detectLanguages": true,
            "checks": outside
        }),
    );
    assert_eq!(out_ans["sentences"][1]["assumed"], true);
    assert_eq!(out_ans["sentences"][1]["language"], "dka");
}

#[test]
fn document_language_exact_90_percent_boundary_and_chars() {
    let session = toy_session(
        &["qaa"],
        vec![pack("dka", &["e\u{0301}x"]), pack("dkb", &["be"])],
    );

    // 9/10 -> multilingual: false
    let mut c10: Vec<Value> = (0..9)
        .map(|_| json!({"word": "e\u{0301}x", "sentence": 0}))
        .collect();
    c10.push(json!({"word": "be", "sentence": 1}));
    c10.push(json!({"word": "zzzz", "sentence": 2}));
    let a10 = ask(
        &session,
        "check",
        json!({"languages": ["dka", "dkb"], "detectLanguages": true, "checks": c10}),
    );
    let doc10 = &a10["documentLanguage"];
    assert_eq!(doc10["primary"], "dka", "{a10}");
    assert_eq!(doc10["multilingual"], false, "{a10}");
    assert_eq!(doc10["acceptedWords"], 10, "{a10}");
    assert_eq!(doc10["complete"], true, "{a10}");
    assert_eq!(doc10["shares"][0]["words"], 9, "{a10}");
    // NFC "éx" has 2 word-forming grapheme clusters * 9 = 18.
    assert_eq!(doc10["shares"][0]["chars"], 18, "{a10}");
    assert_eq!(doc10["shares"][0]["share"], 0.9, "{a10}");

    // 89/100 -> multilingual: true
    let mut c100: Vec<Value> = (0..89)
        .map(|_| json!({"word": "e\u{0301}x", "sentence": 0}))
        .collect();
    c100.extend((0..11).map(|_| json!({"word": "be", "sentence": 1})));
    let a100 = ask(
        &session,
        "check",
        json!({"languages": ["dka", "dkb"], "detectLanguages": true, "checks": c100}),
    );
    let doc100 = &a100["documentLanguage"];
    assert_eq!(doc100["primary"], "dka", "{a100}");
    assert_eq!(doc100["multilingual"], true, "{a100}");
    assert_eq!(doc100["acceptedWords"], 100, "{a100}");
    assert_eq!(doc100["shares"][0]["share"], 0.89, "{a100}");
}

#[test]
fn shared_accepted_words_ignored_zero_votes_and_zero_extra_passes() {
    let session = toy_session(&["qaa"], vec![pack("dka", &["milu", "alpha"])]);
    // Ignore `alpha` in `dka` via wordLists.
    let wl = "format = \"pangloss-word-lists/v2\"\nlanguage = \"dka\"\naccepted = []\nignored = [\"alpha\"]\n";
    let loaded = ask(&session, "wordLists", json!({"document": wl}));
    assert_eq!(loaded["type"], "result", "{loaded}");

    let ans = ask(
        &session,
        "check",
        json!({
            "languages": ["qaa", "dka"],
            "detectLanguages": true,
            "checks": [
                {"word": "milu", "sentence": 0},
                {"word": "alpha", "sentence": 0}
            ]
        }),
    );
    assert_eq!(ans["type"], "result", "{ans}");
    // `milu` accepted by BOTH qaa and dka -> 1 vote each; `alpha` is ignored in dka -> 0 votes!
    let votes = ans["sentences"][0]["votes"].as_array().unwrap();
    assert_eq!(votes[0], json!({"language": "qaa", "acceptedWords": 1}));
    assert_eq!(votes[1], json!({"language": "dka", "acceptedWords": 1}));
    // Only 2 distinct grammar words (`milu`, `alpha`) were ever parsed/cached.
    assert_eq!(ans["wordforms"], 2, "{ans}");

    // Multi-grammar check in text mode with explicit spans.
    let multi = multi_session(vec![pack("dka", &["alpha"])]);
    let m_ans = ask(
        &multi,
        "check",
        json!({
            "text": "milu alpha.",
            "languages": ["ga", "gb", "dka"],
            "detectLanguages": true
        }),
    );
    assert_eq!(m_ans["type"], "result", "{m_ans}");
    assert_eq!(m_ans["sentences"][0]["votes"][0]["acceptedWords"], 1);
    assert_eq!(m_ans["sentences"][0]["votes"][1]["acceptedWords"], 1);
    assert_eq!(m_ans["sentences"][0]["votes"][2]["acceptedWords"], 1);
}

#[test]
fn review_fixes_mixed_span_partial_run_order_explicit_and_cancel() {
    // P2: multi-grammar `mixed: true` span succeeds without `request.languages`.
    let multi = multi_session(vec![pack("dka", &["alpha"])]);
    let mixed = ask(
        &multi,
        "check",
        json!({
            "text": "milu",
            "spans": [{"start": 0, "end": 4, "mixed": true}]
        }),
    );
    assert_eq!(mixed["type"], "result", "{mixed}");
    assert_eq!(mixed["results"][0]["status"], "mixed", "{mixed}");

    // P3 #1: multi-grammar partial run without `languages` returns `partial_run_language`.
    let partial = ask(
        &multi,
        "check",
        json!({
            "checks": [{"runs": [{"text": "mi", "language": "ga"}, {"text": "lu"}]}]
        }),
    );
    assert_eq!(partial["type"], "error", "{partial}");
    assert_eq!(partial["code"], "bad_request", "{partial}");
    assert_eq!(partial["reason"], "partial_run_language", "{partial}");

    // P3 #2: per-item `detectedLanguage` does not reorder `votes[]` or `declared-order` / `assumed` `D[0]`.
    let order_session = toy_session(&["qaa"], vec![pack("dka", &["ab"]), pack("dkb", &["ab"])]);
    let ordered = ask(
        &order_session,
        "check",
        json!({
            "languages": ["dkb", "dka"],
            "detectLanguages": true,
            "checks": [
                {"word": "ab", "sentence": 0, "detectedLanguage": "dka"}
            ]
        }),
    );
    assert_eq!(ordered["type"], "result", "{ordered}");
    assert_eq!(ordered["sentences"][0]["votes"][0]["language"], "dkb");
    assert_eq!(ordered["sentences"][0]["votes"][1]["language"], "dka");
    assert_eq!(ordered["sentences"][0]["tieBreaker"], "declared-order");
    assert_eq!(ordered["sentences"][0]["language"], "dkb");
    assert_eq!(ordered["results"][0]["language"], "dka");

    // P3 #3a: `CheckItem.explicit: true` in `checks[]` mode excludes from voting and never overrides.
    let exp_session = toy_session(&["qaa"], vec![pack("enx", &["alpha", "beta"])]);
    let exp_ans = ask(
        &exp_session,
        "check",
        json!({
            "languages": ["qaa", "enx"],
            "detectLanguages": true,
            "checks": [
                {"word": "milu", "sentence": 0, "explicit": true},
                {"word": "alpha", "sentence": 0},
                {"word": "beta", "sentence": 0}
            ]
        }),
    );
    assert_eq!(exp_ans["type"], "result", "{exp_ans}");
    assert_eq!(exp_ans["sentences"][0]["language"], "enx");
    assert_eq!(exp_ans["sentences"][0]["totalWords"], 2);
    assert_eq!(exp_ans["results"][0]["language"], "qaa");

    // P3 #3b: cancelled `detectLanguages: true` request emits `stopReason: "cancelled"`, `complete: false`, and does not mark skipped non-explicit sentence `explicit: true`.
    let token = CancelToken::new();
    token.cancel();
    let req = Request::from_value(json!({
        "id": "cx",
        "op": "check",
        "languages": ["qaa", "enx"],
        "detectLanguages": true,
        "checks": [
            {"word": "milu", "sentence": 0}
        ]
    }))
    .expect("valid request");
    let cancelled: Value = serde_json::to_value(pg_service::handle(
        &exp_session,
        req,
        &CallCtx {
            cancel: &token,
            marks: None,
        },
    ))
    .unwrap();
    assert_eq!(cancelled["type"], "result", "{cancelled}");
    assert_eq!(cancelled["stopReason"], "cancelled", "{cancelled}");
    assert_eq!(cancelled["results"][0]["status"], "skipped", "{cancelled}");
    assert_eq!(
        cancelled["documentLanguage"]["complete"], false,
        "{cancelled}"
    );
    assert!(
        cancelled["sentences"][0].get("explicit").is_none(),
        "cancelled non-explicit sentence must not be marked explicit: {cancelled}"
    );
}

#[test]
fn non_word_rules_preserve_policy_verdicts_in_detect_languages_mode() {
    let session = toy_session(&["qaa"], vec![pack("enx", &["alpha", "beta"])])
        .with_workspace_text_policy(
            "format = \"pangloss-text-policy/v1\"\n[non_word_rules]\nno_letter = true\n",
        )
        .expect("workspace text policy loads");

    let text_ans = ask(
        &session,
        "check",
        json!({
            "text": "alpha 12345 beta.",
            "languages": ["qaa", "enx"],
            "detectLanguages": true
        }),
    );
    assert_eq!(text_ans["type"], "result", "{text_ans}");
    assert_eq!(text_ans["results"][0]["status"], "accepted", "{text_ans}");
    assert_eq!(text_ans["results"][0]["language"], "enx", "{text_ans}");
    assert_eq!(text_ans["results"][1]["status"], "ignored", "{text_ans}");
    assert_eq!(text_ans["results"][1]["source"], "policy", "{text_ans}");
    assert_eq!(
        text_ans["results"][1]["ruleId"], "policy.no-letter",
        "{text_ans}"
    );
    assert_eq!(text_ans["results"][2]["status"], "accepted", "{text_ans}");
    assert_eq!(text_ans["sentences"][0]["language"], "enx", "{text_ans}");
    assert_eq!(text_ans["sentences"][0]["totalWords"], 3, "{text_ans}");
    assert_eq!(
        text_ans["sentences"][0]["votes"],
        json!([
            {"language": "qaa", "acceptedWords": 0},
            {"language": "enx", "acceptedWords": 2}
        ]),
        "{text_ans}"
    );

    // Explicit wordlist entry overrides `non_word_rules` and votes for its language.
    let wl_doc = pg_service::WordListsDocument::from_lists("enx", ["12345"], []).unwrap();
    let wl = ask(
        &session,
        "wordLists",
        json!({"document": wl_doc.to_file_text()}),
    );
    assert_eq!(wl["type"], "result", "{wl}");

    let checks_ans = ask(
        &session,
        "check",
        json!({
            "languages": ["qaa", "enx"],
            "detectLanguages": true,
            "checks": [
                {"word": "12345", "sentence": 0},
                {"word": "999", "sentence": 0}
            ]
        }),
    );
    assert_eq!(checks_ans["type"], "result", "{checks_ans}");
    assert_eq!(
        checks_ans["results"][0]["status"], "accepted",
        "{checks_ans}"
    );
    assert_eq!(checks_ans["results"][0]["language"], "enx", "{checks_ans}");
    assert_eq!(
        checks_ans["results"][0]["source"], "wordlist",
        "{checks_ans}"
    );
    assert_eq!(
        checks_ans["results"][1]["status"], "ignored",
        "{checks_ans}"
    );
    assert_eq!(checks_ans["results"][1]["source"], "policy", "{checks_ans}");
    assert_eq!(
        checks_ans["results"][1]["ruleId"], "policy.no-letter",
        "{checks_ans}"
    );
    assert_eq!(
        checks_ans["sentences"][0]["language"], "enx",
        "{checks_ans}"
    );
    assert_eq!(checks_ans["sentences"][0]["totalWords"], 2, "{checks_ans}");
    assert_eq!(
        checks_ans["sentences"][0]["votes"],
        json!([
            {"language": "qaa", "acceptedWords": 0},
            {"language": "enx", "acceptedWords": 1}
        ]),
        "{checks_ans}"
    );
}
