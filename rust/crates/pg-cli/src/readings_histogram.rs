//! `pangloss readings-histogram`: how many words have 0, 1, 2, ... Readings in a `batch` TSV (#396).

use std::collections::BTreeMap;
use std::fs;

/// The values of the status field; a tab inside a word shifts the fields and breaks this.
const STATUSES: [&str; 7] = [
    "ok",
    "CAP",
    "MEMCAP",
    "TIMEOUT",
    "SKIPPED",
    crate::batch_stream::SCREENED,
    crate::batch_stream::NOT_PARSED,
];

/// Words per Reading count among `ok` words, and the words left out because they did not finish `ok`.
#[derive(Debug, Default, PartialEq, Eq)]
struct Histogram {
    /// Reading count to number of `ok` words with that many Readings; 0 is a word with no analysis.
    by_readings: BTreeMap<usize, usize>,
    /// Words whose status is not `ok`, by status: their signature is partial or absent, so they are not binned.
    not_ok: BTreeMap<String, usize>,
}

/// The Readings in a signature: `-` is none, otherwise one per `;`-separated entry, repeats included (`result_signature` never dedupes).
fn reading_count(signature: &str) -> usize {
    if signature == "-" {
        0
    } else {
        signature.split(';').count()
    }
}

fn tally(text: &str, path: &str) -> Result<(Histogram, usize), String> {
    let mut histogram = Histogram::default();
    let mut words = 0;
    for line in text.lines() {
        let fields: Vec<&str> = line.split('\t').collect();
        // A `STARTED` sentinel or any shorter line is not a result row.
        if fields.len() < 5 {
            continue;
        }
        if !STATUSES.contains(&fields[3]) {
            return Err(format!("{path}: a row has an unexpected shape"));
        }
        words += 1;
        // A screened word has no reading, which the screen proved without a parse.
        if fields[3] == "ok" || fields[3] == crate::batch_stream::SCREENED {
            *histogram
                .by_readings
                .entry(reading_count(fields[4]))
                .or_default() += 1;
        } else {
            *histogram.not_ok.entry(fields[3].to_string()).or_default() += 1;
        }
    }
    if words == 0 {
        return Err(format!("{path}: no result rows"));
    }
    Ok((histogram, words))
}

pub(crate) fn run_readings_histogram(args: &[String]) -> Result<(), String> {
    let cli = crate::cli_args::parse("readings-histogram", args)?;
    let json = cli.has("--json");
    let path = &cli.positionals()[0];
    let grammar_path = cli.value("--grammar");
    let limit = match cli.value("--limit") {
        Some(v) => Some(
            v.parse::<usize>()
                .map_err(|_| crate::cli_args::usage("--limit must be a non-negative integer"))?,
        ),
        None => None,
    };
    if limit.is_some() && grammar_path.is_none() {
        return Err(crate::cli_args::usage(
            "--limit lists words of the --grammar report; pass --grammar <grammar>",
        ));
    }
    let text = fs::read_to_string(path).map_err(|e| format!("read {path}: {e}"))?;
    let (histogram, words) = tally(&text, path)?;
    let objects = match &grammar_path {
        Some(grammar_path) => {
            let (grammar, warnings) = crate::load_grammar(grammar_path)?;
            crate::grammar_health::echo_load_warnings(&warnings);
            let resolver = objects::Resolver::new(&grammar);
            Some(objects::facts(
                &text,
                &resolver,
                limit.unwrap_or(objects::DEFAULT_LIMIT),
            ))
        }
        None => None,
    };
    if json {
        let mut doc = serde_json::json!({
            "schema": crate::formats::READINGS_HISTOGRAM.schema,
            "schemaVersion": crate::formats::READINGS_HISTOGRAM.schema_version,
            "words": words,
            "readings": histogram.by_readings.iter().map(|(n, c)| serde_json::json!({"readings": n, "words": c})).collect::<Vec<_>>(),
            "notOk": histogram.not_ok,
        });
        if let Some(facts) = &objects {
            doc["shapes"] = facts
                .shapes
                .iter()
                .map(|(shape, n)| serde_json::json!({"shape": shape, "readings": n}))
                .collect();
            doc["multiReadingWords"] = facts.multi_reading_words.into();
            doc["truncated"] = (facts.words.len() < facts.multi_reading_words).into();
            doc["extraReadings"] = facts.words.clone().into();
        }
        println!("{doc}");
    } else {
        println!("readings\twords");
        for (readings, count) in &histogram.by_readings {
            println!("{readings}\t{count}");
        }
        for (status, count) in &histogram.not_ok {
            println!("{status}\t{count}");
        }
        if let Some(facts) = &objects {
            println!("shape\treadings");
            for (shape, count) in &facts.shapes {
                println!("{shape}\t{count}");
            }
            println!("word\treading\tshape\tadded\tmissing");
            for word in &facts.words {
                for (i, reading) in word["readings"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .enumerate()
                {
                    let list = |key: &str| {
                        reading[key]
                            .as_array()
                            .map(|a| {
                                a.iter()
                                    .filter_map(|t| t.as_str())
                                    .collect::<Vec<_>>()
                                    .join("+")
                            })
                            .unwrap_or_default()
                    };
                    println!(
                        "{}\t{}\t{}\t{}\t{}",
                        word["word"].as_str().unwrap_or(""),
                        i,
                        reading["shape"].as_str().unwrap_or(""),
                        list("added"),
                        list("missing")
                    );
                }
            }
            if facts.words.len() < facts.multi_reading_words {
                println!(
                    "listed {} of {} words with several Readings; --limit N lists more",
                    facts.words.len(),
                    facts.multi_reading_words
                );
            }
        }
    }
    Ok(())
}

mod objects;

#[cfg(test)]
mod tests;
