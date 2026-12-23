//! Every transcript replayed on one in-process session: the seam serve and the C ABI frame, and the browser binding sits on.

use std::path::PathBuf;

use pg_parse::EngineConfig;
use pg_service::{GrammarSource, LoadReport, MarksDocument, Session, SpellingMark, SpellingMarks};

#[path = "support/in_process.rs"]
mod in_process;
#[path = "support/packs.rs"]
mod packs;
#[path = "support/session_record.rs"]
mod session_record;
#[path = "support/transcript.rs"]
mod transcript;

use in_process::InProcess;

/// Opens `project` as `pangloss serve` does: HC XML by text, else `pg_load`; `LoadReport` diagnostics and timing stay empty (transcripts pin `$any`; serve's builder is private to pg-cli). The second value is the document a FieldWorks project's own marks make, which `serve` derives the same way.
fn open_project(name: &str, project: &std::path::Path) -> (Session, Option<MarksDocument>) {
    if pg_load::SourceKind::sniff(project) == pg_load::SourceKind::HcXml {
        let xml = std::fs::read_to_string(project).expect("the transcript's grammar");
        return (
            Session::open_hc_xml(&xml, EngineConfig::cli()).unwrap(),
            None,
        );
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
    let project_marks = metadata
        .vernacular_writing_systems
        .first()
        .filter(|_| !loaded.wordform_spellings.is_empty())
        .map(|language| {
            MarksDocument::from_marks(
                language,
                None,
                loaded.wordform_spellings.iter().map(|spelling| {
                    let mark = match spelling.status {
                        pg_fwdata::SpellingStatus::Correct => SpellingMark::Approved,
                        pg_fwdata::SpellingStatus::Incorrect => SpellingMark::Rejected,
                    };
                    (spelling.form.as_str(), mark)
                }),
            )
        });
    let session = Session::open(
        loaded.grammar,
        source,
        EngineConfig::cli(),
        LoadReport {
            metadata,
            ..LoadReport::default()
        },
    );
    (session, project_marks)
}

/// The three adapters differ only in their caps, so their sessions must differ only in the fields that state or hash the caps. Each adapter is held to its own session's record.
#[test]
fn the_adapter_configurations_answer_alike() {
    let record = |config| {
        let mut record = session_record::session_record(config);
        for answer in &mut record {
            let object = answer.as_object_mut().unwrap();
            object.remove("configHash");
            object.remove("inputsStamp");
        }
        record[0]["limits"]
            .as_object_mut()
            .unwrap()
            .remove("workSteps");
        record
    };
    let serve = record(EngineConfig::cli());
    assert_eq!(
        serve[1]["results"][0]["status"], "misspelled",
        "marks apply"
    );
    assert_eq!(serve[5]["type"], "error");
    assert_eq!(serve, record(EngineConfig::native_abi()), "the C ABI");
    assert_eq!(serve, record(EngineConfig::browser()), "the browser");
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
        let (mut session, project_marks) = open_project(&name, &project);
        let packs: Vec<_> = transcript::dictionaries_of(&text)
            .iter()
            .map(|(language, prefix)| packs::load_pack(&crate_dir, language, prefix))
            .collect();
        if !packs.is_empty() {
            session = session.with_dictionaries(packs).unwrap();
        }
        let mut documents: Vec<MarksDocument> = project_marks.into_iter().collect();
        for (language, path) in transcript::marks_of(&text) {
            let text = std::fs::read_to_string(crate_dir.join(&path)).expect("the marks document");
            let document = MarksDocument::from_json(&text).expect("the marks document is v1");
            assert_eq!(document.language, language, "{name}: {path}");
            documents.push(document);
        }
        // A suggest never waits for the screen build, so the replay starts with the screen built.
        #[cfg(feature = "screen")]
        session
            .screen(&pg_cascade::Interrupt::never())
            .expect("the screen builds");
        let marks = SpellingMarks::bind(&session, documents).expect("the marks bind");
        if let Err(failure) =
            transcript::run_transcript(&mut InProcess(&session, marks), &name, &text)
        {
            panic!("{failure}");
        }
        replayed += 1;
    }
    assert_eq!(
        replayed, total,
        "a whole transcript was skipped: every file in transcripts/ must replay"
    );
}
