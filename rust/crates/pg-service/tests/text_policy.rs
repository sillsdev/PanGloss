//! End-to-end `textPolicy` op, 3-layer merge, `PackManifest.text_policy`, `inputsStamp`, and `check` / `segment` integration.

use std::sync::Arc;

use pg_pack::PackManifest;
use pg_parse::EngineConfig;
use pg_service::rich_trace::TraceMetadata;
use pg_service::{
    CallCtx, CancelToken, GrammarSource, LoadReport, MarksDocument, Request, Session, SpellingMark,
    SpellingMarks, WordListsDocument, MAX_TEXT_POLICY_BYTES,
};
use serde_json::{json, Value};

const TOY_XML: &str = include_str!("../../../tools/fixtures/supplied-lexicon-host-smoke.xml");
const KAT_SNAPSHOT: &str =
    include_str!("../../../../docs/divergences/evidence/071/kat-snapshot.json");

fn toy_session(vernacular: Option<&str>) -> Session {
    let grammar = Arc::new(pg_grammar::load(TOY_XML).expect("toy fixture loads"));
    let mut metadata = TraceMetadata::default();
    if let Some(lang) = vernacular {
        metadata.vernacular_writing_systems = vec![lang.to_string()];
    }
    Session::open(
        grammar,
        GrammarSource {
            semantic_hash: "ab".repeat(32),
            writing_system_digest: vernacular.map(|_| "cd".repeat(32)),
        },
        EngineConfig::cli().with_work_cap(5_000_000),
        LoadReport {
            metadata,
            ..LoadReport::default()
        },
    )
}

fn kat_session() -> Session {
    kat_session_from(KAT_SNAPSHOT)
}

/// The kat grammar with the root `kat` rewritten to the letterless root `1` (a digit phoneme is added to the inventory).
fn kat_digit_root_session() -> Session {
    let mut doc: Value = serde_json::from_str(KAT_SNAPSHOT).expect("kat snapshot json");
    let mut phoneme = doc["phonology"]["phonemes"][0].clone();
    phoneme["guid"] = json!("00000000-0000-0000-0000-0000000000f1");
    phoneme["name"] = json!("1");
    phoneme["representations"][0]["form"] = json!("1");
    doc["phonology"]["phonemes"]
        .as_array_mut()
        .unwrap()
        .push(phoneme);
    let entry = &mut doc["lexicon"]["entries"][0];
    entry["citationForm"][0]["form"] = json!("1");
    entry["allomorphs"][0]["forms"][0]["form"] = json!("1");
    kat_session_from(&doc.to_string())
}

fn kat_session_from(snapshot_json: &str) -> Session {
    let snapshot = pg_snapshot::Snapshot::from_json(snapshot_json).expect("kat snapshot");
    let compiled =
        pg_grammar::compile_project(&snapshot, &pg_grammar::compile::CompileOptions::default())
            .expect("kat compiles");
    let metadata = TraceMetadata {
        vernacular_writing_systems: snapshot.project.vernacular_writing_systems.clone(),
        exemplar_characters: vec!["k".into(), "a".into(), "d".into(), "t".into(), "'".into()],
        ..TraceMetadata::default()
    };
    Session::open(
        Arc::new(compiled.grammar),
        GrammarSource {
            semantic_hash: snapshot.grammar_hash(),
            writing_system_digest: Some(snapshot.writing_system_digest()),
        },
        EngineConfig::cli().with_work_cap(5_000_000),
        LoadReport {
            metadata,
            ..LoadReport::default()
        },
    )
}

fn ask_with_marks(
    session: &Session,
    marks: Option<&SpellingMarks>,
    op: &str,
    fields: Value,
) -> Value {
    let mut line = fields;
    line["id"] = json!("req1");
    line["op"] = json!(op);
    let response = match Request::from_value(line) {
        Ok(request) => pg_service::handle(
            session,
            request,
            &CallCtx {
                cancel: &CancelToken::new(),
                marks,
            },
        ),
        Err(refused) => *refused,
    };
    serde_json::to_value(response).expect("response serializes")
}

fn ask(session: &Session, op: &str, fields: Value) -> Value {
    ask_with_marks(session, None, op, fields)
}

fn pack_manifest_with_policy(policy_toml: Option<&str>) -> PackManifest {
    let json = json!({
        "manifest_schema_version": pg_pack::MANIFEST_SCHEMA_VERSION,
        "grammar_id": "synthetic-grammar",
        "package_fingerprint": "0".repeat(64),
        "required_runtime_features": {
            "payload_format_version": 1,
            "runtime_operations": [],
            "foma_feature_level": 1,
            "hc_port_semver": [1, 0, 0],
            "extensions": []
        },
        "fst_health": {
            "schema": "pangloss.fst-health",
            "schemaVersion": 7,
            "admission": "within_limits",
            "findings": []
        },
        "backend_assessments": [],
        "created_by": "synthetic-test",
        "created_at": "2026-12-19T00:00:00Z",
        "text_policy": policy_toml,
    });
    PackManifest::from_json(&json.to_string()).expect("synthetic PackManifest JSON parses")
}

#[test]
fn text_policy_op_modes_validation_and_file_path() {
    let session = toy_session(Some("xx"));

    // Default mode with neither document nor path -> get.
    let get0 = ask(&session, "textPolicy", json!({}));
    assert_eq!(get0["type"], "result");
    assert_eq!(get0["changed"], false);
    assert_eq!(get0["hasPgpackBaseline"], false);
    assert_eq!(get0["hasWorkspaceOverride"], false);
    assert_eq!(get0["policy"]["format"], "pangloss-text-policy/v1");
    assert_eq!(get0["policy"]["nonWordRules"]["noLetter"], true);
    assert_eq!(get0["provenance"]["nonWordRules"]["noLetter"], "default");

    // Invalid combinations fail loudly with bad_request.
    for bad in [
        json!({"document": "format = \"pangloss-text-policy/v1\"", "path": "/tmp/x.toml"}),
        json!({"mode": "get", "document": "format = \"pangloss-text-policy/v1\""}),
        json!({"mode": "clear", "path": "/tmp/x.toml"}),
        json!({"mode": "set"}),
        json!({"path": ""}),
        json!({"extraField": true}),
        json!({"document": "format = \"pangloss-text-policy/v1\"\nlanguage = \"fr\"\n"}),
    ] {
        let err = ask(&session, "textPolicy", bad);
        assert_eq!(err["type"], "error", "expected error: {err}");
        assert_eq!(err["code"], "bad_request", "{err}");
    }

    // Positioned TOML error exposes 1-based line and column beside message on the wire.
    let syntax_err = ask(
        &session,
        "textPolicy",
        json!({"document": "format = \"pangloss-text-policy/v1\"\nbogus = 1\n"}),
    );
    assert_eq!(syntax_err["code"], "bad_request", "{syntax_err}");
    assert_eq!(syntax_err["line"], 2, "{syntax_err}");
    assert_eq!(syntax_err["column"], 1, "{syntax_err}");

    // Set via path and verify oversized file is refused.
    let dir = tempfile::tempdir().unwrap();
    let policy_path = dir.path().join("policy.toml");
    std::fs::write(
        &policy_path,
        "format = \"pangloss-text-policy/v1\"\n[non_word_rules]\nurls = true\n",
    )
    .unwrap();
    let set_via_path = ask(
        &session,
        "textPolicy",
        json!({"path": policy_path.to_str().unwrap()}),
    );
    assert_eq!(set_via_path["type"], "result", "{set_via_path}");
    assert_eq!(set_via_path["changed"], true);
    assert_eq!(set_via_path["hasWorkspaceOverride"], true);
    assert_eq!(set_via_path["policy"]["nonWordRules"]["urls"], true);
    assert_eq!(
        set_via_path["provenance"]["nonWordRules"]["urls"],
        "workspace"
    );

    let big_path = dir.path().join("too-big.toml");
    std::fs::write(
        &big_path,
        format!(
            "format = \"pangloss-text-policy/v1\"\n# {}\n",
            "x".repeat(MAX_TEXT_POLICY_BYTES + 1)
        ),
    )
    .unwrap();
    let big_err = ask(
        &session,
        "textPolicy",
        json!({"path": big_path.to_str().unwrap()}),
    );
    assert_eq!(big_err["type"], "error");
    assert_eq!(big_err["code"], "bad_request");
}

