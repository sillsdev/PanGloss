//! `pangloss screen`: yes, no and undecided rows, the summary counts, a refused grammar, shape.invalid `no` rows, and the `--morphemes sets` refusal with its error document (docs/formats/screen.md).

use std::path::Path;
use std::process::{Command, Output};

use serde_json::Value;

const BIN: &str = env!("CARGO_BIN_EXE_pangloss");

/// One root `kat` over the letters a, t, k.
const GRAMMAR: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>ScreenCliTest</Name>
    <PartsOfSpeech><PartOfSpeech id="n"><Name>Noun</Name></PartOfSpeech></PartsOfSpeech>
    <PhonologicalFeatureSystem>
      <SymbolicFeature id="seg6"><Name>SegId</Name>
        <Symbols><Symbol id="idA">a</Symbol><Symbol id="idT">t</Symbol><Symbol id="idK">k</Symbol></Symbols>
      </SymbolicFeature>
    </PhonologicalFeatureSystem>
    <CharacterDefinitionTable id="table1">
      <Name>Orthography</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="seg1"><Representations><Representation>a</Representation></Representations>
          <FeatureValue feature="seg6" symbolValues="idA" /></SegmentDefinition>
        <SegmentDefinition id="segT"><Representations><Representation>t</Representation></Representations>
          <FeatureValue feature="seg6" symbolValues="idT" /></SegmentDefinition>
        <SegmentDefinition id="segK"><Representations><Representation>k</Representation></Representations>
          <FeatureValue feature="seg6" symbolValues="idK" /></SegmentDefinition>
      </SegmentDefinitions>
      <BoundaryDefinitions>
        <BoundaryDefinition id="bdry1"><Representations><Representation>+</Representation></Representations></BoundaryDefinition>
      </BoundaryDefinitions>
    </CharacterDefinitionTable>
    <NaturalClasses></NaturalClasses>
    <Strata>
      <Stratum characterDefinitionTable="table1">
        <Name>main</Name>
        <LexicalEntries>
          <LexicalEntry id="le1" partOfSpeech="n">
            <Allomorphs><Allomorph id="le1-1"><PhoneticShape>kat</PhoneticShape></Allomorph></Allomorphs>
            <Gloss>kat</Gloss>
          </LexicalEntry>
        </LexicalEntries>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>
"#;

/// The same grammar with a second character table, which the cascade names as a construct it does not model.
fn refused_grammar() -> String {
    GRAMMAR.replace(
        "<NaturalClasses>",
        r#"<CharacterDefinitionTable id="table2"><Name>Other</Name><SegmentDefinitions></SegmentDefinitions></CharacterDefinitionTable><NaturalClasses>"#,
    )
}

fn run(dir: &Path, grammar: &str, words: &str, extra: &[&str]) -> Output {
    std::fs::write(dir.join("grammar.xml"), grammar).unwrap();
    std::fs::write(dir.join("words.tsv"), words).unwrap();
    Command::new(BIN)
        .arg("screen")
        .arg(dir.join("grammar.xml"))
        .arg(dir.join("words.tsv"))
        .arg("--out")
        .arg(dir.join("rows.jsonl"))
        .arg("--summary-out")
        .arg(dir.join("summary.json"))
        .args(extra)
        .output()
        .expect("run pangloss screen")
}

fn rows(dir: &Path) -> Vec<Value> {
    std::fs::read_to_string(dir.join("rows.jsonl"))
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

fn summary(dir: &Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(dir.join("summary.json")).unwrap()).unwrap()
}

