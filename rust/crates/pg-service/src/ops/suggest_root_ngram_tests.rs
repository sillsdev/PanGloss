use pg_parse::EngineConfig;
use serde_json::{json, Value};

use super::*;
use crate::ops::suggest_screen::ScreenState;
use crate::{CallCtx, CancelToken, Request, Session};

fn ask(session: &Session, fields: Value) -> Value {
    ask_with_cancel(session, fields, &CancelToken::new())
}

fn ask_with_cancel(session: &Session, fields: Value, cancel: &CancelToken) -> Value {
    let mut line = fields;
    line["id"] = json!("rn");
    line["op"] = json!("suggest");
    let response = crate::handle(
        session,
        Request::from_value(line).expect("request parses"),
        &CallCtx {
            cancel,
            marks: None,
        },
    );
    serde_json::to_value(response).expect("response serializes")
}

fn suggested_words(answer: &Value) -> Vec<String> {
    answer["results"][0]["suggestions"]
        .as_array()
        .expect("suggestions array")
        .iter()
        .map(|s| s["word"].as_str().expect("word string").to_string())
        .collect()
}

fn xml_too_costly_inflected(roots: &[&str], subrule_count: usize) -> String {
    let mut seg_set = std::collections::BTreeSet::new();
    for root in roots {
        for ch in root.chars() {
            seg_set.insert(ch);
        }
    }
    for ch in "abdefghijklmnoprstuvwxz".chars() {
        seg_set.insert(ch);
    }
    let segs: String = seg_set
        .iter()
        .map(|ch| {
            format!(
                r#"<SegmentDefinition id="s_{ch}"><Representations><Representation>{ch}</Representation></Representations></SegmentDefinition>"#
            )
        })
        .collect();
    let entries: String = roots
        .iter()
        .enumerate()
        .map(|(i, root)| {
            format!(
                r#"<LexicalEntry id="le{i}" partOfSpeech="posN"><Allomorphs><Allomorph id="al{i}"><PhoneticShape>{root}</PhoneticShape></Allomorph></Allomorphs><MorphemeId>M{i}</MorphemeId><Gloss>{root}</Gloss></LexicalEntry>"#
            )
        })
        .collect();
    let subrule = r#"<PhonologicalSubrule><PhoneticOutput><PhoneticSequence><Segment segment="s_z" /></PhoneticSequence></PhoneticOutput></PhonologicalSubrule>"#;
    format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<!DOCTYPE HermitCrabInput SYSTEM "HermitCrabInput.dtd">
<HermitCrabInput><Language><Name>RootNgramInflected</Name>
<PartsOfSpeech><PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech></PartsOfSpeech>
<CharacterDefinitionTable id="tbl"><Name>Main</Name><SegmentDefinitions>
{segs}
</SegmentDefinitions></CharacterDefinitionTable>
<NaturalClasses><FeatureNaturalClass id="ncAny"><Name>Any</Name></FeatureNaturalClass></NaturalClasses>
<PhonologicalRuleDefinitions>
<PhonologicalRule id="pr_heavy"><Name>heavy</Name>
<PhoneticInput><PhoneticSequence><Segment segment="s_z" /></PhoneticSequence></PhoneticInput>
<PhonologicalSubrules>{subrules}</PhonologicalSubrules>
</PhonologicalRule>
</PhonologicalRuleDefinitions>
<Strata><Stratum characterDefinitionTable="tbl" phonologicalRules="pr_heavy" morphologicalRuleOrder="unordered" morphologicalRules="mr_pre mr_suf" isActive="yes"><Name>Main</Name>
<MorphologicalRuleDefinitions>
<MorphologicalRule id="mr_pre" requiredPartsOfSpeech="posN" outputPartOfSpeech="posN" multipleApplication="1"><Name>wa-</Name>
<MorphologicalSubrules><MorphologicalSubrule id="ms_pre">
<MorphologicalInput><PhoneticSequence id="in_pre"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
<MorphologicalOutput><InsertSegments><PhoneticShape>wa</PhoneticShape></InsertSegments><CopyFromInput index="in_pre" /></MorphologicalOutput>
</MorphologicalSubrule></MorphologicalSubrules>
<MorphemeId>M_PRE</MorphemeId>
</MorphologicalRule>
<MorphologicalRule id="mr_suf" requiredPartsOfSpeech="posN" outputPartOfSpeech="posN" multipleApplication="1"><Name>-ni</Name>
<MorphologicalSubrules><MorphologicalSubrule id="ms_suf">
<MorphologicalInput><PhoneticSequence id="in_suf"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
<MorphologicalOutput><CopyFromInput index="in_suf" /><InsertSegments><PhoneticShape>ni</PhoneticShape></InsertSegments></MorphologicalOutput>
</MorphologicalSubrule></MorphologicalSubrules>
<MorphemeId>M_SUF</MorphemeId>
</MorphologicalRule>
</MorphologicalRuleDefinitions>
<LexicalEntries>{entries}</LexicalEntries>
</Stratum></Strata></Language></HermitCrabInput>"#,
        subrules = subrule.repeat(subrule_count)
    )
}