#[test]
fn pgpack_baseline_workspace_merge_and_inputs_stamp_invariants() {
    let base_toml = r#"
format = "pangloss-text-policy/v1"
language = "xx"

[non_word_rules]
urls = true
no_letter = true

[segmentation]
joiners = ["'", "-"]
"#;
    let manifest = pack_manifest_with_policy(Some(base_toml));
    let session = toy_session(Some("xx"))
        .with_pack_manifest(&manifest)
        .expect("pack text_policy loads");
    let plain_session = toy_session(Some("xx"));

    let plain_stamp = plain_session.ready().inputs_stamp;
    let base_ready = session.ready().inputs_stamp;
    assert_ne!(base_ready, plain_stamp);

    let get_base = ask(&session, "textPolicy", json!({"mode": "get"}));
    assert_eq!(get_base["hasPgpackBaseline"], true);
    assert_eq!(get_base["hasWorkspaceOverride"], false);
    assert_eq!(get_base["provenance"]["nonWordRules"]["urls"], "pgpack");
    assert_eq!(get_base["provenance"]["nonWordRules"]["emails"], "default");
    assert_eq!(get_base["inputsStamp"], base_ready);

    // Apply sparse Layer 3 workspace override on top of Layer 2.
    let ws_toml = r#"
format = "pangloss-text-policy/v1"

[non_word_rules]
emails = true
no_letter = false

[segmentation.joiners]
remove = ["-"]
add = ["’"]
"#;
    let after_set = ask(&session, "textPolicy", json!({"document": ws_toml}));
    assert_eq!(after_set["changed"], true);
    assert_eq!(after_set["hasPgpackBaseline"], true);
    assert_eq!(after_set["hasWorkspaceOverride"], true);
    assert_eq!(after_set["policy"]["nonWordRules"]["urls"], true);
    assert_eq!(after_set["policy"]["nonWordRules"]["emails"], true);
    assert_eq!(after_set["policy"]["nonWordRules"]["noLetter"], false);
    assert_eq!(after_set["provenance"]["nonWordRules"]["urls"], "pgpack");
    assert_eq!(
        after_set["provenance"]["nonWordRules"]["emails"],
        "workspace"
    );
    assert_eq!(
        after_set["provenance"]["nonWordRules"]["noLetter"],
        "workspace"
    );
    assert_eq!(
        after_set["policy"]["segmentation"]["joiners"],
        json!(["'", "’"])
    );
    let stamp_after_set = after_set["inputsStamp"].as_str().unwrap().to_string();
    assert_ne!(stamp_after_set, base_ready);

    // Setting the exact same workspace override again reports changed: false.
    let after_repeat = ask(&session, "textPolicy", json!({"document": ws_toml}));
    assert_eq!(after_repeat["changed"], false);
    assert_eq!(after_repeat["inputsStamp"], stamp_after_set);

    // Another session with an identical effective policy in a single workspace layer has the same inputsStamp.
    let single_layer_toml = r#"
format = "pangloss-text-policy/v1"
language = "xx"

[non_word_rules]
urls = true
emails = true
no_letter = false

[segmentation]
joiners = ["'", "’"]
"#;
    let single = toy_session(Some("xx"))
        .with_workspace_text_policy(single_layer_toml)
        .unwrap();
    assert_eq!(single.ready().inputs_stamp, stamp_after_set);

    // Clearing Layer 3 reverts back to Layer 2 baseline and restores base_ready stamp.
    let cleared = ask(&session, "textPolicy", json!({"mode": "clear"}));
    assert_eq!(cleared["changed"], true);
    assert_eq!(cleared["hasPgpackBaseline"], true);
    assert_eq!(cleared["hasWorkspaceOverride"], false);
    assert_eq!(cleared["inputsStamp"], base_ready);

    // Clearing a plain session back to Layer 1 default restores plain_stamp.
    ask(
        &plain_session,
        "textPolicy",
        json!({"document": "format = \"pangloss-text-policy/v1\"\n[non_word_rules]\nurls = true\n"}),
    );
    assert_ne!(plain_session.ready().inputs_stamp, plain_stamp);
    let plain_cleared = ask(&plain_session, "textPolicy", json!({"mode": "clear"}));
    assert_eq!(plain_cleared["changed"], true);
    assert_eq!(plain_cleared["inputsStamp"], plain_stamp);
}

