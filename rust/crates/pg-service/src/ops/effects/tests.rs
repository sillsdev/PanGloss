use super::*;
use pg_grammar::{chardef::CharDefKind, model::SkippedPhonRule};
use pg_rules::rewrite::synthesis::synthesize as rewrite_synthesize;

const FWDATA: &str =
    include_str!("../../../../../../docs/divergences/evidence/071/kat-fixture-with-k.fwdata");

fn load() -> Grammar {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("kat.fwdata");
    std::fs::write(&path, FWDATA).unwrap();
    let loaded = pg_load::load(
        pg_load::Source::Path(&path),
        &pg_load::LoadOptions::default(),
    )
    .expect("the fixture loads");
    std::sync::Arc::try_unwrap(loaded.grammar).expect("only reference")
}

#[test]
fn a_rule_that_did_not_compile_is_listed_unknown_after_the_compiled_rules() {
    let mut g = load();
    let compiled = g.prules.len();
    g.skipped_prules.push(SkippedPhonRule {
        guid: "11111111-2222-3333-4444-555555555555".into(),
        name: Some("broken".into()),
        kind: "rewrite",
        status: "not_compiled",
        reason: "LHS segment not in the table".into(),
    });
    let g = std::sync::Arc::new(g);
    let object = json!({
        "morpheme": {
            "entryGuid": "00000000-0000-0000-0000-000000000040",
            "msaGuid": "00000000-0000-0000-0000-000000000042",
        },
    });
    let r = crate::ops::test_support_ask::ask(&g, 1_000_000, "effects", &object);
    assert_eq!(r["type"], "result", "{r}");
    let effects = r["effects"].as_array().unwrap();
    let broken: Vec<&Value> = effects
        .iter()
        .filter(|e| e["rule"]["status"] == "not_compiled")
        .collect();
    assert_eq!(broken.len(), 2, "one row per edge: {r}");
    for e in &broken {
        assert_eq!(e["mayApply"], "unknown");
        assert_eq!(e["reason"], "LHS segment not in the table");
        assert!(e["rule"]["stratum"].is_null() && e["rule"]["ordinal"].is_null());
        assert_eq!(e["rule"]["id"], "11111111-2222-3333-4444-555555555555");
    }
    let first = effects
        .iter()
        .position(|e| e["rule"]["status"] == "not_compiled")
        .unwrap();
    assert!(first > 0 || compiled == 0, "compiled rules come first");
    assert!(effects[first..]
        .iter()
        .all(|e| e["rule"]["status"] == "not_compiled"));
}

#[test]
fn a_form_with_a_character_the_table_lacks_is_not_segmentable() {
    let g = load();
    let table = g.strata[0].table;
    let err = segments_of(&g, table, "ra\u{0378}nna").expect_err("U+0378 is in no table");
    assert!(err.contains("does not segment"), "{err}");
    assert!(segments_of(&g, table, "ranna").is_ok());
}

fn form(g: &Grammar, text: &str) -> AllomorphForm {
    AllomorphForm {
        id: AllomorphId(0),
        text: text.into(),
        segments: segments_of(g, g.strata[0].table, text).unwrap(),
        runs: vec![text.into()],
        partial: false,
        opaque: false,
    }
}

fn lhs(g: &Grammar, text: &str) -> CompiledLhs {
    let table = g.strata[0].table;
    let parsed = pg_rules::pattern_text::parse_pattern(
        g,
        &g.char_tables[table.0 as usize],
        text,
        pg_rules::pattern_text::boundary_char_def(&g.char_tables[table.0 as usize], "+"),
    )
    .unwrap_or_else(|e| panic!("{text}: {e:?}"));
    compile_lhs(g, table, &parsed.target).unwrap_or_else(|| panic!("{text} is not modelable"))
}

fn scan(g: &Grammar, text: &str, form: &AllomorphForm) -> LhsVerdict {
    scan_form(
        g,
        &lhs(g, text),
        form,
        Instant::now() + std::time::Duration::from_secs(60),
        MATCH_WORK_PER_UNIT,
    )
}