fn open_too_costly(roots: &[&str]) -> Session {
    let xml = xml_too_costly_inflected(roots, 65);
    let session = Session::open_hc_xml(&xml, EngineConfig::cli().with_guess(Some(false)))
        .expect("too-costly fixture opens");
    session
        .screen_of(0, &pg_cascade::Interrupt::never())
        .expect("screen builds");
    assert_eq!(
        crate::ops::suggest_screen::screen_state_of(&session, 0),
        ScreenState::TooCostly
    );
    session
}

#[test]
fn osa_distance_le_matches_dictionary_distance_and_respects_cap() {
    let mut rows = [Vec::new(), Vec::new(), Vec::new()];
    let pairs = [
        ("", "", 0),
        ("", "ab", 2),
        ("ab", "", 2),
        ("kitabu", "kitabu", 0),
        ("kitabu", "kixabu", 1),
        ("kitabu", "kiatbu", 1),
        ("kitabu", "kixapu", 2),
        ("kitabu", "ktbu", 2),
        ("kitabu", "kxxapx", 3),
        ("kema", "koxa", 2),
    ];
    for (a, b, expected) in pairs {
        let ca: Vec<char> = a.chars().collect();
        let cb: Vec<char> = b.chars().collect();
        assert_eq!(
            osa_distance_le(&ca, &cb, 2, &mut rows),
            (expected <= 2).then_some(expected),
            "{a} vs {b}"
        );
        assert_eq!(
            osa_distance_le(&ca, &cb, 1, &mut rows),
            (expected <= 1).then_some(expected),
            "{a} vs {b}"
        );
    }
}

#[test]
fn base_and_spans_preserves_combining_marks_in_byte_offsets() {
    let nfd: String = "we\u{0301}xabu".nfd().collect();
    let (base, spans) = base_and_spans(&nfd);
    assert_eq!(base, vec!['w', 'e', 'x', 'a', 'b', 'u']);
    assert_eq!(&nfd[spans[0].0..spans[0].1], "w");
    assert_eq!(&nfd[spans[1].0..spans[1].1], "e\u{0301}");
    assert_eq!(&nfd[..spans[2].0], "we\u{0301}");
    assert_eq!(&nfd[spans[4].1..], "u");
}

#[test]
fn index_is_cached_once_per_slot_and_excludes_patterns_and_non_roots() {
    let session = open_too_costly(&["kitabu", "samaki", "baraka"]);
    let first = index_of(&session, 0);
    let second = index_of(&session, 0);
    assert!(std::ptr::eq(first, second), "index must be cached per slot");
    assert_eq!(first.root_count(), 3);
    assert!(first.contains_root("kitabu"));
    assert!(first.contains_root("samaki"));
    assert!(first.contains_root("baraka"));
    assert_eq!(first.prefixes.len(), 1);
    assert_eq!(first.prefixes[0].nfd, "wa");
    assert_eq!(first.suffixes.len(), 1);
    assert_eq!(first.suffixes[0].nfd, "ni");

    // Mutate a cloned grammar to mark one entry as a prefix morph and one allomorph as a pattern.
    let mut grammar: pg_grammar::model::Grammar =
        serde_json::from_value(serde_json::to_value(session.grammar_of(0)).unwrap()).unwrap();
    grammar.entries[0].lexeme_morph_type = Some(pg_snapshot::morphology::MorphType::Prefix);
    grammar.entries[1].allomorphs[0].is_pattern = true;
    let built = RootNgramIndex::build(&grammar);
    assert_eq!(built.root_count(), 1);
    assert!(!built.contains_root("kitabu"));
    assert!(!built.contains_root("samaki"));
    assert!(built.contains_root("baraka"));
}

