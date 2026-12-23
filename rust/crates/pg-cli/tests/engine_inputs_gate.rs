//! A file the engine id ignores must be `cfg(test)` only; not seen: a macro-made `mod`, file reads in a build script or proc macro, a path dependency under `tests/`.

use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

#[path = "../../pg-service/engine_inputs.rs"]
mod engine_inputs;

const CASES: &str = include_str!("../../../tools/fixtures/engine-test-file-cases.txt");

#[derive(Debug, PartialEq)]
enum Token {
    Word(String),
    Text(String),
    Punct(char),
}

/// Words, string literals and punctuation of Rust source, with comments and character literals dropped.
fn tokens(source: &str) -> Vec<Token> {
    let chars: Vec<char> = source.chars().collect();
    let at = |i: usize| chars.get(i).copied().unwrap_or('\0');
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = at(i);
        if c == '/' && at(i + 1) == '/' {
            while i < chars.len() && at(i) != '\n' {
                i += 1;
            }
        } else if c == '/' && at(i + 1) == '*' {
            let mut depth = 1;
            i += 2;
            while i < chars.len() && depth > 0 {
                if at(i) == '*' && at(i + 1) == '/' {
                    depth -= 1;
                    i += 1;
                } else if at(i) == '/' && at(i + 1) == '*' {
                    depth += 1;
                    i += 1;
                }
                i += 1;
            }
        } else if c == '"' {
            let mut text = String::new();
            i += 1;
            while i < chars.len() && at(i) != '"' {
                if at(i) == '\\' {
                    text.push(at(i));
                    i += 1;
                }
                text.push(at(i));
                i += 1;
            }
            i += 1;
            out.push(Token::Text(text));
        } else if c == '\'' {
            if at(i + 1) == '\\' {
                i += 3;
                while i < chars.len() && at(i) != '\'' {
                    i += 1;
                }
                i += 1;
            } else if at(i + 2) == '\'' {
                i += 3;
            } else {
                i += 1;
            }
        } else if c.is_alphanumeric() || c == '_' {
            let start = i;
            while at(i).is_alphanumeric() || at(i) == '_' {
                i += 1;
            }
            let word: String = chars[start..i].iter().collect();
            let mut hashes = 0;
            while at(i + hashes) == '#' {
                hashes += 1;
            }
            if matches!(word.as_str(), "r" | "br" | "cr") && at(i + hashes) == '"' {
                i += hashes + 1;
                let start = i;
                while i < chars.len() && !(at(i) == '"' && (1..=hashes).all(|h| at(i + h) == '#')) {
                    i += 1;
                }
                out.push(Token::Text(
                    chars[start..i.min(chars.len())].iter().collect(),
                ));
                i += hashes + 1;
            } else {
                out.push(Token::Word(word));
            }
        } else {
            if !c.is_whitespace() {
                out.push(Token::Punct(c));
            }
            i += 1;
        }
    }
    out
}

/// Whether an attribute's tokens remove its item from every non-test build.
fn is_test_only(attribute: &[Token]) -> bool {
    let word = |i: usize, w: &str| matches!(attribute.get(i), Some(Token::Word(x)) if x == w);
    if attribute.len() == 1 && word(0, "test") {
        return true;
    }
    if !word(0, "cfg") {
        return false;
    }
    if word(2, "test") && attribute.len() == 4 {
        return true;
    }
    let mut depth = 0;
    let mut found = false;
    for (i, token) in attribute.iter().enumerate().skip(2) {
        match token {
            Token::Punct('(') => depth += 1,
            Token::Punct(')') => depth -= 1,
            Token::Word(w) if w == "test" && depth == 1 => {
                found |= matches!(attribute.get(i + 1), Some(Token::Punct(',' | ')')));
            }
            _ => {}
        }
    }
    word(2, "all") && found
}