#[test]
fn check_applies_non_word_rules_precedence_equivalences_and_case_policy() {
    let base = kat_session();
    // Without textPolicy, check output matches Layer-1 baseline: only no_letter is on (#1528), so URLs stay checked and a date is ignored for having no letter.
    let baseline = ask(
        &base,
        "check",
        json!({"checks": [{"word": "https://example.invalid"}, {"word": "2026-12-18"}, {"word": "kad"}]}),
    );
    assert_eq!(baseline["results"][0]["status"], "incomplete");
    assert!(baseline["results"][0].get("ruleId").is_none());
    assert_eq!(baseline["results"][1]["status"], "ignored");
    assert_eq!(baseline["results"][1]["ruleId"], "policy.no-letter");
    assert_eq!(baseline["results"][2]["status"], "accepted");

    let policy = r#"
format = "pangloss-text-policy/v1"

[normalization]
case_policy = "title-case"

[[normalization.equivalences]]
id = "double-saltillo"
from = "ʼʼ"
to = "'"

[[normalization.equivalences]]
id = "saltillo"
from = "ʼ"
to = "'"

[[normalization.equivalences]]
id = "double-macron-a"
from = "āā"
to = "a"

[[normalization.equivalences]]
id = "macron-a"
from = "ā"
to = "a"

[non_word_rules]
no_letter = true
urls = true
paths_and_dates = true
all_caps = true
snake_case = true
"#;
    let res = ask(&base, "textPolicy", json!({"document": policy}));
    assert_eq!(res["type"], "result", "{res}");

    // Word lists accepted and spelling-marks correct outrank non_word_rules.
    let wl = WordListsDocument::from_lists(
        base.ready().writing_systems.as_ref().unwrap().vernacular[0]
            .tag
            .as_str(),
        ["QXZR"],
        [],
    )
    .unwrap();
    ask(&base, "wordLists", json!({"document": wl.to_file_text()}));
    let marks = SpellingMarks::bind(
        &base,
        vec![MarksDocument::from_marks(
            base.ready().writing_systems.as_ref().unwrap().vernacular[0]
                .tag
                .as_str(),
            None,
            [("qaa_bbb", SpellingMark::Approved)],
        )],
    )
    .unwrap();

    let checked = ask_with_marks(
        &base,
        Some(&marks),
        "check",
        json!({"checks": [
            {"word": "https://example.invalid"},
            {"word": "2026-12-18"},
            {"word": "12345"},
            {"word": "QXZK"},
            {"word": "QXZR"},
            {"word": "qaa_bbb"},
            {"word": "Kad"},
            {"word": "KAD"},
            {"word": "k\u{02bc}ad"},
            {"word": "k\u{0101}d"},
            {"word": "\u{02bc}\u{02bc}\u{03bb}d"},
            {"word": "k\u{0101}\u{0101}\u{03bb}d"}
        ]}),
    );
    let results = checked["results"].as_array().unwrap();
    assert_eq!(results[0]["status"], "ignored");
    assert_eq!(results[0]["source"], "policy");
    assert_eq!(results[0]["ruleId"], "policy.urls");

    assert_eq!(results[1]["status"], "ignored");
    assert_eq!(results[1]["source"], "policy");
    assert_eq!(results[1]["ruleId"], "policy.paths-and-dates");

    assert_eq!(results[2]["status"], "ignored");
    assert_eq!(results[2]["source"], "policy");
    assert_eq!(results[2]["ruleId"], "policy.no-letter");

    assert_eq!(results[3]["status"], "ignored");
    assert_eq!(results[3]["source"], "policy");
    assert_eq!(results[3]["ruleId"], "policy.all-caps");

    // Wordlist accepted wins over policy.all-caps.
    assert_eq!(results[4]["status"], "accepted");
    assert_eq!(results[4]["source"], "wordlist");
    assert!(results[4].get("ruleId").is_none());

    // FieldWorks correct mark wins over policy.snake-case.
    assert_eq!(results[5]["status"], "accepted");
    assert_eq!(results[5]["source"], "fieldworks");

    // Title-case folds "Kad" -> "kad" (accepted), while all-caps "KAD" (if not caught by all_caps) wouldn't fold.
    assert_eq!(results[6]["status"], "accepted");
    assert_eq!(results[6]["form"], "lowercase");
    assert_eq!(results[7]["status"], "ignored");
    assert_eq!(results[7]["ruleId"], "policy.all-caps");

    // Equivalence U+02BC -> ' runs before script_inventory: no outOfInventoryLetters for U+02BC.
    assert_eq!(results[8]["status"], "incomplete");
    assert!(results[8].get("outOfInventoryLetters").is_none());

    // Equivalence U+0101 -> a rewrites before script_inventory and grammar lookup: accepted without outOfInventoryLetters!
    assert_eq!(results[9]["status"], "accepted");
    assert!(results[9].get("outOfInventoryLetters").is_none());

    // Equivalence U+02BC U+02BC -> ' before Greek lambda maps foreign letter at=1 back to original at=2.
    assert_eq!(results[10]["foreignLetters"][0]["at"], 2);

    // Equivalence U+0101 U+0101 -> a before Greek lambda maps unsegmentableAt (charIndex=2, offset=2) back to original (charIndex=3, offset=5).
    assert_eq!(results[11]["foreignLetters"][0]["at"], 3);
    assert_eq!(
        results[11]["unsegmentableAt"],
        json!({"charIndex": 3, "offset": 5})
    );
}

#[test]
fn check_rejected_mark_with_non_word_policy_does_not_inflate_wordforms() {
    let base = toy_session(Some("xx"));
    let policy = r#"
format = "pangloss-text-policy/v1"

[non_word_rules]
all_caps = true
"#;
    ask(&base, "textPolicy", json!({"document": policy}));
    let marks = MarksDocument::from_marks("xx", None, [("QXZK", SpellingMark::Rejected)]);
    let marks = SpellingMarks::bind(&base, vec![marks]).unwrap();
    let checked = ask_with_marks(
        &base,
        Some(&marks),
        "check",
        json!({"checks": [{"word": "QXZK"}]}),
    );
    assert_eq!(checked["results"][0]["status"], "ignored");
    assert_eq!(checked["results"][0]["source"], "policy");
    assert_eq!(checked["results"][0]["ruleId"], "policy.all-caps");
    assert_eq!(checked["wordforms"], 0);
}

#[test]
fn check_turkic_case_locale_and_segment_joiners() {
    let session = toy_session(Some("tr"));
    let wl = WordListsDocument::from_lists("tr", ["\u{0131}kaz\u{0131}", "iboko"], []).unwrap();
    ask(
        &session,
        "wordLists",
        json!({"document": wl.to_file_text()}),
    );

    let policy = r#"
format = "pangloss-text-policy/v1"
language = "tr"

[normalization]
case_policy = "case-insensitive"
case_locale = "tr"

[segmentation]
joiners = ["-"]
"#;
    ask(&session, "textPolicy", json!({"document": policy}));

    let checked = ask(
        &session,
        "check",
        json!({"checks": [{"word": "IKAZI"}, {"word": "\u{0130}BOKO"}]}),
    );
    assert_eq!(checked["results"][0]["status"], "accepted");
    assert_eq!(checked["results"][0]["form"], "lowercase");
    assert_eq!(checked["results"][1]["status"], "accepted");
    assert_eq!(checked["results"][1]["form"], "lowercase");

    let seg_joins = ask(
        &session,
        "segment",
        json!({"mode": "joinsWords", "chars": ["-", "'", "x"]}),
    );
    assert_eq!(seg_joins["results"], json!([true, true, false]));

    let seg_words = ask(
        &session,
        "segment",
        json!({"mode": "words", "text": "ka-ta ta"}),
    );
    let words: Vec<&str> = seg_words["words"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| w["text"].as_str().unwrap())
        .collect();
    assert_eq!(words, vec!["ka-ta", "ta"]);
}

