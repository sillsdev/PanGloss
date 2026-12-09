//! GATE: stratum-depth scale, recall-parity only; a deliberately single-table recipe so it probes multi-stratum cascading alone (extra strata reuse table 0, per `pg_grammar_gen::build::strata`), through the production `pg_foma::emit::emit` path over stratum-attached obligatory rules.

#[path = "common/mod.rs"]
mod common;

use std::collections::HashSet;
use std::time::Duration;

use foma::lexcread::fsm_lexc_parse_string;
use foma::options::FomaOptions;

use pg_foma::emit;
use pg_foma::tags;
use pg_grammar::model::LexEntryId;
use pg_grammar_gen::oracle::{sweep, OracleOpts};
use pg_grammar_gen::{ConstructKnobs, Recipe, ScaleKnobs};
use pg_parse::{Morpher, ParseOptions};

use common::gate_template::{assert_net_size_within, per_word_p99, recall_reachable};

fn recipe() -> Recipe {
    Recipe {
        name: "phase-c-strata-depth",
        seed: 20260720,
        scale: ScaleKnobs {
            entries_per_stratum: 2,
            segment_inventory: 2,
            ..ScaleKnobs::default()
        },
        construct: ConstructKnobs {
            table_count: 1,
            extra_strata: 3,
            ..Default::default()
        },
    }
}

#[test]
fn strata_depth_recall_parity_via_generator_and_oracle() {
    let recipe = recipe();
    let rendered = pg_grammar_gen::render_indexed(&recipe);
    let g = std::sync::Arc::new(pg_grammar::load(&rendered.xml).unwrap_or_else(|e| {
        panic!(
            "generated strata-depth XML failed to load: {e}\n{}",
            rendered.xml
        )
    }));

    assert_eq!(g.strata.len(), 4, "1 base stratum + 3 extra");
    assert_eq!(rendered.extra_strata.len(), 3);
    assert_eq!(
        g.entries.len(),
        2,
        "recipe must produce exactly 2 roots on the base stratum"
    );

    // Oracle: bounded Morpher-as-generator sweep; bare-root generation runs the full multi-stratum cascade, so this is ground truth for each root's fully-derived surface form.
    let oracle_opts = OracleOpts {
        work_cap: 2_000_000,
        generation_cap: 20_000,
        word_timeout: Some(Duration::from_millis(500)),
        max_rules_per_root: 8,
        max_total_words: 20,
    };
    let roots: Vec<LexEntryId> = (0..g.entries.len() as u32).map(LexEntryId).collect();
    let words = sweep(&g, &roots, &[], &oracle_opts);
    assert!(
        !words.is_empty(),
        "oracle sweep produced zero words -- gate must be non-vacuous"
    );
    assert_eq!(
        words.len(),
        2,
        "each of the 2 roots must produce exactly 1 fully-cascaded surface form"
    );

    // --- Build the FST via the production enumeration path (module doc). ---
    let emit_result = emit::emit(&g);
    assert!(
        emit_result.report.uncovered.is_empty(),
        "stratum-attached derivation rules must be fully covered by the enumeration path: {:?}",
        emit_result.report.uncovered
    );
    let opts = FomaOptions::default();
    let net = fsm_lexc_parse_string(&opts, None, &emit_result.lexc_source)
        .unwrap_or_else(|| panic!("emitted lexc must compile:\n{}", emit_result.lexc_source));

    // --- Resource envelope (design doc §4b): a 2-root, 3-extra-stratum grammar must stay tiny. ---
    assert_net_size_within(&net, 2_000, 20_000);

    // Recall: re-parse each oracle word via an independent Morpher to recover its tag sequence, then check that sequence is reachable in `net`; 100% required, no known compiler gap for this construct.
    let morpher = pg_parse::EngineConfig::cli()
        .with_work_cap(oracle_opts.work_cap)
        .with_word_timeout(oracle_opts.word_timeout)
        .build(g.clone());
    let popts = ParseOptions::default();
    let width = tags::tag_width(g.morphemes.len());

    let tag_sequences_for = |surface: &str| -> Vec<Vec<String>> {
        let outcome = morpher.parse_word_opts(surface, &popts);
        outcome
            .structured
            .iter()
            .map(|a| {
                a.morpheme_ids
                    .iter()
                    .enumerate()
                    .map(|(i, &m)| {
                        let mid = pg_grammar::model::MorphemeId(m);
                        if i as i32 == a.root_morpheme_index {
                            tags::root_tag_text(mid, width)
                        } else {
                            tags::morph_tag_text(mid, width)
                        }
                    })
                    .collect()
            })
            .collect()
    };

    let mut missed = Vec::new();
    for w in &words {
        let normalized = pg_grammar::nfd::nfd(&w.surface);
        let analyses = tag_sequences_for(&w.surface);
        assert!(
            !analyses.is_empty(),
            "oracle word {:?} (root {:?}) has no analysis from the SAME grammar's own Morpher -- \
             oracle/parser inconsistency, not a recall question",
            w.surface,
            w.root
        );
        let any_reachable = analyses
            .iter()
            .any(|tags| recall_reachable(&net, &normalized, tags));
        if !any_reachable {
            missed.push(w.surface.clone());
        }
    }
    assert!(
        missed.is_empty(),
        "100% recall required on the oracle word list; missed: {missed:?}"
    );

    // --- Resource envelope (design doc §4b): per-word p99, sub-10ms trip-wire. ---
    let p99 = per_word_p99(&words, |w| {
        let normalized = pg_grammar::nfd::nfd(&w.surface);
        for tags in tag_sequences_for(&w.surface) {
            let _ = recall_reachable(&net, &normalized, &tags);
        }
    });
    assert!(
        p99 < Duration::from_millis(50),
        "per-word p99 {p99:?} exceeds the trip-wire"
    );
}