/// The index after the bracket matching the one at `open`.
fn after_matching(tokens: &[Token], open: usize) -> usize {
    let mut depth = 0;
    for (i, token) in tokens.iter().enumerate().skip(open) {
        match token {
            Token::Punct('(' | '[' | '{') => depth += 1,
            Token::Punct(')' | ']' | '}') => {
                depth -= 1;
                if depth == 0 {
                    return i + 1;
                }
            }
            _ => {}
        }
    }
    tokens.len()
}

/// The index after the item starting at `start`. Stopping early is safe, since more is then read as product code.
fn after_item(tokens: &[Token], start: usize) -> usize {
    let mut i = start;
    while i < tokens.len() {
        match tokens[i] {
            Token::Punct('(' | '[') => i = after_matching(tokens, i),
            Token::Punct('{') => return after_matching(tokens, i),
            Token::Punct(';' | ',') => return i + 1,
            Token::Punct(')' | ']' | '}') => return i,
            _ => i += 1,
        }
    }
    i
}

fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

/// Adds `file` and what it pulls into a non-test build; `mod_rs` means its child modules sit beside it.
fn reach(file: &Path, mod_rs: bool, reached: &mut BTreeSet<PathBuf>) -> Result<(), String> {
    if !reached.insert(file.to_path_buf()) {
        return Ok(());
    }
    let source = std::fs::read_to_string(file)
        .map_err(|e| format!("cannot read {}: {e}", file.display()))?;
    let tokens = tokens(&source);
    let beside = file.parent().expect("a file has a parent").to_path_buf();
    let own = if mod_rs {
        beside.clone()
    } else {
        beside.join(file.file_stem().expect("a file has a stem"))
    };
    // Open inline modules: (brace depth inside it, directory its children sit in).
    let mut scopes: Vec<(usize, PathBuf)> = Vec::new();
    let mut depth = 0;
    let mut attributes: Vec<&[Token]> = Vec::new();
    let mut i = 0;
    let punct = |i: usize, c: char| tokens.get(i) == Some(&Token::Punct(c));
    while i < tokens.len() {
        if punct(i, '#') {
            let inner = punct(i + 1, '!');
            let open = i + 1 + usize::from(inner);
            if punct(open, '[') {
                let end = after_matching(&tokens, open);
                let body = &tokens[open + 1..end.saturating_sub(1).max(open + 1)];
                if inner && depth == 0 && is_test_only(body) {
                    return Ok(());
                }
                if !inner {
                    attributes.push(body);
                }
                i = end;
                continue;
            }
        }
        if attributes.iter().any(|a| is_test_only(a)) {
            attributes.clear();
            i = after_item(&tokens, i);
            continue;
        }
        match &tokens[i] {
            Token::Word(word) if word == "mod" => {
                if let Some(Token::Word(name)) = tokens.get(i + 1) {
                    let mut explicit = None;
                    for attribute in &attributes {
                        match attribute {
                            [Token::Word(a), Token::Punct('='), Token::Text(t)] if a == "path" => {
                                explicit = Some(t.clone());
                            }
                            [Token::Word(a), ..]
                                if a == "cfg_attr"
                                    && attribute.contains(&Token::Word("path".into())) =>
                            {
                                return Err(format!(
                                    "{}: a cfg_attr path on mod {name} cannot be followed",
                                    file.display()
                                ));
                            }
                            _ => {}
                        }
                    }
                    let inline_dir = scopes.last().map(|(_, dir)| dir.clone());
                    let children = inline_dir.clone().unwrap_or_else(|| own.clone());
                    let path_base = inline_dir.unwrap_or_else(|| beside.clone());
                    if punct(i + 2, '{') {
                        let dir = match &explicit {
                            Some(p) => path_base.join(p),
                            None => children.join(name),
                        };
                        depth += 1;
                        scopes.push((depth, normalize(&dir)));
                        attributes.clear();
                        i += 3;
                        continue;
                    }
                    if punct(i + 2, ';') {
                        let flat = children.join(format!("{name}.rs"));
                        let (target, target_mod_rs) = match &explicit {
                            Some(p) => (path_base.join(p), true),
                            None if flat.is_file() => (flat, false),
                            None => (children.join(name).join("mod.rs"), true),
                        };
                        reach(&normalize(&target), target_mod_rs, reached)?;
                    }
                }
            }
            Token::Word(word)
                if matches!(word.as_str(), "include" | "include_str" | "include_bytes")
                    && punct(i + 1, '!')
                    && (punct(i + 2, '(') || punct(i + 2, '[') || punct(i + 2, '{')) =>
            {
                let end = after_matching(&tokens, i + 2);
                match tokens.get(i + 3) {
                    Some(Token::Text(t)) => {
                        let target = normalize(&beside.join(t));
                        if word == "include" {
                            reach(&target, true, reached)?;
                        } else {
                            reached.insert(target);
                        }
                    }
                    _ if tokens[i + 2..end].contains(&Token::Text("OUT_DIR".into())) => {}
                    _ => {
                        return Err(format!(
                            "{}: {word}! takes a path this guard cannot follow",
                            file.display()
                        ))
                    }
                }
                i = end;
                continue;
            }
            Token::Punct('{') => {
                depth += 1;
                attributes.clear();
            }
            Token::Punct('}') => {
                if scopes.last().is_some_and(|(d, _)| *d == depth) {
                    scopes.pop();
                }
                depth = depth.saturating_sub(1);
                attributes.clear();
            }
            Token::Punct(';') => attributes.clear(),
            _ => {}
        }
        i += 1;
    }
    Ok(())
}