#[test]
fn check_preserves_raw_encoding_defects_and_remaps_nfc_and_unsegmentable_coordinates() {
    let base = kat_session();
    let policy_nfc = r#"
format = "pangloss-text-policy/v1"

[normalization]
unicode = "nfc"
"#;
    ask(&base, "textPolicy", json!({"document": policy_nfc}));

    // U+FB1D decomposes under NFC; raw encodingDefects keeps compatibility-ligature and never leaks into foreignLetters.
    let hebrew = ask(
        &base,
        "check",
        json!({"checks": [{"word": "\u{FB1D}"}, {"word": "\u{FB1D}\u{03BB}"}]}),
    );
    assert_eq!(hebrew["results"][0]["status"], "incomplete");
    assert!(hebrew["results"][0].get("foreignLetters").is_none());
    assert_eq!(
        hebrew["results"][0]["encodingDefects"],
        json!([{"at": 0, "char": "\u{FB1D}", "kind": "compatibility-ligature"}])
    );
    assert_eq!(
        hebrew["results"][1]["encodingDefects"],
        json!([{"at": 0, "char": "\u{FB1D}", "kind": "compatibility-ligature"}])
    );
    assert_eq!(hebrew["results"][1]["foreignLetters"][0]["at"], 1);

    // NFD prefix "a\u{0301}" composes under NFC; diagnostic `at` must report raw scalar index 2.
    let nfd = ask(
        &base,
        "check",
        json!({"checks": [
            {"word": "a\u{0301}\u{03BB}"},
            {"word": "a\u{0301}c"},
            {"word": "a\u{0301}\u{FB01}"}
        ]}),
    );
    assert_eq!(nfd["results"][0]["foreignLetters"][0]["at"], 2);
    assert_eq!(nfd["results"][1]["outOfInventoryLetters"][0]["at"], 2);
    assert_eq!(nfd["results"][2]["encodingDefects"][0]["at"], 2);

    // Combined NFC + equivalence remaps fix.changes, foreignLetters, and unsegmentableAt while keeping raw encodingDefects.
    let combined_policy = r#"
format = "pangloss-text-policy/v1"

[normalization]
unicode = "nfc"
case_policy = "case-insensitive"

[[normalization.equivalences]]
id = "precomposed-a-acute-to-k"
from = "á"
to = "k"

[[normalization.equivalences]]
id = "fi-lig-to-x"
from = "ﬁ"
to = "x"
"#;
    ask(&base, "textPolicy", json!({"document": combined_policy}));
    let combined = ask(
        &base,
        "check",
        json!({"checks": [
            {"word": "a\u{0301}\u{0430}d"},
            {"word": "a\u{0301}\u{03BB}"},
            {"word": "k\u{FB01}d"}
        ]}),
    );
    assert_eq!(combined["results"][0]["status"], "wrong-script");
    assert_eq!(combined["results"][0]["fix"]["changes"][0]["at"], 2);

    assert_eq!(combined["results"][1]["foreignLetters"][0]["at"], 2);
    assert_eq!(
        combined["results"][1]["unsegmentableAt"],
        json!({"charIndex": 2, "offset": 3})
    );
    assert_eq!(
        combined["results"][2]["encodingDefects"],
        json!([{"at": 1, "char": "\u{FB01}", "kind": "compatibility-ligature"}])
    );

    // Explicit per-request `casePolicy: "exact"` wins over active policy `case_policy = "case-insensitive"`.
    let default_case = ask(&base, "check", json!({"checks": [{"word": "Kad"}]}));
    assert_eq!(default_case["results"][0]["status"], "accepted");
    assert_eq!(default_case["results"][0]["form"], "lowercase");

    let explicit_exact = ask(
        &base,
        "check",
        json!({"casePolicy": "exact", "checks": [{"word": "Kad"}]}),
    );
    assert_ne!(explicit_exact["results"][0]["status"], "accepted");
}

#[test]
fn default_policy_treats_tokens_without_a_letter_as_non_words_and_user_layer_can_undo_it() {
    let session = kat_session();
    // `3rd` has a letter, so the no_letter rule leaves it alone.
    let words = ["123", "--", "3rd", "kad"];
    let checks: Vec<Value> = words.iter().map(|w| json!({"word": w})).collect();
    let reply = ask(&session, "check", json!({"checks": checks}));
    let r = reply["results"].as_array().unwrap();
    for i in [0, 1] {
        assert_eq!(r[i]["status"], "ignored", "{}", r[i]);
        assert_eq!(r[i]["source"], "policy", "{}", r[i]);
        assert_eq!(r[i]["ruleId"], "policy.no-letter", "{}", r[i]);
    }
    assert_ne!(r[2]["status"], "ignored", "{}", r[2]);
    assert_eq!(r[3]["status"], "accepted", "{}", r[3]);

    let classified = ask(&session, "classify", json!({"words": words}));
    let c = classified["results"].as_array().unwrap();
    for i in [0, 1] {
        assert_eq!(c[i]["bucket"], "non-word", "{}", c[i]);
        assert_eq!(c[i]["ruleId"], "policy.no-letter", "{}", c[i]);
    }
    assert_ne!(c[2]["bucket"], "non-word", "{}", c[2]);

    // A user layer with no_letter = false restores the old answer.
    let off = "format = \"pangloss-text-policy/v1\"\n[non_word_rules]\nno_letter = false\n";
    let set = ask(&session, "textPolicy", json!({"document": off}));
    assert_eq!(set["policy"]["nonWordRules"]["noLetter"], false, "{set}");
    let reply = ask(
        &session,
        "check",
        json!({"checks": [{"word": "123"}, {"word": "--"}]}),
    );
    for i in 0..2 {
        assert_ne!(reply["results"][i]["status"], "ignored", "{reply}");
        assert!(reply["results"][i].get("ruleId").is_none(), "{reply}");
    }
    let classified = ask(&session, "classify", json!({"words": ["123", "--"]}));
    for i in 0..2 {
        assert_ne!(
            classified["results"][i]["bucket"], "non-word",
            "{classified}"
        );
    }
}

#[test]
fn authored_letterless_root_is_ignored_by_default_and_accepted_with_no_letter_off() {
    let session = kat_digit_root_session();
    // The default policy runs no_letter before the grammar, so the authored root `1` reports `ignored`.
    let checked = ask(&session, "check", json!({"checks": [{"word": "1"}]}));
    assert_eq!(checked["results"][0]["status"], "ignored", "{checked}");
    assert_eq!(
        checked["results"][0]["ruleId"], "policy.no-letter",
        "{checked}"
    );
    let classified = ask(&session, "classify", json!({"words": ["1"]}));
    assert_eq!(
        classified["results"][0]["bucket"], "non-word",
        "{classified}"
    );

    // A user or pack layer with no_letter = false lets the grammar accept it again.
    let off = "format = \"pangloss-text-policy/v1\"\n[non_word_rules]\nno_letter = false\n";
    let set = ask(&session, "textPolicy", json!({"document": off}));
    assert_eq!(set["policy"]["nonWordRules"]["noLetter"], false, "{set}");
    let checked = ask(&session, "check", json!({"checks": [{"word": "1"}]}));
    assert_eq!(checked["results"][0]["status"], "accepted", "{checked}");
    let classified = ask(&session, "classify", json!({"words": ["1"]}));
    assert_eq!(
        classified["results"][0]["bucket"], "accepted",
        "{classified}"
    );
}

