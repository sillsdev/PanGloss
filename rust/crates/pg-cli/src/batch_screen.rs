//! The batch screen-first option: screens the word list before parsing and, in check mode, compares the answers with the parser (docs/formats/batch-tsv.md).

use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use pg_grammar::model::Grammar;

use crate::cli_args::Parsed;
use crate::cli_error;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    /// Rejected words are not parsed.
    Skip,
    /// Every word is parsed and a rejected word with an analysis fails the run.
    Check,
}

/// Flags that can give output for a word with no full analysis, or that measure or need the parse, with why.
const REFUSED: &[(&str, &str)] = &[
    (
        "--partials",
        "partial analyses come from the parse of a word with no analysis",
    ),
    (
        "--trace-rejections",
        "a rejection trace needs the parse of every word",
    ),
    ("--stats", "statistics count the parse of every word"),
    (
        "--stats-profile",
        "statistics count the parse of every word",
    ),
    (
        "--stats-compact",
        "statistics count the parse of every word",
    ),
    (
        "--stats-manifest",
        "statistics count the parse of every word",
    ),
    (
        "--cache",
        "the statistics cache counts the parse of every word",
    ),
    (
        "--cache-pack",
        "the statistics cache counts the parse of every word",
    ),
    ("--retire", "what-if-retire parses every word"),
    ("--retire-out", "what-if-retire parses every word"),
    (
        "--result-cache",
        "cached rows would be replayed without a screen or a check",
    ),
    (
        "--cost-column",
        "a word that is not parsed has no parse cost",
    ),
    (
        "--work-columns",
        "a word that is not parsed has no parse work",
    ),
    ("--phase-marks", "the marks measure the parse of every word"),
    (
        "--word-phase-marks",
        "the marks measure the parse of every word",
    ),
];

fn refuse(flag: &str, why: &str) -> String {
    cli_error::usage(format!(
        "--screen-first cannot be combined with {flag}: {why}"
    ))
}

/// The mode asked for, after refusing every combination that would lose output; checked before anything is read or written.
pub(crate) fn mode(parsed: &Parsed) -> Result<Option<Mode>, String> {
    let mode = match parsed.value("--screen-first") {
        None => {
            if parsed.has("--cache-dir") {
                return Err(cli_error::usage("--cache-dir requires --screen-first"));
            }
            return Ok(None);
        }
        Some("check") => Mode::Check,
        Some(_) => Mode::Skip,
    };
    if let Some((flag, why)) = REFUSED.iter().find(|(flag, _)| parsed.has(flag)) {
        return Err(refuse(flag, why));
    }
    if parsed.boolean("--guess") == Some(true) {
        return Err(refuse("--guess", "guessed analyses come from the parse"));
    }
    if parsed.boolean("--remove-redundant-deletion-unapplications") == Some(false) {
        return Err(refuse(
            "--remove-redundant-deletion-unapplications=false",
            "the screen is checked against the default search only",
        ));
    }
    if parsed.has("--without") && parsed.has("--cache-dir") {
        return Err(refuse(
            "--without together with --cache-dir",
            "the layer cache is keyed by the grammar file, which --without does not change",
        ));
    }
    if let Some(name) = crate::parse_affecting_env_set_for_cache() {
        return Err(refuse(name, "it changes or profiles the parse"));
    }
    Ok(Some(mode))
}

/// The screen's answer for each word of the list; empty when the flag is absent or the screen could not be built.
#[derive(Default)]
pub(crate) struct Prescreen {
    mode: Option<Mode>,
    words: usize,
    /// True where the screen answered `no`.
    rejected: Vec<bool>,
    wrong: Mutex<Vec<(usize, String)>>,
}

impl Prescreen {
    /// Is word `index` answered by the screen alone?
    pub(crate) fn skips(&self, index: usize) -> bool {
        self.mode == Some(Mode::Skip) && self.rejected.get(index) == Some(&true)
    }

    pub(crate) fn skips_any(&self) -> bool {
        self.mode == Some(Mode::Skip) && self.rejected.contains(&true)
    }

    /// Records, in check mode, a rejected word that the parser gave an analysis.
    pub(crate) fn observe(&self, index: usize, word: &str, outcome: &pg_parse::ParseOutcome) {
        if self.mode == Some(Mode::Check)
            && self.rejected.get(index) == Some(&true)
            && !(outcome.analyses.is_empty() && outcome.structured.is_empty())
        {
            self.wrong
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push((index, word.to_string()));
        }
    }

