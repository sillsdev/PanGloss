//! `segment` through `handle()`: the character modes, whole-text words, offset maps and refusals. Text is invented.

use pg_parse::EngineConfig;
use pg_service::rich_trace::TraceMetadata;
use pg_service::{CallCtx, CancelToken, GrammarSource, LoadReport, Request, Session};
use serde_json::{json, Value};

const GRAMMAR: &str = include_str!("../../pg-parse/tests/data/trace-family.xml");

fn with_session<T>(metadata: TraceMetadata, test: impl FnOnce(&Session) -> T) -> T {
    let grammar = std::sync::Arc::new(pg_grammar::load(GRAMMAR).expect("fixture grammar loads"));
    let session = Session::open(
        grammar,
        GrammarSource {
            semantic_hash: "ab".repeat(32),
            writing_system_digest: None,
        },
        EngineConfig::cli().with_work_cap(5_000_000),
        LoadReport {
            load_ms: 0,
            diagnostics: json!([]),
            timing: None,
            metadata,
        },
    );
    test(&session)
}

fn project(exemplars: &[&str]) -> TraceMetadata {
    TraceMetadata {
        vernacular_writing_systems: vec!["xqa".into(), "xqb".into()],
        analysis_writing_systems: vec!["en".into()],
        exemplar_characters: exemplars.iter().map(|s| s.to_string()).collect(),
        ..TraceMetadata::default()
    }
}

