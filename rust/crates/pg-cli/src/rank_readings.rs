//! `--rank-readings` and `--training-counts` on `parse` and `batch --analyses` (`#2139`): list a word's readings by word-shape probability and write each reading's score. Without either flag nothing here runs and the output keeps its bytes.

use std::sync::Arc;

use pg_grammar::model::Grammar;
use pg_parse::WordAnalysis;
use pg_service::morpheme_stats::{
    load_pack_training_for_grammar, reading_rank, MorphemeStats, Training,
};
use pg_service::rich_trace::TraceMetadata;

use crate::{cli_args, cli_error, serve, stats_manifest, LoadedGrammar, LoadedStatsIdentity};

const RANK_FLAG: &str = "--rank-readings";
const COUNTS_FLAG: &str = "--training-counts";

/// The `TRNG` section of a pack and the byte limit it was decoded under.
pub(crate) type PackTraining = (Vec<u8>, usize);

/// Which counts the flags ask for: `--training-counts <path>`, or the loaded pack's own `TRNG` section.
pub(crate) struct Request {
    counts: Option<String>,
}

impl Request {
    /// `Some` when either flag is given; `--training-counts` implies ranking.
    pub(crate) fn of(parsed: &cli_args::Parsed) -> Option<Self> {
        let counts = parsed.value(COUNTS_FLAG).map(str::to_string);
        (parsed.has(RANK_FLAG) || counts.is_some()).then_some(Self { counts })
    }

    /// A usage error naming the first flag in `conflicts` that is present.
    pub(crate) fn refuse_with(&self, conflicts: &[(&str, bool)]) -> Result<(), String> {
        refuse("--rank-readings and --training-counts", conflicts)
    }

    /// The usage errors of ranking on `batch`: no `--analyses` to list readings in, flags that leave readings unlisted or change the grammar, and a counts file that is an output.
    pub(crate) fn check_batch(
        &self,
        parsed: &cli_args::Parsed,
        diagnostic: bool,
        analyses: Option<&str>,
        out: Option<&str>,
    ) -> Result<(), String> {
        if analyses.is_none() {
            return Err(cli_error::usage(
                "--rank-readings and --training-counts require --analyses: the TSV rows do not list readings",
            ));
        }
        let given = |flag| parsed.has(flag);
        self.refuse_with(&[
            ("--translate", given("--translate")),
            ("--lexicon", given("--lexicon")),
            ("--partials", given("--partials")),
            ("--without", given("--without")),
            ("a diagnostic run", diagnostic),
        ])?;
        self.distinct_from(&[out, analyses])
    }

    /// Refuses a counts file that is one of the files the run writes.
    pub(crate) fn distinct_from(&self, outputs: &[Option<&str>]) -> Result<(), String> {
        match self.counts.as_deref() {
            Some(counts) => counts_distinct_from(counts, outputs),
            None => Ok(()),
        }
    }

    /// The scorer over `grammar`, from `--training-counts` or else the pack's `TRNG` section; a refusal when neither exists, never an unranked run.
    pub(crate) fn ranker(
        &self,
        grammar: &Grammar,
        pack: Option<&PackTraining>,
    ) -> Result<Ranker, String> {
        let training = match (&self.counts, pack) {
            (Some(path), _) => {
                let bytes = read_counts(path)?;
                let stats: MorphemeStats = serde_json::from_slice(&bytes).map_err(|e| {
                    cli_error::bad_request(format!("invalid {COUNTS_FLAG} {path}: {e}"))
                })?;
                Training::load_for_grammar(grammar, &stats).map_err(|e| {
                    cli_error::bad_request(format!("{COUNTS_FLAG} {path} does not fit the grammar: {e}"))
                })?
            }
            (None, Some((bytes, max))) => load_pack_training_for_grammar(grammar, bytes, *max)
                .map_err(|mismatch| {
                    cli_error::bad_request(format!(
                        "{RANK_FLAG}: the pack's training counts do not fit its grammar ({}): {}",
                        mismatch.reason, mismatch.message
                    ))
                })?,
            (None, None) => {
                return Err(cli_error::bad_request(format!(
                    "{RANK_FLAG} needs training counts, and this grammar has none (no TRNG section in a .pgpack); pass {COUNTS_FLAG} <morpheme-stats.json>, or build the pack with `pangloss pack --training-counts`"
                )))
            }
        };
        Ok(Ranker { training })
    }
}

fn refuse(what: &str, conflicts: &[(&str, bool)]) -> Result<(), String> {
    match conflicts.iter().find(|(_, present)| *present) {
        Some((flag, _)) => Err(cli_error::usage(format!(
            "{what} cannot be combined with {flag}"
        ))),
        None => Ok(()),
    }
}

fn counts_limit() -> u64 {
    pg_pack::PackLimits::untrusted_native()
        .version
        .max_training_bytes
}

fn read_counts(path: &str) -> Result<Vec<u8>, String> {
    serve::read_bounded_pack_file(path, counts_limit())
        .map_err(|e| cli_error::bad_request(format!("{COUNTS_FLAG}: {e}")))
}