#[test]
fn rows_and_summary_count_yes_no_and_the_input_line() {
    let dir = tempfile::tempdir().unwrap();
    let o = run(dir.path(), GRAMMAR, "kat\t5\n\ntak\t2\nkax\t1\nkat\n", &[]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert!(o.stderr.is_empty(), "no diagnostics on stderr");
    let rows = rows(dir.path());
    let got: Vec<(u64, &str, &str)> = rows
        .iter()
        .map(|r| {
            (
                r["index"].as_u64().unwrap(),
                r["wordform"].as_str().unwrap(),
                r["outcome"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        got,
        vec![
            (0, "kat", "yes"),
            (2, "tak", "no"),
            (3, "kax", "no"),
            (4, "kat", "yes")
        ]
    );
    let reasons: Vec<Option<&str>> = rows.iter().map(|r| r["reason"].as_str()).collect();
    assert_eq!(reasons, vec![None, None, Some("shape.invalid"), None]);
    assert!(rows[0].get("unsegmentableAt").is_none());
    assert!(rows[1].get("unsegmentableAt").is_none());
    assert_eq!(
        rows[2]["unsegmentableAt"],
        serde_json::json!({"charIndex": 2, "offset": 2})
    );
    assert!(rows[3].get("unsegmentableAt").is_none());
    let s = summary(dir.path());
    assert_eq!(s["schema"], "pangloss.screen");
    assert_eq!(s["schemaVersion"], 2);
    assert_eq!(
        s["counts"],
        serde_json::json!({"yes": 2, "no": 2, "undecided": 0})
    );
    assert_eq!(s["tokenCounts"]["yes"], 6);
    assert_eq!(s["tokenCounts"]["no"], 3);
    assert_eq!(s["noByReason"], serde_json::json!({"shape.invalid": 1}));
    assert_eq!(
        s["noTokensByReason"],
        serde_json::json!({"shape.invalid": 1})
    );
    assert_eq!(s["wordforms"]["distinct"], 3);
    assert_eq!(s["wordforms"]["blankLinesSkipped"], 1);
    assert_eq!(s["build"]["status"], "built");
    assert!(s["grammar"]["fingerprint"]
        .as_str()
        .unwrap()
        .starts_with("sha256:"));
    assert!(s["fstBuildId"].as_str().is_some());
    assert!(s["budgets"]["screen"]["maxBytes"].as_u64().unwrap() > 0);
}

#[test]
fn a_refused_grammar_answers_undecided_for_every_wordform_never_no() {
    let dir = tempfile::tempdir().unwrap();
    let o = run(dir.path(), &refused_grammar(), "kat\t4\ntak\t1\n", &[]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let rows = rows(dir.path());
    assert_eq!(rows.len(), 2);
    for r in &rows {
        assert_eq!(r["outcome"], "undecided");
        assert_eq!(r["reason"], "construct.several-character-tables");
    }
    let s = summary(dir.path());
    assert_eq!(s["counts"]["undecided"], 2);
    assert_eq!(s["counts"]["no"], 0);
    assert_eq!(
        s["undecidedByReason"]["construct.several-character-tables"],
        2
    );
    assert_eq!(
        s["undecidedTokensByReason"]["construct.several-character-tables"],
        5
    );
    assert_eq!(s["build"]["status"], "refused");
}

/// The invented compound grammar of `pg-parse`'s #905 tests with `attrs` on its compound rule.
fn before_compounding_grammar(attrs: &str) -> String {
    include_str!("../../pg-parse/tests/data/compound-affixed-nonhead/grammar.xml").replace(
        r#"<CompoundingRule id="cr1""#,
        &format!(r#"<CompoundingRule id="cr1" {attrs}"#),
    )
}

#[test]
fn edge_only_before_compounding_screens_cleanly_while_interior_affix_stays_refused() {
    // Edge-only before-compounding grammars are screened through the factored non-head block (#1658).
    for (attrs, expected_compound) in [
        (r#"inflectBeforeCompounding="true""#, "yes"),
        // No derivational rules exist in this fixture, so deriveBeforeCompounding alone rejects mkal-mtum.
        (r#"deriveBeforeCompounding="true""#, "no"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let o = run(
            dir.path(),
            &before_compounding_grammar(attrs),
            "mkal-mtum\t2\nmtum\t1\nzzzz\t1\n",
            &[],
        );
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        let rows = rows(dir.path());
        assert_eq!(rows.len(), 3, "{attrs}");
        assert_eq!(
            rows[0]["outcome"], expected_compound,
            "{attrs}: {:?}",
            rows[0]
        );
        assert_eq!(rows[1]["outcome"], "yes", "{attrs}: {:?}", rows[1]);
        assert_eq!(rows[2]["outcome"], "no", "{attrs}: {:?}", rows[2]);
    }
    // An interior affix rule in an allowed non-head position stays honestly refused.
    let infix = r#"<MorphologicalRule id="rInfix" requiredPartsOfSpeech="posN"><Name>rInfix</Name><MorphologicalSubrules><MorphologicalSubrule id="s_rInfix"><MorphologicalInput><PhoneticSequence id="st_a"><SimpleContext naturalClass="ncAny" /></PhoneticSequence><PhoneticSequence id="st_b"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput><MorphologicalOutput><CopyFromInput index="st_a" /><InsertSegments><PhoneticShape>m</PhoneticShape></InsertSegments><CopyFromInput index="st_b" /></MorphologicalOutput></MorphologicalSubrule></MorphologicalSubrules><MorphemeId>INF</MorphemeId></MorphologicalRule>"#;
    let refused_xml = before_compounding_grammar(r#"inflectBeforeCompounding="true""#)
        .replace(
            "</MorphologicalRuleDefinitions>",
            &format!("{infix}</MorphologicalRuleDefinitions>"),
        )
        .replace(
            r#"<Slot morphologicalRules="rcA rcB"><Name>NC.cmp</Name></Slot>"#,
            r#"<Slot morphologicalRules="rcA rcB rInfix"><Name>NC.cmp</Name></Slot>"#,
        );
    let dir = tempfile::tempdir().unwrap();
    let o = run(dir.path(), &refused_xml, "mkal-mtum\t2\nmtum\t1\n", &[]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let rows = rows(dir.path());
    assert_eq!(rows.len(), 2);
    for r in &rows {
        assert_eq!(r["outcome"], "undecided");
        assert_eq!(
            r["reason"],
            "construct.before-compounding-compound-rule-option"
        );
    }
    let s = summary(dir.path());
    assert_eq!(s["counts"]["no"], 0);
    let detail = s["build"]["detail"].as_str().unwrap();
    assert!(
        detail.contains("inflectBeforeCompounding") && detail.contains("rInfix"),
        "the refusal names the option and interior rule: {s}"
    );
}

#[test]
fn morphemes_sets_is_refused_as_not_implemented_and_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let o = run(dir.path(), GRAMMAR, "kat\n", &["--morphemes", "sets"]);
    assert_eq!(o.status.code(), Some(1));
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(
        err.contains("not_implemented") && err.contains("--morphemes sets"),
        "{err}"
    );
    assert!(!dir.path().join("rows.jsonl").exists());
    let doc = summary(dir.path());
    assert_eq!(doc["schema"], "pangloss.error");
    assert_eq!(doc["code"], "not_implemented");
    assert_eq!(doc["command"], "screen");
}

#[test]
fn a_bad_count_is_a_bad_request_naming_its_line_and_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let o = run(dir.path(), GRAMMAR, "kat\t1\ntak\tmany\n", &[]);
    assert_eq!(o.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&o.stderr).contains("line 2"));
    assert!(!dir.path().join("rows.jsonl").exists());
    let doc = summary(dir.path());
    assert_eq!(doc["code"], "bad_request");
    assert!(doc["message"].as_str().unwrap().contains("line 2"));
}

#[test]
fn json_prints_the_error_document_on_stdout() {
    let dir = tempfile::tempdir().unwrap();
    let o = run(
        dir.path(),
        GRAMMAR,
        "kat\n",
        &["--morphemes", "sets", "--json"],
    );
    assert_eq!(o.status.code(), Some(1));
    let doc: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(doc["schema"], "pangloss.error");
    assert_eq!(doc["code"], "not_implemented");
}

#[test]
fn a_usage_error_before_the_output_paths_are_known_is_a_document_on_stdout_under_json() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("grammar.xml"), GRAMMAR).unwrap();
    std::fs::write(dir.path().join("words.tsv"), "kat\n").unwrap();
    let o = Command::new(BIN)
        .arg("screen")
        .arg(dir.path().join("grammar.xml"))
        .arg(dir.path().join("words.tsv"))
        .arg("--json")
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(2));
    let doc: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(doc["schema"], "pangloss.error");
    assert_eq!(doc["code"], "usage");
    assert!(doc["message"].as_str().unwrap().contains("--summary-out"));
    assert!(!dir.path().join("rows.jsonl").exists());
}

#[test]
fn guess_roots_does_not_change_the_screen() {
    let dir = tempfile::tempdir().unwrap();
    let o = run(dir.path(), GRAMMAR, "kat\ntak\n", &[]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let s = summary(dir.path());
    assert_eq!(s["build"]["status"], "built");
    assert_eq!(s["counts"]["yes"], 1);
    assert_eq!(s["counts"]["no"], 1);
    assert!(s.get("guessRoots").is_none());
    // the CLI screen build keeps the cascade's own 4 GiB ceiling, not a per-word memory cap
    assert_eq!(s["budgets"]["build"]["bytes"], 4_294_967_296u64);
}

/// A word list the screen cannot finish within a test: `lines` copies of a word the grammar accepts.
#[cfg(target_os = "linux")]
fn long_list(lines: usize) -> String {
    "kat\t1\n".repeat(lines)
}

/// The stopped summary's invariants: both files exist, the count of rows written equals `wordforms.done`, and no unscreened word is a row.
#[cfg(target_os = "linux")]
fn assert_stopped_shape(
    dir: &Path,
    reason: &str,
    input_rows: usize,
    written_rows: &[Value],
) -> Value {
    assert!(dir.join("rows.jsonl").exists(), "rows file missing");
    let summary = summary(dir);
    assert_eq!(summary["stopReason"], reason, "{summary}");
    let written = written_rows.len() as u64;
    assert_eq!(summary["wordforms"]["done"], written, "{summary}");
    assert_eq!(summary["wordforms"]["rows"], input_rows);
    let counts = &summary["counts"];
    let total = counts["yes"].as_u64().unwrap()
        + counts["no"].as_u64().unwrap()
        + counts["undecided"].as_u64().unwrap();
    assert_eq!(total, written, "counts cover the rows written only");
    summary
}

#[cfg(target_os = "linux")]
fn proc_status_field(pid: u32, field: &str) -> Option<String> {
    let text = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    text.lines()
        .find_map(|l| l.strip_prefix(field)?.strip_prefix(':'))
        .map(|v| v.trim().to_string())
}

#[cfg(target_os = "linux")]
fn thread_count(pid: u32) -> usize {
    proc_status_field(pid, "Threads")
        .and_then(|n| n.parse().ok())
        .unwrap_or(0)
}

/// True when `sig_num` is set in the signal mask `/proc/<pid>/status` reports under `field`.
#[cfg(target_os = "linux")]
fn has_signal(pid: u32, field: &str, sig_num: u32) -> bool {
    let mask = proc_status_field(pid, field).expect("a signal mask in /proc status");
    u64::from_str_radix(&mask, 16).unwrap() & (1 << (sig_num - 1)) != 0
}

/// True when SIGTERM is set in the signal mask `/proc/<pid>/status` reports under `field`.
#[cfg(target_os = "linux")]
fn has_sigterm(pid: u32, field: &str) -> bool {
    has_signal(pid, field, 15)
}

/// Sends `signal` and waits until the process took it off its pending set, so the handler has run.
#[cfg(target_os = "linux")]
fn send_signal_and_wait_until_taken(pid: u32, signal: &str, sig_num: u32) {
    let sent = Command::new("kill")
        .args([signal, &pid.to_string()])
        .status()
        .unwrap();
    assert!(sent.success());
    let started = std::time::Instant::now();
    while has_signal(pid, "SigPnd", sig_num) || has_signal(pid, "ShdPnd", sig_num) {
        assert!(started.elapsed().as_secs() < 120, "{signal} stayed pending");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

/// Sends SIGTERM and waits until the process took it off its pending set, so a later one cannot coalesce with it.
#[cfg(target_os = "linux")]
fn send_sigterm_and_wait_until_taken(pid: u32) {
    send_signal_and_wait_until_taken(pid, "-TERM", 15);
}

#[cfg(target_os = "linux")]
fn sigterm_mid_run(threads: &str, signal: &str, sig_num: u32) {
    let dir = tempfile::tempdir().unwrap();
    // Output exceeds the FIFO pipe buffer plus BufWriter, so an undrained reader blocks the child mid-run.
    let lines = if threads == "1" { 200_000 } else { 1_000_000 };
    std::fs::write(dir.path().join("grammar.xml"), GRAMMAR).unwrap();
    std::fs::write(dir.path().join("words.tsv"), long_list(lines)).unwrap();
    let fifo = dir.path().join("rows.jsonl");
    assert!(Command::new("mkfifo")
        .arg(&fifo)
        .status()
        .unwrap()
        .success());
    let mut child = Command::new(BIN)
        .arg("screen")
        .arg(dir.path().join("grammar.xml"))
        .arg(dir.path().join("words.tsv"))
        .arg("--out")
        .arg(&fifo)
        .arg("--summary-out")
        .arg(dir.path().join("summary.json"))
        .args(["--threads", threads])
        .spawn()
        .expect("spawn pangloss screen");
    // Open the FIFO immediately so the child proceeds past build, but hold draining until after signalling.
    let (first_tx, first_rx) = std::sync::mpsc::channel();
    let (drain_tx, drain_rx) = std::sync::mpsc::channel();
    let fifo_reader = fifo.clone();
    let reader = std::thread::spawn(move || {
        use std::io::Read;
        let mut file = std::fs::File::open(&fifo_reader).expect("open rows FIFO");
        let mut buf = Vec::new();
        let mut first = [0u8; 1];
        let n = file
            .read(&mut first)
            .expect("read first byte from rows FIFO");
        if n > 0 {
            buf.push(first[0]);
        }
        let _ = first_tx.send(n > 0);
        let _ = drain_rx.recv();
        if n > 0 {
            file.read_to_end(&mut buf).expect("drain rows FIFO");
        }
        buf
    });
    let started = std::time::Instant::now();
    let wanted: usize = threads.parse::<usize>().unwrap() + 1;
    let mut saw_first_byte = false;
    loop {
        if let Ok(has_byte) = first_rx.try_recv() {
            assert!(
                has_byte,
                "screen closed the rows FIFO before writing any row"
            );
            saw_first_byte = true;
            break;
        }
        if threads != "1" && thread_count(child.id()) >= wanted {
            break;
        }
        if let Some(status) = child.try_wait().unwrap() {
            panic!("screen ended before the signal: {status}");
        }
        if started.elapsed().as_secs() >= 120 {
            let _ = child.kill();
            panic!("screen never reached the word loop");
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    send_signal_and_wait_until_taken(child.id(), signal, sig_num);
    // Drain only after the handler took the signal, so any blocked write observes the stop flag on the next row.
    let _ = drain_tx.send(());
    let signalled = std::time::Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if signalled.elapsed().as_secs() >= 20 {
            let _ = child.kill();
            panic!("the process did not exit promptly");
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    };
    let raw_rows = reader.join().expect("rows FIFO reader thread");
    let written_rows: Vec<Value> = String::from_utf8(raw_rows)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(status.code(), Some(0));
    let summary = assert_stopped_shape(dir.path(), "cancelled", lines, &written_rows);
    assert_eq!(summary["build"]["status"], "built");
    assert!(summary["wordforms"]["done"].as_u64().unwrap() < lines as u64);
    if saw_first_byte {
        assert!(
            !written_rows.is_empty(),
            "expected rows written before stop"
        );
    }
}

#[cfg(target_os = "linux")]
#[test]
fn sigterm_mid_run_stops_cleanly_with_a_summary_and_rows() {
    sigterm_mid_run("1", "-TERM", 15);
}

#[cfg(target_os = "linux")]
#[test]
fn sigint_mid_run_on_several_threads_stops_cleanly_too() {
    sigterm_mid_run("4", "-INT", 2);
}

#[test]
fn a_bad_deadline_is_a_usage_error() {
    let dir = tempfile::tempdir().unwrap();
    let out = run(dir.path(), GRAMMAR, "kat\n", &["--deadline-ms", "0"]);
    assert_eq!(out.status.code(), Some(2), "{out:?}");
}

#[test]
fn a_complete_run_has_no_stop_reason_and_done_equals_rows() {
    let dir = tempfile::tempdir().unwrap();
    let out = run(
        dir.path(),
        GRAMMAR,
        "kat\t5\ntak\nkat\n",
        &["--deadline-ms", "600000"],
    );
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let summary = summary(dir.path());
    assert!(summary.get("stopReason").is_none(), "{summary}");
    assert_eq!(summary["wordforms"]["done"], summary["wordforms"]["rows"]);
}

/// The never-written FIFO word list holds the child in a read, where nothing polls the stop flag.
#[cfg(target_os = "linux")]
#[test]
fn a_second_sigterm_in_a_row_ends_the_process_by_the_signal() {
    use std::os::unix::process::ExitStatusExt;
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("grammar.xml"), GRAMMAR).unwrap();
    let words = dir.path().join("words.tsv");
    assert!(Command::new("mkfifo")
        .arg(&words)
        .status()
        .unwrap()
        .success());
    let mut child = Command::new(BIN)
        .arg("screen")
        .arg(dir.path().join("grammar.xml"))
        .arg(&words)
        .arg("--out")
        .arg(dir.path().join("rows.jsonl"))
        .arg("--summary-out")
        .arg(dir.path().join("summary.json"))
        .spawn()
        .expect("spawn pangloss screen");
    // The open returns once the child opened the FIFO to read; on a thread, so an early exit cannot hang the test.
    let (opened, writer) = std::sync::mpsc::channel();
    std::thread::spawn(move || opened.send(std::fs::OpenOptions::new().write(true).open(words)));
    let started = std::time::Instant::now();
    let _writer = loop {
        if let Ok(file) = writer.recv_timeout(std::time::Duration::from_millis(20)) {
            break file.expect("open the word list FIFO");
        }
        assert!(
            child.try_wait().unwrap().is_none(),
            "screen ended before it opened the word list"
        );
        if started.elapsed().as_secs() >= 120 {
            let _ = child.kill();
            panic!("screen never opened the word list");
        }
    };
    let pid = child.id();
    assert!(has_sigterm(pid, "SigCgt"), "no SIGTERM handler installed");
    send_sigterm_and_wait_until_taken(pid);
    assert!(
        child.try_wait().unwrap().is_none(),
        "the first SIGTERM must only ask for a stop"
    );
    send_sigterm_and_wait_until_taken(pid);
    let signalled = std::time::Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if signalled.elapsed().as_secs() >= 20 {
            let _ = child.kill();
            panic!("the second SIGTERM did not end the process");
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    };
    assert_eq!(
        status.signal(),
        Some(15),
        "the second SIGTERM must kill by signal"
    );
}

/// Three suffix templates of three slots: the stage turns `task` from yes to no.
const STAGE_GRAMMAR: &str =
    include_str!("../../pg-service/tests/data/screen-template-stage-grammar.xml");

fn outcomes(dir: &Path) -> Vec<String> {
    rows(dir)
        .iter()
        .map(|r| r["outcome"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn the_template_stage_is_off_unless_asked_and_off_equals_absent_byte_for_byte() {
    let words = "taks\t1\ntask\t1\nta\t1\n";
    let absent = tempfile::tempdir().unwrap();
    assert!(run(absent.path(), STAGE_GRAMMAR, words, &[])
        .status
        .success());
    let off = tempfile::tempdir().unwrap();
    assert!(run(
        off.path(),
        STAGE_GRAMMAR,
        words,
        &["--template-stage", "off"]
    )
    .status
    .success());
    assert_eq!(
        std::fs::read(absent.path().join("rows.jsonl")).unwrap(),
        std::fs::read(off.path().join("rows.jsonl")).unwrap()
    );
    assert_eq!(outcomes(absent.path()), ["yes", "yes", "yes"]);
    let build = &summary(absent.path())["build"];
    assert_eq!(build["status"], "built");
    assert!(build.get("templateStage").is_none(), "{build}");
    assert!(summary(off.path())["build"].get("templateStage").is_none());
}

#[test]
fn template_stage_on_turns_the_false_yes_to_no_and_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let out = run(
        dir.path(),
        STAGE_GRAMMAR,
        "taks\t1\ntask\t1\nta\t1\n",
        &["--template-stage=on"],
    );
    assert!(out.status.success(), "{out:?}");
    assert_eq!(outcomes(dir.path()), ["yes", "no", "yes"]);
    assert_eq!(summary(dir.path())["build"]["templateStage"], "built");
}

#[test]
fn template_stage_refuses_any_other_value_as_a_usage_error() {
    let dir = tempfile::tempdir().unwrap();
    let out = run(
        dir.path(),
        STAGE_GRAMMAR,
        "ta\n",
        &["--template-stage", "auto"],
    );
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("--template-stage expects one of on|off"),
        "{out:?}"
    );
}

fn pgcl_entries(cache_dir: &Path) -> Vec<std::path::PathBuf> {
    let mut entries: Vec<std::path::PathBuf> = std::fs::read_dir(cache_dir)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|ext| ext == "pgcl"))
        .collect();
    entries.sort();
    entries
}

fn pgsr_entries(cache_dir: &Path) -> Vec<std::path::PathBuf> {
    let mut entries: Vec<std::path::PathBuf> = std::fs::read_dir(cache_dir)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|ext| ext == "pgsr"))
        .collect();
    entries.sort();
    entries
}

#[test]
fn omitting_cache_dir_writes_nothing_to_ambient_cache_locations() {
    let dir = tempfile::tempdir().unwrap();
    let ambient = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("grammar.xml"), GRAMMAR).unwrap();
    std::fs::write(dir.path().join("words.tsv"), "kat\t1\ntak\t1\n").unwrap();
    let out = Command::new(BIN)
        .arg("screen")
        .arg(dir.path().join("grammar.xml"))
        .arg(dir.path().join("words.tsv"))
        .arg("--out")
        .arg(dir.path().join("rows.jsonl"))
        .arg("--summary-out")
        .arg(dir.path().join("summary.json"))
        .env("XDG_CACHE_HOME", ambient.path())
        .env("HOME", ambient.path())
        .env("LOCALAPPDATA", ambient.path())
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(std::fs::read_dir(ambient.path()).unwrap().count(), 0);
    assert!(pgcl_entries(dir.path()).is_empty());
}

#[test]
fn cache_dir_populates_reuses_and_keeps_rows_byte_identical() {
    let cold_dir = tempfile::tempdir().unwrap();
    let warm_dir = tempfile::tempdir().unwrap();
    let baseline_dir = tempfile::tempdir().unwrap();
    let cache_root = tempfile::tempdir().unwrap();
    let nested_cache = cache_root.path().join("nested").join("cascade");
    let cache_arg = nested_cache.to_string_lossy().into_owned();
    let words = "taks\t2\ntask\t1\nta\t3\nzzz\t1\n";

    let baseline = run(baseline_dir.path(), STAGE_GRAMMAR, words, &[]);
    assert!(baseline.status.success());

    let cold = run(
        cold_dir.path(),
        STAGE_GRAMMAR,
        words,
        &["--cache-dir", &cache_arg],
    );
    assert!(
        cold.status.success(),
        "{}",
        String::from_utf8_lossy(&cold.stderr)
    );
    assert!(cold.stderr.is_empty());
    let entries = pgcl_entries(&nested_cache);
    assert_eq!(entries.len(), 1, "cold run writes one .pgcl entry");
    assert!(std::fs::read(&entries[0]).unwrap().starts_with(b"PGCL"));

    let warm = run(
        warm_dir.path(),
        STAGE_GRAMMAR,
        words,
        &[&format!("--cache-dir={cache_arg}")],
    );
    assert!(
        warm.status.success(),
        "{}",
        String::from_utf8_lossy(&warm.stderr)
    );
    assert!(warm.stderr.is_empty());
    assert_eq!(pgcl_entries(&nested_cache), entries);

    let baseline_rows = std::fs::read(baseline_dir.path().join("rows.jsonl")).unwrap();
    let cold_rows = std::fs::read(cold_dir.path().join("rows.jsonl")).unwrap();
    let warm_rows = std::fs::read(warm_dir.path().join("rows.jsonl")).unwrap();
    assert_eq!(cold_rows, baseline_rows);
    assert_eq!(warm_rows, cold_rows);

    let cold_s = summary(cold_dir.path());
    let warm_s = summary(warm_dir.path());
    assert_eq!(warm_s["counts"], cold_s["counts"]);
    assert_eq!(warm_s["tokenCounts"], cold_s["tokenCounts"]);
    assert_eq!(warm_s["screen"], cold_s["screen"]);

    // `--template-stage=on` reuses plain layers and stores a distinct staged entry.
    let staged_cold = tempfile::tempdir().unwrap();
    let staged_warm = tempfile::tempdir().unwrap();
    let sc = run(
        staged_cold.path(),
        STAGE_GRAMMAR,
        words,
        &["--template-stage=on", "--cache-dir", &cache_arg],
    );
    assert!(
        sc.status.success(),
        "{}",
        String::from_utf8_lossy(&sc.stderr)
    );
    assert_eq!(pgcl_entries(&nested_cache).len(), 2);
    let sw = run(
        staged_warm.path(),
        STAGE_GRAMMAR,
        words,
        &["--template-stage=on", "--cache-dir", &cache_arg],
    );
    assert!(
        sw.status.success(),
        "{}",
        String::from_utf8_lossy(&sw.stderr)
    );
    assert_eq!(
        std::fs::read(staged_warm.path().join("rows.jsonl")).unwrap(),
        std::fs::read(staged_cold.path().join("rows.jsonl")).unwrap()
    );
}

#[test]
fn cache_dir_works_with_query_and_produces_byte_identical_rows() {
    let cold_dir = tempfile::tempdir().unwrap();
    let warm_dir = tempfile::tempdir().unwrap();
    let cache_dir = tempfile::tempdir().unwrap();
    let cache_arg = cache_dir.path().to_string_lossy().into_owned();
    let queries = r#"{"schema":"pangloss.screen-queries","schemaVersion":1,"queries":[{"name":"r","objects":[{"kind":"root","id":"le1"}]},{"name":"m","objects":[{"kind":"affix","id":"mr0"}]}]}"#;
    std::fs::write(cold_dir.path().join("q.json"), queries).unwrap();
    std::fs::write(warm_dir.path().join("q.json"), queries).unwrap();
    let words = "ta\ntak\ntaks\ntaksm\n";

    let q_cold = cold_dir
        .path()
        .join("q.json")
        .to_string_lossy()
        .into_owned();
    let q_warm = warm_dir
        .path()
        .join("q.json")
        .to_string_lossy()
        .into_owned();
    let cold = run(
        cold_dir.path(),
        STAGE_GRAMMAR,
        words,
        &["--query", &q_cold, "--cache-dir", &cache_arg],
    );
    assert!(
        cold.status.success(),
        "{}",
        String::from_utf8_lossy(&cold.stderr)
    );
    let warm = run(
        warm_dir.path(),
        STAGE_GRAMMAR,
        words,
        &["--query", &q_warm, "--cache-dir", &cache_arg],
    );
    assert!(
        warm.status.success(),
        "{}",
        String::from_utf8_lossy(&warm.stderr)
    );
    assert_eq!(
        std::fs::read(warm_dir.path().join("rows.jsonl")).unwrap(),
        std::fs::read(cold_dir.path().join("rows.jsonl")).unwrap()
    );
    assert_eq!(
        summary(warm_dir.path())["queries"]["r"]["counts"],
        summary(cold_dir.path())["queries"]["r"]["counts"]
    );
}

#[test]
fn cache_dir_invalidates_when_grammar_bytes_change() {
    let dir1 = tempfile::tempdir().unwrap();
    let dir2 = tempfile::tempdir().unwrap();
    let cache_dir = tempfile::tempdir().unwrap();
    let cache_arg = cache_dir.path().to_string_lossy().into_owned();

    let o1 = run(
        dir1.path(),
        GRAMMAR,
        "kat\ntak\n",
        &["--cache-dir", &cache_arg],
    );
    assert!(o1.status.success());
    assert_eq!(pgcl_entries(cache_dir.path()).len(), 1);
    assert_eq!(outcomes(dir1.path()), ["yes", "no"]);

    let changed = GRAMMAR.replace(
        "<PhoneticShape>kat</PhoneticShape>",
        "<PhoneticShape>tak</PhoneticShape>",
    );
    let o2 = run(
        dir2.path(),
        &changed,
        "kat\ntak\n",
        &["--cache-dir", &cache_arg],
    );
    assert!(o2.status.success());
    assert_eq!(pgcl_entries(cache_dir.path()).len(), 2);
    assert_eq!(outcomes(dir2.path()), ["no", "yes"]);
}

#[test]
fn corrupt_truncated_bad_magic_and_bad_version_cache_files_fall_back_and_overwrite() {
    let dir = tempfile::tempdir().unwrap();
    let cache_dir = tempfile::tempdir().unwrap();
    let cache_arg = cache_dir.path().to_string_lossy().into_owned();
    let rebuild_warning = "warning: --cache-dir: a damaged or outdated cache entry was rebuilt\n";

    let corrupt_variants = |valid_bytes: &[u8]| {
        let mut bad_magic = valid_bytes.to_vec();
        bad_magic[0..4].copy_from_slice(b"NOPE");
        let mut bad_version = valid_bytes.to_vec();
        bad_version[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
        let truncated = valid_bytes[..valid_bytes.len() / 2].to_vec();
        // One flipped bit that still decodes: it changed verdicts before entries carried a checksum.
        let mut flipped = valid_bytes.to_vec();
        flipped[17] ^= 1;
        [
            bad_magic,
            bad_version,
            truncated,
            b"garbage".to_vec(),
            flipped,
        ]
    };

    let cold = run(
        dir.path(),
        GRAMMAR,
        "kat\ntak\n",
        &["--cache-dir", &cache_arg],
    );
    assert!(cold.status.success());
    let expected_rows = std::fs::read(dir.path().join("rows.jsonl")).unwrap();
    let pgcl_entry = pgcl_entries(cache_dir.path()).pop().unwrap();
    let valid_pgcl = std::fs::read(&pgcl_entry).unwrap();
    let pgsr_entry = pgsr_entries(cache_dir.path()).pop().unwrap();
    let valid_pgsr = std::fs::read(&pgsr_entry).unwrap();

    // Warm .pgsr hit skips reading .pgcl, so a damaged .pgcl triggers no warning.
    std::fs::write(&pgcl_entry, b"garbage").unwrap();
    let warm = run(
        dir.path(),
        GRAMMAR,
        "kat\ntak\n",
        &["--cache-dir", &cache_arg],
    );
    assert!(
        warm.status.success(),
        "{}",
        String::from_utf8_lossy(&warm.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&warm.stderr), "");
    assert_eq!(
        std::fs::read(dir.path().join("rows.jsonl")).unwrap(),
        expected_rows
    );

    // Removing .pgsr forces .pgcl to be read and rebuilt on every corrupt variant.
    for corrupt in corrupt_variants(&valid_pgcl) {
        let _ = std::fs::remove_file(&pgsr_entry);
        std::fs::write(&pgcl_entry, &corrupt).unwrap();
        let o = run(
            dir.path(),
            GRAMMAR,
            "kat\ntak\n",
            &["--cache-dir", &cache_arg],
        );
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        assert_eq!(String::from_utf8_lossy(&o.stderr), rebuild_warning);
        assert_eq!(
            std::fs::read(dir.path().join("rows.jsonl")).unwrap(),
            expected_rows
        );
        assert_eq!(std::fs::read(&pgcl_entry).unwrap(), valid_pgcl);
    }

    // Corrupting .pgsr with valid .pgcl present rebuilds .pgsr and emits the warning.
    for corrupt in corrupt_variants(&valid_pgsr) {
        std::fs::write(&pgsr_entry, &corrupt).unwrap();
        let o = run(
            dir.path(),
            GRAMMAR,
            "kat\ntak\n",
            &["--cache-dir", &cache_arg],
        );
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        assert_eq!(String::from_utf8_lossy(&o.stderr), rebuild_warning);
        assert_eq!(
            std::fs::read(dir.path().join("rows.jsonl")).unwrap(),
            expected_rows
        );
        assert_eq!(std::fs::read(&pgsr_entry).unwrap(), valid_pgsr);
    }
}

#[test]
fn unwritable_cache_dir_reports_output_unwritable() {
    let dir = tempfile::tempdir().unwrap();
    let file_not_dir = dir.path().join("not-a-dir");
    std::fs::write(&file_not_dir, b"file").unwrap();
    let arg = file_not_dir.to_string_lossy().into_owned();
    let o = run(dir.path(), GRAMMAR, "kat\n", &["--cache-dir", &arg]);
    assert_eq!(o.status.code(), Some(1));
    assert_eq!(summary(dir.path())["code"], "output_unwritable");
}

#[test]
fn morphemes_sets_does_not_create_cache_dir_and_query_collision_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let cache_dir = dir.path().join("should-not-exist");
    let cache_arg = cache_dir.to_string_lossy().into_owned();
    let o = run(
        dir.path(),
        GRAMMAR,
        "kat\n",
        &["--morphemes", "sets", "--cache-dir", &cache_arg],
    );
    assert_eq!(o.status.code(), Some(1));
    assert!(!cache_dir.exists(), "refused run must not create cache dir");

    let q_path = dir.path().join("queries.json");
    std::fs::write(
        &q_path,
        r#"{"schema":"pangloss.screen-queries","schemaVersion":1,"queries":[{"name":"q","objects":[{"kind":"root","id":"le1"}]}]}"#,
    )
    .unwrap();
    let q_arg = q_path.to_string_lossy().into_owned();
    let collision = run(
        dir.path(),
        GRAMMAR,
        "kat\n",
        &["--query", &q_arg, "--cache-dir", &q_arg],
    );
    assert_eq!(collision.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&collision.stderr)
        .contains("--cache-dir cannot overwrite the --query path"));
}

#[test]
fn fwdata_cache_key_invalidates_when_sibling_ldml_is_added_edited_or_removed() {
    let project = tempfile::tempdir().unwrap();
    let cache_dir = tempfile::tempdir().unwrap();
    let fwdata_src = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../pg-service/tests/data/screen-no-guess.fwdata");
    let fwdata = project.path().join("project.fwdata");
    std::fs::copy(&fwdata_src, &fwdata).unwrap();
    let words = project.path().join("words.tsv");
    std::fs::write(&words, "da\nza\n").unwrap();

    let run_fw = |tag: &str| {
        let out = project.path().join(format!("{tag}.jsonl"));
        let sum = project.path().join(format!("{tag}.json"));
        let o = Command::new(BIN)
            .arg("screen")
            .arg(&fwdata)
            .arg(&words)
            .arg("--out")
            .arg(&out)
            .arg("--summary-out")
            .arg(&sum)
            .arg("--cache-dir")
            .arg(cache_dir.path())
            .output()
            .unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        let parsed_rows: Vec<Value> = std::fs::read_to_string(&out)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        let parsed_sum: Value =
            serde_json::from_str(&std::fs::read_to_string(&sum).unwrap()).unwrap();
        (parsed_rows, parsed_sum)
    };

    // 1. No WritingSystemStore yet: 1 entry written; summary fingerprint hashes only project.fwdata.
    let (rows_none, sum_none) = run_fw("none");
    assert_eq!(rows_none[0]["outcome"], "yes");
    assert_eq!(rows_none[1]["outcome"], "no");
    assert_eq!(rows_none[1]["reason"], "shape.invalid");
    assert_eq!(pgcl_entries(cache_dir.path()).len(), 1);
    let fp_none = sum_none["grammar"]["fingerprint"]
        .as_str()
        .unwrap()
        .to_string();

    // 2. Add `WritingSystemStore/fx.ldml`: must miss cache and write a second entry; summary fingerprint unchanged.
    let ws_store = project.path().join("WritingSystemStore");
    std::fs::create_dir_all(&ws_store).unwrap();
    let ldml = ws_store.join("fx.ldml");
    std::fs::write(
        &ldml,
        br#"<ldml><identity><language type="fx"/></identity><characters><exemplarCharacters>[a d t z]</exemplarCharacters></characters></ldml>"#,
    )
    .unwrap();
    let (rows_add, sum_add) = run_fw("added");
    assert_eq!(rows_add, rows_none);
    assert_eq!(pgcl_entries(cache_dir.path()).len(), 2);
    assert_eq!(sum_add["grammar"]["fingerprint"], fp_none);

    // 3. Edit `fx.ldml`: must miss cache again and write a third entry.
    std::fs::write(
        &ldml,
        br#"<ldml><identity><language type="fx"/></identity><characters><exemplarCharacters>[a d t]</exemplarCharacters></characters></ldml>"#,
    )
    .unwrap();
    let (rows_edit, _) = run_fw("edited");
    assert_eq!(rows_edit, rows_none);
    assert_eq!(pgcl_entries(cache_dir.path()).len(), 3);

    // 4. Remove `WritingSystemStore/fx.ldml`: reuses the first no-LDML entry (still 3 entries).
    std::fs::remove_file(&ldml).unwrap();
    let (rows_removed, _) = run_fw("removed");
    assert_eq!(rows_removed, rows_none);
    assert_eq!(pgcl_entries(cache_dir.path()).len(), 3);
}

#[test]
fn refuse_listed_stem_guesses_exits_2_when_guessing_is_off_and_0_when_on() {
    let dir = tempfile::tempdir().unwrap();
    let grammar = dir.path().join("grammar.xml");
    let words = dir.path().join("words.tsv");
    let summary_off = dir.path().join("summary-off.json");
    let summary_false = dir.path().join("summary-false.json");
    let summary_on = dir.path().join("summary-on.json");
    let out_on = dir.path().join("rows-on.jsonl");
    std::fs::write(&grammar, GRAMMAR).unwrap();
    std::fs::write(&words, "kat\t1\n").unwrap();

    let off = Command::new(BIN)
        .args([
            "screen",
            grammar.to_str().unwrap(),
            words.to_str().unwrap(),
            "--summary-out",
            summary_off.to_str().unwrap(),
            "--refuse-listed-stem-guesses",
        ])
        .output()
        .unwrap();
    assert_eq!(
        off.status.code(),
        Some(2),
        "{}",
        String::from_utf8_lossy(&off.stderr)
    );

    let explicit_false = Command::new(BIN)
        .args([
            "screen",
            grammar.to_str().unwrap(),
            words.to_str().unwrap(),
            "--summary-out",
            summary_false.to_str().unwrap(),
            "--guess=false",
            "--refuse-listed-stem-guesses",
        ])
        .output()
        .unwrap();
    assert_eq!(
        explicit_false.status.code(),
        Some(2),
        "{}",
        String::from_utf8_lossy(&explicit_false.stderr)
    );

    let on = Command::new(BIN)
        .args([
            "screen",
            grammar.to_str().unwrap(),
            words.to_str().unwrap(),
            "--summary-out",
            summary_on.to_str().unwrap(),
            "--out",
            out_on.to_str().unwrap(),
            "--guess",
            "--refuse-listed-stem-guesses",
        ])
        .output()
        .unwrap();
    assert!(
        on.status.success(),
        "{}",
        String::from_utf8_lossy(&on.stderr)
    );
    let row_text = std::fs::read_to_string(&out_on).unwrap();
    let row: Value = serde_json::from_str(row_text.lines().next().unwrap()).unwrap();
    assert_eq!(row["outcome"], "yes", "{row}");
}

#[test]
fn guess_flag_activates_the_guess_overlay_on_a_pattern_root_grammar() {
    let pattern_grammar =
        include_str!("../../pg-service/tests/data/screen-guess-pattern-grammar.xml");
    let words = "dad\t1\nga\t1\n";

    let off = tempfile::tempdir().unwrap();
    let o_off = run(off.path(), pattern_grammar, words, &[]);
    assert!(
        o_off.status.success(),
        "{}",
        String::from_utf8_lossy(&o_off.stderr)
    );
    assert_eq!(outcomes(off.path()), ["no", "yes"]);

    let on = tempfile::tempdir().unwrap();
    let o_on = run(
        on.path(),
        pattern_grammar,
        words,
        &["--guess", "--refuse-listed-stem-guesses"],
    );
    assert!(
        o_on.status.success(),
        "{}",
        String::from_utf8_lossy(&o_on.stderr)
    );
    assert_eq!(outcomes(on.path()), ["yes", "yes"]);
}

fn pgss_entries(cache_dir: &Path) -> Vec<std::path::PathBuf> {
    let mut entries: Vec<std::path::PathBuf> = std::fs::read_dir(cache_dir)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|ext| ext == "pgss"))
        .collect();
    entries.sort();
    entries
}

