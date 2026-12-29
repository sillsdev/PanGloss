//! The stop at `maxSuggestions` against a search that never stops: for random valid weights files, with and without counts and a costTable, the answer that stops early is the answer of the search that cannot, order and cost included. A failure prints the seed and the file.

use pg_parse::EngineConfig;
use serde_json::{json, Value};

use crate::suggest_weights::tests::NO_EARLY_STOP;
use crate::{CallCtx, CancelToken, Op, Request, Session};

const DEFAULT: &str = include_str!("../../weights/default.toml");
const SEEDS: u64 = 150;

fn session() -> Session {
    let project =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/screen-no-guess.fwdata");
    let loaded = pg_load::load(
        pg_load::Source::Path(&project),
        &pg_load::LoadOptions::default(),
    )
    .unwrap();
    let snapshot = loaded
        .snapshot
        .expect("a FieldWorks load returns its snapshot");
    let metadata = crate::rich_trace::metadata_from_snapshot(snapshot, "fwdata");
    let source = crate::session::GrammarSource {
        semantic_hash: metadata.grammar_hash.clone().expect("a snapshot hashes"),
        writing_system_digest: metadata.writing_system_digest.clone(),
    };
    let session = Session::open(
        loaded.grammar,
        source,
        EngineConfig::cli(),
        crate::session::LoadReport {
            metadata,
            ..Default::default()
        },
    );
    session.screen(&pg_cascade::Interrupt::never()).unwrap();
    session
}

fn ask_with_deadline(session: &Session, op: &str, fields: Value, without_deadline: bool) -> Value {
    let mut line = fields;
    line["id"] = json!("p");
    line["op"] = json!(op);
    let response = match Request::from_value(line) {
        Ok(mut request) => {
            if without_deadline {
                // Set after parsing, which holds callers to 10 s: load must not turn a stop-at-max check into a deadline stop.
                if let Op::Suggest(suggest) = &mut request.op {
                    suggest.timeout_ms = Some(365 * 24 * 60 * 60 * 1_000);
                }
            }
            crate::handle(
                session,
                request,
                &CallCtx {
                    cancel: &CancelToken::new(),
                    marks: None,
                },
            )
        }
        Err(refused) => *refused,
    };
    serde_json::to_value(response).unwrap()
}

fn ask(session: &Session, op: &str, fields: Value) -> Value {
    ask_with_deadline(session, op, fields, false)
}

fn ask_without_deadline(session: &Session, op: &str, fields: Value) -> Value {
    ask_with_deadline(session, op, fields, true)
}

/// xorshift64*: the seed is the whole state.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn pick<'a>(&mut self, of: &[&'a str]) -> &'a str {
        of[(self.next() % of.len() as u64) as usize]
    }
}

