//! `pangloss serve` against `pangloss parse`: the warm `result` must equal the cold document, and the protocol must survive bad requests.

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use serde_json::{json, Value};

const BIN: &str = env!("CARGO_BIN_EXE_pangloss");

fn data(name: &str) -> String {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data")
        .join(name)
        .to_string_lossy()
        .into_owned()
}

struct Server {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: BufReader<ChildStdout>,
}

impl Server {
    fn start(project: &str, extra: &[&str]) -> (Server, Value) {
        let mut child = Command::new(BIN)
            .args(["serve", "--project", project])
            .args(extra)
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
        let ready = server.read_line();
        (server, ready)
    }

    fn read_line(&mut self) -> Value {
        let mut line = String::new();
        let n = self.stdout.read_line(&mut line).expect("read stdout");
        assert!(n > 0, "server closed stdout before the expected line");
        assert!(line.ends_with('\n'), "protocol lines end with a newline");
        serde_json::from_str(line.trim_end()).unwrap_or_else(|e| panic!("not JSON ({e}): {line}"))
    }

    fn send_raw(&mut self, line: &str) {
        let stdin = self.stdin.as_mut().expect("stdin open");
        stdin.write_all(line.as_bytes()).unwrap();
        stdin.write_all(b"\n").unwrap();
        stdin.flush().unwrap();
    }

    fn ask(&mut self, request: Value) -> Value {
        self.send_raw(&request.to_string());
        self.read_line()
    }

    fn parse(&mut self, id: &str, word: &str, details: bool) -> Value {
        self.ask(json!({"id": id, "op": "parse", "word": word, "traceDetails": details}))
    }

    fn finish(mut self) -> std::process::ExitStatus {
        drop(self.stdin.take());
        let mut rest = String::new();
        std::io::Read::read_to_string(&mut self.stdout, &mut rest).unwrap();
        assert_eq!(rest, "", "no protocol output after the last response");
        self.child.wait().unwrap()
    }
}

fn is_wall_clock_field(key: &str) -> bool {
    key.ends_with("ElapsedNs")
        || matches!(
            key,
            "elapsedNs" | "timedNs" | "timingOverrunNs" | "unattributedNs"
        )
}

/// Removes every wall-clock field, the only fields allowed to differ between a warm and a cold run.
fn strip_timing(value: &mut Value) {
    match value {
        Value::Object(map) => {
            map.retain(|key, _| !is_wall_clock_field(key));
            map.values_mut().for_each(strip_timing);
        }
        Value::Array(items) => items.iter_mut().for_each(strip_timing),
        _ => {}
    }
}

/// The cold command's stdout and exit code.
fn cold_raw(project: &str, word: &str, details: bool, extra: &[&str]) -> (String, i32) {
    let mut args = vec!["parse", project, word, "--trace", "--json"];
    if details {
        args.push("--trace-details");
    }
    args.extend_from_slice(extra);
    let output = Command::new(BIN).args(&args).output().unwrap();
    (
        String::from_utf8(output.stdout).unwrap(),
        output.status.code().unwrap(),
    )
}

/// Asserts the warm response is a result whose `exitCode` and `result` equal the cold command's, ignoring wall-clock fields; returns the cold stdout size.
fn assert_warm_equals_cold(
    server: &mut Server,
    project: &str,
    word: &str,
    details: bool,
    extra: &[&str],
) -> usize {
    let response = server.ask(
        json!({"id": word, "op": "parse", "word": word, "traceDetails": details, "ruleTrace": true}),
    );
    assert_eq!(response["type"], "result", "{word}: {response}");
    assert_eq!(response["id"], word);
    let (stdout, code) = cold_raw(project, word, details, extra);
    assert_eq!(
        response["exitCode"], code,
        "{word} (traceDetails={details}): exit code"
    );
    if details {
        let mut warm = response["result"].clone();
        let mut cold: Value =
            serde_json::from_str(&stdout).unwrap_or_else(|e| panic!("cold not JSON ({e})"));
        strip_timing(&mut warm);
        strip_timing(&mut cold);
        assert_eq!(warm, cold, "{word}: warm differs from cold");
    } else {
        assert_eq!(
            response["result"],
            Value::String(stdout.clone()),
            "{word}: stdout text"
        );
    }
    stdout.len()
}

#[test]
fn ready_line_announces_its_schema_and_load_time() {
    let (server, ready) =
        Server::start(&data("../../../pg-parse/tests/data/trace-family.xml"), &[]);
    assert_eq!(ready["type"], "ready");
    assert_eq!(ready["schema"], "pangloss.serve");
    assert_eq!(ready["schemaVersion"], 4);
    assert_eq!(ready["diagnostics"], json!([]), "{ready}");
    assert!(ready["loadMs"].is_u64(), "{ready}");
    assert!(ready.get("timing").is_none());
    assert!(server.finish().success());
}

