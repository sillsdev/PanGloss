//! #832's soundness sweep: on every conformance grammar with compounding rules, the compound-rule query run on the head-restricted stack answers `no` to no word HermitCrab parses as a compound.
//!
//! The summary (marks on the full stack and on the restricted one, per grammar) goes to `PANGLOSS_HEAD_SWEEP_SUMMARY`, else the test tmp dir.

use std::collections::BTreeMap;
use std::path::PathBuf;

use pg_foma::cascade_intersect::query::{resolve, QueryObject, QuerySpec};
use pg_foma::cascade_intersect::{build_cascade, check_all, head_class};
use pg_foma_runtime::cascade::{
    with_query_screen, BuildMeter, MarkSpec, NfaLayer, QueryAnswer, QueryCaps, Token,
};
use pg_grammar::model::{Grammar, MorphRuleDef};
use pg_parse::ParseOptions;
use serde_json::{json, Value};

/// Whether HermitCrab reads the word as a compound (two stems in some analysis); `None` when its parse did not finish.
fn is_compound(g: &Grammar, morpher: &pg_parse::Morpher, word: &str) -> Option<bool> {
    let out = morpher.parse_word_opts(word, &ParseOptions::default());
    if out.invalid_shape || out.timed_out || out.capped || out.word_mem_capped || out.capture_capped
    {
        return None;
    }
    Some(out.structured.iter().any(|wa| {
        let used: std::collections::BTreeSet<u32> = wa.morpheme_ids.iter().copied().collect();
        g.entries
            .iter()
            .filter(|e| used.contains(&e.morpheme.0))
            .count()
            >= 2
    }))
}

fn answers(layers: &[NfaLayer], mark: &MarkSpec, words: &[Vec<Token>]) -> Vec<QueryAnswer> {
    with_query_screen(layers, mark, QueryCaps::default(), |screen| {
        words.iter().map(|w| screen.answer(w)).collect()
    })
}

#[test]
fn the_head_restricted_compound_query_loses_no_compound_reading() {
    let mut per_grammar: BTreeMap<String, Value> = BTreeMap::new();
    let mut losses: Vec<String> = Vec::new();
    let (mut grammars, mut restricted_grammars) = (0u64, 0u64);
    let (mut total_before, mut total_after, mut total_words, mut total_compounds) =
        (0u64, 0u64, 0u64, 0u64);
    for fixture in pg_conformance_fixtures::discover() {
        let listed = fixture.load_words_yaml();
        if listed.expect_crash {
            continue;
        }
        let runs = std::iter::once((&listed.morpher, &listed.words))
            .chain(listed.variants.iter().map(|v| (&v.morpher, &v.words)));
        for (n, (settings, entries)) in runs.enumerate() {
            if settings.guess_roots == Some(true) {
                continue;
            }
            let Ok(mut loaded) = pg_grammar::load(&fixture.load_grammar_xml()) else {
                continue;
            };
            settings.apply_to(&mut loaded);
            let g: &'static Grammar = Box::leak(Box::new(loaded));
            let rules: Vec<&str> = g
                .mrules
                .iter()
                .filter_map(|r| match r {
                    MorphRuleDef::Compounding(c) => Some(c.xml_id.as_str()),
                    _ => None,
                })
                .collect();
            if rules.is_empty() || !check_all(g, false).is_empty() {
                continue;
            }
            let mut meter = BuildMeter::default_limits();
            let Ok((built, _)) = build_cascade(g, false, &mut meter) else {
                continue;
            };
            let spec = QuerySpec {
                name: "all compounds".to_string(),
                objects: rules
                    .iter()
                    .map(|id| QueryObject {
                        kind: "compound-rule".to_string(),
                        id: Some((*id).to_string()),
                        may_be_absent: false,
                    })
                    .collect(),
            };
            let resolved = resolve(g, &built.phonology, &spec);
            if resolved.code.is_some() {
                continue;
            }
            grammars += 1;
            let morpher = pg_parse::Morpher::new(g, usize::MAX);
            let mut words: Vec<(String, Vec<Token>, bool)> = Vec::new();
            for e in entries.iter().filter(|e| !e.expect_skip) {
                let tokens: Option<Vec<Token>> = pg_grammar::nfd::nfd(&e.word)
                    .chars()
                    .map(|c| built.char_ids.get(&c).copied())
                    .collect();
                if let (Some(tokens), Some(c)) = (tokens, is_compound(g, &morpher, &e.word)) {
                    words.push((e.word.clone(), tokens, c));
                }
            }
            let toks: Vec<Vec<Token>> = words.iter().map(|w| w.1.clone()).collect();
            let full = &built.layers;
            let before = answers(full, &resolved.mark, &toks);
            let restricted = resolved
                .head
                .as_ref()
                .and_then(|h| head_class::restricted_layers(g, full, &h.keep));
            let after = match (&resolved.head, &restricted) {
                (Some(h), Some(stack)) => {
                    let mut a = answers(stack, &h.compound, &toks);
                    if let Some(o) = &h.other {
                        for (x, y) in a.iter_mut().zip(answers(full, o, &toks)) {
                            *x = x.or(y);
                        }
                    }
                    a
                }
                _ => before.clone(),
            };
            restricted_grammars += u64::from(restricted.is_some());
            let maybe = |a: &[QueryAnswer]| {
                a.iter()
                    .filter(|a| matches!(a, QueryAnswer::Maybe))
                    .count() as u64
            };
            let compounds = words.iter().filter(|w| w.2).count() as u64;
            for ((word, _, compound), a) in words.iter().zip(&after) {
                if *compound && matches!(a, QueryAnswer::No) {
                    losses.push(format!("{} run {n}: {word}", fixture.label()));
                }
            }
            let (b, a) = (maybe(&before), maybe(&after));
            total_before += b;
            total_after += a;
            total_words += words.len() as u64;
            total_compounds += compounds;
            per_grammar.insert(
                format!("{} #{n}", fixture.label()),
                json!({
                    "words": words.len(), "hcCompounds": compounds,
                    "marksBefore": b, "marksAfter": a,
                    "restricted": restricted.is_some(),
                    "excludedRoots": resolved.head.as_ref().map(|h| h.excluded),
                }),
            );
        }
    }
    let summary = json!({
        "grammarsWithCompounds": grammars, "restrictedRuns": restricted_grammars,
        "words": total_words, "hcCompoundWords": total_compounds,
        "marksBefore": total_before, "marksAfter": total_after,
        "lostReadings": losses, "perGrammar": per_grammar,
    });
    let out = std::env::var_os("PANGLOSS_HEAD_SWEEP_SUMMARY")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("cascade-query-head-sweep.json")
        });
    std::fs::write(&out, serde_json::to_string_pretty(&summary).unwrap()).unwrap();
    println!("head sweep summary: {}", out.display());
    assert!(losses.is_empty(), "lost compound readings: {losses:?}");
    assert!(grammars > 0, "no conformance grammar has compounding rules");
}