/// The `--result-cache` key token of a counts file: its content, so another file at the same path is another key.
pub(crate) fn counts_key_token(path: &str) -> Result<String, String> {
    let bytes = read_counts(path)?;
    Ok(format!(
        "{COUNTS_FLAG}=sha256:{}",
        stats_manifest::sha256_hex(&bytes)
    ))
}

/// A word's readings scored under the loaded counts.
pub(crate) struct Ranker {
    training: Training,
}

/// One word's scores, index-aligned with its readings, and the order to list them in.
pub(crate) struct Ranked {
    pub(crate) scores: Vec<Option<f64>>,
    pub(crate) order: Vec<usize>,
}

impl Ranker {
    pub(crate) fn rank(&self, analyses: &[WordAnalysis]) -> Ranked {
        let scores = reading_rank::shape_scores(&self.training, analyses);
        let order = reading_rank::rank_order(&scores);
        Ranked { scores, order }
    }
}

/// A grammar read from a `.pgpack`, with the counts it carries.
pub(crate) struct PackInput {
    grammar: Arc<Grammar>,
    metadata: TraceMetadata,
    training: Option<PackTraining>,
}

impl PackInput {
    pub(crate) fn open(path: &str) -> Result<Self, String> {
        let limits = pg_pack::PackLimits::untrusted_native();
        let bytes = serve::read_bounded_pack_file(path, limits.version.max_total_bytes)
            .map_err(cli_error::grammar_load_failed)?;
        let read = pg_pack::read_pack_with_limits(&bytes, limits)
            .map_err(|e| cli_error::grammar_load_failed(format!("invalid pack {path}: {e}")))?;
        let bundle = pg_service::decode_pack_bundle(&read, &limits).map_err(|e| {
            cli_error::grammar_load_failed(format!("invalid pack payload {path}: {e}"))
        })?;
        Ok(Self {
            grammar: bundle.grammar,
            metadata: bundle.trace_metadata,
            training: bundle
                .training_payload
                .map(|bytes| (bytes, bundle.max_training_bytes)),
        })
    }

    /// A usage error naming the first flag in `conflicts` that is present: a pack is a compiled grammar.
    pub(crate) fn refuse_with(conflicts: &[(&str, bool)]) -> Result<(), String> {
        refuse("a .pgpack grammar", conflicts)
    }

    /// A usage error for a `batch` flag that reads or changes the grammar's source, which a pack no longer has.
    pub(crate) fn refuse_in_batch(
        parsed: &cli_args::Parsed,
        diagnostic: bool,
    ) -> Result<(), String> {
        const SOURCE_FLAGS: [&str; 11] = [
            "--stats",
            "--cache",
            "--cache-dir",
            "--stats-manifest",
            "--lexicon",
            "--retire",
            "--without",
            "--morpher-settings",
            "--engine",
            "--screen-first",
            "--include-wfi-glosses",
        ];
        let mut conflicts: Vec<(&str, bool)> = SOURCE_FLAGS
            .iter()
            .map(|flag| (*flag, parsed.has(flag)))
            .collect();
        conflicts.push(("a diagnostic run", diagnostic));
        Self::refuse_with(&conflicts)
    }

    /// What `parse` loads: the grammar, its identity and its counts.
    pub(crate) fn for_parse(self) -> (Arc<Grammar>, TraceMetadata, Option<PackTraining>) {
        (self.grammar, self.metadata, self.training)
    }

    /// What `batch` loads: the grammar with no import warnings or stored analyses, since a pack has none, and its counts.
    pub(crate) fn for_batch(self) -> (LoadedGrammar, Option<PackTraining>) {
        let loaded = LoadedGrammar {
            grammar: self.grammar,
            warnings: Vec::new(),
            stored_analyses: Vec::new(),
            wordform_spellings: Default::default(),
            metadata: Some(self.metadata),
            stats_identity: LoadedStatsIdentity::None,
            substrate: Default::default(),
        };
        (loaded, self.training)
    }
}

/// `reading:` lines for `parse`: each reading's score (`-` when it has none) and gloss, best first.
pub(crate) fn print_reading_lines(
    grammar: &Grammar,
    analyses: &[WordAnalysis],
    ranked: &Ranked,
    word: &str,
) {
    for &index in &ranked.order {
        let score = ranked.scores[index]
            .and_then(serde_json::Number::from_f64)
            .map_or_else(|| "-".to_string(), |number| number.to_string());
        let bundle = pg_realize::gloss_bundle(grammar, &analyses[index]);
        println!("reading:\t{score}\t{}", pg_realize::leipzig(&bundle, word));
    }
}

/// A usage error when the counts file is, by name or by hard link, one of the files the run writes.
pub(crate) fn counts_distinct_from(counts: &str, outputs: &[Option<&str>]) -> Result<(), String> {
    let key = |path: &str| crate::path_key(std::path::Path::new(path));
    let counts_key = key(counts);
    match outputs
        .iter()
        .flatten()
        .find(|path| crate::same_path(&counts_key, &key(path)))
    {
        Some(path) => Err(cli_error::usage(format!(
            "--training-counts {counts} is also an output ({path}); the run would overwrite its counts"
        ))),
        None => Ok(()),
    }
}