#[test]
fn warm_trace_details_equal_cold_parse_for_words_and_non_words() {
    let project = data("../../../pg-parse/tests/data/trace-family.xml");
    let (mut server, _) = Server::start(&project, &[]);
    let mut largest = 0;
    for word in [
        "zodut",
        "vem",
        "kib",
        "tay",
        "fom",
        "xqzzkt",
        "q",
        "zodutzodutzodut",
    ] {
        largest = largest.max(assert_warm_equals_cold(
            &mut server,
            &project,
            word,
            true,
            &[],
        ));
    }
    assert!(
        largest > 2_000,
        "the word set must include a sizeable trace: {largest} bytes"
    );
    assert!(server.finish().success());
}

#[test]
fn a_repeated_word_gives_the_same_result_each_time() {
    let (mut server, _) =
        Server::start(&data("../../../pg-parse/tests/data/trace-family.xml"), &[]);
    let mut first = server.parse("a", "zodut", true)["result"].clone();
    let mut second = server.parse("b", "zodut", true)["result"].clone();
    strip_timing(&mut first);
    strip_timing(&mut second);
    assert_eq!(first, second);
    assert!(server.finish().success());
}

#[test]
fn warm_plain_mode_equals_cold_stdout_exactly() {
    let project = data("../../../pg-parse/tests/data/trace-family.xml");
    let (mut server, _) = Server::start(&project, &[]);
    for word in ["zodut", "vem", "kib", "xqzzkt"] {
        assert_warm_equals_cold(&mut server, &project, word, false, &[]);
    }
    assert!(server.finish().success());
}

/// Plain mode builds and sends the rule-trace tree only when `ruleTrace` is true.
#[test]
fn plain_mode_carries_the_rule_trace_only_when_asked() {
    let project = data("../../../pg-parse/tests/data/trace-family.xml");
    let (mut server, _) = Server::start(&project, &[]);
    for word in ["zodut", "vem", "xqzzkt"] {
        let (cold, _) = cold_raw(&project, word, false, &[]);
        let head = format!("{}\n", cold.lines().next().unwrap());
        for request in [
            json!({"id": "d", "op": "parse", "word": word}),
            json!({"id": "d", "op": "parse", "word": word, "traceDetails": false, "ruleTrace": false}),
        ] {
            let r = server.ask(request);
            assert_eq!(r["result"], Value::String(head.clone()), "{word}: {r}");
        }
        let r = server.ask(json!({"id": "t", "op": "parse", "word": word, "ruleTrace": true}));
        assert_eq!(r["result"], Value::String(cold.clone()), "{word}: {r}");
    }
    let r = server.ask(json!({"id": "t", "op": "parse", "word": "vem", "ruleTrace": 1}));
    assert_eq!(r["code"], "bad_request", "{r}");
    let r = server.ask(json!({"id": "t", "op": "parse", "word": "vem", "traceDetails": true}));
    assert!(r["result"].is_object(), "{r}");
    assert!(server.finish().success());
}

fn staged(name: &str) -> String {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../conformance-staging/languages")
        .join(name)
        .join("grammar.xml")
        .to_string_lossy()
        .into_owned()
}

