//! Every transcript replayed on one in-process session: the seam serve and the C ABI frame, and the browser binding sits on.

use std::path::PathBuf;

use pg_parse::EngineConfig;
use pg_service::{GrammarSource, LoadReport, Session, SpellingMark, SpellingOverlay};

#[path = "support/in_process.rs"]
mod in_process;
#[path = "support/packs.rs"]
mod packs;
#[path = "support/transcript.rs"]
mod transcript;

use in_process::InProcess;

/// Opens `project` as `pangloss serve` does: HC XML by text, else `pg_load`; `LoadReport` diagnostics and timing stay empty (transcripts pin `$any`; serve's builder is private to pg-cli).
fn open_project(name: &str, project: &std::path::Path) -> Session {
    if pg_load::SourceKind::sniff(project) == pg_load::SourceKind::HcXml {
        let xml = std::fs::read_to_string(project).expect("the transcript's grammar");
        return Session::open_hc_xml(&xml, EngineConfig::cli()).unwrap();
    }
    let loaded = pg_load::load(
        pg_load::Source::Path(project),
        &pg_load::LoadOptions::default(),
    )
    .unwrap_or_else(|_| panic!("{name}: the project {} must load", project.display()));
    let snapshot = loaded
        .snapshot
        .expect("a FieldWorks or snapshot load returns its snapshot");
    let kind = match pg_load::SourceKind::sniff(project) {
        pg_load::SourceKind::SnapshotJson => "snapshot",
        _ => "fwdata",
    };
    let metadata = pg_service::rich_trace::metadata_from_snapshot(snapshot, kind);
    let source = GrammarSource {
        semantic_hash: metadata.grammar_hash.clone().expect("a snapshot hashes"),
        writing_system_digest: metadata.writing_system_digest.clone(),
    };
    let overlay = SpellingOverlay::new(loaded.wordform_spellings.iter().map(|spelling| {
        let mark = match spelling.status {
            pg_fwdata::SpellingStatus::Correct => SpellingMark::Approved,
            pg_fwdata::SpellingStatus::Incorrect => SpellingMark::Rejected,
        };
        (spelling.form.as_str(), mark)
    }));
    Session::open(
        loaded.grammar,
        source,
        EngineConfig::cli(),
        LoadReport {
            metadata,
            ..LoadReport::default()
        },
    )
    .with_spelling_overlay(overlay)
}

#[test]
fn every_service_transcript_replays_in_process() {
    let crate_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let mut paths: Vec<_> = std::fs::read_dir(crate_dir.join("transcripts"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "transcript"))
        .collect();
    paths.sort();
    let total = paths.len();
    let mut replayed = 0;
    for path in paths {
        let name = path.file_stem().unwrap().to_string_lossy().into_owned();
        let text = std::fs::read_to_string(&path).unwrap();
        let project = match transcript::project_of(&text) {
            Some(named) => crate_dir.join(named),
            None => crate_dir.join("../pg-parse/tests/data/trace-family.xml"),
        };
        let mut session = open_project(&name, &project);
        let packs: Vec<_> = transcript::dictionaries_of(&text)
            .iter()
            .map(|(language, prefix)| packs::load_pack(&crate_dir, language, prefix))
            .collect();
        if !packs.is_empty() {
            session = session.with_dictionaries(packs).unwrap();
        }
        if let Err(failure) = transcript::run_transcript(&mut InProcess(&session), &name, &text) {
            panic!("{failure}");
        }
        replayed += 1;
    }
    assert_eq!(
        replayed, total,
        "a whole transcript was skipped: every file in transcripts/ must replay"
    );
}
