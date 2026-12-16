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
    assert_eq!(doc["schemaVersion"], 1);
    assert_eq!(doc["texts"], 2);
    // bolu: two texts, so two types; xyz is the only unparsed word.
    assert_eq!(doc["totals"]["types"], 5 + 2);
    assert_eq!(doc["totals"]["unparsedTokens"], 1);
    let root = doc["morphemes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["key"] == "eBoluA")
        .unwrap();
    // Half of bolu x3, half of boluit, and two quarters of boluitma: 2.5 tokens.
    assert_eq!(root["tokensSplit"], 720_720 * 5 / 2);
}

#[test]
fn a_missing_text_or_grammar_is_a_usage_failure() {
    let out = Command::new(env!("CARGO_BIN_EXE_pangloss"))
        .args(["morpheme-stats", "grammar.xml"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
}
