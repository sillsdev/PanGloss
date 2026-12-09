//! Diagnostic: builds `FomaAnalyzer` once, then calls `analyze_word` on every corpus word in sequence, printing+flushing before each call so the last printed word is the culprit if the process aborts — Rust's alloc-error handler is not catchable, so this is the only way to localize a crash without a rebuild per word.
use pg_grammar::compile::test_support::compile_grammar;
use std::io::Write;
use std::path::PathBuf;

pub fn main(args: &[String]) {
    // Matches `pg-cli`'s 1 GiB dedicated stack: the default stack overflows during compile alone (recursion in build_composites/emit).
    let args = args.to_vec();
    std::thread::Builder::new()
        .stack_size(1 << 30)
        .spawn(move || run(args))
        .expect("spawn worker thread")
        .join()
        .expect("worker thread panicked");
}

fn run(args: Vec<String>) {
    let path = args
        .first()
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("../samples/data/aweti.json"));
    let words_path = args
        .get(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("../samples/data/aweti-words.txt"));

    eprintln!("loading grammar from {}", path.display());
    let json = std::fs::read_to_string(&path).expect("read grammar json");
    let snapshot = pg_snapshot::Snapshot::from_json(&json).expect("parse snapshot");
    let (g, _warnings) = compile_grammar(&snapshot).expect("compile project");

    eprintln!("building FomaAnalyzer (compile step)...");
    let t0 = std::time::Instant::now();
    let mut analyzer = pg_foma::composite::compile_analyzer(&g).expect("analyzer build");
    eprintln!("analyzer built in {:.1}s", t0.elapsed().as_secs_f64());

    let words_text = std::fs::read_to_string(&words_path).expect("read words");
    for (i, word) in words_text.lines().enumerate() {
        let word = word.trim();
        if word.is_empty() {
            continue;
        }
        eprint!("[{i}] trying {word:?} ... ");
        std::io::stderr().flush().ok();
        let t = std::time::Instant::now();
        let outcome = analyzer.analyze_word(word);
        eprintln!(
            "done in {:.3}s ({} analyses, {} candidates_generated)",
            t.elapsed().as_secs_f64(),
            outcome.analyses.len(),
            outcome.candidates_generated
        );
    }
    eprintln!("all words confirmed with no crash");
}
