use std::process::Command;

fn run(threads: &str, args: &[&std::ffi::OsStr]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_pangloss"))
        .arg("morpheme-stats")
        .args(["--threads", threads])
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn the_document_is_the_same_bytes_at_any_thread_count_and_counts_the_ambiguous_word() {
    let fixture = pg_conformance_fixtures::require_fixture(
        "edge-cases",
        "convergent-stemname-mpr-homophones",
    );
    let dir = crate::scratch_support::dir("morpheme-stats-cli");
    let (one, two) = (dir.join("one.txt"), dir.join("two.txt"));
    std::fs::write(&one, "bolu bolu boluit kelesu keli xyz\n").unwrap();
    std::fs::write(&two, "boluitma bolu\n").unwrap();
    let grammar = fixture.grammar_path();
    let args = [grammar.as_os_str(), one.as_os_str(), two.as_os_str()];
    let first = run("1", &args);
    assert!(
        first.status.success(),
        "{}",
        String::from_utf8_lossy(&first.stderr)
    );
    for threads in ["2", "5"] {
        assert_eq!(
            first.stdout,
            run(threads, &args).stdout,
            "{threads} threads"
        );
    }
    let doc: serde_json::Value = serde_json::from_slice(&first.stdout).unwrap();
    assert_eq!(doc["schema"], "pangloss.morpheme-stats");
    assert_eq!(doc["schemaVersion"], 2);
    assert_eq!(doc["texts"], 2);
    // bolu: two texts, so two types; xyz is the only unparsed word.
    assert_eq!(doc["totals"]["types"], 5 + 2);
    assert_eq!(doc["totals"]["unparsedTypes"], 1);
    let at = doc["roots"]
        .as_array()
        .unwrap()
        .iter()
        .position(|k| k == "eBoluA")
        .unwrap();
    let total = doc["rootTotals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row[0] == at)
        .unwrap();
    // Half of bolu in each text, half of boluit and two quarters of boluitma: 2 types.
    assert_eq!(total[1], 720_720 * 2);
}

#[test]
fn a_missing_text_or_grammar_is_a_usage_failure() {
    let out = Command::new(env!("CARGO_BIN_EXE_pangloss"))
        .args(["morpheme-stats", "grammar.xml"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn em_weighting_is_the_same_bytes_at_any_thread_count_and_keeps_every_type_whole() {
    let fixture = pg_conformance_fixtures::require_fixture(
        "edge-cases",
        "convergent-stemname-mpr-homophones",
    );
    let dir = crate::scratch_support::dir("morpheme-stats-cli-em");
    let text = dir.join("text.txt");
    std::fs::write(&text, "bolu bolu boluit kelesu keli boluitma xyz\n").unwrap();
    let grammar = fixture.grammar_path();
    let args = [
        std::ffi::OsStr::new("--weighting"),
        std::ffi::OsStr::new("em"),
        grammar.as_os_str(),
        text.as_os_str(),
    ];
    let first = run("1", &args);
    assert!(
        first.status.success(),
        "{}",
        String::from_utf8_lossy(&first.stderr)
    );
    assert!(String::from_utf8_lossy(&first.stderr).contains("em weighting ran"));
    assert_eq!(first.stdout, run("4", &args).stdout);
    let doc: serde_json::Value = serde_json::from_slice(&first.stdout).unwrap();
    assert_eq!(doc["schemaVersion"], 2);
    let mass: u64 = doc["rootTotals"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row[1].as_u64().unwrap())
        .sum();
    // Five parsed types, one unit each, wherever the readings split them.
    assert_eq!(mass, 5 * 720_720);
}

#[test]
fn a_bad_weighting_flag_is_a_usage_failure() {
    for args in [
        &["--weighting", "bogus"][..],
        &["--em-rounds", "3"][..],
        &["--weighting", "em", "--em-rounds", "0"][..],
        &["--weighting", "em", "--em-rounds", "101"][..],
        &["--weighting", "em", "--em-rounds", "many"][..],
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_pangloss"))
            .arg("morpheme-stats")
            .args(args)
            .args(["grammar.xml", "text.txt"])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2), "{args:?}");
    }
}
