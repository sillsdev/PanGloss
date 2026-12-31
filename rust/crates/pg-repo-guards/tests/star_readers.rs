//! Every reader of a restored-segment node must handle a set of sounds: `pg-rules/src/rewrite/deletion/star_set.rs`.

use std::fs;
use std::path::{Path, PathBuf};

/// Every file that reads or writes the flag, with its line count: change a count only after deciding what a set-holding star does there.
const HANDLED: &[(&str, usize)] = &[
    ("pg-fst/src/traverse.rs", 5),
    ("pg-fst/src/traverse/result.rs", 3),
    ("pg-parse/src/guess.rs", 2),
    ("pg-parse/src/overlay.rs", 1),
    ("pg-parse/src/root_trie/mod.rs", 1),
    ("pg-parse/src/root_trie/walk.rs", 3),
    ("pg-rules/src/morph/affixed_filter.rs", 3),
    // The span check repeats a set star like any star, each copy against its union, so it can spell several members; one line is its test.
    ("pg-rules/src/morph/analysis_affix.rs", 4),
    ("pg-rules/src/morph/analysis_non_head.rs", 1),
    // Covers a set star only with an equal set star (matching lanes, spelling set and pin); two lines are its tests.
    ("pg-rules/src/morph/duplicates.rs", 4),
    ("pg-rules/src/morph/split_memo.rs", 1),
    ("pg-rules/src/morph/transfer.rs", 10),
    // Bails out on iterative inserted nodes and lets a set-holding star match zero or more run elements against its union lanes.
    ("pg-rules/src/partial_lookahead.rs", 2),
    ("pg-rules/src/required_slots/embed.rs", 9),
    ("pg-rules/src/rewrite/analysis_narrowing.rs", 1),
    ("pg-rules/src/rewrite/deletion/deletion_star.rs", 1),
    ("pg-rules/src/rewrite/deletion/deletion_tail.rs", 1),
    ("pg-rules/src/rewrite/deletion/deletion_unapply.rs", 9),
    ("pg-rules/src/rewrite/deletion/star_set.rs", 5),
    ("pg-rules/src/rewrite/mut_shape.rs", 3),
    ("pg-rules/src/rewrite/site_filter.rs", 1),
    ("pg-shape/src/lib.rs", 3),
];

fn crates_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).expect("source dir") {
        let path = entry.expect("source entry").path();
        if path.is_dir() {
            if !path.ends_with("tests") {
                sources(&path, out);
            }
        } else if path.extension().is_some_and(|e| e == "rs") {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            if name != "tests.rs" && !name.ends_with("_tests.rs") {
                out.push(path);
            }
        }
    }
}

fn reads(text: &str) -> usize {
    const FLAG: [&str; 5] = [
        ".iterative",
        "is_iterative(",
        "with_iterative(",
        "::ITERATIVE",
        ".is_star(",
    ];
    text.lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .filter(|line| FLAG.iter().any(|flag| line.contains(flag)))
        .count()
}

#[test]
fn every_reader_of_the_iterative_flag_is_listed() {
    let root = crates_root();
    let mut files = Vec::new();
    for krate in ["pg-rules", "pg-parse", "pg-fst", "pg-shape"] {
        sources(&root.join(krate).join("src"), &mut files);
    }
    let mut found: Vec<(String, usize)> = files
        .iter()
        .filter_map(|path| {
            let count = reads(&fs::read_to_string(path).expect("source file"));
            let name = path.strip_prefix(&root).expect("under crates");
            (count > 0).then(|| (name.to_string_lossy().replace('\\', "/"), count))
        })
        .collect();
    found.sort();
    let listed: Vec<(String, usize)> = HANDLED.iter().map(|(f, n)| (f.to_string(), *n)).collect();
    assert_eq!(
        found, listed,
        "a reader of a restored-segment node changed: it must handle a node that holds a set of sounds \
         (see pg-rules/src/rewrite/deletion/star_set.rs), then update HANDLED"
    );
}
