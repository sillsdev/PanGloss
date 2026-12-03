//! Editing, narrowing, reordering or deleting a rewrite rule changes the HermitCrab parses of only words the `phon-rule` query marks in the grammar before or the grammar after (#773).

mod cascade_fuzz;

use std::collections::{BTreeMap, BTreeSet, HashMap};

use cascade_fuzz::alphabet::Alphabet;
use cascade_fuzz::features::Feature;
use cascade_fuzz::gen::{generate, AlphabetKind, Generated, Plan};
use cascade_fuzz::hc;
use pg_foma::cascade_intersect::query::{resolve, QueryObject, QuerySpec};
use pg_foma::cascade_intersect::{build_cascade, check_all};
use pg_foma_runtime::cascade::analyzer::CascadeLayers;
use pg_foma_runtime::cascade::layer::MarkFault;
use pg_foma_runtime::cascade::query::with_query_screen_fault;
use pg_foma_runtime::cascade::{BuildMeter, QueryAnswer, QueryCaps, Token};
use pg_grammar::model::{Grammar, PhonRuleDef, RewriteMode, RewriteRuleDef};

/// What builds a grammar from its XML.
enum Flavor {
    Fuzz(Box<Generated>),
    Conformance {
        settings: pg_conformance_fixtures::MorpherSettings,
    },
}

/// One grammar, its cascade and its plain HermitCrab.
struct Side {
    grammar: &'static Grammar,
    layers: CascadeLayers,
    morpher: pg_parse::Morpher<'static>,
}

fn build_side(flavor: &Flavor, xml: &str) -> Option<Side> {
    let (grammar, supplied) = match flavor {
        Flavor::Fuzz(g) => {
            let generated = Generated {
                xml: xml.to_owned(),
                ..(**g).clone()
            };
            (hc::load(&generated).ok()?, g.supplied_roots)
        }
        Flavor::Conformance { settings } => {
            if settings.guess_roots == Some(true) {
                return None;
            }
            let mut loaded = pg_grammar::load(xml).ok()?;
            settings.apply_to(&mut loaded);
            (loaded, false)
        }
    };
    let grammar: &'static Grammar = Box::leak(Box::new(grammar));
    if !check_all(grammar, supplied).is_empty() {
        return None;
    }
    let mut meter = BuildMeter::default_limits();
    let (layers, _) = build_cascade(grammar, supplied, &mut meter).ok()?;
    let morpher = match flavor {
        Flavor::Fuzz(g) => hc::morpher(grammar, &g.morpher),
        Flavor::Conformance { .. } => pg_parse::Morpher::new(grammar, 2_000_000)
            .with_word_timeout(Some(std::time::Duration::from_millis(500))),
    };
    Some(Side {
        grammar,
        layers,
        morpher,
    })
}

/// How a rule was edited, before to after.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EditKind {
    Delete,
    DropLeft,
    DropRight,
    DropBoth,
    RhsEmpty,
    RhsOther,
    Reorder,
}

impl EditKind {
    /// The name of the edit read before to after, and read after to before.
    fn labels(self) -> (&'static str, &'static str) {
        match self {
            EditKind::Delete => ("delete", "insert"),
            EditKind::DropLeft | EditKind::DropRight | EditKind::DropBoth => ("widen", "narrow"),
            EditKind::RhsEmpty | EditKind::RhsOther => ("rhs", "rhs"),
            EditKind::Reorder => ("reorder", "reorder"),
        }
    }
}

fn rule_span(xml: &str, id: &str) -> Option<(usize, usize)> {
    let start = xml.find(&format!("<PhonologicalRule id=\"{id}\""))?;
    let end = start + xml[start..].find("</PhonologicalRule>")? + "</PhonologicalRule>".len();
    Some((start, end))
}

/// `block` without every `<tag>...</tag>` element, or `None` when it has none.
fn without_element(block: &str, tag: &str) -> Option<String> {
    let (open, close) = (format!("<{tag}>"), format!("</{tag}>"));
    let mut out = block.to_owned();
    let mut any = false;
    while let Some(s) = out.find(&open) {
        let e = s + out[s..].find(&close)? + close.len();
        out.replace_range(s..e, "");
        any = true;
    }
    any.then_some(out)
}

const OUTPUT_CLOSE: &str = "</PhoneticOutput>";
const EMPTY_OUTPUT: &str = "<PhoneticOutput><PhoneticSequence></PhoneticSequence></PhoneticOutput>";

