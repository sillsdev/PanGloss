//! Service-level tests for the read-only `lexiconSuppliedRoots` serve op.

use std::collections::BTreeSet;
use std::sync::Arc;

use pg_lexicon::{AddRequest, EntryId, LexiconDocument, ValidationState};
use pg_parse::EngineConfig;
use pg_service::{CallCtx, CancelToken, GrammarSource, LoadReport, Request, Session};
use pg_snapshot::lexicon::{Allomorph, LexEntry, Msa, Sense};
use pg_snapshot::morphology::{MorphType, PartOfSpeech};
use pg_snapshot::WsForm;
use serde_json::{json, Value};

const TOY_XML: &str = include_str!("../../../tools/fixtures/supplied-lexicon-host-smoke.xml");

const POS_NOUN: &str = "00000000-0000-0000-0000-00000000000b";
const POS_VERB: &str = "00000000-0000-0000-0000-00000000000c";
const POS_PROPER: &str = "00000000-0000-0000-0000-0000000000e1";
const POS_PLACE: &str = "00000000-0000-0000-0000-0000000000e2";

fn call(session: &Session, fields: Value, cancel: &CancelToken) -> Value {
    let mut req = fields;
    req["id"] = json!("sr1");
    req["op"] = json!("lexiconSuppliedRoots");
    let response = match Request::from_value(req) {
        Ok(request) => pg_service::handle(
            session,
            request,
            &CallCtx {
                cancel,
                marks: None,
            },
        ),
        Err(refused) => *refused,
    };
    serde_json::to_value(response).unwrap()
}

fn call_op(session: &Session, fields: Value) -> Value {
    call(session, fields, &CancelToken::new())
}

fn ws(tag: &str, form: &str) -> WsForm {
    WsForm {
        ws: tag.to_string(),
        form: form.to_string(),
    }
}

fn empty_pos(guid: &str, name: &str, abbr: &str, children: Vec<PartOfSpeech>) -> PartOfSpeech {
    PartOfSpeech {
        guid: guid.to_string(),
        name: name.to_string(),
        abbreviation: abbr.to_string(),
        catalog_source_id: None,
        children,
        inflection_classes: Vec::new(),
        default_inflection_class: None,
        inflectable_features: Vec::new(),
        stem_names: Vec::new(),
        affix_slots: Vec::new(),
        affix_templates: Vec::new(),
    }
}

fn seed_entry(guid_base: u32, form: &str, pos_guid: &str, gloss: &str) -> LexEntry {
    let e_guid = format!("00000000-0000-0000-0000-{guid_base:012x}");
    let a_guid = format!("00000000-0000-0000-0000-{:012x}", guid_base + 1);
    let m_guid = format!("00000000-0000-0000-0000-{:012x}", guid_base + 2);
    let s_guid = format!("00000000-0000-0000-0000-{:012x}", guid_base + 3);
    LexEntry {
        guid: e_guid,
        citation_form: vec![ws("fx", form)],
        lexeme_morph_type: MorphType::Stem,
        allomorphs: vec![Allomorph {
            guid: a_guid,
            morph_type: MorphType::Stem,
            is_abstract: false,
            forms: vec![ws("fx", form)],
            environments: Vec::new(),
            positions: Vec::new(),
            stem_name: None,
            inflection_classes: Vec::new(),
            ms_env_features: None,
            ms_env_part_of_speech: None,
            process: None,
        }],
        msas: vec![Msa::Stem {
            guid: m_guid.clone(),
            part_of_speech: Some(pos_guid.to_string()),
            from_parts_of_speech: Vec::new(),
            slots: Vec::new(),
            features: None,
            inflection_class: None,
            exception_features: Vec::new(),
        }],
        senses: vec![Sense {
            guid: s_guid,
            gloss: vec![ws("en", gloss)],
            definition: Vec::new(),
            msa: Some(m_guid),
        }],
        entry_refs: Vec::new(),
    }
}

