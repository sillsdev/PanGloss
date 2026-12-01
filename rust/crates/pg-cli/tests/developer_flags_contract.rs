use std::process::Command;

const DEVELOPER_FLAGS: [&str; 1] = ["--allow-unproven"];
const REMOVED_FLAGS: [&str; 2] = ["--remove-size-limits", "--no-enforce-capability"];

fn pangloss(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_pangloss"))
        .args(args)
        .output()
        .expect("pangloss must start")
}

fn combined_output(output: &std::process::Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

#[cfg(not(feature = "developer-tools"))]
#[test]
fn production_help_omits_developer_only_flags() {
    let mut text = combined_output(&pangloss(&["--help"]));
    if cfg!(feature = "foma-tools") {
        text.push_str(&combined_output(&pangloss(&["make-report", "--help"])));
    }

    for flag in DEVELOPER_FLAGS {
        assert!(
            !text.contains(flag),
            "production help must omit developer-only flag {flag}: {text}"
        );
    }
    for flag in REMOVED_FLAGS {
        assert!(
            !text.contains(flag),
            "production help must omit removed flag {flag}: {text}"
        );
    }
}

#[cfg(not(feature = "developer-tools"))]
#[test]
fn production_commands_reject_developer_flags_as_unknown_options() {
    for flag in DEVELOPER_FLAGS.into_iter().chain(REMOVED_FLAGS) {
        for args in [
            vec!["parse", "missing.xml", "word", flag],
            vec![
                "batch",
                "missing.xml",
                "words.txt",
                "--out",
                "out.tsv",
                flag,
            ],
            #[cfg(feature = "foma-tools")]
            vec!["make-report", "missing.xml", "--out", "out.md", flag],
        ] {
            let output = pangloss(&args);
            let text = combined_output(&output);
            assert_eq!(output.status.code(), Some(2), "{args:?}: {text}");
            assert!(
                text.contains("unknown flag"),
                "{args:?} must reject {flag} before positional fallback: {text}"
            );
        }
    }
}

#[cfg(feature = "developer-tools")]
#[test]
fn developer_build_accepts_flags_without_building_a_grammar() {
    let args = [
        "make-report",
        "missing.xml",
        "--out",
        "out.md",
        "--allow-unproven",
    ];
    let output = pangloss(&args);
    let text = combined_output(&output);
    assert!(
        !text.contains("unknown flag"),
        "developer build must parse {:?} before grammar loading: {text}",
        args
    );
}

#[cfg(feature = "developer-tools")]
#[test]
fn developer_build_rejects_removed_flags_on_all_commands() {
    for flag in REMOVED_FLAGS {
        for args in [
            vec!["parse", "missing.xml", "word", flag],
            vec![
                "batch",
                "missing.xml",
                "words.txt",
                "--out",
                "out.tsv",
                flag,
            ],
            #[cfg(feature = "foma-tools")]
            vec!["make-report", "missing.xml", "--out", "out.md", flag],
        ] {
            let output = pangloss(&args);
            let text = combined_output(&output);
            assert_eq!(output.status.code(), Some(2), "{args:?}: {text}");
            assert!(
                text.contains("unknown flag"),
                "developer build must reject removed flag {:?} on every command: {text}",
                args
            );
        }
    }
}

#[cfg(feature = "developer-tools")]
#[test]
fn developer_help_mentions_only_the_remaining_developer_flag() {
    let output = pangloss(&["make-report", "--help"]);
    let text = combined_output(&output);

    for flag in DEVELOPER_FLAGS {
        assert!(
            text.contains(flag),
            "developer help must mention {flag}: {text}"
        );
    }
    for flag in REMOVED_FLAGS {
        assert!(
            !text.contains(flag),
            "developer help must omit removed flag {flag}: {text}"
        );
    }
}

#[cfg(not(feature = "foma-tools"))]
#[test]
fn default_help_omits_optional_commands_and_keeps_generic_health() {
    let output = pangloss(&["--help"]);
    let text = combined_output(&output);
    assert!(text.contains("  grammar-health  "));
    for command in [
        "fst-health",
        "coverage",
        "plan-diagram",
        "make-report",
        "recipe-optimize",
    ] {
        assert!(
            !text.contains(&format!("  {command}  ")),
            "disabled command advertised: {command}"
        );
    }
}