#[test]
fn text_policy_validate_valid_document_and_path_match_set_without_mutating() {
    let base_toml = r#"
format = "pangloss-text-policy/v1"
language = "xx"

[non_word_rules]
urls = true

[segmentation]
joiners = ["'", "-"]
"#;
    let manifest = pack_manifest_with_policy(Some(base_toml));
    let session = toy_session(Some("xx"))
        .with_pack_manifest(&manifest)
        .expect("pack text_policy loads");

    let before_get = ask(&session, "textPolicy", json!({"mode": "get"}));
    assert!(before_get.get("ok").is_none(), "{before_get}");
    assert!(before_get.get("errors").is_none(), "{before_get}");
    assert!(before_get.get("effectivePolicy").is_none(), "{before_get}");
    let stamp_before = before_get["inputsStamp"].clone();

    let ws_toml = r#"
format = "pangloss-text-policy/v1"
language = "xx"

[non_word_rules]
emails = true

[segmentation.joiners]
add = ["’"]
"#;
    let validated_doc = ask(
        &session,
        "textPolicy",
        json!({"mode": "validate", "document": ws_toml}),
    );
    assert_eq!(validated_doc["type"], "result", "{validated_doc}");
    assert_eq!(validated_doc["ok"], true, "{validated_doc}");
    assert_eq!(validated_doc["errors"], json!([]), "{validated_doc}");
    assert_eq!(validated_doc["changed"], false, "{validated_doc}");
    assert_eq!(
        validated_doc["inputsStamp"], stamp_before,
        "{validated_doc}"
    );
    assert_eq!(
        validated_doc["hasWorkspaceOverride"], false,
        "{validated_doc}"
    );
    assert_eq!(
        validated_doc["effectivePolicy"]["nonWordRules"]["urls"], true,
        "{validated_doc}"
    );
    assert_eq!(
        validated_doc["effectivePolicy"]["nonWordRules"]["emails"], true,
        "{validated_doc}"
    );
    assert_eq!(
        validated_doc["effectivePolicy"]["segmentation"]["joiners"],
        json!(["'", "-", "’"]),
        "{validated_doc}"
    );
    assert_eq!(
        validated_doc["policy"], before_get["policy"],
        "active policy must remain unchanged after validate"
    );

    // Same via path.
    let dir = tempfile::tempdir().unwrap();
    let policy_path = dir.path().join("candidate.toml");
    std::fs::write(&policy_path, ws_toml).unwrap();
    let validated_path = ask(
        &session,
        "textPolicy",
        json!({"mode": "validate", "path": policy_path.to_str().unwrap()}),
    );
    assert_eq!(validated_path["ok"], true, "{validated_path}");
    assert_eq!(
        validated_path["effectivePolicy"], validated_doc["effectivePolicy"],
        "{validated_path}"
    );
    assert_eq!(validated_path["inputsStamp"], stamp_before);

    // Session state is still unchanged, and `set` produces the exact same effective policy.
    let after_get = ask(&session, "textPolicy", json!({"mode": "get"}));
    assert_eq!(after_get, before_get);

    let applied = ask(
        &session,
        "textPolicy",
        json!({"mode": "set", "document": ws_toml}),
    );
    assert!(applied.get("ok").is_none(), "{applied}");
    assert!(applied.get("errors").is_none(), "{applied}");
    assert!(applied.get("effectivePolicy").is_none(), "{applied}");
    assert_eq!(applied["changed"], true, "{applied}");
    assert_eq!(
        applied["policy"], validated_doc["effectivePolicy"],
        "effectivePolicy must match what set produces"
    );
    let cleared = ask(&session, "textPolicy", json!({"mode": "clear"}));
    assert!(cleared.get("ok").is_none(), "{cleared}");
    assert!(cleared.get("errors").is_none(), "{cleared}");
    assert!(cleared.get("effectivePolicy").is_none(), "{cleared}");
}

