//! Every root, class and rule query of every admitted conformance grammar, alone: no panic and no lost reading.

use std::panic::{catch_unwind, AssertUnwindSafe};

use pg_cascade::budget::Interrupt;
use pg_cascade::query::QueryBase;

use super::*;

/// Words read per case, and words with the object asked per query; the whole suite costs minutes of one core.
const CASE_WORDS: usize = 64;
const QUERY_POSITIVES: usize = 8;

/// Ratchet floors: the gate is vacuous if the suite stops being admitted or followed.
const MIN_QUERIES: u64 = 2000;
const MIN_POSITIVES: u64 = 4000;

fn specs_for(g: &Grammar, words: &[(String, Vec<Token>, Option<Truth>)]) -> Vec<GateSpec> {
    let mut specs = Vec::new();
    for (i, e) in g.entries.iter().enumerate() {
        let used = |w: &(String, Vec<Token>, Option<Truth>)| {
            w.2.as_ref().is_some_and(|t| t.roots.contains(&(i as u32)))
        };
        if words.iter().any(used) {
            specs.push(GateSpec {
                name: format!("root {}", e.authored_id),
                roots: vec![e.authored_id.clone()],
                ..GateSpec::default()
            });
        }
    }
    for r in &g.mrules {
        if let Some(key) = rule_key(g, r).filter(|k| !k.is_empty()) {
            specs.push(GateSpec {
                name: format!("rule {key}"),
                rules: vec![key],
                ..GateSpec::default()
            });
        }
    }
    for c in &g.natural_classes {
        let (e, r, p) = ref_holders(g, "natural-class", &c.xml_id);
        if !(e.is_empty() && r.is_empty() && p.is_empty()) {
            specs.push(GateSpec {
                name: format!("class {}", c.xml_id),
                refs: vec![("natural-class", c.xml_id.clone())],
                ..GateSpec::default()
            });
        }
    }
    specs
}

#[test]
fn every_object_query_over_the_conformance_words_answers_and_loses_none() {
    let (mut queries, mut positives) = (0u64, 0u64);
    let (mut panics, mut misses) = (Vec::new(), Vec::new());
    for fixture in pg_conformance_fixtures::discover() {
        let label = fixture.label();
        let listed = fixture.load_words_yaml();
        if listed.expect_crash || listed.morpher.guess_roots == Some(true) {
            continue;
        }
        let Ok(mut loaded) = pg_grammar::load(&fixture.load_grammar_xml()) else {
            continue;
        };
        listed.morpher.apply_to(&mut loaded);
        let g = std::sync::Arc::new(loaded);
        if !check_all(&g, false).is_empty() {
            continue;
        }
        let mut meter = BuildMeter::default_limits();
        let Ok((layers, _)) = build_cascade(&g, false, &mut meter) else {
            continue;
        };
        let morpher = pg_parse::EngineConfig::cli()
            .with_work_cap(2_000_000)
            .with_word_timeout(Some(std::time::Duration::from_secs(2)))
            .build(g.clone());
        // a word HermitCrab gives up on still has to be answered without a panic
        let words: Vec<(String, Vec<Token>, Option<Truth>)> = listed
            .words
            .iter()
            .filter(|e| !e.expect_skip)
            .take(CASE_WORDS)
            .filter_map(|e| {
                let tokens = pg_grammar::nfd::nfd(&e.word)
                    .chars()
                    .map(|c| layers.char_ids.get(&c).copied())
                    .collect::<Option<Vec<Token>>>()?;
                let truth = hc_truth(&g, &morpher, &e.word, true);
                Some((e.word.clone(), tokens, truth))
            })
            .collect();
        let never = Interrupt::never();
        let base = QueryBase::new(&layers.layers, QueryCaps::default(), &never)
            .expect("a build that is never interrupted");
        for spec in specs_for(&g, &words) {
            let resolved = resolve(&g, &layers.phonology, &query_of(&g, &spec));
            if resolved.code.is_some() || resolved.undecided.is_some() {
                continue;
            }
            queries += 1;
            let asked = catch_unwind(AssertUnwindSafe(|| {
                let member = base
                    .build_query(&resolved.mark, &never)
                    .expect("a build that is never interrupted");
                let mut set = base.build_set(vec![member]);
                // the first word reaches the chain's reads even where no word uses the object
                if let Some((_, tokens, _)) = words.first() {
                    set.answer(tokens, |_| true);
                }
                let uses = |t: &Option<Truth>| t.as_ref().is_some_and(|t| truth_of(&g, &spec, t));
                for (word, tokens, _) in words
                    .iter()
                    .filter(|(_, _, t)| uses(t))
                    .take(QUERY_POSITIVES)
                {
                    positives += 1;
                    if set.answer(tokens, |_| true)[0] == Some(QueryAnswer::No) {
                        misses.push(format!("{label} {} {word}", spec.name));
                    }
                }
            }));
            if asked.is_err() {
                panics.push(format!("{label} {}", spec.name));
            }
        }
    }
    println!(
        "queries {queries} positives {positives} panics {} misses {}",
        panics.len(),
        misses.len()
    );
    assert!(
        panics.is_empty(),
        "{} queries panicked: {panics:#?}",
        panics.len()
    );
    assert!(
        misses.is_empty(),
        "{} readings lost: {misses:#?}",
        misses.len()
    );
    assert!(
        queries >= MIN_QUERIES && positives >= MIN_POSITIVES,
        "the gate saw too little: {queries} queries, {positives} positives"
    );
}
