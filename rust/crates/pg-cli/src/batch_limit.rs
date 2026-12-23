//! `batch --max-words N|all`: how many words a run may parse, and the flags a limit refuses (docs/formats/batch-tsv.md).

use crate::cli_args::Parsed;
use crate::cli_error;

/// Flags whose output needs the parse of every word, or measures it, with why.
const REFUSED: &[(&str, &str)] = &[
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
        "replayed rows cost no parse, so the cache cannot count the limit",
    ),
    (
        "--cost-column",
        "a word that is not parsed has no parse cost",
    ),
    (
        "--work-columns",
        "a word that is not parsed has no parse work",
    ),
];

/// The most words the run may parse, `None` for all; checked before anything is read or written.
pub(crate) fn max_words(parsed: &Parsed) -> Result<Option<usize>, String> {
    let Some(value) = parsed.value("--max-words") else {
        return Ok(None);
    };
    if value == "all" {
        return Ok(None);
    }
    let limit = value
        .parse::<usize>()
        .ok()
        .filter(|n| *n > 0)
        .ok_or_else(|| {
            cli_error::usage(format!(
                "invalid --max-words {value:?} (expected a number of words from 1, or all)"
            ))
        })?;
    let check = (parsed.value("--screen-first") == Some("check")).then_some((
        "--screen-first check",
        "check mode verifies the screen by parsing every word",
    ));
    let refused = REFUSED.iter().find(|(flag, _)| parsed.has(flag)).copied();
    match check.or(refused) {
        Some((flag, why)) => Err(cli_error::usage(format!(
            "--max-words {limit} cannot be combined with {flag}: {why}"
        ))),
        None => Ok(Some(limit)),
    }
}