/// The span of the first `<PhoneticOutput>` element of `block`.
fn first_output(block: &str) -> Option<(usize, usize)> {
    let s = block.find("<PhoneticOutput>")?;
    Some((s, s + block[s..].find(OUTPUT_CLOSE)? + OUTPUT_CLOSE.len()))
}

/// The spans of the stratum lists of phonological rule ids.
fn stratum_lists(xml: &str) -> Vec<(usize, usize)> {
    xml.match_indices("phonologicalRules=\"")
        .map(|(i, m)| {
            let a = i + m.len();
            (a, a + xml[a..].find('"').unwrap_or(0))
        })
        .collect()
}

/// Every edit of the rule that this grammar document can take.
fn edits(xml: &str, id: &str) -> Vec<(EditKind, String)> {
    let mut out = Vec::new();
    let Some((s, e)) = rule_span(xml, id) else {
        return out;
    };
    let block = &xml[s..e];
    let splice = |edited: &str| format!("{}{}{}", &xml[..s], edited, &xml[e..]);
    // Delete: the rule and its stratum entries.
    let mut doc = format!("{}{}", &xml[..s], &xml[e..]);
    for (a, b) in stratum_lists(&doc).into_iter().rev() {
        let kept = doc[a..b]
            .split(' ')
            .filter(|r| *r != id)
            .collect::<Vec<_>>()
            .join(" ");
        doc.replace_range(a..b, &kept);
    }
    out.push((EditKind::Delete, doc));
    for (tag, kind) in [
        ("LeftEnvironment", EditKind::DropLeft),
        ("RightEnvironment", EditKind::DropRight),
        ("Environment", EditKind::DropBoth),
    ] {
        if let Some(b) = without_element(block, tag) {
            out.push((kind, splice(&b)));
        }
    }
    // RHS: emptied, and swapped for the output of another rule.
    let own = first_output(block);
    if let Some((a, b)) = own {
        if &block[a..b] != EMPTY_OUTPUT {
            let mut edited = block.to_owned();
            edited.replace_range(a..b, EMPTY_OUTPUT);
            out.push((EditKind::RhsEmpty, splice(&edited)));
        }
    }
    let own_text = own.map(|(a, b)| &block[a..b]);
    let other = xml.match_indices("<PhoneticOutput>").find_map(|(i, _)| {
        let j = i + xml[i..].find(OUTPUT_CLOSE)? + OUTPUT_CLOSE.len();
        let text = &xml[i..j];
        (!(s..e).contains(&i) && Some(text) != own_text && text != EMPTY_OUTPUT).then_some(text)
    });
    if let Some(other) = other {
        let mut edited = block.to_owned();
        let placed = match own {
            Some((a, b)) => {
                edited.replace_range(a..b, other);
                true
            }
            None => match edited.find("<PhonologicalSubrule>") {
                Some(at) => {
                    edited.insert_str(at + "<PhonologicalSubrule>".len(), other);
                    true
                }
                None => false,
            },
        };
        if placed {
            out.push((EditKind::RhsOther, splice(&edited)));
        }
    }
    // Reorder: the rule trades places with its neighbour in its stratum.
    for (a, b) in stratum_lists(xml) {
        let ids: Vec<&str> = xml[a..b].split(' ').collect();
        let Some(at) = ids.iter().position(|r| *r == id) else {
            continue;
        };
        if ids.len() < 2 {
            continue;
        }
        let mut swapped = ids.clone();
        swapped.swap(at, if at + 1 < ids.len() { at + 1 } else { at - 1 });
        let mut doc = xml.to_owned();
        doc.replace_range(a..b, &swapped.join(" "));
        out.push((EditKind::Reorder, doc));
        break;
    }
    out
}

/// The shape of a rewrite rule: the axes the floors are stated over.
fn shape_of(side: &Side, layer: usize, r: &RewriteRuleDef) -> String {
    let mode = match r.mode {
        RewriteMode::Iterative => "iterative",
        RewriteMode::Simultaneous => "simultaneous",
    };
    let kind = if r.lhs.nodes.is_empty() {
        "epenthesis"
    } else if r.subrules.first().is_some_and(|s| s.rhs.nodes.is_empty()) {
        "deletion"
    } else {
        "feature-change"
    };
    let sites = if side.layers.layers[layer].sites().is_some() {
        "sites"
    } else {
        "no-sites"
    };
    format!("{mode}/{kind}/{sites}")
}