fn ask(session: &Session, request: Value) -> Value {
    let mut line = request;
    line["id"] = json!("s");
    line["op"] = json!("segment");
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

fn words(r: &Value) -> Vec<(u64, u64, String)> {
    r["words"]
        .as_array()
        .unwrap_or_else(|| panic!("no words: {r}"))
        .iter()
        .map(|w| {
            (
                w["start"].as_u64().unwrap(),
                w["end"].as_u64().unwrap(),
                w["text"].as_str().unwrap().to_string(),
            )
        })
        .collect()
}

fn sentences_utf16(r: &Value) -> Vec<(usize, usize)> {
    r["sentences"]
        .as_array()
        .unwrap_or_else(|| panic!("no sentences: {r}"))
        .iter()
        .map(|s| {
            (
                s["start"].as_u64().unwrap() as usize,
                s["end"].as_u64().unwrap() as usize,
            )
        })
        .collect()
}

fn slice_utf16(text: &str, start: usize, end: usize) -> String {
    let units: Vec<u16> = text.encode_utf16().collect();
    String::from_utf16(&units[start..end]).expect("sentence span must not split surrogate pairs")
}

fn sentence_texts(text: &str, r: &Value) -> Vec<String> {
    sentences_utf16(r)
        .into_iter()
        .map(|(s, e)| slice_utf16(text, s, e))
        .collect()
}

fn assert_sentence_invariants(r: &Value) {
    let sents = sentences_utf16(r);
    let ws = r["words"].as_array().expect("words array");
    let mut prev = 0usize;
    for (i, w) in ws.iter().enumerate() {
        let si = w["sentence"]
            .as_u64()
            .unwrap_or_else(|| panic!("word[{i}] missing sentence: {w}")) as usize;
        assert!(
            si < sents.len(),
            "word[{i}] sentence {si} out of range 0..{}",
            sents.len()
        );
        assert!(si >= prev, "word[{i}] sentence {si} decreased from {prev}");
        prev = si;
        let ws_start = w["start"].as_u64().unwrap() as usize;
        let ws_end = w["end"].as_u64().unwrap() as usize;
        let (ss, se) = sents[si];
        assert!(
            ss <= ws_start && ws_end <= se,
            "word[{i}] ({ws_start}..{ws_end}) outside sentence[{si}] ({ss}..{se}): {r}"
        );
    }
}

#[test]
fn the_profile_of_the_default_writing_system_makes_its_exemplar_characters_word_forming() {
    with_session(project(&["a", "ch", "'"]), |s| {
        let r = ask(
            s,
            json!({"mode":"isWordForming","chars":["a","'","-","7","\u{1d49c}","\u{301}"," "]}),
        );
        assert_eq!(r["type"], "result", "{r}");
        assert_eq!(r["lang"], "xqa");
        assert_eq!(
            r["results"],
            json!([true, true, false, true, true, true, false])
        );
        // The second vernacular writing system has no exemplars here: the Unicode set alone.
        let r = ask(
            s,
            json!({"mode":"isWordForming","lang":"XQB","chars":["a","'"]}),
        );
        assert_eq!(r["lang"], "xqb");
        assert_eq!(r["results"], json!([true, false]));
    });
}

#[test]
fn joins_words_is_the_adr_0026_set_and_nothing_else() {
    with_session(project(&[]), |s| {
        let r = ask(
            s,
            json!({"mode":"joinsWords","chars":["'","\u{2019}","\u{200d}","\u{200c}","-","a","\u{2010}"]}),
        );
        assert_eq!(
            r["results"],
            json!([true, true, true, true, false, false, false])
        );
    });
}

#[test]
fn words_join_an_apostrophe_between_letters_and_end_at_hyphens() {
    with_session(project(&[]), |s| {
        let r = ask(
            s,
            json!({"mode":"words","text":"don't well-known 'tis dogs'"}),
        );
        assert_eq!(
            words(&r),
            [
                (0, 5, "don't".to_string()),
                (6, 10, "well".to_string()),
                (11, 16, "known".to_string()),
                (18, 21, "tis".to_string()),
                (22, 26, "dogs".to_string()),
            ]
        );
        assert_eq!(r["words"][0]["lang"], "xqa");
    });
}

#[test]
fn a_profile_apostrophe_and_hyphen_are_letters() {
    with_session(project(&["'", "-"]), |s| {
        let r = ask(s, json!({"mode":"words","text":"'tis well-known"}));
        assert_eq!(
            words(&r),
            [
                (0, 4, "'tis".to_string()),
                (5, 15, "well-known".to_string())
            ]
        );
    });
}

#[test]
fn offsets_are_utf16_units_with_astral_characters_and_combining_marks() {
    with_session(project(&[]), |s| {
        // e + acute (2 units), a mathematical letter (2 units), x, an emoji (2 units, not a letter), y
        let r = ask(
            s,
            json!({"mode":"words","text":"e\u{301}\u{1d49c}x \u{1f600}y"}),
        );
        assert_eq!(
            words(&r),
            [
                (0, 5, "e\u{301}\u{1d49c}x".to_string()),
                (8, 9, "y".to_string())
            ]
        );
        // A combining mark after a space starts a word on its own mark, as a letter-less mark does for Motif.
        let r = ask(s, json!({"mode":"words","text":"a \u{301}b"}));
        assert_eq!(
            words(&r),
            [(0, 1, "a".to_string()), (2, 4, "\u{301}b".to_string())]
        );
    });
}

#[test]
fn spans_pick_the_text_and_the_writing_system() {
    with_session(project(&[]), |s| {
        let r = ask(
            s,
            json!({"mode":"words","text":"ab cd ef","spans":[{"start":0,"end":2,"lang":"en"},{"start":6,"end":8}]}),
        );
        assert_eq!(
            words(&r),
            [(0, 2, "ab".to_string()), (6, 8, "ef".to_string())]
        );
        assert_eq!(r["words"][0]["lang"], "en");
        assert_eq!(r["words"][1]["lang"], "xqa");
        // A span that cuts a word segments the cut text, and the cut cannot split an astral character.
        let r = ask(
            s,
            json!({"mode":"words","text":"abcd","spans":[{"start":1,"end":3}]}),
        );
        assert_eq!(words(&r), [(1, 3, "bc".to_string())]);
        let r = ask(
            s,
            json!({"mode":"words","text":"\u{1d49c}","spans":[{"start":0,"end":1}]}),
        );
        assert_eq!(r["code"], "bad_request", "{r}");
        assert!(r["message"].as_str().unwrap().contains("surrogate"), "{r}");
    });
}

#[test]
fn an_offset_map_returns_raw_ranges_for_escapes_and_skipped_syntax() {
    with_session(project(&[]), |s| {
        // The escape is decoded 2..3, raw 2..8; the entity is decoded 7..8, raw 12..17.
        let r = ask(
            s,
            json!({"mode":"words","text":"ab\u{e9} cd &ef","offsetMap":[[3,8],[7,12],[8,17]]}),
        );
        assert_eq!(
            words(&r),
            [
                (0, 8, "ab\u{e9}".to_string()),
                (9, 11, "cd".to_string()),
                (17, 19, "ef".to_string()),
            ]
        );
        // A map that starts after index 0 is the identity before its first checkpoint.
        let r = ask(
            s,
            json!({"mode":"words","text":"ab cd","offsetMap":[[3,13]]}),
        );
        assert_eq!(
            words(&r),
            [(0, 2, "ab".to_string()), (13, 15, "cd".to_string())]
        );
    });
}

#[test]
fn skipped_syntax_after_a_word_belongs_to_no_word() {
    with_session(project(&[]), |s| {
        // raw `foo<b> bar`: the tag is 3 skipped raw units before the space at decoded 3.
        let r = ask(
            s,
            json!({"mode":"words","text":"foo bar","offsetMap":[[3,6,3]]}),
        );
        assert_eq!(
            words(&r),
            [(0, 3, "foo".to_string()), (7, 10, "bar".to_string())]
        );
        // The same checkpoint without the third number is an escape ending the word.
        let r = ask(
            s,
            json!({"mode":"words","text":"foo bar","offsetMap":[[3,6]]}),
        );
        assert_eq!(words(&r)[0], (0, 6, "foo".to_string()));
        let r = ask(
            s,
            json!({"mode":"words","text":"foo","offsetMap":[[1,1,2]]}),
        );
        assert_eq!(r["code"], "bad_request", "{r}");
    });
}

#[test]
fn an_offset_map_with_a_non_bmp_character_counts_utf16_units_on_both_sides() {
    with_session(project(&[]), |s| {
        // decoded "\u{1f600}ab": the emoji is 2 units; raw is the JSON escape pair `😀` (12 units).
        let r = ask(
            s,
            json!({"mode":"words","text":"\u{1f600}ab","offsetMap":[[2,12]]}),
        );
        assert_eq!(words(&r), [(12, 14, "ab".to_string())]);
    });
}

#[test]
fn empty_and_whitespace_only_text_have_no_words() {
    with_session(project(&[]), |s| {
        for text in ["", "   ", "\n\t \u{200b}", "-- ' ''"] {
            let r = ask(s, json!({"mode":"words","text":text}));
            assert_eq!(r["type"], "result", "{r}");
            assert_eq!(r["words"], json!([]), "{text:?}");
        }
        let r = ask(s, json!({"mode":"words","text":"","offsetMap":[[0,5]]}));
        assert_eq!(r["words"], json!([]));
        let r = ask(s, json!({"mode":"isWordForming","chars":[]}));
        assert_eq!(r["results"], json!([]));
    });
}

#[test]
fn a_grammar_with_no_writing_systems_takes_any_tag_and_names_none() {
    with_session(TraceMetadata::default(), |s| {
        let r = ask(
            s,
            json!({"mode":"isWordForming","lang":"zzz","chars":["a"]}),
        );
        assert_eq!(r["results"], json!([true]));
        assert!(r.get("lang").is_none(), "{r}");
        let r = ask(s, json!({"mode":"words","text":"ab"}));
        assert!(r["words"][0].get("lang").is_none(), "{r}");
    });
}

#[test]
fn refusals_name_the_field_or_the_valid_choices() {
    with_session(project(&[]), |s| {
        let refused = |request: Value, needle: &str| {
            let r = ask(s, request.clone());
            assert_eq!(r["type"], "error", "{request}: {r}");
            assert_eq!(r["code"], "bad_request", "{r}");
            assert!(
                r["message"].as_str().unwrap().contains(needle),
                "{needle} in {r}"
            );
            r
        };
        let r = refused(
            json!({"mode":"isWordForming","lang":"fr","chars":["a"]}),
            "xqa, xqb, en",
        );
        assert_eq!(r["writingSystems"], json!(["xqa", "xqb", "en"]));
        refused(json!({"chars":["a"]}), "mode");
        refused(json!({"mode":"isWordForming"}), "needs \"chars\"");
        refused(
            json!({"mode":"isWordForming","chars":["ab"]}),
            "\"chars\"[0]",
        );
        refused(json!({"mode":"isWordForming","chars":[""]}), "\"chars\"[0]");
        refused(
            json!({"mode":"joinsWords","chars":["a"],"text":"x"}),
            "\"text\"",
        );
        refused(json!({"mode":"words"}), "needs \"text\"");
        refused(json!({"mode":"words","text":"a","lang":"xqa"}), "\"lang\"");
        refused(
            json!({"mode":"words","text":"a","chars":["a"]}),
            "\"chars\"",
        );
        refused(json!({"mode":"words","text":"a","extra":1}), "extra");
        refused(
            json!({"mode":"words","text":"ab","spans":[{"start":1,"end":1}]}),
            "\"spans\"[0]",
        );
        refused(
            json!({"mode":"words","text":"ab","spans":[{"start":0,"end":3}]}),
            "\"spans\"[0]",
        );
        refused(
            json!({"mode":"words","text":"abcd","spans":[{"start":0,"end":3},{"start":2,"end":4}]}),
            "\"spans\"[1]",
        );
        refused(
            json!({"mode":"words","text":"ab","spans":[{"start":0,"end":2,"lang":"fr"}]}),
            "fr",
        );
        refused(
            json!({"mode":"words","text":"ab","offsetMap":[[1,1],[1,2]]}),
            "\"offsetMap\"[1]",
        );
        refused(
            json!({"mode":"words","text":"ab","offsetMap":[[3,3]]}),
            "\"offsetMap\"[0]",
        );
        refused(
            json!({"mode":"isWordForming","chars":["a"],"offsetMap":[]}),
            "\"offsetMap\"",
        );
        refused(
            json!({"mode":"words","text":"a".repeat(1 << 20 | 1)}),
            "\"text\"",
        );
    });
}

#[test]
fn a_grammar_that_cannot_build_its_parser_fails_the_load_check_instead_of_the_first_parse() {
    let mut grammar = pg_grammar::load(GRAMMAR).expect("fixture grammar loads");
    let out_of_range = pg_grammar::model::MRuleId(u32::MAX);
    grammar.strata[0].mrules.push(out_of_range);
    let session = Session::open(
        std::sync::Arc::new(grammar),
        GrammarSource {
            semantic_hash: "ab".repeat(32),
            writing_system_digest: None,
        },
        EngineConfig::cli(),
        LoadReport::default(),
    );
    let error = session
        .check_loadable()
        .expect_err("the bad rule id is refused at load");
    assert!(error.contains("out of range"), "{error}");
}

#[test]
fn hyphens_join_only_when_asked_and_offsets_stay_in_the_original_text() {
    with_session(project(&[]), |s| {
        let text = "rata-rata a--b -a b- a-b-c \u{1d49c}-\u{1d49c} a\u{2013}b";
        // Absent and "end" are today's output.
        let absent = ask(s, json!({"mode":"words","text":text}));
        assert_eq!(
            absent,
            ask(s, json!({"mode":"words","text":text,"hyphens":"end"}))
        );
        assert_eq!(words(&absent)[0], (0, 4, "rata".to_string()));
        let r = ask(s, json!({"mode":"words","text":text,"hyphens":"join"}));
        assert_eq!(
            words(&r),
            [
                (0, 9, "rata-rata".to_string()),
                (10, 11, "a".to_string()),
                (13, 14, "b".to_string()),
                (16, 17, "a".to_string()),
                (18, 19, "b".to_string()),
                (21, 26, "a-b-c".to_string()),
                (27, 32, "\u{1d49c}-\u{1d49c}".to_string()),
                (33, 34, "a".to_string()),
                (35, 36, "b".to_string()),
            ]
        );
        // NFD text: the combining mark is a letter, so the hyphen sits between two word-forming characters.
        let r = ask(
            s,
            json!({"mode":"words","text":"e\u{301}-e\u{301}","hyphens":"join"}),
        );
        assert_eq!(words(&r), [(0, 5, "e\u{301}-e\u{301}".to_string())]);
    });
}

#[test]
fn hyphens_with_a_character_mode_or_an_unknown_value_are_refused() {
    with_session(project(&[]), |s| {
        for request in [
            json!({"mode":"joinsWords","chars":["-"],"hyphens":"join"}),
            json!({"mode":"words","text":"a-b","hyphens":"yes"}),
        ] {
            let r = ask(s, request);
            assert_eq!(r["type"], "error", "{r}");
            assert_eq!(r["code"], "bad_request", "{r}");
        }
    });
}

#[test]
fn sentences_default_off_and_false_omit_fields_identically() {
    with_session(project(&[]), |s| {
        let text = "Hello world. Next one!";
        let absent = ask(s, json!({"mode":"words","text":text}));
        let explicit_false = ask(s, json!({"mode":"words","text":text,"sentences":false}));
        assert_eq!(absent, explicit_false);
        assert!(absent.get("sentences").is_none(), "{absent}");
        for w in absent["words"].as_array().unwrap() {
            assert!(w.get("sentence").is_none(), "{w}");
        }
    });
}

#[test]
fn sentences_on_character_modes_or_wrong_type_are_refused() {
    with_session(project(&[]), |s| {
        for request in [
            json!({"mode":"isWordForming","chars":["a"],"sentences":true}),
            json!({"mode":"isWordForming","chars":["a"],"sentences":false}),
            json!({"mode":"joinsWords","chars":["'"],"sentences":true}),
            json!({"mode":"words","text":"a.","sentences":"yes"}),
        ] {
            let r = ask(s, request.clone());
            assert_eq!(r["type"], "error", "{request}: {r}");
            assert_eq!(r["code"], "bad_request", "{request}: {r}");
            assert!(
                r["message"].as_str().unwrap().contains("sentences"),
                "{request}: {r}"
            );
        }
    });
}

#[test]
fn sentences_split_on_terminal_punctuation_quotes_and_trailing_text() {
    with_session(project(&[]), |s| {
        let text = "\"Hello.\" Next! Wait?! 'Yes!' (Done.) Trailing";
        let r = ask(s, json!({"mode":"words","text":text,"sentences":true}));
        assert_eq!(r["type"], "result", "{r}");
        assert_sentence_invariants(&r);
        assert_eq!(
            sentence_texts(text, &r),
            [
                "\"Hello.\"",
                "Next!",
                "Wait?!",
                "'Yes!'",
                "(Done.)",
                "Trailing"
            ]
        );
        let word_sents: Vec<u64> = r["words"]
            .as_array()
            .unwrap()
            .iter()
            .map(|w| w["sentence"].as_u64().unwrap())
            .collect();
        assert_eq!(word_sents, [0, 1, 2, 3, 4, 5]);
    });
}

#[test]
fn sentences_follow_fieldworks_special_period_rules() {
    with_session(project(&[]), |s| {
        for (text, expected) in [
            ("Wait... really?", vec!["Wait... really?"]),
            ("Wait\u{2026} really?", vec!["Wait\u{2026} really?"]),
            ("Pi is 3.14 today.", vec!["Pi is 3.14 today."]),
            (
                "Arabic \u{0663}.\u{0661}\u{0664} end.",
                vec!["Arabic \u{0663}.\u{0661}\u{0664} end."],
            ),
            ("Wait.. really?", vec!["Wait..", "really?"]),
            ("Wait.... really?", vec!["Wait....", "really?"]),
            ("First.Second", vec!["First.", "Second"]),
        ] {
            let r = ask(s, json!({"mode":"words","text":text,"sentences":true}));
            assert_sentence_invariants(&r);
            assert_eq!(sentence_texts(text, &r), expected, "for {text:?}: {r}");
        }
        // FieldWorks ParagraphParserTests Paragraph 2 style: ellipsis does not break; trailing `! !` starts the next candidate.
        let fw_text = "alpha beta... \"gamma delta.\"! ! ! epsilon";
        let r = ask(s, json!({"mode":"words","text":fw_text,"sentences":true}));
        assert_sentence_invariants(&r);
        assert_eq!(
            sentence_texts(fw_text, &r),
            ["alpha beta... \"gamma delta.\"!", "! ! epsilon"]
        );
    });
}

#[test]
fn sentences_split_on_unicode_eos_and_section_sign() {
    with_session(project(&[]), |s| {
        for (text, expected) in [
            ("नमस्ते। कैसे हो?", vec!["नमस्ते।", "कैसे हो?"]),
            ("你好。世界！再见？", vec!["你好。", "世界！", "再见？"]),
            ("مرحبا؟ كيف حالك؟", vec!["مرحبا؟", "كيف حالك؟"]),
            ("one \u{00a7} two", vec!["one \u{00a7}", "two"]),
            ("a॥ b", vec!["a॥", "b"]),
        ] {
            let r = ask(s, json!({"mode":"words","text":text,"sentences":true}));
            assert_sentence_invariants(&r);
            assert_eq!(sentence_texts(text, &r), expected, "for {text:?}: {r}");
        }
    });
}

#[test]
fn sentences_split_on_newlines_blank_lines_and_line_separators() {
    with_session(project(&[]), |s| {
        let text = "one\ntwo\r\nthree\n\nfour\u{2028}five\u{2029}six";
        let r = ask(s, json!({"mode":"words","text":text,"sentences":true}));
        assert_sentence_invariants(&r);
        assert_eq!(
            sentence_texts(text, &r),
            ["one", "two", "three", "four", "five", "six"]
        );
    });
}

#[test]
fn empty_whitespace_and_punctuation_only_text_emit_no_sentences() {
    with_session(project(&[]), |s| {
        for text in ["", "   ", "\n\t \u{200b}", "...", "!?", "§"] {
            let r = ask(s, json!({"mode":"words","text":text,"sentences":true}));
            assert_eq!(r["type"], "result", "{r}");
            assert_eq!(r["words"], json!([]), "{text:?}");
            assert_eq!(r["sentences"], json!([]), "{text:?}");
        }
    });
}

#[test]
fn host_spans_are_hard_sentence_boundaries() {
    with_session(project(&[]), |s| {
        let text = "one two ... three four";
        let r = ask(
            s,
            json!({
                "mode": "words",
                "text": text,
                "sentences": true,
                "spans": [
                    {"start": 0, "end": 3},
                    {"start": 4, "end": 7},
                    {"start": 8, "end": 11},
                    {"start": 12, "end": 22}
                ]
            }),
        );
        assert_sentence_invariants(&r);
        assert_eq!(sentence_texts(text, &r), ["one", "two", "three four"]);
        let word_sents: Vec<u64> = r["words"]
            .as_array()
            .unwrap()
            .iter()
            .map(|w| w["sentence"].as_u64().unwrap())
            .collect();
        assert_eq!(word_sents, [0, 1, 2, 2]);
    });
}

#[test]
fn sentences_preserve_utf16_astral_offsets_and_offset_maps() {
    with_session(project(&[]), |s| {
        let text = "\u{1d49c}. \u{1f600}e\u{301}!";
        let r = ask(s, json!({"mode":"words","text":text,"sentences":true}));
        assert_sentence_invariants(&r);
        assert_eq!(
            sentence_texts(text, &r),
            ["\u{1d49c}.", "\u{1f600}e\u{301}!"]
        );
        assert_eq!(sentences_utf16(&r), [(0, 3), (4, 9)]);

        // raw `foo.<b> bar`
        let r = ask(
            s,
            json!({"mode":"words","text":"foo. bar","offsetMap":[[4,7,3]],"sentences":true}),
        );
        assert_sentence_invariants(&r);
        assert_eq!(sentences_utf16(&r), [(0, 4), (8, 11)]);
        assert_eq!(
            words(&r),
            [(0, 3, "foo".to_string()), (8, 11, "bar".to_string())]
        );
    });
}

#[test]
fn sentences_treat_only_nd_digits_as_decimals_and_split_numbered_items() {
    with_session(project(&[]), |s| {
        for (text, expected) in [
            ("Item \u{2460}.\u{2461}", vec!["Item \u{2460}.", "\u{2461}"]),
            ("Part \u{2163}.\u{2164}", vec!["Part \u{2163}.", "\u{2164}"]),
            ("Pi is 3.14 today.", vec!["Pi is 3.14 today."]),
            (
                "Arabic \u{0663}.\u{0661}\u{0664} end.",
                vec!["Arabic \u{0663}.\u{0661}\u{0664} end."],
            ),
            ("1. This is a sentence.", vec!["1.", "This is a sentence."]),
        ] {
            let r = ask(s, json!({"mode":"words","text":text,"sentences":true}));
            assert_sentence_invariants(&r);
            assert_eq!(sentence_texts(text, &r), expected, "for {text:?}: {r}");
        }
    });
}

#[test]
fn sentences_respect_text_policy_urls_and_custom_joiners_with_periods() {
    with_session(project(&[]), |s| {
        let policy = "format = \"pangloss-text-policy/v1\"\n[non_word_rules]\nurls = true\n[segmentation]\njoiners = [\".\"]\n";
        let set = pg_service::handle(
            s,
            Request::from_value(json!({
                "id": "p",
                "op": "textPolicy",
                "mode": "set",
                "document": policy
            }))
            .unwrap(),
            &CallCtx {
                cancel: &CancelToken::new(),
                marks: None,
            },
        );
        assert_eq!(serde_json::to_value(set).unwrap()["type"], "result");

        let text = "See https://example.com/a.b now. Also a.b stays. Next!";
        let r = ask(s, json!({"mode":"words","text":text,"sentences":true}));
        assert_sentence_invariants(&r);
        assert_eq!(
            sentence_texts(text, &r),
            [
                "See https://example.com/a.b now.",
                "Also a.b stays.",
                "Next!"
            ]
        );
    });
}

#[test]
fn sentences_work_with_hyphens_join_and_spans_plus_offset_map() {
    with_session(project(&[]), |s| {
        let text = "rata-rata. a-b-c!";
        let r = ask(
            s,
            json!({"mode":"words","text":text,"hyphens":"join","sentences":true}),
        );
        assert_sentence_invariants(&r);
        assert_eq!(sentence_texts(text, &r), ["rata-rata.", "a-b-c!"]);
        assert_eq!(
            words(&r),
            [
                (0, 9, "rata-rata".to_string()),
                (11, 16, "a-b-c".to_string())
            ]
        );

        // raw `foo.<b> bar<b> baz` with two host spans covering decoded `foo.` and `bar baz`
        let text = "foo. bar baz";
        let r = ask(
            s,
            json!({
                "mode": "words",
                "text": text,
                "sentences": true,
                "spans": [{"start": 0, "end": 4}, {"start": 5, "end": 12}],
                "offsetMap": [[4, 7, 3], [8, 14, 3]]
            }),
        );
        assert_sentence_invariants(&r);
        assert_eq!(sentences_utf16(&r), [(0, 4), (8, 18)]);
        assert_eq!(
            words(&r),
            [
                (0, 3, "foo".to_string()),
                (8, 11, "bar".to_string()),
                (15, 18, "baz".to_string())
            ]
        );
        let word_sents: Vec<u64> = r["words"]
            .as_array()
            .unwrap()
            .iter()
            .map(|w| w["sentence"].as_u64().unwrap())
            .collect();
        assert_eq!(word_sents, [0, 1, 1]);
    });
}
