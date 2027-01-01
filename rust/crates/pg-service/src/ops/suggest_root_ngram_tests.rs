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

fn open_too_costly_xml(xml: &str) -> Session {
    let session = Session::open_hc_xml(xml, EngineConfig::cli().with_guess(Some(false)))
        .expect("too-costly fixture opens");
    let screen = session
        .screen_of(0, &pg_cascade::Interrupt::never())
        .expect("screen builds");
    // Trigger the compiled-screen cost gate deterministically now that >64 redundant subrules widen cleanly.
    screen.set_search_table_bytes_limit_for_test(1);
    assert_eq!(
        crate::ops::suggest_screen::screen_state_of(&session, 0),
        ScreenState::TooCostly
    );
    session
}

fn open_too_costly(roots: &[&str]) -> Session {
    open_too_costly_xml(&xml_too_costly_inflected(roots, 65))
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
    let first = index_of(&session, 0, None);
    let second = index_of(&session, 0, None);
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
    let built = RootNgramIndex::build(&grammar, None);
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
            format!("ma{a}{b}op{b}")
        })
        .collect();
    roots.push("malimani".to_string());
    let refs: Vec<&str> = roots.iter().map(String::as_str).collect();
    let session = open_too_costly(&refs);
    assert!(index_of(&session, 0, None).root_count() > MAX_TOP_ROOTS);

    let answer = ask(&session, json!({"word": "malixaxi", "maxEdits": 2}));
    assert_eq!(answer["screen"], "tooCostly", "{answer}");
    assert!(
        suggested_words(&answer).iter().any(|w| w == "malimani"),
        "{answer}"
    );
    assert_eq!(answer["results"][0]["complete"], false, "{answer}");
    assert_eq!(answer["results"][0]["stopReason"], "work_limit", "{answer}");
    assert!(
        answer["results"][0]["limits"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v == "root_ngram_capped"),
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
    let pattern = include_str!("../../tests/data/screen-refused-pattern-grammar.xml");
    let session =
        Session::open_hc_xml(pattern, EngineConfig::cli().with_guess(Some(true))).unwrap();
    let refusal = session
        .screen(&pg_cascade::Interrupt::never())
        .unwrap()
        .refusal()
        .expect("the second character table is refused");
    assert_eq!(refusal.code, "construct.several-character-tables");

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
    let index = index_of(&session, 0, None);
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
    let gen = index.generate_candidates(
        None,
        "zxketa",
        None,
        2,
        &std::collections::HashSet::new(),
        16,
        &|| false,
    );
    assert!(
        gen.candidates.iter().any(|(w, _, _)| w == "abketa"),
        "later root bare match starved by Pass C: {gen:?}"
    );
    assert!(gen.capped, "Pass C cap should mark capped: {gen:?}");
}

fn supplied_entry(
    byte: u8,
    stem: &str,
    gloss: &str,
    sig: pg_lexicon::SignatureId,
    authority: pg_lexicon::EntryAuthority,
) -> pg_lexicon::SuppliedEntry {
    let date = pg_lexicon::LexicalDate::parse("2026-01-01 00:00:00.000").unwrap();
    pg_lexicon::SuppliedEntry {
        id: pg_lexicon::EntryId::from_bytes([byte; 16]),
        stem: stem.to_string(),
        gloss: gloss.to_string(),
        signatures: vec![sig],
        date_created: date.clone(),
        date_modified: date,
        authority,
        state: pg_lexicon::ValidationState::Active,
    }
}