/// Every crate root under `rust/crates` that is part of a non-test build.
fn crate_roots(repo: &Path) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    for entry in std::fs::read_dir(repo.join("rust/crates")).expect("list crates") {
        let krate = entry.expect("read a crate entry").path();
        let mut add = |p: PathBuf| {
            if p.is_file() {
                roots.push(normalize(&p));
            }
        };
        add(krate.join("build.rs"));
        add(krate.join("src/lib.rs"));
        add(krate.join("src/main.rs"));
        if let Ok(bins) = std::fs::read_dir(krate.join("src/bin")) {
            for bin in bins {
                let path = bin.expect("read a bin entry").path();
                add(path.join("main.rs"));
                add(path);
            }
        }
        let manifest = std::fs::read_to_string(krate.join("Cargo.toml")).unwrap_or_default();
        let mut section = "";
        for line in manifest.lines().map(str::trim) {
            if line.starts_with('[') {
                section = line;
            } else if matches!(section, "[lib]" | "[[bin]]") {
                if let Some(path) = line.strip_prefix("path") {
                    add(krate.join(path.trim_start_matches([' ', '=']).trim_matches('"')));
                }
            }
        }
    }
    roots
}

/// The ignored files that a non-test build reads, relative to `repo`.
fn ignored_but_built(repo: &Path) -> Result<(usize, Vec<String>), String> {
    let mut reached = BTreeSet::new();
    for root in crate_roots(repo) {
        reach(&root, true, &mut reached)?;
    }
    let leaked = reached
        .iter()
        .filter_map(|p| p.strip_prefix(repo).ok())
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .filter(|p| engine_inputs::is_test_file(p))
        .collect();
    Ok((reached.len(), leaked))
}