#[test]
fn text_policy_validate_collects_multiple_errors_including_language_and_merge() {
    let base_toml = r#"
format = "pangloss-text-policy/v1"
language = "xx"

[normalization]
equivalences = [{ id = "base_eq", from = "ʼ", to = "'" }]
"#;
    let manifest = pack_manifest_with_policy(Some(base_toml));
    let session = toy_session(Some("xx"))
        .with_pack_manifest(&manifest)
        .expect("pack text_policy loads");
    let stamp_before = session.ready().inputs_stamp;

    let bad_doc = "\
format = \"pangloss-text-policy/v1\"
language = \"fr\"
bogus = 1

[normalization]
unicode = \"bad\"

[normalization.equivalences]
add = [{ id = \"base_eq\", from = \"x\", to = \"y\" }]
";
    let res = ask(
        &session,
        "textPolicy",
        json!({"mode": "validate", "document": bad_doc}),
    );
    assert_eq!(res["type"], "result", "{res}");
    assert_eq!(res["ok"], false, "{res}");
    assert_eq!(res["changed"], false, "{res}");
    assert_eq!(res["inputsStamp"], stamp_before, "{res}");
    assert!(res.get("effectivePolicy").is_none(), "{res}");

    let errors = res["errors"].as_array().expect("errors array");
    assert!(errors.len() >= 4, "expected >= 4 errors: {res}");
    let keys: Vec<_> = errors.iter().filter_map(|e| e["key"].as_str()).collect();
    for expected in [
        "bogus",
        "normalization.unicode",
        "language",
        "normalization.equivalences",
    ] {
        assert!(keys.contains(&expected), "missing {expected} in {errors:?}");
    }
    let lang_err = errors.iter().find(|e| e["key"] == "language").unwrap();
    assert_eq!(lang_err["line"], 2, "{lang_err}");
    assert_eq!(lang_err["column"], 12, "{lang_err}");
    let bogus_err = errors.iter().find(|e| e["key"] == "bogus").unwrap();
    assert_eq!(bogus_err["line"], 3, "{bogus_err}");
    assert_eq!(bogus_err["column"], 1, "{bogus_err}");
    let merge_err = errors
        .iter()
        .find(|e| e["key"] == "normalization.equivalences")
        .unwrap();
    assert!(merge_err.get("line").is_none(), "{merge_err}");
    assert!(merge_err.get("column").is_none(), "{merge_err}");
    assert_eq!(session.ready().inputs_stamp, stamp_before);
}

#[test]
fn text_policy_validate_syntax_error_over_cap_and_bad_requests() {
    let session = toy_session(Some("xx"));
    let stamp_before = session.ready().inputs_stamp;

    // TOML syntax error -> normal result with ok: false and 1 positioned error.
    let syntax = ask(
        &session,
        "textPolicy",
        json!({"mode": "validate", "document": "format = \"pangloss-text-policy/v1\"\n# e\u{0301}\nbad = @\n"}),
    );
    assert_eq!(syntax["type"], "result", "{syntax}");
    assert_eq!(syntax["ok"], false, "{syntax}");
    assert!(syntax.get("effectivePolicy").is_none(), "{syntax}");
    let errs = syntax["errors"].as_array().unwrap();
    assert_eq!(errs.len(), 1, "{syntax}");
    assert_eq!(errs[0]["line"], 3, "{syntax}");
    assert_eq!(errs[0]["column"], 7, "{syntax}");

    // Unicode scalar column counting on the offending line.
    let combining = ask(
        &session,
        "textPolicy",
        json!({"mode": "validate", "document": "format = \"pangloss-text-policy/v1\"\n[contact_languages]\nordered = [\"e\u{0301}\", 1]\n"}),
    );
    assert_eq!(combining["ok"], false, "{combining}");
    assert_eq!(combining["errors"][0]["line"], 3, "{combining}");
    assert_eq!(combining["errors"][0]["column"], 18, "{combining}");
    assert_eq!(
        combining["errors"][0]["key"], "contact_languages.ordered",
        "{combining}"
    );

    // Over-cap inline document -> ok: false.
    let too_big = format!(
        "format = \"pangloss-text-policy/v1\"\n# {}\n",
        "x".repeat(MAX_TEXT_POLICY_BYTES + 1)
    );
    let over_doc = ask(
        &session,
        "textPolicy",
        json!({"mode": "validate", "document": too_big}),
    );
    assert_eq!(over_doc["type"], "result", "{over_doc}");
    assert_eq!(over_doc["ok"], false, "{over_doc}");
    assert_eq!(
        over_doc["errors"].as_array().unwrap().len(),
        1,
        "{over_doc}"
    );
    assert!(over_doc["errors"][0].get("line").is_none(), "{over_doc}");
    assert!(over_doc.get("effectivePolicy").is_none(), "{over_doc}");

    // Over-cap file via path -> ok: false.
    let dir = tempfile::tempdir().unwrap();
    let big_path = dir.path().join("too-big.toml");
    std::fs::write(&big_path, &too_big).unwrap();
    let over_path = ask(
        &session,
        "textPolicy",
        json!({"mode": "validate", "path": big_path.to_str().unwrap()}),
    );
    assert_eq!(over_path["type"], "result", "{over_path}");
    assert_eq!(over_path["ok"], false, "{over_path}");
    assert_eq!(
        over_path["errors"].as_array().unwrap().len(),
        1,
        "{over_path}"
    );

    // Missing/unreadable path and invalid request shapes stay bad_request.
    let missing_path = dir.path().join("does-not-exist.toml");
    for bad in [
        json!({"mode": "validate"}),
        json!({"mode": "validate", "document": "format = \"pangloss-text-policy/v1\"", "path": "/tmp/x.toml"}),
        json!({"mode": "validate", "path": ""}),
        json!({"mode": "validate", "document": "format = \"pangloss-text-policy/v1\"", "unknownField": true}),
        json!({"mode": "validate", "path": missing_path.to_str().unwrap()}),
    ] {
        let err = ask(&session, "textPolicy", bad.clone());
        assert_eq!(err["type"], "error", "expected error for {bad}: {err}");
        assert_eq!(err["code"], "bad_request", "for {bad}: {err}");
    }
    assert_eq!(session.ready().inputs_stamp, stamp_before);
}

#[test]
fn text_policy_patch_is_read_only_allows_non_session_language_and_preserves_comments() {
    let session = toy_session(Some("swh"));
    let ready_before = session.ready();
    let check_before = ask(&session, "check", json!({"text": "https://example.org"}));
    let verdict_stats_before = session.verdict_cache_stats();

    let desc = pg_service::ops::text_policy::describe();
    assert!(desc["modes"].as_array().unwrap().contains(&json!("patch")));
    assert!(desc["request"]
        .as_array()
        .unwrap()
        .contains(&json!("language")));
    assert!(desc["request"]
        .as_array()
        .unwrap()
        .contains(&json!("edits")));
    assert!(desc["answer"]
        .as_array()
        .unwrap()
        .contains(&json!("patchedDocument")));
    assert!(desc["answer"]
        .as_array()
        .unwrap()
        .contains(&json!("removed")));
    assert!(desc["answer"]
        .as_array()
        .unwrap()
        .contains(&json!("documentChanged")));

    // Fresh document for a language NOT held by the session.
    let created = ask(
        &session,
        "textPolicy",
        json!({
            "mode": "patch",
            "language": "fr-FR",
            "edits": [
                {"op": "setNonWordRule", "key": "urls", "value": true},
                {"op": "setAllCapsMinLen", "value": 3},
                {"op": "listAdd", "list": "joiners", "value": "'"},
                {"op": "listReplace", "list": "contactLanguages", "values": ["en", "es"]},
                {"op": "equivalenceAdd", "rule": {"id": "glottal", "from": "\u{02BC}", "to": "'", "note": "saltillo"}},
            ],
        }),
    );
    assert_eq!(created["type"], "result", "{created}");
    assert_eq!(created["changed"], false, "{created}");
    assert_eq!(created["removed"], false, "{created}");
    assert_eq!(created["documentChanged"], true, "{created}");
    assert_eq!(created["hasWorkspaceOverride"], false, "{created}");
    assert_eq!(created["inputsStamp"], ready_before.inputs_stamp);
    let patched_doc = created["patchedDocument"].as_str().unwrap().to_string();
    assert!(
        patched_doc.contains("language = \"fr-FR\""),
        "{patched_doc}"
    );
    assert!(patched_doc.contains("urls = true"), "{patched_doc}");
    assert!(
        patched_doc.contains("all_caps_min_len = 3"),
        "{patched_doc}"
    );

    // Patching via `path` preserves comments and updates atomically without touching session.
    let dir = tempfile::tempdir().unwrap();
    let policy_path = dir.path().join("policy.toml");
    let raw = "# Workspace comment\n\
format = \"pangloss-text-policy/v1\"\n\
language = \"de-DE\"\n\
\n\
[non_word_rules]\n\
urls = true # keep inline\n";
    std::fs::write(&policy_path, raw).unwrap();
    let via_path = ask(
        &session,
        "textPolicy",
        json!({
            "mode": "patch",
            "path": policy_path.to_str().unwrap(),
            "edits": [{"op": "setNonWordRule", "key": "urls", "value": false}],
        }),
    );
    assert_eq!(via_path["type"], "result", "{via_path}");
    assert_eq!(via_path["changed"], false, "{via_path}");
    assert_eq!(via_path["documentChanged"], true, "{via_path}");
    let via_path_doc = via_path["patchedDocument"].as_str().unwrap();
    assert!(via_path_doc.contains("# Workspace comment\n"));
    assert!(via_path_doc.contains("urls = false # keep inline\n"));

    // Clearing the only key from a comment-free document returns removed: true.
    let bare_src = "format = \"pangloss-text-policy/v1\"\nlanguage = \"de-DE\"\n[non_word_rules]\nurls = true\n";
    let removed = ask(
        &session,
        "textPolicy",
        json!({
            "mode": "patch",
            "document": bare_src,
            "edits": [{"op": "setNonWordRule", "key": "urls", "value": null}],
        }),
    );
    assert_eq!(removed["type"], "result", "{removed}");
    assert_eq!(removed["removed"], true, "{removed}");
    assert_eq!(removed["documentChanged"], true, "{removed}");
    assert!(removed.get("patchedDocument").is_none(), "{removed}");

    // Invalid TOML returns bad_request with 1-based line and column.
    let syntax = ask(
        &session,
        "textPolicy",
        json!({
            "mode": "patch",
            "document": "format = \"pangloss-text-policy/v1\"\n[non_word_rules]\nurls = [bad\n",
            "edits": [{"op": "setNonWordRule", "key": "urls", "value": true}],
        }),
    );
    assert_eq!(syntax["type"], "error", "{syntax}");
    assert_eq!(syntax["code"], "bad_request", "{syntax}");
    assert_eq!(syntax["line"], 3, "{syntax}");
    assert!(syntax["column"].as_u64().is_some(), "{syntax}");

    // Request-shape refusals and rejecting language/edits on other modes.
    for bad in [
        json!({"mode": "patch"}),
        json!({"mode": "patch", "language": "en"}),
        json!({"mode": "patch", "language": "en", "edits": []}),
        json!({"mode": "patch", "document": "   ", "edits": [{"op": "setNonWordRule", "key": "urls", "value": true}]}),
        json!({"mode": "get", "language": "en"}),
        json!({"mode": "clear", "edits": [{"op": "equivalenceReset"}]}),
        json!({"mode": "set", "document": bare_src, "language": "de-DE"}),
        json!({"mode": "validate", "document": bare_src, "edits": [{"op": "equivalenceReset"}]}),
        json!({"mode": "patch", "language": "en", "edits": [{"op": "setAllCapsMinLen", "value": 0}]}),
        json!({"mode": "patch", "document": bare_src, "language": "fr-FR", "edits": [{"op": "setNonWordRule", "key": "urls", "value": false}]}),
    ] {
        let err = ask(&session, "textPolicy", bad.clone());
        assert_eq!(err["type"], "error", "expected error for {bad}: {err}");
        assert_eq!(err["code"], "bad_request", "for {bad}: {err}");
    }

    // Session policy, inputsStamp, check output, and VerdictCache are untouched (second check hits cache).
    assert_eq!(session.ready().inputs_stamp, ready_before.inputs_stamp);
    assert_eq!(session.verdict_cache_stats(), verdict_stats_before);
    assert_eq!(
        ask(&session, "check", json!({"text": "https://example.org"})),
        check_before
    );
    let verdict_stats_after = session.verdict_cache_stats();
    assert_eq!(verdict_stats_after.misses, verdict_stats_before.misses);
    assert_eq!(
        verdict_stats_after.insertions,
        verdict_stats_before.insertions
    );
    assert_eq!(
        verdict_stats_after.evictions,
        verdict_stats_before.evictions
    );
    assert_eq!(
        verdict_stats_after.invalidations,
        verdict_stats_before.invalidations
    );
    assert!(verdict_stats_after.hits > verdict_stats_before.hits);
}

#[test]
fn segment_check_text_and_document_stats_agree_under_text_policy() {
    fn ranges(items: &[Value]) -> Vec<(u64, u64)> {
        items
            .iter()
            .map(|item| {
                (
                    item["start"].as_u64().expect("start"),
                    item["end"].as_u64().expect("end"),
                )
            })
            .collect()
    }

    // 1. Policy joiners (`+`): segment, check text mode (plain + detectLanguages), documentStats, and count_texts agree.
    let join_session = kat_session();
    let join_policy = r#"
format = "pangloss-text-policy/v1"

[segmentation]
joiners = ["+"]
"#;
    ask(
        &join_session,
        "textPolicy",
        json!({"document": join_policy}),
    );

    let join_text = "a+b kad";
    let seg_join = ask(
        &join_session,
        "segment",
        json!({"mode": "words", "text": join_text}),
    );
    let seg_words = seg_join["words"].as_array().unwrap();
    let seg_texts: Vec<&str> = seg_words
        .iter()
        .map(|w| w["text"].as_str().unwrap())
        .collect();
    assert_eq!(seg_texts, vec!["a+b", "kad"]);

    let chk_plain = ask(&join_session, "check", json!({"text": join_text}));
    let chk_lid = ask(
        &join_session,
        "check",
        json!({"text": join_text, "detectLanguages": true}),
    );
    assert_eq!(
        ranges(chk_plain["results"].as_array().unwrap()),
        ranges(seg_words)
    );
    assert_eq!(
        ranges(chk_lid["results"].as_array().unwrap()),
        ranges(seg_words)
    );
    assert_eq!(chk_plain["results"].as_array().unwrap().len(), 2);

    let doc_join = ask(
        &join_session,
        "documentStats",
        json!({"documentId": "join", "replace": join_text, "include": "stats"}),
    );
    assert_eq!(doc_join["totals"]["tokens"], 2);
    assert_eq!(doc_join["totals"]["types"], 2);
    let batch_join =
        pg_service::morpheme_stats::count_texts(&join_session, [join_text.as_bytes()], 1).unwrap();
    assert_eq!(batch_join.totals.tokens, 2);
    assert_eq!(batch_join.totals.types, 2);
    assert_eq!(
        doc_join["stats"]["totals"],
        serde_json::to_value(batch_join.totals).unwrap()
    );
    let doc_join_edited = ask(
        &join_session,
        "documentStats",
        json!({
            "documentId": "join",
            "edits": [{"removed": "a+b", "added": "kad"}],
        }),
    );
    assert_eq!(doc_join_edited["totals"]["tokens"], 2);
    assert_eq!(doc_join_edited["totals"]["types"], 1);

    // 2. Strippable edge characters (`'` is in kat_session's exemplar_characters): trimmed on edges, kept internally.
    let edge_session = kat_session();
    let edge_policy = r#"
format = "pangloss-text-policy/v1"

[segmentation]
strippable_edge_chars = ["'"]
"#;
    ask(
        &edge_session,
        "textPolicy",
        json!({"document": edge_policy}),
    );
    let edge_text = "'kad' 'a'b'";
    let seg_edge = ask(
        &edge_session,
        "segment",
        json!({"mode": "words", "text": edge_text}),
    );
    let edge_words = seg_edge["words"].as_array().unwrap();
    let edge_texts: Vec<&str> = edge_words
        .iter()
        .map(|w| w["text"].as_str().unwrap())
        .collect();
    assert_eq!(edge_texts, vec!["kad", "a'b"]);
    let chk_edge = ask(&edge_session, "check", json!({"text": edge_text}));
    let chk_edge_lid = ask(
        &edge_session,
        "check",
        json!({"text": edge_text, "detectLanguages": true}),
    );
    assert_eq!(
        ranges(chk_edge["results"].as_array().unwrap()),
        ranges(edge_words)
    );
    assert_eq!(
        ranges(chk_edge_lid["results"].as_array().unwrap()),
        ranges(edge_words)
    );
    let doc_edge = ask(
        &edge_session,
        "documentStats",
        json!({"documentId": "edge", "replace": edge_text, "include": "stats"}),
    );
    assert_eq!(doc_edge["totals"]["tokens"], 2);
    assert_eq!(doc_edge["totals"]["types"], 2);
    let batch_edge =
        pg_service::morpheme_stats::count_texts(&edge_session, [edge_text.as_bytes()], 1).unwrap();
    assert_eq!(batch_edge.totals.tokens, 2);
    assert_eq!(batch_edge.totals.types, 2);
    assert_eq!(
        doc_edge["stats"]["totals"],
        serde_json::to_value(batch_edge.totals).unwrap()
    );
    let doc_edge_edited = ask(
        &edge_session,
        "documentStats",
        json!({
            "documentId": "edge",
            "edits": [{"removed": "'a'b'", "added": "'kad'"}],
        }),
    );
    assert_eq!(doc_edge_edited["totals"]["tokens"], 2);
    assert_eq!(doc_edge_edited["totals"]["types"], 1);
    assert_eq!(chk_edge["results"][0]["status"], "accepted");
    assert_eq!(chk_edge_lid["results"][0]["status"], "accepted");

    // 3. URL, email, and path/date rules match whitespace-separated chunks (after trimming edge punctuation) before splitting.
    let rule_session = kat_session();
    let rule_policy = r#"
format = "pangloss-text-policy/v1"

[non_word_rules]
urls = true
emails = true
paths_and_dates = true
"#;
    ask(
        &rule_session,
        "textPolicy",
        json!({"document": rule_policy}),
    );
    let rule_text = "kad (ab@cd.org). \"https://example.org/a+b\", ../dir/file.txt; (2026-12-26).";
    let seg_rule = ask(
        &rule_session,
        "segment",
        json!({"mode": "words", "text": rule_text}),
    );
    let rule_words = seg_rule["words"].as_array().unwrap();
    let rule_texts: Vec<&str> = rule_words
        .iter()
        .map(|w| w["text"].as_str().unwrap())
        .collect();
    assert_eq!(
        rule_texts,
        vec![
            "kad",
            "ab@cd.org",
            "https://example.org/a+b",
            "../dir/file.txt",
            "2026-12-26",
        ]
    );
    let chk_rule = ask(&rule_session, "check", json!({"text": rule_text}));
    let chk_rule_lid = ask(
        &rule_session,
        "check",
        json!({"text": rule_text, "detectLanguages": true}),
    );
    let rule_results = chk_rule["results"].as_array().unwrap();
    assert_eq!(ranges(rule_results), ranges(rule_words));
    assert_eq!(
        ranges(chk_rule_lid["results"].as_array().unwrap()),
        ranges(rule_words)
    );
    assert_eq!(rule_results[0]["status"], "accepted");
    for (idx, expected_rule) in [
        (1, "policy.emails"),
        (2, "policy.urls"),
        (3, "policy.paths-and-dates"),
        (4, "policy.paths-and-dates"),
    ] {
        assert_eq!(rule_results[idx]["status"], "ignored");
        assert_eq!(rule_results[idx]["source"], "policy");
        assert_eq!(rule_results[idx]["ruleId"], expected_rule);
        assert_eq!(chk_rule_lid["results"][idx]["status"], "ignored");
        assert_eq!(chk_rule_lid["results"][idx]["source"], "policy");
        assert_eq!(chk_rule_lid["results"][idx]["ruleId"], expected_rule);
    }

    let doc_rule = ask(
        &rule_session,
        "documentStats",
        json!({"documentId": "rules", "replace": rule_text, "include": "stats"}),
    );
    assert_eq!(doc_rule["totals"]["tokens"], 5);
    assert_eq!(doc_rule["totals"]["types"], 5);
    let batch_rule =
        pg_service::morpheme_stats::count_texts(&rule_session, [rule_text.as_bytes()], 1).unwrap();
    assert_eq!(batch_rule.totals.tokens, 5);
    assert_eq!(batch_rule.totals.types, 5);
    assert_eq!(
        doc_rule["stats"]["totals"],
        serde_json::to_value(batch_rule.totals).unwrap()
    );

    // Incremental documentStats edits use the same chunk rules too.
    let doc_edited = ask(
        &rule_session,
        "documentStats",
        json!({
            "documentId": "rules",
            "edits": [{"removed": "(ab@cd.org).", "added": "kad"}],
        }),
    );
    assert_eq!(doc_edited["totals"]["tokens"], 5);
    assert_eq!(doc_edited["totals"]["types"], 4);

    // Explicit wordlist entry still outranks policy.emails in text mode.
    let wl = WordListsDocument::from_lists("fx", ["ab@cd.org"], []).unwrap();
    ask(
        &rule_session,
        "wordLists",
        json!({"document": wl.to_file_text()}),
    );
    let chk_wl = ask(&rule_session, "check", json!({"text": "(ab@cd.org)."}));
    assert_eq!(chk_wl["results"][0]["status"], "accepted");
    assert_eq!(chk_wl["results"][0]["source"], "wordlist");
    assert_eq!(chk_wl["results"][0]["start"], 1);
    assert_eq!(chk_wl["results"][0]["end"], 10);

    // 4. Default policy parity: splits a+b, ab@cd.org, and https://example.org identically everywhere.
    let default_session = kat_session();
    let default_text = "a+b ab@cd.org https://example.org";
    let seg_default = ask(
        &default_session,
        "segment",
        json!({"mode": "words", "text": default_text}),
    );
    let default_words = seg_default["words"].as_array().unwrap();
    let default_texts: Vec<&str> = default_words
        .iter()
        .map(|w| w["text"].as_str().unwrap())
        .collect();
    assert_eq!(
        default_texts,
        vec!["a", "b", "ab", "cd", "org", "https", "example", "org"]
    );
    let chk_default = ask(&default_session, "check", json!({"text": default_text}));
    assert_eq!(
        ranges(chk_default["results"].as_array().unwrap()),
        ranges(default_words)
    );
    let doc_default = ask(
        &default_session,
        "documentStats",
        json!({"documentId": "default", "replace": default_text}),
    );
    assert_eq!(doc_default["totals"]["tokens"], 8);
    assert_eq!(doc_default["totals"]["types"], 7);
    let batch_default =
        pg_service::morpheme_stats::count_texts(&default_session, [default_text.as_bytes()], 1)
            .unwrap();
    assert_eq!(batch_default.totals.tokens, 8);
    assert_eq!(batch_default.totals.types, 7);

    // 5. Multi-byte UTF-8 (including a supplementary-plane char) and `'+a+b+'` through all serve ops.
    let utf8_session = kat_session();
    let utf8_policy = r#"
format = "pangloss-text-policy/v1"

[segmentation]
joiners = ["+"]
strippable_edge_chars = ["'"]
"#;
    ask(
        &utf8_session,
        "textPolicy",
        json!({"document": utf8_policy}),
    );
    let utf8_text = "😀é '+a+b+' 'kad'";
    let seg_utf8 = ask(
        &utf8_session,
        "segment",
        json!({"mode": "words", "text": utf8_text}),
    );
    let utf8_words = seg_utf8["words"].as_array().unwrap();
    let utf8_texts: Vec<&str> = utf8_words
        .iter()
        .map(|w| w["text"].as_str().unwrap())
        .collect();
    assert_eq!(utf8_texts, vec!["é", "a+b", "kad"]);
    // `😀` is 2 UTF-16 code units, `é` is 1, ` ` is 1, `'+` is 2 -> `a+b` spans 6..9, `+' '` is 4 -> `kad` spans 13..16.
    assert_eq!(ranges(utf8_words), vec![(2, 3), (6, 9), (13, 16)]);

    let chk_utf8 = ask(&utf8_session, "check", json!({"text": utf8_text}));
    let chk_utf8_lid = ask(
        &utf8_session,
        "check",
        json!({"text": utf8_text, "detectLanguages": true}),
    );
    assert_eq!(
        ranges(chk_utf8["results"].as_array().unwrap()),
        ranges(utf8_words)
    );
    assert_eq!(
        ranges(chk_utf8_lid["results"].as_array().unwrap()),
        ranges(utf8_words)
    );
    let doc_utf8 = ask(
        &utf8_session,
        "documentStats",
        json!({"documentId": "utf8", "replace": utf8_text, "include": "stats"}),
    );
    assert_eq!(doc_utf8["totals"]["tokens"], 3);
    assert_eq!(doc_utf8["totals"]["types"], 3);
    let batch_utf8 =
        pg_service::morpheme_stats::count_texts(&utf8_session, [utf8_text.as_bytes()], 1).unwrap();
    assert_eq!(batch_utf8.totals.tokens, 3);
    assert_eq!(batch_utf8.totals.types, 3);
    assert_eq!(
        doc_utf8["stats"]["totals"],
        serde_json::to_value(batch_utf8.totals).unwrap()
    );
    let doc_utf8_edited = ask(
        &utf8_session,
        "documentStats",
        json!({
            "documentId": "utf8",
            "edits": [{"removed": "'+a+b+'", "added": "'kad'"}],
        }),
    );
    assert_eq!(doc_utf8_edited["totals"]["tokens"], 3);
    assert_eq!(doc_utf8_edited["totals"]["types"], 2);
}
