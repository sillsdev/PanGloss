//! The service transcripts replayed against `PanGlossSession`, with the packs and marks a transcript's header names.

use std::path::PathBuf;

use pg_wasm::session::{PanGlossSession, PanGlossSessionBuilder};

use crate::service_transcripts::transcript;

struct Adapter {
    session: PanGlossSession,
    ready: Option<String>,
}

impl transcript::Adapter for Adapter {
    fn ready(&mut self) -> String {
        self.ready.take().expect("ready is read once")
    }

    fn send(&mut self, line: &str) -> String {
        self.session.call(line, None)
    }
}

fn service_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../pg-service")
}

fn read(path: &str) -> String {
    std::fs::read_to_string(service_dir().join(path)).unwrap_or_else(|e| panic!("{path}: {e}"))
}

/// The session a transcript's header describes, or `None` for one whose project is not HermitCrab XML.
fn session_for(text: &str) -> Option<Adapter> {
    let project = match transcript::project_of(text) {
        Some(named) if !named.ends_with(".xml") => return None,
        Some(named) => named.to_string(),
        None => "../pg-parse/tests/data/trace-family.xml".to_string(),
    };
    let mut builder = PanGlossSessionBuilder::new()
        .grammar_xml(&read(&project), None)
        .unwrap();
    for (language, prefix) in transcript::dictionaries_of(text) {
        let manifest = read(&format!("{prefix}.pgdict.json"));
        let list = serde_json::from_str::<serde_json::Value>(&manifest)
            .unwrap()
            .get("word_list")
            .and_then(|name| name.as_str().map(str::to_owned))
            .map(|name| {
                let dir = std::path::Path::new(&prefix).parent().unwrap();
                read(&dir.join(name).display().to_string())
            });
        builder = builder
            .dictionary(
                &language,
                &read(&format!("{prefix}.aff")),
                &read(&format!("{prefix}.dic")),
                &manifest,
                list,
            )
            .unwrap_or_else(|e| panic!("dictionary {prefix}: {}", e.message));
    }
    let documents: Vec<String> = transcript::marks_of(text)
        .iter()
        .map(|(_, path)| read(path))
        .collect();
    if !documents.is_empty() {
        builder = builder.with_sources(&format!("{{\"spellingMarks\":[{}]}}", documents.join(",")));
    }
    let session = builder
        .open()
        .unwrap_or_else(|e| panic!("session opens: {}", e.message));
    let ready = session.ready();
    Some(Adapter {
        session,
        ready: Some(ready),
    })
}

#[test]
fn every_service_transcript_replays_through_the_session() {
    let mut names: Vec<_> = std::fs::read_dir(service_dir().join("transcripts"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "transcript"))
        .collect();
    names.sort();
    let mut replayed = Vec::new();
    for path in names {
        let name = path.file_stem().unwrap().to_string_lossy().into_owned();
        let text = std::fs::read_to_string(&path).unwrap();
        let Some(mut adapter) = session_for(&text) else {
            continue;
        };
        if let Err(failure) = transcript::run_transcript(&mut adapter, &name, &text) {
            panic!("{failure}");
        }
        replayed.push(name);
    }
    for with_packs_or_marks in ["dictionaries", "suggest-dictionary", "check-marks-document"] {
        assert!(
            replayed.iter().any(|name| name == with_packs_or_marks),
            "the {with_packs_or_marks} transcript replays here, which the single-grammar adapter cannot: {replayed:?}"
        );
    }
    assert!(replayed.len() >= 11, "only {} replayed", replayed.len());
}
