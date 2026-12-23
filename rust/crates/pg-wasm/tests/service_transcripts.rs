//! The service transcripts replayed against the browser grammar's session, below the bindgen shim, and the identity every adapter must agree on.

use std::path::PathBuf;

use pg_parse::EngineConfig;
use pg_service::{CallCtx, CancelToken, Session};
use pg_wasm::PanGlossGrammar;

#[path = "../../pg-service/tests/support/session_record.rs"]
mod session_record;
#[path = "../../pg-service/tests/support/transcript.rs"]
pub(crate) mod transcript;

struct Wasm {
    grammar: PanGlossGrammar,
    ready: Option<String>,
}

impl Wasm {
    fn open(xml: &str) -> Self {
        Self::open_with(xml, "")
    }

    fn open_with(xml: &str, sources: &str) -> Self {
        let grammar = PanGlossGrammar::new(xml).unwrap_or_else(|_| panic!("grammar loads"));
        let grammar = grammar
            .held_sources(sources)
            .unwrap_or_else(|refused| panic!("sources hold: {}", refused.message));
        let ready = grammar.ready();
        Wasm {
            grammar,
            ready: Some(ready),
        }
    }
}

impl transcript::Adapter for Wasm {
    fn ready(&mut self) -> String {
        self.ready.take().expect("ready is read once")
    }

    fn send(&mut self, line: &str) -> String {
        self.grammar.call(line, None)
    }
}

#[allow(clippy::print_stderr)]
fn grammar_xml(text: &str) -> Option<String> {
    let service = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../pg-service");
    // This host holds one grammar and marks, no packs (`pangloss serve --dictionary` is the host that holds them).
    if !transcript::dictionaries_of(text).is_empty() {
        eprintln!("skipped: the transcript loads packs, and this host has no way to load them");
        return None;
    }
    let path = match transcript::project_of(text) {
        Some(named) if !named.ends_with(".xml") => return None,
        Some(named) => service.join(named),
        None => service.join("../pg-parse/tests/data/trace-family.xml"),
    };
    Some(std::fs::read_to_string(path).expect("the transcript's grammar"))
}

/// The `sources_json` a transcript's `# marks:` headers make: `{"spellingMarks":[<document>, ...]}`, or empty for none.
fn sources_of(text: &str) -> String {
    let service = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../pg-service");
    let documents: Vec<String> = transcript::marks_of(text)
        .iter()
        .map(|(_, path)| std::fs::read_to_string(service.join(path)).expect("the marks document"))
        .collect();
    if documents.is_empty() {
        String::new()
    } else {
        format!("{{\"spellingMarks\":[{}]}}", documents.join(","))
    }
}

#[test]
fn every_service_transcript_replays_through_the_browser_grammar() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../pg-service/transcripts");
    let mut names: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "transcript"))
        .collect();
    names.sort();
    let mut replayed = 0;
    for path in names {
        let name = path.file_stem().unwrap().to_string_lossy().into_owned();
        let text = std::fs::read_to_string(&path).unwrap();
        let Some(xml) = grammar_xml(&text) else {
            continue;
        };
        let mut wasm = Wasm::open_with(&xml, &sources_of(&text));
        if let Err(failure) = transcript::run_transcript(&mut wasm, &name, &text) {
            panic!("{failure}");
        }
        replayed += 1;
    }
    assert!(replayed >= 8, "only {replayed} transcripts replayed");
}

#[test]
fn the_browser_grammar_has_the_identity_and_parse_the_session_gives_the_same_grammar() {
    let xml = grammar_xml("").unwrap();
    let wasm = Wasm::open(&xml);
    let reference = Session::open_hc_xml(&xml, EngineConfig::browser()).unwrap();
    assert_eq!(wasm.grammar.grammar_id(), reference.grammar_id());
    assert_eq!(wasm.grammar.config_hash(), reference.config_hash());
    let cancel = CancelToken::new();
    let ctx = CallCtx {
        cancel: &cancel,
        marks: None,
    };
    let line = r#"{"id":"1","op":"parse","word":"vem"}"#;
    assert_eq!(
        serde_json::to_string(&pg_service::handle_line(wasm.grammar.session(), line, &ctx))
            .unwrap(),
        serde_json::to_string(&pg_service::handle_line(&reference, line, &ctx)).unwrap(),
    );
}