#[derive(Default, Debug)]
struct Count {
    /// Words whose HermitCrab analyses differ between the two grammars.
    changed: u64,
    /// Of those, words neither grammar's query marks.
    misses: Vec<String>,
}

#[derive(Default, Debug)]
struct Tally {
    /// Changed words per `(shape, edit read in one direction)`.
    by: BTreeMap<(String, &'static str), Count>,
    /// Changed words per shape, over every edit read before to after.
    shapes: BTreeMap<String, u64>,
    /// Rules edited per shape.
    rules: BTreeMap<String, u64>,
    edits_run: u64,
    edits_unloadable: u64,
    queries_undecided: u64,
    words_hc_incomplete: u64,
    words_unrepresentable: u64,
}

impl Tally {
    fn misses(&self) -> Vec<&String> {
        self.by.values().flat_map(|c| c.misses.iter()).collect()
    }
}

/// The faults planted on the grammar before and the grammar after.
#[derive(Clone, Copy, Debug)]
struct Faults {
    before: MarkFault,
    after: MarkFault,
}

const NO_FAULTS: Faults = Faults {
    before: MarkFault::None,
    after: MarkFault::None,
};

fn tokens_of(layers: &CascadeLayers, word: &str) -> Option<Vec<Token>> {
    pg_grammar::nfd::nfd(word)
        .chars()
        .map(|c| layers.char_ids.get(&c).copied())
        .collect()
}

/// For each word, whether the rule's query is not `no`; `false` for all when the grammar has no such rule.
fn marked_words(
    side: &Side,
    rule_id: &str,
    fault: MarkFault,
    words: &[(String, Vec<Token>)],
    undecided: &mut u64,
) -> Vec<bool> {
    let has = side.layers.phonology.iter().any(|p| {
        matches!(&side.grammar.prules[p.rule.0 as usize], PhonRuleDef::Rewrite(r) if r.xml_id == rule_id)
    });
    if !has {
        return vec![false; words.len()];
    }
    let query = QuerySpec {
        name: rule_id.to_owned(),
        objects: vec![QueryObject {
            kind: "phon-rule".to_owned(),
            id: Some(rule_id.to_owned()),
            may_be_absent: false,
        }],
    };
    let resolved = resolve(side.grammar, &side.layers.phonology, &query);
    assert!(
        resolved.code.is_none(),
        "{rule_id}: refused {:?}",
        resolved.code
    );
    if resolved.undecided.is_some() {
        *undecided += 1;
        return vec![true; words.len()];
    }
    with_query_screen_fault(
        &side.layers.layers,
        &resolved.mark,
        QueryCaps::default(),
        fault,
        |screen| {
            words
                .iter()
                .map(|(_, tokens)| !matches!(screen.answer(tokens), QueryAnswer::No))
                .collect()
        },
    )
}

/// One grammar document and the words it is asked about.
struct Unit {
    label: String,
    flavor: Flavor,
    xml: String,
    words: Vec<String>,
}

fn run_unit(unit: &Unit, faults: Faults, stop_on_miss: bool, tally: &mut Tally) {
    let Some(before) = build_side(&unit.flavor, &unit.xml) else {
        return;
    };
    let mut parsed: HashMap<String, hc::Outcome> = HashMap::new();
    for p in &before.layers.phonology {
        let PhonRuleDef::Rewrite(r) = &before.grammar.prules[p.rule.0 as usize] else {
            continue;
        };
        let shape = shape_of(&before, p.layer, r);
        *tally.rules.entry(shape.clone()).or_default() += 1;
        for (kind, new_xml) in edits(&unit.xml, &r.xml_id) {
            let Some(after) = build_side(&unit.flavor, &new_xml) else {
                tally.edits_unloadable += 1;
                continue;
            };
            tally.edits_run += 1;
            let mut words: BTreeSet<String> = unit.words.iter().cloned().collect();
            if let Flavor::Fuzz(g) = &unit.flavor {
                let after_gen = Generated {
                    xml: new_xml.clone(),
                    ..(**g).clone()
                };
                words.extend(hc::generated_words(
                    &after.morpher,
                    after.grammar,
                    &after_gen,
                    40,
                ));
            }
            let mut changed: Vec<(String, Vec<Token>)> = Vec::new();
            for w in &words {
                let a = parsed
                    .entry(w.clone())
                    .or_insert_with(|| hc::parse(&before.morpher, before.grammar, w))
                    .clone();
                let b = hc::parse(&after.morpher, after.grammar, w);
                if a.status != hc::Status::Complete || b.status != hc::Status::Complete {
                    tally.words_hc_incomplete += 1;
                    continue;
                }
                if a.multiset == b.multiset {
                    continue;
                }
                match (tokens_of(&before.layers, w), tokens_of(&after.layers, w)) {
                    (Some(t), Some(_)) => changed.push((w.clone(), t)),
                    _ => tally.words_unrepresentable += 1,
                }
            }
            if changed.is_empty() {
                continue;
            }
            // The edit read both ways: `before` as the grammar before, and `after` as it.
            let (fwd, back) = kind.labels();
            let mut undecided = 0u64;
            for (label, first, second, fault_first, fault_second) in [
                (fwd, &before, &after, faults.before, faults.after),
                (back, &after, &before, faults.after, faults.before),
            ] {
                let retoken = |side: &Side| -> Vec<(String, Vec<Token>)> {
                    changed
                        .iter()
                        .filter_map(|(w, _)| Some((w.clone(), tokens_of(&side.layers, w)?)))
                        .collect()
                };
                let m1 = marked_words(
                    first,
                    &r.xml_id,
                    fault_first,
                    &retoken(first),
                    &mut undecided,
                );
                let m2 = marked_words(
                    second,
                    &r.xml_id,
                    fault_second,
                    &retoken(second),
                    &mut undecided,
                );
                let count = tally.by.entry((shape.clone(), label)).or_default();
                for (i, (w, _)) in changed.iter().enumerate() {
                    count.changed += 1;
                    if !m1[i] && !m2[i] {
                        count.misses.push(format!(
                            "{} rule {} edit {kind:?} read as {label}: word {w:?}",
                            unit.label, r.xml_id
                        ));
                    }
                }
                if label == fwd {
                    *tally.shapes.entry(shape.clone()).or_default() += changed.len() as u64;
                }
            }
            tally.queries_undecided += undecided;
            if stop_on_miss && !tally.misses().is_empty() {
                return;
            }
        }
    }
}

fn forms(generated: &Generated) -> Vec<String> {
    let alpha = match generated.plan.alphabet {
        AlphabetKind::Small => Alphabet::small(),
        AlphabetKind::Large => Alphabet::large(),
        AlphabetKind::SpellerKinds => Alphabet::speller_kinds(),
    };
    alpha.segs.iter().flat_map(|s| s.reps.clone()).collect()
}

fn seeds() -> u64 {
    std::env::var("CASCADE_PHON_EDIT_SEEDS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(48)
}

fn fuzz_units() -> Vec<Unit> {
    let base = seeds();
    let compounding = (base..600)
        .filter(|&n| {
            let f = Plan::for_seed(n).features;
            f.contains(&Feature::BlockCompounding) || f.contains(&Feature::CompoundTwoAllomorphs)
        })
        .take(12);
    let mut out = Vec::new();
    for seed in (0..base).chain(compounding) {
        let generated = generate(&Plan::for_seed(seed));
        let Ok(grammar) = hc::load(&generated) else {
            continue;
        };
        if !check_all(&grammar, generated.supplied_roots).is_empty() {
            continue;
        }
        let morpher = hc::morpher(&grammar, &generated.morpher);
        let mut words = hc::generated_words(&morpher, &grammar, &generated, 40);
        let randoms = hc::random_strings(&generated, &forms(&generated), &words, 20);
        words.extend(randoms);
        out.push(Unit {
            label: format!("fuzz seed {seed}"),
            xml: generated.xml.clone(),
            words: words.into_iter().collect(),
            flavor: Flavor::Fuzz(Box::new(generated)),
        });
    }
    out
}

/// Fixtures whose cascade build does not finish in test time, as the W6 whole-rule gate skips them.
const HEAVY: &[&str] = &["ambiguous-disagree-feature-class-bounded-rtl"];

/// The first words of a fixture's list that its edits are asked about, so one long list cannot set the run's cost.
const CONFORMANCE_WORDS: usize = 60;

fn conformance_units() -> Vec<Unit> {
    let mut out = Vec::new();
    for fixture in
        pg_conformance_fixtures::discover_scoped(pg_conformance_fixtures::ConformanceScope::All)
    {
        if HEAVY.iter().any(|h| fixture.label().contains(h)) {
            continue;
        }
        let xml = fixture.load_grammar_xml();
        if !xml.contains("<PhonologicalRule ") {
            continue;
        }
        let listed = fixture.load_words_yaml();
        if listed.expect_crash {
            continue;
        }
        out.push(Unit {
            label: fixture.label(),
            xml,
            words: listed
                .words
                .iter()
                .filter(|e| !e.expect_skip)
                .take(CONFORMANCE_WORDS)
                .map(|e| e.word.clone())
                .collect(),
            flavor: Flavor::Conformance {
                settings: listed.morpher.clone(),
            },
        });
    }
    out
}

fn run_all(faults: Faults, stop_on_miss: bool) -> Tally {
    let mut tally = Tally::default();
    let only = std::env::var("CASCADE_PHON_EDIT_ONLY").unwrap_or_default();
    let fuzz = if only == "conformance" {
        Vec::new()
    } else {
        fuzz_units()
    };
    let conf = if only == "fuzz" {
        Vec::new()
    } else {
        conformance_units()
    };
    for unit in fuzz.into_iter().chain(conf) {
        let started = std::time::Instant::now();
        let edits_before = tally.edits_run;
        run_unit(&unit, faults, stop_on_miss, &mut tally);
        println!(
            "unit {} edits {} in {:?}",
            unit.label,
            tally.edits_run - edits_before,
            started.elapsed()
        );
        if stop_on_miss && !tally.misses().is_empty() {
            break;
        }
    }
    tally
}

/// Changed words every shape must have shown, over every edit. The corpora hold no iterative feature change with a sites layer, and no epenthesis or deletion that is simultaneous with one, because the sites layer exists only for the iterative rules the cascade widens.
const SHAPE_FLOORS: &[(&str, u64)] = &[
    ("iterative/deletion/no-sites", 10),
    ("iterative/deletion/sites", 60),
    ("iterative/epenthesis/sites", 150),
    ("iterative/feature-change/no-sites", 1000),
    ("simultaneous/deletion/no-sites", 40),
    ("simultaneous/epenthesis/no-sites", 60),
    ("simultaneous/feature-change/no-sites", 200),
];

/// Changed words every edit, read in each direction, must have shown over every shape.
const EDIT_FLOOR: u64 = 10;

fn report(t: &Tally) {
    println!("changed words per shape {:?}", t.shapes);
    println!(
        "rules per shape {:?} edits run {} unloadable {} undecided queries {} hc-incomplete words {} unrepresentable {}",
        t.rules, t.edits_run, t.edits_unloadable, t.queries_undecided, t.words_hc_incomplete, t.words_unrepresentable
    );
    for ((shape, edit), c) in &t.by {
        println!("  {shape:<40} {edit:<8} changed {}", c.changed);
    }
}

#[test]
fn editing_a_phonological_rule_changes_only_words_marked_before_or_after() {
    let start = std::time::Instant::now();
    let t = run_all(NO_FAULTS, false);
    report(&t);
    println!("wall {:?}", start.elapsed());
    let misses = t.misses();
    assert!(misses.is_empty(), "{:?}", &misses[..misses.len().min(10)]);
    for (shape, floor) in SHAPE_FLOORS {
        let got = t.shapes.get(*shape).copied().unwrap_or(0);
        assert!(
            got >= *floor,
            "shape {shape}: {got} changed words, floor {floor}"
        );
    }
    for edit in ["delete", "insert", "widen", "narrow", "rhs", "reorder"] {
        let got: u64 =
            t.by.iter()
                .filter(|((_, e), _)| *e == edit)
                .map(|(_, c)| c.changed)
                .sum();
        assert!(got >= EDIT_FLOOR, "edit {edit}: {got} changed words");
    }
}

/// Planted: the skip track dropped from the grammar after only.
#[test]
fn a_skip_track_missing_from_the_after_run_is_caught() {
    let t = run_all(
        Faults {
            before: MarkFault::None,
            after: MarkFault::NoSkipTrack,
        },
        true,
    );
    assert!(!t.misses().is_empty(), "no miss: {t:?}");
}

/// Planted: the skip track dropped from both runs (the old firing-pairs-only mark).
#[test]
fn a_skip_track_missing_from_both_runs_is_caught() {
    let t = run_all(
        Faults {
            before: MarkFault::NoSkipTrack,
            after: MarkFault::NoSkipTrack,
        },
        true,
    );
    assert!(!t.misses().is_empty(), "no miss: {t:?}");
}
