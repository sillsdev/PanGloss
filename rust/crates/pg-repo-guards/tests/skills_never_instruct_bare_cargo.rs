//! No skill may instruct running a Cargo command `G-CARGO` in `.stile/manifest.toml` refuses.
//! Rationale for reading the manifest directly: docs/design/agent-doc-gates.md

use std::fs;
use std::path::{Path, PathBuf};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

fn parse_quoted_strings(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut chars = s.chars();
    while let Some(ch) = chars.next() {
        if ch == '"' || ch == '\'' {
            let quote = ch;
            let mut token = String::new();
            while let Some(c) = chars.next() {
                if quote == '"' && c == '\\' {
                    if let Some(esc) = chars.next() {
                        token.push(esc);
                    }
                } else if c == quote {
                    break;
                } else {
                    token.push(c);
                }
            }
            out.push(token);
        }
    }
    out
}

fn find_matching_bracket(text: &str, open: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut quote = None;
    let mut escaped = false;
    for (offset, &b) in text.as_bytes()[open..].iter().enumerate() {
        if let Some(q) = quote {
            if escaped {
                escaped = false;
            } else if q == b'"' && b == b'\\' {
                escaped = true;
            } else if b == q {
                quote = None;
            }
            continue;
        }
        match b {
            b'"' | b'\'' => quote = Some(b),
            b'[' => depth += 1,
            b']' => {
                depth -= 1;
                if depth == 0 {
                    return Some(open + offset + 1);
                }
            }
            _ => {}
        }
    }
    None
}

fn parse_refused_commands(manifest: &str) -> Vec<String> {
    let wrapped = format!("\n{manifest}");
    let section = wrapped
        .split("\n[[guard.rules]]")
        .skip(1)
        .map(|s| s.split_once("\n[[").map_or(s, |(head, _)| head))
        .find(|s| s.lines().any(|line| line.trim() == "id = \"G-CARGO\""))
        .expect("G-CARGO rule must exist in .stile/manifest.toml");
    let after_argv = section
        .split_once("argv_any")
        .expect("G-CARGO rule must declare argv_any")
        .1;
    let start = after_argv.find('[').expect("argv_any must start with '['");
    let end = find_matching_bracket(after_argv, start).expect("unterminated argv_any array");
    let array_src = &after_argv[start + 1..end - 1];
    let mut out = Vec::new();
    let mut cursor = 0;
    while let Some(rel_open) = array_src[cursor..].find('[') {
        let open = cursor + rel_open;
        let close = find_matching_bracket(array_src, open).expect("unterminated argv_any entry");
        let tokens = parse_quoted_strings(&array_src[open + 1..close - 1]);
        if tokens.len() >= 2 && tokens[0] == "cargo" {
            out.push(tokens[1..].join(" "));
        }
        cursor = close;
    }
    assert!(
        !out.is_empty(),
        "read no refused commands out of G-CARGO in .stile/manifest.toml — the manifest's \
         shape changed and this gate would now pass vacuously"
    );
    out.sort();
    out.dedup();
    out
}

/// The commands `G-CARGO` refuses, read from `.stile/manifest.toml` so the two cannot drift apart.
fn refused_subcommands() -> Vec<String> {
    let manifest = fs::read_to_string(repo_root().join(".stile/manifest.toml"))
        .expect(".stile/manifest.toml is the source of truth for G-CARGO");
    parse_refused_commands(&manifest)
}

fn skill_files() -> Vec<PathBuf> {
    let mut out = Vec::new();
    let skills = repo_root().join(".claude/skills");
    for entry in fs::read_dir(&skills).expect("skills directory").flatten() {
        let candidate = entry.path().join("SKILL.md");
        if candidate.is_file() {
            out.push(candidate);
        }
    }
    assert!(!out.is_empty(), "no SKILL.md files found under {skills:?}");
    out
}

/// A fenced line is an instruction to run something; prose that merely names `cargo test` is not.
fn offending_lines(text: &str, refused: &[String]) -> Vec<String> {
    let mut fenced = false;
    let mut hits = Vec::new();
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
            continue;
        }
        if !fenced {
            continue;
        }
        let t = line.trim();
        for sub in refused {
            if t.starts_with(&format!("cargo {sub}")) || t.contains(&format!("&& cargo {sub}")) {
                hits.push(t.to_string());
            }
        }
        // The other half of the same hazard: running a built binary outside the managed run slot.
        if t.contains("target/release/pangloss") || t.contains("target\\release\\pangloss") {
            hits.push(t.to_string());
        }
    }
    hits
}

#[test]
fn no_skill_instructs_a_command_the_hook_refuses() {
    let refused = refused_subcommands();
    let mut offenders = Vec::new();
    for path in skill_files() {
        let text = fs::read_to_string(&path).expect("read skill");
        for line in offending_lines(&text, &refused) {
            offenders.push(format!("{}: {line}", path.display()));
        }
    }
    assert!(
        offenders.is_empty(),
        "skill(s) instruct a command `G-CARGO` in `.stile/manifest.toml` refuses, or run a built \
         binary outside `pg.ps1 -Mode run`'s run slot. Use the managed entry point instead:\n  {}",
        offenders.join("\n  ")
    );
}

#[test]
fn the_gate_can_actually_see_an_offending_line() {
    let refused = vec!["test".to_string(), "nextest run".to_string()];
    assert_eq!(
        offending_lines("```\ncargo test -p pg-parse\n```", &refused).len(),
        1
    );
    assert_eq!(
        offending_lines("```\ncargo nextest run -p pg-parse\n```", &refused).len(),
        1
    );
    assert_eq!(
        offending_lines("```\ntarget/release/pangloss batch a b c\n```", &refused).len(),
        1
    );
    assert!(offending_lines("prose mentioning cargo test inline", &refused).is_empty());
    assert!(offending_lines("```\npg.ps1 -Mode test\n```", &refused).is_empty());
}

#[test]
fn parser_handles_key_order_and_multi_token_cargo_commands() {
    let manifest = r#"
schema = 1
[[guard.rules]]
match = { argv_any = [["cargo", "nextest", "run"], ["cargo", "test"]] }
id = "G-CARGO"
[[guard.rules]]
id = "G-OTHER"
match = { argv_any = [["cargo", "fmt"]] }
"#;
    assert_eq!(
        parse_refused_commands(manifest),
        vec!["nextest run".to_string(), "test".to_string()]
    );
    let real = refused_subcommands();
    assert!(real.contains(&"nextest run".to_string()), "got {real:?}");
}