#[test]
fn too_costly_grammar_recovers_d2_bare_and_inflected_words_verified_by_hc() {
    let session = open_too_costly(&["kitabu", "samaki", "baraka", "kalemu"]);

    // Sanity: bare root and inflected word parse cleanly.
    let cancel = CancelToken::new();
    let bounds = crate::bounds::Bounds::unbounded(&cancel);
    assert_eq!(
        session.check_word_bounded_of(0, "kitabu", &bounds).status,
        crate::verdict::Status::Accepted
    );
    assert_eq!(
        session
            .check_word_bounded_of(0, "wakitabuni", &bounds)
            .status,
        crate::verdict::Status::Accepted
    );

    // d=2 bare root typo.
    let bare = ask(&session, json!({"word": "kixapu", "maxEdits": 2}));
    assert_eq!(bare["screen"], "tooCostly", "{bare}");
    assert_eq!(bare["maxEditsApplied"], 1, "{bare}");
    assert_eq!(bare["results"][0]["status"], "suggestions", "{bare}");
    let bare_words = suggested_words(&bare);
    assert!(bare_words.iter().any(|w| w == "kitabu"), "{bare}");
    let hit = bare["results"][0]["suggestions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["word"] == "kitabu")
        .unwrap();
    assert_eq!(hit["edits"], 2, "{hit}");

    // d=2 typo inside the root of an inflected word.
    let inflected = ask(&session, json!({"word": "wakixapuni", "maxEdits": 2}));
    assert_eq!(inflected["screen"], "tooCostly", "{inflected}");
    assert!(
        suggested_words(&inflected)
            .iter()
            .any(|w| w == "wakitabuni"),
        "{inflected}"
    );

    // d=2 split typo: 1 edit in prefix + 1 edit in root, recovered via affix-margin re-attachment.
    let split = ask(&session, json!({"word": "xakixabuni", "maxEdits": 2}));
    assert_eq!(split["screen"], "tooCostly", "{split}");
    assert!(
        suggested_words(&split).iter().any(|w| w == "wakitabuni"),
        "{split}"
    );

    // d=2 stray prefix character + 1 edit in root.
    let stray = ask(&session, json!({"word": "xkixabu", "maxEdits": 2}));
    assert_eq!(stray["screen"], "tooCostly", "{stray}");
    assert!(
        suggested_words(&stray).iter().any(|w| w == "kitabu"),
        "{stray}"
    );

    // Every emitted suggestion across all queries must verify as Accepted through HermitCrab.
    for resp in [&bare, &inflected, &split, &stray] {
        for word in suggested_words(resp) {
            assert_eq!(
                session.check_word_bounded_of(0, &word, &bounds).status,
                crate::verdict::Status::Accepted,
                "unverified suggestion returned: {word}"
            );
        }
    }

    // maxEdits: 1 must NOT trigger the d=2 fallback.
    let ed1 = ask(&session, json!({"word": "kixapu", "maxEdits": 1}));
    assert_eq!(ed1["results"][0]["status"], "none", "{ed1}");
    assert!(suggested_words(&ed1).is_empty(), "{ed1}");

    // d=3 typo must NOT be emitted when maxEdits is 2.
    let d3 = ask(&session, json!({"word": "kxxapx", "maxEdits": 2}));
    assert!(!suggested_words(&d3).iter().any(|w| w == "kitabu"), "{d3}");
}

#[test]
fn large_too_costly_grammar_recovers_d2_via_ngram_ranking() {
    let mut roots: Vec<String> = (0..80)
        .map(|i| {
            let a = (b'a' + ((i / 26) % 26) as u8) as char;
            let b = (b'a' + (i % 26) as u8) as char;
            format!("d{a}{b}op{b}")
        })
        .collect();
    roots.push("malimani".to_string());
    let refs: Vec<&str> = roots.iter().map(String::as_str).collect();
    let session = open_too_costly(&refs);
    assert!(index_of(&session, 0).root_count() > MAX_TOP_ROOTS);

    let answer = ask(&session, json!({"word": "malixaxi", "maxEdits": 2}));
    assert_eq!(answer["screen"], "tooCostly", "{answer}");
    assert!(
        suggested_words(&answer).iter().any(|w| w == "malimani"),
        "{answer}"
    );
    // Repeated query is deterministic.
    let again = ask(&session, json!({"word": "malixaxi", "maxEdits": 2}));
    assert_eq!(suggested_words(&answer), suggested_words(&again));
}

#[test]
fn fallback_respects_work_limit_cancel_and_max_suggestions() {
    let session = open_too_costly(&["kitabu", "samaki", "baraka", "kalemu"]);

    // Work limit stops cleanly before exhausting fallback candidates.
    let limited = ask(
        &session,
        json!({"word": "kixapu", "maxEdits": 2, "maxCandidates": 1}),
    );
    assert_eq!(limited["results"][0]["complete"], false, "{limited}");
    assert_eq!(
        limited["results"][0]["stopReason"], "work_limit",
        "{limited}"
    );

    // Pre-cancelled token produces cancelled stop with zero verified work.
    let cancel = CancelToken::new();
    cancel.cancel();
    let cancelled = ask_with_cancel(&session, json!({"word": "kixapu", "maxEdits": 2}), &cancel);
    assert_eq!(cancelled["results"][0]["complete"], false, "{cancelled}");
    assert_eq!(
        cancelled["results"][0]["stopReason"], "cancelled",
        "{cancelled}"
    );
    assert_eq!(cancelled["results"][0]["verified"], 0, "{cancelled}");

    // When edit-1 already fills maxSuggestions, fallback does not run to add d=2 words.
    let filled = ask(
        &session,
        json!({"word": "kitaxu", "maxEdits": 2, "maxSuggestions": 1}),
    );
    let words = suggested_words(&filled);
    assert_eq!(words, vec!["kitabu"], "{filled}");
}

#[test]
fn refused_screen_grammar_recovers_d2_root_and_keeps_max_edits_applied_one() {
    let pattern = include_str!("../../tests/data/screen-guess-pattern-grammar.xml");
    let session =
        Session::open_hc_xml(pattern, EngineConfig::cli().with_guess(Some(true))).unwrap();
    let refusal = session
        .screen(&pg_cascade::Interrupt::never())
        .unwrap()
        .refusal()
        .expect("pattern root is refused");
    assert_eq!(refusal.code, "construct.root-natural-class-node");

    let answer = ask(&session, json!({"word": "ggdd", "maxEdits": 2}));
    assert_eq!(answer["screen"], json!(ScreenState::Refused), "{answer}");
    assert_eq!(answer["maxEditsApplied"], 1, "{answer}");
    let words = suggested_words(&answer);
    assert!(words.iter().any(|w| w == "gad"), "{answer}");
    let hit = answer["results"][0]["suggestions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["word"] == "gad")
        .unwrap();
    assert_eq!(hit["edits"], 2, "{hit}");
    let cancel = CancelToken::new();
    let bounds = crate::bounds::Bounds::unbounded(&cancel);
    for w in words {
        assert_eq!(
            session.check_word_bounded_of(0, &w, &bounds).status,
            crate::verdict::Status::Accepted,
            "unverified suggestion on refused screen: {w}"
        );
    }
}

#[test]
fn refused_screen_grammar_suffix_with_boundary_is_stripped_cleanly() {
    let pattern = include_str!("../../tests/data/screen-guess-pattern-grammar.xml");
    let session =
        Session::open_hc_xml(pattern, EngineConfig::cli().with_guess(Some(true))).unwrap();
    let index = index_of(&session, 0);
    assert_eq!(index.root_count(), 1);
    assert!(index.contains_root("ga"));
    assert_eq!(index.suffixes.len(), 1);
    assert_eq!(index.suffixes[0].nfd, "d");
}

#[test]
fn weighted_cost_table_prices_fallback_edits() {
    let session = open_too_costly(&["kitabu", "samaki", "baraka"]);
    let table = json!({
        "schema": "pangloss.costTable",
        "schemaVersion": 1,
        "id": "custom",
        "version": "1",
        "source": "user",
        "defaultCosts": {"sub": 2.0, "ins": 1.0, "del": 1.0, "trans": 0.5},
        "sub": {"t": {"x": 0.25}, "b": {"p": 0.5}}
    });
    let answer = ask(
        &session,
        json!({"word": "kixapu", "maxEdits": 2, "costTable": table}),
    );
    assert_eq!(answer["screen"], "tooCostly", "{answer}");
    let hit = answer["results"][0]["suggestions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["word"] == "kitabu")
        .expect("kitabu recovered");
    assert_eq!(hit["edits"], 2, "{hit}");
    // Default weights add 101.0 for edit-2, plus sub(t->x)=0.25 + sub(b->p)=0.5 => 101.75.
    assert_eq!(hit["cost"], 101.75, "{hit}");
}

#[test]
fn wide_affix_pass_c_does_not_starve_later_root_bare_match() {
    let mut index = RootNgramIndex::default();
    index.roots.push(ShapeEntry {
        nfd: "keta".to_string(),
        base: "keta".chars().collect(),
    });
    index.roots.push(ShapeEntry {
        nfd: "abketa".to_string(),
        base: "abketa".chars().collect(),
    });
    for i in 0..80u8 {
        let ch = (b'a' + (i % 26)) as char;
        let pre = format!("x{ch}");
        index.prefixes.push(ShapeEntry {
            base: pre.chars().collect(),
            nfd: pre,
        });
    }
    let mut grams = std::collections::HashSet::new();
    collect_grams(&index.roots[0].base, &mut grams);
    for g in grams {
        index.postings.entry(g).or_default().push(0);
    }
    let mut grams2 = std::collections::HashSet::new();
    collect_grams(&index.roots[1].base, &mut grams2);
    for g in grams2 {
        index.postings.entry(g).or_default().push(1);
    }
    let cands = index.generate_candidates("zxketa", None, 2, &std::collections::HashSet::new(), 16);
    assert!(
        cands.iter().any(|(w, _, _)| w == "abketa"),
        "later root bare match starved by Pass C: {cands:?}"
    );
}