/// Batch's `work_steps` for one word under the given extra batch flags.
fn batch_work_steps(project: &str, word: &str, extra: &[&str]) -> (String, u64) {
    let dir =
        crate::scratch_support::root().join(format!("pg-serve-ws-{}-{word}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let words = dir.join("w.txt");
    let out = dir.join("o.tsv");
    std::fs::write(&words, format!("{word}\n")).unwrap();
    let status = Command::new(BIN)
        .args(["batch", project])
        .arg(&words)
        .arg("--out")
        .arg(&out)
        .args(["--work-columns"])
        .args(extra)
        .output()
        .unwrap()
        .status;
    assert!(status.success());
    let text = std::fs::read_to_string(&out).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    let cols: Vec<&str> = text.lines().next().unwrap().split('\t').collect();
    (cols[3].to_string(), cols[5].parse().unwrap())
}

/// Plain `workSteps` is the untraced count batch reports, whatever `ruleTrace` would give.
#[test]
fn plain_work_steps_equal_batch_work_steps() {
    for (project, words) in [
        (
            data("../../../pg-parse/tests/data/trace-family.xml"),
            vec!["zodut", "vem", "xqzzkt"],
        ),
        (
            staged("prefixal-discontinuous-slot-dependency"),
            vec!["niyidtan"],
        ),
    ] {
        let (mut server, _) = Server::start(&project, &[]);
        for word in words {
            let r = server.parse("p", word, false);
            let (_, steps) = batch_work_steps(&project, word, &[]);
            assert_eq!(r["workSteps"], steps, "{word}: {r}");
        }
        assert!(server.finish().success());
    }
}

/// Near `--work-cap` plain (untraced, as batch) and `ruleTrace:true` can disagree; pick the cap so `cap + cap/16` (the confirmation reserve) sits between them.
#[test]
fn near_the_work_cap_plain_follows_batch_not_the_traced_parse() {
    let project = staged("prefixal-discontinuous-slot-dependency");
    let (_, plain_steps) = batch_work_steps(&project, "niyidtan", &[]);
    let traced_steps = {
        let (mut server, _) = Server::start(&project, &[]);
        let traced =
            server.ask(json!({"id": "t", "op": "parse", "word": "niyidtan", "ruleTrace": true}));
        assert!(server.finish().success());
        traced["workSteps"].as_u64().unwrap()
    };
    let (low, high) = (plain_steps.min(traced_steps), plain_steps.max(traced_steps));
    assert!(
        low < high,
        "expected plain ({plain_steps}) and traced ({traced_steps}) work steps to differ"
    );
    let target = (low + high) / 2;
    let cap_val = (1..=high)
        .find(|&c| c + c / 16 >= target)
        .expect("cap with confirmation reserve reaches midpoint");
    assert!(
        cap_val + cap_val / 16 < high,
        "cap={cap_val} reserve overshoots high={high} (low={low})"
    );
    let cap = cap_val.to_string();
    let (mut server, _) = Server::start(&project, &["--work-cap", &cap]);
    let plain = server.parse("p", "niyidtan", false);
    let traced =
        server.ask(json!({"id": "t", "op": "parse", "word": "niyidtan", "ruleTrace": true}));
    let (batch_status, _) = batch_work_steps(&project, "niyidtan", &["--work-cap", &cap]);
    let (expect_plain, expect_traced) = if plain_steps < traced_steps {
        ("ok", "CAP")
    } else {
        ("CAP", "ok")
    };
    assert_eq!(plain["status"], expect_plain, "cap={cap} plain={plain}");
    assert_eq!(batch_status, expect_plain, "cap={cap}");
    assert_eq!(traced["status"], expect_traced, "cap={cap} traced={traced}");
    assert!(server.finish().success());
}

#[test]
fn describe_declares_the_parse_request_fields() {
    let output = Command::new(BIN).arg("--describe").output().unwrap();
    let doc: Value = serde_json::from_slice(&output.stdout).unwrap();
    let parse = &doc["interfaces"]["serveOps"]["parse"];
    assert_eq!(parse["defaultRuleTrace"], false, "{parse}");
    let fields: Vec<&str> = parse["request"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(fields.contains(&"ruleTrace") && fields.contains(&"traceDetails"));
    assert!(fields.contains(&"analyses") && fields.contains(&"morphSpans"));
    assert_eq!(parse["defaultAnalyses"], false, "{parse}");
}

#[test]
fn an_incomplete_parse_is_a_result_with_the_cold_exit_code() {
    let project = data("../../../pg-parse/tests/data/trace-family.xml");
    let (mut server, _) = Server::start(&project, &["--work-cap", "100"]);
    assert_warm_equals_cold(&mut server, &project, "zodut", true, &["--work-cap", "100"]);
    let r = server.parse("p", "zodut", false);
    assert_eq!(r["type"], "result", "{r}");
    assert_eq!(r["exitCode"], 0);
    assert_warm_equals_cold(
        &mut server,
        &project,
        "zodut",
        false,
        &["--work-cap", "100"],
    );
    assert!(server.finish().success());
}

/// Both modes carry the word's `workSteps` beside `result`, equal to the trace document's own search counts.
#[test]
fn results_carry_the_words_search_counts_in_both_modes() {
    for extra in [&[][..], &["--work-cap", "100"][..]] {
        let (mut server, _) = Server::start(
            &data("../../../pg-parse/tests/data/trace-family.xml"),
            extra,
        );
        for word in ["zodut", "vem", "xqzzkt"] {
            let detailed = server.parse("d", word, true);
            let plain = server.parse("p", word, false);
            let search = &detailed["result"]["search"];
            assert!(
                search["workSteps"].as_u64().unwrap() > 0,
                "{word}: {search}"
            );
            let traced = server.ask(
                json!({"id": "r", "op": "parse", "word": word, "traceDetails": false, "ruleTrace": true}),
            );
            for r in [&detailed, &plain, &traced] {
                assert!(r.get("steps").is_none(), "{word} {extra:?}: {r}");
                assert!(search.get("steps").is_none(), "{word} {extra:?}: {search}");
            }
            for r in [&detailed, &traced] {
                assert_eq!(r["workSteps"], search["workSteps"], "{word} {extra:?}: {r}");
            }
            // Without a trace the count is the engine's own (batch's `work_steps`); trace nodes add steps.
            assert!(
                plain["workSteps"].as_u64() <= search["workSteps"].as_u64(),
                "{word} {extra:?}: {plain}"
            );
        }
        assert!(server.finish().success());
    }
}

#[test]
fn guessed_words_match_cold_in_both_modes() {
    let project = data("../../../pg-service/tests/data/trace-guess.xml");
    let (mut server, _) = Server::start(&project, &["--guess"]);
    assert_warm_equals_cold(&mut server, &project, "gag", true, &["--guess"]);
    assert_warm_equals_cold(&mut server, &project, "gag", false, &["--guess"]);
    let r = server.parse("g", "gag", false);
    assert!(
        r["result"].as_str().unwrap().contains("guessed:\ttrue\n"),
        "{r}"
    );
    assert_eq!(r["guessed"], true, "{r}");
    assert!(server.finish().success());

    // HC XML never guesses by default; without an explicit flag the result string has no `guessed:` line.
    for extra in [&[][..], &["--guess=false"][..]] {
        let (mut server, _) = Server::start(&project, extra);
        let r = server.parse("g", "gag", false);
        assert_eq!(r["guessed"], false, "{extra:?}: {r}");
        assert!(
            r["result"].as_str().unwrap().starts_with("gag\t-\n"),
            "{extra:?}: {r}"
        );
        assert!(
            !r["result"].as_str().unwrap().contains("guessed:"),
            "{extra:?}: {r}"
        );
        assert!(server.finish().success());
    }
}

#[test]
fn an_oversized_request_line_is_refused_and_the_server_keeps_running() {
    let (mut server, _) =
        Server::start(&data("../../../pg-parse/tests/data/trace-family.xml"), &[]);
    server.send_raw(&"x".repeat((1 << 20) + 10));
    let r = server.read_line();
    assert_eq!(
        (r["type"].as_str(), r["code"].as_str()),
        (Some("error"), Some("request_too_large"))
    );
    let r = server.parse("after", "vem", true);
    assert_eq!(r["type"], "result");
    assert!(server.finish().success());
}

#[test]
fn closing_stdin_during_a_parse_still_answers_it() {
    let (mut server, _) =
        Server::start(&data("../../../pg-parse/tests/data/trace-family.xml"), &[]);
    server.send_raw(&json!({"id": "slow", "op": "parse", "word": "vem"}).to_string());
    drop(server.stdin.take());
    let r = server.read_line();
    assert_eq!(
        (r["id"].as_str(), r["type"].as_str()),
        (Some("slow"), Some("result"))
    );
    assert!(server.finish().success());
}

#[test]
fn eof_drains_every_queued_request_in_order() {
    let (mut server, _) =
        Server::start(&data("../../../pg-parse/tests/data/trace-family.xml"), &[]);
    let input = ["a", "b", "c"]
        .map(|id| json!({"id": id, "op": "parse", "word": "vem"}).to_string() + "\n")
        .concat();
    let mut stdin = server.stdin.take().unwrap();
    stdin.write_all(input.as_bytes()).unwrap();
    drop(stdin);
    for id in ["a", "b", "c"] {
        let r = server.read_line();
        assert_eq!(
            (r["id"].as_str(), r["type"].as_str()),
            (Some(id), Some("result"))
        );
    }
    assert!(server.finish().success());
}

#[test]
fn eof_answers_an_unterminated_last_line() {
    let (mut server, _) =
        Server::start(&data("../../../pg-parse/tests/data/trace-family.xml"), &[]);
    let mut stdin = server.stdin.take().unwrap();
    stdin
        .write_all(
            json!({"id": "tail", "op": "parse", "word": "vem"})
                .to_string()
                .as_bytes(),
        )
        .unwrap();
    drop(stdin);
    let r = server.read_line();
    assert_eq!(
        (r["id"].as_str(), r["type"].as_str()),
        (Some("tail"), Some("result"))
    );
    assert!(server.finish().success());
}

#[test]
fn shutdown_mid_queue_abandons_what_follows() {
    let (mut server, _) =
        Server::start(&data("../../../pg-parse/tests/data/trace-family.xml"), &[]);
    let input = [
        json!({"id": "a", "op": "parse", "word": "vem"}),
        json!({"id": "s", "op": "shutdown"}),
        json!({"id": "z", "op": "parse", "word": "vem"}),
    ]
    .map(|v| v.to_string() + "\n")
    .concat();
    let mut stdin = server.stdin.take().unwrap();
    stdin.write_all(input.as_bytes()).unwrap();
    drop(stdin);
    assert_eq!(server.read_line()["id"], "a");
    assert_eq!(server.read_line(), json!({"id": "s", "type": "bye"}));
    assert!(server.finish().success());
}

#[test]
fn bad_requests_get_an_error_and_the_server_keeps_running() {
    let (mut server, _) =
        Server::start(&data("../../../pg-parse/tests/data/trace-family.xml"), &[]);

    server.send_raw("{not json");
    let r = server.read_line();
    assert_eq!(
        (r["type"].as_str(), r["code"].as_str()),
        (Some("error"), Some("malformed_json"))
    );
    assert_eq!(r["id"], Value::Null);

    let r = server.ask(json!({"id": "u", "op": "frobnicate"}));
    assert_eq!(
        (r["type"].as_str(), r["code"].as_str()),
        (Some("error"), Some("unknown_op"))
    );
    assert_eq!(r["id"], "u");

    // Removed ops (#544) answer like any unknown op; `pangloss grammar-health` replaces them.
    for op in ["health", "shadowedAllomorphs"] {
        let r = server.ask(json!({"id": op, "op": op}));
        assert_eq!(
            (r["type"].as_str(), r["code"].as_str()),
            (Some("error"), Some("unknown_op")),
            "{op}"
        );
    }

    let r = server.ask(json!({"id": "w", "op": "parse"}));
    assert_eq!(r["code"], "bad_request");
    assert_eq!(r["id"], "w");

    let r = server.ask(json!({"id": "t", "op": "parse", "word": "vem", "traceDetails": "yes"}));
    assert_eq!(r["code"], "bad_request");

    let r = server.ask(json!([1, 2]));
    assert_eq!(r["code"], "bad_request");

    let r = server.ask(json!({"op": "parse", "word": "vem"}));
    assert_eq!(r["code"], "bad_request");
    assert_eq!(r["id"], Value::Null);

    // Blank lines are skipped, and the server still parses afterwards.
    server.send_raw("");
    let r = server.parse("ok", "vem", true);
    assert_eq!(
        (r["type"].as_str(), r["id"].as_str()),
        (Some("result"), Some("ok"))
    );
    assert!(server.finish().success());
}

#[test]
fn shutdown_answers_bye_and_exits_zero() {
    let (mut server, _) =
        Server::start(&data("../../../pg-parse/tests/data/trace-family.xml"), &[]);
    let r = server.ask(json!({"id": "bye-1", "op": "shutdown"}));
    assert_eq!(r, json!({"id": "bye-1", "type": "bye"}));
    assert!(server.finish().success());
}

#[test]
fn eof_on_stdin_exits_zero_without_output() {
    let (server, _) = Server::start(&data("../../../pg-parse/tests/data/trace-family.xml"), &[]);
    assert!(server.finish().success());
}

#[test]
fn load_failure_reports_fatal_and_exits_non_zero() {
    let (server, fatal) = Server::start("no-such-project.fwdata", &[]);
    assert_eq!(fatal["type"], "fatal");
    assert_eq!(fatal["code"], "grammar_load_failed");
    assert!(fatal["message"].as_str().is_some_and(|m| !m.is_empty()));
    assert!(!server.finish().success());
}

#[test]
fn a_missing_project_flag_is_a_fatal_usage_error() {
    let output = Command::new(BIN).arg("serve").output().unwrap();
    assert!(!output.status.success());
    let line: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        (line["type"].as_str(), line["code"].as_str()),
        (Some("fatal"), Some("usage"))
    );
}

#[test]
fn timing_flag_adds_phase_timings() {
    let (mut server, ready) = Server::start(
        &data("../../../pg-parse/tests/data/trace-family.xml"),
        &["--timing"],
    );
    assert!(ready["timing"]["compileMs"].is_u64(), "{ready}");
    assert!(ready["timing"]["importMs"].is_u64(), "{ready}");
    let r = server.parse("t", "vem", true);
    assert!(
        r["timing"]["parseMs"].is_u64() && r["timing"]["renderMs"].is_u64(),
        "{r}"
    );
    assert!(server.finish().success());
}

#[test]
fn describe_publishes_the_serve_protocol_version() {
    let output = Command::new(BIN).arg("--describe").output().unwrap();
    let doc: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(doc["interfaces"]["serve"]["schema"], "pangloss.serve");
    assert_eq!(doc["interfaces"]["serve"]["schemaVersion"], 4);
    assert_eq!(doc["schema"], "pangloss.describe");
    assert_eq!(doc["schemaVersion"], 2);
    assert_eq!(doc["interfaces"]["batchTsv"]["schemaVersion"], 5);
    assert!(doc["commands"]
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c["name"] == "serve"));
    let batch = doc["commands"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "batch")
        .unwrap();
    assert!(batch["flags"]
        .as_array()
        .unwrap()
        .iter()
        .any(|f| f["name"] == "--work-columns"));
}

#[test]
fn result_status_distinguishes_work_limit_from_timeout_in_both_modes() {
    for (args, expected) in [
        (&[][..], "ok"),
        (&["--work-cap", "1"][..], "CAP"),
        (&["--work-cap", "100"][..], "CAP"),
        (&["--word-timeout-ms", "0"][..], "TIMEOUT"),
    ] {
        let (mut server, _) =
            Server::start(&data("../../../pg-parse/tests/data/trace-family.xml"), args);
        for details in [false, true] {
            let response = server.parse("word", "zodut", details);
            assert_eq!(response["type"], "result");
            assert_eq!(response["status"], expected, "{args:?}: {response}");
            assert!(response.get("steps").is_none(), "{response}");
            assert!(response["workSteps"].is_u64());
            if let Some(cap) = args.iter().position(|a| *a == "--work-cap") {
                let cap: u64 = args[cap + 1].parse().unwrap();
                let work = response["workSteps"].as_u64().unwrap();
                let reserve = if cap >= 16 { cap / 16 } else { 0 };
                assert!(
                    (cap..=cap + reserve).contains(&work),
                    "work {work} outside {cap}..={}",
                    cap + reserve
                );
            }
        }
        assert!(server.finish().success());
    }
}

fn circumfix_project() -> String {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../pg-parse/tests/data/adhoc-prohibition-circumfix-pairings/project.fwdata")
        .to_string_lossy()
        .into_owned()
}

/// The `analyses` and `unavailable` members of each `batch --analyses` row for `words`, as JSON text per word.
fn batch_readings(project: &str, words: &[&str], extra: &[&str]) -> Vec<(Value, Value)> {
    let dir = crate::scratch_support::root().join(format!(
        "pg-serve-readings-{}-{}",
        std::process::id(),
        extra.len()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let list = dir.join("w.txt");
    let tsv = dir.join("o.tsv");
    let sidecar = dir.join("a.jsonl");
    std::fs::write(&list, words.join("\n") + "\n").unwrap();
    let status = Command::new(BIN)
        .args(["batch", project])
        .arg(&list)
        .arg("--out")
        .arg(&tsv)
        .arg("--analyses")
        .arg(&sidecar)
        .args(extra)
        .output()
        .unwrap()
        .status;
    assert!(status.success());
    let rows: Vec<(Value, Value)> = std::fs::read_to_string(&sidecar)
        .unwrap()
        .lines()
        .map(|line| {
            let row: Value = serde_json::from_str(line).unwrap();
            (row["analyses"].clone(), row["unavailable"].clone())
        })
        .collect();
    let _ = std::fs::remove_dir_all(&dir);
    rows
}

/// `analyses:true` (with and without `morphSpans`) gives, per word, the values `batch --analyses` (and `--morph-spans`) write (serve writes keys sorted, batch in struct order); false or absent fields keep the plain response.
#[test]
fn analyses_and_morph_spans_equal_the_batch_rows() {
    let project = circumfix_project();
    let words = ["tagaka", "togaki", "xqzzkt"];
    let (mut server, _) = Server::start(&project, &[]);
    for (spans, extra) in [(false, &[][..]), (true, &["--morph-spans"][..])] {
        let batch = batch_readings(&project, &words, extra);
        let mut readings = 0;
        for (word, (analyses, unavailable)) in words.iter().zip(&batch) {
            let mut request = json!({"id": "a", "op": "parse", "word": word, "analyses": true});
            if spans {
                request["morphSpans"] = json!(true);
            }
            let r = server.ask(request);
            assert_eq!(r["type"], "result", "{word}: {r}");
            assert_eq!(&r["analyses"], analyses, "{word}: {r}");
            assert_eq!(&r["unavailable"], unavailable, "{word}: {r}");
            readings += r["analyses"].as_array().unwrap().len();
            for reading in r["analyses"].as_array().unwrap() {
                assert_eq!(reading.get("morphSpans").is_some(), spans, "{reading}");
            }
            let (cold, _) = cold_raw(&project, word, false, &[]);
            let head = format!("{}\n", cold.lines().next().unwrap());
            assert_eq!(r["result"], Value::String(head), "{word}: {r}");
        }
        assert!(readings > 0, "the words must have readings to compare");
    }
    for word in words {
        let plain = server.parse("p", word, false);
        let r = server.ask(
            json!({"id": "p", "op": "parse", "word": word, "analyses": false, "morphSpans": false}),
        );
        assert_eq!(r, plain, "{word}");
        assert!(r.get("analyses").is_none() && r.get("unavailable").is_none());
        // The unknown field this case once sent and ignored is now a refusal naming it (#909: one closed request shape).
        let r = server.ask(json!({"id": "p", "op": "parse", "word": word, "unknownField": true}));
        assert_eq!(r["code"], "bad_request", "{r}");
        assert!(
            r["message"].as_str().unwrap().contains("unknownField"),
            "{r}"
        );
    }
    assert!(server.finish().success());
}

/// A word stopped by the work cap is a `result` whose `status` says so, and its `analyses` are batch's for the same cap.
#[test]
fn a_capped_word_returns_the_partial_readings_batch_returns() {
    let project = circumfix_project();
    let (mut server, _) = Server::start(&project, &["--work-cap", "120"]);
    let batch = batch_readings(&project, &["tagaka"], &["--work-cap", "120"]);
    let r = server.ask(json!({"id": "c", "op": "parse", "word": "tagaka", "analyses": true}));
    assert_eq!(r["type"], "result", "{r}");
    assert_eq!(r["status"], "CAP", "{r}");
    assert_eq!(r["analyses"], batch[0].0, "{r}");
    assert_eq!(r["unavailable"], batch[0].1, "{r}");
    assert!(server.finish().success());
    let (mut whole, _) = Server::start(&project, &[]);
    let r = whole.ask(json!({"id": "c", "op": "parse", "word": "tagaka", "analyses": true}));
    assert_eq!(r["status"], "ok", "{r}");
    assert!(!r["analyses"].as_array().unwrap().is_empty(), "{r}");
    assert!(whole.finish().success());
}

#[test]
fn analyses_requests_that_cannot_be_answered_are_refused() {
    let project = circumfix_project();
    let (mut server, _) = Server::start(&project, &[]);
    for extra in [
        json!({"morphSpans": true}),
        json!({"analyses": 1}),
        json!({"analyses": true, "morphSpans": "yes"}),
        json!({"analyses": true, "traceDetails": true}),
        json!({"analyses": true, "ruleTrace": true}),
        json!({"analyses": true, "ruleCosts": true}),
    ] {
        let mut request = json!({"id": "x", "op": "parse", "word": "tagaka"});
        request
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let r = server.ask(request);
        assert_eq!(r["code"], "bad_request", "{extra}: {r}");
    }
    assert!(server.finish().success());
}

#[test]
fn serve_text_policy_flag_loads_workspace_policy_and_refuses_bad_files() {
    let project = circumfix_project();
    let dir = tempfile::tempdir().unwrap();
    let policy_path = dir.path().join("policy.toml");
    std::fs::write(
        &policy_path,
        "format = \"pangloss-text-policy/v1\"\n[non_word_rules]\nurls = true\n",
    )
    .unwrap();
    let (mut server, ready) =
        Server::start(&project, &["--text-policy", policy_path.to_str().unwrap()]);
    assert!(ready["capabilities"]
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c == "textPolicy"));
    let got = server.ask(json!({"id": "tp", "op": "textPolicy"}));
    assert_eq!(got["type"], "result", "{got}");
    assert_eq!(got["hasWorkspaceOverride"], true);
    assert_eq!(got["policy"]["nonWordRules"]["urls"], true);
    assert_eq!(got["provenance"]["nonWordRules"]["urls"], "workspace");
    assert_eq!(got["inputsStamp"], ready["inputsStamp"]);
    assert!(server.finish().success());

    let missing = dir.path().join("missing.toml");
    let out = Command::new(BIN)
        .args([
            "serve",
            "--project",
            &project,
            "--text-policy",
            missing.to_str().unwrap(),
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let fatal: Value = serde_json::from_str(
        String::from_utf8(out.stdout)
            .unwrap()
            .lines()
            .next()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(fatal["type"], "fatal");
    assert_eq!(fatal["code"], "bad_request");
}

#[test]
fn serve_classify_op_and_describe_capability() {
    let project = circumfix_project();
    let (mut server, ready) = Server::start(&project, &[]);
    assert!(ready["capabilities"]
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c == "classify"));
    let got = server.ask(json!({
        "id": "cl1",
        "op": "classify",
        "words": ["kati", "kati", "123"],
        "includeSummary": true
    }));
    assert_eq!(got["type"], "result", "{got}");
    assert_eq!(got["op"], "classify");
    assert_eq!(got["complete"], true);
    assert_eq!(got["inputsStamp"], ready["inputsStamp"]);
    assert_eq!(got["results"].as_array().unwrap().len(), 3);
    assert_eq!(got["summary"]["totalTokens"], 3);
    assert_eq!(got["summary"]["totalTypes"], 2);
    assert!(server.finish().success());

    let out = Command::new(BIN).arg("--describe").output().unwrap();
    assert!(out.status.success());
    let desc: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(desc["interfaces"]["serveOps"]["classify"].is_object());
}

fn start_with_args(args: &[String]) -> (Server, Value) {
    let mut child = Command::new(BIN)
        .arg("serve")
        .args(args)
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
    let ready = server.read_line();
    (server, ready)
}

#[test]
fn multi_grammar_partial_load_serves_good_and_reports_failed() {
    let good = data("../../../pg-parse/tests/data/trace-family.xml");
    let missing = "no-such-secondary-grammar.xml";
    let (mut server, ready) = start_with_args(&[
        "--grammar".into(),
        format!("bad={missing}"),
        "--grammar".into(),
        format!("good={good}"),
    ]);
    assert_eq!(ready["type"], "ready", "{ready}");
    assert!(ready.get("grammars").is_none(), "{ready}");
    assert!(
        !ready["capabilities"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c == "multiGrammar"),
        "{ready}"
    );
    let failed = ready["failedGrammars"].as_array().expect("failedGrammars");
    assert_eq!(failed.len(), 1, "{ready}");
    assert_eq!(failed[0]["path"], missing);
    assert_eq!(failed[0]["languages"], json!(["bad"]));
    assert_eq!(failed[0]["code"], "grammar_load_failed");
    assert!(failed[0].get("grammarId").is_none());
    assert!(failed[0]["message"].as_str().is_some_and(|m| !m.is_empty()));

    let parsed_default = server.parse("p1", "a", false);
    assert_eq!(parsed_default["type"], "result", "{parsed_default}");
    let parsed_good =
        server.ask(json!({"id": "p2", "op": "parse", "word": "a", "language": "good"}));
    assert_eq!(parsed_good["type"], "result", "{parsed_good}");
    let parsed_bad = server.ask(json!({"id": "p3", "op": "parse", "word": "a", "language": "bad"}));
    assert_eq!(parsed_bad["type"], "error", "{parsed_bad}");
    assert_eq!(parsed_bad["reason"], "language_unknown", "{parsed_bad}");

    assert_eq!(
        server.ask(json!({"id": "bye", "op": "shutdown"})),
        json!({"id": "bye", "type": "bye"})
    );
    assert!(server.finish().success());
}

#[test]
fn multi_grammar_partial_load_with_corrupt_pack_and_two_good_grammars() {
    let dir = tempfile::tempdir().unwrap();
    let corrupt_pack = dir.path().join("broken.pgpack");
    std::fs::write(&corrupt_pack, b"not a valid pgpack").unwrap();
    let g1 = data("../../../pg-parse/tests/data/trace-family.xml");
    let g2 = circumfix_project();
    let (mut server, ready) = start_with_args(&[
        "--grammar".into(),
        format!("bad={}", corrupt_pack.display()),
        "--grammar".into(),
        format!("g1={g1}"),
        "--grammar".into(),
        format!("g2={g2}"),
    ]);
    assert_eq!(ready["type"], "ready", "{ready}");
    assert!(
        ready["capabilities"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c == "multiGrammar"),
        "{ready}"
    );
    let grammars = ready["grammars"].as_array().expect("grammars");
    assert_eq!(grammars.len(), 2, "{ready}");
    assert_eq!(grammars[0]["languages"], json!(["g1"]));
    assert_eq!(grammars[1]["languages"], json!(["g2"]));
    let failed = ready["failedGrammars"].as_array().expect("failedGrammars");
    assert_eq!(failed.len(), 1, "{ready}");
    assert_eq!(failed[0]["path"], corrupt_pack.to_string_lossy().as_ref());
    assert_eq!(failed[0]["languages"], json!(["bad"]));
    assert_eq!(failed[0]["code"], "grammar_load_failed");
    assert!(failed[0]["message"].as_str().is_some_and(|m| !m.is_empty()));

    let p1 = server.ask(json!({"id": "p1", "op": "parse", "word": "a", "language": "g1"}));
    assert_eq!(p1["type"], "result", "{p1}");
    let p2 = server.ask(json!({"id": "p2", "op": "parse", "word": "kati", "language": "g2"}));
    assert_eq!(p2["type"], "result", "{p2}");

    assert_eq!(
        server.ask(json!({"id": "bye", "op": "shutdown"})),
        json!({"id": "bye", "type": "bye"})
    );
    assert!(server.finish().success());
}

#[test]
fn multi_grammar_all_failed_stays_fatal() {
    let (server, fatal) = start_with_args(&[
        "--grammar".into(),
        "bad1=missing-one.xml".into(),
        "--grammar".into(),
        "bad2=missing-two.xml".into(),
    ]);
    assert_eq!(fatal["type"], "fatal", "{fatal}");
    assert_eq!(fatal["code"], "grammar_load_failed", "{fatal}");
    let msg = fatal["message"].as_str().expect("fatal message");
    assert!(msg.contains("missing-one.xml"), "{msg}");
    assert!(msg.contains("missing-two.xml"), "{msg}");
    assert_eq!(server.finish().code(), Some(1));
}
