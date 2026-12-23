//! The service transcripts replayed against `pangloss serve`.

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

#[path = "../../pg-service/tests/support/session_record.rs"]
mod session_record;
#[path = "../../pg-service/tests/support/transcript.rs"]
mod transcript;

const BIN: &str = env!("CARGO_BIN_EXE_pangloss");

struct Serve {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: BufReader<ChildStdout>,
    ready: Option<String>,
}

impl Serve {
    fn start(project: &str) -> Self {
        Self::start_with(project, &[], &[])
    }

    fn start_with(
        project: &str,
        dictionaries: &[(String, String)],
        marks: &[(String, String)],
    ) -> Self {
        let mut command = Command::new(BIN);
        command.args(["serve", "--project", project]);
        for (language, path) in marks {
            command
                .arg("--spelling-marks")
                .arg(format!("{language}={path}"));
        }
        for (language, prefix) in dictionaries {
            command
                .arg("--dictionary")
                .arg(format!("{language}={prefix}"));
        }
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("pangloss serve must start");
        let stdin = child.stdin.take();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        let mut serve = Serve {
            child,
            stdin,
            stdout,
            ready: None,
        };
        let ready = serve.read_line();
        // A suggest never waits for the background screen build; a `screen` request does, so the replay starts built.
        let stdin = serve.stdin.as_mut().expect("stdin open");
        stdin
            .write_all(b"{\"op\":\"screen\",\"id\":\"warm\",\"words\":[\"a\"]}\n")
            .unwrap();
        stdin.flush().unwrap();
        serve.read_line();
        serve.ready = Some(ready);
        serve
    }

    fn read_line(&mut self) -> String {
        let mut line = String::new();
        let n = self.stdout.read_line(&mut line).expect("read stdout");
        assert!(n > 0, "server closed stdout before the expected line");
        line.trim_end().to_string()
    }
}

impl transcript::Adapter for Serve {
    fn ready(&mut self) -> String {
        self.ready.take().expect("ready is read once")
    }

    fn send(&mut self, line: &str) -> String {
        let stdin = self.stdin.as_mut().expect("stdin open");
        stdin.write_all(line.as_bytes()).unwrap();
        stdin.write_all(b"\n").unwrap();
        stdin.flush().unwrap();
        self.read_line()
    }
}

impl Drop for Serve {
    fn drop(&mut self) {
        drop(self.stdin.take());
        let _ = self.child.wait();
    }
}

fn replay(name: &str, text: &str) {
    let service = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../pg-service");
    let project = match transcript::project_of(text) {
        Some(named) => service.join(named),
        None => service.join("../pg-parse/tests/data/trace-family.xml"),
    };
    let packs: Vec<(String, String)> = transcript::dictionaries_of(text)
        .into_iter()
        .map(|(language, prefix)| {
            (
                language,
                service.join(prefix).to_string_lossy().into_owned(),
            )
        })
        .collect();
    let marks: Vec<(String, String)> = transcript::marks_of(text)
        .into_iter()
        .map(|(language, path)| (language, service.join(path).to_string_lossy().into_owned()))
        .collect();
    let mut serve = Serve::start_with(&project.to_string_lossy(), &packs, &marks);
    if let Err(failure) = transcript::run_transcript(&mut serve, name, text) {
        panic!("{failure}");
    }
}

#[test]
fn every_service_transcript_replays_against_serve() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../pg-service/transcripts");
    let mut names: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "transcript"))
        .collect();
    names.sort();
    assert!(!names.is_empty(), "no transcripts in {}", dir.display());
    for path in names {
        let name = path.file_stem().unwrap().to_string_lossy().into_owned();
        replay(&name, &std::fs::read_to_string(&path).unwrap());
    }
}

#[test]
fn serve_has_the_identity_parse_and_caps_the_session_gives_the_same_grammar() {
    use pg_service::{CallCtx, CancelToken, Session};
    use transcript::Adapter;
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../pg-parse/tests/data/trace-family.xml");
    let xml = std::fs::read_to_string(&path).unwrap();
    let reference = Session::open_hc_xml(&xml, pg_parse::EngineConfig::cli()).unwrap();
    let mut serve = Serve::start(&path.to_string_lossy());
    let ready: serde_json::Value = serde_json::from_str(&serve.ready()).unwrap();
    assert_eq!(ready["grammarId"], reference.grammar_id());
    assert_eq!(ready["configHash"], reference.config_hash());
    let line = r#"{"id":"1","op":"parse","word":"vem"}"#;
    let cancel = CancelToken::new();
    let expected = pg_service::handle_line(
        &reference,
        line,
        &CallCtx {
            cancel: &cancel,
            marks: None,
        },
    );
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&serve.send(line)).unwrap(),
        serde_json::to_value(&expected).unwrap()
    );
}

#[test]
fn serve_gives_the_marks_record_of_its_session() {
    let service = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../pg-service");
    let project = service.join("../pg-parse/tests/data/trace-family.xml");
    let marks = service.join(session_record::RECORD_MARKS);
    let mut serve = Serve::start_with(
        &project.to_string_lossy(),
        &[],
        &[("qaa".to_string(), marks.to_string_lossy().into_owned())],
    );
    assert_eq!(
        session_record::adapter_record(&mut serve),
        session_record::session_record(pg_parse::EngineConfig::cli())
    );
}

#[cfg(feature = "foma-tools")]
#[test]
fn a_foma_tools_serve_lists_the_screen_op_so_its_transcripts_are_replayed() {
    use transcript::Adapter;
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../pg-parse/tests/data/trace-family.xml");
    let mut serve = Serve::start(&path.to_string_lossy());
    let ready: serde_json::Value = serde_json::from_str(&serve.ready()).unwrap();
    assert!(ready["capabilities"]
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c == "screen"));
}
