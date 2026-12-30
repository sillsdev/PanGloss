//! `parse` with `translation`, over the invented word-translation project and the real parser.

use std::path::Path;
use std::sync::Arc;

use pg_grammar::model::Grammar;
use pg_lexicon::AddRequest;
use pg_parse::EngineConfig;
use pg_service::{CallCtx, CancelToken, GrammarSource, LoadReport, Request, Session};
use pg_snapshot::phonology::NaturalClass;
use serde_json::{json, Value};

fn example() -> Grammar {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../pg-fwdata/tests/data/word-translation.fwdata");
    let (snapshot, _) = pg_fwdata::import_file(&path).expect("the example project imports");
    pg_grammar::compile::test_support::compile_grammar(&snapshot)
        .expect("the example project compiles")
        .0
}

fn session(grammar: Grammar) -> Session {
    let source = GrammarSource {
        semantic_hash: "example".to_string(),
        writing_system_digest: None,
    };
    Session::open(
        Arc::new(grammar),
        source,
        EngineConfig::cli(),
        LoadReport::default(),
    )
}

fn ask(session: &Session, request: &Value) -> Value {
    let response = match Request::from_value(request.clone()) {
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
    serde_json::to_value(response).expect("a response serializes")
}

fn translated(session: &Session, word: &str) -> Value {
    let request = json!({"id": "1", "op": "parse", "word": word, "analyses": true,
        "morphOccurrences": true, "translation": true});
    ask(session, &request)
}

fn readings(answer: &Value) -> &[Value] {
    assert_eq!(answer["translation"]["status"], "ok", "{answer}");
    answer["translation"]["readings"]
        .as_array()
        .unwrap_or_else(|| panic!("no readings in {answer}"))
}

fn texts(answer: &Value) -> Vec<&str> {
    readings(answer)
        .iter()
        .map(|r| r["text"].as_str().expect("a text"))
        .collect()
}

#[test]
fn a_linked_entry_gives_the_parsed_word_its_meaning() {
    let session = session(example());
    let plank = translated(&session, "klybeq");
    assert_eq!(texts(&plank), ["plank", "bench"]);
    for row in readings(&plank) {
        assert_eq!(row["source"], "entry");
        assert_eq!(row["analyses"], json!([0]));
        assert!(row.get("uncertain").is_none() && row.get("notSaid").is_none());
    }
    assert_eq!(texts(&translated(&session, "klyboy")), ["planks"]);
}

#[test]
fn inflection_around_a_stem_or_an_entry_is_composed_into_a_phrase() {
    let session = session(example());
    for (word, text) in [
        ("zedwezim", "I sang"),
        ("zevropabem", "we fought"),
        ("zedwezol", "they sang"),
        ("wemim", "I went"),
    ] {
        let answer = translated(&session, word);
        assert_eq!(texts(&answer), [text], "{word}: {answer}");
        let row = &readings(&answer)[0];
        assert_eq!(row["source"], "composed", "{word}");
        assert!(row.get("uncertain").is_none() && row.get("notSaid").is_none());
    }
    assert_eq!(
        readings(&translated(&session, "zedwezol"))[0]["analyses"],
        json!([0, 1])
    );
    assert!(readings(&translated(&session, "tavrik")).is_empty());
}

#[test]
fn a_label_without_wording_is_named_and_never_printed() {
    let answer = translated(&session(example()), "zedwezimix");
    assert_eq!(texts(&answer), ["I-sang-[MIR]"], "{answer}");
    let row = &readings(&answer)[0];
    assert_eq!(row["source"], "literal");
    assert_eq!(row["uncertain"], json!(["literal", "not-said"]));
    assert_eq!(
        row["notSaid"],
        json!([{"piece": 3, "why": "unknown-label"}])
    );
}

#[test]
fn a_derivation_without_an_entry_is_named_and_the_word_stays_literal() {
    let answer = translated(&session(example()), "zedwezokokim");
    let analysis = &answer["analyses"][0];
    assert_eq!(analysis["morphs"].as_array().map(Vec::len), Some(4));
    assert_eq!(
        analysis["morphOccurrences"].as_array().map(Vec::len),
        Some(5)
    );
    let row = &readings(&answer)[0];
    assert_eq!(row["text"], "I caused to sing", "{answer}");
    assert_eq!(row["source"], "composed");
    assert_eq!(row["dropped"], json!([{"piece": 3, "why": "repeated"}]));
}

#[test]
fn a_catalog_from_before_links_were_kept_answers_unavailable() {
    let mut grammar = example();
    grammar
        .lexicon_catalog
        .as_mut()
        .expect("a project has a catalog")
        .links_kept = false;
    let answer = translated(&session(grammar), "klybeq");
    assert_eq!(answer["translation"]["status"], "unavailable", "{answer}");
    assert_eq!(
        answer["translation"]["reason"],
        "the pack was made before complex-form links were kept"
    );
    assert_eq!(answer["translation"]["readings"], json!([]));
}

#[test]
fn without_the_option_the_answer_and_its_work_are_as_before() {
    let plain = json!({"id": "1", "op": "parse", "word": "klybeq", "analyses": true});
    let mut asked = plain.clone();
    asked["translation"] = json!(false);
    let without = ask(&session(example()), &plain);
    assert!(without.get("translation").is_none(), "{without}");
    assert!(without["analyses"][0].get("morphOccurrences").is_none());
    assert_eq!(ask(&session(example()), &asked), without);

    let mut plain_occ = plain.clone();
    plain_occ["morphOccurrences"] = json!(true);
    let with_occ = ask(&session(example()), &plain_occ);
    let mut with = ask(&session(example()), &{
        let mut on = plain.clone();
        on["translation"] = json!(true);
        on
    });
    assert!(
        with["analyses"][0].get("morphOccurrences").is_some(),
        "translation: true must produce morphOccurrences: {with}"
    );
    let removed = with
        .as_object_mut()
        .and_then(|members| members.remove("translation"));
    assert!(removed.is_some());
    assert_eq!(with, with_occ);
}

#[test]
fn translation_needs_analyses() {
    let request = json!({"id": "1", "op": "parse", "word": "klybeq", "translation": true});
    let answer = ask(&session(example()), &request);
    assert_eq!(answer["code"], "bad_request", "{answer}");
}

/// The project's `klyb` entry turned into a lexical pattern, the only kind a guess can come from.
fn example_that_guesses() -> Session {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../pg-fwdata/tests/data/word-translation.fwdata");
    let (mut snapshot, _) = pg_fwdata::import_file(&path).expect("the example project imports");
    let phonemes = &snapshot.phonology.phonemes;
    let all = phonemes.iter().map(|p| p.guid.clone()).collect();
    snapshot
        .phonology
        .natural_classes
        .push(NaturalClass::Segments {
            guid: "00000000-0000-0000-0000-0000000000a1".to_string(),
            name: "Any".to_string(),
            display_name: None,
            phonemes: all,
        });
    let pattern = snapshot
        .lexicon
        .entries
        .iter_mut()
        .find(|e| {
            e.senses
                .iter()
                .any(|s| s.gloss.iter().any(|g| g.form == "wood"))
        })
        .expect("the wood entry");
    pattern.senses.truncate(1);
    pattern.senses[0].gloss[0].form = "proper name".to_string();
    for allomorph in &mut pattern.allomorphs {
        allomorph.forms[0].form = "[Any]*".to_string();
    }
    let (grammar, _) = pg_grammar::compile::test_support::compile_grammar(&snapshot)
        .expect("the guessing project compiles");
    let source = GrammarSource {
        semantic_hash: "guessing".to_string(),
        writing_system_digest: None,
    };
    Session::open(
        Arc::new(grammar),
        source,
        EngineConfig::cli().with_guess(Some(true)),
        LoadReport::default(),
    )
}

#[test]
fn a_guessed_root_does_not_take_its_patterns_meaning() {
    let answer = translated(&example_that_guesses(), "zork");
    assert_eq!(answer["guessed"], true, "{answer}");
    let rows = readings(&answer);
    assert!(!rows.is_empty(), "{answer}");
    for row in rows {
        assert_eq!(row["source"], "literal", "{answer}");
        assert!(!row["text"]
            .as_str()
            .is_some_and(|t| t.contains("proper.name")));
    }
    assert!(rows.iter().any(|row| row["text"] == "?"), "{answer}");
}

#[test]
fn a_guessed_root_leaves_a_real_affix_beside_it_its_own_gloss() {
    let answer = translated(&example_that_guesses(), "zorkeq");
    assert_eq!(answer["guessed"], true, "{answer}");
    let found = texts(&answer);
    assert!(found.contains(&"?-A.SG"), "{answer}");
    assert!(!found.iter().any(|t| t.contains("proper.name")), "{answer}");
}

/// The answer of a new session to a document that supplies the stem `tavrik`.
fn supply(gloss_language: Option<&str>, gloss: &str) -> (Session, Value) {
    let scratch = session(example());
    let lexicon = scratch.lexicon().expect("the session takes stems");
    let classes = lexicon.catalog().signatures();
    let signatures = classes.iter().map(|c| c.id.clone()).collect();
    lexicon
        .add(AddRequest {
            stem: "tavrik".into(),
            gloss: String::new(),
            signatures,
            expected_revision: None,
        })
        .expect("the stem is added");
    let mut document = lexicon.export_document();
    document.gloss_language = gloss_language.map(str::to_string);
    document.entries[0].gloss = gloss.to_string();
    let session = session(example());
    let loaded = ask(
        &session,
        &json!({"id": "2", "op": "lexicon", "document": document}),
    );
    (session, loaded)
}

fn translated_supplied(gloss_language: Option<&str>, gloss: &str) -> Value {
    let (session, loaded) = supply(gloss_language, gloss);
    assert_eq!(loaded["type"], "result", "{loaded}");
    translated(&session, "tavrikeq")
}

#[test]
fn a_root_supplied_at_run_time_shows_its_english_gloss() {
    for language in ["en", "en-GB"] {
        let answer = translated_supplied(Some(language), "lantern");
        assert!(texts(&answer).contains(&"lantern-A.SG"), "{answer}");
        assert!(readings(&answer).iter().all(|r| r["source"] == "literal"));
    }
}

#[test]
fn a_supplied_gloss_in_another_language_leaves_the_root_unknown() {
    let answer = translated_supplied(Some("fr"), "lanterne");
    let found = texts(&answer);
    assert!(found.contains(&"?-A.SG"), "{answer}");
    assert!(!found.iter().any(|t| t.contains("lanterne")), "{answer}");
}

#[test]
fn a_supplied_root_without_a_gloss_is_unknown() {
    let answer = translated_supplied(Some("en"), "");
    assert!(texts(&answer).contains(&"?-A.SG"), "{answer}");
}

/// The protocol takes a gloss only with its language, so no gloss reaches a translation without one.
#[test]
fn a_supplied_gloss_without_a_language_is_refused() {
    let (_, loaded) = supply(None, "lantern");
    assert_eq!(loaded["type"], "error", "{loaded}");
    assert!(loaded.to_string().contains("gloss language"), "{loaded}");
    let unnamed = translated_supplied(None, "");
    assert!(texts(&unnamed).contains(&"?-A.SG"), "{unnamed}");
}

#[test]
fn a_word_parsed_before_without_the_option_is_translated_from_the_cache() {
    let session = session(example());
    let plain = json!({"id": "1", "op": "parse", "word": "klybeq", "analyses": true});
    let first = ask(&session, &plain);
    let mut on = plain.clone();
    on["translation"] = json!(true);
    let cached = ask(&session, &on);
    assert_eq!(texts(&cached), ["plank", "bench"]);
    assert_eq!(cached["workSteps"], first["workSteps"]);
    assert_eq!(ask(&session, &plain), first);
}

/// The word forms are display data, so a new word-form table leaves the runtime bytes, which the id is made from, as they are.
#[test]
fn the_word_forms_travel_in_the_catalog_and_not_in_the_runtime() {
    let grammar = example();
    let mut changed = example();
    let catalog = changed.lexicon_catalog.as_mut().expect("a catalog");
    catalog.word_forms = Some(pg_grammar::catalog::CatalogWordForms {
        version: "another".into(),
        source: "another".into(),
        licence: "CC0-1.0".into(),
        rows: vec![["en", "go", "past", "goed"].map(str::to_string).to_vec()],
    });
    let encode = |g: &Grammar| pg_service::encode_runtime_payload(g).expect("encodes");
    let (before, after) = (encode(&grammar), encode(&changed));
    assert_eq!(before.bytes, after.bytes);
    assert_ne!(before.catalog, after.catalog);
}

#[test]
fn changing_a_gloss_changes_translation_revision_without_changing_grammar_id() {
    let grammar = example();
    let mut changed = example();
    let before_rev = grammar
        .lexicon_catalog
        .as_ref()
        .expect("a catalog")
        .translation_revision
        .clone();
    assert!(
        before_rev.is_some(),
        "compile must populate translationRevision"
    );
    assert_eq!(
        before_rev.as_deref(),
        Some(
            grammar
                .lexicon_catalog
                .as_ref()
                .expect("a catalog")
                .compute_translation_revision()
                .as_str()
        )
    );
    let catalog = changed.lexicon_catalog.as_mut().expect("a catalog");
    let entry = catalog
        .entries
        .values_mut()
        .find(|e| e.senses.iter().any(|s| s.gloss.contains_key("en")))
        .expect("an entry with an English gloss");
    let sense = entry
        .senses
        .iter_mut()
        .find(|s| s.gloss.contains_key("en"))
        .expect("an English sense");
    sense.gloss.insert("en".into(), "renamed gloss".into());
    let after_rev = catalog.compute_translation_revision();
    assert_ne!(before_rev.as_deref(), Some(after_rev.as_str()));

    let encode = |g: &Grammar| pg_service::encode_runtime_payload(g).expect("encodes");
    let (before, after) = (encode(&grammar), encode(&changed));
    assert_eq!(before.bytes, after.bytes);
}

#[test]
fn translate_explain_reports_per_piece_provenance_and_error_reasons() {
    let session = session(example());
    let req = json!({"id": "1", "op": "parse", "word": "zedwezimix", "analyses": true, "translation": "explain"});
    let answer = ask(&session, &req);
    assert_eq!(answer["translation"]["status"], "ok", "{answer}");
    let row = &answer["translation"]["readings"][0];
    let explain = &row["explain"];
    let pieces = explain["pieces"].as_array().expect("explain pieces");
    assert_eq!(pieces.len(), 4, "{explain}");
    assert_eq!(pieces[3]["outcome"], "not-said");
    assert_eq!(pieces[3]["errorReason"], "unmapped-tag");

    let req2 = json!({"id": "2", "op": "parse", "word": "zedwezokokim", "analyses": true, "translation": "explain"});
    let answer2 = ask(&session, &req2);
    let pieces2 = answer2["translation"]["readings"][0]["explain"]["pieces"]
        .as_array()
        .expect("explain pieces");
    assert!(pieces2.iter().any(|p| p["outcome"] == "said"));
    assert!(pieces2
        .iter()
        .any(|p| p["outcome"] == "dropped" && p["dropReason"] == "repeated"));
}

#[test]
fn translate_ir_emits_schema_version_revision_sem_ops_and_flags() {
    let grammar = example();
    let expected_rev = grammar
        .lexicon_catalog
        .as_ref()
        .unwrap()
        .translation_revision
        .clone()
        .unwrap();
    let session = session(grammar);
    let req = json!({"id": "1", "op": "parse", "word": "zedwezim", "analyses": true, "translation": "ir"});
    let answer = ask(&session, &req);
    let tr = &answer["translation"];
    assert_eq!(tr["status"], "ok", "{answer}");
    assert_eq!(tr["irSchemaVersion"], 1);
    assert_eq!(tr["translationRevision"], expected_rev);
    let ir = &tr["irReadings"][0];
    assert_eq!(ir["readingId"], "r0");
    assert_eq!(ir["source"], "composed");
    assert_eq!(ir["isUncertain"], false);
    assert_eq!(ir["nUnmappedTags"], 0);
    assert_eq!(ir["nSlotConflicts"], 0);
    let pieces = ir["pieces"].as_array().expect("ir pieces");
    assert!(pieces.iter().any(|p| {
        p["semOps"]
            .as_array()
            .is_some_and(|ops| ops.iter().any(|op| op["op"] == "tense"))
    }));
}

#[test]
fn catalog_source_id_on_pos_and_features_composes_without_changing_grammar_id() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../pg-fwdata/tests/data/word-translation.fwdata");
    let (base_snap, _) = pg_fwdata::import_file(&path).expect("imports");
    let mut tagged_snap = base_snap.clone();

    // Stamp CatalogSourceId on the morphosyntactic features without altering names/abbrs.
    let ms = &mut tagged_snap.feature_systems.morphosyntactic;
    for f in &mut ms.closed_features {
        match f.abbreviation.as_str() {
            "tense" => {
                f.catalog_source_id = Some("fTense".into());
                for v in &mut f.values {
                    if v.abbreviation == "past" {
                        v.catalog_source_id = Some("vPst".into());
                    }
                }
            }
            "person" => {
                f.catalog_source_id = Some("fPers".into());
                for v in &mut f.values {
                    match v.abbreviation.as_str() {
                        "1" => v.catalog_source_id = Some("v1".into()),
                        "3" => v.catalog_source_id = Some("v3".into()),
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    assert_eq!(base_snap.grammar_hash(), tagged_snap.grammar_hash());

    let (base_g, _) = pg_grammar::compile::test_support::compile_grammar(&base_snap).unwrap();
    let (tagged_g, _) = pg_grammar::compile::test_support::compile_grammar(&tagged_snap).unwrap();
    let encode = |g: &Grammar| pg_service::encode_runtime_payload(g).expect("encodes");
    assert_eq!(encode(&base_g).bytes, encode(&tagged_g).bytes);

    let answer = translated(&session(tagged_g), "zedwezim");
    assert_eq!(texts(&answer), ["I sang"]);
    assert_eq!(readings(&answer)[0]["source"], "composed");
}

#[test]
fn gloss_independent_ir_emits_sem_ops_even_without_english_stem_gloss() {
    let mut grammar = example();
    let catalog = grammar.lexicon_catalog.as_mut().unwrap();
    for entry in catalog.entries.values_mut() {
        for sense in &mut entry.senses {
            if sense.gloss.values().any(|g| g == "sing") {
                sense.gloss.clear();
            }
        }
    }
    let session = session(grammar);
    let req = json!({"id": "1", "op": "parse", "word": "zedwezim", "analyses": true, "translation": "ir"});
    let answer = ask(&session, &req);
    let ir = &answer["translation"]["irReadings"][0];
    let pieces = ir["pieces"].as_array().expect("ir pieces");
    assert!(pieces.iter().any(|p| {
        p["semOps"].as_array().is_some_and(|ops| {
            ops.iter()
                .any(|op| op["op"] == "tense" && op["value"] == "past")
        })
    }));
    assert!(pieces.iter().any(|p| {
        p["semOps"].as_array().is_some_and(|ops| {
            ops.iter()
                .any(|op| op["op"] == "person" && op["value"] == "first")
        })
    }));
    assert!(ir.get("meaningNode").is_some(), "missing meaningNode: {ir}");
    assert!(
        ir.get("realizationTier").is_some(),
        "missing realizationTier: {ir}"
    );
}

#[test]
fn name_flag_returns_source_name_only_for_unparsed_words() {
    let s = session(example());
    let unparsed = json!({
        "id": "1",
        "op": "parse",
        "word": "Kelnor",
        "analyses": true,
        "translation": true,
        "name": true
    });
    let answer = ask(&s, &unparsed);
    let rows = readings(&answer);
    assert_eq!(rows.len(), 1, "{answer}");
    assert_eq!(rows[0]["text"], "Kelnor");
    assert_eq!(rows[0]["source"], "name");
    assert_eq!(rows[0]["analyses"], json!([]));

    let parsed = json!({
        "id": "2",
        "op": "parse",
        "word": "klybeq",
        "analyses": true,
        "translation": true,
        "name": true
    });
    let answer = ask(&s, &parsed);
    let rows = readings(&answer);
    assert!(rows.iter().all(|r| r["source"] != "name"), "{answer}");

    let without_translation = json!({
        "id": "3",
        "op": "parse",
        "word": "Kelnor",
        "analyses": true,
        "name": true
    });
    let err = ask(&s, &without_translation);
    assert_eq!(err["code"], "bad_request", "{err}");

    let ir_name = json!({
        "id": "4",
        "op": "parse",
        "word": "Kelnor",
        "analyses": true,
        "translation": "ir",
        "name": true
    });
    let ir_answer = ask(&s, &ir_name);
    let ir_rows = ir_answer["translation"]["irReadings"]
        .as_array()
        .expect("irReadings present for name fallback");
    assert_eq!(ir_rows.len(), 1, "{ir_answer}");
    assert_eq!(ir_rows[0]["source"], "name");
    assert_eq!(
        ir_rows[0]["meaningNode"]["head"]["head"]["isProperName"],
        true
    );
    assert_eq!(
        ir_rows[0]["meaningNode"]["head"]["head"]["rootKey"],
        "Kelnor"
    );
}

#[test]
fn wfi_glosses_opt_in_changes_revision_preserves_runtime_and_ranks_first() {
    let base_grammar = example();
    let base_rev = base_grammar
        .lexicon_catalog
        .as_ref()
        .unwrap()
        .translation_revision
        .clone();
    assert_eq!(
        base_rev.as_deref(),
        Some(
            base_grammar
                .lexicon_catalog
                .as_ref()
                .unwrap()
                .compute_translation_revision()
                .as_str()
        )
    );

    let mut with_gloss = example();
    let catalog = with_gloss.lexicon_catalog.as_mut().unwrap();
    catalog.wfi_glosses.insert(
        "zedwezim".into(),
        vec!["I chanted".into(), "I hummed".into()],
    );
    let rev_with_gloss = catalog.compute_translation_revision();
    assert_ne!(base_rev.as_deref(), Some(rev_with_gloss.as_str()));

    let encode = |g: &Grammar| pg_service::encode_runtime_payload(g).expect("encodes");
    assert_eq!(encode(&base_grammar).bytes, encode(&with_gloss).bytes);

    let sess = session(with_gloss);

    // Default opt-out ignores WfiGlosses completely.
    let opt_out = ask(
        &sess,
        &json!({"id": "1", "op": "parse", "word": "zedwezim", "analyses": true, "translation": true}),
    );
    assert_eq!(opt_out["translation"]["readings"][0]["text"], "I sang");
    assert_eq!(opt_out["translation"]["readings"][0]["source"], "composed");

    // Explicit opt-in puts human-approved WfiGlosses first in deterministic order.
    let opt_in = ask(
        &sess,
        &json!({
            "id": "2",
            "op": "parse",
            "word": "zedwezim",
            "analyses": true,
            "translation": true,
            "includeWfiGlosses": true
        }),
    );
    let rows = opt_in["translation"]["readings"].as_array().unwrap();
    assert_eq!(rows[0]["text"], "I chanted");
    assert_eq!(rows[0]["source"], "word-gloss");
    assert_eq!(rows[1]["text"], "I hummed");
    assert_eq!(rows[1]["source"], "word-gloss");
    assert_eq!(rows[2]["text"], "I sang");
    assert_eq!(rows[2]["source"], "composed");

    // Validation requires translation when includeWfiGlosses is true.
    let rejected = ask(
        &sess,
        &json!({
            "id": "3",
            "op": "parse",
            "word": "zedwezim",
            "analyses": true,
            "includeWfiGlosses": true
        }),
    );
    assert_eq!(rejected["type"], "error");
}

#[test]
fn changing_morph_type_changes_translation_revision() {
    let base = example();
    let base_rev = base
        .lexicon_catalog
        .as_ref()
        .unwrap()
        .compute_translation_revision();

    let mut changed_entry = example();
    let entry = changed_entry
        .lexicon_catalog
        .as_mut()
        .unwrap()
        .entries
        .values_mut()
        .find(|e| e.morph_type == pg_snapshot::MorphType::Prefix)
        .expect("a prefix entry");
    entry.morph_type = pg_snapshot::MorphType::Suffix;
    let entry_rev = changed_entry
        .lexicon_catalog
        .as_ref()
        .unwrap()
        .compute_translation_revision();
    assert_ne!(base_rev, entry_rev);

    let mut changed_allomorph = example();
    let allomorph = changed_allomorph
        .lexicon_catalog
        .as_mut()
        .unwrap()
        .entries
        .values_mut()
        .find_map(|e| e.allomorphs.first_mut())
        .expect("an allomorph");
    allomorph.morph_type = if allomorph.morph_type == pg_snapshot::MorphType::Suffix {
        pg_snapshot::MorphType::Prefix
    } else {
        pg_snapshot::MorphType::Suffix
    };
    let allomorph_rev = changed_allomorph
        .lexicon_catalog
        .as_ref()
        .unwrap()
        .compute_translation_revision();
    assert_ne!(base_rev, allomorph_rev);
}