fn repo_root() -> PathBuf {
    normalize(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."))
}

fn write(root: &Path, relative: &str, text: &str) {
    let path = root.join(relative);
    std::fs::create_dir_all(path.parent().expect("a parent")).expect("create directories");
    std::fs::write(path, text).expect("write a scratch file");
}

#[test]
fn every_ignored_file_is_reachable_only_under_cfg_test() {
    let (reached, leaked) = ignored_but_built(&repo_root()).expect("walk the module tree");
    assert!(reached > 200, "the walk reached only {reached} files");
    assert!(
        leaked.is_empty(),
        "these files are built without cfg(test) but left out of the engine id: {leaked:?}. \
         Put cfg(test) on the module, or rename the file (rust/crates/pg-service/engine-test-files.txt)."
    );
}

#[test]
fn the_rule_matches_the_shared_cases() {
    for line in CASES
        .lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
    {
        let (kind, path) = line.split_once(' ').expect("kind and path");
        assert_eq!(engine_inputs::is_test_file(path), kind == "test", "{path}");
    }
}

#[test]
fn a_product_file_named_like_a_test_file_fails_the_guard() {
    let scratch = tempfile::tempdir().expect("scratch tree");
    let repo = scratch.path();
    let src = "rust/crates/demo/src";
    for leak in [
        "mod foo_tests;",
        "#[cfg(any(test, feature = \"x\"))]\nmod foo_tests;",
        "#[cfg(not(test))]\npub(crate) mod foo_tests;",
        "#[path = \"foo_tests.rs\"]\nmod other;",
        "mod holder { include!(\"foo_tests.rs\"); }",
        "#[path = \".\"]\nmod holder { #[path = \"foo_tests.rs\"] mod inner; }",
        "const A: &str = include_str!(\"foo_tests.rs\");",
        "const A: &str = include_str![\"foo_tests.rs\"];",
        "include! { \"foo_tests.rs\" }",
    ] {
        write(repo, &format!("{src}/lib.rs"), leak);
        write(repo, &format!("{src}/foo_tests.rs"), "");
        write(repo, &format!("{src}/holder/.keep"), "");
        let (_, leaked) = ignored_but_built(repo).expect("walk");
        assert_eq!(leaked, [format!("{src}/foo_tests.rs")], "{leak}");
    }
    for hidden in [
        "#[cfg(test)]\nmod foo_tests;",
        "#[cfg(all(test, unix))]\n#[path = \"foo_tests.rs\"]\nmod other;",
        "#[cfg(test)]\nmod holder { include!(\"foo_tests.rs\"); }",
        "// mod foo_tests;\nconst A: &str = r#\"mod foo_tests;\"#;",
    ] {
        write(repo, &format!("{src}/lib.rs"), hidden);
        let (_, leaked) = ignored_but_built(repo).expect("walk");
        assert!(leaked.is_empty(), "{hidden}: {leaked:?}");
    }
}

#[test]
fn a_product_edit_changes_the_engine_id_and_a_test_edit_does_not() {
    let scratch = tempfile::tempdir().expect("scratch checkout");
    let repo = scratch.path();
    let init = Command::new("git")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .arg("-C")
        .arg(repo)
        .args(["init", "--quiet"])
        .status()
        .expect("launch git");
    assert!(init.success());
    let product = "rust/crates/demo/src/lib.rs";
    let tests = [
        "rust/crates/demo/src/tests.rs",
        "rust/crates/demo/src/a_tests.rs",
        "rust/crates/demo/src/tests/b.rs",
        "rust/crates/demo/tests/c.rs",
    ];
    let id = || {
        let files = engine_inputs::engine_files(repo).expect("list engine files");
        engine_inputs::digest(repo, &files).expect("digest them")
    };
    write(repo, product, "one");
    let first = id();
    for path in tests {
        write(repo, path, "one");
        write(repo, path, "two");
        assert_eq!(id(), first, "{path}");
    }
    write(repo, product, "two");
    assert_ne!(id(), first);
}

#[test]
fn a_watched_path_is_relative_and_names_the_same_file() {
    let repo = repo_root();
    let manifest = repo.join("rust/crates/pg-service");
    let files = engine_inputs::engine_files(&repo).expect("list engine files");
    for file in &files {
        let watch = engine_inputs::watch_path(file);
        assert!(Path::new(&watch).is_relative(), "{watch}");
        assert_eq!(
            normalize(&manifest.join(&watch)),
            normalize(&repo.join(file))
        );
    }
}