fn hierarchy_snapshot() -> pg_snapshot::Snapshot {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../docs/divergences/evidence/071/kat-snapshot.json");
    let text = std::fs::read_to_string(&path).unwrap();
    let mut snapshot: pg_snapshot::Snapshot = serde_json::from_str(&text).unwrap();

    let place = empty_pos(POS_PLACE, "Place\u{0301} Noun", "n.prop.place", Vec::new());
    let proper = empty_pos(POS_PROPER, "Proper Noun", "n.prop", vec![place]);
    let noun = snapshot
        .morphology
        .parts_of_speech
        .iter_mut()
        .find(|p| p.guid == POS_NOUN)
        .unwrap();
    noun.children.push(proper);

    snapshot
        .lexicon
        .entries
        .push(seed_entry(0x100, "kat", POS_NOUN, "nounseed"));
    snapshot
        .lexicon
        .entries
        .push(seed_entry(0x110, "taki", POS_PROPER, "propseed"));
    snapshot
        .lexicon
        .entries
        .push(seed_entry(0x120, "kaka", POS_PLACE, "placeseed"));
    snapshot
        .lexicon
        .entries
        .push(seed_entry(0x130, "tata", POS_VERB, "verbseed"));
    snapshot
}

fn enable_gloss_language(session: &Session) {
    let lex = session.lexicon().unwrap();
    let mut doc = lex.export_document();
    doc.gloss_language = Some("en".into());
    lex.import_document(doc).unwrap();
}

fn session_of_snapshot(snapshot: &pg_snapshot::Snapshot) -> Session {
    let (grammar, _) = pg_grammar::compile::test_support::compile_grammar(snapshot).unwrap();
    let session = Session::open(
        Arc::new(grammar),
        GrammarSource {
            semantic_hash: snapshot.grammar_hash(),
            writing_system_digest: Some(snapshot.writing_system_digest()),
        },
        EngineConfig::cli(),
        LoadReport::default(),
    );
    enable_gloss_language(&session);
    session
}

fn sig_for_pos(session: &Session, pos_guid: &str) -> pg_lexicon::SignatureId {
    session
        .lexicon()
        .unwrap()
        .catalog()
        .signatures()
        .iter()
        .find(|sig| sig.pos.as_ref().is_some_and(|p| p.id == pos_guid))
        .unwrap_or_else(|| panic!("no signature for POS {pos_guid}"))
        .id
        .clone()
}

fn add_root(session: &Session, stem: &str, gloss: &str, pos_guid: &str) -> String {
    let lex = session.lexicon().unwrap();
    let sig = sig_for_pos(session, pos_guid);
    let res = lex
        .add(AddRequest {
            stem: stem.to_string(),
            gloss: gloss.to_string(),
            signatures: vec![sig],
            expected_revision: None,
        })
        .unwrap();
    res.value.id.as_str().to_string()
}

fn id_set(ans: &Value) -> BTreeSet<String> {
    ans["ids"]
        .as_array()
        .unwrap_or_else(|| panic!("missing ids: {ans}"))
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect()
}

fn apply_lexicon(session: &Session, doc: &LexiconDocument) -> Value {
    let req = json!({
        "id": "lex1",
        "op": "lexicon",
        "document": doc,
    });
    let response = pg_service::handle(
        session,
        Request::from_value(req).unwrap(),
        &CallCtx {
            cancel: &CancelToken::new(),
            marks: None,
        },
    );
    serde_json::to_value(response).unwrap()
}