#[test]
fn supplied_root_is_recovered_and_suppressed_root_is_excluded() {
    let official_id = "00000000-0000-0000-0000-000000000000";
    let xml = xml_too_costly_inflected(&["kitabu", "samaki"], 65)
        .replace(r#"id="le0""#, &format!(r#"id="{official_id}""#));
    let session = open_too_costly_xml(&xml);
    let lexicon = session.lexicon().unwrap();
    let sig = lexicon.catalog().signatures()[0].id.clone();

    // Add a supplied root `kalemu` and override official `kitabu` with `baraka`.
    let mut doc = lexicon.export_document();
    doc.gloss_language = Some("en".to_string());
    doc.signatures = lexicon.catalog().signatures().to_vec();
    doc.entries.push(supplied_entry(
        1,
        "kalemu",
        "pen",
        sig.clone(),
        pg_lexicon::EntryAuthority::Supplied,
    ));
    doc.entries.push(supplied_entry(
        0,
        "baraka",
        "blessing",
        sig,
        pg_lexicon::EntryAuthority::SuppliedOverride {
            official_entry_id: official_id.to_string(),
            note: None,
        },
    ));
    lexicon.import_document(doc).unwrap();

    let base = index_of(&session, 0, None);
    let overlay = overlay_of(&session, 0, base, None).expect("overlay delta exists");
    let kitabu_id = base
        .roots
        .iter()
        .position(|r| r.nfd == "kitabu")
        .expect("kitabu in base");
    assert!(overlay.is_base_suppressed(kitabu_id));

    // Suppressed root must not be generated even when queried directly.
    let gen = base.generate_candidates(
        Some(&overlay),
        "kixapu",
        None,
        2,
        &HashSet::new(),
        16,
        &|| false,
    );
    assert!(
        !gen.candidates.iter().any(|(w, _, _)| w == "kitabu"),
        "suppressed root returned: {gen:?}"
    );
    assert!(
        !suggested_words(&ask(&session, json!({"word": "kixapu", "maxEdits": 2})))
            .iter()
            .any(|w| w == "kitabu")
    );

    // Newly supplied root and override replacement both recover at d=2.
    let supplied_hit = ask(&session, json!({"word": "kaxemu", "maxEdits": 2}));
    assert!(
        suggested_words(&supplied_hit).iter().any(|w| w == "kalemu"),
        "{supplied_hit}"
    );
    let override_hit = ask(&session, json!({"word": "baxaxa", "maxEdits": 2}));
    assert!(
        suggested_words(&override_hit).iter().any(|w| w == "baraka"),
        "{override_hit}"
    );
}

#[test]
fn homograph_root_stays_live_when_only_one_official_entry_is_overridden() {
    let official_id = "00000000-0000-0000-0000-000000000000";
    let xml = xml_too_costly_inflected(&["kitabu", "kitabu", "samaki"], 65)
        .replace(r#"id="le0""#, &format!(r#"id="{official_id}""#));
    let session = open_too_costly_xml(&xml);
    let lexicon = session.lexicon().unwrap();
    let sig = lexicon.catalog().signatures()[0].id.clone();

    let mut doc = lexicon.export_document();
    doc.gloss_language = Some("en".to_string());
    doc.signatures = lexicon.catalog().signatures().to_vec();
    doc.entries.push(supplied_entry(
        0,
        "baraka",
        "override",
        sig,
        pg_lexicon::EntryAuthority::SuppliedOverride {
            official_entry_id: official_id.to_string(),
            note: None,
        },
    ));
    lexicon.import_document(doc).unwrap();

    let base = index_of(&session, 0, None);
    let overlay = overlay_of(&session, 0, base, None).expect("overlay delta exists");
    let kitabu_id = base
        .roots
        .iter()
        .position(|r| r.nfd == "kitabu")
        .expect("kitabu in base");
    assert!(
        !overlay.is_base_suppressed(kitabu_id),
        "live homograph must remain unsuppressed"
    );
}

#[test]
fn turkic_locale_uses_casing_keyed_index_and_both_i_readings() {
    let xml = xml_too_costly_inflected(&["kItabu", "samakI"], 65).replace(
        r#"<SegmentDefinition id="s_I"><Representations><Representation>I</Representation></Representations></SegmentDefinition>"#,
        concat!(
            r#"<SegmentDefinition id="s_I"><Representations><Representation>I</Representation></Representations></SegmentDefinition>"#,
            r#"<SegmentDefinition id="s_dotless"><Representations><Representation>ı</Representation></Representations></SegmentDefinition>"#,
        ),
    );
    let session = Session::open_hc_xml(&xml, EngineConfig::cli().with_guess(Some(false)))
        .expect("turkic fixture opens");
    let default_idx = index_of(&session, 0, None);
    let turkic_idx = index_of(&session, 0, Some("tr"));
    assert!(!std::ptr::eq(default_idx, turkic_idx));
    assert!(default_idx.contains_root("kitabu"));
    assert!(turkic_idx.contains_root("k\u{0131}tabu"));
    assert!(turkic_idx.contains_root("samak\u{0131}"));

    // Querying with plain ASCII `I` under Turkish/Azerbaijani checks both `ı` and `i` readings.
    let gen_tr =
        turkic_idx.generate_candidates(None, "KIXAPU", Some("tr"), 2, &HashSet::new(), 16, &|| {
            false
        });
    assert!(
        gen_tr
            .candidates
            .iter()
            .any(|(w, _, _)| w == "k\u{0131}tabu"),
        "expected dotless-i reading match: {gen_tr:?}"
    );
    let gen_az = default_idx.generate_candidates(
        None,
        "KIXAPU",
        Some("az"),
        2,
        &HashSet::new(),
        16,
        &|| false,
    );
    assert!(
        gen_az.candidates.iter().any(|(w, _, _)| w == "kitabu"),
        "expected dotted-i reading match: {gen_az:?}"
    );
}

#[test]
fn join_nfd_reorders_combining_marks_across_splice_boundaries() {
    let mut index = RootNgramIndex::default();
    index.roots.push(ShapeEntry {
        nfd: "\u{0323}keta".to_string(),
        base: "keta".chars().collect(),
    });
    index.roots.push(ShapeEntry {
        nfd: "malo\u{0302}".to_string(),
        base: "malo".chars().collect(),
    });
    for (id, root) in index.roots.iter().enumerate() {
        let mut grams = HashSet::new();
        collect_grams(&root.base, &mut grams);
        for g in grams {
            index.postings.entry(g).or_default().push(id as u32);
        }
    }
    index.prefixes.push(ShapeEntry {
        nfd: "pa\u{0302}".to_string(),
        base: "pa".chars().collect(),
    });
    index.suffixes.push(ShapeEntry {
        nfd: "\u{0323}z".to_string(),
        base: "z".chars().collect(),
    });

    // Pass B prefix + root boundary (`a\u{0302}` + `\u{0323}keta` -> `a\u{0323}\u{0302}keta`).
    let pass_b = index.generate_candidates(
        None,
        "pa\u{0302}kexa",
        None,
        2,
        &HashSet::new(),
        16,
        &|| false,
    );
    let spliced_b = pass_b
        .candidates
        .iter()
        .find(|(w, _, _)| w.ends_with("keta"))
        .map(|(w, _, _)| w.as_str())
        .expect("spliced Pass B candidate");
    let expected_b: String = spliced_b.nfd().collect();
    assert_eq!(spliced_b, expected_b, "Pass B output must be NFD-canonical");
    assert!(spliced_b.contains("a\u{0323}\u{0302}"), "{spliced_b:?}");

    // Pass C root + suffix boundary (`malo\u{0302}` + `\u{0323}z` -> `malo\u{0323}\u{0302}z`).
    let pass_c = index.generate_candidates(None, "malox", None, 2, &HashSet::new(), 32, &|| false);
    let spliced_c = pass_c
        .candidates
        .iter()
        .find(|(w, _, _)| w.starts_with("malo") && w.ends_with('z'))
        .map(|(w, _, _)| w.as_str())
        .expect("spliced Pass C candidate");
    let expected_c: String = spliced_c.nfd().collect();
    assert_eq!(spliced_c, expected_c, "Pass C output must be NFD-canonical");
    assert!(spliced_c.contains("o\u{0323}\u{0302}z"), "{spliced_c:?}");
}

#[test]
fn stop_now_halts_generate_candidates_in_pass_c() {
    let mut index = RootNgramIndex::default();
    index.roots.push(ShapeEntry {
        nfd: "keta".to_string(),
        base: "keta".chars().collect(),
    });
    let mut grams = HashSet::new();
    collect_grams(&index.roots[0].base, &mut grams);
    for g in grams {
        index.postings.entry(g).or_default().push(0);
    }
    for i in 0..100usize {
        let pre = format!("p{i}");
        index.prefixes.push(ShapeEntry {
            base: pre.chars().collect(),
            nfd: pre,
        });
    }
    let checks = std::cell::Cell::new(0usize);
    let gen = index.generate_candidates(None, "zzketa", None, 2, &HashSet::new(), 16, &|| {
        let n = checks.get() + 1;
        checks.set(n);
        n >= 8
    });
    assert!(gen.stopped, "expected stop_now to halt generation: {gen:?}");
    assert!(
        checks.get() >= 8,
        "expected stop_now to reach Pass C affix loop (got {} checks)",
        checks.get()
    );
    assert!(gen.candidates.is_empty(), "{gen:?}");
}

#[test]
fn seen_d2_prevents_redundant_reverification_on_costed_and_uncosted_paths() {
    let session = open_too_costly(&["wqzxvk"]);
    let cancel = CancelToken::new();
    let bounds = crate::bounds::Bounds::unbounded(&cancel);
    let weights = crate::suggest_weights::Weights::Shipped;
    let scorer = crate::ranking::WeightedLinearScorer::new(std::sync::Arc::clone(
        weights.for_language(None),
    ));
    let signals = crate::ranking::SignalStore::empty();
    let table = json!({
        "schema": "pangloss.costTable",
        "schemaVersion": 1,
        "id": "flat",
        "version": "1",
        "source": "user"
    });
    let cost_wire: crate::cost_table::CostTableWire = serde_json::from_value(table).unwrap();
    let costing = Costing {
        table: session.cost_table_of(0, &cost_wire).unwrap(),
        max_cost: None,
        pool_cap: crate::candidates::MAX_COSTED_CANDIDATES,
    };
    let mut search = Search::new(
        &session,
        0,
        &bounds,
        super::super::Screening {
            stage: None,
            state: ScreenState::TooCostly,
            ball: true,
            scorer: &scorer,
            signals: &signals,
        },
        web_time::Instant::now(),
        web_time::Duration::from_secs(5),
        5,
    );
    search.requested_max_edits = 2;
    search.max_edits = 1;
    let alphabet = session.alphabet_of(0);
    let mut seen = HashSet::new();
    seen.insert("bbbbbb".to_string());
    // Verify `run_costed` returns `seen_d2` holding both edit-1 and structured_d2 candidates.
    let seen_d2 = search
        .run_costed(("bbbbbb", alphabet, &seen), (&costing, 1), &mut |_| false)
        .expect("costed max_edits=1 should return seen_d2");
    assert!(
        seen_d2.contains("bbbbba") || seen_d2.contains("abbbbb"),
        "expected edit-1 candidate in seen_d2"
    );
    assert!(
        seen_d2.contains("bbbbbbbb"),
        "expected structured_d2 doubletwochars candidate in seen_d2"
    );

    // Uncosted path: `tier1` + `run_structured_d2` populate `seen_u` with edit-1 and `wqzxvk`.
    let mut search_uncosted = Search::new(
        &session,
        0,
        &bounds,
        super::super::Screening {
            stage: None,
            state: ScreenState::TooCostly,
            ball: true,
            scorer: &scorer,
            signals: &signals,
        },
        web_time::Instant::now(),
        web_time::Duration::from_secs(5),
        5,
    );
    search_uncosted.requested_max_edits = 2;
    search_uncosted.max_edits = 1;
    let mut seen_u = HashSet::new();
    seen_u.insert("zqwxvk".to_string());
    let _edit1_u = crate::candidates::tier1("zqwxvk", alphabet, &mut seen_u);
    search_uncosted.run_structured_d2("zqwxvk", alphabet, &mut seen_u, None, false);
    assert!(
        seen_u.contains("wqzxvk"),
        "expected uncosted structured_d2 to record wqzxvk in seen"
    );
    search_uncosted.found.clear();

    // Passing `seen_u` / `seen_d2` with all generated words present must produce zero new verifications.
    let base_idx = index_of(&session, 0, None);
    let gen_without =
        base_idx.generate_candidates(None, "zqwxvk", None, 2, &seen_d2, 16, &|| false);
    assert!(gen_without.candidates.iter().any(|(w, _, _)| w == "wqzxvk"));
    let mut seen_with_all = seen_d2.clone();
    for (w, _, _) in &gen_without.candidates {
        seen_with_all.insert(w.clone());
    }
    let gen_with =
        base_idx.generate_candidates(None, "zqwxvk", None, 2, &seen_with_all, 16, &|| false);
    assert!(gen_with.candidates.is_empty(), "{gen_with:?}");

    let before_uncosted_verified = search_uncosted.verified;
    let mut seen_u_all = seen_u.clone();
    for (w, _, _) in &gen_without.candidates {
        seen_u_all.insert(w.clone());
    }
    search_uncosted.maybe_run_root_ngram(("zqwxvk", None, &seen_u_all), 2, None);
    assert_eq!(
        search_uncosted.verified, before_uncosted_verified,
        "uncosted root_ngram must not re-verify candidates already in seen"
    );

    let mut search_without = Search::new(
        &session,
        0,
        &bounds,
        super::super::Screening {
            stage: None,
            state: ScreenState::TooCostly,
            ball: true,
            scorer: &scorer,
            signals: &signals,
        },
        web_time::Instant::now(),
        web_time::Duration::from_secs(5),
        5,
    );
    search_without.requested_max_edits = 2;
    search_without.max_edits = 1;
    search_without.maybe_run_root_ngram(("zqwxvk", None, &seen_d2), 2, Some(&costing));
    assert!(
        search_without.found.iter().any(|s| s.word == "wqzxvk"),
        "expected wqzxvk to be verified and found when absent from seen_d2"
    );
    assert!(search_without.verified > 0);

    let before_verified = search.verified;
    let before_found = search.found.len();
    search.maybe_run_root_ngram(("zqwxvk", None, &seen_with_all), 2, Some(&costing));
    assert_eq!(
        search.verified, before_verified,
        "costed root_ngram must not re-verify candidates already in seen_d2"
    );
    assert!(
        !search.found[before_found..]
            .iter()
            .any(|s| s.word == "wqzxvk"),
        "expected wqzxvk to be skipped when already in seen_d2"
    );
}

#[test]
fn hard_caps_mark_root_ngram_result_capped_and_incomplete() {
    // 1. Postings cap.
    let mut posted = RootNgramIndex::default();
    posted.roots.push(ShapeEntry {
        nfd: "keta".to_string(),
        base: "keta".chars().collect(),
    });
    let mut grams = HashSet::new();
    collect_grams(&posted.roots[0].base, &mut grams);
    for g in grams {
        posted
            .postings
            .entry(g)
            .or_default()
            .resize(MAX_TRIGRAM_POSTINGS + 1, 0);
    }
    let gen = posted.generate_candidates(None, "keta", None, 2, &HashSet::new(), 16, &|| false);
    assert!(gen.capped, "postings cap must mark capped: {gen:?}");

    // 2. MAX_FALLBACK_CANDIDATES / max_candidates cap.
    let mut many = RootNgramIndex::default();
    for i in 0..8usize {
        let word = format!("kex{}", (b'a' + i as u8) as char);
        let base: Vec<char> = word.chars().collect();
        let mut gset = HashSet::new();
        collect_grams(&base, &mut gset);
        for g in gset {
            many.postings.entry(g).or_default().push(i as u32);
        }
        many.roots.push(ShapeEntry { nfd: word, base });
    }
    let gen_max = many.generate_candidates(None, "kexa", None, 2, &HashSet::new(), 2, &|| false);
    assert_eq!(gen_max.candidates.len(), 2);
    assert!(
        gen_max.capped,
        "max_candidates truncation must mark capped: {gen_max:?}"
    );
}

#[test]
fn maybe_run_root_ngram_fills_remaining_slots_when_below_max_and_skips_at_max() {
    let session = open_too_costly(&["kitabu", "kixaba", "kixama", "kizavu"]);
    let cancel = CancelToken::new();
    let bounds = crate::bounds::Bounds::unbounded(&cancel);
    let scorer = crate::ranking::WeightedLinearScorer::new(std::sync::Arc::clone(
        crate::suggest_weights::SuggestWeights::default_weights(),
    ));
    let signals = crate::ranking::SignalStore::empty();
    let make_search = |max: usize| {
        let mut s = Search::new(
            &session,
            0,
            &bounds,
            super::super::Screening {
                stage: None,
                state: ScreenState::TooCostly,
                ball: true,
                scorer: &scorer,
                signals: &signals,
            },
            web_time::Instant::now(),
            web_time::Duration::from_secs(5),
            max,
        );
        s.requested_max_edits = 2;
        s.max_edits = 1;
        s.found.push(Suggestion {
            word: "kitabu".to_string(),
            kind: SuggestionKind::Edit,
            edits: 1,
            changes: Vec::new(),
            source: None,
            cost_units: 1_000_000,
            base_cost_units: 1_000_000,
            penalty_units: 0,
            search_index: 0,
            from_grammar: true,
            from_override: false,
            log_prob: None,
            analyses: None,
            has_verdict: false,
        });
        s
    };
    let seen = HashSet::from(["kixapu".to_string()]);

    // When `found.len() == 1 < max == 3`, fallback fills remaining slots without duplicating held words.
    let mut partial = make_search(3);
    partial.maybe_run_root_ngram(("kixapu", None, &seen), 2, None);
    assert!(
        partial.verified > 0,
        "fallback must run when found.len() < max"
    );
    assert_eq!(
        partial.found.len(),
        3,
        "expected fallback to fill to max=3: {:?}",
        partial.found
    );
    let words: Vec<&str> = partial.found.iter().map(|s| s.word.as_str()).collect();
    let unique: HashSet<&str> = words.iter().copied().collect();
    assert_eq!(words.len(), unique.len(), "no duplicates: {words:?}");
    assert_eq!(words[0], "kitabu");
    assert!(
        partial.more_after_full,
        "filling max with remaining candidates must set more_after_full"
    );

    // When `found.len() >= max`, fallback must bail out without verifying anything.
    let mut full = make_search(1);
    full.maybe_run_root_ngram(("kixapu", None, &seen), 2, None);
    assert_eq!(
        full.verified, 0,
        "fallback must skip when found.len() >= max"
    );
    assert_eq!(full.found.len(), 1);
}

#[test]
fn maybe_run_root_ngram_filters_costed_candidates_by_max_cost() {
    let session = open_too_costly(&["kitabu", "kizavu", "samaki"]);
    // For typed `kixapu`: `kitabu` costs 0.2 + 0.3 = 0.5, while `kizavu` costs 1.0 + 1.0 = 2.0.
    let table = json!({
        "schema": "pangloss.costTable",
        "schemaVersion": 1,
        "id": "rn-max-cost",
        "version": "1",
        "source": "user",
        "defaultCosts": {"sub": 1.0, "ins": 1.0, "del": 1.0, "trans": 1.0},
        "sub": {"t": {"x": 0.2}, "b": {"p": 0.3}}
    });

    let mid = ask(
        &session,
        json!({"word": "kixapu", "maxEdits": 2, "costTable": table, "maxCost": 0.6}),
    );
    assert_eq!(mid["screen"], "tooCostly", "{mid}");
    let mid_words = suggested_words(&mid);
    assert!(mid_words.iter().any(|w| w == "kitabu"), "{mid}");
    assert!(!mid_words.iter().any(|w| w == "kizavu"), "{mid}");

    let low = ask(
        &session,
        json!({"word": "kixapu", "maxEdits": 2, "costTable": table, "maxCost": 0.4}),
    );
    assert_eq!(low["results"][0]["status"], "none", "{low}");
    assert!(suggested_words(&low).is_empty(), "{low}");

    let high = ask(
        &session,
        json!({"word": "kixapu", "maxEdits": 2, "costTable": table, "maxCost": 2.0}),
    );
    let high_words = suggested_words(&high);
    assert!(high_words.iter().any(|w| w == "kitabu"), "{high}");
    assert!(high_words.iter().any(|w| w == "kizavu"), "{high}");

    // Over-budget candidates are filtered out before calling HermitCrab verify.
    let cancel = CancelToken::new();
    let bounds = crate::bounds::Bounds::unbounded(&cancel);
    let scorer = crate::ranking::WeightedLinearScorer::new(std::sync::Arc::clone(
        crate::suggest_weights::SuggestWeights::default_weights(),
    ));
    let signals = crate::ranking::SignalStore::empty();
    let cost_wire: crate::cost_table::CostTableWire = serde_json::from_value(table).unwrap();
    let costing = Costing {
        table: session.cost_table_of(0, &cost_wire).unwrap(),
        max_cost: Some(400_000),
        pool_cap: crate::candidates::MAX_COSTED_CANDIDATES,
    };
    let mut search = Search::new(
        &session,
        0,
        &bounds,
        super::super::Screening {
            stage: None,
            state: ScreenState::TooCostly,
            ball: true,
            scorer: &scorer,
            signals: &signals,
        },
        web_time::Instant::now(),
        web_time::Duration::from_secs(5),
        5,
    );
    search.requested_max_edits = 2;
    search.max_edits = 1;
    let seen = HashSet::from(["kixapu".to_string()]);
    search.maybe_run_root_ngram(("kixapu", None, &seen), 2, Some(&costing));
    assert_eq!(search.verified, 0, "over-budget candidates must not verify");
    assert!(search.found.is_empty());
}

#[test]
fn deferred_root_ngram_suppresses_cap_when_tier2_completes_and_dedups_seen() {
    let session = open_too_costly(&["kitabu", "kizavu", "samaki"]);
    let cancel = CancelToken::new();
    let bounds = crate::bounds::Bounds::unbounded(&cancel);
    let scorer = crate::ranking::WeightedLinearScorer::default_static();
    let signals = crate::ranking::SignalStore::empty();
    let make_search = |max: usize| {
        let mut s = Search::new(
            &session,
            0,
            &bounds,
            super::super::Screening {
                stage: None,
                state: ScreenState::Used,
                ball: true,
                scorer,
                signals: &signals,
            },
            web_time::Instant::now(),
            web_time::Duration::from_secs(5),
            max,
        );
        s.requested_max_edits = 2;
        s.max_edits = 2;
        s.ball_limited = true;
        s
    };

    // Completed Tier-2 suppresses root_ngram_capped even when the deferred run was capped.
    let mut completed = make_search(5);
    let rn = super::RootNgramRun {
        capped: true,
        stopped: false,
        filled: false,
    };
    completed.finish_deferred_root_ngram(rn, true);
    assert!(!completed.limits.iter().any(|l| l == "root_ngram_capped"));
    assert_eq!(completed.pool_cut, None);

    // Incomplete Tier-2 emits root_ngram_capped and records WorkLimit when no prior cut exists.
    let mut incomplete = make_search(5);
    incomplete.finish_deferred_root_ngram(rn, false);
    assert!(incomplete.limits.iter().any(|l| l == "root_ngram_capped"));
    assert_eq!(incomplete.pool_cut, Some(crate::StopReason::WorkLimit));

    // When deferred root_ngram runs ahead of later tiers, verified candidates are recorded in seen.
    let mut dedup = make_search(5);
    let mut seen = HashSet::from(["kixapu".to_string()]);
    let _ = dedup.maybe_run_root_ngram_deferred(("kixapu", None, &mut seen), 2, None, true, true);
    assert!(
        seen.contains("kitabu"),
        "expected verified word in seen: {seen:?}"
    );

    // Under non-metric tables (`record_accepted_in_seen = false`), accepted hits stay out of seen so cheaper paths can replace them.
    let mut non_metric = make_search(5);
    let mut seen_nm = HashSet::from(["kixapu".to_string()]);
    let _ = non_metric.maybe_run_root_ngram_deferred(
        ("kixapu", None, &mut seen_nm),
        2,
        None,
        true,
        false,
    );
    assert!(
        non_metric.found.iter().any(|s| s.word == "kitabu"),
        "expected accepted word in found: {:?}",
        non_metric.found
    );
    assert!(
        !seen_nm.contains("kitabu"),
        "accepted word must stay out of seen when record_accepted_in_seen=false: {seen_nm:?}"
    );

    // Pre-existing work stop latches stopped=true so callers skip constructing CostedTier2.
    let mut stopped_search = make_search(5);
    stopped_search.set_work_limit(Some(0));
    let mut seen_stop = HashSet::from(["kixapu".to_string()]);
    let stop_run = stopped_search.maybe_run_root_ngram_deferred(
        ("kixapu", None, &mut seen_stop),
        2,
        None,
        true,
        true,
    );
    assert!(stop_run.stopped, "{stop_run:?}");
    assert_eq!(stopped_search.stop, Some(crate::StopReason::WorkLimit));

    // Filling max while later tiers remain marks more_after_full = true.
    let mut capped_max = make_search(1);
    let mut seen_max = HashSet::from(["kixapu".to_string()]);
    let run = capped_max.maybe_run_root_ngram_deferred(
        ("kixapu", None, &mut seen_max),
        2,
        None,
        true,
        true,
    );
    assert!(run.filled, "{run:?}");
    assert!(capped_max.more_after_full);
}

#[test]
fn uncosted_ball_limited_fires_root_ngram_and_non_limited_skips_it() {
    let session = open_too_costly(&["kitabu", "samaki", "baraka"]);
    let cancel = CancelToken::new();
    let bounds = crate::bounds::Bounds::unbounded(&cancel);
    let scorer = crate::ranking::WeightedLinearScorer::default_static();
    let signals = crate::ranking::SignalStore::empty();
    let alphabet = session.alphabet_of(0);
    let make_search = |ball_limited: bool| {
        let mut s = Search::new(
            &session,
            0,
            &bounds,
            super::super::Screening {
                stage: None,
                state: ScreenState::TooCostly,
                ball: false,
                scorer,
                signals: &signals,
            },
            web_time::Instant::now(),
            web_time::Duration::from_secs(5),
            5,
        );
        s.requested_max_edits = 2;
        s.max_edits = 2;
        s.ball_limited = ball_limited;
        s.use_ball = false;
        s
    };

    // With `ball_limited = true`, `run_uncosted_fallback_edit2` runs root n-gram after structured d=2 before Tier2.
    let mut limited = make_search(true);
    let mut seen_lim = HashSet::from(["kixapu".to_string()]);
    let edit1_lim = candidates::tier1("kixapu", alphabet, &mut seen_lim);
    let sd2_len = candidates::structured_d2("kixapu", alphabet, &seen_lim, None, None).len() as u64;
    let budget = sd2_len + 5;
    limited.set_work_limit(Some(budget));
    limited.run_uncosted_fallback_edit2("kixapu", alphabet, &edit1_lim, &mut seen_lim, |w| {
        Candidate {
            word: w,
            kind: Kind::Edit,
            edits: 2,
            cost: cost_table::UNIT * 2,
        }
    });
    assert!(
        limited.found.iter().any(|s| s.word == "kitabu"),
        "expected uncosted ball_limited to find kitabu via root n-gram: {:?}",
        limited.found
    );

    // With `ball_limited = false`, `run_uncosted_fallback_edit2` skips root n-gram and misses `kitabu` under the same budget.
    let mut plain = make_search(false);
    let mut seen_plain = HashSet::from(["kixapu".to_string()]);
    let edit1_plain = candidates::tier1("kixapu", alphabet, &mut seen_plain);
    plain.set_work_limit(Some(budget));
    plain.run_uncosted_fallback_edit2("kixapu", alphabet, &edit1_plain, &mut seen_plain, |w| {
        Candidate {
            word: w,
            kind: Kind::Edit,
            edits: 2,
            cost: cost_table::UNIT * 2,
        }
    });
    assert_eq!(plain.verified, budget);
    assert!(
        !plain.found.iter().any(|s| s.word == "kitabu"),
        "non-limited uncosted Tier2 should skip root n-gram: {:?}",
        plain.found
    );
}

#[test]
fn costed_fallback_skips_root_ngram_after_uncapped_complete_tier2() {
    let session = open_too_costly(&["kitabu"]);
    let cancel = CancelToken::new();
    let bounds = crate::bounds::Bounds::unbounded(&cancel);
    let scorer = crate::ranking::WeightedLinearScorer::default_static();
    let signals = crate::ranking::SignalStore::empty();
    let alphabet = session.alphabet_of(0);
    // Keep `max_cost: None` so an accidental root n-gram call would verify `kitabu`; empty `parents` makes `CostedTier2` complete and uncapped.
    let table = json!({
        "schema": "pangloss.costTable",
        "schemaVersion": 1,
        "id": "complete-tier2",
        "version": "1",
        "source": "user",
        "defaultCosts": {"sub": 1.0, "ins": 1.0, "del": 1.0, "trans": 1.0}
    });
    let cost_wire: crate::cost_table::CostTableWire = serde_json::from_value(table).unwrap();
    let costing = Costing {
        table: session.cost_table_of(0, &cost_wire).unwrap(),
        max_cost: None,
        pool_cap: candidates::MAX_COSTED_CANDIDATES,
    };
    let seen = HashSet::from(["kixapu".to_string()]);
    let empty_edit1 = || candidates::CostedEdit1 {
        candidates: Vec::new(),
        one: HashMap::new(),
        parents: Vec::new(),
        max_one_cost: 0,
        generated: 0,
    };
    let make_search = |ball_limited: bool| {
        let mut s = Search::new(
            &session,
            0,
            &bounds,
            super::super::Screening {
                stage: None,
                state: ScreenState::TooCostly,
                ball: false,
                scorer,
                signals: &signals,
            },
            web_time::Instant::now(),
            web_time::Duration::from_secs(5),
            5,
        );
        s.requested_max_edits = 2;
        s.max_edits = 2;
        s.ball_limited = ball_limited;
        s
    };

    // Sanity check: under this same `costing`, root n-gram finds `kitabu`.
    let mut probe = make_search(true);
    let mut probe_seen = seen.clone();
    let _ = probe.maybe_run_root_ngram_deferred(
        ("kixapu", None, &mut probe_seen),
        2,
        Some(&costing),
        true,
        false,
    );
    assert!(
        probe.found.iter().any(|s| s.word == "kitabu"),
        "expected root n-gram probe to find kitabu under max_cost=None: {:?}",
        probe.found
    );

    // Case 1: `!ball_limited` skips root n-gram after an uncapped complete `CostedTier2`.
    let mut non_limited = make_search(false);
    non_limited.run_costed_fallback_edit2(
        ("kixapu", alphabet, &seen),
        empty_edit1(),
        &costing,
        0,
        false,
        cost_table::UNIT * 2,
        &mut |_| false,
    );
    assert_eq!(non_limited.verified, 0);
    assert!(non_limited.found.is_empty());

    // Case 2: `ball_limited = true` with `may_lower_edit1 = true` runs `structured_d2` and skips root n-gram when `CostedTier2` is complete and uncapped.
    let sd2_len = candidates::structured_d2("kixapu", alphabet, &seen, None, None).len() as u64;
    let mut nm_complete = make_search(true);
    nm_complete.run_costed_fallback_edit2(
        ("kixapu", alphabet, &seen),
        empty_edit1(),
        &costing,
        0,
        true,
        cost_table::UNIT * 2,
        &mut |_| false,
    );
    assert_eq!(
        nm_complete.verified, sd2_len,
        "root n-gram must not verify extra candidates after an uncapped complete CostedTier2"
    );
    assert!(
        !nm_complete.found.iter().any(|s| s.word == "kitabu"),
        "root n-gram must not run after an uncapped complete CostedTier2: {:?}",
        nm_complete.found
    );
}

#[test]
fn dual_margin_recovers_prefix_and_suffix_d2_typos_verified_by_hc() {
    let session = open_too_costly(&["kitabu", "samaki", "baraka"]);
    let cancel = CancelToken::new();
    let bounds = crate::bounds::Bounds::unbounded(&cancel);

    // 1 edit in prefix (`wa` -> `xa`) + 1 edit in suffix (`ni` -> `nx`).
    let both = ask(&session, json!({"word": "xakitabunx", "maxEdits": 2}));
    assert_eq!(both["screen"], "tooCostly", "{both}");
    assert!(
        suggested_words(&both).iter().any(|w| w == "wakitabuni"),
        "expected dual-margin prefix+suffix recovery: {both}"
    );
    let hit = both["results"][0]["suggestions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["word"] == "wakitabuni")
        .unwrap();
    assert_eq!(hit["edits"], 2, "{hit}");

    // Stray 1-char prefix (`x`) + 1 edit in suffix (`ni` -> `nx`).
    let strip_pre = ask(&session, json!({"word": "xkitabunx", "maxEdits": 2}));
    assert!(
        suggested_words(&strip_pre).iter().any(|w| w == "kitabuni"),
        "expected strip-prefix + suffix-edit recovery: {strip_pre}"
    );

    // 1 edit in prefix (`wa` -> `xa`) + stray 1-char suffix (`z`).
    let strip_suf = ask(&session, json!({"word": "xakitabuz", "maxEdits": 2}));
    assert!(
        suggested_words(&strip_suf).iter().any(|w| w == "wakitabu"),
        "expected prefix-edit + strip-suffix recovery: {strip_suf}"
    );

    // Every emitted suggestion verifies as Accepted through HermitCrab.
    for resp in [&both, &strip_pre, &strip_suf] {
        for word in suggested_words(resp) {
            assert_eq!(
                session.check_word_bounded_of(0, &word, &bounds).status,
                crate::verdict::Status::Accepted,
                "unverified dual-margin suggestion: {word}"
            );
        }
    }

    // maxEdits: 1 must not trigger dual-margin recovery.
    let ed1 = ask(&session, json!({"word": "xakitabunx", "maxEdits": 1}));
    assert!(
        !suggested_words(&ed1).iter().any(|w| w == "wakitabuni"),
        "{ed1}"
    );
}

#[test]
fn pass_c_d1_affix_and_suffix_are_not_starved_by_earlier_d2_prefixes() {
    let mut index = RootNgramIndex::default();
    index.roots.push(ShapeEntry {
        nfd: "kitabu".to_string(),
        base: "kitabu".chars().collect(),
    });
    let mut grams = HashSet::new();
    collect_grams(&index.roots[0].base, &mut grams);
    for g in grams {
        index.postings.entry(g).or_default().push(0);
    }
    // 40 alphabetically earlier prefixes at edit distance 2 from `xa` (`ab`..`bo`).
    for i in 0..40u8 {
        let first = (b'a' + (i / 20)) as char;
        let second = (b'b' + (i % 20)) as char;
        let pre = format!("{first}{second}");
        if pre == "wa" || pre == "xa" {
            continue;
        }
        index.prefixes.push(ShapeEntry {
            base: pre.chars().collect(),
            nfd: pre,
        });
    }
    index.prefixes.push(ShapeEntry {
        nfd: "wa".to_string(),
        base: "wa".chars().collect(),
    });
    index.suffixes.push(ShapeEntry {
        nfd: "ni".to_string(),
        base: "ni".chars().collect(),
    });

    // Both single-margin d=1 prefix (`wa`) and dual-margin (`wa` + `ni`) survive despite >32 d=2 prefixes.
    let gen_dual =
        index.generate_candidates(None, "xakitabunx", None, 2, &HashSet::new(), 64, &|| false);
    assert!(
        gen_dual
            .candidates
            .iter()
            .any(|(w, _, e)| w == "wakitabunx" && *e == 1),
        "d=1 prefix starved by earlier d=2 prefixes: {gen_dual:?}"
    );
    assert!(
        gen_dual
            .candidates
            .iter()
            .any(|(w, _, e)| w == "xakitabuni" && *e == 1),
        "d=1 suffix starved by earlier d=2 prefixes: {gen_dual:?}"
    );
    assert!(
        gen_dual
            .candidates
            .iter()
            .any(|(w, _, e)| w == "wakitabuni" && *e == 2),
        "dual-margin pair missing: {gen_dual:?}"
    );
    assert!(
        gen_dual.capped,
        "expected d=2 prefix bucket cap to mark capped"
    );

    // Root-edit (d_root=1: `kixabu` -> `kitabu`) + margin-edit (d_pre=1: `xa` -> `wa`) survives too.
    let gen_root_margin =
        index.generate_candidates(None, "xakixabu", None, 2, &HashSet::new(), 64, &|| false);
    assert!(
        gen_root_margin
            .candidates
            .iter()
            .any(|(w, _, e)| w == "wakitabu" && *e == 2),
        "root-edit + margin-edit missing: {gen_root_margin:?}"
    );
}

#[test]
fn dual_margin_respects_per_root_cap_and_marks_capped() {
    let mut index = RootNgramIndex::default();
    index.roots.push(ShapeEntry {
        nfd: "keta".to_string(),
        base: "keta".chars().collect(),
    });
    let mut grams = HashSet::new();
    collect_grams(&index.roots[0].base, &mut grams);
    for g in grams {
        index.postings.entry(g).or_default().push(0);
    }
    // 10 d=1 prefixes and 10 d=1 suffixes => 100 dual-margin pairs (> PER_ROOT_DUAL_MARGIN_CAP).
    for i in 0..10u8 {
        let ch = (b'a' + i) as char;
        let pre = format!("p{ch}");
        let suf = format!("s{ch}");
        index.prefixes.push(ShapeEntry {
            base: pre.chars().collect(),
            nfd: pre,
        });
        index.suffixes.push(ShapeEntry {
            base: suf.chars().collect(),
            nfd: suf,
        });
    }
    let gen = index.generate_candidates(None, "pzketasz", None, 2, &HashSet::new(), 256, &|| false);
    assert!(gen.capped, "dual-margin cap must mark capped: {gen:?}");
    let dual_count = gen
        .candidates
        .iter()
        .filter(|(w, _, e)| {
            *e == 2
                && w.len() == 8
                && w.starts_with('p')
                && w.as_bytes()[1].is_ascii_lowercase()
                && w[2..6] == *"keta"
                && w.as_bytes()[6] == b's'
                && w.as_bytes()[7] <= b'j'
        })
        .count();
    assert_eq!(
        dual_count, PER_ROOT_DUAL_MARGIN_CAP,
        "dual-margin count must respect PER_ROOT_DUAL_MARGIN_CAP: {gen:?}"
    );
}

#[test]
fn dual_margin_stops_when_best_saturated_and_respects_stop_now() {
    let mut index = RootNgramIndex::default();
    index.roots.push(ShapeEntry {
        nfd: "keta".to_string(),
        base: "keta".chars().collect(),
    });
    let mut grams = HashSet::new();
    collect_grams(&index.roots[0].base, &mut grams);
    for g in grams {
        index.postings.entry(g).or_default().push(0);
    }
    // Many 1-char d=1 prefixes and suffixes => >1,600 potential dual-margin pairs.
    for ch in 'a'..='z' {
        let s = ch.to_string();
        index.prefixes.push(ShapeEntry {
            base: vec![ch],
            nfd: s.clone(),
        });
        index.suffixes.push(ShapeEntry {
            base: vec![ch],
            nfd: s,
        });
    }
    for d in '0'..='9' {
        let pre = format!("a{d}");
        let suf = format!("z{d}");
        index.prefixes.push(ShapeEntry {
            base: pre.chars().collect(),
            nfd: pre,
        });
        index.suffixes.push(ShapeEntry {
            base: suf.chars().collect(),
            nfd: suf,
        });
    }

    // max_candidates = 4 => tier3_cap = 12, tier2_cap = 16. Single-margin d=1 fills `best` past 12 immediately.
    let checks = std::cell::Cell::new(0usize);
    let gen = index.generate_candidates(None, "xketay", None, 2, &HashSet::new(), 4, &|| {
        checks.set(checks.get() + 1);
        false
    });
    assert!(gen.capped, "saturated best must mark capped: {gen:?}");
    assert!(
        checks.get() < 32,
        "emission loop must exit immediately instead of spinning pairs: checks={}",
        checks.get()
    );

    // Cancelling inside Pass C emission returns `stopped = true`.
    let stop_checks = std::cell::Cell::new(0usize);
    let gen_stopped =
        index.generate_candidates(None, "xketay", None, 2, &HashSet::new(), 64, &|| {
            let n = stop_checks.get() + 1;
            stop_checks.set(n);
            n >= 6
        });
    assert!(gen_stopped.stopped, "expected stop_now to abort Pass C");
}

#[test]
fn dual_margin_interleaves_strip_and_pair_modes_fairly() {
    let mut index = RootNgramIndex::default();
    index.roots.push(ShapeEntry {
        nfd: "keta".to_string(),
        base: "keta".chars().collect(),
    });
    let mut grams = HashSet::new();
    collect_grams(&index.roots[0].base, &mut grams);
    for g in grams {
        index.postings.entry(g).or_default().push(0);
    }
    // 40 1-char suffixes (exceeding PER_ROOT_DUAL_MARGIN_CAP) and 10 1-char prefixes.
    for i in 0..40u8 {
        let ch = if i < 26 {
            (b'a' + i) as char
        } else {
            (b'A' + (i - 26)) as char
        };
        if ch == 'y' {
            continue;
        }
        let s = ch.to_string();
        index.suffixes.push(ShapeEntry {
            base: vec![ch],
            nfd: s,
        });
    }
    for ch in ['a', 'b', 'c', 'd', 'e', 'f', 'g', 'h', 'i', 'j'] {
        let s = ch.to_string();
        index.prefixes.push(ShapeEntry {
            base: vec![ch],
            nfd: s,
        });
    }

    // pre_len == 1, suf_len == 1: all three modes (`strip+d1`, `d1+strip`, `d1+d1`) must appear.
    let gen = index.generate_candidates(None, "xketay", None, 2, &HashSet::new(), 256, &|| false);
    assert!(gen.capped, "expected dual-margin cap to mark capped");
    let has_strip_pre = gen
        .candidates
        .iter()
        .any(|(w, _, e)| *e == 2 && w.len() == 5 && w.starts_with("keta"));
    let has_strip_suf = gen
        .candidates
        .iter()
        .any(|(w, _, e)| *e == 2 && w.len() == 5 && w.ends_with("keta"));
    let has_pair = gen.candidates.iter().any(|(w, _, e)| {
        *e == 2 && w.len() == 6 && w[1..5] == *"keta" && !w.starts_with('x') && !w.ends_with('y')
    });
    assert!(
        has_strip_pre,
        "missing strip+d1 dual-margin candidates: {gen:?}"
    );
    assert!(has_strip_suf, "d1+strip starved by strip+d1: {gen:?}");
    assert!(has_pair, "d1+d1 starved by strip+d1: {gen:?}");
}
