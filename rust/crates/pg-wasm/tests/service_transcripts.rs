//! The service transcripts replayed against the browser grammar's session, below the bindgen shim, and the identity every adapter must agree on.

use std::path::PathBuf;

use pg_parse::EngineConfig;
use pg_service::{CallCtx, CancelToken, Session};
use pg_wasm::PanGlossGrammar;

#[path = "../../pg-service/tests/support/transcript.rs"]
mod transcript;

struct Wasm {
    grammar: PanGlossGrammar,
    ready: Option<String>,
}

impl Wasm {
    fn open(xml: &str) -> Self {
        let grammar = PanGlossGrammar::new(xml).unwrap_or_else(|_| panic!("grammar loads"));
        let ready = serde_json::to_string(&grammar.session().ready()).unwrap();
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
        let cancel = CancelToken::new();
        let response = pg_service::handle_line(
            self.grammar.session(),
            line,
            &CallCtx {
                cancel: &cancel,
                marks: None,
            },
        );
        serde_json::to_string(&response).unwrap()
    }
}

#[allow(clippy::print_stderr)]
fn grammar_xml(text: &str) -> Option<String> {
    let service = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../pg-service");
    // These hosts hold one grammar, no packs and no marks (`pangloss serve` and the C ABI are the hosts that do; the browser follows in its own change).
    if !transcript::dictionaries_of(text).is_empty() || !transcript::marks_of(text).is_empty() {
        eprintln!(
            "skipped: the transcript loads packs or marks, and this host has no startup flag for them"
        );
        return None;
    }
    let path = match transcript::project_of(text) {
        Some(named) if !named.ends_with(".xml") => return None,
        Some(named) => service.join(named),
        None => service.join("../pg-parse/tests/data/trace-family.xml"),
    };
    Some(std::fs::read_to_string(path).expect("the transcript's grammar"))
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
        let mut wasm = Wasm::open(&xml);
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