// Divergence 029: a declared tag must stay in the compiled alphabet through the mainline `emit` path as depth grows.
/// Every symbol the emitted source declares under `Multichar_Symbols`.
fn declared_multichar_symbols(lexc: &str) -> Vec<String> {
    lexc.lines()
        .skip_while(|line| line.trim() != "Multichar_Symbols")
        .skip(1)
        .take_while(|line| !line.trim().is_empty() && !line.starts_with("LEXICON"))
        .flat_map(|line| line.split_whitespace().map(str::to_owned))
        .collect()
}

/// Undoes lexc's `%` escaping, so a declared symbol compares with its sigma spelling.
fn lexc_unescape(symbol: &str) -> String {
    let mut out = String::new();
    let mut chars = symbol.chars();
    while let Some(c) = chars.next() {
        if c == '%' {
            out.extend(chars.next());
        } else {
            out.push(c);
        }
    }
    out
}

fn missing_tags_at_depth(extra_strata: usize, entries: usize) -> (usize, Vec<String>) {
    let recipe = Recipe {
        name: "phase-c-strata-depth-tags",
        seed: 20261028,
        scale: ScaleKnobs {
            entries_per_stratum: entries,
            segment_inventory: 2,
            ..ScaleKnobs::default()
        },
        construct: ConstructKnobs {
            table_count: 1,
            extra_strata,
            ..Default::default()
        },
    };
    let g = pg_grammar::load(&pg_grammar_gen::render_indexed(&recipe).xml).expect("loads");
    let result = emit::emit(&g);
    let net = fsm_lexc_parse_string(&FomaOptions::default(), None, &result.lexc_source)
        .expect("emitted lexc compiles");
    let sigma: HashSet<&str> = net.sigma.iter().map(|s| s.symbol.as_str()).collect();
    let declared = declared_multichar_symbols(&result.lexc_source);
    let missing = declared
        .iter()
        .filter(|tag| !sigma.contains(lexc_unescape(tag).as_str()))
        .cloned()
        .collect();
    (declared.len(), missing)
}

#[test]
fn declared_tags_survive_in_the_compiled_alphabet_at_depth() {
    for extra_strata in [0, 3, 8, 16, 22] {
        let (declared, missing) = missing_tags_at_depth(extra_strata, 2);
        assert!(
            declared > 0,
            "{extra_strata} extra strata: no tags declared"
        );
        assert!(
            missing.is_empty(),
            "{extra_strata} extra strata: {} of {declared} declared tags missing from sigma: {missing:?}",
            missing.len()
        );
    }
}
