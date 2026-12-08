//! Recall of the cascade probe and the lazy screen against plain HermitCrab on a real grammar (ADR 0017); ignored, reads local files.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use pg_foma::cascade_intersect::build_cascade;
use pg_foma_runtime::cascade::analyzer::CascadeAnalyzer;
use pg_foma_runtime::cascade::product::{Outcome, Product, ProductScratch, Request};
use pg_foma_runtime::cascade::readout::{self, ReadoutBudget, ReadoutMode};
use pg_foma_runtime::cascade::screen::{Screen, ScreenCaps, Screened};
use pg_foma_runtime::cascade::{BuildMeter, ReduceCaps, Reduction};
use pg_foma_runtime::pin_confirm::{confirm_pin_groups, PinGroup};
use pg_grammar::model::Grammar;
use pg_parse::{AnalysisIdentity, Morpher, ParseOptions, WordAnalysis};
use serde_json::{json, Value};

fn sets_of(analyses: &[WordAnalysis], g: &Grammar) -> BTreeSet<Vec<String>> {
    analyses
        .iter()
        .filter_map(|a| AnalysisIdentity::project(a, g).ok())
        .map(|id| {
            let mut v: Vec<String> = id.morphemes.iter().map(|m| format!("{m:?}")).collect();
            v.sort();
            v
        })
        .collect()
}

enum Probe {
    Yes(PinGroup),
    No,
    Undecided(String),
}

fn probe(analyzer: &CascadeAnalyzer, g: &Grammar, word: &str) -> Probe {
    let surface = g.strata.last().unwrap();
    let table = &g.char_tables[surface.table.0 as usize];
    if pg_grammar::segment::segment(table, word).is_err() {
        return Probe::No;
    }
    let layers = analyzer.layers();
    let tokens: Result<Vec<_>, char> = pg_grammar::nfd::nfd(word)
        .chars()
        .map(|c| layers.char_ids.get(&c).copied().ok_or(c))
        .collect();
    let Ok(tokens) = tokens else {
        return Probe::Undecided("construct.unknown-character".into());
    };
    let refs = layers.layer_refs();
    let product = Product::new(&refs).expect("one alphabet");
    let mut scratch = ProductScratch::new(product.layer_count());
    match product.run(&mut scratch, &Request::new(&tokens, 0)) {
        Outcome::Incomplete { stop, .. } => Probe::Undecided(format!("budget.{stop:?}")),
        Outcome::Complete { graph, .. } => {
            match readout::read_out(&graph, ReadoutBudget::default(), ReadoutMode::Single) {
                readout::Readout::Incomplete { stop, .. } => {
                    Probe::Undecided(format!("budget.{stop:?}"))
                }
                readout::Readout::BadTag(b) => Probe::Undecided(format!("fault.{b:?}")),
                readout::Readout::Complete { groups, .. } => match groups.first() {
                    None => Probe::No,
                    Some(gr) => Probe::Yes(PinGroup {
                        roots: gr.roots.iter().copied().collect(),
                        rules: gr.rules.iter().copied().collect(),
                    }),
                },
            }
        }
    }
}

fn screen_word(
    analyzer: &CascadeAnalyzer,
    g: &Grammar,
    screen: &mut Screen,
    word: &str,
) -> Screened {
    let surface = g.strata.last().unwrap();
    let table = &g.char_tables[surface.table.0 as usize];
    if pg_grammar::segment::segment(table, word).is_err() {
        return Screened::No;
    }
    let ids = &analyzer.layers().char_ids;
    let tokens: Option<Vec<u32>> = pg_grammar::nfd::nfd(word)
        .chars()
        .map(|c| ids.get(&c).copied())
        .collect();
    match tokens {
        Some(t) => screen.screen(&t),
        None => Screened::Undecided(
            pg_foma_runtime::cascade::screen::ScreenReason::TokenOutsideAlphabet,
        ),
    }
}

fn load_average() -> String {
    std::fs::read_to_string("/proc/loadavg")
        .unwrap_or_default()
        .trim()
        .to_string()
}