fn name(v: &LhsVerdict) -> String {
    match v {
        LhsVerdict::Inside(spans) => format!("inside {spans:?}"),
        LhsVerdict::Straddles => "straddles".into(),
        LhsVerdict::NotOnForm => "not_on_form".into(),
        LhsVerdict::Unknown(r) => format!("unknown {r}"),
        LhsVerdict::Listed(r) => format!("listed {r}"),
        LhsVerdict::Deadline => "deadline".into(),
        LhsVerdict::Cancelled => "cancelled".into(),
    }
}

#[test]
fn a_natural_class_lhs_is_inside_straddling_or_not_on_the_form() {
    let g = load();
    for (text, word, expected) in [
        ("[V] /t/", "kat", "inside [(1, 3)]"),
        ("[V] /t/", "kk", "not_on_form"),
        ("[V] /t/", "dk", "not_on_form"),
        // The vowel ends the form, so the `t` may lie beyond it.
        ("[V] /t/", "ka", "straddles"),
        // The `t` opens the form, so the vowel may lie before it.
        ("[V] /t/", "tk", "straddles"),
    ] {
        let found = scan(&g, text, &form(&g, word));
        assert_eq!(name(&found), expected, "`{text}` on {word}");
    }
}

#[test]
fn an_optional_group_lhs_matches_with_and_without_the_group() {
    let g = load();
    let found = scan(&g, "([V]) /t/", &form(&g, "kat"));
    assert_eq!(name(&found), "inside [(1, 3), (2, 3)]");
    assert_eq!(name(&scan(&g, "([V]) /t/", &form(&g, "kd"))), "not_on_form");
    // The group is optional, so a bare `t` matches.
    assert_eq!(
        name(&scan(&g, "([V]) /t/", &form(&g, "tk"))),
        "inside [(0, 1)]"
    );
    // A vowel at the end may be the group, with the `t` beyond the form.
    assert_eq!(name(&scan(&g, "([V]) /t/", &form(&g, "ka"))), "straddles");
    // A pattern that can match no segment is refused, not read as "nothing".
    let table = g.strata[0].table;
    let parsed =
        pg_rules::pattern_text::parse_pattern(&g, &g.char_tables[table.0 as usize], "([V])*", None)
            .unwrap();
    assert!(compile_lhs(&g, table, &parsed.target)
        .unwrap()
        .straddle
        .is_err());
    assert_eq!(
        name(&scan(&g, "([V])*", &form(&g, "kd"))),
        "unknown lhs_not_modelable"
    );
}

#[test]
fn a_boundary_in_the_lhs_is_never_not_on_form() {
    let g = load();
    // A boundary sits on the morpheme edge, not in the form, so `+ t` can match `t` of a form that has no boundary of its own.
    for text in ["+ /t/", "/t/ +", "+ /k/ /a/", "/t/ + /k/"] {
        for word in ["tak", "kat", "aa", "ka"] {
            let found = scan(&g, text, &form(&g, word));
            assert!(
                !matches!(found, LhsVerdict::NotOnForm),
                "`{text}` on {word} is {}",
                name(&found)
            );
        }
    }
    assert_eq!(
        name(&scan(&g, "+ /t/", &form(&g, "tak"))),
        "unknown lhs_boundary"
    );
}

#[test]
fn affix_runs_are_scanned_apart_and_each_may_straddle() {
    let g = load();
    let mut affix = form(&g, "ta");
    // Two inserted runs with copied stem material between them.
    affix.runs = vec!["t".into(), "a".into()];
    affix.partial = true;
    // `t a` is not inside either run, yet the copied material between them may be empty or not.
    assert_eq!(name(&scan(&g, "/t/ /a/", &affix)), "straddles");
    assert_eq!(name(&scan(&g, "/d/", &affix)), "not_on_form");
    assert_eq!(name(&scan(&g, "/t/", &affix)), "inside [(0, 1)]");
    assert_eq!(name(&scan(&g, "/a/", &affix)), "inside [(1, 2)]");
}

#[test]
fn a_match_that_runs_out_of_budget_is_unknown_not_a_verdict() {
    let g = load();
    let found = scan_form(
        &g,
        &lhs(&g, "[V] /t/"),
        &form(&g, "kat"),
        Instant::now() + std::time::Duration::from_secs(60),
        1,
    );
    assert_eq!(name(&found), "unknown lhs_match_budget");
}