#[test]
fn the_browser_grammar_gives_the_marks_record_of_its_session() {
    let mut wasm = Wasm::open_with(
        &session_record::record_grammar(),
        &session_record::record_sources(),
    );
    assert_eq!(
        session_record::adapter_record(&mut wasm),
        session_record::session_record(EngineConfig::browser())
    );
}

#[test]
fn the_browser_caps_are_the_named_browser_configuration() {
    let wasm = Wasm::open(&grammar_xml("").unwrap());
    let ready: serde_json::Value = serde_json::from_str(wasm.ready.as_deref().unwrap()).unwrap();
    assert_eq!(
        ready["limits"]["workSteps"],
        EngineConfig::browser().work_cap as u64
    );
}

#[cfg(feature = "screen")]
#[test]
fn a_screen_build_lists_the_screen_op_so_its_transcripts_are_replayed() {
    let wasm = Wasm::open(&grammar_xml("").unwrap());
    let ready: serde_json::Value = serde_json::from_str(wasm.ready.as_deref().unwrap()).unwrap();
    assert!(ready["capabilities"]
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c == "screen"));
}

const MARKS: &str = r#"{"format":"pangloss-spelling-marks/v1","language":"qaa","correct":["zzzz"],"incorrect":["vem"]}"#;

#[test]
fn marks_stay_out_of_the_identity_and_change_the_check_answer() {
    let xml = grammar_xml("").unwrap();
    let plain = Wasm::open(&xml);
    let marked = Wasm::open_with(&xml, &format!("{{\"spellingMarks\":[{MARKS}]}}"));
    let ready =
        |wasm: &Wasm| serde_json::from_str::<serde_json::Value>(&wasm.grammar.ready()).unwrap();
    let (plain_ready, marked_ready) = (ready(&plain), ready(&marked));
    assert!(plain_ready.get("spellingMarks").is_none());
    assert_eq!(marked_ready["spellingMarks"][0]["language"], "qaa");
    assert_eq!(plain_ready["grammarId"], marked_ready["grammarId"]);
    assert_eq!(plain_ready["configHash"], marked_ready["configHash"]);
    assert_eq!(plain.grammar.grammar_id(), marked.grammar.grammar_id());
    let request = r#"{"id":"1","op":"check","checks":[{"word":"vem"}]}"#;
    let answer = |wasm: &Wasm| {
        serde_json::from_str::<serde_json::Value>(&wasm.grammar.call(request, None)).unwrap()
    };
    assert_eq!(answer(&plain)["results"][0]["status"], "accepted");
    assert_eq!(answer(&marked)["results"][0]["status"], "misspelled");
}

#[test]
fn sources_that_cannot_be_held_are_refused_and_a_bad_call_is_a_response() {
    let xml = grammar_xml("").unwrap();
    let open = |sources: &str| {
        PanGlossGrammar::new(&xml)
            .unwrap_or_else(|_| panic!("grammar loads"))
            .held_sources(sources)
    };
    assert!(open(r#"{"packs":[]}"#)
        .err()
        .expect("refused")
        .message
        .contains("packs"));
    let v9 = MARKS.replace("v1", "v9");
    assert!(open(&format!("{{\"spellingMarks\":[{v9}]}}"))
        .err()
        .expect("refused")
        .message
        .contains("v9"));
    let twice = format!("{{\"spellingMarks\":[{MARKS},{MARKS}]}}");
    assert!(open(&twice)
        .err()
        .expect("refused")
        .message
        .contains("twice"));
    let typed =
        PanGlossGrammar::held_sources_error(open(r#"{"packs":[]}"#).err().expect("refused"));
    assert!(!typed.code.is_empty(), "a code to branch on");
    assert!(typed.message.starts_with("withSources: "));
    assert!(typed.details.is_object());
    let wasm = Wasm::open(&xml);
    let response: serde_json::Value = serde_json::from_str(&wasm.grammar.call("{", None)).unwrap();
    assert_eq!(response["type"], "error");
    assert_eq!(response["code"], "malformed_json");
}