#[test]
#[ignore = "reads a local grammar and word list (samples/data); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-foma-backend -Filter sena_recall_against_hc"]
fn sena_recall_against_hc() {
    let (Ok(xml), Ok(words), Ok(out)) = (
        std::env::var("PG_CASCADE_XML"),
        std::env::var("PG_CASCADE_WORDS"),
        std::env::var("PG_CASCADE_OUT"),
    ) else {
        return;
    };
    let text = std::fs::read_to_string(&xml).unwrap();
    let grammar: &'static std::sync::Arc<Grammar> = Box::leak(Box::new(std::sync::Arc::new(
        pg_grammar::load(&text).unwrap(),
    )));
    let list: Vec<String> = std::fs::read_to_string(&words)
        .unwrap()
        .lines()
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();

    let built = Instant::now();
    let mut meter = BuildMeter::default_limits();
    let (layers, _) =
        build_cascade(grammar, false, &mut meter).unwrap_or_else(|e| panic!("{}", e.text()));
    let build_ms = built.elapsed().as_millis() as u64;
    let analyzer = CascadeAnalyzer::new(layers);
    // the screen runs over the reduced layers (#669); PG_SCREEN_RAW=1 runs it over the raw ones
    let reduce_t = Instant::now();
    let reduced = analyzer.layers().screen_layers(ReduceCaps::default());
    let reduce_ms = reduce_t.elapsed().as_millis() as u64;
    let kinds: Vec<&str> = reduced
        .layers()
        .iter()
        .map(|l| match l.reduction() {
            Reduction::Minimal => "minimal",
            Reduction::Quotient => "quotient",
            Reduction::Raw => "raw",
        })
        .collect();
    let refs = if std::env::var("PG_SCREEN_RAW").is_ok() {
        analyzer.layers().layer_refs()
    } else {
        reduced.refs()
    };
    let mut screen = Screen::new(&refs, ScreenCaps::default());
    // the screen alone: first pass cold, second pass warm, no HC in between
    let load_before = load_average();
    let t = Instant::now();
    for w in &list {
        let _ = screen_word(&analyzer, grammar, &mut screen, w);
    }
    let screen_cold_us = t.elapsed().as_micros() / list.len().max(1) as u128;
    let t = Instant::now();
    for w in &list {
        let _ = screen_word(&analyzer, grammar, &mut screen, w);
    }
    let screen_warm_ns = t.elapsed().as_nanos() / list.len().max(1) as u128;
    let load_after = load_average();
    let screen_stats = screen.stats();
    let (mut s_yes, mut s_no, mut s_mismatch, mut s_loss) = (0u64, 0u64, 0u64, 0u64);
    let mut s_undecided: std::collections::BTreeMap<String, u64> = Default::default();
    let morpher =
        Morpher::new(grammar.clone(), 20_000_000).with_word_timeout(Some(Duration::from_secs(120)));

    let (mut yes, mut no) = (0u64, 0u64);
    let mut undecided: std::collections::BTreeMap<String, u64> = Default::default();
    let (mut hc_parsed, mut hc_rejected, mut hc_incomplete) = (0u64, 0u64, 0u64);
    let (mut over_yes, mut over_sets) = (0u64, 0u64);
    let (mut cascade_us, mut hc_us, mut confirm_us) = (0u128, 0u128, 0u128);
    let (mut judged, mut set_checks) = (0u64, 0u64);
    let mut losses: Vec<Value> = Vec::new();

    for word in &list {
        let t = Instant::now();
        let p = probe(&analyzer, grammar, word);
        cascade_us += t.elapsed().as_micros();
        let sc = screen_word(&analyzer, grammar, &mut screen, word);
        let t = Instant::now();
        let hc = morpher.parse_word_opts(word, &ParseOptions::default());
        hc_us += t.elapsed().as_micros();
        if hc.timed_out || hc.capped || hc.word_mem_capped || hc.capture_capped {
            hc_incomplete += 1;
            continue;
        }
        judged += 1;
        match (&sc, &p) {
            (Screened::Yes, Probe::Yes(_)) | (Screened::No, Probe::No) => {}
            (Screened::Undecided(_), _) | (_, Probe::Undecided(_)) => {}
            _ => s_mismatch += 1,
        }
        match sc {
            Screened::Yes => s_yes += 1,
            Screened::No => {
                s_no += 1;
                if !hc.structured.is_empty() {
                    s_loss += 1;
                }
            }
            Screened::Undecided(r) => *s_undecided.entry(r.code().into()).or_default() += 1,
        }
        let hc_sets = sets_of(&hc.structured, grammar);
        let hc_nonempty = !hc.structured.is_empty();
        if hc_nonempty {
            hc_parsed += 1;
        } else {
            hc_rejected += 1;
        }
        let show = |s: &BTreeSet<Vec<String>>| -> Vec<Vec<String>> { s.iter().cloned().collect() };
        match p {
            Probe::No => {
                no += 1;
                if hc_nonempty {
                    losses.push(json!({"wordform": word, "kind": "no-on-hc-parse",
                        "hc_sets": show(&hc_sets), "cascade_sets": []}));
                }
            }
            Probe::Undecided(r) => *undecided.entry(r).or_default() += 1,
            Probe::Yes(group) => {
                yes += 1;
                if !hc_nonempty {
                    over_yes += 1;
                    continue;
                }
                set_checks += 1;
                let t = Instant::now();
                let budget = morpher.word_budget();
                let confirmed = confirm_pin_groups(grammar, &morpher, word, &[group], &budget);
                confirm_us += t.elapsed().as_micros();
                if confirmed.incomplete() {
                    *undecided.entry("confirm.incomplete".into()).or_default() += 0;
                    continue;
                }
                let got = sets_of(
                    &confirmed
                        .analyses
                        .iter()
                        .map(|(a, _, _)| a.clone())
                        .collect::<Vec<_>>(),
                    grammar,
                );
                if !hc_sets.is_subset(&got) {
                    losses.push(json!({"wordform": word, "kind": "yes-missing-hc-set",
                        "hc_sets": show(&hc_sets), "cascade_sets": show(&got)}));
                }
                if !got.is_subset(&hc_sets) {
                    over_sets += 1;
                }
            }
        }
    }
    let n = judged.max(1) as u128;
    let summary = json!({
        "grammar": xml, "wordlist": words, "distinct_wordforms": list.len(),
        "judged": judged, "hc_incomplete_excluded": hc_incomplete,
        "hc_parsed": hc_parsed, "hc_rejected": hc_rejected,
        "cascade": {"yes": yes, "no": no, "undecided_by_reason": undecided,
                    "undecided_total": undecided.values().sum::<u64>()},
        "set_checks_on_yes_with_hc_parse": set_checks,
        "over_report": {"yes_where_hc_rejects": over_yes, "yes_with_sets_beyond_hc": over_sets},
        "losses": losses, "loss_count": losses.len(),
        "screen": {"yes": s_yes, "no": s_no, "undecided_by_reason": s_undecided,
                   "yes_no_mismatches_vs_probe": s_mismatch, "no_on_hc_parse_losses": s_loss,
                   "cold_us_per_wordform": screen_cold_us, "warm_ns_per_wordform": screen_warm_ns,
                   "load_before": load_before, "load_after": load_after,
                   "table_bytes": screen_stats.table_bytes, "preimages": screen_stats.preimages,
                   "cycle_skips": screen_stats.cycle_skips, "peak_states": screen_stats.peak_states,
                   "steps": screen_stats.steps},
        "build_ms": build_ms,
        "screen_layer_reduction": {"ms": reduce_ms, "kinds": kinds,
            "raw_screen": std::env::var("PG_SCREEN_RAW").is_ok()},
        "run_us_per_wordform": {"cascade_probe": cascade_us / n, "hc": hc_us / n,
                                "confirm_of_yes_with_hc_parse": confirm_us / set_checks.max(1) as u128},
    });
    std::fs::write(&out, serde_json::to_string_pretty(&summary).unwrap()).unwrap();
}