/// `text` with the first line `key = ...` given the value.
fn set(text: &str, key: &str, value: &str) -> String {
    let prefix = format!("{key} = ");
    let mut done = false;
    text.lines()
        .map(|line| {
            if !done && line.starts_with(&prefix) {
                done = true;
                format!("{prefix}{value}")
            } else {
                line.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn weights(rng: &mut Rng) -> String {
    let mut text = DEFAULT.to_string();
    let costs = ["0.0", "0.25", "1.0", "50.0", "100.0"];
    for key in ["sub", "ins", "del", "trans"] {
        text = set(&text, key, rng.pick(&costs));
    }
    for key in ["case", "diacritic", "script"] {
        text = set(&text, key, rng.pick(&["0.0", "0.5", "1.0", "100.0"]));
    }
    text = set(
        &text,
        "edit1_offset",
        rng.pick(&["0.0", "1.0", "50.0", "5000.0"]),
    );
    text = set(
        &text,
        "edit2_offset",
        rng.pick(&["0.0", "2.0", "101.0", "101.0", "5000.0"]),
    );
    text = set(
        &text,
        "units_per_nat",
        rng.pick(&["0.0", "0.1", "0.1", "1.0", "10.0"]),
    );
    text = set(
        &text,
        "attested_word_weight",
        rng.pick(&["0.0", "0.0", "0.662", "25.0", "100.0"]),
    );
    text = set(
        &text,
        "doc_word_weight",
        rng.pick(&["0.0", "0.0", "0.032", "25.0", "100.0"]),
    );
    set(&text, "scale", rng.pick(&["1.0", "1.0", "0.5", "2.0"]))
}

fn table(rng: &mut Rng) -> Value {
    let mut cost = || {
        rng.pick(&["0.0", "1.0", "99.0", "99.0", "99.0"])
            .parse::<f64>()
            .unwrap()
    };
    let (mut sub, mut ins, mut del, trans, mut dx, mut xa) =
        (cost(), cost(), cost(), cost(), cost(), cost());
    // One seed in three prices a deletion at the top and everything else at nothing: `dax` to `da` is dear and to `dada` is cheap.
    if rng.next().is_multiple_of(3) {
        (sub, ins, del, dx, xa) = (0.0, 0.0, 99.0, 0.0, 0.0);
    }
    json!({"schema": "pangloss.costTable", "schemaVersion": 1, "id": "t", "version": "1", "source": "user",
        "defaultCosts": {"sub": sub, "ins": ins, "del": del, "trans": trans},
        "sub": {"d": {"x": dx}}, "ins": {"x": xa}})
}

/// Every group's suggestions as (word, cost), with the words of the last cost left out when that many tie: within one stage a search that reaches `maxSuggestions` keeps the first it found of equal-cost words, as main does, so only the costs of that tie are the answer.
fn suggestions(reply: &Value) -> Value {
    assert_eq!(reply["op"], "suggest", "{reply}");
    reply["results"]
        .as_array()
        .expect("results")
        .iter()
        .map(|group| {
            let list = group["suggestions"].as_array().cloned().unwrap_or_default();
            let last = list.last().map(|s| s["cost"].clone());
            list.into_iter()
                .map(|s| {
                    if Some(&s["cost"]) == last.as_ref() {
                        json!({"cost": s["cost"]})
                    } else {
                        json!({"cost": s["cost"], "word": s["word"]})
                    }
                })
                .collect::<Value>()
        })
        .collect()
}

#[test]
fn stopping_at_max_gives_the_answer_of_a_search_that_cannot_stop() {
    let session = session();
    let mut stopped_early = 0;
    let mut two_beat_one = 0usize;
    for seed in 1..=SEEDS {
        let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        let file = weights(&mut rng);
        let costed = rng.next().is_multiple_of(2);
        let counted = rng.next().is_multiple_of(2);
        if counted {
            // Each word is a text of its own, so its count is its number of texts: a spread wide enough to move a word across an edit tier at a high `units_per_nat`.
            let (many, few) = (
                (rng.next() % 60) as usize + 1,
                (rng.next() % 3) as usize + 1,
            );
            let mut texts: Vec<&[u8]> = vec![b"dada"; many];
            texts.extend(vec![b"da".as_slice(); few]);
            let doc = crate::morpheme_stats::count_texts(&session, texts, 1).unwrap();
            let mut training = crate::morpheme_stats::Training::load(&session, &doc).unwrap();
            if rng.next().is_multiple_of(2) {
                let hi = *["1", "500", "5000", "50000"][(rng.next() % 4) as usize]
                    .parse::<u32>()
                    .as_ref()
                    .unwrap();
                let wc =
                    crate::ranking::SurfaceWordCounts::from_entries([("dada", hi), ("da", 1u32)]);
                training = training.with_word_counts(std::sync::Arc::new(wc));
            }
            session.replace_training_of(0, Some(training));
        } else {
            ask(&session, "morphemeStats", json!({"clear": true}));
        }
        let doc_counted = rng.next().is_multiple_of(2);
        let doc_id = if doc_counted {
            let hi = *["1", "50", "500", "5000"][(rng.next() % 4) as usize]
                .parse::<u32>()
                .as_ref()
                .unwrap();
            let mut doc_words: Vec<&str> = vec!["dada"; hi as usize];
            doc_words.push("da");
            let res = ask(
                &session,
                "documentStats",
                json!({
                    "documentId": "prop-doc",
                    "replace": doc_words.join(" "),
                    "maxChecks": 0,
                }),
            );
            assert_eq!(res["type"], "result", "{res}");
            Some("prop-doc")
        } else {
            ask(
                &session,
                "documentStats",
                json!({"documentId": "prop-doc", "close": true}),
            );
            None
        };
        for word in ["dax", "dadax", "dxda", "xada", "ada"] {
            for max in [1u64, 2] {
                let mut request =
                    json!({"word": word, "maxSuggestions": max, "suggestWeights": file});
                if let Some(id) = doc_id {
                    request["documentId"] = json!(id);
                }
                if costed {
                    request["costTable"] = table(&mut rng);
                }
                let stops = ask_without_deadline(&session, "suggest", request.clone());
                NO_EARLY_STOP.with(|flag| flag.set(true));
                let never = ask_without_deadline(&session, "suggest", request.clone());
                NO_EARLY_STOP.with(|flag| flag.set(false));
                let stops_group = &stops["results"][0];
                let never_group = &never["results"][0];
                let stops_list = stops_group["suggestions"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default();
                let never_list = never_group["suggestions"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default();
                let clean_skip = stops_group["complete"] == true
                    && !stops_list.is_empty()
                    && (stops_list.len() as u64) < max
                    && never_list.len() > stops_list.len();
                if clean_skip {
                    // Tier-confidence early stop may omit only strictly costlier edit-2 words.
                    let worst_kept = stops_list
                        .iter()
                        .filter_map(|s| s["cost"].as_f64())
                        .fold(0.0f64, f64::max);
                    assert_eq!(
                        stops_list,
                        never_list[..stops_list.len()],
                        "seed {seed}, counts {counted}, doc_counts {doc_counted}, request {request}\nstops {stops}\nnever {never}\nweights:\n{file}"
                    );
                    for dropped in &never_list[stops_list.len()..] {
                        assert_eq!(
                            dropped["edits"].as_u64(),
                            Some(2),
                            "seed {seed}, dropped non-edit2 {dropped}\nstops {stops}\nnever {never}\nweights:\n{file}"
                        );
                        assert!(
                            dropped["cost"].as_f64().unwrap() > worst_kept,
                            "seed {seed}, dropped costlier/equal {dropped} vs worst_kept {worst_kept}\nstops {stops}\nnever {never}\nweights:\n{file}"
                        );
                    }
                } else {
                    assert_eq!(
                        suggestions(&stops),
                        suggestions(&never),
                        "seed {seed}, counts {counted}, doc_counts {doc_counted}, request {request}\nstops {stops}\nnever {never}\nweights:\n{file}"
                    );
                }
                if counted || doc_counted {
                    let edits: Vec<u64> = stops["results"][0]["suggestions"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|s| s["edits"].as_u64())
                        .collect();
                    two_beat_one += usize::from(edits.windows(2).any(|w| w[0] > w[1]));
                }
                stopped_early +=
                    usize::from(stops["results"][0]["stopReason"] == "max_suggestions");
            }
        }
    }
    assert!(
        two_beat_one > 0,
        "no counted request ranked a two-edit word ahead of a one-edit word"
    );
    assert!(
        stopped_early > 0,
        "no request stopped early: the property saw nothing"
    );
}
