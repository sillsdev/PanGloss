//! The service transcripts replayed against `pangloss serve`.

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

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
        let mut child = Command::new(BIN)
            .args(["serve", "--project", project])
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
        serve.ready = Some(serve.read_line());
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

fn replay(name: &str) {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../pg-service");
    let project = root.join("../pg-parse/tests/data/trace-family.xml");
    let text = std::fs::read_to_string(root.join("transcripts").join(format!("{name}.transcript")))
        .unwrap_or_else(|e| panic!("transcript {name}: {e}"));
    let mut serve = Serve::start(&project.to_string_lossy());
    if let Err(failure) = transcript::run_transcript(&mut serve, name, &text) {
        panic!("{failure}");
    }
}

#[test]
fn the_parse_transcript_replays_against_serve() {
    replay("parse");
}