#[test]
fn class_matches_descendants_by_name_abbr_label_and_guid_with_nfc_folding() {
    let session = session_of_snapshot(&hierarchy_snapshot());
    let id_n = add_root(&session, "ka", "Zz", POS_NOUN);
    let id_prop = add_root(&session, "ta", "Zz probe", POS_PROPER);
    let id_place = add_root(&session, "kata", "cafe\u{0301}", POS_PLACE);
    let id_v = add_root(&session, "taka", "Zz", POS_VERB);

    let all_nouns = BTreeSet::from([id_n.clone(), id_prop.clone(), id_place.clone()]);
    for query in ["n", "N", "Noun", "noun", POS_NOUN, &POS_NOUN.to_uppercase()] {
        let ans = call_op(&session, json!({"class": query}));
        assert_eq!(ans["type"], "result", "{query}: {ans}");
        assert_eq!(ans["op"], "lexiconSuppliedRoots");
        assert_eq!(ans["complete"], true);
        assert!(ans.get("stopReason").is_none(), "{ans}");
        assert_eq!(id_set(&ans), all_nouns, "class={query}: {ans}");
    }

    // Subclass matches itself and its child, not its parent or sibling.
    let prop_and_place = BTreeSet::from([id_prop.clone(), id_place.clone()]);
    for query in ["n.prop", "proper noun", POS_PROPER] {
        let ans = call_op(&session, json!({"class": query}));
        assert_eq!(id_set(&ans), prop_and_place, "class={query}: {ans}");
    }

    // Grandchild matches NFC-folded composed query against decomposed POS name.
    let ans = call_op(&session, json!({"class": "place noun"}));
    assert!(id_set(&ans).is_empty(), "accent mismatch should not match");
    let ans = call_op(&session, json!({"class": "plac\u{00e9} noun"}));
    assert_eq!(id_set(&ans), BTreeSet::from([id_place.clone()]));
    let ans = call_op(&session, json!({"class": "plac\u{0065}\u{0301} noun"}));
    assert_eq!(id_set(&ans), BTreeSet::from([id_place.clone()]));
    let ans = call_op(&session, json!({"class": "PLAC\u{00c9} NOUN"}));
    assert_eq!(id_set(&ans), BTreeSet::from([id_place.clone()]));

    // Sibling verb is isolated from noun queries.
    let ans = call_op(&session, json!({"class": "v"}));
    assert_eq!(id_set(&ans), BTreeSet::from([id_v.clone()]));

    // Unknown class returns an empty complete answer.
    let ans = call_op(&session, json!({"class": "nonexistent"}));
    assert_eq!(ans["complete"], true);
    assert!(id_set(&ans).is_empty());

    // Neither filter returns all active supplied roots, sorted and deduplicated.
    let ans = call_op(&session, json!({}));
    let expected_all = BTreeSet::from([id_n, id_prop, id_place, id_v]);
    assert_eq!(id_set(&ans), expected_all);
    let ids: Vec<&str> = ans["ids"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    let mut sorted = ids.clone();
    sorted.sort();
    assert_eq!(ids, sorted, "ids must be sorted deterministically");
}

#[test]
fn gloss_is_whole_exact_nfc_case_insensitive_and_combines_with_class() {
    let session = session_of_snapshot(&hierarchy_snapshot());
    let id_n_zz = add_root(&session, "ka", "Zz", POS_NOUN);
    let _id_n_probe = add_root(&session, "ta", "Zz probe", POS_NOUN);
    let id_place_cafe = add_root(&session, "kata", "cafe\u{0301}", POS_PLACE);
    let id_v_zz = add_root(&session, "taka", "zz", POS_VERB);
    let _id_empty = add_root(&session, "kaka", "", POS_NOUN);

    // Whole gloss "Zz" matches "Zz" and "zz", NOT "Zz probe".
    let ans = call_op(&session, json!({"gloss": "Zz"}));
    assert_eq!(ans["complete"], true);
    assert_eq!(
        id_set(&ans),
        BTreeSet::from([id_n_zz.clone(), id_v_zz.clone()]),
        "{ans}"
    );

    // NFC + case-insensitive matching.
    let ans = call_op(&session, json!({"gloss": "CAF\u{00c9}"}));
    assert_eq!(id_set(&ans), BTreeSet::from([id_place_cafe.clone()]));

    // Combined class + gloss filter is conjunction (AND).
    let ans = call_op(&session, json!({"class": "Noun", "gloss": "zz"}));
    assert_eq!(id_set(&ans), BTreeSet::from([id_n_zz]));

    let ans = call_op(&session, json!({"class": "v", "gloss": "zz"}));
    assert_eq!(id_set(&ans), BTreeSet::from([id_v_zz]));

    let ans = call_op(&session, json!({"class": "n.prop", "gloss": "caf\u{00e9}"}));
    assert_eq!(id_set(&ans), BTreeSet::from([id_place_cafe]));

    let ans = call_op(&session, json!({"class": "v", "gloss": "caf\u{00e9}"}));
    assert!(id_set(&ans).is_empty());
}

#[test]
fn returns_all_matches_beyond_500_row_cap_and_reflects_live_session_and_inactive_exclusion() {
    let session = session_of_snapshot(&hierarchy_snapshot());
    let lex = session.lexicon().unwrap();
    let noun_sig = sig_for_pos(&session, POS_NOUN);

    let mut expected = BTreeSet::new();
    for i in 0..520usize {
        let mut stem = String::with_capacity(20);
        for bit in 0..10 {
            stem.push(if (i >> bit) & 1 == 0 { 'k' } else { 't' });
            stem.push('a');
        }
        let res = lex
            .add(AddRequest {
                stem,
                gloss: "bulk".to_string(),
                signatures: vec![noun_sig.clone()],
                expected_revision: None,
            })
            .unwrap();
        expected.insert(res.value.id.as_str().to_string());
    }

    // Add one inactive entry via document import; it must NOT be returned.
    let mut doc = lex.export_document();
    let mut inactive = doc.entries[0].clone();
    inactive.id = EntryId::parse("pgl_AAAAAAAAAAAAAAAAAAAAAQ").unwrap();
    inactive.stem = "99999".to_string();
    inactive.gloss = "bulk".to_string();
    inactive.state = ValidationState::Inactive {
        diagnostics: vec!["invalidShape".to_string()],
    };
    doc.entries.push(inactive);
    let replaced = apply_lexicon(&session, &doc);
    assert_eq!(replaced["type"], "result", "{replaced}");

    let ans = call_op(&session, json!({"class": "n", "gloss": "bulk"}));
    assert_eq!(ans["complete"], true);
    assert_eq!(id_set(&ans).len(), 520, "must not cap at 500");
    assert_eq!(id_set(&ans), expected);

    // Replace with a single updated entry and verify old IDs disappear.
    let mut small = doc.clone();
    small.entries.truncate(1);
    let kept_id = small.entries[0].id.as_str().to_string();
    small.entries[0].gloss = "updated".to_string();
    let replaced = apply_lexicon(&session, &small);
    assert_eq!(replaced["type"], "result", "{replaced}");
    assert!(id_set(&call_op(&session, json!({"gloss": "bulk"}))).is_empty());
    assert_eq!(
        id_set(&call_op(&session, json!({"gloss": "updated"}))),
        BTreeSet::from([kept_id])
    );

    // Clear lexicon completely.
    let mut empty = small;
    empty.entries.clear();
    let replaced = apply_lexicon(&session, &empty);
    assert_eq!(replaced["type"], "result", "{replaced}");
    assert!(id_set(&call_op(&session, json!({}))).is_empty());
}

#[test]
fn cancelled_request_reports_stopped_answer_instead_of_partial_ids() {
    let session = session_of_snapshot(&hierarchy_snapshot());
    add_root(&session, "ka", "Zz", POS_NOUN);

    let cancel = CancelToken::new();
    cancel.cancel();
    let ans = call(&session, json!({"class": "n"}), &cancel);
    assert_eq!(ans["type"], "result", "{ans}");
    assert_eq!(ans["op"], "lexiconSuppliedRoots");
    assert_eq!(ans["complete"], false, "{ans}");
    assert_eq!(ans["stopReason"], "cancelled", "{ans}");
    assert_eq!(ans["ids"], json!([]), "{ans}");
}

#[test]
fn rejects_blank_filters_and_unknown_fields() {
    let session = session_of_snapshot(&hierarchy_snapshot());
    for bad in [
        json!({"class": ""}),
        json!({"class": "   "}),
        json!({"gloss": ""}),
        json!({"gloss": "\t\n"}),
        json!({"unknown": true}),
    ] {
        let ans = call_op(&session, bad.clone());
        assert_eq!(ans["type"], "error", "{bad}: {ans}");
        assert_eq!(ans["code"], "bad_request", "{bad}: {ans}");
    }
}

#[test]
fn works_on_hc_xml_grammar() {
    let session = Session::open_hc_xml(TOY_XML, EngineConfig::cli()).expect("fixture loads");
    enable_gloss_language(&session);
    let lex = session.lexicon().unwrap();
    let sig = lex.catalog().signatures()[0].clone();
    let pos_id = sig.pos.as_ref().unwrap().id.clone();
    let res = lex
        .add(AddRequest {
            stem: "lumi".to_string(),
            gloss: "light".to_string(),
            signatures: vec![sig.id],
            expected_revision: None,
        })
        .unwrap();
    let id = res.value.id.as_str().to_string();

    let by_pos = call_op(&session, json!({"class": pos_id}));
    assert_eq!(by_pos["complete"], true);
    assert_eq!(id_set(&by_pos), BTreeSet::from([id.clone()]));

    let by_gloss = call_op(&session, json!({"gloss": "LIGHT"}));
    assert_eq!(id_set(&by_gloss), BTreeSet::from([id]));
}
