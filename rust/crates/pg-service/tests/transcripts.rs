//! Every transcript replayed on one in-process session: the seam serve and the C ABI frame, and the browser binding sits on.

use std::path::PathBuf;

use pg_parse::EngineConfig;
use pg_service::Session;

#[path = "support/in_process.rs"]
mod in_process;
#[path = "support/packs.rs"]
mod packs;
#[path = "support/transcript.rs"]
mod transcript;

use in_process::InProcess;

#[test]
fn every_service_transcript_replays_in_process() {
    let crate_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let mut paths: Vec<_> = std::fs::read_dir(crate_dir.join("transcripts"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "transcript"))
        .collect();
    paths.sort();
    let mut replayed = 0;
    for path in paths {
        let name = path.file_stem().unwrap().to_string_lossy().into_owned();
        let text = std::fs::read_to_string(&path).unwrap();
        let project = match transcript::project_of(&text) {
            Some(named) if !named.ends_with(".xml") => continue,
            Some(named) => crate_dir.join(named),
            None => crate_dir.join("../pg-parse/tests/data/trace-family.xml"),
        };
        let xml = std::fs::read_to_string(project).expect("the transcript's grammar");
        let mut session = Session::open_hc_xml(&xml, EngineConfig::cli()).unwrap();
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
    assert!(replayed >= 8, "only {replayed} transcripts replayed");
}
