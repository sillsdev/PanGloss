//! `pangloss keyboard-cost-table` and the serve op `keyboardCostTable` answer one table (#1052 slice 2), and `--describe` declares what the op is.

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use serde_json::{json, Value};

const BIN: &str = env!("CARGO_BIN_EXE_pangloss");

fn project() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../pg-service/tests/data/match-fixture.xml")
}

struct Server {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: BufReader<ChildStdout>,
}

impl Server {
    fn start() -> Server {
        let mut child = Command::new(BIN)
            .args(["serve", "--project"])
            .arg(project())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("pangloss serve must start");
        let stdin = child.stdin.take();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        let mut server = Server {
            child,
            stdin,
            stdout,
        };
        assert_eq!(server.read_line()["type"], "ready");
        server
    }

    fn read_line(&mut self) -> Value {
        let mut line = String::new();
        let n = self.stdout.read_line(&mut line).expect("read stdout");
        assert!(n > 0, "server closed stdout");
        serde_json::from_str(line.trim_end()).unwrap_or_else(|e| panic!("not JSON ({e}): {line}"))
    }

    fn ask(&mut self, fields: Value) -> Value {
        let mut request = fields;
        request["id"] = json!("k");
        request["op"] = json!("keyboardCostTable");
        let stdin = self.stdin.as_mut().expect("stdin open");
        stdin.write_all(request.to_string().as_bytes()).unwrap();
        stdin.write_all(b"\n").unwrap();
        stdin.flush().unwrap();
        self.read_line()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        drop(self.stdin.take());
        let _ = self.child.wait();
    }
}

fn cli(args: &[&str]) -> std::process::Output {
    Command::new(BIN)
        .arg("keyboard-cost-table")
        .args(args)
        .output()
        .expect("pangloss runs")
}

#[test]
fn serve_and_the_cli_write_the_same_table_byte_for_byte() {
    let mut server = Server::start();
    let cases: [(&[&str], Value); 4] = [
        (&[], json!({})),
        (&["--layout", "de-windows"], json!({"layout": "de-windows"})),
        (&["--language=fr"], json!({"language": "fr"})),
        (&["--language", "pt-BR"], json!({"language": "pt-BR"})),
    ];
    for (args, request) in cases {
        let answer = server.ask(request.clone());
        assert_eq!(answer["type"], "result", "{request}: {answer}");
        let output = cli(args);
        assert!(output.status.success(), "{args:?}: {output:?}");
        let text = String::from_utf8(output.stdout).unwrap();
        let table: Value = serde_json::from_str(text.trim_end()).unwrap();
        assert_eq!(table, answer["costTable"], "{args:?}");
        // The serve line is read into a sorted map; the same typed table written again is the CLI's bytes.
        let typed: pg_service::cost_table::CostTableWire =
            serde_json::from_value(answer["costTable"].clone()).unwrap();
        assert_eq!(
            text.trim_end(),
            serde_json::to_string(&typed).unwrap(),
            "{args:?}"
        );
    }
}

#[test]
fn the_cli_refuses_what_the_op_refuses() {
    for (args, code) in [
        (&["--layout", "qwertz-9000"][..], "unknown_keyboard"),
        (&["--language", "xx"][..], "unknown_keyboard"),
        (
            &["--layout", "en-windows", "--language", "en"][..],
            "bad_request",
        ),
    ] {
        let mut full = args.to_vec();
        full.push("--json");
        let output = cli(&full);
        assert_eq!(output.status.code(), Some(1), "{args:?}: {output:?}");
        let error: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(error["code"], code, "{args:?}: {error}");
    }
    let usage = cli(&["--bogus"]);
    assert_eq!(usage.status.code(), Some(2));
}

#[test]
fn describe_lists_the_layouts_and_declares_the_op_and_its_twin() {
    let output = Command::new(BIN).arg("--describe").output().unwrap();
    let describe: Value = serde_json::from_slice(&output.stdout).unwrap();
    let op = &describe["interfaces"]["serveOps"]["keyboardCostTable"];
    assert_eq!(op["request"], json!(["layout", "language"]));
    assert_eq!(op["cliTwin"], "keyboard-cost-table");
    let ids: Vec<&str> = op["layouts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, pg_keyboard::layout_ids());
    assert!(ids.contains(&op["default"].as_str().unwrap()));
    let command = describe["commands"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "keyboard-cost-table")
        .expect("the command is declared");
    let flags: Vec<&str> = command["flags"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["name"].as_str().unwrap())
        .collect();
    assert_eq!(flags, ["--layout", "--language", "--out", "--json"]);
    assert_eq!(command["outputSchema"][0]["schema"], "pangloss.costTable");
}