#[test]
fn screen_command_and_query_ignore_zero_reject_skip_record_and_record_plain_counts() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache");
    let cache_arg = cache.to_string_lossy().into_owned();

    // A plain screen run over 1000 accepted words writes a zero-reject stats record.
    let accepted = "kat\t1\n".repeat(1000);
    let first = run(dir.path(), GRAMMAR, &accepted, &["--cache-dir", &cache_arg]);
    assert!(
        first.status.success(),
        "{}",
        String::from_utf8_lossy(&first.stderr)
    );
    let pgss = pgss_entries(&cache);
    assert_eq!(pgss.len(), 1);
    let record: Value = serde_json::from_slice(&std::fs::read(&pgss[0]).unwrap()).unwrap();
    assert_eq!(
        record,
        serde_json::json!({"version": 1, "words_screened": 1000, "words_rejected": 0})
    );

    // Explicit `pangloss screen --query` ignores the skip record and answers normally.
    let qpath = dir.path().join("queries.json");
    std::fs::write(
        &qpath,
        r#"{"schema":"pangloss.screen-queries","schemaVersion":1,"queries":[{"name":"r","objects":[{"kind":"root","id":"le1"}]}]}"#,
    )
    .unwrap();
    let qrun = run(
        dir.path(),
        GRAMMAR,
        "kat\t1\ntak\t1\n",
        &[
            "--cache-dir",
            &cache_arg,
            "--query",
            qpath.to_str().unwrap(),
        ],
    );
    assert!(
        qrun.status.success(),
        "{}",
        String::from_utf8_lossy(&qrun.stderr)
    );
    let qsummary = summary(dir.path());
    assert_eq!(qsummary["build"]["status"], "built");
    assert_eq!(qsummary["queries"]["r"]["status"], "followed");
    assert_eq!(qsummary["queries"]["r"]["counts"]["maybe"], 1);
    assert_eq!(qsummary["queries"]["r"]["counts"]["no"], 1);
    let after_query: Value = serde_json::from_slice(&std::fs::read(&pgss[0]).unwrap()).unwrap();
    assert_eq!(after_query["words_rejected"], 0);

    // Plain screen runs ignore the skip record, reject tak, and clear the stale skip record.
    let explicit = run(
        dir.path(),
        GRAMMAR,
        "kat\t1\ntak\t1\n",
        &["--cache-dir", &cache_arg],
    );
    assert!(
        explicit.status.success(),
        "{}",
        String::from_utf8_lossy(&explicit.stderr)
    );
    assert_eq!(outcomes(dir.path()), ["yes", "no"]);
    let cleared: Value = serde_json::from_slice(&std::fs::read(&pgss[0]).unwrap()).unwrap();
    assert_eq!(cleared["words_rejected"], 1);
}