    /// Prints the summary line; in check mode, fails when the screen rejected a word that parses.
    pub(crate) fn finish(&self) -> Result<(), String> {
        let Some(mode) = self.mode else {
            return Ok(());
        };
        let rejected = self.rejected.iter().filter(|r| **r).count();
        let words = self.words;
        if mode == Mode::Skip {
            crate::grammar_health::echo_note(&format!(
                "SCREENFIRST\tmode=skip\twords={words}\tscreened={rejected}"
            ));
            return Ok(());
        }
        let mut wrong = self.wrong.lock().unwrap_or_else(PoisonError::into_inner);
        wrong.sort();
        crate::grammar_health::echo_note(&format!(
            "SCREENFIRST\tmode=check\twords={words}\trejected={rejected}\twrong={}",
            wrong.len()
        ));
        for (index, word) in wrong.iter() {
            crate::grammar_health::echo_note(&format!("SCREENFIRST_WRONG_NO\t{index}\t{word}"));
        }
        match wrong.first() {
            None => Ok(()),
            Some((index, word)) => Err(cli_error::typed(
                "internal",
                format!(
                    "--screen-first check: the screen rejected {} word(s) the parser analyses, first `{word}` (row {index}); this is a screen bug",
                    wrong.len()
                ),
            )),
        }
    }
}

/// What the screen is built from; `cache` is `--cache-dir` with the grammar digest taken before the grammar was loaded.
pub(crate) struct Build<'a> {
    pub(crate) grammar: &'a Arc<Grammar>,
    pub(crate) grammar_path: &'a str,
    pub(crate) cache: Option<(&'a Path, Option<String>)>,
    pub(crate) threads: usize,
}

/// Screens `words[start..]`. A screen that cannot be built or run warns once and rejects nothing.
#[cfg(feature = "foma-tools")]
pub(crate) fn prescreen(mode: Mode, build: Build<'_>, words: &[String], start: usize) -> Prescreen {
    let rejected = match screen_words(build, words, start) {
        Ok(rejected) => rejected,
        Err(why) => {
            crate::grammar_health::echo_note(&format!(
                "warning: --screen-first: the screen could not be built ({why}); every word is parsed"
            ));
            Vec::new()
        }
    };
    Prescreen {
        mode: Some(mode),
        words: words.len() - start,
        rejected,
        wrong: Mutex::default(),
    }
}

/// Unreachable in a build without the screen, whose flag table does not declare `--screen-first`.
#[cfg(not(feature = "foma-tools"))]
pub(crate) fn prescreen(mode: Mode, build: Build<'_>, words: &[String], start: usize) -> Prescreen {
    let _ = (
        build.grammar,
        build.grammar_path,
        build.cache,
        build.threads,
    );
    Prescreen {
        mode: Some(mode),
        words: words.len() - start,
        ..Prescreen::default()
    }
}

#[cfg(feature = "foma-tools")]
fn screen_words(build: Build<'_>, words: &[String], start: usize) -> Result<Vec<bool>, String> {
    use pg_service::screen::{CascadeCacheConfig, Verdict, Word};
    use pg_service::{GrammarSource, LoadReport, Session};

    let session = Session::open(
        Arc::clone(build.grammar),
        GrammarSource {
            semantic_hash: String::new(),
            writing_system_digest: None,
        },
        pg_parse::EngineConfig::cli(),
        LoadReport::default(),
    );
    if let Some((dir, Some(before))) = build.cache {
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("create --cache-dir {}: {e}", dir.display()))?;
        // A grammar file that changed during the load must not be cached under the old bytes.
        if crate::screen_cmd::grammar_file_digest(build.grammar_path).as_ref() == Some(&before) {
            session.use_cascade_cache(CascadeCacheConfig::new(dir.to_path_buf(), before));
        }
    }
    let screen = session
        .screen(&pg_cascade::Interrupt::never())
        .map_err(|e| format!("{e:?}"))?;
    crate::screen_cmd::warn_damaged_cache(screen);
    if let Some(refusal) = screen.refusal() {
        return Err(format!("{}: {}", refusal.code, refusal.detail));
    }
    let entries: Vec<Word> = words
        .iter()
        .enumerate()
        .skip(start)
        .map(|(index, word)| Word {
            index,
            wordform: word.clone(),
            count: 1,
        })
        .collect();
    let mut rejected = vec![false; words.len()];
    screen.run_plain(
        &entries,
        build.threads,
        None,
        |_| false,
        |row| {
            #[cfg(test)]
            let row = tests::planted(row);
            // A `no` with a reason is an unsegmentable word, which the parser reports as SKIPPED at no cost.
            rejected[row.index] = row.outcome == Verdict::No && row.reason.is_none();
            Ok(())
        },
    )?;
    Ok(rejected)
}