/// The segment-node ranges (the left anchor is node 0, so ranges begin at 1) of each part of the word `parts` joined, or `None` when the parts do not segment as a whole.
fn word_ranges(
    g: &Grammar,
    table: TableId,
    parts: &[&str],
) -> Option<(String, Vec<(usize, usize)>)> {
    let chardefs = &g.char_tables[table.0 as usize];
    let (mut ranges, mut at, mut word) = (Vec::new(), 1usize, String::new());
    for part in parts {
        let n = if part.is_empty() {
            0
        } else {
            pg_rules::shape_feat::segment_with_features(g, chardefs, part)
                .ok()?
                .interior()
                .count()
        };
        ranges.push((at, at + n));
        at += n;
        word.push_str(part);
    }
    let whole = pg_rules::shape_feat::segment_with_features(g, chardefs, &word).ok()?;
    (whole.interior().count() == at - 1).then_some((word, ranges))
}

/// Runs the engine sweep over one grammar, adding to the counts and the violations (one line each).
fn sweep_grammar(
    label: &str,
    g: &Grammar,
    counts: &mut (usize, usize, usize),
    violations: &mut Vec<String>,
) {
    let (applied, length_changes, checked) = (&mut counts.0, &mut counts.1, &mut counts.2);
    let mut roots: Vec<String> = g
        .entries
        .iter()
        .flat_map(|e| e.allomorphs.iter().map(|a| a.shape.text.clone()))
        .filter(|t| !t.is_empty())
        .collect();
    roots.sort();
    roots.dedup();
    roots.truncate(25);
    for (stratum_index, stratum) in g.strata.iter().enumerate() {
        let chardefs = &g.char_tables[stratum.table.0 as usize];
        let mut separators = vec![String::new()];
        let mut segments: Vec<String> = Vec::new();
        for (_, def) in chardefs.iter() {
            let Some(first) = def.representations_nfd().first().filter(|r| !r.is_empty()) else {
                continue;
            };
            match def.kind() {
                CharDefKind::Boundary => separators.push(first.clone()),
                CharDefKind::Segment => segments.push(first.clone()),
            }
        }
        separators.truncate(3);
        segments.truncate(12);
        let mut neighbours = vec![String::new()];
        neighbours.extend(roots.iter().cloned());
        neighbours.extend(segments.iter().cloned());
        let mut foci = roots.clone();
        foci.extend(segments.iter().cloned());
        for PRuleId(rule_index) in &stratum.prules {
            let Some(PhonRuleDef::Rewrite(rule)) = g.prules.get(*rule_index as usize) else {
                continue;
            };
            if rule.lhs.nodes.is_empty() {
                continue;
            }
            let Some(compiled) = compile_lhs(g, stratum.table, &rule.lhs) else {
                continue;
            };
            for focus in &foci {
                let Ok(focus_segments) = segments_of(g, stratum.table, focus) else {
                    continue;
                };
                let form = AllomorphForm {
                    id: AllomorphId(0),
                    text: focus.clone(),
                    segments: focus_segments,
                    runs: vec![focus.clone()],
                    partial: false,
                    opaque: false,
                };
                let verdict = scan_form(
                    g,
                    &compiled,
                    &form,
                    Instant::now() + std::time::Duration::from_secs(60),
                    MATCH_WORK_PER_UNIT,
                );
                if !matches!(verdict, LhsVerdict::NotOnForm) {
                    continue;
                }
                *checked += 1;
                for separator in &separators {
                    for left in &neighbours {
                        for right in &neighbours {
                            let parts =
                                [left, separator, focus, separator, right].map(String::as_str);
                            let Some((word, ranges)) = word_ranges(g, stratum.table, &parts) else {
                                continue;
                            };
                            let (from, to) = ranges[2];
                            let input = pg_rules::shape_feat::segment_with_features(
                                g,
                                &g.char_tables[stratum.table.0 as usize],
                                &word,
                            )
                            .expect("the parts segmented");
                            let Ok(outputs) =
                                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                    rewrite_synthesize(g, rule, &input)
                                }))
                            else {
                                continue;
                            };
                            let Some(out) = outputs.last() else { continue };
                            let same = |i: usize, j: usize| {
                                input.char_def(i) == out.char_def(j)
                                    && input.node_lanes(i) == out.node_lanes(j)
                            };
                            let hit = if out.len() != input.len() {
                                *length_changes += 1;
                                let common = input.len().min(out.len());
                                let prefix = (0..common).take_while(|&i| same(i, i)).count();
                                let suffix = (0..common)
                                    .take_while(|&k| same(input.len() - 1 - k, out.len() - 1 - k))
                                    .count();
                                let end = input.len().saturating_sub(suffix);
                                prefix < end && prefix < to && from < end && end - prefix <= 2
                            } else {
                                let changed: Vec<usize> =
                                    (0..input.len()).filter(|&i| !same(i, i)).collect();
                                *applied += usize::from(!changed.is_empty());
                                changed.iter().any(|p| (from..to).contains(p))
                            };
                            if hit {
                                violations.push(format!(
                                    "{} s{stratum_index} {} focus `{focus}` word `{word}`",
                                    label, rule.xml_id
                                ));
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Soundness against the engine, over every edge-case fixture of the conformance suite: wherever `synthesize` changes a node of a focus form between any neighbours (empty, a root or a segment, joined with no separator or with each boundary character of the table), the rule's verdict for that focus is never `NotOnForm`. A length-changing result counts when the changed region overlaps the focus. Returns the number of violations; rules with an empty target and metathesis rules are not covered.
#[test]
fn a_rule_the_engine_applies_to_a_form_is_never_not_on_form() {
    let mut violations = Vec::new();
    let mut counts = (0usize, 0usize, 0usize);
    for fixture in
        pg_conformance_fixtures::discover_scoped(pg_conformance_fixtures::ConformanceScope::All)
    {
        if fixture.category != "edge-cases" {
            continue;
        }
        let Ok(g) = std::panic::catch_unwind(|| fixture.load_grammar()) else {
            continue;
        };
        sweep_grammar(&fixture.name, &g, &mut counts, &mut violations);
    }
    let (applied, length_changes, checked) = counts;
    violations.sort();
    violations.dedup();
    eprintln!(
        "engine sweep: {checked} notOnForm foci checked, {applied} equal-length applications, {length_changes} length-changing results, {} violations",
        violations.len()
    );
    assert!(
        applied > 0,
        "no rule changed any form: the sweep is vacuous"
    );
    assert!(
        violations.is_empty(),
        "{} violations, first: {:?}",
        violations.len(),
        &violations[..violations.len().min(10)]
    );
}

/// Soundness of the printed rule text: wherever `synthesize` rewrites a segment (equal-length results; iterative spreading is flagged `nonLocal` and left out), serve `match` on the rule's printed `lhs / environment`, with the words' own boundaries, reports a span holding that segment. Rules the text refuses, and strata that read another table than the surface one, are counted and left out.
#[test]
fn match_on_the_printed_rule_text_reports_every_position_rule_application_rewrites() {
    let mut tally = std::collections::BTreeMap::<&str, usize>::new();
    let mut misses = Vec::new();
    for fixture in
        pg_conformance_fixtures::discover_scoped(pg_conformance_fixtures::ConformanceScope::All)
    {
        let Ok(g) = std::panic::catch_unwind(|| fixture.load_grammar()) else {
            continue;
        };
        let Some(last) = g.strata.last().map(|s| s.table) else {
            continue;
        };
        // The same grammar with every rewrite rule made simultaneous, for the iterative-versus-simultaneous oracle.
        let mut sim_g = fixture.load_grammar();
        for rule in &mut sim_g.prules {
            if let PhonRuleDef::Rewrite(r) = rule {
                r.mode = pg_grammar::model::RewriteMode::Simultaneous;
            }
        }
        let g = std::sync::Arc::new(g);
        let table = &g.char_tables[last.0 as usize];
        let mut roots: Vec<String> = g
            .entries
            .iter()
            .flat_map(|e| e.allomorphs.iter().map(|a| a.shape.text.clone()))
            .filter(|t| !t.is_empty())
            .collect();
        roots.sort();
        roots.dedup();
        let mut segments = Vec::new();
        let mut separators = vec![String::new()];
        for (_, def) in table.iter() {
            let Some(first) = def.representations_nfd().first().filter(|r| !r.is_empty()) else {
                continue;
            };
            match def.kind() {
                CharDefKind::Boundary => separators.push(first.clone()),
                CharDefKind::Segment => segments.push(first.clone()),
            }
        }
        let boundary_marker = separators.get(1).cloned();
        separators.truncate(2);
        let mut sides = vec![String::new()];
        sides.extend(segments.iter().take(6).cloned());
        sides.extend(roots.iter().take(4).cloned());
        let foci: Vec<&String> = roots
            .iter()
            .take(6)
            .chain(segments.iter().take(8))
            .collect();
        for stratum in &g.strata {
            for PRuleId(index) in &stratum.prules {
                let Some(def @ PhonRuleDef::Rewrite(rule)) = g.prules.get(*index as usize) else {
                    continue;
                };
                if stratum.table != last {
                    *tally.entry("rules of another stratum table").or_default() += 1;
                    continue;
                }
                let texts: Vec<_> = (0..rule.subrules.len())
                    .map(|i| pg_rules::rule_text::rule_text(&g, def, i, stratum.table))
                    .collect();
                if texts.is_empty() || texts.iter().any(|t| t.match_pattern.is_none()) {
                    *tally.entry("rules the text refuses").or_default() += 1;
                    continue;
                }
                let iterative_flag = texts.iter().any(|t| {
                    t.non_local.contains(&"iterativeSpreading")
                        || t.non_local.contains(&"iterativeLengthChange")
                });
                if iterative_flag {
                    *tally
                        .entry("rules flagged non-local (iterative)")
                        .or_default() += 1;
                    continue;
                }
                let simultaneous = (rule.mode == pg_grammar::model::RewriteMode::Iterative)
                    .then(|| match sim_g.prules.get(*index as usize) {
                        Some(PhonRuleDef::Rewrite(r)) => Some(r),
                        _ => None,
                    })
                    .flatten();
                let markers: Vec<&str> = texts
                    .iter()
                    .filter_map(|t| t.boundary_marker.as_deref())
                    .collect();
                if markers.windows(2).any(|w| w[0] != w[1]) {
                    *tally.entry("rules with two boundary markers").or_default() += 1;
                    continue;
                }
                *tally.entry("rules checked").or_default() += 1;
                // Per word: the segment indices the engine rewrites.
                let mut rewritten: Vec<(String, String, Vec<usize>)> = Vec::new();
                for separator in &separators {
                    if markers
                        .first()
                        .is_some_and(|m| !separator.is_empty() && separator != m)
                    {
                        continue;
                    }
                    for left in &sides {
                        for focus in &foci {
                            for right in &sides {
                                let word = format!("{left}{separator}{focus}{separator}{right}");
                                let Ok(input) = segment_with_features(&g, table, &word) else {
                                    continue;
                                };
                                let Ok(outputs) =
                                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                        rewrite_synthesize(&g, rule, &input)
                                    }))
                                else {
                                    continue;
                                };
                                // Oracle: an iterative rule not flagged must give what one simultaneous pass gives, length changes included.
                                if let Some(sim) = &simultaneous {
                                    macro_rules! print {
                                        ($shapes:expr) => {
                                            $shapes
                                                .iter()
                                                .map(|s| {
                                                    s.interior()
                                                        .map(|(n, _, cd, _)| {
                                                            format!("{cd}{:?}", s.node_lanes(n))
                                                        })
                                                        .collect::<Vec<_>>()
                                                })
                                                .collect::<Vec<_>>()
                                        };
                                    }
                                    if let Ok(other) =
                                        std::panic::catch_unwind(std::panic::AssertUnwindSafe(
                                            || rewrite_synthesize(&g, sim, &input),
                                        ))
                                    {
                                        *tally
                                            .entry("words checked iterative vs simultaneous")
                                            .or_default() += 1;
                                        if print!(other) != print!(outputs) {
                                            misses.push(format!(
                                                "{} {} word `{word}`: iterative output differs from simultaneous, so the rule feeds itself and is not flagged",
                                                fixture.label(),
                                                rule.xml_id
                                            ));
                                        }
                                    }
                                }
                                let Some(out) = outputs.last() else { continue };
                                if out.len() != input.len() {
                                    *tally
                                        .entry("length-changing results left out")
                                        .or_default() += 1;
                                    continue;
                                }
                                let mut at = 0usize;
                                let mut changed = Vec::new();
                                for (node, _, cd, _) in input.interior() {
                                    let same = input.char_def(node) == out.char_def(node)
                                        && input.node_lanes(node) == out.node_lanes(node);
                                    if table.get(pg_grammar::chardef::CharDefId(cd)).kind()
                                        == CharDefKind::Segment
                                    {
                                        if !same {
                                            changed.push(at);
                                        }
                                        at += 1;
                                    }
                                }
                                if !changed.is_empty() {
                                    rewritten.push((word, separator.clone(), changed));
                                }
                            }
                        }
                    }
                }
                *tally.entry("words the engine rewrites").or_default() += rewritten.len();
                for (_separator, group) in rewritten.iter().fold(
                    std::collections::BTreeMap::<&String, Vec<&(String, String, Vec<usize>)>>::new(
                    ),
                    |mut acc, w| {
                        acc.entry(&w.1).or_default().push(w);
                        acc
                    },
                ) {
                    let mut covered: Vec<Vec<(usize, usize)>> = vec![Vec::new(); group.len()];
                    let mut unfinished: Vec<Option<String>> = vec![None; group.len()];
                    let mut skipped = vec![false; group.len()];
                    for text in &texts {
                        let mut request = json!({
                            "pattern": text.match_pattern,
                            "words": group.iter().map(|w| w.0.as_str()).collect::<Vec<_>>(),
                        });
                        // Words may hold a boundary of their own (a root's shape can), so any table with one marks it.
                        if let Some(marker) =
                            markers.first().copied().or(boundary_marker.as_deref())
                        {
                            request["boundaryMarker"] = json!(marker);
                        }
                        let r =
                            crate::ops::test_support_ask::ask(&g, 50_000_000, "match", &request);
                        if r["type"] != "result" {
                            misses.push(format!(
                                "{} {}: match refused `{:?}`: {r}",
                                fixture.label(),
                                rule.xml_id,
                                text.match_pattern
                            ));
                            continue;
                        }
                        for (i, word) in r["words"].as_array().unwrap().iter().enumerate() {
                            if word["status"] == "unsegmentable" {
                                // A boundary other than the marker the request names: `match` cannot read this word.
                                skipped[i] = true;
                            } else if word["status"] != "ok" {
                                unfinished[i] = Some(format!(
                                    "{} {} {}",
                                    word["status"], word["stop"], word["reason"]
                                ));
                            }
                            for m in word["matches"].as_array().unwrap() {
                                let seg = &m["segments"];
                                covered[i].push((
                                    seg[0].as_u64().unwrap() as usize,
                                    seg[1].as_u64().unwrap() as usize,
                                ));
                            }
                        }
                    }
                    for (((w, spans), unfinished), skipped) in
                        group.iter().zip(&covered).zip(&unfinished).zip(&skipped)
                    {
                        if *skipped {
                            *tally
                                .entry("words with a boundary match cannot read")
                                .or_default() += 1;
                            continue;
                        }
                        if let Some(why) = unfinished {
                            misses.push(format!(
                                "{} {} word `{}`: match did not finish: {why}",
                                fixture.label(),
                                rule.xml_id,
                                w.0
                            ));
                            continue;
                        }
                        for position in &w.2 {
                            *tally.entry("rewritten positions checked").or_default() += 1;
                            if !spans.iter().any(|(a, b)| a <= position && position < b) {
                                misses.push(format!(
                                    "{} {} word `{}` position {position}: texts {:?}, spans {spans:?}",
                                    fixture.label(),
                                    rule.xml_id,
                                    w.0,
                                    texts.iter().map(|t| &t.match_pattern).collect::<Vec<_>>()
                                ));
                            }
                        }
                    }
                }
            }
        }
    }
    eprintln!(
        "printed rule text vs rule application: {tally:?}, {} misses",
        misses.len()
    );
    assert!(
        tally
            .get("rewritten positions checked")
            .copied()
            .unwrap_or(0)
            > 0,
        "no rewritten position was checked: the test is vacuous"
    );
    misses.sort();
    misses.dedup();
    assert!(
        misses.is_empty(),
        "{} misses, first: {:#?}",
        misses.len(),
        &misses[..misses.len().min(8)]
    );
}

#[test]
fn a_rule_after_one_that_may_apply_is_may_be_fed_not_not_on_form() {
    let mut gate = Feeding::new(false);
    // `k -> t / _ i` then `t -> s / _ i`: the first may apply (here: the target is inside), so the second may be fed.
    assert_eq!(
        name(&gate.apply(LhsVerdict::Inside(vec![(0, 1)]), true)),
        "inside [(0, 1)]"
    );
    assert_eq!(
        name(&gate.apply(LhsVerdict::NotOnForm, true)),
        "unknown may_be_fed"
    );
    assert_eq!(
        name(&gate.apply(LhsVerdict::NotOnForm, true)),
        "unknown may_be_fed"
    );
    // Only rules that all say `notOnForm` keep it.
    let mut gate = Feeding::new(false);
    assert_eq!(
        name(&gate.apply(LhsVerdict::NotOnForm, true)),
        "not_on_form"
    );
    assert_eq!(
        name(&gate.apply(LhsVerdict::NotOnForm, true)),
        "not_on_form"
    );
    // A listed rule or one of an earlier stratum does not run on the morpheme, so it cannot feed.
    let mut gate = Feeding::new(false);
    gate.apply(LhsVerdict::Unknown("stratum_precedes_morpheme"), false);
    gate.apply(LhsVerdict::Listed("x".into()), false);
    assert_eq!(
        name(&gate.apply(LhsVerdict::NotOnForm, true)),
        "not_on_form"
    );
    // An affix that modifies stem material can feed any rule.
    let mut gate = Feeding::new(true);
    assert_eq!(
        name(&gate.apply(LhsVerdict::NotOnForm, true)),
        "unknown may_be_fed"
    );
}

#[test]
fn a_reduplicating_or_copy_only_affix_is_never_not_on_form() {
    let g =
        pg_conformance_fixtures::require_fixture("edge-cases", "copy-agreement-featureless-redup")
            .load_grammar();
    let mut seen = 0;
    for index in 0..g.mrules.len() {
        let Ok(forms) = affix_forms(&g, MRuleId(index as u32)) else {
            continue;
        };
        for form in &forms {
            for PRuleId(rule_index) in &g.strata[0].prules {
                let PhonRuleDef::Rewrite(rule) = &g.prules[*rule_index as usize] else {
                    continue;
                };
                let compiled = compile_lhs(&g, g.strata[0].table, &rule.lhs).unwrap();
                let verdict = scan_form(
                    &g,
                    &compiled,
                    form,
                    Instant::now() + std::time::Duration::from_secs(60),
                    MATCH_WORK_PER_UNIT,
                );
                seen += 1;
                assert!(
                    !matches!(verdict, LhsVerdict::NotOnForm),
                    "mrule {index} form `{}` rule {}: {}",
                    form.text,
                    rule.xml_id,
                    name(&verdict)
                );
            }
        }
    }
    assert!(seen > 0, "the fixture has an affix and a rule");
}

/// Each grammar has one iterative rule that changes length on root `auuu`; the engine feeds each site's output to the next, so a one-pass `match` of the text misses later positions.
#[test]
fn an_iterative_rule_that_changes_length_is_non_local() {
    for (xml, flagged) in [
        (
            include_str!("../../../tests/data/effects-length-change-itdel.xml"),
            true,
        ),
        (
            include_str!("../../../tests/data/effects-length-change-itexp.xml"),
            true,
        ),
        (
            include_str!("../../../tests/data/effects-length-change-itins2.xml"),
            true,
        ),
        (
            include_str!("../../../tests/data/effects-length-change-itdel-sim.xml"),
            false,
        ),
    ] {
        let g = pg_grammar::load(xml).expect("the grammar loads");
        let table = g.strata.last().unwrap().table;
        let def = g
            .prules
            .iter()
            .find(|r| matches!(r, PhonRuleDef::Rewrite(r) if r.xml_id == "prBoundary"))
            .expect("rule prBoundary");
        let text = pg_rules::rule_text::rule_text(&g, def, 0, table);
        assert_eq!(
            text.non_local.contains(&"iterativeLengthChange"),
            flagged,
            "{:?} {:?}",
            text.match_pattern,
            text.non_local
        );
    }
}

/// The engine tests a segment by its features: `{i, u}` accepts the union of their bundles, and `/i/` accepts any segment with the same bundle (here `e`). The grammar has two rules with no environment, `[{i,u}] -> a` and `i -> a`.
fn feature_segment_grammar() -> Grammar {
    pg_grammar::load(include_str!(
        "../../../tests/data/effects-feature-segment-test.xml"
    ))
    .expect("the attack grammar loads")
}

#[test]
fn a_target_the_engine_matches_by_features_is_not_on_form() {
    let g = feature_segment_grammar();
    let table = g.strata[0].table;
    let verdict = |rule: &pg_grammar::model::RewriteRuleDef, focus: &str| {
        let compiled = compile_lhs(&g, table, &rule.lhs).unwrap();
        let form = AllomorphForm {
            id: AllomorphId(0),
            text: focus.into(),
            segments: segments_of(&g, table, focus).unwrap(),
            runs: vec![focus.into()],
            partial: false,
            opaque: false,
        };
        scan_form(
            &g,
            &compiled,
            &form,
            Instant::now() + std::time::Duration::from_secs(60),
            MATCH_WORK_PER_UNIT,
        )
    };
    let rules: Vec<_> = g.strata[0]
        .prules
        .iter()
        .filter_map(|PRuleId(i)| match &g.prules[*i as usize] {
            PhonRuleDef::Rewrite(rule) => Some(rule),
            _ => None,
        })
        .collect();
    assert_eq!(rules.len(), 2, "the class rule and the literal rule");
    let (class_rule, literal_rule) = (rules[0], rules[1]);
    // The segment-list class `{i, u}` is the union of both features' values, so every vowel is in it.
    for focus in ["y", "a", "e", "i", "u"] {
        assert!(
            !matches!(verdict(class_rule, focus), LhsVerdict::NotOnForm),
            "class rule on `{focus}`: {}",
            name(&verdict(class_rule, focus))
        );
    }
    // `/i/` also accepts `e`, which has the same feature bundle, and still excludes the rest.
    for focus in ["i", "e"] {
        assert!(
            !matches!(verdict(literal_rule, focus), LhsVerdict::NotOnForm),
            "literal rule on `{focus}`: {}",
            name(&verdict(literal_rule, focus))
        );
    }
    for focus in ["y", "a", "u"] {
        assert!(
            matches!(verdict(literal_rule, focus), LhsVerdict::NotOnForm),
            "literal rule on `{focus}` should stay notOnForm: {}",
            name(&verdict(literal_rule, focus))
        );
    }
}

#[test]
fn the_engine_sweep_holds_on_a_grammar_with_feature_matched_segments() {
    let g = feature_segment_grammar();
    let mut counts = (0, 0, 0);
    let mut violations = Vec::new();
    sweep_grammar("feature-segment-test", &g, &mut counts, &mut violations);
    violations.sort();
    violations.dedup();
    assert!(
        counts.0 > 0,
        "the rules change some form: the sweep is not vacuous"
    );
    assert!(
        counts.2 > 0,
        "some focus is notOnForm: the sweep checks something"
    );
    assert!(violations.is_empty(), "{violations:?}");
}

/// The exact matcher behind serve `match` tests segment identity, so it does not match `e` for `/i/` or `y` for `{i, u}`; rule application does. Effects uses the engine's test; `match` uses it by default and keeps identity as `segmentTest:"identity"`.
#[test]
fn the_exact_matcher_differs_from_the_engine_on_feature_matched_segments() {
    let g = feature_segment_grammar();
    let table = g.strata[0].table;
    let shape_of =
        |text: &str| segment_with_features(&g, &g.char_tables[table.0 as usize], text).unwrap();
    let mut differing = 0;
    for PRuleId(i) in &g.strata[0].prules {
        let PhonRuleDef::Rewrite(rule) = &g.prules[*i as usize] else {
            continue;
        };
        let exact = pg_rules::pattern_match::compile_match(
            &g,
            table,
            &pg_rules::pattern_text::ParsedPattern {
                target: rule.lhs.clone(),
                environment: None,
                synthetic_classes: Vec::new(),
            },
        )
        .unwrap();
        let engine = compile_match_as_engine(&g, table, &rule.lhs).unwrap();
        for focus in ["i", "y", "a", "u", "e"] {
            let (exact, engine) = (
                exact.matches(&g, &shape_of(focus)),
                engine.matches(&g, &shape_of(focus)),
            );
            assert!(
                exact.iter().all(|m| engine.contains(m)),
                "the engine's test accepts everything the exact one does"
            );
            differing += usize::from(exact != engine);
        }
    }
    assert!(
        differing > 0,
        "serve `match` and rule application differ here"
    );
}
