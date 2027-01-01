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
    if parsed.has("--refuse-listed-stem-guesses") {
        return Err(refuse(
            "--refuse-listed-stem-guesses",
            "guessed analyses come from the parse",
        ));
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

/// Outcome of attempting to prepare the screen for `batch --screen-first`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
enum ScreenStatus {
    #[default]
    None,
    Built,
    SkippedZeroReject,
}

/// The screen's answer for each word of the list; empty when the flag is absent or the screen could not be built.
#[derive(Default)]
pub(crate) struct Prescreen {
    mode: Option<Mode>,
    /// Words of this run the screen's summary counts: those from `--start` up to `cut`.
    words: usize,
    /// The index of the first word a `--max-words` limit leaves unparsed; the list's length without one.
    cut: usize,
    /// True where the screen answered `no`.
    rejected: Vec<bool>,
    /// Which stage the screen used and why; `None` when no screen was built.
    stage: Option<String>,
    status: ScreenStatus,
    wrong: Mutex<Vec<(usize, String)>>,
}

impl Prescreen {
    /// A run without `--screen-first`: every word counts toward the limit.
    pub(crate) fn unscreened(words: usize, limit: Option<usize>) -> Self {
        Self {
            cut: limit.map_or(words, |n| n.min(words)),
            ..Self::default()
        }
    }

    /// The index of the first word the limit leaves unparsed.
    pub(crate) fn cut(&self) -> usize {
        self.cut
    }

    /// Words of this run the screen settled, so the parser does not see them.
    pub(crate) fn skipped(&self) -> usize {
        match self.mode {
            Some(Mode::Skip) => self.rejected.iter().filter(|r| **r).count(),
            _ => 0,
        }
    }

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
        let stage = self.stage.as_deref().unwrap_or("no screen");
        if mode == Mode::Skip {
            if self.status == ScreenStatus::SkippedZeroReject {
                crate::grammar_health::echo_note(&format!(
                    "SCREENFIRST\tmode=skip\twords={words}\tscreened=0\tstatus=skippedZeroReject\ttemplate_stage=none"
                ));
                return Ok(());
            }
            crate::grammar_health::echo_note(&format!(
                "SCREENFIRST\tmode=skip\twords={words}\tscreened={rejected}\ttemplate_stage={stage}"
            ));
            return Ok(());
        }
        let mut wrong = self.wrong.lock().unwrap_or_else(PoisonError::into_inner);
        wrong.sort();
        crate::grammar_health::echo_note(&format!(
            "SCREENFIRST\tmode=check\twords={words}\trejected={rejected}\twrong={}\ttemplate_stage={stage}",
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

/// True when a plain screen verdict counts toward `words_screened` for zero-reject caching.
fn counts_toward_plain_screen_stats(
    outcome: pg_service::screen::Verdict,
    reason: Option<&str>,
) -> bool {
    use pg_service::screen::Verdict;
    matches!(outcome, Verdict::Yes) || (outcome == Verdict::No && reason != Some("shape.invalid"))
}

fn should_skip_zero_reject(build: &Build<'_>, to_parse: usize) -> bool {
    let Some((dir, Some(before))) = &build.cache else {
        return false;
    };
    if crate::screen_cmd::grammar_file_digest(build.grammar_path).as_ref() != Some(before) {
        return false;
    }
    let config = pg_service::screen::CascadeCacheConfig::new(dir.to_path_buf(), before.clone());
    let build_limits = pg_cascade::BuildMeter::default_limits().limits();
    let skip_record = pg_service::screen::load_plain_screen_stats(&config, build_limits)
        .is_some_and(pg_service::screen::PlainScreenStats::should_skip);
    if !skip_record {
        return false;
    }
    // A plain-only `.pgss` must not suppress a run where the template stage would build.
    !(to_parse >= pg_service::screen::STAGE_PAYS_WORDS
        && pg_foma::cascade_intersect::template_stage_applies(build.grammar))
}

/// Screens `words[start..]`; a screen that cannot be built or run warns once and settles no word. With a `limit` it screens in blocks from the first word of the list and stops once `limit` words wait to be parsed.
pub(crate) fn prescreen(
    mode: Mode,
    build: Build<'_>,
    words: &[String],
    start: usize,
    limit: Option<usize>,
) -> Prescreen {
    let to_parse = limit.map_or(words.len(), |n| n.min(words.len()));
    if mode == Mode::Skip && should_skip_zero_reject(&build, to_parse) {
        let cut = Prescreen::unscreened(words.len(), limit).cut;
        return Prescreen {
            mode: Some(mode),
            words: cut.saturating_sub(start),
            cut,
            rejected: Vec::new(),
            stage: None,
            status: ScreenStatus::SkippedZeroReject,
            wrong: Mutex::default(),
        };
    }
    let (mut rejected, cut, stage, status) = match screen_words(build, words, start, limit) {
        Ok((rejected, cut, stage)) => (rejected, cut, stage, ScreenStatus::Built),
        Err(why) => {
            crate::grammar_health::echo_note(&format!(
                "warning: --screen-first: the screen could not be built ({why}); every word is parsed"
            ));
            (
                Vec::new(),
                Prescreen::unscreened(words.len(), limit).cut,
                None,
                ScreenStatus::None,
            )
        }
    };
    rejected.truncate(cut);
    rejected.iter_mut().take(start).for_each(|r| *r = false);
    Prescreen {
        mode: Some(mode),
        words: cut.saturating_sub(start),
        cut,
        rejected,
        stage,
        status,
        wrong: Mutex::default(),
    }
}

/// The least a limited run screens in its first block, so that a small limit does not screen word by word.
const SCREEN_BLOCK: usize = 1024;

/// The screen's `no` for each word, the index of the first word past the limit, and how the template stage stood.
fn screen_words(
    build: Build<'_>,
    words: &[String],
    start: usize,
    limit: Option<usize>,
) -> Result<(Vec<bool>, usize, Option<String>), String> {
    use pg_service::screen::{StageChoice, StageStatus, Verdict, Word};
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
    let mut cache_config = None;
    if let Some((dir, Some(before))) = build.cache {
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("create --cache-dir {}: {e}", dir.display()))?;
        // A grammar file that changed during the load must not be cached under the old bytes.
        if crate::screen_cmd::grammar_file_digest(build.grammar_path).as_ref() == Some(&before) {
            crate::screen_cmd::use_screen_cache(&session, dir, before.clone());
            cache_config = Some(pg_service::screen::CascadeCacheConfig::new(
                dir.to_path_buf(),
                before,
            ));
        }
    }
    // From the first word of the list, not `start`, so a resumed run uses the screen of the run it resumes.
    let to_parse = limit.map_or(words.len(), |n| n.min(words.len()));
    session.use_template_stage(StageChoice::ForWords(to_parse));
    let screen = session
        .screen(&pg_cascade::Interrupt::never())
        .map_err(|e| format!("{e:?}"))?;
    crate::screen_cmd::warn_damaged_cache(screen);
    if let Some(refusal) = screen.refusal() {
        return Err(format!("{}: {}", refusal.code, refusal.detail));
    }
    let stage = Some(screen.template_stage().code());
    let mut rejected = vec![false; words.len()];
    let mut words_screened: u64 = 0;
    let mut words_rejected: u64 = 0;
    let mut from = if limit.is_some() { 0 } else { start };
    let mut waiting = 0;
    let mut cut = words.len();
    // Each block starts new screen workers, so later blocks double.
    let mut least = SCREEN_BLOCK;
    while from < words.len() {
        let block = limit.map_or(words.len(), |n| (n - waiting).max(least));
        least = least.saturating_mul(2);
        let to = from.saturating_add(block).min(words.len());
        let entries: Vec<Word> = (from..to)
            .map(|index| Word {
                index,
                wordform: words[index].clone(),
                count: 1,
            })
            .collect();
        screen.run_plain(
            &entries,
            build.threads,
            None,
            |_| false,
            |row| {
                #[cfg(test)]
                let row = tests::planted(row);
                // Only `yes` and non-`shape.invalid` `no` count; `undecided` and unsegmentable words do not.
                if counts_toward_plain_screen_stats(row.outcome, row.reason.as_deref()) {
                    words_screened = words_screened.saturating_add(1);
                }
                let is_rejected = row.outcome == Verdict::No && row.reason.is_none();
                if is_rejected {
                    words_rejected = words_rejected.saturating_add(1);
                }
                rejected[row.index] = is_rejected;
                Ok(())
            },
        )?;
        if let Some(limit) = limit {
            let mut reached = None;
            for (index, no) in rejected.iter().enumerate().take(to).skip(from) {
                waiting += usize::from(!no);
                if waiting == limit {
                    reached = Some(index + 1);
                    break;
                }
            }
            if let Some(index) = reached {
                cut = index;
                break;
            }
        }
        from = to;
    }
    if let Some(cache) = cache_config.as_ref() {
        if screen.template_stage() != &StageStatus::Built && !screen.uses_guess_overlay() {
            pg_service::screen::record_plain_screen_stats(
                cache,
                screen.build_limits(),
                words_screened,
                words_rejected,
            );
        }
    }
    Ok((rejected, cut, stage))
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use pg_service::screen::{ScreenRow, Verdict};

    thread_local! {
        static PLANTED: RefCell<Vec<(&'static str, Verdict)>> = const { RefCell::new(Vec::new()) };
        static SEEN: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    /// The test-only hook: replaces the screen's answer for a planted word.
    pub(super) fn planted(mut row: ScreenRow) -> ScreenRow {
        SEEN.with(|s| s.set(s.get() + 1));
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

    /// Rows the screen answered in a run with a word limit, over `words` copies of a word that parses.
    fn screened_under_a_limit(words: usize, limit: &str) -> usize {
        SEEN.with(|s| s.set(0));
        let dir = tempfile::tempdir().unwrap();
        let path = |name: &str| dir.path().join(name).to_str().unwrap().to_string();
        std::fs::write(path("g.xml"), GRAMMAR).unwrap();
        std::fs::write(path("w.txt"), "kat\n".repeat(words)).unwrap();
        let args: Vec<String> = [
            path("g.xml"),
            path("w.txt"),
            "--out".into(),
            path("o.tsv"),
            "--screen-first".into(),
            "skip".into(),
            "--max-words".into(),
            limit.into(),
            "--threads".into(),
            "1".into(),
        ]
        .into();
        let parsed = crate::run_batch_counted(&args).unwrap();
        assert_eq!(parsed, limit.parse::<usize>().unwrap().min(words));
        SEEN.with(std::cell::Cell::get)
    }

    #[test]
    fn a_word_limit_screens_one_block_when_it_holds_enough_words() {
        let block = super::SCREEN_BLOCK;
        assert_eq!(screened_under_a_limit(3 * block, "1"), block);
        assert_eq!(
            screened_under_a_limit(3 * block, &(block + 7).to_string()),
            block + 7
        );
    }

    #[test]
    fn plain_screen_stats_count_only_yes_and_non_invalid_no() {
        use super::counts_toward_plain_screen_stats;

        assert!(counts_toward_plain_screen_stats(Verdict::Yes, None));
        assert!(counts_toward_plain_screen_stats(Verdict::No, None));
        assert!(!counts_toward_plain_screen_stats(
            Verdict::No,
            Some("shape.invalid")
        ));
        assert!(!counts_toward_plain_screen_stats(
            Verdict::Undecided,
            Some("token.outside-alphabet")
        ));
        assert!(!counts_toward_plain_screen_stats(
            Verdict::Undecided,
            Some("budget.screen-steps")
        ));
        assert!(!counts_toward_plain_screen_stats(
            Verdict::Undecided,
            Some("screen.no-layers")
        ));
    }
}