#[cfg(all(test, feature = "foma-tools"))]
mod tests {
    use std::cell::RefCell;

    use pg_service::screen::{ScreenRow, Verdict};

    thread_local! {
        static PLANTED: RefCell<Vec<(&'static str, Verdict)>> = const { RefCell::new(Vec::new()) };
    }

    /// The test-only hook: replaces the screen's answer for a planted word.
    pub(super) fn planted(mut row: ScreenRow) -> ScreenRow {
        PLANTED.with(|p| {
            if let Some((_, verdict)) = p.borrow().iter().find(|(w, _)| *w == row.wordform) {
                row.outcome = *verdict;
                row.reason = (*verdict == Verdict::Undecided).then(|| "budget.screen-steps".into());
            }
        });
        row
    }

    const GRAMMAR: &str =
        include_str!("../../pg-service/tests/data/screen-guess-roots-grammar.xml");

    /// Runs `batch` in process with `plant` in the screen; returns the result, the TSV and the parse count.
    fn run(plant: &[(&'static str, Verdict)], mode: &str) -> (Result<usize, String>, String) {
        // The parse counter is fed by the one-thread path.
        run_on("1", plant, mode)
    }

    fn run_on(
        threads: &str,
        plant: &[(&'static str, Verdict)],
        mode: &str,
    ) -> (Result<usize, String>, String) {
        PLANTED.with(|p| *p.borrow_mut() = plant.to_vec());
        let dir = tempfile::tempdir().unwrap();
        let path = |name: &str| dir.path().join(name).to_str().unwrap().to_string();
        std::fs::write(path("g.xml"), GRAMMAR).unwrap();
        std::fs::write(path("w.txt"), "kat\ntak\n").unwrap();
        let args: Vec<String> = [
            path("g.xml"),
            path("w.txt"),
            "--out".into(),
            path("o.tsv"),
            "--screen-first".into(),
            mode.into(),
            "--threads".into(),
            threads.into(),
        ]
        .into();
        let result = crate::run_batch_counted(&args);
        PLANTED.with(|p| p.borrow_mut().clear());
        (result, std::fs::read_to_string(path("o.tsv")).unwrap())
    }

    #[test]
    fn check_mode_fails_on_a_planted_wrong_no_and_names_the_word() {
        let (result, tsv) = run(&[("kat", Verdict::No)], "check");
        let error = result.unwrap_err();
        assert!(error.contains("`kat` (row 0)"), "{error}");
        assert!(tsv.contains("\tok\t"), "the rows are still written: {tsv}");
    }

    #[test]
    fn check_mode_on_several_threads_counts_a_planted_wrong_no() {
        let (result, tsv) = run_on("4", &[("kat", Verdict::No)], "check");
        let error = result.unwrap_err();
        assert!(
            error.contains("rejected 1 word(s) the parser analyses, first `kat` (row 0)"),
            "{error}: {tsv}"
        );
    }

    #[test]
    fn skip_mode_parses_only_the_words_not_rejected() {
        let (result, tsv) = run(&[], "skip");
        assert_eq!(result.unwrap(), 1, "{tsv}");
        assert!(tsv.contains("tak\t0\tSCREENED\t-"), "{tsv}");
    }

    #[test]
    fn an_undecided_word_is_parsed_as_usual() {
        let (result, tsv) = run(
            &[("kat", Verdict::Undecided), ("tak", Verdict::Undecided)],
            "skip",
        );
        assert_eq!(result.unwrap(), 2, "{tsv}");
        assert!(!tsv.contains("SCREENED"), "{tsv}");
    }
}
